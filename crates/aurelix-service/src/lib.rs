pub mod api;
pub mod policy;
pub mod profile;
use aurelix_shared::AppNotice;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use url::Url;

pub fn base_url() -> &'static str {
    option_env!("AURELIX_API_BASE_URL").unwrap_or("https://portal.aurelixes.com")
}
pub const CALLBACK: &str = "aurelix://auth/callback";
pub struct PendingAuthorization {
    state: String,
    verifier: String,
    started: Instant,
}
impl PendingAuthorization {
    pub fn new(provider: &str) -> Result<(Self, Url), AppNotice> {
        if !matches!(provider, "google" | "github") {
            return Err(AppNotice::OauthSecurityFailed);
        }
        fn random() -> Result<String, AppNotice> {
            let mut bytes = [0; 32];
            OsRng
                .try_fill_bytes(&mut bytes)
                .map_err(|_| AppNotice::OauthSecurityFailed)?;
            Ok(URL_SAFE_NO_PAD.encode(bytes))
        }
        let verifier = random()?;
        let state = random()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = Url::parse(base_url())
            .and_then(|u| u.join("/auth/desktop"))
            .map_err(|_| AppNotice::OauthSecurityFailed)?;
        url.query_pairs_mut().extend_pairs([
            ("provider", provider),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("redirect_uri", CALLBACK),
        ]);
        Ok((
            Self {
                state,
                verifier,
                started: Instant::now(),
            },
            url,
        ))
    }
    pub fn consume(self, callback: &Url) -> Result<(String, String), AppNotice> {
        if callback.scheme() != "aurelix"
            || callback.host_str() != Some("auth")
            || callback.path() != "/callback"
            || callback.fragment().is_some()
            || callback.port().is_some()
            || !callback.username().is_empty()
            || callback.password().is_some()
            || self.started.elapsed() > Duration::from_secs(600)
        {
            return Err(AppNotice::OauthSecurityFailed);
        }
        let unique = |key: &str| {
            let mut query = callback.query_pairs().filter(|(k, _)| k == key);
            let value = query.next()?.1.into_owned();
            query.next().is_none().then_some(value)
        };
        if unique("state").as_ref() != Some(&self.state) {
            return Err(AppNotice::OauthSecurityFailed);
        }
        let code = unique("code")
            .filter(|c| (32..=256).contains(&c.len()))
            .ok_or(AppNotice::OauthSecurityFailed)?;
        Ok((code, self.verifier))
    }
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceMetadata {
    pub hwid: String,
    pub os_version: String,
    pub arch: String,
    pub app_version: String,
    pub device_name: String,
}
impl DeviceMetadata {
    pub fn local() -> Result<Self, AppNotice> {
        #[cfg(target_os = "linux")]
        let id = std::fs::read_to_string("/etc/machine-id")
            .or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
            .ok();
        #[cfg(windows)]
        let id = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Cryptography",
                winreg::enums::KEY_READ | winreg::enums::KEY_WOW64_64KEY,
            )
            .and_then(|k| k.get_value::<String, _>("MachineGuid"))
            .ok();
        #[cfg(not(any(windows, target_os = "linux")))]
        let id: Option<String> = None;
        let id = id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(AppNotice::KernelUnavailable)?;
        let hwid = format!(
            "{:x}",
            Sha256::digest(format!("{id}:link.aurelixes.desktop.hwid.v1"))
        );
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => return Err(AppNotice::KernelUnavailable),
        };
        Ok(Self {
            hwid,
            arch: arch.into(),
            device_name: hostname::get()
                .map_err(|_| AppNotice::KernelUnavailable)?
                .to_string_lossy()
                .chars()
                .take(128)
                .collect(),
            os_version: sysinfo::System::long_os_version()
                .unwrap_or_else(|| std::env::consts::OS.to_owned())
                .chars()
                .take(64)
                .collect(),
            app_version: env!("CARGO_PKG_VERSION").into(),
        })
    }
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_at: chrono::DateTime<chrono::Utc>,
    token_type: TokenType,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
