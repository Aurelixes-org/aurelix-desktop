use crate::controller::AppController;
use aurelix_shared::{diag_error, diag_info, AppNotice};
use std::{io::Write, path::Path, process::Command};
use tauri::{utils::config::BundleType, utils::platform::bundle_type, AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

#[derive(Clone, Copy)]
enum Package {
    #[cfg(target_os = "linux")]
    AppImage,
    #[cfg(target_os = "linux")]
    Deb,
    #[cfg(target_os = "linux")]
    Rpm,
    #[cfg(windows)]
    Nsis,
    #[cfg(windows)]
    Msi,
}

impl Package {
    fn current() -> Result<Self, AppNotice> {
        #[cfg(target_os = "linux")]
        match bundle_type() {
            Some(BundleType::Deb) => Ok(Self::Deb),
            Some(BundleType::Rpm) => Ok(Self::Rpm),
            Some(BundleType::AppImage) => Ok(Self::AppImage),
            None if std::env::var_os("APPIMAGE").is_some() => Ok(Self::AppImage),
            other => {
                diag_info!(
                    "updater",
                    "no update format for installation type {other:?}"
                );
                Err(AppNotice::UpdatePackageUnavailable)
            }
        }
        #[cfg(windows)]
        Ok(match bundle_type() {
            Some(BundleType::Msi) => Self::Msi,
            _ => Self::Nsis,
        })
    }

    fn suffix(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::AppImage => ".appimage",
            #[cfg(target_os = "linux")]
            Self::Deb => ".deb",
            #[cfg(target_os = "linux")]
            Self::Rpm => ".rpm",
            #[cfg(windows)]
            Self::Nsis => "-setup.exe",
            #[cfg(windows)]
            Self::Msi => ".msi",
        }
    }

    fn target(self) -> Option<String> {
        let format = match self {
            #[cfg(target_os = "linux")]
            Self::Deb => "deb",
            #[cfg(target_os = "linux")]
            Self::Rpm => "rpm",
            #[cfg(windows)]
            Self::Msi => "msi",
            _ => return None,
        };
        Some(format!(
            "{}-{}-{format}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    }
}

pub async fn check(app: &AppHandle) -> Result<Option<Update>, AppNotice> {
    let package = Package::current()?;
    let mut builder = app.updater_builder();
    if let Some(target) = package.target() {
        builder = builder.target(target);
    }
    let updater = builder
        .build()
        .map_err(|error| update_error("initialize updater", error))?;
    let update = updater.check().await.map_err(|error| {
        if matches!(error, Error::TargetNotFound(_) | Error::TargetsNotFound(_)) {
            diag_error!("updater", "check update failed: {error}");
            AppNotice::UpdatePackageUnavailable
        } else {
            update_error("check update", error)
        }
    })?;
    if let Some(update) = &update {
        if !update
            .download_url
            .path()
            .to_ascii_lowercase()
            .ends_with(package.suffix())
        {
            diag_error!(
                "updater",
                "update artifact does not match installed package {}",
                package.suffix()
            );
            return Err(AppNotice::UpdatePackageUnavailable);
        }
    }
    Ok(update)
}

pub async fn install(app: &AppHandle, controller: &AppController) -> Result<(), AppNotice> {
    controller.available()?;
    let Some(update) = check(app).await? else {
        return Ok(());
    };
    diag_info!(
        "updater",
        "downloading version {} in the app",
        update.version
    );
    let mut downloaded = 0usize;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded = downloaded.saturating_add(chunk);
                if let Err(error) = app.emit(
                    "update-progress",
                    serde_json::json!({"downloaded": downloaded, "total": total}),
                ) {
                    diag_error!("updater", "emit download progress failed: {error}");
                }
            },
            || {},
        )
        .await
        .map_err(|error| update_error("download and verify update", error))?;
    diag_info!(
        "updater",
        "update signature verified for version {}",
        update.version
    );

    let package = Package::current()?;
    match package {
        #[cfg(target_os = "linux")]
        Package::Deb | Package::Rpm => {
            handoff(app, controller, package, &update.version, &bytes).await
        }
        #[cfg(windows)]
        Package::Msi => handoff(app, controller, package, &update.version, &bytes).await,
        _ => {
            stop_connection(app, controller).await?;
            update
                .install(&bytes)
                .map_err(|error| update_error("launch update installer", error))?;
            app.restart();
        }
    }
}

async fn stop_connection(app: &AppHandle, controller: &AppController) -> Result<(), AppNotice> {
    let mut runtime = controller.runtime.lock().await;
    controller.available()?;
    if runtime.state.running || runtime.state.system_proxy || runtime.state.tun {
        diag_info!("updater", "restoring network settings before installation");
        runtime.stop(app).await?;
    }
    Ok(())
}

async fn handoff(
    app: &AppHandle,
    controller: &AppController,
    package: Package,
    version: &str,
    bytes: &[u8],
) -> Result<(), AppNotice> {
    // Ubuntu's confined App Center needs to read the verified local file from Downloads.
    #[cfg(target_os = "linux")]
    let directory = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|home| home.join("Downloads")));
    #[cfg(windows)]
    let directory = app.path().app_cache_dir();
    let directory = directory.map_err(|error| update_error("resolve installer storage", error))?;
    let staged = (|| -> std::io::Result<_> {
        std::fs::create_dir_all(&directory)?;
        let folder = tempfile::Builder::new()
            .prefix("Aurelix-update-")
            .tempdir_in(directory)?;
        let path = folder
            .path()
            .join(format!("Aurelix-{version}{}", package.suffix()));
        let mut file = std::fs::File::create_new(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok((folder, path))
    })()
    .map_err(|error| update_error("save verified installer", error))?;
    let (folder, path) = staged;
    let Some(mut installer) = system_installer(package, &path) else {
        diag_error!(
            "updater",
            "no system installer available for {}",
            package.suffix()
        );
        return Err(AppNotice::UpdateInstallerUnavailable);
    };

    stop_connection(app, controller).await?;
    let mut child = installer
        .spawn()
        .map_err(|error| update_error("open system installer", error))?;
    // The graphical installer can open the file asynchronously after this app exits.
    let installer_dir = folder.keep();
    diag_info!("updater", "handed off verified installer from {}", installer_dir.display());
    tauri::async_runtime::spawn_blocking(move || match child.wait() {
        Ok(status) if !status.success() => {
            diag_info!("updater", "system installer exited with {status}")
        }
        Err(error) => diag_error!("updater", "wait for system installer failed: {error}"),
        Ok(_) => (),
    });
    app.exit(0);
    Ok(())
}

