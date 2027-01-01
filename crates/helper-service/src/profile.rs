//! Only the Control subscription renderer's supported node fields cross the privilege boundary.
//! Files, executable paths, controller addresses and provider URLs belong to the daemon.
use aurelix_shared::AppNotice;
use helper_client::StartOptions;
use serde_json::{json,Map,Value};
use std::collections::HashSet;

fn invalid()->AppNotice{AppNotice::InvalidConfigYAML}
fn list<'a>(obj:&'a Value,key:&str,limit:usize)->Result<&'a Vec<Value>,AppNotice>{
    obj.get(key).and_then(Value::as_array).filter(|a|a.len()<=limit).ok_or_else(invalid)
}
fn text<'a>(obj:&'a Value,key:&str)->Result<&'a str,AppNotice>{
    obj[key].as_str().filter(|s|!s.is_empty() && s.len()<=2048 && !s.chars().any(char::is_control)).ok_or_else(invalid)
}
fn proxy(node:&Value)->Result<Value,AppNotice>{
    let kind=text(node,"type")?;
    if !matches!(kind,"vless"|"vmess"|"trojan"|"hysteria2"){return Err(invalid())}
    let server=text(node,"server")?;
    if server.len()>253 || !server.bytes().all(|c|c.is_ascii_alphanumeric() || matches!(c,b'.'|b'-'|b':')){return Err(invalid())}
    let port=node["port"].as_u64().filter(|p|(1..=65535).contains(p)).ok_or_else(invalid)?;
    let mut result=json!({"type":kind,"name":text(node,"name")?,"server":server,"port":port});
    let credential=if matches!(kind,"trojan"|"hysteria2"){"password"}else{"uuid"};
    result[credential]=json!(text(node,credential)?);
    for key in ["sni","servername","fingerprint","ports","obfs-password","flow"]{
        if node.get(key).is_some(){result[key]=json!(text(node,key)?);}
    }
    if kind!="hysteria2"{result["tls"]=true.into();result["udp"]=true.into();result["network"]="tcp".into();}
    if kind=="vmess"{result["alterId"]=0.into();result["cipher"]="auto".into();}
    if node["obfs"]=="salamander"{result["obfs"]="salamander".into();}
    if let Some(opts)=node.get("reality-opts"){
        result["client-fingerprint"]="chrome".into();
        result["reality-opts"]=json!({"public-key":text(opts,"public-key")?, "short-id":opts["short-id"].as_str().unwrap_or(""), "support-x25519mlkem768":opts["support-x25519mlkem768"].as_bool().unwrap_or(false)});
    }
    Ok(result)
}
pub fn render(options:&StartOptions)->Result<String,AppNotice>{
    if options.port<1024{return Err(AppNotice::InvalidPortRange)}
    if matches!(options.mode,aurelix_shared::ProxyMode::Unknown) || !["debug","info","warning","error","silent"].contains(&options.log_level.as_str()){return Err(invalid())}
    let source:Value=serde_yaml::from_str(&options.profile).map_err(|_|invalid())?;
    let nodes=list(&source,"proxies",4096)?.iter().map(proxy).collect::<Result<Vec<_>,_>>()?;
    let groups_src=list(&source,"proxy-groups",128)?;
    let mut names:HashSet<String>=["DIRECT","REJECT"].into_iter().map(String::from).collect();
    for entry in nodes.iter().chain(groups_src.iter()){
        if !names.insert(text(entry,"name")?.to_owned()){return Err(invalid())}
    }
    let mut groups=vec![];
    for group in groups_src{
        let kind=text(group,"type")?;
        if !matches!(kind,"select"|"url-test"|"fallback"){return Err(invalid())}
        let members=list(group,"proxies",4096)?;
        if members.is_empty() || members.iter().any(|v|v.as_str().is_none_or(|name|!names.contains(name))){return Err(invalid())}
        let mut value=json!({"name":text(group,"name")?,"type":kind,"proxies":members});
        if kind!="select"{
            value["url"] = aurelix_shared::defaults::CONNECTIVITY_CHECK_URL.into();
            value["interval"]=300.into();value["tolerance"]=50.into();value["expected-status"]="204".into();
        }
        groups.push(value);
    }
    let rules=list(&source,"rules",65536)?;
    for rule in rules {
        let raw=rule.as_str().filter(|s|s.len()<=4096 && !s.chars().any(char::is_control)).ok_or_else(invalid)?;
        let parts:Vec<_>=raw.split(',').collect();
        let policy=match parts.as_slice(){
            ["MATCH",p]=>p,
            [kind,_,p]|[kind,_,p,"no-resolve"] if matches!(*kind,"DOMAIN"|"DOMAIN-KEYWORD"|"DOMAIN-SUFFIX"|"IP-CIDR"|"IP-CIDR6"|"DST-PORT"|"PROCESS-NAME"|"GEOSITE"|"GEOIP")=>p,
            _=>return Err(invalid())
        };
        if !names.contains(*policy){return Err(invalid())}
    }
    let mut config=Map::new();config.insert("proxies".into(),nodes.into());config.insert("proxy-groups".into(),groups.into());config.insert("rules".into(),rules.clone().into());
    config.insert("geodata-mode".into(),true.into());
    let mut fake_ip_filter: Vec<Value> = vec!["+.lan".into(), "+.local".into(), "+.home.arpa".into()];
    let mut nameserver_policy = Map::new();
    let direct_doh = json!(aurelix_shared::defaults::DIRECT_DOH_SERVERS);
    for domain in aurelix_shared::endpoints::direct_dns_wildcards() {
        fake_ip_filter.push(domain.clone().into());
        nameserver_policy.insert(domain.clone(), direct_doh.clone());
    }
    nameserver_policy.insert("geosite:cn".into(), direct_doh);
    config.insert("dns".into(),json!({
        "enable":true,
        "ipv6":false,
        "enhanced-mode":"fake-ip",
        "fake-ip-range":aurelix_shared::defaults::FAKE_IP_RANGE,
        "fake-ip-filter":fake_ip_filter,
        "default-nameserver":aurelix_shared::defaults::DEFAULT_NAMESERVERS,
        "proxy-server-nameserver":aurelix_shared::defaults::DEFAULT_NAMESERVERS,
        "direct-nameserver":aurelix_shared::defaults::DIRECT_NAMESERVERS,
        "direct-nameserver-follow-policy":false,
        "nameserver":aurelix_shared::defaults::DIRECT_DOH_SERVERS,
        "nameserver-policy":nameserver_policy,
        "fallback":aurelix_shared::defaults::FALLBACK_DOH_SERVERS,
        "fallback-filter":{"geoip":true,"geoip-code":"CN"}
    }));
    serde_yaml::to_string(&config).map_err(|_|invalid())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn reconstructs_profile_and_pins_resource_locations(){
        let options=StartOptions{profile:"proxies: [{name: node, type: vless, server: node.example, port: 443, uuid: test}]\nproxy-groups: [{name: Select, type: select, proxies: [node]}]\nrules: ['MATCH,Select']\nexternal-controller: 0.0.0.0:1234\nexternal-ui: /tmp/web".into(),port:7890,allow_lan:false,mode:aurelix_shared::ProxyMode::Rule,log_level:"info".into(),tun:false,custom_rules:vec![]};
        let cfg:Value=serde_yaml::from_str(&render(&options).unwrap()).unwrap();
        assert!(cfg.get("external-controller").is_none());assert!(cfg.get("external-ui").is_none());
        assert_eq!(cfg["proxy-groups"][0]["name"],"Select");
        assert_eq!(cfg["dns"]["direct-nameserver-follow-policy"], false);
        assert!(cfg["dns"]["direct-nameserver"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(cfg["dns"]["nameserver-policy"].get("geosite:geolocation-!cn").is_none());
    }
}
