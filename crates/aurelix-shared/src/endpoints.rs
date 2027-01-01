use serde::Deserialize;
use std::{net::IpAddr, sync::OnceLock};

const ENDPOINTS_JSON: &str = include_str!("../../../config/endpoints.json");

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndpointsConfig {
    portal_base_url: String,
    releases_base_url: String,
    #[serde(default)]
    extra_direct_domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedEndpoints {
    portal_base_url: String,
    pricing_url: String,
    register_url: String,
    releases_base_url: String,
    updater_manifest_url: String,
    proxy_bypass_hosts: Vec<String>,
    direct_dns_wildcards: Vec<String>,
}

fn trim_trailing_slash(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_owned()
}

fn extract_host(url_or_host: &str) -> Option<String> {
    let trimmed = url_or_host.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, rest)| rest)
        .unwrap_or(authority);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next()?
    } else {
        host_port.split(':').next()?
    };
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    (!clean.is_empty()).then_some(clean)
}

fn apex_domain(host: &str) -> Option<String> {
    if host.parse::<IpAddr>().is_ok() {
        return None;
    }
    let labels: Vec<&str> = host.split('.').filter(|s| !s.is_empty()).collect();
    if labels.len() < 2 {
        return None;
    }
    if labels.len() == 2 {
        return Some(labels.join("."));
    }
    let second_last = labels[labels.len() - 2];
    let keep = if matches!(second_last, "co" | "com" | "org" | "net" | "edu" | "gov" | "ac") {
        3
    } else {
        2
    };
    Some(labels[labels.len().saturating_sub(keep)..].join("."))
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !item.is_empty() && !list.iter().any(|existing| existing == &item) {
        list.push(item);
    }
}

fn resolve_from(
    json_str: &str,
    api_override: Option<&str>,
    pricing_override: Option<&str>,
    register_override: Option<&str>,
    releases_override: Option<&str>,
) -> ResolvedEndpoints {
    let config: EndpointsConfig =
        serde_json::from_str(json_str).expect("config/endpoints.json must be valid JSON");

    let portal_base_url = trim_trailing_slash(api_override.unwrap_or(&config.portal_base_url));
    let pricing_url = pricing_override
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{portal_base_url}/pricing"));
    let register_url = register_override
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{portal_base_url}/register"));

    let releases_base_url =
        trim_trailing_slash(releases_override.unwrap_or(&config.releases_base_url));
    let updater_manifest_url = format!("{releases_base_url}/desktop/latest.json");

    let mut proxy_bypass_hosts = Vec::new();
    for domain in &config.extra_direct_domains {
        if let Some(host) = extract_host(domain) {
            push_unique(&mut proxy_bypass_hosts, host);
        }
    }
    if let Some(portal_host) = extract_host(&portal_base_url) {
        push_unique(&mut proxy_bypass_hosts, portal_host);
    }

    let mut direct_dns_wildcards = Vec::new();
    for domain in &config.extra_direct_domains {
        if let Some(host) = extract_host(domain) {
            if let Some(apex) = apex_domain(&host) {
                push_unique(&mut direct_dns_wildcards, format!("+.{apex}"));
            }
        }
    }
    for url in [&portal_base_url, &releases_base_url] {
        if let Some(host) = extract_host(url) {
            if let Some(apex) = apex_domain(&host) {
                push_unique(&mut direct_dns_wildcards, format!("+.{apex}"));
            }
        }
    }

    ResolvedEndpoints {
        portal_base_url,
        pricing_url,
        register_url,
        releases_base_url,
        updater_manifest_url,
        proxy_bypass_hosts,
        direct_dns_wildcards,
    }
}

fn resolved() -> &'static ResolvedEndpoints {
    static RESOLVED: OnceLock<ResolvedEndpoints> = OnceLock::new();
    RESOLVED.get_or_init(|| {
        resolve_from(
            ENDPOINTS_JSON,
            option_env!("AURELIX_API_BASE_URL"),
            option_env!("AURELIX_PRICING_URL"),
            option_env!("AURELIX_REGISTER_URL"),
            option_env!("AURELIX_RELEASES_BASE_URL"),
        )
    })
}

pub fn portal_base_url() -> &'static str {
    &resolved().portal_base_url
}

pub fn pricing_url() -> &'static str {
    &resolved().pricing_url
}

pub fn register_url() -> &'static str {
    &resolved().register_url
}

pub fn releases_base_url() -> &'static str {
    &resolved().releases_base_url
}

pub fn updater_manifest_url() -> &'static str {
    &resolved().updater_manifest_url
}

pub fn proxy_bypass_hosts() -> &'static [String] {
    &resolved().proxy_bypass_hosts
}

pub fn direct_dns_wildcards() -> &'static [String] {
    &resolved().direct_dns_wildcards
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_endpoints_config_resolves_defaults() {
        assert!(!portal_base_url().is_empty());
        assert!(pricing_url().ends_with("/pricing"));
        assert!(register_url().ends_with("/register"));
        assert!(updater_manifest_url().ends_with("/desktop/latest.json"));
        assert!(proxy_bypass_hosts()
            .iter()
            .any(|h| h == "portal.aurelixes.com"));
        assert!(proxy_bypass_hosts().iter().any(|h| h == "aurelixes.link"));
        assert!(direct_dns_wildcards()
            .iter()
            .any(|d| d == "+.aurelixes.com"));
        assert!(direct_dns_wildcards()
            .iter()
            .any(|d| d == "+.aurelixes.link"));
    }

    #[test]
    fn custom_config_and_env_overrides_derive_urls_and_dns_rules() {
        let json = r#"{
            "portalBaseUrl": "https://app.example.net/",
            "releasesBaseUrl": "https://dl.example.net/",
            "extraDirectDomains": ["legacy.example.org"]
        }"#;
        let resolved = resolve_from(json, None, None, None, None);
        assert_eq!(resolved.portal_base_url, "https://app.example.net");
        assert_eq!(resolved.pricing_url, "https://app.example.net/pricing");
        assert_eq!(resolved.register_url, "https://app.example.net/register");
        assert_eq!(
            resolved.updater_manifest_url,
            "https://dl.example.net/desktop/latest.json"
        );
        assert_eq!(
            resolved.proxy_bypass_hosts,
            vec!["legacy.example.org", "app.example.net"]
        );
        assert_eq!(
            resolved.direct_dns_wildcards,
            vec!["+.example.org", "+.example.net"]
        );

        let overridden = resolve_from(
            json,
            Some("https://staging.example.co.uk:8443/"),
            Some("https://custom.example/buy"),
            None,
            None,
        );
        assert_eq!(
            overridden.portal_base_url,
            "https://staging.example.co.uk:8443"
        );
        assert_eq!(overridden.pricing_url, "https://custom.example/buy");
        assert_eq!(
            overridden.register_url,
            "https://staging.example.co.uk:8443/register"
        );
        assert_eq!(
            overridden.proxy_bypass_hosts,
            vec!["legacy.example.org", "staging.example.co.uk"]
        );
        assert_eq!(
            overridden.direct_dns_wildcards,
            vec!["+.example.org", "+.example.co.uk", "+.example.net"]
        );
    }
}
