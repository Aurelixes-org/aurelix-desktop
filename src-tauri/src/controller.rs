use crate::{
    auth::Auth,
    kernel::{self, Channel, Kernel},
    platform,
    state::{Changes, DesktopState, Favorite, Preferences, ProxySelection},
};
use aurelix_service::{
    api::AurelixApi,
    policy::{is_connection_policy_rejection, Account, Device, DeviceList},
    profile::{Profile,ProfileManager},
    DeviceMetadata,
};
use aurelix_shared::{
    diag_error, diag_info, diag_warn,
    rules::{parse_custom_rule_input, CustomRule, CustomRuleAction, CustomRuleMatchType, RuleStore},
    AppNotice, ProxyMode,
};
use chrono::Utc;
use helper_client::{PrivilegedHelperClient as Helper,Request};
use mihomo_core::{client::MihomoClient,process::{self,MihomoProcessManager},MihomoYAMLProxyParser};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs, io,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle,Emitter,Manager};
use tokio::{sync::{Mutex,OwnedMutexGuard,Semaphore},task::JoinHandle};
use uuid::Uuid;

pub struct AppController {
    pub runtime: Arc<Mutex<Runtime>>,
    pub probes:Semaphore,
    pub exiting:AtomicBool,
    pub exit_ready:AtomicBool,
    pub auto_sync_in_flight:AtomicBool,
    pub owns_proxy: Arc<AtomicBool>,
    pub owns_helper: Arc<AtomicBool>,
    pub owns_user_core: Arc<AtomicBool>,
}
pub struct Runtime {
    pub state:DesktopState,
    pub dir:PathBuf,
    pub rules:RuleStore,
    pub(crate) process:MihomoProcessManager,
    pub(crate) watchdog:aurelix_watchdog::Watchdog,
    pub kernel:Option<Kernel>,
    watch_connections:bool,
    streams:Vec<JoinHandle<()>>,
    connections:Option<JoinHandle<()>>,
    pub authenticated:bool,
    account_id:Option<String>,
    cached_account: Option<Account>,
    bound_memberships: HashSet<Uuid>,
    last_focus:Option<Instant>,
    pub proxy_groups: Vec<SelectableGroup>,
    selection_revision: u64,
    pub(crate) owns_proxy: Arc<AtomicBool>,
    pub(crate) owns_helper: Arc<AtomicBool>,
    pub(crate) owns_user_core: Arc<AtomicBool>,
}
pub struct SelectableGroup {
    pub name: String,
    pub members: Vec<String>,
    pub now: Option<String>,
}