#[cfg(target_os = "linux")]
fn system_installer(package: Package, path: &Path) -> Option<Command> {
    for (program, argument) in [
        ("/snap/bin/snap-store", None),
        ("/usr/bin/gnome-software", Some("--local-filename")),
        ("/usr/bin/plasma-discover", Some("--local-filename")),
        ("/usr/bin/gdebi-gtk", None),
    ] {
        if !Path::new(program).is_file()
            || (matches!(package, Package::Rpm)
                && matches!(program, "/snap/bin/snap-store" | "/usr/bin/gdebi-gtk"))
        {
            continue;
        }
        let mut installer = Command::new(program);
        if let Some(argument) = argument {
            installer.arg(argument);
        }
        if program == "/snap/bin/snap-store" {
            installer.arg(url::Url::from_file_path(path).ok()?.as_str());
        } else {
            installer.arg(path);
        }
        return Some(installer);
    }
    None
}

#[cfg(windows)]
fn system_installer(_package: Package, path: &Path) -> Option<Command> {
    let executable = std::path::PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32")
        .join("msiexec.exe");
    if !executable.is_file() {
        return None;
    }
    let mut installer = Command::new(executable);
    installer.arg("/i").arg(path);
    Some(installer)
}

fn update_error(context: &str, error: impl std::fmt::Display) -> AppNotice {
    diag_error!("updater", "{context} failed: {error}");
    AppNotice::UpdateFailed
}
