use aurelix_shared::{rules::CustomRule, AppNotice, ProxyMode};
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};

pub struct MihomoConfigBuilder<'a> {
    pub port: u16,
    pub allow_lan: bool,
    pub mode: ProxyMode,
    pub log_level: &'a str,
    pub controller: LocalController<'a>,
    pub tun: bool,
    pub custom_rules: &'a [CustomRule],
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
        let to_yaml_seq = |items: &[&str]| -> Value {
            Value::Sequence(items.iter().map(|s| Value::String((*s).to_owned())).collect())
        };
        if self.tun
            && map
                .get("dns")
                .and_then(|v| v.get("enable"))
                .and_then(Value::as_bool)
                != Some(true)
        {
            let mut dns = Mapping::new();
            dns.insert("enable".into(), Value::Bool(true));
            dns.insert("ipv6".into(), Value::Bool(false));
            dns.insert("enhanced-mode".into(), "fake-ip".into());
            dns.insert(
                "fake-ip-range".into(),
                aurelix_shared::defaults::FAKE_IP_RANGE.into(),
            );
            dns.insert(
                "default-nameserver".into(),
                to_yaml_seq(aurelix_shared::defaults::DEFAULT_NAMESERVERS),
            );
            dns.insert(
                "direct-nameserver".into(),
                to_yaml_seq(aurelix_shared::defaults::DIRECT_NAMESERVERS),
            );
            dns.insert("direct-nameserver-follow-policy".into(), Value::Bool(false));
            dns.insert(
                "nameserver".into(),
                to_yaml_seq(aurelix_shared::defaults::DIRECT_DOH_SERVERS),
            );
            map.insert("dns".into(), Value::Mapping(dns));
        } else if let Some(Value::Mapping(dns)) = map.get_mut("dns") {
            if dns.get("enable").and_then(Value::as_bool) == Some(true)
                && !dns.contains_key("direct-nameserver")
            {
                dns.insert(
                    "direct-nameserver".into(),
                    to_yaml_seq(aurelix_shared::defaults::DIRECT_NAMESERVERS),
                );
                dns.entry("direct-nameserver-follow-policy".into())
                    .or_insert(Value::Bool(false));
            }
        }
        let enabled_rules: Vec<&CustomRule> =
            self.custom_rules.iter().filter(|r| r.is_enabled).collect();
        if !enabled_rules.is_empty() {
            let proxy_target = resolve_primary_proxy_group(&map);
            let mut merged: Vec<Value> = enabled_rules
                .into_iter()
                .map(|rule| Value::String(rule.render_mihomo_rule(&proxy_target)))
                .collect();
            if let Some(existing) = map.get("rules").and_then(Value::as_sequence) {
                merged.extend(existing.iter().cloned());
            }
            map.insert("rules".into(), Value::Sequence(merged));
        }
        serde_yaml::to_string(&map).map_err(|_| AppNotice::InvalidConfigYAML)
    }
}

