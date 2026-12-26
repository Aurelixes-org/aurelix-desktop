use aurelix_shared::{AppNotice, ProxyMode};
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};

pub struct MihomoConfigBuilder<'a> {
    pub port: u16,
    pub allow_lan: bool,
    pub mode: ProxyMode,
    pub log_level: &'a str,
    pub controller: LocalController<'a>,
    pub tun: bool,
}
pub enum LocalController<'a> {
    #[cfg(any(target_os = "linux", all(unix, test)))]
    Unix(&'a unix_controller::UnixController),
    Pipe(&'a str),
}

fn profile(source: &str) -> Result<Mapping, AppNotice> {
    if source.trim_start().starts_with('<') {
        return Err(AppNotice::InvalidConfigYAML);
    }
    let map: Mapping = serde_yaml::from_str(source).map_err(|_| AppNotice::InvalidConfigYAML)?;
    if map.is_empty() {
        return Err(AppNotice::InvalidConfigYAML);
    }
    Ok(map)
}
impl MihomoConfigBuilder<'_> {
    pub fn build(&self, source: &str) -> Result<String, AppNotice> {
        let mut map = profile(source)?;
        for key in [
            "external-controller",
            "external-controller-tls",
            "external-controller-unix",
            "external-controller-pipe",
            "secret",
            "port",
            "socks-port",
        ] {
            map.remove(key);
        }
        map.insert("external-controller".into(), "".into());
        let (key, address) = match self.controller {
            #[cfg(any(target_os = "linux", all(unix, test)))]
            LocalController::Unix(socket) => (
                "external-controller-unix",
                socket.path().to_str().ok_or(AppNotice::KernelUnavailable)?,
            ),
            LocalController::Pipe(path) => ("external-controller-pipe", path),
        };
        map.insert(key.into(), address.into());
        map.insert("mixed-port".into(), self.port.into());
        map.insert("allow-lan".into(), self.allow_lan.into());
        map.insert(
            "mode".into(),
            serde_yaml::to_value(self.mode).map_err(|_| AppNotice::InvalidConfigYAML)?,
        );
        map.insert("log-level".into(), self.log_level.into());
        let tun = format!(
            "{{enable: {}, stack: system, auto-route: true, auto-detect-interface: true, strict-route: true, dns-hijack: ['any:53', 'tcp://any:53']}}",
            self.tun
        );
        map.insert(
            "tun".into(),
            serde_yaml::from_str(&tun).map_err(|_| AppNotice::InvalidConfigYAML)?,
        );
        if self.tun
            && map
                .get("dns")
                .and_then(|v| v.get("enable"))
                .and_then(Value::as_bool)
                != Some(true)
        {
            let dns = "{enable: true, ipv6: false, enhanced-mode: fake-ip, fake-ip-range: 198.18.0.1/16, default-nameserver: [223.5.5.5, 119.29.29.29], direct-nameserver: ['https://dns.alidns.com/dns-query', 'https://doh.pub/dns-query', '223.5.5.5', '119.29.29.29'], direct-nameserver-follow-policy: false, nameserver: ['https://dns.alidns.com/dns-query', 'https://doh.pub/dns-query']}";
            map.insert(
                "dns".into(),
                serde_yaml::from_str(dns).map_err(|_| AppNotice::InvalidConfigYAML)?,
            );
        } else if let Some(Value::Mapping(dns)) = map.get_mut("dns") {
            if dns.get("enable").and_then(Value::as_bool) == Some(true)
                && !dns.contains_key("direct-nameserver")
            {
                let direct: Value = serde_yaml::from_str(
                    "['https://dns.alidns.com/dns-query', 'https://doh.pub/dns-query', '223.5.5.5', '119.29.29.29']",
                )
                .map_err(|_| AppNotice::InvalidConfigYAML)?;
                dns.insert("direct-nameserver".into(), direct);
                dns.entry("direct-nameserver-follow-policy".into())
                    .or_insert(Value::Bool(false));
            }
        }
        serde_yaml::to_string(&map).map_err(|_| AppNotice::InvalidConfigYAML)
    }
}
#[derive(Deserialize, Serialize)]
pub struct Node {
    pub name: String,
    #[serde(rename = "type")]
    pub protocol: String,
    pub server: String,
    pub port: u16,
}
#[derive(Deserialize, Serialize)]
pub struct Group {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub proxies: Vec<String>,
}
#[derive(Deserialize, Serialize)]
pub struct MihomoYAMLProxyParser {
    #[serde(default)]
    pub proxies: Vec<Node>,
    #[serde(rename = "proxy-groups", default)]
    pub groups: Vec<Group>,
}
impl MihomoYAMLProxyParser {
    pub fn parse(source: &str) -> Result<Self, AppNotice> {
        serde_yaml::from_value(Value::Mapping(profile(source)?))
            .map_err(|_| AppNotice::InvalidConfigYAML)
    }
}

