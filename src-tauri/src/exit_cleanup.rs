use crate::{controller::AppController, platform};
use aurelix_shared::{diag_info, diag_warn};
use helper_client::PrivilegedHelperClient;
use mihomo_core::process;
use std::{path::PathBuf, sync::atomic::Ordering};
use tauri::{AppHandle, Manager};

pub fn run(app: &AppHandle) {
    let Some(controller) = app.try_state::<AppController>() else {
        return;
    };
    if controller.exiting.swap(true, Ordering::AcqRel) {
        return;
    }

    let mut runtime = controller.runtime.try_lock().ok();
    let data_dir: PathBuf = runtime.as_ref().map(|rt| rt.dir.clone()).unwrap_or_else(|| {
        aurelix_shared::isolate_app_data_dir(
            app.path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("aurelix")),
        )
    });

    diag_info!("exit", "running synchronous exit cleanup");
    let should_restore_proxy = runtime.as_ref().map_or_else(
        || controller.owns_proxy.load(Ordering::Acquire),
        |rt| rt.state.system_proxy || rt.owns_proxy.load(Ordering::Acquire),
    );
    let proxy = if should_restore_proxy {
        platform::restore_proxy(&data_dir).map(|_| ())
    } else {
        Ok(())
    };
    if let Err(err) = &proxy {
        diag_warn!("exit", "restore_proxy failed: {err:?}");
    }
    let should_stop_helper = runtime.as_ref().map_or_else(
        || controller.owns_helper.load(Ordering::Acquire),
        |rt| {
            matches!(rt.kernel, Some(crate::kernel::Kernel::Helper))
                || rt.state.tun
                || rt.owns_helper.load(Ordering::Acquire)
        },
    );
    let helper = if should_stop_helper {
        PrivilegedHelperClient::stop_core_synchronously()
    } else {
        Ok(())
    };
    if let Err(err) = &helper {
        diag_warn!("exit", "stop helper core failed: {err:?}");
    }
    let core = if let Some(rt) = runtime.as_mut() {
        rt.process.stop()
    } else if controller.owns_user_core.load(Ordering::Acquire)
        && [process::CORE_PID_FILE, process::LEGACY_PID_FILE]
            .iter()
            .any(|name| data_dir.join(name).exists())
    {
        platform::sidecar().and_then(|exe| {
            process::recover_records(&data_dir, &exe, &data_dir.join("runtime.yaml"))
        })
    } else {
        Ok(())
    };
    if let Err(err) = &core {
        diag_warn!("exit", "user kernel process stop failed: {err}");
    }
    if proxy.is_ok() {
        controller.owns_proxy.store(false, Ordering::Release);
    }
    if helper.is_ok() {
        controller.owns_helper.store(false, Ordering::Release);
    }
    if core.is_ok() {
        controller.owns_user_core.store(false, Ordering::Release);
    }
    if proxy.is_ok()
        && helper.is_ok()
        && core.is_ok()
        && (!should_restore_proxy || !data_dir.join("proxy_snapshot.json").exists())
    {
        if let Some(rt) = runtime.as_mut() {
            if let Err(error) = rt.watchdog.disarm() {
                diag_warn!("watchdog", "disarm on exit failed: {error}");
            }
        }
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