enum TokenType {
    Bearer,
    #[serde(other)]
    Unknown,
}

pub struct LiveAurelixApi {
    http: reqwest::Client,
    endpoint: Url,
}
impl LiveAurelixApi {
    pub fn new() -> Result<Self, AppNotice> {
        Ok(Self {
            endpoint: Url::parse(base_url()).map_err(|_| AppNotice::KernelUnavailable)?,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(|_| AppNotice::KernelUnavailable)?,
        })
    }
    pub fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, AppNotice> {
        let base = &self.endpoint;
        let url = base.join(path).map_err(|_| AppNotice::KernelUnavailable)?;
        if url.origin() != base.origin() || !url.path().starts_with("/v1/client/") {
            return Err(AppNotice::KernelUnavailable);
        }
        Ok(self
            .http
            .request(method, url)
            .header("X-Client-Version", env!("CARGO_PKG_VERSION"))
            .header("X-Aurelix-Client-Version", env!("CARGO_PKG_VERSION"))
            .header("X-Contract-Version", "0.1.0")
            .header("X-Aurelix-Platform", std::env::consts::OS)
            .header("X-Aurelix-Arch", std::env::consts::ARCH))
    }
    pub async fn send(req: reqwest::RequestBuilder) -> Result<reqwest::Response, AppNotice> {
        let deleting = req
            .try_clone()
            .and_then(|r| r.build().ok())
            .is_some_and(|r| r.method() == reqwest::Method::DELETE);
        let res = req.send().await.map_err(|_| AppNotice::NetworkError {
            detail: String::new(),
        })?;
        let status = res.status();
        if status.is_success() || status.as_u16() == 304 {
            return Ok(res);
        }
        let body = res.json::<serde_json::Value>().await.unwrap_or_default();
        if deleting
            && status.as_u16() == 404
            && body.get("code").and_then(|v| v.as_str()) == Some("DEVICE_NOT_FOUND")
        {
            return Ok(http::Response::builder()
                .status(204)
                .body(reqwest::Body::from(Vec::new()))
                .expect("static status")
                .into());
        }
        Err(match body.get("code").and_then(|v| v.as_str()) {
            Some("TOKEN_REUSE_DETECTED") => AppNotice::TokenReuseDetected,
            Some("INVALID_CREDENTIALS") => AppNotice::InvalidCredentials,
            Some("DEVICE_LIMIT_EXCEEDED") => AppNotice::DeviceLimitExceeded {
                plan_name: None,
                limit: body
                    .pointer("/details/deviceLimit")
                    .and_then(|v| v.as_i64())
                    .and_then(|n| n.try_into().ok()),
            },
            Some("MEMBERSHIP_INACTIVE") => AppNotice::PlanInactive,
            _ if status.as_u16() == 401 => AppNotice::SessionExpired,
            _ => AppNotice::ServerError {
                status_code: status.as_u16().into(),
                message: String::new(),
            },
        })
    }
    pub async fn tokens(&self, path: &str, body: serde_json::Value) -> Result<Tokens, AppNotice> {
        let tokens: Tokens = Self::send(self.request(reqwest::Method::POST, path)?.json(&body))
            .await?
            .json()
            .await
            .map_err(|_| AppNotice::SessionExpired)?;
        if tokens.token_type != TokenType::Bearer
            || tokens.access_token.is_empty()
            || tokens.refresh_token.is_empty()
        {
            return Err(AppNotice::SessionExpired);
        }
        Ok(tokens)
    }
}
#[cfg(any(windows, target_os = "linux", test))]
pub mod session;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_and_state() {
        let (auth, url) = PendingAuthorization::new("google").unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(
            params["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(auth.verifier.as_bytes()))
        );
        let mut callback = Url::parse(CALLBACK).unwrap();
        callback
            .query_pairs_mut()
            .append_pair("code", &"a".repeat(32))
            .append_pair("state", &auth.state);
        assert!(auth.consume(&callback).is_ok());
        let (other, _) = PendingAuthorization::new("github").unwrap();
        assert!(other.consume(&callback).is_err());
    }
}
