use crate::{install,runtime::{self,Runtime}};
use aurelix_shared::AppNotice;
use helper_client::SOCKET;
use std::{
    fs::{self,File,DirBuilder,OpenOptions},io,os::unix::{
        ffi::OsStrExt,fs::{DirBuilderExt,MetadataExt,FileTypeExt,OpenOptionsExt},io::AsRawFd
    },path::{Path,PathBuf},process::Command,sync::Arc,time::Duration
};
use tokio::{net::UnixListener,sync::{Mutex,Semaphore}};

const STATE:&str="/var/lib/aurelix-helper";
const LIB:&str="/usr/local/lib/aurelix-helper";
const DAEMON:&str="/usr/local/bin/aurelix-helper";
const UNIT:&str="/etc/systemd/system/aurelix-helper.service";
pub const TUN_DEVICE:&str="aurelix-tun";
const UNIT_TEXT:&str=r#"[Unit]
Description=Aurelix system network service
After=network.target

[Service]
Type=simple
ExecStart=/usr/local/bin/aurelix-helper serve
Restart=on-failure
RestartSec=2
KillMode=mixed
TimeoutStopSec=15
UMask=0077
NoNewPrivileges=yes
ProtectHome=yes
PrivateTmp=yes
Environment=PATH=/usr/sbin:/usr/bin:/sbin:/bin

