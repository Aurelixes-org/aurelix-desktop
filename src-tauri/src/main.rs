#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "linux"))]
mod auth;
#[cfg(any(windows, target_os = "linux"))]
mod commands;
#[cfg(any(windows, target_os = "linux"))]
mod controller;
#[cfg(any(windows, target_os = "linux"))]
mod exit_cleanup;
#[cfg(any(windows, target_os = "linux"))]
mod kernel;
#[cfg(any(windows, target_os = "linux"))]
mod platform;
#[cfg(any(windows, target_os = "linux"))]
mod state;
#[cfg(any(windows, target_os = "linux"))]
mod tray;

#[cfg(any(windows, target_os = "linux"))]
fn main() {
    use aurelix_shared::{diag_error, diag_info, diag_warn};
    use controller::AppController;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use tauri::{Emitter, Manager, RunEvent, WindowEvent};
    use tauri_plugin_deep_link::DeepLinkExt;

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(auth::Auth::new().expect("auth initialization"))
        .manage(tray::TrayLabels::default())
        .invoke_handler(tauri::generate_handler![
            auth::has_session,
            auth::password_login,
            auth::device,
            auth::oauth,
            auth::portal,
            commands::desktop_state,
            commands::account,
            commands::devices,
            commands::connect,
            commands::disconnect,
            commands::set_preferences,
            commands::sync_plan,
            commands::unbind_device,
            commands::proxies,
            commands::select_proxy,
            commands::toggle_favorite,
            commands::probe,
            commands::watch_connections,
            commands::close_connection,
            commands::close_all_connections,
            commands::helper_install,
            commands::sign_out,
            commands::clipboard,
            commands::autostart,
            commands::check_update,
            commands::install_update,
            commands::open_data_dir,
            commands::tray_labels,
            commands::frontend_log,
            commands::quit,
        ])
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let controller = AppController::open(data_dir)?;
            app.manage(controller);

            let handle = app.handle().clone();
            tray::init(&handle)?;

            let dl_handle = handle.clone();
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    tauri::async_runtime::spawn(auth::callback(dl_handle.clone(), url));
                }
            });

            exit_cleanup::spawn_signal_handlers(handle.clone());

            // Startup stale proxy / orphan process / helper recovery
            let recover_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let controller = recover_handle.state::<AppController>();
                let mut runtime = controller.runtime.lock().await;
                if let Err(err) = runtime.recover(&recover_handle).await {
                    diag_error!("startup", "startup recovery failed: {err:?}");
                    let _ = recover_handle.emit("notice", err);
                }
            });

            // 30-second active-connection guard heartbeat
            let guard_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(30));
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    let controller = guard_handle.state::<AppController>();
                    if controller.exiting.load(Ordering::Acquire) {
                        break;
                    }
                    let mut runtime = controller.runtime.lock().await;
                    if runtime.state.running {
                        if let Err(err) = runtime.review(&guard_handle).await {
                            diag_warn!("heartbeat", "30s guard review failed: {err:?}");
                        }
                    }
                }
            });

            // Hourly silent subscription auto-sync with hot-reload
            let sync_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(3600));
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    let controller = sync_handle.state::<AppController>();
                    if controller.exiting.load(Ordering::Acquire) {
                        break;
                    }
                    let mut runtime = controller.runtime.lock().await;
                    if runtime.authenticated {
                        if let Some(plan_id) = runtime.state.prefs.active_plan_id {
                            diag_info!("hourly-sync", "running hourly sync for plan {plan_id}");
                            if let Err(err) = runtime.sync(&sync_handle, plan_id).await {
                                diag_error!("hourly-sync", "hourly sync failed for plan {plan_id}: {err:?}");
                            }
                        }
                    }
                }
            });

            // Automatic update check on startup (after 5s delay) and every 24h when auto_updates is enabled
            let update_handle = handle;
            tauri::async_runtime::spawn(async move {
                use tauri_plugin_updater::UpdaterExt;
                tokio::time::sleep(Duration::from_secs(5)).await;
                let mut ticker = tokio::time::interval(Duration::from_secs(86_400));
                loop {
                    ticker.tick().await;
                    let controller = update_handle.state::<AppController>();
                    if controller.exiting.load(Ordering::Acquire) {
                        break;
                    }
                    let enabled = controller.runtime.lock().await.state.prefs.auto_updates;
                    if !enabled {
                        continue;
                    }
                    match update_handle.updater() {
                        Ok(updater) => match updater.check().await {
                            Ok(Some(u)) => {
                                diag_info!("updater", "auto-check found update version={}", u.version);
                                let _ = update_handle.emit(
                                    "update-available",
                                    commands::UpdateInfo {
                                        available: true,
                                        version: Some(u.version),
                                        notes: u.body,
                                    },
                                );
                            }
                            Ok(None) => diag_info!("updater", "auto-check: already up to date"),
                            Err(err) => diag_warn!("updater", "auto-check failed: {err}"),
                        },
                        Err(err) => diag_warn!("updater", "auto-check updater init failed: {err}"),
                    }
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Focused(true) => {
                let handle = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    let Some(controller) = handle.try_state::<AppController>() else {
                        return;
                    };
                    if controller.exiting.load(Ordering::Acquire) {
                        return;
                    }
                    let mut runtime = controller.runtime.lock().await;
                    if runtime.authenticated && runtime.focus_due() {
                        if let Err(err) = runtime.review(&handle).await {
                            diag_warn!("focus", "window-focus review failed: {err:?}");
                        }
                    }
                });
            }
            WindowEvent::CloseRequested { api, .. } => {
                let exiting = window
                    .app_handle()
                    .try_state::<AppController>()
                    .is_some_and(|c| c.exiting.load(Ordering::Acquire));
                if !exiting {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("desktop runtime failed");

    app.run(|handle, event| {
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            exit_cleanup::run(handle);
        }
    });
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    std::process::exit(1)
}
