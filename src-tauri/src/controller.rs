use crate::{
    auth::Auth,
    kernel::{self, Channel, Kernel},
    platform,
    state::{Changes, DesktopState, Favorite, Preferences},
};
use aurelix_service::{
    api::AurelixApi,
    policy::{Account, Device, DeviceList},
    profile::{Profile,ProfileManager},
    DeviceMetadata,
};
use aurelix_shared::{diag_error,diag_info,diag_warn,AppNotice};
use chrono::Utc;
use helper_client::{PrivilegedHelperClient as Helper,Request};
use mihomo_core::{client::MihomoClient,process::MihomoProcessManager,MihomoYAMLProxyParser};
use serde_json::Value;
use std::{collections::BTreeMap,fs,io,path::{Path,PathBuf},sync::atomic::{AtomicBool,Ordering},time::{Duration,Instant}};
use tauri::{AppHandle,Emitter,Manager};
use tokio::{sync::{Mutex,Semaphore},task::JoinHandle};
use uuid::Uuid;

pub struct AppController {
    pub runtime:Mutex<Runtime>,
    pub probes:Semaphore,
    pub exiting:AtomicBool,
    pub exit_ready:AtomicBool,
}
pub struct Runtime {
    pub state:DesktopState,
    pub dir:PathBuf,
    process:MihomoProcessManager,
    pub kernel:Option<Kernel>,
    watch_connections:bool,
    streams:Vec<JoinHandle<()>>,
    connections:Option<JoinHandle<()>>,
    pub authenticated:bool,
    account_id:Option<String>,
    last_focus:Option<Instant>,
    pub quick_nodes:Vec<Favorite>,
}
impl AppController {
    pub fn open(dir:PathBuf)->io::Result<Self>{
        #[cfg(target_os="linux")]
        {use std::os::unix::fs::DirBuilderExt;fs::DirBuilder::new().mode(0o700).recursive(true).create(&dir)?;}
        #[cfg(windows)]
        fs::create_dir_all(&dir)?;
        let prefs=Preferences::load(&dir)?;
        aurelix_shared::diag::set_enabled(prefs.debug_log);
        diag_info!("app","opened controller data_dir={} debug_log={}",dir.display(),prefs.debug_log);
        let process=MihomoProcessManager::new(dir.join("kernel.pid.json"));
        Ok(Self{runtime:Mutex::new(Runtime{state:DesktopState{prefs,running:false,busy:false,system_proxy:false,tun:false,helper_installed:false,recovered_proxy:false,active_plan_name:None},dir,process,kernel:None,watch_connections:false,streams:Vec::new(),connections:None,authenticated:false,account_id:None,last_focus:None,quick_nodes:Vec::new()}),probes:Semaphore::new(8),exiting:AtomicBool::new(false),exit_ready:AtomicBool::new(false)})
    }
    pub fn available(&self)->Result<(),AppNotice>{
        if self.exiting.load(Ordering::Acquire){Err(AppNotice::KernelNotReady)}else{Ok(())}
    }
}
impl Runtime {
    pub fn publish(&self,app:&AppHandle){
        let _=app.emit("state-changed",self.state.clone());
        crate::tray::refresh(app,self);
    }
    pub async fn recover(&mut self,app:&AppHandle)->Result<(),AppNotice>{
        let had_snapshot=self.dir.join("proxy_snapshot.json").exists();
        let restore=platform::restore_proxy(&self.dir);
        self.state.recovered_proxy=had_snapshot && restore.is_ok();
        let process=if self.dir.join("kernel.pid.json").exists(){
            (||->io::Result<()>{self.process.recover(&platform::sidecar()?,&self.dir.join("runtime.yaml").canonicalize()?)})()
                .map_err(|e|{diag_error!("recover","orphan kernel recovery failed: {e}");AppNotice::KernelUnavailable})
        }else{Ok(())};
        let mut helper_result=Ok(());
        match Helper::call(Request::Status).await{
            Ok(status)=>{
                self.state.helper_installed=true;
                if status["running"].as_bool()==Some(true){
                    diag_info!("recover","stopping orphan helper kernel");
                    helper_result=Helper::call(Request::StopMihomo).await.map(|_|());
                }
            }
            Err(err)=>{diag_info!("recover","helper status unavailable during startup recovery: {err:?}");}
        }
        self.publish(app);
        restore.and(process).and(helper_result)
    }
    fn profile_path(&self,id:Uuid)->PathBuf{self.dir.join(format!("profile-{id}.json"))}
    pub fn profile(&self,id:Uuid)->Result<Profile,AppNotice>{
        ProfileManager::load(&self.profile_path(id))
            .map_err(|e|{diag_error!("profile","load profile-{id}.json failed: {e}");AppNotice::InvalidConfigYAML})?
            .ok_or_else(||{diag_warn!("profile","profile-{id}.json not found");AppNotice::SignInRequiredToSync})
    }
    fn cancel_streams(&mut self){
        for stream in self.streams.drain(..){stream.abort()}
        if let Some(task)=self.connections.take(){task.abort()}
    }
    fn listen(&mut self,app:&AppHandle){
        self.cancel_streams();
        if let Some(k)=&self.kernel{
            for channel in [Channel::Traffic,Channel::Logs]{self.streams.push(kernel::subscribe(app,k,channel));}
            if self.watch_connections{self.connections=Some(kernel::subscribe(app,k,Channel::Connections));}
        }
    }
    pub fn watch(&mut self,app:&AppHandle,enabled:bool){
        self.watch_connections=enabled;
        if let Some(task)=self.connections.take(){task.abort()}
        if let Some(k)=self.kernel.as_ref().filter(|_|enabled){self.connections=Some(kernel::subscribe(app,k,Channel::Connections));}
    }
    pub async fn stop(&mut self,app:&AppHandle)->Result<(),AppNotice>{
        diag_info!("kernel","stopping connection (tun={}, system_proxy={}, helper={})",self.state.tun,self.state.system_proxy,matches!(self.kernel,Some(Kernel::Helper)));
        self.cancel_streams();
        let proxy=platform::restore_proxy(&self.dir);
        if proxy.is_ok(){self.state.system_proxy=false;}
        let helper=if matches!(self.kernel,Some(Kernel::Helper)) || self.state.tun || self.state.helper_installed {
            Helper::call(Request::StopMihomo).await.map(|_|())
        }else{Ok(())};
        if helper.is_ok(){self.state.tun=false;}
        let process=self.process.stop().map_err(|e|{diag_error!("kernel","process.stop failed: {e}");AppNotice::KernelUnavailable});
        if process.is_ok() && !self.state.tun{self.kernel=None;}
        self.state.running=self.kernel.is_some();
        let _=app.emit("traffic-tick",serde_json::json!({"up":0,"down":0}));
        let _=app.emit("connections-tick",serde_json::json!({"connections":[],"uploadTotal":0,"downloadTotal":0}));
        self.publish(app);
        proxy.and(helper).and(process)
    }

