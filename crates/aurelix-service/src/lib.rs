pub mod api;
pub mod policy;
pub mod profile;
use aurelix_shared::{diag_error, diag_info, diag_warn, AppNotice};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Instant;
use url::Url;

pub fn base_url() -> &'static str {
    aurelix_shared::endpoints::portal_base_url()
}
pub const CALLBACK: &str = aurelix_shared::defaults::OAUTH_CALLBACK_URL;
pub struct PendingAuthorization {
    state: String,
    verifier: String,
    started: Instant,
}
impl PendingAuthorization {
    pub fn new(provider: &str) -> Result<(Self, Url), AppNotice> {
        if !matches!(provider, "google" | "github") {
            diag_warn!("oauth", "unsupported oauth provider: {provider}");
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
        if callback.scheme() != aurelix_shared::defaults::DEEP_LINK_SCHEME
            || callback.host_str() != Some("auth")
            || callback.path() != "/callback"
            || callback.fragment().is_some()
            || callback.port().is_some()
            || !callback.username().is_empty()
            || callback.password().is_some()
            || self.started.elapsed() > aurelix_shared::defaults::OAUTH_CALLBACK_TTL
        {
            diag_warn!("oauth", "invalid or expired oauth callback URL");
            return Err(AppNotice::OauthSecurityFailed);
        }
        let unique = |key: &str| {
            let mut query = callback.query_pairs().filter(|(k, _)| k == key);
            let value = query.next()?.1.into_owned();
            query.next().is_none().then_some(value)
        };
        if unique("state").as_ref() != Some(&self.state) {
            diag_warn!("oauth", "oauth callback state mismatch");
            return Err(AppNotice::OauthSecurityFailed);
        }
        let code = unique("code")
            .filter(|c| (32..=256).contains(&c.len()))
            .ok_or_else(|| {
                diag_warn!("oauth", "oauth callback missing or invalid code");
                AppNotice::OauthSecurityFailed
            })?;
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
            .ok_or_else(|| {
                diag_error!("device", "failed to read platform machine id");
                AppNotice::KernelUnavailable
            })?;
        let hwid = format!(
            "{:x}",
            Sha256::digest(format!("{id}:link.aurelixes.desktop.hwid.v1"))
        );
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            other => {
                diag_error!("device", "unsupported CPU arch: {other}");
                return Err(AppNotice::KernelUnavailable);
            }
        };
        Ok(Self {
            hwid,
            arch: arch.into(),
            device_name: hostname::get()
                .map_err(|e| {
                    diag_error!("device", "failed to read hostname: {e}");
                    AppNotice::KernelUnavailable
                })?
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficUsageEntry {
    pub operation_id: String,
    pub revision: u64,
    pub membership_id: String,
    pub period: String,
    pub debited_bytes: String,
    pub created_at: String,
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
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(aurelix_shared::defaults::API_HTTP_TIMEOUT)
                .build()
                .map_err(|e| {
                    diag_error!("api", "failed to build http client: {e}");
                    AppNotice::KernelUnavailable
                })?,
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
            .header("X-Contract-Version", aurelix_shared::defaults::CONTRACT_VERSION)
            .header("X-Aurelix-Platform", std::env::consts::OS)
            .header("X-Aurelix-Arch", std::env::consts::ARCH))
    }
    pub async fn send(req: reqwest::RequestBuilder) -> Result<reqwest::Response, AppNotice> {
        let meta = req
            .try_clone()
            .and_then(|r| r.build().ok())
            .map(|r| (r.method().clone(), r.url().path().to_owned()));
        let deleting = meta
            .as_ref()
            .is_some_and(|(m, _)| *m == reqwest::Method::DELETE);
        let (method_str, path_str) = meta
            .as_ref()
            .map(|(m, p)| (m.as_str(), p.as_str()))
            .unwrap_or(("?", "?"));
        let res = req.send().await.map_err(|e| {
            diag_error!("api", "{method_str} {path_str} network error: {e}");
            AppNotice::NetworkError {
                detail: String::new(),
            }
        })?;
        let status = res.status();
        if status.is_success() || status.as_u16() == 304 {
            diag_info!("api", "{method_str} {path_str} -> {}", status.as_u16());
            return Ok(res);
        }
        let body = res.json::<serde_json::Value>().await.unwrap_or_default();
        let code = body.get("code").and_then(|v| v.as_str());
        if deleting && status.as_u16() == 404 && code == Some("DEVICE_NOT_FOUND") {
            diag_info!(
                "api",
                "{method_str} {path_str} -> 404 DEVICE_NOT_FOUND (treated as 204)"
            );
            return Ok(http::Response::builder()
                .status(204)
                .body(reqwest::Body::from(Vec::new()))
                .expect("static status")
                .into());
        }
        diag_warn!(
            "api",
            "{method_str} {path_str} -> {} code={:?}",
            status.as_u16(),
            code
        );
        Err(match code {
            Some("TOKEN_REUSE_DETECTED") => AppNotice::TokenReuseDetected,
            Some("INVALID_REFRESH_TOKEN") => AppNotice::SessionExpired,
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
            .map_err(|e| {
                diag_error!("api", "POST {path} token JSON decode failed: {e}");
                AppNotice::NetworkError {
                    detail: String::new(),
                }
            })?;
        if tokens.token_type != TokenType::Bearer
            || tokens.access_token.is_empty()
            || tokens.refresh_token.is_empty()
        {
            diag_error!("api", "POST {path} returned invalid token payload");
            return Err(AppNotice::ServerError {
                status_code: 200,
                message: String::new(),
            });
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