pub fn resolve_primary_proxy_group(map: &Mapping) -> String {
    if let Some(groups) = map.get("proxy-groups").and_then(Value::as_sequence) {
        let mut first_select: Option<&str> = None;
        let mut first_non_global: Option<&str> = None;
        for group in groups {
            let Some(name) = group.get("name").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            if name.eq_ignore_ascii_case("proxy") {
                return name.to_owned();
            }
            if first_select.is_none()
                && group
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("select"))
            {
                first_select = Some(name);
            }
            if first_non_global.is_none() && !name.eq_ignore_ascii_case("GLOBAL") {
                first_non_global = Some(name);
            }
        }
        if let Some(name) = first_select.or(first_non_global) {
            return name.to_owned();
        }
    }

    if let Some(rules) = map.get("rules").and_then(Value::as_sequence) {
        for rule in rules {
            let Some(raw) = rule.as_str() else { continue };
            let Some((kind, rest)) = raw.split_once(',') else {
                continue;
            };
            if kind.trim().eq_ignore_ascii_case("MATCH") {
                let target = rest.split(',').next().unwrap_or("").trim();
                if !target.is_empty()
                    && !target.eq_ignore_ascii_case("DIRECT")
                    && !target.eq_ignore_ascii_case("REJECT")
                {
                    return target.to_owned();
                }
            }
        }
    }

    "PROXY".to_owned()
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
            custom_rules: &[],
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
            custom_rules: &[],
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

    #[test]
    fn prepends_enabled_custom_rules_and_resolves_primary_group() {
        use aurelix_shared::rules::{CustomRuleAction, CustomRuleMatchType};

        let source = "\
proxies:
  - name: HK-01
    type: ss
proxy-groups:
  - name: Aurelix Select
    type: select
    proxies:
      - HK-01
rules:
  - DOMAIN-SUFFIX,cn,DIRECT
  - MATCH,Aurelix Select
";
        let mut disabled = CustomRule::new(
            CustomRuleMatchType::DomainSuffix,
            "disabled.test",
            CustomRuleAction::Direct,
        );
        disabled.is_enabled = false;
        let rules = vec![
            CustomRule::new(
                CustomRuleMatchType::DomainSuffix,
                "example.com",
                CustomRuleAction::Proxy,
            ),
            CustomRule::new(
                CustomRuleMatchType::IpCidr,
                "1.2.3.4/32",
                CustomRuleAction::Direct,
            ),
            CustomRule::new(
                CustomRuleMatchType::Domain,
                "ads.example.net",
                CustomRuleAction::Reject,
            ),
            disabled,
        ];
        let builder = MihomoConfigBuilder {
            port: 7890,
            allow_lan: false,
            mode: ProxyMode::Rule,
            log_level: "info",
            controller: LocalController::Pipe(r"\\.\pipe\test"),
            tun: false,
            custom_rules: &rules,
        };
        let yaml = builder.build(source).unwrap();
        let parsed: Value = serde_yaml::from_str(&yaml).unwrap();
        let out_rules: Vec<&str> = parsed["rules"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            out_rules,
            vec![
                "DOMAIN-SUFFIX,example.com,Aurelix Select",
                "IP-CIDR,1.2.3.4/32,DIRECT,no-resolve",
                "DOMAIN,ads.example.net,REJECT",
                "DOMAIN-SUFFIX,cn,DIRECT",
                "MATCH,Aurelix Select",
            ]
        );
    }

    #[test]
    fn custom_rules_handle_missing_empty_and_flow_rules_sections() {
        use aurelix_shared::rules::{CustomRuleAction, CustomRuleMatchType};

        let rule = vec![CustomRule::new(
            CustomRuleMatchType::DomainSuffix,
            "openai.com",
            CustomRuleAction::Proxy,
        )];
        let builder = MihomoConfigBuilder {
            port: 7890,
            allow_lan: false,
            mode: ProxyMode::Rule,
            log_level: "info",
            controller: LocalController::Pipe(r"\\.\pipe\test"),
            tun: false,
            custom_rules: &rule,
        };

        // Missing rules section, resolves Proxy group
        let missing = "proxies: []\nproxy-groups: [{name: Proxy, type: select, proxies: [DIRECT]}]\n";
        let cfg: Value = serde_yaml::from_str(&builder.build(missing).unwrap()).unwrap();
        assert_eq!(cfg["rules"][0], "DOMAIN-SUFFIX,openai.com,Proxy");

        // Empty rules: [], falls back to PROXY
        let empty = "proxies: []\nrules: []\n";
        let cfg: Value = serde_yaml::from_str(&builder.build(empty).unwrap()).unwrap();
        assert_eq!(cfg["rules"][0], "DOMAIN-SUFFIX,openai.com,PROXY");

        // Flow rules list with MATCH target fallback
        let flow = "proxies: []\nrules: [\"DOMAIN-SUFFIX,cn,DIRECT\", \"MATCH,AutoGroup\"]\n";
        let cfg: Value = serde_yaml::from_str(&builder.build(flow).unwrap()).unwrap();
        assert_eq!(cfg["rules"][0], "DOMAIN-SUFFIX,openai.com,AutoGroup");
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
