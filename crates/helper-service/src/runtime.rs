use aurelix_shared::{diag_error,diag_info,diag_warn,AppNotice};
use helper_client::{read_frame,write_frame,Feed,Request,Response,StartOptions,Stream};
use mihomo_core::{client::{Feed as CoreFeed,MihomoClient}, process::MihomoProcessManager,LocalController,MihomoConfigBuilder};
use serde_json::{json,Value};
use std::{fs,io::{self,Write},path::{Path,PathBuf},sync::Arc,time::Duration};
use tokio::{io::{AsyncWriteExt,BufReader}, sync::{watch,Mutex,Semaphore},time::timeout};
use futures_util::StreamExt;
use tempfile::NamedTempFile;
use crate::{platform,profile};

pub type Shared=Arc<Mutex<Runtime>>;
pub struct Runtime{
    home:PathBuf,
    exe:PathBuf,
    process:MihomoProcessManager,
    client:MihomoClient,
    owner:Option<platform::Peer>,
    generation:watch::Sender<u64>,
    tun_enabled:bool,
    last_options:Option<StartOptions>,
}
fn io_notice(_:io::Error)->AppNotice{AppNotice::KernelUnavailable}
pub fn atomic_file(path:&Path,data:&[u8])->io::Result<()>{
    let mut tmp=NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    tmp.write_all(data)?;tmp.as_file().sync_all()?;tmp.persist(path)?;
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}
impl Runtime{
    pub fn new()->io::Result<Self>{
        let home=platform::state_dir()?;
        let exe=platform::kernel_path()?.canonicalize()?;
        let endpoint=platform::controller()?;
        let process=MihomoProcessManager::new(home.join("kernel.pid.json"));
        platform::restore_dns(&home)?;
        let config=home.join("active.yaml");
        if config.exists(){process.recover(&exe,&config.canonicalize()?)?;fs::remove_file(&config)?;}
        Ok(Self{home,exe,process,client:MihomoClient{endpoint},owner:None,generation:watch::channel(0).0,tun_enabled:false,last_options:None})
    }
    fn config(&self)->PathBuf{self.home.join("active.yaml")}
    pub fn stop(&mut self)->Result<Value,AppNotice>{
        if let Err(e)=platform::restore_dns(&self.home){
            diag_warn!("helper","restore_dns during stop failed: {e}");
        }
        self.process.stop().map_err(io_notice)?;
        self.owner=None;self.tun_enabled=false;self.last_options=None;
        self.generation.send_modify(|n|*n=n.wrapping_add(1));
        match fs::remove_file(self.config()){Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::NotFound=>(),Err(e)=>return Err(io_notice(e))}
        Ok(json!({"running":false}))
    }
    pub fn reap(&mut self)->Result<(),AppNotice>{
        if let Some(peer)=&self.owner{
            if !peer.alive()? || !self.process.is_running().map_err(io_notice)?{self.stop()?;}
        }
        Ok(())
    }
    fn build(&self,options:&StartOptions)->Result<Vec<u8>,AppNotice>{
        let profile=profile::render(options)?;
        #[cfg(target_os="linux")]
        let socket=mihomo_core::unix_controller::UnixController::helper().map_err(io_notice)?;
        #[cfg(target_os="linux")]
        let controller=LocalController::Unix(&socket);
        #[cfg(windows)]
        let controller=LocalController::Pipe(self.client.endpoint.to_str().ok_or(AppNotice::KernelUnavailable)?);
        let builder=MihomoConfigBuilder{port:options.port,allow_lan:options.allow_lan,mode:options.mode,log_level:&options.log_level,tun:options.tun,controller};
        let built=builder.build(&profile)?;
        let mut config:Value=serde_yaml::from_str(&built).map_err(|_|AppNotice::InvalidConfigYAML)?;
        config["tun"]["device"]=json!(platform::TUN_DEVICE);
        serde_yaml::to_string(&config).map(String::into_bytes).map_err(|_|AppNotice::InvalidConfigYAML)
    }
    async fn start(&mut self,options:StartOptions,peer:platform::Peer)->Result<Value,AppNotice>{
        if self.owner.is_some(){return Err(AppNotice::KernelNotReady)}
        let config=self.config();atomic_file(&config,&self.build(&options)?).map_err(io_notice)?;
        self.process.start_privileged(&self.exe,&self.home,&config).map_err(io_notice)?;
        self.owner=Some(peer);
        let enable_tun=options.tun;
        let initialize=async{
            self.client.wait_ready_with_check(||self.process.exit_status().map(|s|s.to_string())).await?;
            if enable_tun{
                platform::takeover_dns(&self.home).map_err(|e|{diag_error!("helper","takeover_dns failed: {e}");AppNotice::SystemProxyFailed{detail:String::new()}})?;
            }
            Ok::<_,AppNotice>(())
        }.await;
        if let Err(err)=initialize{self.stop()?;return Err(err)}
        self.tun_enabled=enable_tun;
        self.last_options=Some(options);
        Ok(json!({"running":true,"tun":enable_tun}))
    }
    async fn reload(&mut self,options:StartOptions)->Result<Value,AppNotice>{
        let config=self.config();let next=self.build(&options)?;
        let old=fs::read(&config).map_err(io_notice)?;
        atomic_file(&config,&next).map_err(io_notice)?;
        self.generation.send_modify(|n|*n=n.wrapping_add(1));
        let file=config.to_str().ok_or(AppNotice::InvalidConfigYAML)?;
        if let Err(error)=self.client.reload(file).await{
            atomic_file(&config,&old).map_err(io_notice)?;
            if self.client.reload(file).await.is_err(){self.stop()?;}
            return Err(error)
        }
        if options.tun && !self.tun_enabled{
            platform::takeover_dns(&self.home).map_err(|e|{diag_error!("helper","takeover_dns during reload failed: {e}");AppNotice::SystemProxyFailed{detail:String::new()}})?;
        }else if !options.tun && self.tun_enabled{
            if let Err(e)=platform::restore_dns(&self.home){
                diag_warn!("helper","restore_dns during reload failed: {e}");
            }
        }
        self.tun_enabled=options.tun;
        self.last_options=Some(options);
        Ok(json!({"running":true,"tun":self.tun_enabled}))
    }
    async fn set_tun(&mut self,enable:bool)->Result<Value,AppNotice>{
        if self.owner.is_none(){return Err(AppNotice::KernelNotReady)}
        if self.tun_enabled==enable{return Ok(json!({"running":true,"tun":enable}))}
        diag_info!("helper","hot-toggling TUN via PATCH /configs enable={enable}");
        let body=json!({"tun":{"enable":enable}}).to_string().into_bytes();
        match self.client.request(http::Method::PATCH,"/configs",body.into()).await{
            Ok(_)=>{
                if enable{
                    if let Err(e)=platform::takeover_dns(&self.home){
                        diag_error!("helper","takeover_dns after PATCH failed: {e}; reverting TUN");
                        let revert=json!({"tun":{"enable":false}}).to_string().into_bytes();
                        let _=self.client.request(http::Method::PATCH,"/configs",revert.into()).await;
                        return Err(AppNotice::SystemProxyFailed{detail:String::new()});
                    }
                }else if let Err(e)=platform::restore_dns(&self.home){
                    diag_warn!("helper","restore_dns after disabling TUN failed: {e}");
                }
                self.tun_enabled=enable;
                if let Some(mut opts)=self.last_options.clone(){
                    opts.tun=enable;
                    if let Ok(bytes)=self.build(&opts){
                        let _=atomic_file(&self.config(),&bytes);
                    }
                    self.last_options=Some(opts);
                }
                Ok(json!({"running":true,"tun":enable}))
            }
            Err(patch_err)=>{
                diag_warn!("helper","PATCH /configs tun={enable} failed ({patch_err:?}), falling back to in-process PUT /configs reload");
                let Some(mut opts)=self.last_options.clone() else{return Err(patch_err)};
                opts.tun=enable;
                let profile = mihomo_core::MihomoYAMLProxyParser::parse(&opts.profile)?;
                let result = self.reload(opts).await?;
                let restore_global = async {
                    let data = self.client.request(http::Method::GET, "/proxies/GLOBAL", Default::default()).await?;
                    let global = serde_json::from_slice(&data).map_err(|error| {
                        diag_error!("helper", "decode GLOBAL selector after TUN reload failed: {error}");
                        AppNotice::KernelNotReady
                    })?;
                    if let Some(target) = mihomo_core::global_proxy_target(&global, &profile.groups) {
                        let body = json!({"name":target}).to_string();
                        self.client.request(http::Method::PUT, "/proxies/GLOBAL", body.into()).await?;
                    }
                    Ok::<_, AppNotice>(())
                }.await;
                if let Err(error) = restore_global {
                    diag_warn!("helper", "restore GLOBAL selector after TUN reload failed: {error:?}");
                }
                Ok(result)
            }
        }
    }
    async fn handle(&mut self,req:Request,peer:platform::Peer)->Result<Value,AppNotice>{
        self.reap()?;
        match req{
            Request::Ping|Request::Status=>Ok(json!({"running":self.owner.is_some(),"tun":self.tun_enabled})),
            Request::StopMihomo=>self.stop(),
            Request::StartMihomo(options)=>self.start(options,peer).await,
            _ if self.owner.is_none()=>Err(AppNotice::KernelNotReady),
            Request::Reload(options)=>self.reload(options).await,
            Request::SetTun{enable}=>self.set_tun(enable).await,
            Request::SetMode { mode } if mode != aurelix_shared::ProxyMode::Unknown => {
                let body = json!({"mode": mode}).to_string();
                self.client.request(http::Method::PATCH, "/configs", body.into()).await?;
                if let Some(options) = &mut self.last_options { options.mode = mode; }
                Ok(Value::Null)
            }
            req=>{
                let (method,path,body)=match req{
                    Request::Version=>(http::Method::GET,"/version".to_owned(),Vec::new()),
                    Request::Proxies=>(http::Method::GET,"/proxies".to_owned(),Vec::new()),
                    Request::Select{group,node} if !group.is_empty() && !node.is_empty() && group.len()<=2048 && node.len()<=2048 && !matches!(group.as_str(),"."|"..")=>
                        (http::Method::PUT,format!("/proxies/{}",percent_encoding::utf8_percent_encode(&group,percent_encoding::NON_ALPHANUMERIC)),json!({"name":node}).to_string().into_bytes()),
                    Request::CloseConnections{id}=>(http::Method::DELETE,id.map_or_else(||"/connections".to_owned(),|id|format!("/connections/{id}")),Vec::new()),
                    _=>return Err(AppNotice::InvalidConfigYAML)
                };
                let bytes=self.client.request(method,&path,body.into()).await?;
                if bytes.is_empty(){return Ok(Value::Null)}
                serde_json::from_slice(&bytes).map_err(|_|AppNotice::KernelNotReady)
            }
        }
    }
}

