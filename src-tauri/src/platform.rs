use aurelix_shared::{diag_error,diag_info,diag_warn,AppNotice,ProxyMode};
use mihomo_core::{MihomoConfigBuilder,LocalController};
use std::{fs,io::{self,Write},path::{Path,PathBuf}};
use tauri::{AppHandle,Manager};
use tempfile::NamedTempFile;
use crate::state::Preferences;

const GEODATA_FILES: &[&str] = &["GeoSite.dat", "GeoIP.dat"];
const MIN_GEODATA_BYTES: u64 = 64 * 1024;

pub fn geodata_dir(app: &AppHandle) -> Option<PathBuf> {
    let resource_dir = app.path().resource_dir().ok();
    let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
    let candidates = [
        resource_dir.as_ref().map(|d| d.join("resources")),
        resource_dir,
        Some(dev_dir),
    ];
    candidates.into_iter().flatten().find(|dir| {
        GEODATA_FILES.iter().all(|name| {
            fs::metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && m.len() >= MIN_GEODATA_BYTES)
        })
    })
}

pub fn ensure_geodata(app: &AppHandle, target_dir: &Path) {
    let resource_dir = app.path().resource_dir().ok();
    let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
    for name in GEODATA_FILES {
        let dest = target_dir.join(name);
        let valid = fs::metadata(&dest)
            .map(|m| m.is_file() && m.len() >= MIN_GEODATA_BYTES)
            .unwrap_or(false);
        if valid {
            continue;
        }
        let candidates = [
            resource_dir.as_ref().map(|d| d.join("resources").join(name)),
            resource_dir.as_ref().map(|d| d.join(name)),
            Some(dev_dir.join(name)),
        ];
        let Some(src) = candidates
            .into_iter()
            .flatten()
            .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() >= MIN_GEODATA_BYTES))
        else {
            diag_warn!("geodata", "bundled {name} not found; kernel will download it if needed");
            continue;
        };
        let copy = || -> io::Result<u64> {
            let mut src_file = fs::File::open(&src)?;
            let mut tmp = NamedTempFile::new_in(target_dir)?;
            let n = io::copy(&mut src_file, &mut tmp)?;
            tmp.as_file().sync_all()?;
            tmp.persist(&dest).map_err(|e| e.error)?;
            Ok(n)
        };
        match copy() {
            Ok(bytes) => diag_info!(
                "geodata",
                "installed bundled {name} ({bytes} bytes) from {} to {}",
                src.display(),
                dest.display()
            ),
            Err(err) => diag_error!(
                "geodata",
                "failed to copy bundled {name} from {} to {}: {err}",
                src.display(),
                dest.display()
            ),
        }
    }
}

pub fn sidecar()->io::Result<PathBuf>{
    let exe=std::env::current_exe()?;
    let sibling=exe.with_file_name(if cfg!(windows){"aurelix-core.exe"}else{"aurelix-core"});
    sibling.canonicalize().map_err(|e|{
        diag_error!("platform","sidecar binary not found at {}: {e}",sibling.display());
        e
    })
}
pub fn restore_proxy(dir:&Path)->Result<bool,AppNotice>{
    if !dir.join("proxy_snapshot.json").exists(){return Ok(false)}
    diag_info!("proxy","restoring system proxy from snapshot");
    #[cfg(target_os="linux")]
    let adapter=system_proxy_core::linux::LinuxSystemProxy::detect(dir.to_owned());
    #[cfg(windows)]
    let adapter=system_proxy_core::windows::WindowsSystemProxy::open(dir.to_owned());
    adapter.and_then(|a|a.restore_for_owner(std::process::id())).map_err(|e|proxy_error("restore",e))
}
pub fn enable_proxy(dir:&Path,port:u16)->Result<(),AppNotice>{
    diag_info!("proxy","enabling system proxy on 127.0.0.1:{port}");
    #[cfg(target_os="linux")]
    let adapter=system_proxy_core::linux::LinuxSystemProxy::detect(dir.to_owned());
    #[cfg(windows)]
    let adapter=system_proxy_core::windows::WindowsSystemProxy::open(dir.to_owned());
    adapter.and_then(|a|a.enable(port)).map_err(|e|proxy_error("enable",e))
}
fn proxy_error(action:&str,e:io::Error)->AppNotice{
    diag_error!("proxy","system proxy {action} failed: {e}");
    AppNotice::SystemProxyFailed{detail:e.raw_os_error().map(|n|n.to_string()).unwrap_or_default()}
}
pub fn write_config(profile:&str,prefs:&Preferences,custom_rules:&[aurelix_shared::rules::CustomRule],directory:&Path)->Result<PathBuf,AppNotice>{
    #[cfg(target_os="linux")]
    let (endpoint,controller);
    #[cfg(target_os="linux")]
    let protected=mihomo_core::unix_controller::UnixController::user().map_err(|e|{diag_error!("platform","unix controller dir setup failed: {e}");AppNotice::KernelUnavailable})?;
    #[cfg(target_os="linux")]
    {endpoint=protected.path().to_owned();controller=LocalController::Unix(&protected);}
    #[cfg(windows)]
    let pipe=mihomo_core::windows_identity::controller_pipe().map_err(|e|{diag_error!("platform","windows controller pipe setup failed: {e}");AppNotice::KernelUnavailable})?;
    #[cfg(windows)]
    let (endpoint,controller)=(PathBuf::from(&pipe),LocalController::Pipe(&pipe));
    let builder=MihomoConfigBuilder{port:prefs.port,allow_lan:prefs.allow_lan,mode:prefs.mode,log_level:&prefs.log_level,controller,tun:false,custom_rules};
    let yaml=builder.build(profile).map_err(|e|{diag_error!("platform","failed to build runtime.yaml: {e:?}");e})?;
    let persist=||->io::Result<()>{
        let mut tmp=NamedTempFile::new_in(directory)?;
        tmp.write_all(yaml.as_bytes())?;tmp.as_file().sync_all()?;tmp.persist(directory.join("runtime.yaml"))?;Ok(())
    };
    persist().map_err(|e|{diag_error!("platform","failed to write runtime.yaml: {e}");AppNotice::InvalidConfigYAML})?;
    Ok(endpoint)
}
pub fn mode_id(mode:ProxyMode)->&'static str{
    match mode {ProxyMode::Global=>"global",ProxyMode::Direct=>"direct",_=>"rule"}
}
