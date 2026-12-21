use aurelix_service::{session::AuthSessionManager, DeviceMetadata, PendingAuthorization};
use aurelix_shared::{diag_error, diag_info, diag_warn, AppNotice};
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
pub async fn has_session(auth: State<'_, Auth>) -> Result<bool, AppNotice> {
    let exists = auth.session.has_session().await;
    diag_info!("auth", "local session check: has_session={exists}");
    Ok(exists)
}
#[tauri::command]
pub async fn password_login(
    auth: State<'_, Auth>,
    email: String,
    password: String,
) -> Result<(), AppNotice> {
    auth.session.login(email, password).await.map_err(|e| {
        diag_error!("cmd:password_login", "failed: {e:?}");
        e
    })
}
#[tauri::command]
pub fn device() -> Result<DeviceMetadata, AppNotice> {
    DeviceMetadata::local().map_err(|e| {
        diag_error!("cmd:device", "failed: {e:?}");
        e
    })
}
#[tauri::command]
pub fn oauth(app: AppHandle, auth: State<'_, Auth>, provider: String) -> Result<(), AppNotice> {
    diag_info!("auth", "starting oauth flow provider={provider}");
    let (pending, url) = PendingAuthorization::new(&provider)?;
    *auth
        .pending
        .lock()
        .map_err(|e| {
            diag_error!("auth", "pending oauth mutex poisoned: {e}");
            AppNotice::OauthSecurityFailed
        })? = Some(pending);
    #[allow(deprecated)]
    app.shell()
        .open(url.as_str(), None)
        .map_err(|e| {
            diag_error!("auth", "failed to open oauth browser URL: {e}");
            AppNotice::OauthSecurityFailed
        })
}
#[tauri::command]
pub fn portal(app: AppHandle, pricing: bool) -> Result<(), AppNotice> {
    let url = if pricing {
        option_env!("AURELIX_PRICING_URL").unwrap_or("https://portal.aurelixes.com/pricing")
    } else {
        option_env!("AURELIX_REGISTER_URL").unwrap_or("https://portal.aurelixes.com/register")
    };
    diag_info!("portal", "opening external URL pricing={pricing}");
    #[allow(deprecated)]
    app.shell()
        .open(url, None)
        .map_err(|e| {
            diag_error!("portal", "failed to open {url}: {e}");
            AppNotice::KernelUnavailable
        })
}
pub async fn callback(app: AppHandle, url: Url) {
    diag_info!("auth", "received deep-link auth callback");
    let auth = app.state::<Auth>();
    let pending = auth.pending.lock().ok().and_then(|mut guard| guard.take());
    let result = match pending {
        Some(pending) => auth.session.exchange(pending, &url).await,
        None => {
            diag_warn!("auth", "received oauth callback without pending authorization");
            Err(AppNotice::OauthSecurityFailed)
        }
    };
    if let Err(ref err) = result {
        diag_error!("auth", "oauth callback failed: {err:?}");
    }
    let _ = app.emit("deep-link-auth", result.err());
}