pub fn serve_connection(stream:Stream,peer:platform::Peer,state:Shared,slots:Arc<Semaphore>){
    let Ok(permit)=slots.try_acquire_owned() else{return};
    tokio::spawn(async move{
        let _permit=permit;
        let mut reader=BufReader::new(stream);
        let Ok(Ok(frame))=timeout(Duration::from_secs(3),read_frame(&mut reader)).await else{return};
        let Ok(req)=serde_json::from_slice::<Request>(&frame) else{return};
        if let Request::Subscribe{feed}=req{
            let (client,mut changed)={let state=state.lock().await;(MihomoClient{endpoint:state.client.endpoint.clone()},state.generation.subscribe())};
            let feed=match feed{Feed::Traffic=>CoreFeed::Traffic,Feed::Connections=>CoreFeed::Connections,Feed::Logs=>CoreFeed::Logs};
            match client.subscribe(feed).await{
                Ok(mut source)=>{
                    if write_frame(reader.get_mut(),&Response{result:Ok(Value::Null)}).await.is_err(){return}
                    loop{
                        let event=tokio::select!{
                            _=changed.changed()=>break,
                            msg=source.next()=>msg,
                            // A subscription client sends no further input. EOF releases the stream promptly.
                            _=tokio::io::AsyncBufReadExt::fill_buf(&mut reader)=>break,
                        };
                        let Some(Ok(event))=event else{break}; if event.is_close(){break} if !event.is_text() && !event.is_binary(){continue}
                        let bytes=event.into_data();
                        if bytes.len()>helper_client::MAX_FRAME{break}
                        let Ok(value)=serde_json::from_slice::<Value>(&bytes) else{break};
                        if !matches!(timeout(Duration::from_secs(3),write_frame(reader.get_mut(),&value)).await,Ok(Ok(()))){break}
                    }
                }
                Err(e)=>{let _=write_frame(reader.get_mut(),&Response{result:Err(e)}).await;}
            }
        }else{
            let result=state.lock().await.handle(req,peer).await;
            let _=timeout(Duration::from_secs(3),write_frame(reader.get_mut(),&Response{result})).await;
        }
        let _=reader.get_mut().shutdown().await;
    });
}
