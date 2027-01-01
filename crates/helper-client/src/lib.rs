use aurelix_shared::{diag_error, diag_info, diag_warn, AppNotice, ProxyMode};
use serde::{Deserialize,Serialize};
use serde_json::Value;
use std::{io, path::PathBuf, pin::Pin, time::Duration};
use tokio::io::{AsyncBufRead,AsyncBufReadExt,AsyncRead,AsyncWrite,AsyncWriteExt,BufReader};
use uuid::Uuid;

pub const HELPER_PROTOCOL_VERSION: u32 = 2;

pub fn is_compatible_status(status: &Value) -> bool {
    status["crashRecovery"].as_bool() == Some(true)
        && status["protocolVersion"]
            .as_u64()
            .is_some_and(|version| version >= u64::from(HELPER_PROTOCOL_VERSION))
}

#[derive(Serialize,Deserialize,Clone)]
#[serde(rename_all="camelCase")]
pub struct StartOptions{
    pub profile:String,
    pub port:u16,
    pub allow_lan:bool,
    pub mode:ProxyMode,
    pub log_level:String,
    #[serde(default)]
    pub tun:bool,
    #[serde(default)]
    pub custom_rules:Vec<aurelix_shared::rules::CustomRule>,
}

#[derive(Serialize,Deserialize,Copy,Clone,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum Feed{Traffic,Connections,Logs}

#[derive(Serialize,Deserialize)]
#[serde(tag="command",rename_all="camelCase",deny_unknown_fields)]
pub enum Request{
    Ping,Status,
    #[serde(alias = "startMihomo")]
    StartCore(StartOptions),
    Reload(StartOptions),StopCore,
    #[serde(rename = "stopMihomo")]
    StopLegacyCore,
    RecoverOwner{pid:u32},
    Version,Proxies,Connections,SetMode{mode:ProxyMode},SetTun{enable:bool},Select{group:String,node:String},CloseConnections{id:Option<Uuid>},Subscribe{feed:Feed}
}

#[derive(Serialize,Deserialize)]
pub struct Response {pub result:Result<Value,AppNotice>}

pub const SERVICE_NAME:&str="AurelixHelper";
pub const SOCKET:&str="/run/aurelix-helper.sock";
pub const PIPE:&str=r"\\.\pipe\aurelix-helper";
pub const MAX_FRAME:usize=16*1024*1024;

pub async fn read_frame<R:AsyncBufRead+Unpin>(reader:&mut R)->io::Result<Vec<u8>>{
    let mut frame=Vec::new();
    loop{
        let buf=reader.fill_buf().await?;
        if buf.is_empty(){return Err(io::ErrorKind::UnexpectedEof.into())}
        let newline=buf.iter().position(|b|*b==b'\n');
        let size=newline.unwrap_or(buf.len());
        if size>MAX_FRAME-frame.len(){return Err(io::ErrorKind::InvalidData.into())}
        frame.extend_from_slice(&buf[..size]);
        reader.consume(size+usize::from(newline.is_some()));
        if newline.is_some(){return Ok(frame)}
    }
}

pub async fn write_frame<W:AsyncWrite+Unpin,T:Serialize>(writer:&mut W,value:&T)->io::Result<()>{
    let mut data=serde_json::to_vec(value)?;
    if data.len()>MAX_FRAME{return Err(io::ErrorKind::InvalidInput.into())}
    data.push(b'\n');writer.write_all(&data).await?;writer.flush().await
}

pub trait Duplex: AsyncRead+AsyncWrite+Unpin+Send{}
impl<T:AsyncRead+AsyncWrite+Unpin+Send> Duplex for T{}
pub type Stream=Pin<Box<dyn Duplex>>;
#[cfg(windows)]
mod windows;

