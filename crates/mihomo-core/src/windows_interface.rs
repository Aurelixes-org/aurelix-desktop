use std::collections::HashMap;
use std::num::NonZeroU32;

pub const IF_TYPE_LOOPBACK: u32 = 24;
pub const IF_TYPE_PROP_VIRTUAL: u32 = 53;
pub const IF_TYPE_TUNNEL: u32 = 131;

pub const FLAG_HARDWARE_INTERFACE: u8 = 0x01;
pub const FLAG_FILTER_INTERFACE: u8 = 0x02;
pub const FLAG_CONNECTOR_PRESENT: u8 = 0x04;
pub const FLAG_NOT_MEDIA_CONNECTED: u8 = 0x10;

#[derive(Debug, Clone)]
pub struct WindowsInterfaceCandidate {
    pub index: u32,
    pub oper_up: bool,
    pub if_type: u32,
    pub flags: u8,
    pub alias: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy)]
pub struct WindowsDefaultRoute {
    pub interface_index: u32,
    pub total_metric: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedWindowsInterface {
    pub index: NonZeroU32,
    pub tier: u8,
    pub total_metric: u32,
    pub if_type: u32,
    pub flags: u8,
}

#[cfg(any(windows, test))]
pub fn utf16_cstr(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn has_token_prefix(value: &str, prefix: &str) -> bool {
    value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .any(|part| {
            part == prefix
                || part
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
        })
}

fn is_excluded_tunnel_or_loopback(alias: &str, description: &str) -> bool {
    let alias_lower = alias.to_ascii_lowercase();
    let desc_lower = description.to_ascii_lowercase();
    const EXCLUDED_SUBSTRINGS: &[&str] = &[
        "aurelix-tun",
        "wintun",
        "wireguard",
        "tailscale",
        "zerotier",
        "tap-windows",
        "openvpn",
        "mihomo",
        "sing-box",
        "sing-tun",
        "tun2socks",
        "utun",
        "loopback",
        "teredo",
        "isatap",
        "6to4",
        "npcap",
    ];
    if EXCLUDED_SUBSTRINGS
        .iter()
        .any(|needle| alias_lower.contains(needle) || desc_lower.contains(needle))
    {
        return true;
    }
    ["tun", "tap", "wg"]
        .iter()
        .any(|prefix| has_token_prefix(&alias_lower, prefix))
}

fn is_virtual_switch_adapter(alias: &str, description: &str) -> bool {
    let alias_lower = alias.to_ascii_lowercase();
    let desc_lower = description.to_ascii_lowercase();
    const SWITCH_SUBSTRINGS: &[&str] = &[
        "vethernet",
        "hyper-v virtual",
        "vmware network adapter",
        "virtualbox host-only",
        "wsl",
    ];
    SWITCH_SUBSTRINGS
        .iter()
        .any(|needle| alias_lower.contains(needle) || desc_lower.contains(needle))
}

/// Classifies a Windows interface into a preference tier (lower is better),
/// returning `None` for interfaces that must never be used as a physical uplink
/// (e.g., Wintun/TUN, VPN virtual adapters, loopback, filter layers, down links).
fn candidate_tier(iface: &WindowsInterfaceCandidate) -> Option<u8> {
    if iface.index == 0 || !iface.oper_up {
        return None;
    }
    let is_hardware = (iface.flags & FLAG_HARDWARE_INTERFACE) != 0;
    let is_filter = (iface.flags & FLAG_FILTER_INTERFACE) != 0;
    let has_connector = (iface.flags & FLAG_CONNECTOR_PRESENT) != 0;
    let not_media_connected = (iface.flags & FLAG_NOT_MEDIA_CONNECTED) != 0;

    if is_filter
        || not_media_connected
        || matches!(
            iface.if_type,
            IF_TYPE_LOOPBACK | IF_TYPE_PROP_VIRTUAL | IF_TYPE_TUNNEL
        )
        || is_excluded_tunnel_or_loopback(&iface.alias, &iface.description)
    {
        return None;
    }

    let virtual_switch = is_virtual_switch_adapter(&iface.alias, &iface.description);
    let tier = match (has_connector, is_hardware, virtual_switch) {
        (true, true, false) => 0,
        (true, false, false) => 1,
        (false, _, false) => 2,
        (_, _, true) => 3,
    };
    Some(tier)
}

pub fn select_best_windows_interface(
    interfaces: &[WindowsInterfaceCandidate],
    default_routes: &[WindowsDefaultRoute],
) -> Option<SelectedWindowsInterface> {
    let mut ranked: HashMap<u32, (u8, &WindowsInterfaceCandidate)> = HashMap::new();
    for iface in interfaces {
        let Some(tier) = candidate_tier(iface) else {
            continue;
        };
        ranked
            .entry(iface.index)
            .and_modify(|existing| {
                if tier < existing.0 {
                    *existing = (tier, iface);
                }
            })
            .or_insert((tier, iface));
    }

    let mut best: Option<SelectedWindowsInterface> = None;
    for route in default_routes {
        let Some(&(tier, iface)) = ranked.get(&route.interface_index) else {
            continue;
        };
        let Some(index) = NonZeroU32::new(route.interface_index) else {
            continue;
        };
        let candidate = SelectedWindowsInterface {
            index,
            tier,
            total_metric: route.total_metric,
            if_type: iface.if_type,
            flags: iface.flags,
        };
        if best.as_ref().is_none_or(|current| {
            (candidate.tier, candidate.total_metric) < (current.tier, current.total_metric)
        }) {
            best = Some(candidate);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(
        index: u32,
        if_type: u32,
        flags: u8,
        alias: &str,
        description: &str,
    ) -> WindowsInterfaceCandidate {
        WindowsInterfaceCandidate {
            index,
            oper_up: true,
            if_type,
            flags,
            alias: alias.to_owned(),
            description: description.to_owned(),
        }
    }

    #[test]
    fn excludes_wintun_even_when_hardware_flag_set_and_metric_is_lowest() {
        let interfaces = vec![
            iface(
                17,
                IF_TYPE_PROP_VIRTUAL,
                FLAG_HARDWARE_INTERFACE,
                "aurelix-tun",
                "Wintun Userspace Tunnel",
            ),
            iface(
                9,
                6,
                FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT,
                "Ethernet",
                "Intel(R) I225-V",
            ),
        ];
        let routes = vec![
            WindowsDefaultRoute {
                interface_index: 17,
                total_metric: 0,
            },
            WindowsDefaultRoute {
                interface_index: 9,
                total_metric: 25,
            },
        ];

        let selected = select_best_windows_interface(&interfaces, &routes).unwrap();
        assert_eq!(selected.index.get(), 9);
        assert_eq!(selected.tier, 0);
    }

    #[test]
    fn excludes_tunnel_by_name_even_if_adapter_reports_ethernet_type() {
        let interfaces = vec![
            iface(
                21,
                6,
                FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT,
                "aurelix-tun",
                "Custom Virtual Adapter",
            ),
            iface(
                12,
                71,
                FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT,
                "Wi-Fi",
                "Intel(R) Wi-Fi 6E AX210",
            ),
        ];
        let routes = vec![
            WindowsDefaultRoute {
                interface_index: 21,
                total_metric: 1,
            },
            WindowsDefaultRoute {
                interface_index: 12,
                total_metric: 35,
            },
        ];

        let selected = select_best_windows_interface(&interfaces, &routes).unwrap();
        assert_eq!(selected.index.get(), 12);
    }

    #[test]
    fn accepts_connector_present_nic_without_hardware_flag() {
        let interfaces = vec![iface(
            8,
            6,
            FLAG_CONNECTOR_PRESENT,
            "Ethernet",
            "Parallels VirtIO Ethernet Adapter",
        )];
        let routes = vec![WindowsDefaultRoute {
            interface_index: 8,
            total_metric: 25,
        }];

        let selected = select_best_windows_interface(&interfaces, &routes).unwrap();
        assert_eq!(selected.index.get(), 8);
        assert_eq!(selected.tier, 1);
    }

    #[test]
    fn prefers_physical_nic_over_hyperv_vethernet_but_falls_back_when_vethernet_is_only_uplink() {
        let veth = iface(
            14,
            6,
            0,
            "vEthernet (External)",
            "Hyper-V Virtual Ethernet Adapter",
        );
        let wifi = iface(
            11,
            71,
            FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT,
            "Wi-Fi",
            "Realtek 8822CE",
        );

        let selected_with_wifi = select_best_windows_interface(
            &[veth.clone(), wifi],
            &[
                WindowsDefaultRoute {
                    interface_index: 14,
                    total_metric: 5,
                },
                WindowsDefaultRoute {
                    interface_index: 11,
                    total_metric: 35,
                },
            ],
        )
        .unwrap();
        assert_eq!(selected_with_wifi.index.get(), 11);

        let selected_fallback = select_best_windows_interface(
            &[
                veth,
                iface(
                    17,
                    IF_TYPE_PROP_VIRTUAL,
                    FLAG_HARDWARE_INTERFACE,
                    "aurelix-tun",
                    "Wintun Userspace Tunnel",
                ),
            ],
            &[
                WindowsDefaultRoute {
                    interface_index: 17,
                    total_metric: 0,
                },
                WindowsDefaultRoute {
                    interface_index: 14,
                    total_metric: 15,
                },
            ],
        )
        .unwrap();
        assert_eq!(selected_fallback.index.get(), 14);
        assert_eq!(selected_fallback.tier, 3);
    }

    #[test]
    fn skips_media_disconnected_and_picks_lowest_metric_among_physical_nics() {
        let interfaces = vec![
            iface(
                4,
                6,
                FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT | FLAG_NOT_MEDIA_CONNECTED,
                "Ethernet",
                "Realtek PCIe GbE",
            ),
            iface(
                5,
                6,
                FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT,
                "Ethernet 2",
                "Intel(R) I225-V",
            ),
            iface(
                6,
                71,
                FLAG_HARDWARE_INTERFACE | FLAG_CONNECTOR_PRESENT,
                "Wi-Fi",
                "Intel(R) Wi-Fi 6",
            ),
        ];
        let routes = vec![
            WindowsDefaultRoute {
                interface_index: 4,
                total_metric: 5,
            },
            WindowsDefaultRoute {
                interface_index: 6,
                total_metric: 35,
            },
            WindowsDefaultRoute {
                interface_index: 5,
                total_metric: 25,
            },
        ];

        let selected = select_best_windows_interface(&interfaces, &routes).unwrap();
        assert_eq!(selected.index.get(), 5);
    }

    #[test]
    fn utf16_cstr_truncates_at_nul() {
        let buf = [b'W' as u16, b'i' as u16, 0, b'X' as u16];
        assert_eq!(utf16_cstr(&buf), "Wi");
    }
}
