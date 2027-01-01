use aurelix_shared::{diag_error,diag_info,diag_warn,AppNotice};
use helper_client::{read_frame,write_frame,Feed,Request,Response,StartOptions,Stream};
use mihomo_core::{client::{Feed as CoreFeed,MihomoClient}, process::{self,MihomoProcessManager}, process_exit, LocalController,MihomoConfigBuilder};
use serde_json::{json,Value};
use std::{fs,io::{self,Write},path::{Path,PathBuf},sync::Arc,time::{Duration,Instant}};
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
    owner_generation:u64,
    monitors:Option<(process_exit::Monitor, process_exit::Monitor)>,
    generation:watch::Sender<u64>,
    tun_enabled:bool,
    last_options:Option<StartOptions>,
}
fn io_notice(error:io::Error)->AppNotice{diag_error!("helper", "runtime I/O failed: {error}");AppNotice::KernelUnavailable}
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
        let process=MihomoProcessManager::new(home.join(process::CORE_PID_FILE));
        let dns=platform::restore_dns(&home);
        let config=home.join("active.yaml");
        let recovered=process::recover_records(&home,&exe,&config);
        if recovered.is_ok() && config.exists(){fs::remove_file(&config)?;}
        recovered.and(dns)?;
        Ok(Self{home,exe,process,client:MihomoClient{endpoint},owner:None,owner_generation:0,monitors:None,generation:watch::channel(0).0,tun_enabled:false,last_options:None})
    }
    fn config(&self)->PathBuf{self.home.join("active.yaml")}
    pub fn stop(&mut self)->Result<Value,AppNotice>{
        let started=Instant::now();
        let t_dns=Instant::now();
        let dns=platform::restore_dns(&self.home).map_err(io_notice);
        let dns_ms=t_dns.elapsed().as_millis();
        let t_core=Instant::now();
        let core=self.process.stop().map_err(io_notice);
        let core_ms=t_core.elapsed().as_millis();
        #[cfg(target_os="linux")]
        let socket=if core.is_ok(){mihomo_core::unix_controller::UnixController::helper().and_then(|socket|socket.remove()).map_err(io_notice)}else{Ok(())};
        #[cfg(windows)]
        let socket:Result<(),AppNotice>=Ok(());
        if dns.is_ok(){self.tun_enabled=false;}
        core.and(dns)?;
        self.monitors=None;
        self.owner=None;self.tun_enabled=false;self.last_options=None;
        self.generation.send_modify(|n|*n=n.wrapping_add(1));
        match fs::remove_file(self.config()){Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::NotFound=>(),Err(e)=>return Err(io_notice(e))}
        socket?;
        diag_info!("helper-timing","stop completed total_ms={} dns_ms={dns_ms} core_stop_ms={core_ms}",started.elapsed().as_millis());
        Ok(json!({"running":false}))
    }
    pub fn reap(&mut self)->Result<(),AppNotice>{
        if let Some(peer)=&self.owner{
            if !peer.alive()? || !self.process.is_running().map_err(io_notice)?{self.stop()?;}
        }
        Ok(())
    }
    fn build(&self,options:&StartOptions)->Result<Vec<u8>,AppNotice>{
        if options.custom_rules.len()>2048 || options.custom_rules.iter().any(|r|!aurelix_shared::rules::validate_rule(r)){
            return Err(AppNotice::CustomRuleInvalid);
        }
        let profile=profile::render(options)?;
        #[cfg(target_os="linux")]
        let socket=mihomo_core::unix_controller::UnixController::helper().map_err(io_notice)?;
        #[cfg(target_os="linux")]
        let controller=LocalController::Unix(&socket);
        #[cfg(windows)]
        let controller=LocalController::Pipe(self.client.endpoint.to_str().ok_or(AppNotice::KernelUnavailable)?);
        let builder=MihomoConfigBuilder{port:options.port,allow_lan:options.allow_lan,mode:options.mode,log_level:&options.log_level,tun:options.tun,controller,custom_rules:&options.custom_rules};
        let built=builder.build(&profile)?;
        let mut config:Value=serde_yaml::from_str(&built).map_err(|_|AppNotice::InvalidConfigYAML)?;
        config["tun"]["device"]=json!(platform::TUN_DEVICE);
        serde_yaml::to_string(&config).map(String::into_bytes).map_err(|_|AppNotice::InvalidConfigYAML)
    }
    async fn start(&mut self,options:StartOptions,peer:platform::Peer,shared:&Shared)->Result<Value,AppNotice>{
        if self.owner.is_some(){return Err(AppNotice::KernelNotReady)}
        self.owner_generation=self.owner_generation.wrapping_add(1);
        let generation=self.owner_generation;
        let (dead,mut death)=watch::channel(false);
        let monitor = |pid| {
            let app = Arc::downgrade(shared);
            let executor = tokio::runtime::Handle::current();
            let dead=dead.clone();
            process_exit::monitor(pid, move || {
                dead.send_replace(true);
                executor.spawn(async move {
                    let Some(app) = app.upgrade() else { return; };
                    let mut runtime = app.lock().await;
                    if runtime.owner_generation == generation && runtime.owner.is_some() {
                        diag_info!("helper", "process {pid} exited; restoring DNS and stopping core");
                        if let Err(error) = runtime.stop() {
                            diag_error!("helper", "exit-triggered cleanup failed: {error:?}");
                        }
                    }
                });
            }).map_err(io_notice)
        };
        let started=Instant::now();
        let owner_monitor=monitor(peer.pid())?;
        if !peer.alive()? {return Err(AppNotice::KernelNotReady)}
        let t_build=Instant::now();
        let config=self.config();atomic_file(&config,&self.build(&options)?).map_err(io_notice)?;
        let build_ms=t_build.elapsed().as_millis();
        let t_spawn=Instant::now();
        self.process.start_privileged(&self.exe,&self.home,&config).map_err(io_notice)?;
        let spawn_ms=t_spawn.elapsed().as_millis();
        self.owner=Some(peer);
        let enable_tun=options.tun;
        let initialize=async{
            let pid=self.process.pid().ok_or(AppNotice::KernelNotReady)?;
            self.monitors=Some((owner_monitor,monitor(pid)?));
            let t_ready=Instant::now();
            tokio::select! {
                ready=self.client.wait_ready_with_check(||self.process.exit_status().map(|s|s.to_string()))=>ready?,
                _=death.changed()=>return Err(AppNotice::KernelNotReady),
            }
            let ready_ms=t_ready.elapsed().as_millis();
            if *death.borrow(){return Err(AppNotice::KernelNotReady)}
            let mut dns_ms=0u128;
            if enable_tun{
                let t_dns=Instant::now();
                platform::takeover_dns(&self.home).map_err(|e|{diag_error!("helper","takeover_dns failed: {e}");AppNotice::SystemProxyFailed{detail:String::new()}})?;
                dns_ms=t_dns.elapsed().as_millis();
            }
            diag_info!(
                "helper-timing",
                "start completed tun={enable_tun} total_ms={} build_ms={build_ms} spawn_ms={spawn_ms} wait_ready_ms={ready_ms} dns_ms={dns_ms}",
                started.elapsed().as_millis()
            );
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
            platform::restore_dns(&self.home).map_err(io_notice)?;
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
                }else{
                    platform::restore_dns(&self.home).map_err(io_notice)?;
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
    async fn handle(&mut self,req:Request,peer:platform::Peer,shared:&Shared)->Result<Value,AppNotice>{
        self.reap()?;
        match req{
            Request::Ping|Request::Status=>Ok(json!({
                "running":self.owner.is_some(),
                "tun":self.tun_enabled,
                "crashRecovery":true,
                "protocolVersion":helper_client::HELPER_PROTOCOL_VERSION,
                "version":env!("CARGO_PKG_VERSION"),
            })),
            Request::StopCore|Request::StopLegacyCore=>{
                if let Some(owner)=&self.owner {
                    if !owner.same_process(&peer) {
                        diag_warn!("helper", "rejecting StopCore from non-owner pid={} (owner pid={})", peer.pid(), owner.pid());
                        return Err(AppNotice::KernelNotReady);
                    }
                }
                self.stop()
            }
            Request::RecoverOwner{pid}=>{
                if let Some(owner)=&self.owner {
                    if owner.pid()==pid && !owner.alive()? {return self.stop()}
                }
                Ok(Value::Null)
            }
            Request::StartCore(options)=>self.start(options,peer,shared).await,
            _ if !self.owner.as_ref().is_some_and(|owner|owner.same_process(&peer))=>Err(AppNotice::KernelNotReady),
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
                    Request::Connections=>(http::Method::GET,"/connections".to_owned(),Vec::new()),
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
        let Ok(Ok(frame))=timeout(Duration::from_secs(10),read_frame(&mut reader)).await else{return};
        let req = match serde_json::from_slice::<Request>(&frame) {
            Ok(req) => req,
            Err(err) => {
                diag_warn!("helper", "failed to decode request frame: {err}");
                let _ = timeout(
                    Duration::from_secs(3),
                    write_frame(reader.get_mut(), &Response { result: Err(AppNotice::TunHelperUpgradeRequired) }),
                ).await;
                let _ = reader.get_mut().shutdown().await;
                return;
            }
        };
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
            let result=state.lock().await.handle(req,peer,&state).await;
            let _=timeout(Duration::from_secs(3),write_frame(reader.get_mut(),&Response{result})).await;
        }
        let _=reader.get_mut().shutdown().await;
    });
}
