use super::*;
use aurelix_shared::{diag_error, diag_info, diag_warn};
use serde_json::{json, Value};
use tokio::sync::{Mutex, OnceCell};

pub struct AuthSessionManager {
    api: LiveAurelixApi,
    credentials: OnceCell<keyring::Entry>,
    device: fn() -> Result<DeviceMetadata, AppNotice>,
    gate: Mutex<()>,
}
impl AuthSessionManager {
    pub fn new() -> Result<Self, AppNotice> {
        Ok(Self {
            api: LiveAurelixApi::new()?,
            credentials: OnceCell::new(),
            device: DeviceMetadata::local,
            gate: Mutex::new(()),
        })
    }
    async fn entry(&self) -> Result<&keyring::Entry, AppNotice> {
        self.credentials
            .get_or_try_init(|| async {
                keyring::Entry::new("link.aurelixes.desktop", "session").map_err(|e| {
                    diag_error!("keyring", "failed to initialize keyring entry: {e}");
                    AppNotice::KernelUnavailable
                })
            })
            .await
    }
    fn load(entry: &keyring::Entry) -> Result<Tokens, AppNotice> {
        let bytes = entry.get_password().map_err(|e| match e {
            keyring::Error::NoEntry => {
                diag_info!("keyring", "no stored session found");
                AppNotice::SessionExpired
            }
            other => {
                diag_error!("keyring", "failed to read session from keyring: {other}");
                AppNotice::KernelUnavailable
            }
        })?;
        serde_json::from_str(&bytes).map_err(|e| {
            diag_error!("keyring", "corrupt session JSON in keyring: {e}");
            AppNotice::SessionExpired
        })
    }
    fn save(entry: &keyring::Entry, tokens: &Tokens) -> Result<(), AppNotice> {
        let bytes = serde_json::to_string(tokens).map_err(|e| {
            diag_error!("keyring", "failed to serialize session tokens: {e}");
            AppNotice::SessionExpired
        })?;
        entry.set_password(&bytes).map_err(|e| {
            diag_error!("keyring", "failed to store session in keyring: {e}");
            AppNotice::KernelUnavailable
        })
    }
    fn clear(entry: &keyring::Entry) -> Result<(), AppNotice> {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => {
                diag_error!("keyring", "failed to delete session from keyring: {e}");
                Err(AppNotice::KernelUnavailable)
            }
        }
    }
    pub async fn has_session(&self) -> bool {
        let _lock = self.gate.lock().await;
        let Ok(entry) = self.entry().await else {
            return false;
        };
        match Self::load(entry) {
            Ok(tokens) => {
                tokens.token_type == TokenType::Bearer
                    && !tokens.access_token.is_empty()
                    && !tokens.refresh_token.is_empty()
            }
            Err(_) => false,
        }
    }
    pub async fn login(&self, email: String, password: String) -> Result<(), AppNotice> {
        diag_info!("auth", "password login requested");
        let _lock = self.gate.lock().await;
        let entry = self.entry().await?;
        let body = json!({"email":email,"password":password,"device":(self.device)()?});
        Self::save(
            entry,
            &self.api.tokens("/v1/client/auth/login", body).await?,
        )?;
        diag_info!("auth", "password login succeeded");
        Ok(())
    }
    pub async fn exchange(
        &self,
        pending: PendingAuthorization,
        callback: &Url,
    ) -> Result<(), AppNotice> {
        diag_info!("auth", "exchanging oauth callback code");
        let (code, verifier) = pending.consume(callback)?;
        let _lock = self.gate.lock().await;
        let entry = self.entry().await?;
        let body = json!({"code":code,"codeVerifier":verifier,"redirectUri":CALLBACK,"device":(self.device)()?});
        Self::save(
            entry,
            &self
                .api
                .tokens("/v1/client/auth/oauth/exchange", body)
                .await?,
        )?;
        diag_info!("auth", "oauth exchange succeeded");
        Ok(())
    }
    pub async fn account(&self) -> Result<Value, AppNotice> {
        self.json(reqwest::Method::GET, "/v1/client/account", None)
            .await
    }
    pub async fn json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, AppNotice> {
        let method_str = method.clone();
        let res = self.authorized(method, path, body, None).await?;
        if res.status().as_u16() == 204 {
            return Ok(Value::Null);
        }
        res.json().await.map_err(|e| {
            diag_error!("api", "{method_str} {path} JSON decode failed: {e}");
            AppNotice::NetworkError {
                detail: String::new(),
            }
        })
    }
    pub async fn authorized(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        etag: Option<&str>,
    ) -> Result<reqwest::Response, AppNotice> {
        let _lock = self.gate.lock().await;
        let entry = self.entry().await?;
        let tokens = Self::load(entry)?;
        let fetch = |tokens: &Tokens| {
            let mut req = self
                .api
                .request(method.clone(), path)?
                .bearer_auth(&tokens.access_token);
            if let Some(data) = &body {
                req = req.json(data)
            }
            if let Some(tag) = etag {
                req = req.header(reqwest::header::IF_NONE_MATCH, tag)
            }
            Ok::<_, AppNotice>(req)
        };
        let mut response = LiveAurelixApi::send(fetch(&tokens)?).await;
        if matches!(response, Err(AppNotice::SessionExpired)) {
            diag_info!("auth", "access token expired on {path}, refreshing session");
            let body = json!({"refreshToken":tokens.refresh_token,"hwid":(self.device)()?.hwid});
            response = match self.api.tokens("/v1/client/auth/refresh", body).await {
                Ok(rotated) => {
                    Self::save(entry, &rotated)?;
                    diag_info!("auth", "session refreshed, retrying {path}");
                    LiveAurelixApi::send(fetch(&rotated)?).await
                }
                Err(error) => {
                    diag_warn!("auth", "session refresh failed: {error:?}");
                    Err(error)
                }
            };
        }
        if matches!(
            response,
            Err(AppNotice::SessionExpired | AppNotice::TokenReuseDetected)
        ) {
            diag_warn!("auth", "clearing stored session after auth failure");
            Self::clear(entry)?
        }
        response
    }
    pub async fn logout(&self) -> Result<(), AppNotice> {
        diag_info!("auth", "logout requested");
        let _lock = self.gate.lock().await;
        let entry = self.entry().await?;
        let tokens = match Self::load(entry) {
            Ok(tokens) => tokens,
            Err(AppNotice::SessionExpired) => return Self::clear(entry),
            Err(err) => return Err(err),
        };
        let result = async {
            let body = json!({"refreshToken":tokens.refresh_token,"hwid":(self.device)()?.hwid});
            let req = self
                .api
                .request(reqwest::Method::POST, "/v1/client/auth/logout")?
                .bearer_auth(tokens.access_token)
                .json(&body);
            LiveAurelixApi::send(req).await.map(|_| ())
        }
        .await;
        if let Err(ref err) = result {
            diag_warn!("auth", "remote logout failed (local session still cleared): {err:?}");
        }
        Self::clear(entry)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };
    fn tokens(access: &str, refresh: &str) -> Tokens {
        Tokens {
            access_token: access.into(),
            refresh_token: refresh.into(),
            expires_at: chrono::Utc::now(),
            token_type: TokenType::Bearer,
        }
    }
    async fn manager(listener: &TcpListener) -> AuthSessionManager {
        let mut session = AuthSessionManager::new().unwrap();
        session.api.endpoint = format!("http://{}/", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        session.api.http = reqwest::Client::builder().no_proxy().build().unwrap();
        session.device = || {
            Ok(DeviceMetadata {
                hwid: "a".repeat(64),
                arch: "arm64".into(),
                device_name: "test".into(),
                app_version: "0.1.0".into(),
                os_version: "test".into(),
            })
        };
        session
            .credentials
            .set(keyring::Entry::new_with_credential(Box::<
                keyring::mock::MockCredential,
            >::default(
            )))
            .unwrap();
        AuthSessionManager::save(session.entry().await.unwrap(), &tokens("old", "initial"))
            .unwrap();
        session
    }
    async fn reply(listener: &TcpListener, status: &str, body: Value) -> (String, String) {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut headers = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some((_, size)) = line
                .to_lowercase()
                .strip_prefix("content-length")
                .and_then(|s| s.split_once(':'))
            {
                length = size.trim().parse().unwrap()
            }
            headers.push_str(&line);
        }
        let mut payload = vec![0; length];
        reader.read_exact(&mut payload).await.unwrap();
        let data = body.to_string();
        let response=format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{data}",data.len());
        reader
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
        (headers, String::from_utf8(payload).unwrap())
    }
    #[tokio::test]
    async fn concurrent_unauthorized_requests_rotate_only_once() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = manager(&listener).await;
        let server = tokio::spawn(async move {
            let (headers, _) = reply(
                &listener,
                "401 Unauthorized",
                json!({"code":"AUTH_REQUIRED"}),
            )
            .await;
            assert!(headers.contains("Bearer old"));
            let (headers, body) = reply(&listener, "200 OK", json!(tokens("new", "rotated"))).await;
            assert!(headers.starts_with("POST /v1/client/auth/refresh "));
            assert_eq!(
                serde_json::from_str::<Value>(&body).unwrap()["refreshToken"],
                "initial"
            );
            for _ in 0..2 {
                let (headers, _) = reply(&listener, "200 OK", json!({})).await;
                assert!(headers.contains("Bearer new"));
            }
        });
        let (a, b) = tokio::join!(session.account(), session.account());
        a.unwrap();
        b.unwrap();
        server.await.unwrap();
        assert_eq!(
            AuthSessionManager::load(session.entry().await.unwrap())
                .unwrap()
                .refresh_token,
            "rotated"
        );
    }
    #[tokio::test]
    async fn reuse_clears_keyring() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = manager(&listener).await;
        let server = tokio::spawn(async move {
            reply(
                &listener,
                "401 Unauthorized",
                json!({"code":"AUTH_REQUIRED"}),
            )
            .await;
            reply(
                &listener,
                "401 Unauthorized",
                json!({"code":"TOKEN_REUSE_DETECTED"}),
            )
            .await;
        });
        assert_eq!(
            session.account().await.unwrap_err(),
            AppNotice::TokenReuseDetected
        );
        assert_eq!(
            session.account().await.unwrap_err(),
            AppNotice::SessionExpired
        );
        assert!(!session.has_session().await);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn has_session_reflects_local_keyring_state() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = manager(&listener).await;
        assert!(session.has_session().await);
        AuthSessionManager::clear(session.entry().await.unwrap()).unwrap();
        assert!(!session.has_session().await);
    }
}
