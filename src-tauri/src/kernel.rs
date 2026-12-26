use crate::{platform, state::Preferences};
use aurelix_shared::{diag_error,diag_warn,AppNotice,ProxyMode};
use helper_client::{Feed as HelperFeed, PrivilegedHelperClient as Helper,Request,StartOptions};
use http::Method;
use mihomo_core::client::{Feed,MihomoClient};
use percent_encoding::{utf8_percent_encode,NON_ALPHANUMERIC};
use serde_json::{json,Value};
use std::{path::PathBuf,time::Duration};
use tauri::{AppHandle,Emitter};
use tokio::{io::AsyncBufReadExt,task::JoinHandle};
use futures_util::StreamExt;
use uuid::Uuid;

#[derive(Clone)]
pub enum Kernel{User(PathBuf),Helper}
impl Kernel{
    pub async fn set_mode(&self, mode: ProxyMode) -> Result<(), AppNotice> {
        match self {
            Self::User(endpoint) => {
                let body = json!({"mode": mode}).to_string();
                MihomoClient { endpoint: endpoint.clone() }
                    .request(Method::PATCH, "/configs", body.into()).await?;
            }
            Self::Helper => { Helper::call(Request::SetMode { mode }).await?; }
        }
        Ok(())
    }

    pub async fn ensure_global_proxy(&self, proxies: &Value, groups: &[mihomo_core::Group]) -> Result<(), AppNotice> {
        if let Some(target) = mihomo_core::global_proxy_target(&proxies["proxies"]["GLOBAL"], groups) {
            aurelix_shared::diag_info!("proxy-mode", "set default GLOBAL selector to {target:?}");
            self.select("GLOBAL", target).await?;
        }
        Ok(())
    }

    pub async fn select(&self,group:&str,node:&str)->Result<(),AppNotice>{
        match self{
            Self::User(endpoint)=>{
                let path=format!("/proxies/{}",utf8_percent_encode(group,NON_ALPHANUMERIC));
                MihomoClient{endpoint:endpoint.clone()}.request(Method::PUT,&path,json!({"name":node}).to_string().into()).await?;
            }
            Self::Helper=>{Helper::call(Request::Select{group:group.to_owned(),node:node.to_owned()}).await?;}
        }Ok(())
    }
    pub async fn proxies(&self)->Result<Value,AppNotice>{
        match self{
            Self::User(endpoint)=>{
                let data=MihomoClient{endpoint:endpoint.clone()}.request(Method::GET,"/proxies",Default::default()).await?;
                serde_json::from_slice(&data).map_err(|e|{diag_error!("kernel","decode /proxies failed: {e}");AppNotice::KernelNotReady})
            }
            Self::Helper=>Helper::call(Request::Proxies).await,
        }
    }
    pub async fn connections(&self)->Result<Value,AppNotice>{
        match self{
            Self::User(endpoint)=>{
                let data=MihomoClient{endpoint:endpoint.clone()}.request(Method::GET,"/connections",Default::default()).await?;
                serde_json::from_slice(&data).map_err(|e|{diag_error!("kernel","decode /connections failed: {e}");AppNotice::KernelNotReady})
            }
            Self::Helper=>Helper::call(Request::Connections).await,
        }
    }
    pub async fn close(&self,id:Option<Uuid>)->Result<(),AppNotice>{
        match self{
            Self::User(endpoint)=>{
                let path=id.map_or_else(||"/connections".into(),|id|format!("/connections/{id}"));
                MihomoClient{endpoint:endpoint.clone()}.request(Method::DELETE,&path,Default::default()).await?;
            }
            Self::Helper=>{Helper::call(Request::CloseConnections{id}).await?;}
        }Ok(())
    }
    pub async fn set_tun(&self,enable:bool)->Result<(),AppNotice>{
        match self{
            Self::Helper=>Helper::call(Request::SetTun{enable}).await.map(|_|()),
            Self::User(_)=>Err(AppNotice::TunHelperRequired),
        }
    }
    pub async fn reload(&self,profile:&str,prefs:&Preferences,custom_rules:&[aurelix_shared::rules::CustomRule],dir:&std::path::Path)->Result<(),AppNotice>{
        match self{
            Self::User(endpoint)=>{
                let addr=platform::write_config(profile,prefs,custom_rules,dir)?;
                if &addr!=endpoint{return Err(AppNotice::KernelNotReady)}
                let config=dir.join("runtime.yaml");
                MihomoClient{endpoint:endpoint.clone()}.reload(config.to_str().ok_or(AppNotice::InvalidConfigYAML)?).await
            }
            Self::Helper=>Helper::call(Request::Reload(options(profile,prefs,prefs.preferred_tun,custom_rules))).await.map(|_|()),
        }
    }
}
pub fn options(profile:&str,prefs:&Preferences,tun:bool,custom_rules:&[aurelix_shared::rules::CustomRule])->StartOptions{
    StartOptions{profile:profile.to_owned(),port:prefs.port,allow_lan:prefs.allow_lan,mode:prefs.mode,log_level:prefs.log_level.clone(),tun,custom_rules:custom_rules.to_vec()}
}

#[derive(Clone,Copy)]
pub enum Channel{Traffic,Connections,Logs}
impl Channel {
    fn event(self)->&'static str{match self{Self::Traffic=>"traffic-tick",Self::Logs=>"log-entry",Self::Connections=>"connections-tick"}}
    fn local(self)->Feed{match self{Self::Traffic=>Feed::Traffic,Self::Logs=>Feed::Logs,Self::Connections=>Feed::Connections}}
    fn helper(self)->HelperFeed{match self{Self::Traffic=>HelperFeed::Traffic,Self::Logs=>HelperFeed::Logs,Self::Connections=>HelperFeed::Connections}}
    fn emit(self,app:&AppHandle,data:&[u8]){
        if let Ok(value)=serde_json::from_slice::<Value>(data){
            if matches!(self,Self::Traffic){
                crate::tray::speed(app,&value);
            }
            let _=app.emit(self.event(),value);
        }
    }
}
async fn stream(app:&AppHandle,kernel:&Kernel,channel:Channel)->Result<(),AppNotice>{
    match kernel{
        Kernel::User(endpoint)=>{
            let socket=MihomoClient{endpoint:endpoint.clone()}.subscribe(channel.local()).await?;
            let mut socket=std::pin::pin!(socket);
            while let Some(Ok(frame))=socket.next().await{
                if frame.is_text() || frame.is_binary(){channel.emit(app,&frame.into_data());}
            }
        }
        Kernel::Helper=>{
            let mut reader=Helper::subscribe(channel.helper()).await?.lines();
            while let Some(line)=reader.next_line().await.map_err(|e|{diag_warn!("kernel","helper stream {:?} read failed: {e}",channel.event());AppNotice::KernelUnavailable})?{channel.emit(app,line.as_bytes());}
        }
    }
    Ok(())
}
pub fn subscribe(app:&AppHandle,kernel:&Kernel,channel:Channel)->JoinHandle<()>{
    let app=app.clone();let kernel=kernel.clone();
    tokio::spawn(async move{
        loop {
            if let Err(err)=stream(&app,&kernel,channel).await{
                diag_warn!("kernel","stream {} disconnected: {err:?}",channel.event());
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
        }
    })
}