[Install]
WantedBy=multi-user.target
"#;
fn secure_directory(path:&Path,mode:u32,private:bool)->io::Result<()>{
    if let Some(parent)=path.parent(){
        if parent!=path{secure_directory(parent,0o755,false)?;}
    }
    match DirBuilder::new().mode(mode).create(path){
        Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e)
    }
    let m=fs::symlink_metadata(path)?;
    if !m.is_dir() || m.uid()!=0 || m.mode() & 0o022 !=0 || (private && m.mode() & 0o077 !=0){return Err(io::ErrorKind::PermissionDenied.into())}
    Ok(())
}
pub fn state_dir()->io::Result<PathBuf>{let dir=Path::new(STATE);secure_directory(dir,0o700,true)?;Ok(dir.to_owned())}
pub fn kernel_path()->io::Result<PathBuf>{Ok(Path::new(LIB).join("aurelix-core"))}
pub fn controller()->io::Result<PathBuf>{Ok(mihomo_core::unix_controller::UnixController::helper()?.path().to_owned())}
pub fn takeover_dns(home:&Path)->io::Result<()>{system_proxy_core::dns::linux::takeover(home,TUN_DEVICE)}
pub fn restore_dns(home:&Path)->io::Result<()>{system_proxy_core::dns::linux::restore(home)}
pub struct Peer {pid:u32,start:u64}
fn start_time(pid:u32)->io::Result<u64>{
    let text=fs::read_to_string(format!("/proc/{pid}/stat"))?;
    text.rsplit_once(") ").and_then(|(_,fields)|fields.split_ascii_whitespace().nth(19)).and_then(|s|s.parse().ok()).ok_or(io::ErrorKind::InvalidData.into())
}
impl Peer{
    pub fn alive(&self)->Result<bool,AppNotice>{
        match start_time(self.pid){Ok(start)=>Ok(start==self.start),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(_)=>Err(AppNotice::KernelUnavailable)}
    }
}
fn systemctl(args:&[&str])->io::Result<()>{
    let s=Command::new("/usr/bin/systemctl").args(args).status()?;
    if s.success(){Ok(())}else{Err(io::Error::other(s.to_string()))}
}
fn stop_installed()->io::Result<()>{
    if Path::new(UNIT).exists(){systemctl(&["stop","aurelix-helper.service"])?;}
    Ok(())
}
fn install_geodata(geodata_dir:Option<&Path>,state:&Path){
    const MIN_BYTES:u64=64*1024;
    const MAX_BYTES:u64=64*1024*1024;
    let Some(dir)=geodata_dir else{return};
    for name in ["GeoSite.dat","GeoIP.dat"]{
        let src=dir.join(name);
        let Ok(meta)=fs::symlink_metadata(&src) else{continue};
        if !meta.is_file() || meta.len()<MIN_BYTES || meta.len()>MAX_BYTES{continue}
        if let Ok(mut file)=File::open(&src){
            let mut data=Vec::with_capacity(meta.len() as usize);
            if io::Read::read_to_end(&mut file,&mut data).is_ok(){
                let _=runtime::atomic_file(&state.join(name),&data);
            }
        }
    }
}
fn manage(installing:bool,geodata_dir:Option<PathBuf>)->io::Result<()>{
    let uid:u32=std::env::var("PKEXEC_UID").ok().and_then(|s|s.parse().ok()).filter(|u|*u!=0).ok_or(io::ErrorKind::PermissionDenied)?;
    let state=state_dir()?;
    let _lock=lock(&state.join("install.lock"))?;
    stop_installed()?;
    // Enables retrying uninstall after an interrupted shutdown.
    restore_dns(&state)?;
    if installing{
        secure_directory(Path::new(LIB),0o755,false)?;
        secure_directory(Path::new("/usr/local/bin"),0o755,false)?;
        let src=std::env::current_exe()?.with_file_name("aurelix-core");
        install::install_kernel(&src,&kernel_path()?)?;
        let _=install::remove(&Path::new(LIB).join("mihomo"));
        install::install_file(File::open("/proc/self/exe")?,Path::new(DAEMON))?;
        let fallback_geo=std::env::current_exe().ok().and_then(|p|p.parent().map(|d|d.join("resources")));
        install_geodata(geodata_dir.as_deref().or(fallback_geo.as_deref()),&state);
        runtime::atomic_file(&state.join("owner"),uid.to_string().as_bytes())?;
        runtime::atomic_file(Path::new(UNIT),UNIT_TEXT.as_bytes())?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable","--now","aurelix-helper.service"])
    }else{
        if Path::new(UNIT).exists(){systemctl(&["disable","aurelix-helper.service"])?;}
        install::remove(Path::new(UNIT))?;systemctl(&["daemon-reload"])?;
        install::remove(Path::new(DAEMON))?;install::remove(&kernel_path()?)?;
        let _=install::remove(&Path::new(LIB).join("mihomo"));
        install::remove(&state.join("owner"))?;
        install::remove(&state.join("active.yaml"))?;Ok(())
    }
}
fn lock(path:&Path)->io::Result<File>{
    let f=OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path)?;
    if unsafe{libc::flock(f.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}<0{return Err(io::Error::last_os_error())}Ok(f)
}
fn bind(owner:u32)->io::Result<UnixListener>{
    secure_directory(Path::new("/run"),0o755,false)?;
    match fs::symlink_metadata(SOCKET){
        Ok(m) if m.file_type().is_socket()=>fs::remove_file(SOCKET)?,
        Ok(_)=>return Err(io::ErrorKind::AlreadyExists.into()),Err(e) if e.kind()==io::ErrorKind::NotFound=>(),Err(e)=>return Err(e)
    }
    let socket=UnixListener::bind(SOCKET)?;
    let path=std::ffi::CString::new(Path::new(SOCKET).as_os_str().as_bytes())?;
    if unsafe{libc::chown(path.as_ptr(),owner,u32::MAX)}!=0{return Err(io::Error::last_os_error())}
    Ok(socket)
}
async fn serve()->io::Result<()>{
    let state_dir=state_dir()?;let _lock=lock(&state_dir.join("service.lock"))?;
    let owner:u32=fs::read_to_string(state_dir.join("owner"))?.parse().map_err(io::Error::other)?;
    let mut term=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let runtime=Arc::new(Mutex::new(Runtime::new()?));
    let slots=Arc::new(Semaphore::new(32));
    let socket=bind(owner)?;let mut interval=tokio::time::interval(Duration::from_secs(1));
    let result=loop{
        tokio::select!{
            _=term.recv()=>break Ok(()),
            _=interrupt.recv()=>break Ok(()),
            _=interval.tick()=>{if let Err(notice)=runtime.lock().await.reap(){eprintln!("reap: {notice:?}")}},
            accepted=socket.accept()=>{
                let (stream,_)=match accepted{Ok(pair)=>pair,Err(e)=>break Err(e)};
                let Ok(cred)=stream.peer_cred() else{continue};
                if cred.uid()!=owner{continue}
                let Some(pid)=cred.pid().and_then(|p|u32::try_from(p).ok()) else{continue};
                let Ok(start)=start_time(pid) else{continue};
                runtime::serve_connection(Box::pin(stream),Peer{pid,start},runtime.clone(),slots.clone());
            }
        }
    };
    let shutdown=runtime.lock().await.stop().map_err(|n|io::Error::other(format!("{n:?}")));
    install::remove(Path::new(SOCKET))?;shutdown?;result
}
pub fn main()->io::Result<()>{
    if unsafe{libc::geteuid()}!=0{return Err(io::ErrorKind::PermissionDenied.into())}
    unsafe{libc::umask(0o077)};
    match std::env::args().nth(1).as_deref(){
        Some("install")=>manage(true,std::env::args().nth(2).map(PathBuf::from)),
        Some("uninstall")=>manage(false,None),
        Some("serve")=>tokio::runtime::Runtime::new()?.block_on(serve()),
        _=>Err(io::ErrorKind::InvalidInput.into())
    }
}
