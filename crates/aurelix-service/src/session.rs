use super::*;
use aurelix_shared::{diag_error, diag_info, diag_warn};
use serde_json::{json, Value};
use tokio::sync::{Mutex, OnceCell, RwLock};

pub struct AuthSessionManager {
    api: LiveAurelixApi,
    credentials: OnceCell<keyring::Entry>,
    device: fn() -> Result<DeviceMetadata, AppNotice>,
    refresh_gate: Mutex<()>,
    cached_tokens: RwLock<Option<Tokens>>,
}
impl AuthSessionManager {
    pub fn new() -> Result<Self, AppNotice> {
        Ok(Self {
            api: LiveAurelixApi::new()?,
            credentials: OnceCell::new(),
            device: DeviceMetadata::local,
            refresh_gate: Mutex::new(()),
            cached_tokens: RwLock::new(None),
        })
    }
    async fn entry(&self) -> Result<&keyring::Entry, AppNotice> {
        self.credentials
            .get_or_try_init(|| async {
                keyring::Entry::new(aurelix_shared::KEYRING_SERVICE, "session").map_err(|e| {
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
            diag_error!("keyring", "corrupt session JSON in keyring, purging: {e}");
            if let Err(clear_err) = Self::clear(entry) {
                diag_warn!("keyring", "failed to purge corrupt session: {clear_err:?}");
            }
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
        let _lock = self.refresh_gate.lock().await;
        let Ok(entry) = self.entry().await else {
            return false;
        };
        match Self::load(entry) {
            Ok(tokens) => {
                let valid = tokens.token_type == TokenType::Bearer
                    && !tokens.access_token.is_empty()
                    && !tokens.refresh_token.is_empty();
                if valid {
                    *self.cached_tokens.write().await = Some(tokens);
                } else {
                    *self.cached_tokens.write().await = None;
                }
                valid
            }
            Err(_) => {
                *self.cached_tokens.write().await = None;
                false
            }
        }
    }
    pub async fn login(&self, email: String, password: String) -> Result<(), AppNotice> {
        diag_info!("auth", "password login requested");
        let _lock = self.refresh_gate.lock().await;
        let entry = self.entry().await?;
        let body = json!({"email":email,"password":password,"device":(self.device)()?});
        let tokens = self.api.tokens("/v1/client/auth/login", body).await?;
        Self::save(entry, &tokens)?;
        *self.cached_tokens.write().await = Some(tokens);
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
        let _lock = self.refresh_gate.lock().await;
        let entry = self.entry().await?;
        let body = json!({"code":code,"codeVerifier":verifier,"redirectUri":CALLBACK,"device":(self.device)()?});
        let tokens = self
            .api
            .tokens("/v1/client/auth/oauth/exchange", body)
            .await?;
        Self::save(entry, &tokens)?;
        *self.cached_tokens.write().await = Some(tokens);
        diag_info!("auth", "oauth exchange succeeded");
        Ok(())
    }
    pub async fn account(&self) -> Result<Value, AppNotice> {
        self.json(reqwest::Method::GET, "/v1/client/account", None)
            .await
    }
    pub async fn traffic_usage_entries(
        &self,
        earliest_period: Option<&str>,
    ) -> Result<Option<Vec<TrafficUsageEntry>>, AppNotice> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TrafficAccountEntryDto {
            operation_id: String,
            revision: Option<u64>,
            kind: String,
            delta_bytes: String,
            membership_id: Option<String>,
            period: Option<String>,
            created_at: String,
        }
        impl TrafficAccountEntryDto {
            fn into_usage_entry(self) -> Option<TrafficUsageEntry> {
                if self.kind != "usage" {
                    return None;
                }
                let membership_id = self.membership_id.filter(|s| !s.is_empty())?;
                let period = self.period.filter(|s| !s.is_empty())?;
                let raw_delta = self.delta_bytes.parse::<i128>().ok()?;
                let debited = raw_delta.unsigned_abs();
                if debited == 0 {
                    return None;
                }
                Some(TrafficUsageEntry {
                    operation_id: self.operation_id,
                    revision: self.revision.unwrap_or(0),
                    membership_id,
                    period,
                    debited_bytes: debited.to_string(),
                    created_at: self.created_at,
                })
            }
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TrafficAccountPageDto {
            revision: Option<u64>,
            #[serde(default)]
            entries: Vec<TrafficAccountEntryDto>,
            has_more: Option<bool>,
        }

        const MAX_PAGES: usize = 10;
        let mut collected = Vec::new();
        let mut before_revision: Option<u64> = None;
        let mut snapshot_revision: Option<u64> = None;

        for _ in 0..MAX_PAGES {
            let mut path = String::from("/v1/client/traffic?kind=usage");
            if let Some(before) = before_revision {
                path.push_str(&format!("&before={before}"));
            }
            if let Some(rev) = snapshot_revision {
                path.push_str(&format!("&revision={rev}"));
            }

            let res = match self
                .authorized(reqwest::Method::GET, &path, None, None)
                .await
            {
                Ok(res) => res,
                Err(AppNotice::ServerError {
                    status_code: 404, ..
                }) => {
                    diag_info!("api", "GET {path} -> 404 (traffic usage ledger unavailable)");
                    return Ok(None);
                }
                Err(err) => return Err(err),
            };

            let dto: TrafficAccountPageDto = res.json().await.map_err(|e| {
                diag_error!("api", "GET {path} JSON decode failed: {e}");
                AppNotice::NetworkError {
                    detail: String::new(),
                }
            })?;

            if snapshot_revision.is_none() {
                snapshot_revision = dto.revision;
            }

            let has_more = dto.has_more == Some(true);
            let is_empty = dto.entries.is_empty();
            let oldest_period = dto
                .entries
                .iter()
                .filter_map(|e| e.period.as_deref())
                .filter(|p| !p.is_empty())
                .min()
                .map(str::to_owned);
            let min_revision = dto.entries.iter().filter_map(|e| e.revision).min();

            collected.extend(
                dto.entries
                    .into_iter()
                    .filter_map(TrafficAccountEntryDto::into_usage_entry),
            );

            if !has_more || is_empty {
                break;
            }
            if let (Some(earliest), Some(oldest)) = (earliest_period, oldest_period.as_deref()) {
                if oldest < earliest {
                    break;
                }
            }
            match min_revision {
                Some(rev) if rev > 1 => before_revision = Some(rev),
                _ => break,
            }
        }

        Ok(Some(collected))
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
    async fn current_tokens(&self) -> Result<Tokens, AppNotice> {
        if let Some(tokens) = self.cached_tokens.read().await.clone() {
            return Ok(tokens);
        }
        let _lock = self.refresh_gate.lock().await;
        if let Some(tokens) = self.cached_tokens.read().await.clone() {
            return Ok(tokens);
        }
        let entry = self.entry().await?;
        let tokens = Self::load(entry)?;
        *self.cached_tokens.write().await = Some(tokens.clone());
        Ok(tokens)
    }

    async fn clear_if_matching(&self, rejected_access_token: &str) -> Result<(), AppNotice> {
        let _lock = self.refresh_gate.lock().await;
        let should_clear = self
            .cached_tokens
            .read()
            .await
            .as_ref()
            .is_none_or(|t| t.access_token == rejected_access_token);
        if should_clear {
            *self.cached_tokens.write().await = None;
            let entry = self.entry().await?;
            Self::clear(entry)?;
        }
        Ok(())
    }

    async fn refresh_single_flight(&self, rejected_access_token: &str) -> Result<Tokens, AppNotice> {
        let _lock = self.refresh_gate.lock().await;
        let entry = self.entry().await?;
        let current = match self.cached_tokens.read().await.clone() {
            Some(tokens) => tokens,
            None => {
                let tokens = Self::load(entry)?;
                *self.cached_tokens.write().await = Some(tokens.clone());
                tokens
            }
        };
        if current.access_token != rejected_access_token {
            diag_info!(
                "auth",
                "skipping duplicate refresh; access token already rotated by another request"
            );
            return Ok(current);
        }
        let body = json!({"refreshToken":current.refresh_token,"hwid":(self.device)()?.hwid});
        match self.api.tokens("/v1/client/auth/refresh", body).await {
            Ok(rotated) => {
                Self::save(entry, &rotated)?;
                *self.cached_tokens.write().await = Some(rotated.clone());
                Ok(rotated)
            }
            Err(error) => {
                diag_warn!("auth", "session refresh failed: {error:?}");
                if matches!(
                    error,
                    AppNotice::SessionExpired | AppNotice::TokenReuseDetected
                ) {
                    diag_warn!("auth", "clearing stored session after refresh auth failure");
                    *self.cached_tokens.write().await = None;
                    Self::clear(entry)?;
                }
                Err(error)
            }
        }
    }

    pub async fn authorized(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        etag: Option<&str>,
    ) -> Result<reqwest::Response, AppNotice> {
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
        let tokens = self.current_tokens().await?;
        let response = LiveAurelixApi::send(fetch(&tokens)?).await;
        match response {
            Ok(res) => Ok(res),
            Err(AppNotice::SessionExpired) => {
                diag_info!("auth", "access token rejected (401) on {path}, single-flight refreshing");
                let rotated = self.refresh_single_flight(&tokens.access_token).await?;
                diag_info!("auth", "retrying {path} with refreshed token");
                let retry = LiveAurelixApi::send(fetch(&rotated)?).await;
                if matches!(
                    retry,
                    Err(AppNotice::SessionExpired | AppNotice::TokenReuseDetected)
                ) {
                    diag_warn!("auth", "clearing stored session after retry auth failure on {path}");
                    self.clear_if_matching(&rotated.access_token).await?;
                }
                retry
            }
            Err(AppNotice::TokenReuseDetected) => {
                diag_warn!("auth", "clearing stored session after token reuse on {path}");
                self.clear_if_matching(&tokens.access_token).await?;
                Err(AppNotice::TokenReuseDetected)
            }
            Err(other) => Err(other),
        }
    }
    pub async fn logout(&self) -> Result<(), AppNotice> {
        diag_info!("auth", "logout requested");
        let _lock = self.refresh_gate.lock().await;
        *self.cached_tokens.write().await = None;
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
            let mut refresh_count = 0usize;
            let mut old_401_count = 0usize;
            let mut new_200_count = 0usize;
            while new_200_count < 2 {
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
                        length = size.trim().parse().unwrap();
                    }
                    headers.push_str(&line);
                }
                let mut payload = vec![0; length];
                reader.read_exact(&mut payload).await.unwrap();
                let (status, data) = if headers.starts_with("POST /v1/client/auth/refresh ") {
                    refresh_count += 1;
                    let body = String::from_utf8(payload).unwrap();
                    assert_eq!(
                        serde_json::from_str::<Value>(&body).unwrap()["refreshToken"],
                        "initial"
                    );
                    ("200 OK", json!(tokens("new", "rotated")).to_string())
                } else if headers.contains("Bearer old") {
                    old_401_count += 1;
                    (
                        "401 Unauthorized",
                        json!({"code":"AUTH_REQUIRED"}).to_string(),
                    )
                } else {
                    assert!(headers.contains("Bearer new"));
                    new_200_count += 1;
                    ("200 OK", json!({}).to_string())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{data}",
                    data.len()
                );
                reader
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
            assert_eq!(refresh_count, 1);
            assert!(old_401_count >= 1);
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
    async fn transient_502_on_refresh_preserves_session() {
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
                "502 Bad Gateway",
                json!({"code":"UPSTREAM_ERROR"}),
            )
            .await;
        });
        assert_eq!(
            session.account().await.unwrap_err(),
            AppNotice::ServerError {
                status_code: 502,
                message: String::new(),
            }
        );
        assert!(session.has_session().await);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn corrupt_keyring_json_is_purged() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = manager(&listener).await;
        session
            .entry()
            .await
            .unwrap()
            .set_password("not-json")
            .unwrap();
        *session.cached_tokens.write().await = None;
        assert_eq!(
            session.account().await.unwrap_err(),
            AppNotice::SessionExpired
        );
        assert!(matches!(
            session.entry().await.unwrap().get_password(),
            Err(keyring::Error::NoEntry)
        ));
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

    #[tokio::test]
    async fn traffic_usage_entries_paginates_with_snapshot_and_stops_at_earliest_period() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = manager(&listener).await;
        let server = tokio::spawn(async move {
            let (headers1, _) = reply(
                &listener,
                "200 OK",
                json!({
                    "balanceBytes": "0",
                    "revision": 12,
                    "hasMore": true,
                    "entries": [
                        {
                            "operationId": "op-12",
                            "revision": 12,
                            "kind": "usage",
                            "deltaBytes": "-20000000000",
                            "remainingBytes": null,
                            "membershipId": "m-1",
                            "period": "2026-12",
                            "createdAt": "2026-12-20T10:00:00.000Z"
                        },
                        {
                            "operationId": "op-10",
                            "revision": 10,
                            "kind": "usage",
                            "deltaBytes": "-10000000000",
                            "remainingBytes": null,
                            "membershipId": "m-1",
                            "period": "2026-12",
                            "createdAt": "2026-12-15T10:00:00.000Z"
                        }
                    ]
                }),
            )
            .await;
            assert!(headers1.starts_with("GET /v1/client/traffic?kind=usage "));

            let (headers2, _) = reply(
                &listener,
                "200 OK",
                json!({
                    "balanceBytes": "0",
                    "revision": 12,
                    "hasMore": true,
                    "entries": [
                        {
                            "operationId": "op-9",
                            "revision": 9,
                            "kind": "usage",
                            "deltaBytes": "-5000000000",
                            "remainingBytes": null,
                            "membershipId": "m-2",
                            "period": "2026-12",
                            "createdAt": "2026-12-10T10:00:00.000Z"
                        },
                        {
                            "operationId": "op-5",
                            "revision": 5,
                            "kind": "usage",
                            "deltaBytes": "-15000000000",
                            "remainingBytes": null,
                            "membershipId": "m-1",
                            "period": "2026-11",
                            "createdAt": "2026-11-28T10:00:00.000Z"
                        }
                    ]
                }),
            )
            .await;
            assert!(
                headers2.starts_with("GET /v1/client/traffic?kind=usage&before=10&revision=12 ")
            );
        });

        let entries = session
            .traffic_usage_entries(Some("2026-12"))
            .await
            .unwrap()
            .expect("expected Some(entries)");
        server.await.unwrap();

        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].operation_id, "op-12");
        assert_eq!(entries[0].debited_bytes, "20000000000");
        assert_eq!(entries[1].debited_bytes, "10000000000");
        assert_eq!(entries[2].membership_id, "m-2");
        assert_eq!(entries[2].debited_bytes, "5000000000");
        assert_eq!(entries[3].period, "2026-11");
        assert_eq!(entries[3].debited_bytes, "15000000000");
    }

    #[tokio::test]
    async fn traffic_usage_entries_returns_none_on_404() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = manager(&listener).await;
        let server = tokio::spawn(async move {
            reply(&listener, "404 Not Found", json!({"code": "NOT_FOUND"})).await;
        });

        let entries = session
            .traffic_usage_entries(Some("2027-01"))
            .await
            .unwrap();
        server.await.unwrap();
        assert!(entries.is_none());
    }
}
