use aurelix_shared::{diag_error, AppNotice, ProxyMode};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::File, io, path::Path};
use tempfile::NamedTempFile;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Favorite { pub group: String, pub node: String }

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySelection {
    pub plan_id: Uuid,
    pub group: String,
    pub node: String,
    pub revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all="camelCase")]
pub struct Preferences {
    pub preferred_system_proxy:bool, pub preferred_tun:bool,
    pub mode:ProxyMode, pub port:u16, pub allow_lan:bool, pub log_level:String,
    pub active_plan_id:Option<Uuid>, pub favorites:Vec<Favorite>, pub selected:BTreeMap<String,String>,
    pub auto_updates:bool, pub onboarded:bool, pub debug_log:bool,
}
impl Default for Preferences{
    fn default()->Self{Self{preferred_system_proxy:true, preferred_tun:true, mode:ProxyMode::Rule,
        port:aurelix_shared::defaults::DEFAULT_PROXY_PORT,allow_lan:false,log_level:"info".into(), active_plan_id:None,favorites:Vec::new(),
        selected:BTreeMap::new(),auto_updates:true,onboarded:false,debug_log:aurelix_shared::diag::default_enabled()}}
}
impl Preferences {
    pub fn load(dir:&Path)->io::Result<Self>{
        match File::open(dir.join("preferences.json")){
            Ok(file)=>Ok(serde_json::from_reader(file)?),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(Self::default()),
            Err(e)=>Err(e)
        }
    }
    pub fn save(&self,dir:&Path)->Result<(),AppNotice>{
        let persist=||->io::Result<()>{
            let mut temp=NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut temp,self)?;
            temp.as_file().sync_all()?;temp.persist(dir.join("preferences.json"))?;Ok(())
        };
        persist().map_err(|e|{diag_error!("prefs","failed to save preferences.json: {e}");AppNotice::KernelUnavailable})
    }
}
#[derive(Default, Deserialize)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Changes {
    pub mode:Option<ProxyMode>, pub port:Option<u16>, pub allow_lan:Option<bool>,
    pub log_level:Option<String>, pub system_proxy:Option<bool>, pub tun:Option<bool>,
    pub auto_updates:Option<bool>,pub onboarded:Option<bool>,pub debug_log:Option<bool>,
}
impl Changes {
    pub fn apply(&self,prefs:&mut Preferences)->Result<(),AppNotice>{
        if let Some(mode)=self.mode{
            if mode==ProxyMode::Unknown{return Err(AppNotice::InvalidConfigYAML)}prefs.mode=mode;
        }
        if let Some(port)=self.port{
            if port<1024{return Err(AppNotice::InvalidPortRange)}prefs.port=port;
        }
        if let Some(level)=&self.log_level{
            if !matches!(level.as_str(),"silent"|"error"|"warning"|"info"|"debug"){return Err(AppNotice::InvalidConfigYAML)}
            prefs.log_level=level.clone();
        }
        if let Some(lan)=self.allow_lan{prefs.allow_lan=lan}
        if let Some(proxy)=self.system_proxy{prefs.preferred_system_proxy=proxy}
        if let Some(tun)=self.tun{prefs.preferred_tun=tun}
        if let Some(auto)=self.auto_updates{prefs.auto_updates=auto}
        if let Some(onboarded)=self.onboarded{prefs.onboarded=onboarded}
        if let Some(debug_log)=self.debug_log{prefs.debug_log=debug_log}
        Ok(())
    }
}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub struct DesktopState{
    #[serde(flatten)] pub prefs: Preferences,
    pub running:bool, pub busy:bool, pub system_proxy:bool,pub tun:bool,pub helper_installed:bool,
    pub helper_upgrade_required:bool,
    pub active_plan_name:Option<String>, pub recovered_proxy:bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn preferences_survive_disconnect_and_older_settings(){
        let mut prefs:Preferences=serde_json::from_str(r#"{"preferredTun":true}"#).unwrap();
        assert!(prefs.preferred_tun);assert_eq!(prefs.port,7890);
        let invalid=Changes{port:Some(1000),..Changes::default()};
        assert!(invalid.apply(&mut prefs).is_err());assert_eq!(prefs.port,7890);
    }
}
