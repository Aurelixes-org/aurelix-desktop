use aurelix_service::{session::AuthSessionManager, DeviceMetadata, PendingAuthorization};
use aurelix_shared::AppNotice;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_shell::ShellExt;
use url::Url;

pub struct Auth {
    pub session: AuthSessionManager,
    pending: Mutex<Option<PendingAuthorization>>,
}
impl Auth {
    pub fn new() -> Result<Self, AppNotice> {
        Ok(Self {
            session: AuthSessionManager::new()?,
            pending: Mutex::default(),
        })
    }
}
#[tauri::command]
pub async fn password_login(
    auth: State<'_, Auth>,
    email: String,
    password: String,
) -> Result<(), AppNotice> {
    auth.session.login(email, password).await
}
#[tauri::command]
pub fn device() -> Result<DeviceMetadata, AppNotice> {
    DeviceMetadata::local()
}
#[tauri::command]
pub fn oauth(app: AppHandle, auth: State<'_, Auth>, provider: String) -> Result<(), AppNotice> {
    let (pending, url) = PendingAuthorization::new(&provider)?;
    *auth
        .pending
        .lock()
        .map_err(|_| AppNotice::OauthSecurityFailed)? = Some(pending);
    #[allow(deprecated)]
    app.shell()
        .open(url.as_str(), None)
        .map_err(|_| AppNotice::OauthSecurityFailed)
}
#[tauri::command]
pub fn portal(app: AppHandle, pricing: bool) -> Result<(), AppNotice> {
    let url = if pricing {
        option_env!("AURELIX_PRICING_URL").unwrap_or("https://portal.aurelixes.com/pricing")
    } else {
        option_env!("AURELIX_REGISTER_URL").unwrap_or("https://portal.aurelixes.com/register")
    };
    #[allow(deprecated)]
    app.shell()
        .open(url, None)
        .map_err(|_| AppNotice::KernelUnavailable)
}
pub async fn callback(app: AppHandle, url: Url) {
    let auth = app.state::<Auth>();
    let pending = auth.pending.lock().ok().and_then(|mut guard| guard.take());
    let result = match pending {
        Some(pending) => auth.session.exchange(pending, &url).await,
        None => Err(AppNotice::OauthSecurityFailed),
    };
    let _ = app.emit("deep-link-auth", result.err());
}
