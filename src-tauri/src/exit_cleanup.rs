use crate::{controller::AppController, platform};
use aurelix_shared::{diag_info, diag_warn};
use helper_client::PrivilegedHelperClient;
use mihomo_core::process::MihomoProcessManager;
use std::{path::PathBuf, sync::atomic::Ordering};
use tauri::{AppHandle, Manager};

pub fn run(app: &AppHandle) {
    let Some(controller) = app.try_state::<AppController>() else {
        return;
    };
    if controller.exiting.swap(true, Ordering::AcqRel) {
        return;
    }

    let data_dir: PathBuf = controller
        .runtime
        .try_lock()
        .map(|rt| rt.dir.clone())
        .unwrap_or_else(|_| {
            app.path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("aurelix"))
        });

    diag_info!("exit", "running synchronous exit cleanup");
    if let Err(err) = platform::restore_proxy(&data_dir) {
        diag_warn!("exit", "restore_proxy failed: {err:?}");
    }
    if let Err(err) = PrivilegedHelperClient::stop_mihomo_synchronously() {
        diag_warn!("exit", "stop_mihomo_synchronously failed: {err:?}");
    }
    if let Err(err) = MihomoProcessManager::new(data_dir.join("kernel.pid.json")).stop() {
        diag_warn!("exit", "user kernel process stop failed: {err}");
    }

    controller.exit_ready.store(true, Ordering::Release);
    diag_info!("exit", "exit cleanup complete");
}

pub fn spawn_signal_handlers(app: AppHandle) {
    let ctrl_c_app = app.clone();
    tauri::async_runtime::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            run(&ctrl_c_app);
            ctrl_c_app.exit(0);
        }
    });

    #[cfg(target_os = "linux")]
    {
        let term_app = app.clone();
        tauri::async_runtime::spawn(async move {
            use tokio::signal::unix::{signal, SignalKind};
            if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
                if sigterm.recv().await.is_some() {
                    run(&term_app);
                    term_app.exit(0);
                }
            }
        });
    }

    #[cfg(windows)]
    {
        let close_app = app;
        tauri::async_runtime::spawn(async move {
            if let Ok(mut ctrl_close) = tokio::signal::windows::ctrl_close() {
                if ctrl_close.recv().await.is_some() {
                    run(&close_app);
                    close_app.exit(0);
                }
            }
        });
    }
}
