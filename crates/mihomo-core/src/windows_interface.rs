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
    pub guid: [u8; 16],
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
    pub guid: [u8; 16],
}

pub fn guid_from_win32(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&data1.to_be_bytes());
    bytes[4..6].copy_from_slice(&data2.to_be_bytes());
    bytes[6..8].copy_from_slice(&data3.to_be_bytes());
    bytes[8..16].copy_from_slice(&data4);
    bytes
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
        aurelix_shared::defaults::TUN_INTERFACE_NAME,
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
            guid: iface.guid,
        };
        if best.as_ref().is_none_or(|current| {
            (candidate.tier, candidate.total_metric) < (current.tier, current.total_metric)
        }) {
            best = Some(candidate);
        }
    }
    best
}

#[cfg(windows)]
pub fn discover_physical_interface() -> std::io::Result<SelectedWindowsInterface> {
    use std::{io, ptr};
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetIfTable2, GetIpForwardTable2, GetIpInterfaceEntry,
            InitializeIpInterfaceEntry, MIB_IF_ROW2, MIB_IF_TABLE2, MIB_IPFORWARD_ROW2,
            MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW,
        },
        Ndis::IfOperStatusUp,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;

    struct MibTableGuard<T>(*mut T);
    impl<T> Drop for MibTableGuard<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { FreeMibTable(self.0.cast()) };
            }
        }
    }

    let mut if_table_ptr: *mut MIB_IF_TABLE2 = ptr::null_mut();
    let status = unsafe { GetIfTable2(&mut if_table_ptr) };
    if status != 0 || if_table_ptr.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _if_guard = MibTableGuard(if_table_ptr);

    let if_count = unsafe { (*if_table_ptr).NumEntries as usize };
    let if_rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*if_table_ptr).Table).cast::<MIB_IF_ROW2>(),
            if_count,
        )
    };
    let interfaces: Vec<WindowsInterfaceCandidate> = if_rows
        .iter()
        .map(|row| WindowsInterfaceCandidate {
            index: row.InterfaceIndex,
            oper_up: row.OperStatus == IfOperStatusUp,
            if_type: row.Type,
            flags: row.InterfaceAndOperStatusFlags._bitfield,
            alias: utf16_cstr(&row.Alias),
            description: utf16_cstr(&row.Description),
            guid: guid_from_win32(
                row.InterfaceGuid.data1,
                row.InterfaceGuid.data2,
                row.InterfaceGuid.data3,
                row.InterfaceGuid.data4,
            ),
        })
        .collect();

    let mut route_table_ptr: *mut MIB_IPFORWARD_TABLE2 = ptr::null_mut();
    let status = unsafe { GetIpForwardTable2(AF_INET, &mut route_table_ptr) };
    if status != 0 || route_table_ptr.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _route_guard = MibTableGuard(route_table_ptr);

    let route_count = unsafe { (*route_table_ptr).NumEntries as usize };
    let route_rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*route_table_ptr).Table).cast::<MIB_IPFORWARD_ROW2>(),
            route_count,
        )
    };

    let mut default_routes = Vec::new();
    for route in route_rows {
        if route.DestinationPrefix.PrefixLength != 0 {
            continue;
        }
        let dest_addr = unsafe { route.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr };
        if dest_addr != 0 {
            continue;
        }

        let mut iface_row = MIB_IPINTERFACE_ROW::default();
        unsafe { InitializeIpInterfaceEntry(&mut iface_row) };
        iface_row.Family = AF_INET;
        iface_row.InterfaceLuid = route.InterfaceLuid;
        let iface_metric = if unsafe { GetIpInterfaceEntry(&mut iface_row) } == 0 {
            iface_row.Metric
        } else {
            0
        };
        default_routes.push(WindowsDefaultRoute {
            interface_index: route.InterfaceIndex,
            total_metric: route.Metric.saturating_add(iface_metric),
        });
    }

    match select_best_windows_interface(&interfaces, &default_routes) {
        Some(selected) => {
            aurelix_shared::diag_info!(
                "network",
                "selected Windows physical interface index={} tier={} type={} flags=0x{:02x} metric={}",
                selected.index.get(),
                selected.tier,
                selected.if_type,
                selected.flags,
                selected.total_metric
            );
            Ok(selected)
        }
        None => {
            aurelix_shared::diag_warn!(
                "network",
                "no eligible Windows physical interface found (interfaces={}, default_routes={})",
                interfaces.len(),
                default_routes.len()
            );
            Err(io::ErrorKind::NetworkUnreachable.into())
        }
    }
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
            guid: [index as u8; 16],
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

    #[test]
    fn guid_from_win32_preserves_rfc4122_byte_order() {
        let bytes = guid_from_win32(
            0x1234_5678,
            0x9abc,
            0xdef0,
            [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
        );
        assert_eq!(
            bytes,
            [
                0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44, 0x55,
                0x66, 0x77, 0x88
            ]
        );
    }
}
