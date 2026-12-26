use crate::{diag_error, AppNotice};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
};
use tempfile::NamedTempFile;
use uuid::Uuid;

pub const CUSTOM_RULES_FILE: &str = "custom_rules.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CustomRuleMatchType {
    #[serde(rename = "DOMAIN-SUFFIX")]
    DomainSuffix,
    #[serde(rename = "DOMAIN")]
    Domain,
    #[serde(rename = "DOMAIN-KEYWORD")]
    DomainKeyword,
    #[serde(rename = "IP-CIDR")]
    IpCidr,
    #[serde(rename = "IP-CIDR6")]
    IpCidr6,
}

impl CustomRuleMatchType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DomainSuffix => "DOMAIN-SUFFIX",
            Self::Domain => "DOMAIN",
            Self::DomainKeyword => "DOMAIN-KEYWORD",
            Self::IpCidr => "IP-CIDR",
            Self::IpCidr6 => "IP-CIDR6",
        }
    }

    pub const fn is_ip_rule(self) -> bool {
        matches!(self, Self::IpCidr | Self::IpCidr6)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CustomRuleAction {
    #[serde(rename = "DIRECT")]
    Direct,
    #[serde(rename = "PROXY")]
    Proxy,
    #[serde(rename = "REJECT")]
    Reject,
}

impl CustomRuleAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "DIRECT",
            Self::Proxy => "PROXY",
            Self::Reject => "REJECT",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomRule {
    pub id: Uuid,
    pub match_type: CustomRuleMatchType,
    pub value: String,
    pub action: CustomRuleAction,
    #[serde(default = "default_true")]
    pub is_enabled: bool,
    pub created_at: String,
}

impl CustomRule {
    pub fn new(
        match_type: CustomRuleMatchType,
        value: impl Into<String>,
        action: CustomRuleAction,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            match_type,
            value: value.into(),
            action,
            is_enabled: true,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        }
    }

    /// Renders a Mihomo rule string (e.g. `DOMAIN-SUFFIX,example.com,Proxy` or
    /// `IP-CIDR,1.2.3.4/32,DIRECT,no-resolve`).
    pub fn render_mihomo_rule(&self, proxy_target: &str) -> String {
        let resolved_target = match self.action {
            CustomRuleAction::Direct => "DIRECT",
            CustomRuleAction::Proxy => {
                if proxy_target.trim().is_empty() {
                    "PROXY"
                } else {
                    proxy_target
                }
            }
            CustomRuleAction::Reject => "REJECT",
        };
        if self.match_type.is_ip_rule() {
            format!(
                "{},{},{},no-resolve",
                self.match_type.as_str(),
                self.value,
                resolved_target
            )
        } else {
            format!(
                "{},{},{}",
                self.match_type.as_str(),
                self.value,
                resolved_target
            )
        }
    }

    /// Returns true if an active connection with the given host / destination IP
    /// matches this rule, used to close existing connections so updated rules take
    /// effect immediately.
    pub fn matches_connection(&self, host: Option<&str>, destination_ip: Option<&str>) -> bool {
        match self.match_type {
            CustomRuleMatchType::Domain => {
                let Some(host) = host.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                host.eq_ignore_ascii_case(&self.value)
            }
            CustomRuleMatchType::DomainSuffix => {
                let Some(host) = host.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                let host = host.to_ascii_lowercase();
                let target = self.value.to_ascii_lowercase();
                host == target
                    || host
                        .strip_suffix(&target)
                        .is_some_and(|prefix| prefix.ends_with('.'))
            }
            CustomRuleMatchType::DomainKeyword => {
                let Some(host) = host.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                host.to_ascii_lowercase()
                    .contains(&self.value.to_ascii_lowercase())
            }
            CustomRuleMatchType::IpCidr => {
                let Some(dest_ip) = destination_ip.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                ipv4_in_cidr(dest_ip, &self.value)
            }
            CustomRuleMatchType::IpCidr6 => {
                let Some(dest_ip) = destination_ip.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                ipv6_in_cidr(dest_ip, &self.value)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomRuleValidationError {
    Empty,
    InvalidSyntax,
}

impl From<CustomRuleValidationError> for AppNotice {
    fn from(value: CustomRuleValidationError) -> Self {
        match value {
            CustomRuleValidationError::Empty => AppNotice::CustomRuleEmpty,
            CustomRuleValidationError::InvalidSyntax => AppNotice::CustomRuleInvalid,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCustomRuleInput {
    pub match_type: CustomRuleMatchType,
    pub value: String,
}

/// Parses a user-supplied domain, URL, wildcard domain, IPv4/IPv6 address, or CIDR
/// into a normalized `(match_type, value)` pair.
pub fn parse_custom_rule_input(
    raw_input: &str,
    preferred: Option<CustomRuleMatchType>,
) -> Result<ParsedCustomRuleInput, CustomRuleValidationError> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err(CustomRuleValidationError::Empty);
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, ',' | '\n' | '\r' | '"' | '\''))
    {
        return Err(CustomRuleValidationError::InvalidSyntax);
    }

    if preferred == Some(CustomRuleMatchType::DomainKeyword) {
        let keyword = trimmed.to_ascii_lowercase();
        if keyword.chars().any(char::is_whitespace) || keyword.chars().any(char::is_control) {
            return Err(CustomRuleValidationError::InvalidSyntax);
        }
        return Ok(ParsedCustomRuleInput {
            match_type: CustomRuleMatchType::DomainKeyword,
            value: keyword,
        });
    }

    let cleaned = strip_url_wrapper(trimmed);
    if cleaned.is_empty() {
        return Err(CustomRuleValidationError::InvalidSyntax);
    }

    if let Some(normalized_v4) = normalize_ipv4_or_cidr(&cleaned) {
        if let Some(pref) = preferred {
            if pref != CustomRuleMatchType::IpCidr {
                return Err(CustomRuleValidationError::InvalidSyntax);
            }
        }
        return Ok(ParsedCustomRuleInput {
            match_type: CustomRuleMatchType::IpCidr,
            value: normalized_v4,
        });
    }

    if let Some(normalized_v6) = normalize_ipv6_or_cidr(&cleaned) {
        if let Some(pref) = preferred {
            if pref != CustomRuleMatchType::IpCidr6 {
                return Err(CustomRuleValidationError::InvalidSyntax);
            }
        }
        return Ok(ParsedCustomRuleInput {
            match_type: CustomRuleMatchType::IpCidr6,
            value: normalized_v6,
        });
    }

    if preferred.is_some_and(CustomRuleMatchType::is_ip_rule) {
        return Err(CustomRuleValidationError::InvalidSyntax);
    }

    let mut domain = cleaned.to_ascii_lowercase();
    while let Some(rest) = domain.strip_prefix("*.") {
        domain = rest.to_owned();
    }
    while let Some(rest) = domain.strip_prefix('.') {
        domain = rest.to_owned();
    }
    while let Some(rest) = domain.strip_suffix('.') {
        domain = rest.to_owned();
    }

    if !is_valid_domain(&domain) {
        return Err(CustomRuleValidationError::InvalidSyntax);
    }

    Ok(ParsedCustomRuleInput {
        match_type: preferred.unwrap_or(CustomRuleMatchType::DomainSuffix),
        value: domain,
    })
}

fn strip_url_wrapper(input: &str) -> String {
    let mut value = input;
    if let Some((_, rest)) = value.split_once("://") {
        value = rest;
    }

    if !looks_like_cidr(value) {
        if let Some((before, _)) = value.split_once('/') {
            value = before;
        }
        if let Some((before, _)) = value.split_once('?') {
            value = before;
        }
        if let Some((before, _)) = value.split_once('#') {
            value = before;
        }
    }

    // Strip bracketed IPv6 with optional port: [2001:db8::1]:443 -> 2001:db8::1
    if let Some(rest) = value.strip_prefix('[') {
        if let Some((inner, _)) = rest.split_once(']') {
            return inner.trim().to_owned();
        }
    }

    // Strip host:port for IPv4 or domain (exactly one colon and numeric port)
    if value.bytes().filter(|&b| b == b':').count() == 1 {
        if let Some((host, port)) = value.split_once(':') {
            if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
                value = host;
            }
        }
    }

    value.trim().to_owned()
}

fn looks_like_cidr(value: &str) -> bool {
    let mut parts = value.split('/');
    let Some(host) = parts.next() else {
        return false;
    };
    let Some(prefix_str) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || prefix_str.is_empty() || !prefix_str.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    host.parse::<Ipv4Addr>().is_ok() || host.parse::<Ipv6Addr>().is_ok()
}

fn normalize_ipv4_or_cidr(input: &str) -> Option<String> {
    let parts: Vec<&str> = input.split('/').collect();
    match parts.as_slice() {
        [ip] => {
            let parsed = ip.parse::<Ipv4Addr>().ok()?;
            Some(format!("{parsed}/32"))
        }
        [ip, prefix] => {
            let parsed = ip.parse::<Ipv4Addr>().ok()?;
            let prefix = prefix.parse::<u8>().ok()?;
            if prefix > 32 {
                return None;
            }
            Some(format!("{parsed}/{prefix}"))
        }
        _ => None,
    }
}

fn normalize_ipv6_or_cidr(input: &str) -> Option<String> {
    let parts: Vec<&str> = input.split('/').collect();
    match parts.as_slice() {
        [ip] => {
            ip.parse::<Ipv6Addr>().ok()?;
            Some(format!("{}/128", ip.to_ascii_lowercase()))
        }
        [ip, prefix] => {
            ip.parse::<Ipv6Addr>().ok()?;
            let prefix = prefix.parse::<u8>().ok()?;
            if prefix > 128 {
                return None;
            }
            Some(format!("{}/{prefix}", ip.to_ascii_lowercase()))
        }
        _ => None,
    }
}

pub fn is_valid_domain(domain: &str) -> bool {
    if domain.is_empty() || domain.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    // TLD cannot be all-numeric (prevents malformed IPv4 like "999.1.1.1" from matching as a domain).
    if labels
        .last()
        .is_some_and(|tld| !tld.is_empty() && tld.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    for label in labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        {
            return false;
        }
    }
    true
}

pub fn ipv4_in_cidr(ip: &str, cidr: &str) -> bool {
    let Some((net_str, prefix_str)) = cidr.split_once('/') else {
        return ip == cidr;
    };
    let (Ok(target), Ok(network), Ok(prefix)) = (
        ip.parse::<Ipv4Addr>(),
        net_str.parse::<Ipv4Addr>(),
        prefix_str.parse::<u32>(),
    ) else {
        return false;
    };
    if prefix > 32 {
        return false;
    }
    if prefix == 0 {
        return true;
    }
    let mask = !0u32 << (32 - prefix);
    (u32::from(target) & mask) == (u32::from(network) & mask)
}

pub fn ipv6_in_cidr(ip: &str, cidr: &str) -> bool {
    let Some((net_str, prefix_str)) = cidr.split_once('/') else {
        return ip.eq_ignore_ascii_case(cidr);
    };
    let (Ok(target), Ok(network), Ok(prefix)) = (
        ip.parse::<Ipv6Addr>(),
        net_str.parse::<Ipv6Addr>(),
        prefix_str.parse::<usize>(),
    ) else {
        return false;
    };
    if prefix > 128 {
        return false;
    }
    let target_bytes = target.octets();
    let network_bytes = network.octets();
    let full_bytes = prefix / 8;
    let remaining_bits = prefix % 8;
    if target_bytes[..full_bytes] != network_bytes[..full_bytes] {
        return false;
    }
    if remaining_bits > 0 {
        let mask = 0xFFu8 << (8 - remaining_bits);
        if (target_bytes[full_bytes] & mask) != (network_bytes[full_bytes] & mask) {
            return false;
        }
    }
    true
}

/// Validates a rule loaded from untrusted IPC or disk before injecting into Mihomo config.
pub fn validate_rule(rule: &CustomRule) -> bool {
    parse_custom_rule_input(&rule.value, Some(rule.match_type))
        .is_ok_and(|parsed| parsed.match_type == rule.match_type)
}

#[derive(Debug, Default, Clone)]
pub struct RuleStore {
    rules: Vec<CustomRule>,
}

impl RuleStore {
    pub fn load(dir: &Path) -> io::Result<Self> {
        match File::open(dir.join(CUSTOM_RULES_FILE)) {
            Ok(file) => {
                let rules: Vec<CustomRule> = serde_json::from_reader(file)?;
                Ok(Self { rules })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), AppNotice> {
        let persist = || -> io::Result<()> {
            let mut temp = NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(&mut temp, &self.rules)?;
            temp.as_file().sync_all()?;
            temp.persist(dir.join(CUSTOM_RULES_FILE))?;
            Ok(())
        };
        persist().map_err(|e| {
            diag_error!("rules", "failed to save {CUSTOM_RULES_FILE}: {e}");
            AppNotice::KernelUnavailable
        })
    }

    pub fn rules(&self) -> &[CustomRule] {
        &self.rules
    }

    pub fn enabled_rules(&self) -> Vec<CustomRule> {
        self.rules.iter().filter(|r| r.is_enabled).cloned().collect()
    }

    /// Inserts a new rule at the top (highest priority), or updates an existing
    /// `(match_type, value)` rule (case-insensitive), re-enables it, and moves it to the top.
    pub fn upsert(
        &mut self,
        match_type: CustomRuleMatchType,
        value: String,
        action: CustomRuleAction,
    ) -> CustomRule {
        let key = value.to_ascii_lowercase();
        if let Some(idx) = self
            .rules
            .iter()
            .position(|r| r.match_type == match_type && r.value.to_ascii_lowercase() == key)
        {
            let mut existing = self.rules.remove(idx);
            existing.action = action;
            existing.is_enabled = true;
            self.rules.insert(0, existing.clone());
            return existing;
        }
        let created = CustomRule::new(match_type, value, action);
        self.rules.insert(0, created.clone());
        created
    }

    pub fn toggle_enabled(&mut self, id: Uuid) -> Option<CustomRule> {
        let rule = self.rules.iter_mut().find(|r| r.id == id)?;
        rule.is_enabled = !rule.is_enabled;
        Some(rule.clone())
    }

    pub fn update_action(&mut self, id: Uuid, action: CustomRuleAction) -> Option<CustomRule> {
        let rule = self.rules.iter_mut().find(|r| r.id == id)?;
        if rule.action == action {
            return None;
        }
        rule.action = action;
        Some(rule.clone())
    }

    pub fn delete(&mut self, id: Uuid) -> Option<CustomRule> {
        let idx = self.rules.iter().position(|r| r.id == id)?;
        Some(self.rules.remove(idx))
    }

    pub fn clear_all(&mut self) -> Vec<CustomRule> {
        std::mem::take(&mut self.rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_domains_urls_wildcards_ips_and_rejects_invalid() {
        assert_eq!(
            parse_custom_rule_input("Example.COM", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::DomainSuffix,
                value: "example.com".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("https://api.example.com:8443/v1/test?foo=bar", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::DomainSuffix,
                value: "api.example.com".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("*.corp.internal", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::DomainSuffix,
                value: "corp.internal".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("docs.apple.com", Some(CustomRuleMatchType::Domain)).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::Domain,
                value: "docs.apple.com".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("OpenAI", Some(CustomRuleMatchType::DomainKeyword)).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::DomainKeyword,
                value: "openai".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("1.1.1.1", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::IpCidr,
                value: "1.1.1.1/32".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("10.0.0.0/8", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::IpCidr,
                value: "10.0.0.0/8".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("2001:db8::1", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::IpCidr6,
                value: "2001:db8::1/128".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("[2001:db8::2]:443", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::IpCidr6,
                value: "2001:db8::2/128".into()
            }
        );
        assert_eq!(
            parse_custom_rule_input("2001:db8::/32", None).unwrap(),
            ParsedCustomRuleInput {
                match_type: CustomRuleMatchType::IpCidr6,
                value: "2001:db8::/32".into()
            }
        );

        assert_eq!(
            parse_custom_rule_input("   ", None),
            Err(CustomRuleValidationError::Empty)
        );
        for bad in [
            "bad,rule",
            "bad\"quote.com",
            "bad'quote.com",
            "line1\nline2.com",
            "notadomain",
            "999.1.1.1",
            "10.0.0.0/33",
            "2001:db8::/129",
        ] {
            assert_eq!(
                parse_custom_rule_input(bad, None),
                Err(CustomRuleValidationError::InvalidSyntax),
                "expected invalid for {bad:?}"
            );
        }
    }

    #[test]
    fn matches_connections_for_domains_and_cidrs() {
        let suffix = CustomRule::new(
            CustomRuleMatchType::DomainSuffix,
            "example.com",
            CustomRuleAction::Direct,
        );
        assert!(suffix.matches_connection(Some("example.com"), None));
        assert!(suffix.matches_connection(Some("sub.example.com"), None));
        assert!(!suffix.matches_connection(Some("notexample.com"), None));

        let exact = CustomRule::new(
            CustomRuleMatchType::Domain,
            "api.example.com",
            CustomRuleAction::Proxy,
        );
        assert!(exact.matches_connection(Some("API.EXAMPLE.COM"), None));
        assert!(!exact.matches_connection(Some("v2.api.example.com"), None));

        let keyword = CustomRule::new(
            CustomRuleMatchType::DomainKeyword,
            "openai",
            CustomRuleAction::Proxy,
        );
        assert!(keyword.matches_connection(Some("chat.openai.com"), None));
        assert!(!keyword.matches_connection(Some("example.com"), None));

        let v4 = CustomRule::new(
            CustomRuleMatchType::IpCidr,
            "192.168.1.0/24",
            CustomRuleAction::Direct,
        );
        assert!(v4.matches_connection(None, Some("192.168.1.42")));
        assert!(!v4.matches_connection(None, Some("192.168.2.1")));

        let v6 = CustomRule::new(
            CustomRuleMatchType::IpCidr6,
            "2001:db8::/32",
            CustomRuleAction::Reject,
        );
        assert!(v6.matches_connection(None, Some("2001:db8:1::5")));
        assert!(!v6.matches_connection(None, Some("2001:db9::1")));
    }

    #[test]
    fn rule_store_persists_and_upserts_to_top() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = RuleStore::load(dir.path()).unwrap();
        assert!(store.rules().is_empty());

        let first = store.upsert(
            CustomRuleMatchType::DomainSuffix,
            "example.com".into(),
            CustomRuleAction::Direct,
        );
        let second = store.upsert(
            CustomRuleMatchType::IpCidr,
            "1.1.1.1/32".into(),
            CustomRuleAction::Proxy,
        );
        assert_eq!(store.rules()[0].id, second.id);
        assert_eq!(store.rules()[1].id, first.id);

        // Disable first, then upsert same key with new action -> re-enabled and moved to top
        store.toggle_enabled(first.id);
        assert!(!store.rules()[1].is_enabled);
        let updated = store.upsert(
            CustomRuleMatchType::DomainSuffix,
            "EXAMPLE.COM".into(),
            CustomRuleAction::Reject,
        );
        assert_eq!(updated.id, first.id);
        assert_eq!(updated.action, CustomRuleAction::Reject);
        assert!(updated.is_enabled);
        assert_eq!(store.rules().len(), 2);
        assert_eq!(store.rules()[0].id, first.id);

        store.save(dir.path()).unwrap();
        let reloaded = RuleStore::load(dir.path()).unwrap();
        assert_eq!(reloaded.rules(), store.rules());
    }
}
