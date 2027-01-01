use std::{net::Ipv4Addr, time::Duration};

/// Network & DNS defaults shared across user-mode Mihomo, privileged TUN helper,
/// system proxy/DNS adapters, and physical-NIC latency probing.
pub const DEFAULT_PROXY_PORT: u16 = 7890;
pub const TUN_INTERFACE_NAME: &str = "aurelix-tun";
pub const FAKE_IP_RANGE: &str = "198.18.0.1/16";
pub const TUN_DNS_IP: &str = "198.18.0.2";

pub const CONNECTIVITY_CHECK_URL: &str = "https://connectivitycheck.gstatic.com/generate_204";

pub const DEFAULT_NAMESERVERS: &[&str] = &["223.5.5.5", "119.29.29.29"];
pub const DIRECT_DOH_SERVERS: &[&str] = &[
    "https://dns.alidns.com/dns-query",
    "https://doh.pub/dns-query",
];
pub const DIRECT_NAMESERVERS: &[&str] = &[
    "https://dns.alidns.com/dns-query",
    "https://doh.pub/dns-query",
    "223.5.5.5",
    "119.29.29.29",
];
pub const FALLBACK_DOH_SERVERS: &[&str] = &[
    "https://1.1.1.1/dns-query",
    "https://doh.pub/dns-query",
];
pub const PROBE_DOH_IPS: [Ipv4Addr; 3] = [
    Ipv4Addr::new(223, 5, 5, 5),
    Ipv4Addr::new(1, 12, 12, 12),
    Ipv4Addr::new(1, 1, 1, 1),
];

/// Protocol & app identity constants.
pub const CONTRACT_VERSION: &str = "0.1.0";
pub const DEEP_LINK_SCHEME: &str = "aurelix";
pub const OAUTH_CALLBACK_URL: &str = "aurelix://auth/callback";

/// Policy & background task timing constants.
pub const API_HTTP_TIMEOUT: Duration = Duration::from_secs(20);
pub const OAUTH_CALLBACK_TTL: Duration = Duration::from_secs(600);
pub const ACTIVE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
pub const SUBSCRIPTION_SYNC_INTERVAL: Duration = Duration::from_secs(3600);
pub const UPDATE_CHECK_STARTUP_DELAY: Duration = Duration::from_secs(5);
pub const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(86_400);
pub const WINDOW_FOCUS_THROTTLE: Duration = Duration::from_secs(15);
