use aurelix_shared::{AppNotice,ProxyMode};
use mihomo_core::{MihomoConfigBuilder,LocalController};
use std::{io::{self,Write},path::{Path,PathBuf}};
use tempfile::NamedTempFile;
use crate::state::Preferences;

pub fn sidecar()->io::Result<PathBuf>{
    let exe=std::env::current_exe()?;
    let sibling=exe.with_file_name(if cfg!(windows){"mihomo.exe"}else{"mihomo"});
    sibling.canonicalize()
}
pub fn restore_proxy(dir:&Path)->Result<(),AppNotice>{
    if !dir.join("proxy_snapshot.json").exists(){return Ok(())}
    #[cfg(target_os="linux")]
    let adapter=system_proxy_core::linux::LinuxSystemProxy::detect(dir.to_owned());
    #[cfg(windows)]
    let adapter=system_proxy_core::windows::WindowsSystemProxy::open(dir.to_owned());
    adapter.and_then(|a|a.restore()).map_err(proxy_error)
}
pub fn enable_proxy(dir:&Path,port:u16)->Result<(),AppNotice>{
    #[cfg(target_os="linux")]
    let adapter=system_proxy_core::linux::LinuxSystemProxy::detect(dir.to_owned());
    #[cfg(windows)]
    let adapter=system_proxy_core::windows::WindowsSystemProxy::open(dir.to_owned());
    adapter.and_then(|a|a.enable(port)).map_err(proxy_error)
}
fn proxy_error(e:io::Error)->AppNotice{
    AppNotice::SystemProxyFailed{detail:e.raw_os_error().map(|n|n.to_string()).unwrap_or_default()}
}
pub fn write_config(profile:&str,prefs:&Preferences,directory:&Path)->Result<PathBuf,AppNotice>{
    #[cfg(target_os="linux")]
    let (endpoint,controller);
    #[cfg(target_os="linux")]
    let protected=mihomo_core::unix_controller::UnixController::user().map_err(|_|AppNotice::KernelUnavailable)?;
    #[cfg(target_os="linux")]
    {endpoint=protected.path().to_owned();controller=LocalController::Unix(&protected);}
    #[cfg(windows)]
    let pipe=mihomo_core::windows_identity::controller_pipe().map_err(|_|AppNotice::KernelUnavailable)?;
    #[cfg(windows)]
    let (endpoint,controller)=(PathBuf::from(&pipe),LocalController::Pipe(&pipe));
    let builder=MihomoConfigBuilder{port:prefs.port,allow_lan:prefs.allow_lan,mode:prefs.mode,log_level:&prefs.log_level,controller,tun:false};
    let yaml=builder.build(profile)?;
    let persist=||->io::Result<()>{
        let mut tmp=NamedTempFile::new_in(directory)?;
        tmp.write_all(yaml.as_bytes())?;tmp.as_file().sync_all()?;tmp.persist(directory.join("runtime.yaml"))?;Ok(())
    };
    persist().map_err(|_|AppNotice::InvalidConfigYAML)?;
    Ok(endpoint)
}
pub fn mode_id(mode:ProxyMode)->&'static str{
    match mode {ProxyMode::Global=>"global",ProxyMode::Direct=>"direct",_=>"rule"}
}
