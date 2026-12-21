use crate::{
    auth::Auth,
    controller::AppController,
    exit_cleanup,
    state::{Changes, DesktopState},
    tray,
};
use aurelix_service::api::AurelixApi;
use aurelix_shared::{diag_error, diag_info, diag_warn, AppNotice};
use helper_client::HelperServiceManager;
use mihomo_core::{latency::DirectNodeLatencyProber, MihomoYAMLProxyParser};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_shell::ShellExt;
use tauri_plugin_updater::UpdaterExt;
use uuid::Uuid;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub available: bool,
    pub version: Option<String>,
    pub notes: Option<String>,
}

#[tauri::command]
pub async fn desktop_state(controller: State<'_, AppController>) -> Result<DesktopState, AppNotice> {
    let runtime = controller.runtime.lock().await;
    Ok(runtime.state.clone())
}

#[tauri::command]
pub async fn account(
    app: AppHandle,
    controller: State<'_, AppController>,
) -> Result<Value, AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.review(&app).await
}

#[tauri::command]
pub async fn devices(auth: State<'_, Auth>) -> Result<Value, AppNotice> {
    auth.session.devices().await
}

#[tauri::command]
pub async fn connect(
    app: AppHandle,
    controller: State<'_, AppController>,
    id: Uuid,
    tun: Option<bool>,
    system_proxy: Option<bool>,
) -> Result<(), AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.connect(&app, id, tun, system_proxy).await
}

#[tauri::command]
pub async fn disconnect(
    app: AppHandle,
    controller: State<'_, AppController>,
) -> Result<(), AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.stop(&app).await
}

#[tauri::command]
pub async fn set_preferences(
    app: AppHandle,
    controller: State<'_, AppController>,
    changes: Changes,
) -> Result<(), AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.preferences(&app, changes).await
}

#[tauri::command]
pub async fn sync_plan(
    app: AppHandle,
    controller: State<'_, AppController>,
    id: Uuid,
) -> Result<(), AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.sync(&app, id).await
}

#[tauri::command]
pub async fn unbind_device(
    app: AppHandle,
    controller: State<'_, AppController>,
    id: Uuid,
) -> Result<(), AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.unbind(&app, id).await
}

#[tauri::command]
pub async fn proxies(controller: State<'_, AppController>) -> Result<Value, AppNotice> {
    let runtime = controller.runtime.lock().await;
    runtime.nodes().await
}

#[tauri::command]
pub async fn select_proxy(
    app: AppHandle,
    controller: State<'_, AppController>,
    plan_id: Uuid,
    group: String,
    node: String,
) -> Result<crate::state::ProxySelection, AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.select(&app, plan_id, group, node).await
}

#[tauri::command]
pub async fn toggle_favorite(
    app: AppHandle,
    controller: State<'_, AppController>,
    group: String,
    node: String,
) -> Result<(), AppNotice> {
    controller.available()?;
    let mut runtime = controller.runtime.lock().await;
    runtime.favorite(&app, group, node)
}

#[tauri::command]
pub async fn probe(
    controller: State<'_, AppController>,
    node: String,
) -> Result<u64, AppNotice> {
    let target = {
        let runtime = controller.runtime.lock().await;
        let id = runtime
            .state
            .prefs
            .active_plan_id
            .ok_or(AppNotice::NoActivePlan)?;
        let profile = runtime.profile(id)?;
        let parsed = MihomoYAMLProxyParser::parse(&profile.yaml)?;
        parsed
            .proxies
            .into_iter()
            .find(|p| p.name == node)
            .ok_or(AppNotice::InvalidConfigYAML)?
    };

    let _permit = controller
        .probes
        .acquire()
        .await
        .map_err(|_| AppNotice::KernelNotReady)?;

    let duration = tokio::task::spawn_blocking(move || {
        let prober = DirectNodeLatencyProber::discover()?;
        prober.probe(&target.server, target.port, &target.protocol)
    })
    .await
    .map_err(|e| {
        diag_error!("probe", "latency probe task join failed: {e}");
        AppNotice::NetworkError {
            detail: String::new(),
        }
    })?
    .map_err(|e| {
        diag_warn!("probe", "latency probe failed: {e}");
        AppNotice::NetworkError {
            detail: String::new(),
        }
    })?;

    Ok(duration.as_millis() as u64)
}

#[tauri::command]
pub async fn watch_connections(
    app: AppHandle,
    controller: State<'_, AppController>,
    enabled: bool,
) -> Result<(), AppNotice> {
    let mut runtime = controller.runtime.lock().await;
    runtime.watch(&app, enabled);
    Ok(())
}