impl SelectableGroup {
    fn restore_saved(&mut self, prefs: &Preferences) {
        self.now = prefs.selected.get(&self.name).filter(|node| self.members.contains(node))
            .or_else(|| self.members.first()).cloned();
    }
}
impl AppController {
    pub fn open(dir: PathBuf) -> io::Result<(Self, OwnedMutexGuard<Runtime>)> {
        #[cfg(target_os="linux")]
        {use std::os::unix::fs::DirBuilderExt;fs::DirBuilder::new().mode(0o700).recursive(true).create(&dir)?;}
        #[cfg(windows)]
        fs::create_dir_all(&dir)?;
        let prefs=Preferences::load(&dir)?;
        let rules=RuleStore::load(&dir).unwrap_or_else(|e|{
            diag_warn!("rules","failed to load custom_rules.json: {e}");
            RuleStore::default()
        });
        aurelix_shared::diag::set_enabled(prefs.debug_log);
        diag_info!("app","opened controller data_dir={} debug_log={}",dir.display(),prefs.debug_log);
        let process=MihomoProcessManager::new(dir.join(process::CORE_PID_FILE));
        let owns_proxy = Arc::new(AtomicBool::new(false));
        let owns_helper = Arc::new(AtomicBool::new(false));
        let owns_user_core = Arc::new(AtomicBool::new(false));
        let runtime = Arc::new(Mutex::new(Runtime {
            state: DesktopState {
                prefs,
                running: false,
                busy: false,
                system_proxy: false,
                tun: false,
                helper_installed: false,
                helper_upgrade_required: false,
                recovered_proxy: false,
                active_plan_name: None,
            },
            dir,
            rules,
            process,
            watchdog: Default::default(),
            kernel: None,
            watch_connections: false,
            streams: Vec::new(),
            connections: None,
            authenticated: false,
            account_id: None,
            cached_account: None,
            bound_memberships: HashSet::new(),
            last_focus: None,
            proxy_groups: Vec::new(),
            selection_revision: 0,
            owns_proxy: owns_proxy.clone(),
            owns_helper: owns_helper.clone(),
            owns_user_core: owns_user_core.clone(),
        }));
        // Reserve the first Runtime access before IPC or the tray can acquire it.
        let recovery = runtime.clone().try_lock_owned().expect("new runtime is unlocked");
        let controller = Self {
            runtime,
            probes: Semaphore::new(8),
            exiting: AtomicBool::new(false),
            exit_ready: AtomicBool::new(false),
            auto_sync_in_flight: AtomicBool::new(false),
            owns_proxy,
            owns_helper,
            owns_user_core,
        };
        Ok((controller, recovery))
    }
    pub fn available(&self)->Result<(),AppNotice>{
        if self.exiting.load(Ordering::Acquire){Err(AppNotice::KernelNotReady)}else{Ok(())}
    }
    pub async fn handle_auth_error(&self, app: &AppHandle, error: AppNotice) -> AppNotice {
        if matches!(error, AppNotice::TokenReuseDetected | AppNotice::SessionExpired) {
            let handle = app.clone();
            let notice = error.clone();
            let task = tauri::async_runtime::spawn(async move {
                if let Some(controller) = handle.try_state::<AppController>() {
                    let mut runtime = controller.runtime.lock().await;
                    runtime.handle_error(&handle, notice).await;
                }
            });
            let _ = task.await;
        }
        error
    }
    pub async fn record_bound_devices(&self, raw: &Value) {
        if let Ok(list) = serde_json::from_value::<DeviceList>(raw.clone()) {
            let mut runtime = self.runtime.lock().await;
            runtime.record_bound_devices(&list.devices);
        }
    }
}
impl Runtime {
    pub fn publish(&self,app:&AppHandle){
        let _=app.emit("state-changed",self.state.clone());
        crate::tray::refresh(app,self);
    }
    pub async fn recover(&mut self) -> Result<(), AppNotice> {
        if self.kernel.is_some() || self.state.running || self.state.system_proxy || self.state.tun {
            diag_info!("recover", "skipping startup recovery while networking is active");
            return Ok(());
        }
        let _lock=aurelix_watchdog::recovery_lock(&self.dir).map_err(|error| {
            diag_error!("recover", "wait for previous watchdog failed: {error}");
            AppNotice::KernelUnavailable
        })?;
        let restore = platform::restore_proxy(&self.dir);
        self.state.recovered_proxy = restore.as_ref().copied().unwrap_or(false);
        let process=if [process::CORE_PID_FILE,process::LEGACY_PID_FILE].iter().any(|file|self.dir.join(file).exists()){
            (||->io::Result<()>{process::recover_records(&self.dir,&platform::sidecar()?,&self.dir.join("runtime.yaml"))})()
                .map_err(|e|{diag_error!("recover","orphan kernel recovery failed: {e}");AppNotice::KernelUnavailable})
        }else{Ok(())};
        // Status reaps dead owners in the current Helper. A running core can have a live owner.
        match Helper::call(Request::Status).await {
            Ok(status) => {
                self.state.helper_installed = true;
                self.state.helper_upgrade_required = !helper_client::is_compatible_status(&status);
            }
            Err(error) => diag_info!("recover", "helper status unavailable during startup recovery: {error:?}"),
        }
        restore.map(|_| ()).and(process)
    }
    fn profile_path(&self,id:Uuid)->PathBuf{self.dir.join(format!("profile-{id}.json"))}
    pub fn profile(&self,id:Uuid)->Result<Profile,AppNotice>{
        ProfileManager::load(&self.profile_path(id))
            .map_err(|e|{diag_error!("profile","load profile-{id}.json failed: {e}");AppNotice::InvalidConfigYAML})?
            .ok_or_else(||{diag_warn!("profile","profile-{id}.json not found");AppNotice::SignInRequiredToSync})
    }
    fn has_valid_profile(&self,id:Uuid)->bool{
        ProfileManager::load(&self.profile_path(id))
            .ok()
            .flatten()
            .and_then(|profile|MihomoYAMLProxyParser::parse(&profile.yaml).ok())
            .is_some_and(|parsed|!parsed.proxies.is_empty() || !parsed.groups.is_empty())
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
        let started = Instant::now();
        let need_proxy = self.state.system_proxy || self.owns_proxy.load(Ordering::Acquire);
        let need_helper = matches!(self.kernel,Some(Kernel::Helper)) || self.state.tun || self.owns_helper.load(Ordering::Acquire);
        diag_info!("kernel","stopping connection (tun={}, system_proxy={}, helper={})",self.state.tun,self.state.system_proxy,matches!(self.kernel,Some(Kernel::Helper)));
        self.cancel_streams();
        let proxy_dir = self.dir.clone();
        let proxy_fut = async move {
            if !need_proxy {
                return (Ok(()), 0u128);
            }
            let t = Instant::now();
            let res = match tokio::task::spawn_blocking(move || platform::restore_proxy(&proxy_dir).map(|_| ())).await {
                Ok(r) => r,
                Err(err) => {
                    diag_error!("proxy", "restore_proxy task join failed: {err}");
                    Err(AppNotice::SystemProxyFailed { detail: String::new() })
                }
            };
            (res, t.elapsed().as_millis())
        };
        let helper_fut = async move {
            if !need_helper {
                return (Ok(()), 0u128);
            }
            let t = Instant::now();
            let res = Helper::call(Request::StopCore).await.map(|_| ());
            (res, t.elapsed().as_millis())
        };
        let ((proxy, proxy_ms), (helper, helper_ms)) = tokio::join!(proxy_fut, helper_fut);
        if proxy.is_ok(){
            self.state.system_proxy=false;
            self.owns_proxy.store(false, Ordering::Release);
        }
        if helper.is_ok(){
            self.state.tun=false;
            self.owns_helper.store(false, Ordering::Release);
        }
        let t_proc = Instant::now();
        let process=self.process.stop().map_err(|e|{diag_error!("kernel","process.stop failed: {e}");AppNotice::KernelUnavailable});
        let process_ms = t_proc.elapsed().as_millis();
        if process.is_ok() {
            self.owns_user_core.store(false, Ordering::Release);
            if !self.state.tun{self.kernel=None;}
        }
        self.state.running=self.kernel.is_some();
        if proxy.is_ok() && helper.is_ok() && process.is_ok() { self.disarm_if_idle(); }
        if !self.state.running {
            for group in &mut self.proxy_groups { group.restore_saved(&self.state.prefs); }
        }
        let _=app.emit("traffic-tick",serde_json::json!({"up":0,"down":0}));
        let _=app.emit("connections-tick",serde_json::json!({"connections":[],"uploadTotal":0,"downloadTotal":0}));
        self.publish(app);
        diag_info!(
            "disconnect-timing",
            "stop completed total_ms={} proxy_ms={proxy_ms} helper_ms={helper_ms} process_ms={process_ms}",
            started.elapsed().as_millis()
        );
        proxy.and(helper).and(process)
    }

    fn arm_watchdog(&mut self) -> Result<(), AppNotice> {
        self.watchdog.arm(&self.dir).map_err(|error| {
            diag_error!("watchdog", "arm before changing network settings failed: {error}");
            AppNotice::NetworkProtectionUnavailable
        })
    }

    fn disarm_if_idle(&mut self) {
        if !self.state.system_proxy && !self.state.tun && !self.dir.join("proxy_snapshot.json").exists() {
            if let Err(error) = self.watchdog.disarm() { diag_warn!("watchdog", "disarm failed: {error}"); }
        }
    }

    pub fn clear_account_state(&mut self) {
        self.account_id = None;
        self.cached_account = None;
        self.bound_memberships.clear();
        self.state.active_plan_name = None;
        self.proxy_groups.clear();
    }

    pub fn record_bound_devices(&mut self, devices: &[Device]) {
        self.bound_memberships = devices
            .iter()
            .filter(|d| d.is_current)
            .filter_map(|d| d.membership_id)
            .collect();
    }

    fn optimistic_eligible(&self, id: Option<Uuid>) -> Option<(Uuid, String)> {
        let account = self.cached_account.as_ref()?;
        let plan = account.eligible(id, Utc::now(), false).ok()?;
        if !self.bound_memberships.contains(&plan.membership_id) {
            return None;
        }
        Some((plan.membership_id, plan.plan_name.clone()))
    }

    pub async fn handle_error(&mut self,app:&AppHandle,error:AppNotice)->AppNotice{
        diag_error!("runtime","handling error: {error:?}");
        if matches!(error,AppNotice::TokenReuseDetected|AppNotice::SessionExpired){
            self.authenticated=false;
            self.clear_account_state();
            if let Err(cleanup)=self.stop(app).await{diag_error!("runtime","cleanup during auth error failed: {cleanup:?}");let _=app.emit("notice",cleanup);}
            let _=app.emit("session-ended",&error);
        }
        error
    }