async fn connect()->io::Result<Stream>{
    #[cfg(target_os="linux")]
    {
        let socket=tokio::net::UnixStream::connect(SOCKET).await?;
        if socket.peer_cred()?.uid()!=0{return Err(io::ErrorKind::PermissionDenied.into())}
        Ok(Box::pin(socket))
    }
    #[cfg(windows)]
    {Ok(Box::pin(windows::connect()?))}
    #[cfg(not(any(target_os="linux",windows)))]
    {Err(io::ErrorKind::Unsupported.into())}
}

pub struct PrivilegedHelperClient;
impl PrivilegedHelperClient{
    async fn begin(request:Request)->Result<(Value,BufReader<Stream>),AppNotice>{
        let mut socket=connect().await.map_err(|e|{diag_warn!("helper-client","connect failed: {e}");AppNotice::TunHelperRequired})?;
        write_frame(&mut socket,&request).await.map_err(|e|{diag_error!("helper-client","write_frame failed: {e}");AppNotice::HelperDaemonDidNotStart})?;
        let mut reader=BufReader::new(socket);
        let frame=read_frame(&mut reader).await.map_err(|e|{diag_error!("helper-client","read_frame failed: {e}");AppNotice::HelperDaemonDidNotStart})?;
        let reply:Response=serde_json::from_slice(&frame).map_err(|e|{diag_error!("helper-client","decode response failed: {e}");AppNotice::HelperDaemonDidNotStart})?;
        Ok((reply.result?,reader))
    }
    pub async fn call(request:Request)->Result<Value,AppNotice>{
        tokio::time::timeout(Duration::from_secs(35),Self::begin(request)).await.map_err(|_|{diag_error!("helper-client","call timed out after 35s");AppNotice::HelperDaemonDidNotStart})?.map(|(v,_)|v)
    }
    pub async fn subscribe(feed:Feed)->Result<BufReader<Stream>,AppNotice>{
        tokio::time::timeout(Duration::from_secs(5),Self::begin(Request::Subscribe{feed})).await.map_err(|_|{diag_error!("helper-client","subscribe timed out after 5s");AppNotice::KernelNotReady})?.map(|(_,stream)|stream)
    }
    pub fn stop_core_synchronously()->Result<(),AppNotice>{
        // Safe even when called by an exit callback already on the async runtime.
        std::thread::spawn(||{
            let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e|{diag_error!("helper-client","build sync rt failed: {e}");AppNotice::HelperDaemonDidNotStart})?;
            rt.block_on(async{tokio::time::timeout(Duration::from_secs(1),Self::call(Request::StopCore)).await.map_err(|_|{diag_warn!("helper-client","stop helper core timed out");AppNotice::HelperDaemonDidNotStart})?.map(|_|())})
        }).join().map_err(|_|{diag_error!("helper-client","synchronous core cleanup thread panicked");AppNotice::HelperDaemonDidNotStart})?
    }
}
pub struct HelperServiceManager;
impl HelperServiceManager{
    pub async fn install(geodata_dir:Option<PathBuf>)->Result<(),AppNotice>{
        diag_info!("helper-client","installing helper service (geodata_dir={geodata_dir:?})");
        Self::manage(true,geodata_dir).await?;
        for _ in 0..40{
            if PrivilegedHelperClient::call(Request::Ping).await.is_ok(){
                diag_info!("helper-client","helper service ping succeeded");
                return Ok(())
            }
            tokio::time::sleep(Duration::from_millis(125)).await;
        }
        diag_error!("helper-client","helper service did not respond to ping after install");
        Err(AppNotice::HelperDaemonDidNotStart)
    }
    pub async fn uninstall()->Result<(),AppNotice>{
        diag_info!("helper-client","uninstalling helper service");
        Self::manage(false,None).await
    }
    async fn manage(install:bool,geodata_dir:Option<PathBuf>)->Result<(),AppNotice>{
        tokio::task::spawn_blocking(move||manage(install,geodata_dir)).await.map_err(|e|{diag_error!("helper-client","manage join failed: {e}");AppNotice::HelperDaemonDidNotStart})?
            .map_err(|e|{
                diag_error!("helper-client","manage(install={install}) failed: {e}");
                AppNotice::HelperInstallFailed{detail:e.raw_os_error().map(|n|n.to_string()).unwrap_or_default()}
            })
    }
}
fn sidecar()->io::Result<PathBuf>{
    let app=std::env::current_exe()?;
    let helper=app.with_file_name(if cfg!(windows){"aurelix-helper.exe"}else{"aurelix-helper"});
    if !helper.exists(){
        diag_error!("helper-client","helper binary not found at {}",helper.display());
        return Err(io::Error::new(io::ErrorKind::NotFound,format!("helper binary not found at {}",helper.display())));
    }
    Ok(helper)
}
fn manage(install:bool,geodata_dir:Option<PathBuf>)->io::Result<()>{
    let helper=sidecar()?;
    let action=if install{"install"}else{"uninstall"};
    diag_info!("helper-client","executing elevated helper {} {action}",helper.display());
    #[cfg(target_os="linux")]
    {
        let mut cmd=std::process::Command::new("/usr/bin/pkexec");
        cmd.arg(&helper).arg(action);
        if install{
            if let Some(dir)=geodata_dir{cmd.arg(dir);}
        }
        let status=cmd.status()?;
        if status.success(){Ok(())}else{
            diag_error!("helper-client","pkexec {} {action} exited with {status}",helper.display());
            Err(io::Error::from_raw_os_error(status.code().unwrap_or(1)))
        }
    }
    #[cfg(windows)]
    {windows::elevate(&helper,action,geodata_dir.as_deref())}
    #[cfg(not(any(target_os="linux",windows)))]
    {let _=(helper,action,geodata_dir);Err(io::ErrorKind::Unsupported.into())}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[tokio::test]
    async fn framing_preserves_pipelined_lines_and_escapes_multiline(){
        let (mut client,server)=tokio::io::duplex(1024);
        write_frame(&mut client,&serde_json::json!({"profile":"a\nb"})).await.unwrap();
        write_frame(&mut client,&Request::Ping).await.unwrap();
        let mut reader=BufReader::new(server);
        let first:Value=serde_json::from_slice(&read_frame(&mut reader).await.unwrap()).unwrap();
        assert_eq!(first["profile"],"a\nb");
        assert!(matches!(serde_json::from_slice(&read_frame(&mut reader).await.unwrap()),Ok(Request::Ping)));
    }

    #[test]
    fn start_options_ignores_unknown_future_fields(){
        let payload = serde_json::json!({
            "command": "startCore",
            "profile": "proxies: []",
            "port": 7890,
            "allowLan": false,
            "mode": "rule",
            "logLevel": "info",
            "tun": true,
            "customRules": [],
            "futureOption": {"nested": true}
        });
        let req: Request = serde_json::from_value(payload).unwrap();
        assert!(matches!(req, Request::StartCore(opts) if opts.tun && opts.port == 7890));
    }

    #[test]
    fn is_compatible_status_requires_crash_recovery_and_protocol_version(){
        assert!(!is_compatible_status(&serde_json::json!({
            "running": false,
            "tun": false,
            "crashRecovery": true
        })));
        assert!(!is_compatible_status(&serde_json::json!({
            "running": false,
            "tun": false,
            "crashRecovery": true,
            "protocolVersion": HELPER_PROTOCOL_VERSION - 1
        })));
        assert!(!is_compatible_status(&serde_json::json!({
            "running": false,
            "tun": false,
            "crashRecovery": false,
            "protocolVersion": HELPER_PROTOCOL_VERSION
        })));
        assert!(is_compatible_status(&serde_json::json!({
            "running": false,
            "tun": false,
            "crashRecovery": true,
            "protocolVersion": HELPER_PROTOCOL_VERSION
        })));
        assert!(is_compatible_status(&serde_json::json!({
            "running": true,
            "tun": true,
            "crashRecovery": true,
            "protocolVersion": HELPER_PROTOCOL_VERSION + 1
        })));
    }
}