#[tauri::command]
pub async fn close_connection(
    controller: State<'_, AppController>,
    id: Uuid,
) -> Result<(), AppNotice> {
    let kernel = {
        let runtime = controller.runtime.lock().await;
        runtime.kernel.clone()
    };
    if let Some(k) = kernel {
        k.close(Some(id)).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn close_all_connections(
    controller: State<'_, AppController>,
) -> Result<(), AppNotice> {
    let kernel = {
        let runtime = controller.runtime.lock().await;
        runtime.kernel.clone()
    };
    if let Some(k) = kernel {
        k.close(None).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn helper_install(
    app: AppHandle,
    controller: State<'_, AppController>,
    install: bool,
) -> Result<(), AppNotice> {
    controller.available()?;
    if install {
        HelperServiceManager::install(crate::platform::geodata_dir(&app)).await?;
    } else {
        {
            let mut runtime = controller.runtime.lock().await;
            if runtime.state.tun {
                runtime.stop(&app).await?;
            }
        }
        HelperServiceManager::uninstall().await?;
    }
    let mut runtime = controller.runtime.lock().await;
    runtime.state.helper_installed = install;
    if !install {
        runtime.state.prefs.preferred_tun = false;
        let _ = runtime.state.prefs.save(&runtime.dir);
    }
    runtime.publish(&app);
    Ok(())
}

#[tauri::command]
pub async fn sign_out(
    app: AppHandle,
    auth: State<'_, Auth>,
    controller: State<'_, AppController>,
) -> Result<(), AppNotice> {
    diag_info!("cmd:sign_out", "signing out");
    let mut runtime = controller.runtime.lock().await;
    if let Err(err) = runtime.stop(&app).await {
        diag_warn!("cmd:sign_out", "stop during sign_out failed: {err:?}");
    }
    if let Err(err) = runtime.forget_profiles() {
        diag_warn!("cmd:sign_out", "forget_profiles failed: {err:?}");
    }
    runtime.authenticated = false;
    runtime.publish(&app);
    drop(runtime);
    auth.session.logout().await
}

#[tauri::command]
pub fn clipboard(app: AppHandle, text: String) -> Result<(), AppNotice> {
    app.clipboard().write_text(text).map_err(|e| {
        diag_error!("cmd:clipboard", "write_text failed: {e}");
        AppNotice::KernelUnavailable
    })
}

#[tauri::command]
pub fn autostart(app: AppHandle, enabled: Option<bool>) -> Result<bool, AppNotice> {
    let manager = app.autolaunch();
    if let Some(enable) = enabled {
        let res = if enable {
            manager.enable()
        } else {
            manager.disable()
        };
        res.map_err(|e| AppNotice::LaunchAtLoginFailed {
            detail: e.to_string(),
        })?;
    }
    manager.is_enabled().map_err(|e| AppNotice::LaunchAtLoginFailed {
        detail: e.to_string(),
    })
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<UpdateInfo, AppNotice> {
    let updater = app.updater().map_err(|e| {
        diag_error!("updater", "failed to initialize updater: {e}");
        AppNotice::NetworkError {
            detail: String::new(),
        }
    })?;
    let update = updater.check().await.map_err(|e| {
        diag_error!("updater", "update check failed: {e}");
        AppNotice::NetworkError {
            detail: String::new(),
        }
    })?;
    Ok(match update {
        Some(u) => {
            diag_info!("updater", "update available version={}", u.version);
            UpdateInfo {
                available: true,
                version: Some(u.version),
                notes: u.body,
            }
        }
        None => {
            diag_info!("updater", "already up to date");
            UpdateInfo {
                available: false,
                version: None,
                notes: None,
            }
        }
    })
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), AppNotice> {
    use tauri::Emitter;
    diag_info!("updater", "starting update download and installation");
    let updater = app.updater().map_err(|e| {
        diag_error!("updater", "failed to initialize updater: {e}");
        AppNotice::NetworkError {
            detail: String::new(),
        }
    })?;
    let Some(update) = updater.check().await.map_err(|e| {
        diag_error!("updater", "re-check before install failed: {e}");
        AppNotice::NetworkError {
            detail: String::new(),
        }
    })?
    else {
        diag_info!("updater", "no update available during install_update");
        return Ok(());
    };

    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_none() {
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            _ => "amd64",
        };
        let ver = update.version.trim_start_matches('v');
        let url = format!(
            "https://releases.aurelixes.com/desktop/v{ver}/Aurelix_{ver}_{arch}.deb"
        );
        diag_info!(
            "updater",
            "non-AppImage Linux install detected; opening package download URL: {url}"
        );
        #[allow(deprecated)]
        app.shell().open(&url, None).map_err(|e| {
            diag_error!("updater", "failed to open download URL {url}: {e}");
            AppNotice::NetworkError {
                detail: String::new(),
            }
        })?;
        return Ok(());
    }

    let progress_app = app.clone();
    let mut downloaded: usize = 0;
    let cleanup_app = app.clone();
    update
        .download_and_install(
            move |chunk_len, content_len| {
                downloaded = downloaded.saturating_add(chunk_len);
                let _ = progress_app.emit(
                    "update-progress",
                    serde_json::json!({ "downloaded": downloaded, "total": content_len }),
                );
            },
            move || {
                diag_info!("updater", "download complete; running exit cleanup before install");
                exit_cleanup::run(&cleanup_app);
            },
        )
        .await
        .map_err(|e| {
            diag_error!("updater", "download_and_install failed: {e}");
            AppNotice::NetworkError {
                detail: String::new(),
            }
        })?;

    diag_info!("updater", "update installed successfully; restarting app");
    exit_cleanup::run(&app);
    app.restart();
}

#[tauri::command]
pub async fn open_data_dir(
    app: AppHandle,
    controller: State<'_, AppController>,
) -> Result<(), AppNotice> {
    let dir = {
        let runtime = controller.runtime.lock().await;
        runtime.dir.clone()
    };
    #[allow(deprecated)]
    app.shell()
        .open(dir.to_string_lossy().as_ref(), None)
        .map_err(|e| {
            diag_error!("cmd:open_data_dir", "failed to open {}: {e}", dir.display());
            AppNotice::KernelUnavailable
        })
}

#[tauri::command]
pub fn tray_labels(app: AppHandle, labels: BTreeMap<String, String>) {
    tray::set_labels(&app, labels);
}

#[tauri::command]
pub fn frontend_log(level: String, scope: String, message: String) {
    let lvl = match level.as_str() {
        "ERROR" => "ERROR",
        "WARN" => "WARN",
        _ => "INFO",
    };
    let scoped = format!("ui:{scope}");
    aurelix_shared::diag::emit(lvl, &scoped, format_args!("{message}"));
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    exit_cleanup::run(&app);
    app.exit(0);
}