    async fn eligible(&mut self,app:&AppHandle,id:Option<Uuid>)->Result<(Uuid,String),AppNotice>{
        diag_info!("policy","checking eligibility and binding device for plan {id:?}");
        let auth=app.state::<Auth>();
        let data=auth.session.account_summary().await?;
        let summary:Account=decode(data)?;
        let plan=summary.eligible(id,Utc::now(),false)?;
        let id=plan.membership_id;
        let plan_name=plan.plan_name.clone();
        let device=DeviceMetadata::local()?;
        let bound=auth.session.bind_device(id,device.clone()).await?;
        let row:Device=decode(bound["device"].clone())?;
        if row.membership_id!=Some(id) || row.hwid!=device.hwid{
            diag_error!("policy","device binding verification mismatch for plan {id}");
            return Err(AppNotice::PlanInactive)
        }
        self.authenticated=true;
        self.cached_account=Some(summary);
        self.bound_memberships.insert(id);
        Ok((id,plan_name))
    }
    pub async fn connect(&mut self,app:&AppHandle,id:Option<Uuid>,tun:Option<bool>,system:Option<bool>)->Result<(),AppNotice>{
        diag_info!("connect","connect requested plan={id:?} tun={tun:?} system_proxy={system:?}");
        self.state.busy=true;self.publish(app);
        let started = Instant::now();
        let result=self.connect_inner(app,id,tun,system).await;
        self.state.busy=false;
        self.publish(app);
        if let Err(e)=result{return Err(self.handle_error(app,e).await)}
        let (plan_id, optimistic) = result.unwrap();
        diag_info!("connect-timing","connected successfully plan={plan_id} optimistic={optimistic} total_ms={}", started.elapsed().as_millis());
        self.spawn_post_connect_verify(app, plan_id, optimistic);
        Ok(())
    }
    fn spawn_post_connect_verify(&self, app: &AppHandle, plan_id: Uuid, verify_binding: bool) {
        let handle = app.clone();
        let expected_account = self.account_id.clone();
        tauri::async_runtime::spawn(async move {
            let Some(controller) = handle.try_state::<AppController>() else {
                return;
            };
            if controller.exiting.load(Ordering::Acquire) {
                return;
            }
            if verify_binding {
                let auth = handle.state::<Auth>();
                if let Ok(device) = DeviceMetadata::local() {
                    if let Err(err) = auth.session.bind_device(plan_id, device).await {
                        diag_warn!("connect","background device bind verification failed for plan {plan_id}: {err:?}");
                        let mut runtime = controller.runtime.lock().await;
                        if runtime.state.running && runtime.state.prefs.active_plan_id == Some(plan_id) {
                            match err {
                                AppNotice::TokenReuseDetected | AppNotice::SessionExpired => {
                                    let _ = runtime.handle_error(&handle, err).await;
                                    return;
                                }
                                AppNotice::DeviceLimitExceeded { .. }
                                | AppNotice::PlanInactive
                                | AppNotice::AccountDisabled => {
                                    runtime.bound_memberships.remove(&plan_id);
                                    let _ = runtime.stop(&handle).await;
                                    let _ = handle.emit("notice", err);
                                    return;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            if controller.exiting.load(Ordering::Acquire) {
                return;
            }
            {
                let mut runtime = controller.runtime.lock().await;
                if !runtime.state.running || runtime.account_id != expected_account {
                    return;
                }
                if let Err(err) = runtime.review(&handle).await {
                    diag_warn!("connect","post-connect account review failed: {err:?}");
                    return;
                }
            }
            if controller.exiting.load(Ordering::Acquire) {
                return;
            }
            let mut runtime = controller.runtime.lock().await;
            if !runtime.state.running
                || runtime.account_id != expected_account
                || runtime.state.prefs.active_plan_id != Some(plan_id)
            {
                return;
            }
            if let Err(err) = runtime.sync(&handle, plan_id).await {
                diag_warn!("connect","post-connect background ETag sync failed for plan {plan_id}: {err:?}");
            }
        });
    }
    async fn connect_inner(&mut self,app:&AppHandle,id:Option<Uuid>,tun:Option<bool>,system:Option<bool>)->Result<(Uuid, bool),AppNotice>{
        let t0 = Instant::now();
        let (id, name, optimistic) = if let Some((cached_id, cached_name)) = self.optimistic_eligible(id) {
            diag_info!("connect","using optimistic eligibility cache for plan {cached_id}");
            (cached_id, cached_name, true)
        } else {
            let (verified_id, verified_name) = self.eligible(app, id).await?;
            (verified_id, verified_name, false)
        };
        let eligible_ms = t0.elapsed().as_millis();
        let has_profile = self.has_valid_profile(id);
        if self.state.prefs.mode != ProxyMode::Direct && !has_profile {
            diag_warn!("connect","blocking connect for plan {id}: local node profile is not synced");
            return Err(AppNotice::NodesNotSynced);
        }
        if !has_profile {
            let auth=app.state::<Auth>();
            ProfileManager::sync(&auth.session,id,&self.profile_path(id)).await?;
        }
        let profile=self.profile(id)?;
        let mut next=self.state.prefs.clone();
        if let Some(tun)=tun{next.preferred_tun=tun;}
        if let Some(proxy)=system{next.preferred_system_proxy=proxy;}
        if !next.preferred_system_proxy && !next.preferred_tun{next.preferred_system_proxy=true;}
        next.active_plan_id=Some(id);
        let t_helper = Instant::now();
        let (effective_tun, helper_verified) = if next.preferred_tun {
            let helper=Helper::call(Request::Status).await;
            self.state.helper_installed=helper.is_ok();
            let compatible=helper.as_ref().is_ok_and(helper_client::is_compatible_status);
            self.state.helper_upgrade_required=self.state.helper_installed && !compatible;
            if !compatible{
                if tun==Some(true) || self.state.helper_upgrade_required{
                    self.publish(app);
                    return Err(if self.state.helper_installed{AppNotice::TunHelperUpgradeRequired}else{AppNotice::TunHelperRequired})
                }
                diag_warn!("connect","helper unavailable; downgrading connection to system proxy only");
                (false, false)
            }else{
                (true, true)
            }
        } else {
            (false, false)
        };
        let helper_status_ms = t_helper.elapsed().as_millis();
        let mut effective_prefs=next.clone();
        effective_prefs.preferred_tun=effective_tun;
        if !effective_prefs.preferred_tun && !effective_prefs.preferred_system_proxy{
            effective_prefs.preferred_system_proxy=true;
        }
        if self.state.running{self.stop(app).await?}
        let start=self.start(app,&effective_prefs,&profile.yaml,helper_verified).await;
        if let Err(e)=start{
            if let Err(cleanup)=self.stop(app).await{let _=app.emit("notice",cleanup);}
            return Err(e)
        }
        if let Err(e)=next.save(&self.dir){self.stop(app).await?;return Err(e)}
        self.state.prefs=next;
        self.state.active_plan_name=Some(name);
        diag_info!("connect-timing","connect_inner plan={id} optimistic={optimistic} eligible_ms={eligible_ms} helper_status_ms={helper_status_ms}");
        Ok((id, optimistic))
    }

    pub fn primary_proxy_group(&self) -> Option<&SelectableGroup> {
        self.proxy_groups.iter().find(|group| group.name == "Proxy")
            .or_else(|| self.proxy_groups.first())
    }

    async fn refresh_proxy_groups(&mut self, source: &str, prefs: &Preferences, restore_selections: bool) -> Result<(), AppNotice> {
        let parsed = MihomoYAMLProxyParser::parse(source)?;
        let mut live = if let Some(kernel) = &self.kernel {
            match kernel.proxies().await {
                Ok(proxies) => Some(proxies),
                Err(error) if restore_selections => return Err(error),
                Err(error) => {
                    diag_warn!("proxy-selection", "read kernel selections failed: {error:?}");
                    None
                }
            }
        } else { None };
        let mut groups: Vec<_> = parsed.groups.iter().filter(|group| group.kind.eq_ignore_ascii_case("select"))
            .map(|group| {
                let mut selection = SelectableGroup { name: group.name.clone(), members: group.proxies.clone(), now: None };
                selection.restore_saved(prefs);
                if let Some(actual) = live.as_ref().and_then(|proxies| proxies["proxies"].get(&selection.name)) {
                    if let Some(members) = actual["all"].as_array() {
                        selection.members = members.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                    }
                    selection.now = actual["now"].as_str().filter(|name| !name.is_empty()).map(str::to_owned);
                }
                selection
            }).collect();
        if let Some(kernel) = self.kernel.as_ref().filter(|_| restore_selections) {
            let mut selections: Vec<(String, String)> = Vec::new();
            for group in &mut groups {
                if let Some(node) = prefs.selected.get(&group.name).filter(|node| group.members.contains(node)) {
                    if group.now.as_deref() != Some(node.as_str()) {
                        selections.push((group.name.clone(), node.clone()));
                    }
                    group.now = Some(node.clone());
                    if group.name == "GLOBAL" {
                        if let Some(global) = live.as_mut().and_then(|proxies| proxies["proxies"].get_mut("GLOBAL")) {
                            global["now"] = node.as_str().into();
                        }
                    }
                }
            }
            if let Some(proxies) = &live {
                if let Some(target) = mihomo_core::global_proxy_target(&proxies["proxies"]["GLOBAL"], &parsed.groups) {
                    aurelix_shared::diag_info!("proxy-mode", "set default GLOBAL selector to {target:?}");
                    selections.push(("GLOBAL".to_owned(), target.to_owned()));
                }
            }
            if !selections.is_empty() {
                futures_util::future::try_join_all(
                    selections
                        .iter()
                        .map(|(group, node)| kernel.select(group, node)),
                )
                .await?;
            }
        }
        self.proxy_groups = groups;
        Ok(())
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
    async fn start(&mut self,app:&AppHandle,prefs:&Preferences,profile:&str,helper_verified:bool)->Result<(),AppNotice>{
        let t_watchdog = Instant::now();
        if prefs.preferred_system_proxy || prefs.preferred_tun { self.arm_watchdog()?; }
        let watchdog_ms = t_watchdog.elapsed().as_millis();
        let t_kernel = Instant::now();
        let use_helper=prefs.preferred_tun;
        if use_helper{
            if !helper_verified {
                let status=Helper::call(Request::Status).await?;
                if !helper_client::is_compatible_status(&status){
                    self.state.helper_installed=true;
                    self.state.helper_upgrade_required=true;
                    self.publish(app);
                    return Err(AppNotice::TunHelperUpgradeRequired)
                }
            }
            diag_info!("kernel","starting helper kernel (tun={}) port={}",prefs.preferred_tun,prefs.port);
            self.owns_helper.store(true, Ordering::Release);
            if let Err(err) = Helper::call(Request::StartCore(kernel::options(profile,prefs,prefs.preferred_tun,self.rules.rules()))).await {
                self.owns_helper.store(false, Ordering::Release);
                return Err(err);
            }
            self.state.helper_installed=true;
            self.state.helper_upgrade_required=false;
            self.state.tun=prefs.preferred_tun;
            self.kernel=Some(Kernel::Helper);
        }else{
            diag_info!("kernel","starting user kernel port={}",prefs.port);
            platform::ensure_geodata(app,&self.dir);
            self.ensure_writable_cache_db();
            let endpoint=platform::write_config(profile,prefs,self.rules.rules(),&self.dir)?;
            let sidecar=platform::sidecar().map_err(|_|AppNotice::KernelUnavailable)?;
            self.owns_user_core.store(true, Ordering::Release);
            if let Err(e) = self.process.start(&sidecar,&self.dir,&self.dir.join("runtime.yaml")) {
                self.owns_user_core.store(false, Ordering::Release);
                diag_error!("kernel","process.start failed: {e}");
                return Err(AppNotice::KernelUnavailable);
            }
            self.kernel=Some(Kernel::User(endpoint.clone()));
            self.state.tun=false;
            MihomoClient{endpoint}.wait_ready_with_check(||self.process.exit_status().map(|s|s.to_string())).await?;
        }
        let kernel_ready_ms = t_kernel.elapsed().as_millis();
        let t_post = Instant::now();
        if prefs.preferred_system_proxy {
            self.owns_proxy.store(true, Ordering::Release);
            let proxy_dir = self.dir.clone();
            let port = prefs.port;
            let proxy_task = tokio::task::spawn_blocking(move || platform::enable_proxy(&proxy_dir, port));
            let (groups_res, proxy_join) = tokio::join!(
                self.refresh_proxy_groups(profile, prefs, true),
                proxy_task
            );
            let proxy_res = match proxy_join {
                Ok(res) => res,
                Err(err) => {
                    diag_error!("proxy", "enable_proxy task join failed: {err}");
                    Err(AppNotice::SystemProxyFailed { detail: String::new() })
                }
            };
            if proxy_res.is_ok() {
                self.state.system_proxy = true;
            } else {
                self.owns_proxy.store(false, Ordering::Release);
            }
            groups_res?;
            proxy_res?;
        } else {
            self.refresh_proxy_groups(profile, prefs, true).await?;
        }
        let post_start_ms = t_post.elapsed().as_millis();
        diag_info!(
            "connect-timing",
            "start completed tun={} system_proxy={} watchdog_ms={watchdog_ms} kernel_ready_ms={kernel_ready_ms} post_start_ms={post_start_ms}",
            prefs.preferred_tun,
            prefs.preferred_system_proxy
        );
        self.state.running=true;
        self.listen(app);
        Ok(())
    }
    async fn reload(&mut self,app:&AppHandle,source:&str,prefs:&Preferences)->Result<(),AppNotice>{
        let Some(k)=self.kernel.clone() else{return Ok(())};
        self.cancel_streams();
        let result=k.reload(source,prefs,self.rules.rules(),&self.dir).await;
        if let Err(e)=result{self.stop(app).await?;return Err(e)}
        let result = self.refresh_proxy_groups(source,prefs,true).await;
        self.listen(app);
        result
    }
    pub async fn preferences(&mut self,app:&AppHandle,changes:Changes)->Result<(),AppNotice>{
        let previous=self.state.prefs.clone();let mut next=previous.clone();
        changes.apply(&mut next)?;
        if next.debug_log!=previous.debug_log{
            aurelix_shared::diag::set_enabled(next.debug_log);
        }
        let toggle=changes.tun.is_some() || changes.system_proxy.is_some();
        if toggle && !self.state.running && (changes.tun==Some(true)||changes.system_proxy==Some(true)){
            return self.connect(app,next.active_plan_id,Some(next.preferred_tun),Some(next.preferred_system_proxy)).await;
        }
        if changes.tun==Some(true) || changes.system_proxy==Some(true) { self.arm_watchdog()?; }
        let mut loaded_mode = false;
        let mut patched_mode = false;
        if self.state.running{
            let id=next.active_plan_id.ok_or(AppNotice::NoActivePlan)?;
            if toggle && !next.preferred_tun && !next.preferred_system_proxy {self.stop(app).await?;}
            else if previous.port!=next.port{
                let source=self.profile(id)?.yaml;
                let helper_status=Helper::call(Request::Status).await;
                let helper_available=helper_status.is_ok();
                let helper_compatible=helper_status.as_ref().is_ok_and(helper_client::is_compatible_status);
                self.state.helper_installed=helper_available;
                self.state.helper_upgrade_required=helper_available && !helper_compatible;
                if next.preferred_tun && !helper_compatible{
                    self.publish(app);
                    return Err(if helper_available{AppNotice::TunHelperUpgradeRequired}else{AppNotice::TunHelperRequired})
                }
                self.stop(app).await?;
                if let Err(e)=self.start(app,&next,&source,false).await{let _=self.stop(app).await;return Err(e)}
                loaded_mode = true;
            }else if changes.tun.is_some() && next.preferred_tun!=self.state.tun{
                if let Some(k @ Kernel::Helper)=self.kernel.clone(){
                    diag_info!("kernel","hot-switching TUN to {} on running helper kernel",next.preferred_tun);
                    k.set_tun(next.preferred_tun).await?;
                    self.state.tun=next.preferred_tun;
                    if next.preferred_system_proxy!=self.state.system_proxy{
                        if next.preferred_system_proxy{
                            self.owns_proxy.store(true, Ordering::Release);
                            if let Err(err) = platform::enable_proxy(&self.dir,next.port) {
                                self.owns_proxy.store(false, Ordering::Release);
                                return Err(err);
                            }
                        }else{
                            platform::restore_proxy(&self.dir)?;
                            self.owns_proxy.store(false, Ordering::Release);
                        }
                        self.state.system_proxy=next.preferred_system_proxy;
                    }
                }else{
                    let source=self.profile(id)?.yaml;
                    let mut helper_verified = false;
                    if next.preferred_tun {
                        let status=Helper::call(Request::Status).await.map_err(|_|AppNotice::TunHelperRequired)?;
                        if !helper_client::is_compatible_status(&status){
                            self.state.helper_installed=true;
                            self.state.helper_upgrade_required=true;
                            self.publish(app);
                            return Err(AppNotice::TunHelperUpgradeRequired)
                        }
                        self.state.helper_installed=true;
                        self.state.helper_upgrade_required=false;
                        helper_verified = true;
                    }
                    self.stop(app).await?;
                    if let Err(e)=self.start(app,&next,&source,helper_verified).await{let _=self.stop(app).await;return Err(e)}
                    loaded_mode = true;
                }
            }else{
                if next.allow_lan!=previous.allow_lan || next.log_level!=previous.log_level{
                    let source=self.profile(id)?.yaml;
                    self.reload(app,&source,&next).await?;
                    loaded_mode = true;
                }
                if next.preferred_system_proxy!=self.state.system_proxy{
                    if next.preferred_system_proxy{
                        self.owns_proxy.store(true, Ordering::Release);
                        if let Err(err) = platform::enable_proxy(&self.dir,next.port) {
                            self.owns_proxy.store(false, Ordering::Release);
                            return Err(err);
                        }
                    }else{
                        platform::restore_proxy(&self.dir)?;
                        self.owns_proxy.store(false, Ordering::Release);
                    }
                    self.state.system_proxy=next.preferred_system_proxy;
                }
            }
            if self.state.running && !loaded_mode && next.mode != previous.mode {
                let kernel = self.kernel.as_ref().ok_or(AppNotice::KernelNotReady)?;
                if next.mode == ProxyMode::Global {
                    let parsed = MihomoYAMLProxyParser::parse(&self.profile(id)?.yaml)?;
                    let proxies = kernel.proxies().await?;
                    kernel.ensure_global_proxy(&proxies, &parsed.groups).await?;
                }
                diag_info!("proxy-mode", "patch routing mode {:?} -> {:?}", previous.mode, next.mode);
                kernel.set_mode(next.mode).await?;
                patched_mode = true;
            }
        }
        if let Err(error) = next.save(&self.dir) {
            if patched_mode {
                if let Some(kernel) = &self.kernel {
                    if let Err(rollback) = kernel.set_mode(previous.mode).await {
                        diag_error!("proxy-mode", "restore previous routing mode failed: {rollback:?}");
                        self.state.prefs.mode = next.mode;
                        self.publish(app);
                    }
                }
            }
            return Err(error);
        }
        self.state.prefs=next;self.disarm_if_idle();self.publish(app);Ok(())
    }
    pub async fn sync(&mut self,app:&AppHandle,id:Uuid)->Result<(),AppNotice>{
        let auth=app.state::<Auth>();
        let mut plan_name=None;
        if self.state.running && self.state.prefs.active_plan_id!=Some(id){
            let (_, name)=match self.eligible(app,Some(id)).await {
                Ok(v) => v,
                Err(err) => return Err(self.handle_error(app, err).await),
            };
            plan_name=Some(name);
        }
        let changed=match ProfileManager::sync(&auth.session,id,&self.profile_path(id)).await {
            Ok(v) => v,
            Err(err) => return Err(self.handle_error(app, err).await),
        };
        let profile=self.profile(id)?;
        if changed || self.state.prefs.active_plan_id!=Some(id){
            self.reload(app,&profile.yaml,&self.state.prefs.clone()).await?;
        }
        if !self.state.running {
            self.refresh_proxy_groups(&profile.yaml, &self.state.prefs.clone(), false).await?;
        }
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
            self.cached_account = None;
            self.bound_memberships.clear();
        }
        self.account_id=account_id;
        self.cached_account=Some(account.clone());
        self.authenticated=true;
        let now=Utc::now();
        let active_id=self.state.prefs.active_plan_id;
        let mut raw_devices:Option<Value>=None;
        if self.state.running {
            let policy=match account.eligible(active_id,now,true){
                Ok(plan)=>{
                    let raw=match auth.session.devices().await{Ok(v)=>v,Err(e)=>return Err(self.handle_error(app,e).await)};
                    let devices:DeviceList=decode(raw.clone())?;
                    self.record_bound_devices(&devices.devices);
                    raw_devices=Some(raw);
                    plan.check_device(&devices.devices)
                }
                Err(e)=>Err(e),
            };
            if let Err(error)=policy{
                if !is_connection_policy_rejection(&error) {
                    return Err(error);
                }
                diag_warn!("policy","disconnecting plan {active_id:?} after eligibility review: {error:?}");
                let cleanup=self.stop(app).await;
                let _=app.emit("notice",&error);
                cleanup?;
            }
        }
        if let Some(id)=active_id{
            let plan=account.memberships.iter().find(|p|p.membership_id==id);
            self.state.active_plan_name=plan.map(|p|p.plan_name.clone());
            if plan.is_none() && !self.state.running {
                self.state.prefs.active_plan_id=None;
                self.proxy_groups.clear();
                self.state.prefs.save(&self.dir)?;
            } else if !self.state.running && self.proxy_groups.is_empty() && self.profile_path(id).is_file() {
                let result = match self.profile(id) {
                    Ok(profile) => self.refresh_proxy_groups(&profile.yaml, &self.state.prefs.clone(), false).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = result { diag_warn!("proxy-selection", "load cached selector groups failed: {error:?}"); }
            }
        }
        let auto_sync_target=if !self.state.running {
            account
                .active_plan(self.state.prefs.active_plan_id,now)
                .and_then(|plan|{
                    let missing_local=!self.has_valid_profile(plan.membership_id);
                    let needs_switch=self.state.prefs.active_plan_id!=Some(plan.membership_id);
                    let initial_check=!was_authenticated || switched_account;
                    if initial_check || missing_local || needs_switch {
                        Some((
                            self.account_id.clone(),
                            plan.membership_id,
                            plan.plan_name.clone(),
                            missing_local || needs_switch,
                        ))
                    } else {
                        None
                    }
                })
        }else{None};
        self.publish(app);
        let _=app.emit("account-updated",&value);
        if let Some(devices)=&raw_devices{
            let _=app.emit("devices-updated",devices);
        }
        if let Some((expected_account,plan_id,plan_name,must_have_profile))=auto_sync_target{
            let controller=app.state::<AppController>();
            if controller.auto_sync_in_flight.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_ok() {
                diag_info!("sync","scheduling background auto-sync for active plan {plan_id} ({plan_name}) must_have_profile={must_have_profile}");
                let handle=app.clone();
                tauri::async_runtime::spawn(async move{
                    struct Guard<'a>(&'a AtomicBool);
                    impl Drop for Guard<'_> {
                        fn drop(&mut self) { self.0.store(false, Ordering::Release); }
                    }
                    let controller=handle.state::<AppController>();
                    let _guard=Guard(&controller.auto_sync_in_flight);
                    let retry_delays: &[u64] = if must_have_profile { &[0, 2, 5, 10] } else { &[0] };
                    for (attempt, delay_secs) in retry_delays.iter().copied().enumerate() {
                        if delay_secs > 0 {
                            tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                        }
                        if controller.exiting.load(Ordering::Acquire){return;}
                        let mut runtime=controller.runtime.lock().await;
                        if !runtime.authenticated || runtime.account_id!=expected_account || runtime.state.running{return;}
                        match runtime.sync(&handle,plan_id).await{
                            Ok(())=>{
                                diag_info!("sync","background auto-sync succeeded for plan {plan_id} (attempt {})", attempt + 1);
                                if runtime.state.prefs.active_plan_id==Some(plan_id) && runtime.state.active_plan_name.as_deref()!=Some(plan_name.as_str()){
                                    runtime.state.active_plan_name=Some(plan_name);
                                    runtime.publish(&handle);
                                }
                                return;
                            }
                            Err(err)=>{
                                diag_error!("sync","background auto-sync failed for plan {plan_id} (attempt {}): {err:?}", attempt + 1);
                                let fatal=matches!(
                                    err,
                                    AppNotice::TokenReuseDetected
                                        | AppNotice::SessionExpired
                                        | AppNotice::AccountDisabled
                                        | AppNotice::NoActivePlan
                                        | AppNotice::PlanInactive
                                );
                                let _=runtime.handle_error(&handle,err).await;
                                if fatal {
                                    return;
                                }
                            }
                        }
                    }
                });
            }
        }
        Ok(value)
    }
    pub async fn unbind(&mut self,app:&AppHandle,id:Uuid)->Result<(),AppNotice>{
        let auth=app.state::<Auth>();
        let raw_devices = match auth.session.devices().await {
            Ok(v) => v,
            Err(err) => return Err(self.handle_error(app, err).await),
        };
        let devices:DeviceList=decode(raw_devices)?;
        let Some(target) = aurelix_service::policy::current_unbind_target(&devices.devices, id) else {
            diag_warn!("devices", "ignoring unbind request for non-current device {id}");
            return Ok(());
        };
        if self.state.running && target.membership_id.is_some() && target.membership_id==self.state.prefs.active_plan_id {
            self.stop(app).await?;
        }
        if let Err(err) = auth.session.unbind_device(id).await {
            return Err(self.handle_error(app, err).await);
        }
        self.bound_memberships.clear();
        self.review(app).await?;
        Ok(())
    }
    pub async fn nodes(&self)->Result<Value,AppNotice>{
        let Some(id)=self.state.prefs.active_plan_id else{return Ok(serde_json::json!({"proxies":[],"groups":[],"planId":null,"selectionRevision":self.selection_revision}))};
        let mut dto=serde_json::to_value(MihomoYAMLProxyParser::parse(&self.profile(id)?.yaml)?).map_err(|_|AppNotice::InvalidConfigYAML)?;
        let mut groups=dto.as_object_mut().and_then(|m|m.remove("proxy-groups")).unwrap_or_else(||serde_json::json!([]));
        let live = if let Some(kernel) = &self.kernel { Some(kernel.proxies().await?) } else { None };
        if let Some(groups) = groups.as_array_mut() {
            for group in groups {
                let name = group["name"].as_str().unwrap_or_default();
                if let Some(actual) = live.as_ref().and_then(|all| all["proxies"].get(name)) {
                    if let Some(now) = actual["now"].as_str().filter(|name| !name.is_empty()) {
                        group["now"] = now.into();
                    }
                    if actual["all"].is_array() { group["proxies"] = actual["all"].clone(); }
                } else if let Some(members) = group["proxies"].as_array() {
                    let selected = self.state.prefs.selected.get(name).filter(|node| {
                        members.iter().any(|member| member.as_str() == Some(node.as_str()))
                    }).map(String::as_str).or_else(|| members.first().and_then(Value::as_str));
                    if let Some(now) = selected { group["now"] = now.into(); }
                }
            }
        }
        dto["groups"]=groups;
        dto["planId"]=serde_json::json!(id);
        dto["selectionRevision"]=self.selection_revision.into();
        Ok(dto)
    }

    pub async fn select(&mut self, app: &AppHandle, plan_id: Uuid, group: String, node: String) -> Result<ProxySelection, AppNotice> {
        if self.state.prefs.active_plan_id != Some(plan_id) { return Err(AppNotice::NoActivePlan); }
        if self.proxy_groups.is_empty() {
            let profile = self.profile(plan_id)?;
            self.refresh_proxy_groups(&profile.yaml, &self.state.prefs.clone(), false).await?;
        }
        let Some(selection) = self.proxy_groups.iter_mut().find(|item| item.name == group) else {
            diag_warn!("proxy-selection", "selector group {group:?} is unavailable");
            return Err(AppNotice::ProxySelectionFailed);
        };
        if node.is_empty() || matches!(group.as_str(), "." | "..") || (self.kernel.is_none() && !selection.members.contains(&node)) {
            diag_warn!("proxy-selection", "group={group:?} cannot select node={node:?}");
            return Err(AppNotice::ProxySelectionFailed);
        }
        diag_info!("proxy-selection", "select group={group:?} node={node:?} running={}", self.state.running);
        if selection.now.as_deref() != Some(node.as_str()) {
            let mut next = self.state.prefs.clone();
            next.selected.insert(group.clone(), node.clone());
            next.save(&self.dir)?;
            if let Some(kernel) = &self.kernel {
                if let Err(error) = kernel.select(&group, &node).await {
                    diag_error!("proxy-selection", "kernel rejected group={group:?} node={node:?}: {error:?}");
                    if let Err(rollback) = self.state.prefs.save(&self.dir) {
                        diag_error!("proxy-selection", "restore saved selection failed: {rollback:?}");
                    }
                    return Err(AppNotice::ProxySelectionFailed);
                }
            }
            self.state.prefs = next;
            selection.now = Some(node.clone());
            if !selection.members.contains(&node) { selection.members.push(node.clone()); }
        }
        self.selection_revision += 1;
        let update = ProxySelection { plan_id, group, node, revision: self.selection_revision };
        if let Err(error) = app.emit("proxy-selected", &update) {
            diag_error!("proxy-selection", "emit proxy-selected failed: {error}");
        }
        if let Err(error) = app.emit("state-changed", &self.state) {
            diag_error!("proxy-selection", "emit state-changed failed: {error}");
        }
        crate::tray::refresh_node_checks(app, self, &update.group);
        Ok(update)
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
        self.state.prefs.active_plan_id=None;self.state.active_plan_name=None;self.state.prefs.selected.clear();self.state.prefs.favorites.clear();self.proxy_groups.clear();
        self.state.prefs.save(&self.dir)
    }
    pub fn custom_rules(&self) -> Vec<CustomRule> {
        self.rules.rules().to_vec()
    }

    async fn apply_rule_change(&mut self, app: &AppHandle, affected: &[CustomRule]) -> Result<(), AppNotice> {
        let _ = app.emit("rules-updated", self.rules.rules());
        if !self.state.running {
            return Ok(());
        }
        let Some(id) = self.state.prefs.active_plan_id else {
            return Ok(());
        };
        let profile = self.profile(id)?;
        let prefs = self.state.prefs.clone();
        self.reload(app, &profile.yaml, &prefs).await?;
        if !affected.is_empty() {
            self.close_matching_connections(affected).await;
        }
        Ok(())
    }

    async fn close_matching_connections(&self, rules: &[CustomRule]) {
        let Some(kernel) = self.kernel.as_ref() else {
            return;
        };
        let snapshot = match kernel.connections().await {
            Ok(v) => v,
            Err(err) => {
                diag_warn!("rules", "fetch active connections for rule match failed: {err:?}");
                return;
            }
        };
        let Some(list) = snapshot.get("connections").and_then(Value::as_array) else {
            return;
        };
        let mut ids = Vec::new();
        for conn in list {
            let Some(id_str) = conn.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Ok(id) = Uuid::parse_str(id_str) else {
                continue;
            };
            let meta = conn.get("metadata");
            let host = meta.and_then(|m| m.get("host")).and_then(Value::as_str);
            let dest_ip = meta.and_then(|m| m.get("destinationIP")).and_then(Value::as_str);
            if rules.iter().any(|rule| rule.matches_connection(host, dest_ip)) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return;
        }
        diag_info!("rules", "closing {} active connections matching updated rule(s)", ids.len());
        let results = futures_util::future::join_all(
            ids.into_iter().map(|id| kernel.close(Some(id))),
        )
        .await;
        for res in results {
            if let Err(err) = res {
                diag_warn!("rules", "close matching connection failed: {err:?}");
            }
        }
    }

    pub async fn add_custom_rule(
        &mut self,
        app: &AppHandle,
        raw_input: String,
        preferred_match_type: Option<CustomRuleMatchType>,
        action: CustomRuleAction,
    ) -> Result<CustomRule, AppNotice> {
        let parsed = parse_custom_rule_input(&raw_input, preferred_match_type)
            .map_err(AppNotice::from)?;
        let rule = self.rules.upsert(parsed.match_type, parsed.value, action);
        self.rules.save(&self.dir)?;
        self.apply_rule_change(app, std::slice::from_ref(&rule)).await?;
        Ok(rule)
    }

    pub async fn toggle_custom_rule(&mut self, app: &AppHandle, id: Uuid) -> Result<Vec<CustomRule>, AppNotice> {
        let Some(rule) = self.rules.toggle_enabled(id) else {
            return Ok(self.custom_rules());
        };
        self.rules.save(&self.dir)?;
        self.apply_rule_change(app, std::slice::from_ref(&rule)).await?;
        Ok(self.custom_rules())
    }

    pub async fn update_custom_rule_action(
        &mut self,
        app: &AppHandle,
        id: Uuid,
        action: CustomRuleAction,
    ) -> Result<Vec<CustomRule>, AppNotice> {
        let Some(rule) = self.rules.update_action(id, action) else {
            return Ok(self.custom_rules());
        };
        self.rules.save(&self.dir)?;
        self.apply_rule_change(app, std::slice::from_ref(&rule)).await?;
        Ok(self.custom_rules())
    }

    pub async fn delete_custom_rule(&mut self, app: &AppHandle, id: Uuid) -> Result<Vec<CustomRule>, AppNotice> {
        let Some(removed) = self.rules.delete(id) else {
            return Ok(self.custom_rules());
        };
        self.rules.save(&self.dir)?;
        let affected = if removed.is_enabled { vec![removed] } else { Vec::new() };
        self.apply_rule_change(app, &affected).await?;
        Ok(self.custom_rules())
    }

    pub async fn clear_custom_rules(&mut self, app: &AppHandle) -> Result<Vec<CustomRule>, AppNotice> {
        let previous = self.rules.clear_all();
        if previous.is_empty() {
            return Ok(Vec::new());
        }
        self.rules.save(&self.dir)?;
        let affected: Vec<CustomRule> = previous.into_iter().filter(|r| r.is_enabled).collect();
        self.apply_rule_change(app, &affected).await?;
        Ok(Vec::new())
    }

    pub fn focus_due(&mut self)->bool{
        if self.last_focus.is_some_and(|t|t.elapsed()<aurelix_shared::defaults::WINDOW_FOCUS_THROTTLE){return false}
        self.last_focus=Some(Instant::now());true
    }
}
fn decode<T:serde::de::DeserializeOwned>(v:Value)->Result<T,AppNotice>{serde_json::from_value(v).map_err(|e|{diag_error!("decode","failed to deserialize DTO {}: {e}",std::any::type_name::<T>());AppNotice::NetworkError{detail:String::new()}})}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_access_waits_for_startup_recovery_guard() {
        use std::{future::Future, task::{Context, Waker}};

        let dir = tempfile::tempdir().unwrap();
        let (controller, recovery) = AppController::open(dir.path().to_path_buf()).unwrap();
        let mut access = std::pin::pin!(controller.runtime.lock());
        let mut context = Context::from_waker(Waker::noop());

        assert!(access.as_mut().poll(&mut context).is_pending());
        drop(recovery);
        assert!(access.as_mut().poll(&mut context).is_ready());
    }

    #[test]
    fn recovery_leaves_live_and_partially_started_connections_untouched() {
        tauri::async_runtime::block_on(async {
            for (kernel, running, system_proxy, tun) in [
                (Some(Kernel::Helper), true, true, true),
                (Some(Kernel::Helper), false, false, false),
                (None, true, false, false),
                (None, false, true, false),
                (None, false, false, true),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let (_, mut runtime) = AppController::open(dir.path().to_path_buf()).unwrap();
                let snapshot = dir.path().join("proxy_snapshot.json");
                fs::write(&snapshot, b"active snapshot").unwrap();
                let has_kernel = kernel.is_some();
                runtime.kernel = kernel;
                runtime.state.running = running;
                runtime.state.system_proxy = system_proxy;
                runtime.state.tun = tun;

                runtime.recover().await.unwrap();

                assert!(!dir.path().join("watchdog.lock").exists());
                assert_eq!(fs::read(&snapshot).unwrap(), b"active snapshot");
                assert_eq!(runtime.kernel.is_some(), has_kernel);
                assert_eq!(runtime.state.running, running);
                assert_eq!(runtime.state.system_proxy, system_proxy);
                assert_eq!(runtime.state.tun, tun);
            }
        });
    }

    #[test]
    fn optimistic_eligibility_requires_cached_active_plan_and_bound_membership() {
        use aurelix_service::policy::{Plan, ServiceState, Status, User, UserStatus};

        let dir = tempfile::tempdir().unwrap();
        let (_, mut runtime) = AppController::open(dir.path().to_path_buf()).unwrap();
        let plan_id = Uuid::from_u128(42);
        let account = Account {
            user: User {
                status: UserStatus::Active,
            },
            memberships: vec![Plan {
                membership_id: plan_id,
                plan_name: "Pro".into(),
                expires_at: Some(Utc::now() + chrono::Duration::hours(2)),
                status: Status::Applied,
                service_state: Some(ServiceState::Active),
                monthly_traffic_bytes: Some("1000".into()),
                used_traffic_bytes: Some("100".into()),
                bound_device_count: Some(1),
            }],
            traffic: None,
        };

        // Without cache or bound membership -> must fall back to sync check
        assert!(runtime.optimistic_eligible(Some(plan_id)).is_none());

        runtime.cached_account = Some(account);
        // Cached account but device not yet bound -> must fall back to sync check
        assert!(runtime.optimistic_eligible(Some(plan_id)).is_none());

        // Recording current device binding enables optimistic connect
        runtime.record_bound_devices(&[Device {
            id: Uuid::from_u128(99),
            membership_id: Some(plan_id),
            hwid: "hwid".into(),
            is_current: true,
        }]);
        assert_eq!(
            runtime.optimistic_eligible(Some(plan_id)),
            Some((plan_id, "Pro".to_owned()))
        );

        // Clearing account state (logout / session expired) invalidates optimistic cache
        runtime.clear_account_state();
        assert!(runtime.optimistic_eligible(Some(plan_id)).is_none());
    }
}