pub fn global_proxy_target<'a>(global: &serde_json::Value, groups: &'a [Group]) -> Option<&'a str> {
    let current = global["now"].as_str().unwrap_or_default();
    if !current.is_empty() && !current.eq_ignore_ascii_case("DIRECT") && !current.eq_ignore_ascii_case("REJECT") {
        return None;
    }

    let members = global["all"].as_array()?;
    let eligible = |group: &&Group| {
        !matches!(group.name.as_str(), "DIRECT" | "REJECT" | "GLOBAL")
            && members.iter().any(|member| member.as_str() == Some(group.name.as_str()))
    };
    groups.iter().filter(eligible).find(|group| group.name == "Proxy")
        .or_else(|| groups.iter().find(eligible))
        .map(|group| group.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_defaults_to_primary_group_but_preserves_an_explicit_target() {
        let profile = MihomoYAMLProxyParser::parse(
            "proxy-groups: [{name: Auto, type: url-test}, {name: Proxy, type: select}]",
        ).unwrap();
        let mut global = serde_json::json!({
            "now":"DIRECT", "all":["DIRECT", "REJECT", "manual-node", "Auto", "Proxy"]
        });
        for current in ["", "DIRECT", "REJECT"] {
            global["now"] = current.into();
            assert_eq!(global_proxy_target(&global, &profile.groups), Some("Proxy"));
        }
        for current in ["manual-node", "Auto", "Proxy"] {
            global["now"] = current.into();
            assert_eq!(global_proxy_target(&global, &profile.groups), None);
        }
        global["now"] = "DIRECT".into();
        global["all"] = serde_json::json!(["DIRECT", "manual-node", "Auto"]);
        assert_eq!(global_proxy_target(&global, &profile.groups), Some("Auto"));
        assert_eq!(global_proxy_target(&global, &[]), None);
    }
    #[test]
    fn override_controller_and_dns() {
        let builder = MihomoConfigBuilder {
            port: 7890,
            allow_lan: false,
            mode: ProxyMode::Rule,
            log_level: "info",
            controller: LocalController::Pipe(r"\\.\pipe\test"),
            tun: true,
        };
        let yaml = builder
            .build("external-controller: 0.0.0.0:9090\nsecret: topsecret\nport: 7891\nsocks-port: 7892")
            .unwrap();
        let config: Value = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(config["external-controller"], "");
        assert!(config.get("secret").is_none());
        assert!(config.get("port").is_none());
        assert!(config.get("socks-port").is_none());
        assert_eq!(config["tun"]["enable"].as_bool(), Some(true));
        assert_eq!(config["tun"]["dns-hijack"][1], "tcp://any:53");
        assert_eq!(config["dns"]["enable"].as_bool(), Some(true));
        assert_eq!(config["dns"]["direct-nameserver-follow-policy"].as_bool(), Some(false));
        assert!(config["dns"]["direct-nameserver"].as_sequence().is_some_and(|s| !s.is_empty()));

        let disabled_tun_builder = MihomoConfigBuilder {
            port: 7890,
            allow_lan: false,
            mode: ProxyMode::Rule,
            log_level: "info",
            controller: LocalController::Pipe(r"\\.\pipe\test"),
            tun: false,
        };
        let disabled_yaml = disabled_tun_builder.build("proxies: []").unwrap();
        let disabled_cfg: Value = serde_yaml::from_str(&disabled_yaml).unwrap();
        assert_eq!(disabled_cfg["tun"]["enable"].as_bool(), Some(false));
        assert_eq!(disabled_cfg["tun"]["stack"], "system");
        assert_eq!(disabled_cfg["tun"]["auto-route"].as_bool(), Some(true));
        assert_eq!(
            disabled_cfg["tun"]["auto-detect-interface"].as_bool(),
            Some(true)
        );
        assert_eq!(disabled_cfg["tun"]["strict-route"].as_bool(), Some(true));
        assert_eq!(disabled_cfg["tun"]["dns-hijack"][0], "any:53");
        assert_eq!(disabled_cfg["tun"]["dns-hijack"][1], "tcp://any:53");

        let with_existing_dns = disabled_tun_builder
            .build("proxies: []\ndns:\n  enable: true\n  nameserver:\n    - https://dns.alidns.com/dns-query\n")
            .unwrap();
        let existing_dns_cfg: Value = serde_yaml::from_str(&with_existing_dns).unwrap();
        assert_eq!(
            existing_dns_cfg["dns"]["direct-nameserver-follow-policy"].as_bool(),
            Some(false)
        );
        assert!(existing_dns_cfg["dns"]["direct-nameserver"]
            .as_sequence()
            .is_some_and(|s| !s.is_empty()));
    }
    #[test]
    fn offline_profile() {
        let data=MihomoYAMLProxyParser::parse("proxies: [{name: HK, type: trojan, server: example.org, port: 443}]\nproxy-groups: [{name: Auto, type: select, proxies: [HK]}]").unwrap();
        assert_eq!(data.proxies[0].port, 443);
        assert_eq!(data.groups[0].proxies, ["HK"]);
        for input in ["", "<html>Error</html>", "[]"] {
            assert!(MihomoYAMLProxyParser::parse(input).is_err());
        }
    }
}
pub mod client;
#[cfg(any(windows, target_os = "linux"))]
pub mod latency;
pub mod process;

#[cfg(any(target_os = "linux", all(unix, test)))]
pub mod unix_controller;

#[cfg(any(windows, target_os = "linux", test))]
mod doh;
#[cfg(any(windows, target_os = "linux", test))]
mod quic_probe;

#[cfg(windows)]
pub mod windows_identity;
#[cfg(any(windows, test))]
pub mod windows_interface;
#[cfg(any(target_os = "linux", windows))]
pub mod process_exit;