    pub async fn handle_error(&mut self,app:&AppHandle,error:AppNotice)->AppNotice{
        diag_error!("runtime","handling error: {error:?}");
        if matches!(error,AppNotice::TokenReuseDetected|AppNotice::SessionExpired){
            self.authenticated=false;
            if let Err(cleanup)=self.stop(app).await{diag_error!("runtime","cleanup during auth error failed: {cleanup:?}");let _=app.emit("notice",cleanup);}
            let _=app.emit("session-ended",&error);
        }
        error
    }

    async fn eligible(&mut self,app:&AppHandle,id:Uuid)->Result<String,AppNotice>{
        diag_info!("policy","checking eligibility and binding device for plan {id}");
        let auth=app.state::<Auth>();
        let data=auth.session.account_summary().await?;
        let summary:Account=decode(data)?;
        let name=summary.eligible(id,Utc::now(),false)?.plan_name.clone();
        let device=DeviceMetadata::local()?;
        let bound=auth.session.bind_device(id,device.clone()).await?;
        let row:Device=decode(bound["device"].clone())?;
        if row.membership_id!=Some(id) || row.hwid!=device.hwid{
            diag_error!("policy","device binding verification mismatch for plan {id}");
            return Err(AppNotice::PlanInactive)
        }
        self.authenticated=true;
        Ok(name)
    }
    pub async fn connect(&mut self,app:&AppHandle,id:Uuid,tun:Option<bool>,system:Option<bool>)->Result<(),AppNotice>{
        diag_info!("connect","connect requested plan={id} tun={tun:?} system_proxy={system:?}");
        self.state.busy=true;self.publish(app);
        let result=self.connect_inner(app,id,tun,system).await;
        self.state.busy=false;
        self.publish(app);
        if let Err(e)=result{return Err(self.handle_error(app,e).await)}
        diag_info!("connect","connected successfully plan={id}");
        Ok(())
    }
    async fn connect_inner(&mut self,app:&AppHandle,id:Uuid,tun:Option<bool>,system:Option<bool>)->Result<(),AppNotice>{
        let name=self.eligible(app,id).await?;
        let auth=app.state::<Auth>();
        ProfileManager::sync(&auth.session,id,&self.profile_path(id)).await?;
        let profile=self.profile(id)?;
        let mut next=self.state.prefs.clone();
        if let Some(tun)=tun{next.preferred_tun=tun;}
        if let Some(proxy)=system{next.preferred_system_proxy=proxy;}
        if !next.preferred_system_proxy && !next.preferred_tun{next.preferred_system_proxy=true;}
        next.active_plan_id=Some(id);
        let helper_available=Helper::call(Request::Status).await.is_ok();
        self.state.helper_installed=helper_available;
        let effective_tun=if next.preferred_tun && !helper_available{
            if tun==Some(true){return Err(AppNotice::TunHelperRequired)}
            diag_warn!("connect","helper unavailable; downgrading connection to system proxy only");
            false
        }else{next.preferred_tun};
        let mut effective_prefs=next.clone();
        effective_prefs.preferred_tun=effective_tun;
        if !effective_prefs.preferred_tun && !effective_prefs.preferred_system_proxy{
            effective_prefs.preferred_system_proxy=true;
        }
        if self.state.running{self.stop(app).await?}
        let start=self.start(app,&effective_prefs,&profile.yaml).await;
        if let Err(e)=start{
            if let Err(cleanup)=self.stop(app).await{let _=app.emit("notice",cleanup);}
            return Err(e)
        }
        if let Err(e)=next.save(&self.dir){self.stop(app).await?;return Err(e)}
        self.state.prefs=next;
        self.state.active_plan_name=Some(name);
        self.update_quick_nodes(&profile.yaml);
        Ok(())
    }
    fn update_quick_nodes(&mut self,source:&str){
        self.quick_nodes=MihomoYAMLProxyParser::parse(source).ok().and_then(|p|p.groups.into_iter().find(|g|g.kind.eq_ignore_ascii_case("select")))
            .map(|g|g.proxies.into_iter().map(|node|Favorite{group:g.name.clone(),node}).collect()).unwrap_or_default();
    }
    fn ensure_writable_cache_db(&self){
        let cache=self.dir.join("cache.db");
        if !cache.exists(){return;}
        let writable=fs::OpenOptions::new().write(true).open(&cache).is_ok();
        if !writable{
            diag_warn!("kernel","removing non-writable user cache.db at {}",cache.display());
            if let Err(e)=fs::remove_file(&cache){
                diag_warn!("kernel","failed to remove non-writable cache.db: {e}");
            }
        }
    }
    async fn start(&mut self,app:&AppHandle,prefs:&Preferences,profile:&str)->Result<(),AppNotice>{
        let use_helper=self.state.helper_installed || prefs.preferred_tun;
        if use_helper{
            diag_info!("kernel","starting helper kernel (tun={}) port={}",prefs.preferred_tun,prefs.port);
            Helper::call(Request::StartMihomo(kernel::options(profile,prefs,prefs.preferred_tun))).await?;
            self.state.helper_installed=true;
            self.state.tun=prefs.preferred_tun;
            self.kernel=Some(Kernel::Helper);
        }else{
            diag_info!("kernel","starting user kernel port={}",prefs.port);
            platform::ensure_geodata(app,&self.dir);
            self.ensure_writable_cache_db();
            let endpoint=platform::write_config(profile,prefs,&self.dir)?;
            let sidecar=platform::sidecar().map_err(|_|AppNotice::KernelUnavailable)?;
            self.process.start(&sidecar,&self.dir,&self.dir.join("runtime.yaml")).map_err(|e|{diag_error!("kernel","process.start failed: {e}");AppNotice::KernelUnavailable})?;
            self.kernel=Some(Kernel::User(endpoint.clone()));
            self.state.tun=false;
            MihomoClient{endpoint}.wait_ready_with_check(||self.process.exit_status().map(|s|s.to_string())).await?;
        }
        self.apply_selections(profile,prefs).await?;
        if prefs.preferred_system_proxy{
            platform::enable_proxy(&self.dir,prefs.port)?;self.state.system_proxy=true;
        }
        self.state.running=true;
        self.listen(app);
        Ok(())
    }
    async fn apply_selections(&self,profile:&str,prefs:&Preferences)->Result<(),AppNotice>{
        let k=self.kernel.as_ref().ok_or(AppNotice::KernelUnavailable)?;
        for choice in kernel::valid_selections(profile,prefs)?{k.select(&choice.group,&choice.node).await?;}
        Ok(())
    }
    async fn reload(&mut self,app:&AppHandle,source:&str,prefs:&Preferences)->Result<(),AppNotice>{
        let Some(k)=self.kernel.clone() else{return Ok(())};
        self.cancel_streams();
        let result=k.reload(source,prefs,&self.dir).await;
        if let Err(e)=result{self.stop(app).await?;return Err(e)}
        self.listen(app);
        self.apply_selections(source,prefs).await
    }
    pub async fn preferences(&mut self,app:&AppHandle,changes:Changes)->Result<(),AppNotice>{
        let previous=self.state.prefs.clone();let mut next=previous.clone();
        changes.apply(&mut next)?;
        if next.debug_log!=previous.debug_log{
            aurelix_shared::diag::set_enabled(next.debug_log);
        }
        let toggle=changes.tun.is_some() || changes.system_proxy.is_some();
        if toggle && !self.state.running && (changes.tun==Some(true)||changes.system_proxy==Some(true)){
            let id=next.active_plan_id.ok_or(AppNotice::NoActivePlan)?;
            return self.connect(app,id,Some(next.preferred_tun),Some(next.preferred_system_proxy)).await;
        }
        if self.state.running{
            let id=next.active_plan_id.ok_or(AppNotice::NoActivePlan)?;
            if toggle && !next.preferred_tun && !next.preferred_system_proxy {self.stop(app).await?;}
            else if previous.port!=next.port{
                let source=self.profile(id)?.yaml;
                let helper_available=Helper::call(Request::Status).await.is_ok();
                self.state.helper_installed=helper_available;
                if next.preferred_tun && !helper_available{return Err(AppNotice::TunHelperRequired)}
                self.stop(app).await?;
                if let Err(e)=self.start(app,&next,&source).await{let _=self.stop(app).await;return Err(e)}
            }else if next.preferred_tun!=self.state.tun{
                if let Some(k @ Kernel::Helper)=self.kernel.clone(){
                    diag_info!("kernel","hot-switching TUN to {} on running helper kernel",next.preferred_tun);
                    k.set_tun(next.preferred_tun).await?;
                    self.state.tun=next.preferred_tun;
                    if next.preferred_system_proxy!=self.state.system_proxy{
                        if next.preferred_system_proxy{platform::enable_proxy(&self.dir,next.port)?;}else{platform::restore_proxy(&self.dir)?;}
                        self.state.system_proxy=next.preferred_system_proxy;
                    }
                }else{
                    let source=self.profile(id)?.yaml;
                    if next.preferred_tun && Helper::call(Request::Status).await.is_err(){return Err(AppNotice::TunHelperRequired)}
                    self.state.helper_installed=true;
                    self.stop(app).await?;
                    if let Err(e)=self.start(app,&next,&source).await{let _=self.stop(app).await;return Err(e)}
                }
            }else{
                if next.allow_lan!=previous.allow_lan || next.mode!=previous.mode || next.log_level!=previous.log_level{
                    let source=self.profile(id)?.yaml;
                    self.reload(app,&source,&next).await?;
                }
                if next.preferred_system_proxy!=self.state.system_proxy{
                    if next.preferred_system_proxy{platform::enable_proxy(&self.dir,next.port)?;}else{platform::restore_proxy(&self.dir)?;}
                    self.state.system_proxy=next.preferred_system_proxy;
                }
            }
        }
        self.state.prefs=next;self.publish(app);self.state.prefs.save(&self.dir)
    }
    pub async fn sync(&mut self,app:&AppHandle,id:Uuid)->Result<(),AppNotice>{
        let auth=app.state::<Auth>();
        let mut plan_name=None;
        if self.state.running && self.state.prefs.active_plan_id!=Some(id){plan_name=Some(self.eligible(app,id).await?);}
        let changed=ProfileManager::sync(&auth.session,id,&self.profile_path(id)).await?;
        let profile=self.profile(id)?;
        if changed || self.state.prefs.active_plan_id!=Some(id){
            self.reload(app,&profile.yaml,&self.state.prefs.clone()).await?;
        }
        self.update_quick_nodes(&profile.yaml);
        self.state.prefs.active_plan_id=Some(id);
        if plan_name.is_some(){self.state.active_plan_name=plan_name;}
        self.state.prefs.save(&self.dir)?;
        self.publish(app);
        let _=app.emit("proxies-updated",());
        Ok(())
    }
    pub async fn review(&mut self,app:&AppHandle)->Result<Value,AppNotice>{
        let auth=app.state::<Auth>();
        let value=match auth.session.account_summary().await{Ok(v)=>v,Err(e)=>return Err(self.handle_error(app,e).await)};
        let account:Account=decode(value.clone())?;
        let account_id=value["user"]["id"].as_str().map(str::to_owned);
        let was_authenticated=self.authenticated;
        let switched_account=self.account_id.is_some() && account_id!=self.account_id;
        if switched_account{
            self.stop(app).await?;self.forget_profiles()?;
        }
        self.account_id=account_id;
        self.authenticated=true;
        let now=Utc::now();
        if let Some(id)=self.state.prefs.active_plan_id{
            if self.state.running {
                let policy=match account.eligible(id,now,true){
                    Ok(plan)=>{
                        let raw=match auth.session.devices().await{Ok(v)=>v,Err(e)=>return Err(self.handle_error(app,e).await)};
                        let devices:DeviceList=decode(raw)?;plan.check_device(&devices.devices)
                    }
                    Err(e)=>Err(e),
                };
                if let Err(error)=policy{
                    let cleanup=self.stop(app).await;
                    let _=app.emit("notice",&error);
                    cleanup?;
                }
            }
            let plan=account.memberships.iter().find(|p|p.membership_id==id);
            self.state.active_plan_name=plan.map(|p|p.plan_name.clone());
            if plan.is_none() && !self.state.running {self.state.prefs.active_plan_id=None; self.state.prefs.save(&self.dir)?;}
        }
        let login_sync_target=if (!was_authenticated || switched_account) && !self.state.running {
            account
                .active_plan(self.state.prefs.active_plan_id,now)
                .map(|plan|(self.account_id.clone(),plan.membership_id,plan.plan_name.clone()))
        }else{None};
        self.publish(app);
        let _=app.emit("account-updated",&value);
        if let Some((expected_account,plan_id,plan_name))=login_sync_target{
            diag_info!("sync","scheduling background login auto-sync for active plan {plan_id} ({plan_name})");
            let handle=app.clone();
            tauri::async_runtime::spawn(async move{
                let controller=handle.state::<AppController>();
                if controller.exiting.load(Ordering::Acquire){return;}
                let mut runtime=controller.runtime.lock().await;
                if !runtime.authenticated || runtime.account_id!=expected_account || runtime.state.running{return;}
                match runtime.sync(&handle,plan_id).await{
                    Ok(())=>{
                        diag_info!("sync","background login auto-sync succeeded for plan {plan_id}");
                        if runtime.state.prefs.active_plan_id==Some(plan_id) && runtime.state.active_plan_name.as_deref()!=Some(plan_name.as_str()){
                            runtime.state.active_plan_name=Some(plan_name);
                            runtime.publish(&handle);
                        }
                    }
                    Err(err)=>{
                        diag_error!("sync","background login auto-sync failed for plan {plan_id}: {err:?}");
                        let _=runtime.handle_error(&handle,err).await;
                    }
                }
            });
        }
        Ok(value)
    }
    pub async fn unbind(&mut self,app:&AppHandle,id:Uuid)->Result<(),AppNotice>{
        let auth=app.state::<Auth>();
        let devices:DeviceList=decode(auth.session.devices().await?)?;
        if self.state.running && devices.devices.iter().any(|d|d.id==id && d.is_current && d.membership_id.is_some() && d.membership_id==self.state.prefs.active_plan_id){self.stop(app).await?;}
        auth.session.unbind_device(id).await?;
        self.review(app).await?;
        Ok(())
    }
    pub async fn nodes(&self)->Result<Value,AppNotice>{
        let Some(id)=self.state.prefs.active_plan_id else{return Ok(serde_json::json!({"proxies":[],"groups":[]}))};
        let mut dto=serde_json::to_value(MihomoYAMLProxyParser::parse(&self.profile(id)?.yaml)?).map_err(|_|AppNotice::InvalidConfigYAML)?;
        let mut groups=dto.as_object_mut().and_then(|m|m.remove("proxy-groups")).unwrap_or_else(||serde_json::json!([]));
        if let Some(k)=&self.kernel{
            let all=k.proxies().await?;
            if let Some(groups)=groups.as_array_mut(){
                for group in groups{
                    let name=group["name"].as_str().unwrap_or_default().to_owned();
                    if let Some(actual)=all["proxies"].get(name){
                        group["now"]=actual["now"].clone();
                        if actual["all"].is_array(){group["proxies"]=actual["all"].clone();}
                    }
                }
            }
        }
        dto["groups"]=groups;Ok(dto)
    }
    pub async fn select(&mut self,app:&AppHandle,group:String,node:String)->Result<(),AppNotice>{
        let id=self.state.prefs.active_plan_id.ok_or(AppNotice::NoActivePlan)?;
        let config=MihomoYAMLProxyParser::parse(&self.profile(id)?.yaml)?;
        if !config.groups.iter().any(|g|g.name==group && g.kind.eq_ignore_ascii_case("select") && g.proxies.contains(&node)){
            return Err(AppNotice::InvalidConfigYAML)
        }
        if let Some(k)=&self.kernel{k.select(&group,&node).await?;}
        self.state.prefs.selected.insert(group,node);self.state.prefs.save(&self.dir)?;self.publish(app);Ok(())
    }
    pub fn favorite(&mut self,app:&AppHandle,group:String,node:String)->Result<(),AppNotice>{
        let choice=Favorite{group,node};
        let favorites=&mut self.state.prefs.favorites;
        if favorites.contains(&choice){favorites.retain(|f|f!=&choice)}else{favorites.push(choice)}
        self.state.prefs.save(&self.dir)?;self.publish(app);Ok(())
    }
    pub fn forget_profiles(&mut self)->Result<(),AppNotice>{
        let clean=||->io::Result<()>{
            for entry in fs::read_dir(&self.dir)?{
                let entry=entry?;let filename=entry.file_name();
                let Some(name)=filename.to_str()else{continue};
                let profile=name.strip_prefix("profile-").and_then(|s|s.strip_suffix(".json")).and_then(|s|Uuid::parse_str(s).ok()).is_some();
                if profile || name=="runtime.yaml"{fs::remove_file(entry.path())?;}
            }Ok(())
        };
        clean().map_err(|_|AppNotice::KernelUnavailable)?;
        self.state.prefs.active_plan_id=None;self.state.active_plan_name=None;self.state.prefs.selected.clear();self.state.prefs.favorites.clear();self.quick_nodes.clear();
        self.state.prefs.save(&self.dir)
    }
    pub fn focus_due(&mut self)->bool{
        if self.last_focus.is_some_and(|t|t.elapsed()<Duration::from_secs(15)){return false}
        self.last_focus=Some(Instant::now());true
    }
}
fn decode<T:serde::de::DeserializeOwned>(v:Value)->Result<T,AppNotice>{serde_json::from_value(v).map_err(|e|{diag_error!("decode","failed to deserialize DTO {}: {e}",std::any::type_name::<T>());AppNotice::NetworkError{detail:String::new()}})}
