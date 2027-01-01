//! DNS overrides run only in the privileged service. The journal stays in its
//! private state directory, independently of the interactive user's proxy state.
use super::*;
#[cfg(any(windows, target_os = "linux"))]
use std::process::Command;

pub const TUN_DNS_IP: &str = aurelix_shared::defaults::TUN_DNS_IP;

#[cfg(any(windows, target_os = "linux"))]
fn output(program: &str, args: &[&str]) -> io::Result<String> {
    let mut command = Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(output.status.to_string()));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

/// Parses `resolvectl dns` output and returns interface names that still reference `TUN_DNS_IP`.
pub fn parse_stale_resolved_links(stdout: &str) -> Vec<String> {
    let mut links = Vec::new();
    for line in stdout.lines() {
        let Some((left, right)) = line.split_once(':') else {
            continue;
        };
        if !right.split_whitespace().any(|ip| ip == TUN_DNS_IP) {
            continue;
        }
        // Format: "Link 3 (eth0): 198.18.0.2"
        if let Some(start) = left.find('(') {
            if let Some(end) = left[start + 1..].find(')') {
                let name = left[start + 1..start + 1 + end].trim();
                if !name.is_empty() {
                    links.push(name.to_owned());
                }
            }
        }
    }
    links
}

/// Removes stale `nameserver 198.18.0.2` lines from a regular resolv.conf file.
/// Returns `Ok(true)` if the file was modified.
pub fn cleanup_stale_resolv_file(path: &Path) -> io::Result<bool> {
    use std::io::Write;
    let info = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !info.file_type().is_file() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(path)?;
    let mut changed = false;
    let mut kept = Vec::new();
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver") && parts.next() == Some(TUN_DNS_IP) {
            changed = true;
            continue;
        }
        kept.push(line);
    }
    if !changed {
        return Ok(false);
    }
    let next = if kept.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept.join("\n"))
    };
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.as_file().set_permissions(info.permissions())?;
    tmp.write_all(next.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    let _ = sync_parent(path);
    Ok(true)
}
#[cfg(target_os = "linux")]
pub mod linux {
    use super::*;
    use std::io::Write;
    const RESOLV: &str = "/etc/resolv.conf";
    struct Resolver;
    impl transaction::Settings for Resolver {
        type Value = String;
        fn read(&self, key: &str) -> io::Result<String> {
            if key == RESOLV {
                if !std::fs::symlink_metadata(RESOLV)?.file_type().is_file() {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                return std::fs::read_to_string(RESOLV);
            }
            let (operation, device) = link_key(key)?;
            let result = output("resolvectl", &[operation, device])?;
            let (_, value) = result.split_once(':').ok_or(io::ErrorKind::InvalidData)?;
            Ok(value.split_whitespace().collect::<Vec<_>>().join(" "))
        }
        fn write(&self, key: &str, value: &String) -> io::Result<()> {
            if key == RESOLV {
                let info = std::fs::symlink_metadata(RESOLV)?;
                if !info.file_type().is_file() {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                let mut tmp = NamedTempFile::new_in("/etc")?;
                tmp.as_file().set_permissions(info.permissions())?;
                tmp.write_all(value.as_bytes())?;
                tmp.as_file().sync_all()?;
                tmp.persist(RESOLV)?;
                return sync_parent(Path::new(RESOLV));
            }
            let (operation, device) = link_key(key)?;
            let mut args = vec![operation, device];
            if value.is_empty() {
                args.push("")
            } else {
                args.extend(value.split_whitespace())
            }
            output("resolvectl", &args).map(|_| ())
        }
        fn notify(&self) -> io::Result<()> {
            Ok(())
        }
    }
    fn link_key(key: &str) -> io::Result<(&str, &str)> {
        let (op, dev) = key.split_once('/').ok_or(io::ErrorKind::InvalidInput)?;
        if !matches!(op, "domain" | "dns")
            || dev.is_empty()
            || dev.len() > 15
            || !dev
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok((op, dev))
    }
    pub fn takeover(directory: &Path, tun: &str) -> io::Result<()> {
        let use_resolved = output("resolvectl", &["status"]).is_ok();
        let changes = if use_resolved {
            vec![
                (format!("dns/{tun}"), TUN_DNS_IP.to_owned()),
                (format!("domain/{tun}"), "~.".to_owned()),
            ]
        } else {
            vec![(RESOLV.to_owned(), format!("nameserver {TUN_DNS_IP}\n"))]
        };
        transaction::apply_all(&directory.join("tun_dns_snapshot.json"), &Resolver, changes)
    }
    pub fn flush_cache() {
        let _ = output("resolvectl", &["flush-caches"]);
    }
    pub fn restore(directory: &Path) -> io::Result<()> {
        let snapshot = directory.join("tun_dns_snapshot.json");
        let snapshot_result = if snapshot.exists() {
            transaction::restore_all(&snapshot, &Resolver)
        } else {
            Ok(())
        };
        // A launcher crash can leave the virtual link present while its core is still being stopped.
        // Never sweep physical links: the snapshot is the authority for changes to those links.
        let tun_name = aurelix_shared::defaults::TUN_INTERFACE_NAME;
        if let Ok(dns_out) = output("resolvectl", &["dns", tun_name]) {
            if parse_stale_resolved_links(&dns_out).iter().any(|link| link == tun_name) {
                let _ = output("resolvectl", &["revert", tun_name]);
            }
        }
        flush_cache();
        snapshot_result
    }
}
#[cfg(windows)]
pub mod windows {
    use super::*;
    use aurelix_shared::{diag_info, diag_warn};
    use std::time::Instant;
    use transaction::Settings;
    use windows_sys::{core::{w, GUID}, Win32::{
        Foundation::FreeLibrary,
        NetworkManagement::{
            IpHelper::{
                ConvertInterfaceGuidToLuid, ConvertInterfaceLuidToIndex, DNS_INTERFACE_SETTINGS,
                DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_NAMESERVER,
            },
            Ndis::NET_LUID_LH,
        },
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    }};
    #[link(name = "dnsapi")]
    extern "system" { fn DnsFlushResolverCache() -> i32; }
    #[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
    pub struct Servers {
        guid: String,
        static_servers: String,
    }
    struct Dns;
    impl transaction::Settings for Dns {
        type Value = Servers;
        fn read(&self, key: &str) -> io::Result<Servers> {
            let guid = uuid::Uuid::parse_str(key)
                .map_err(io::Error::other)?
                .braced()
                .to_string();
            let path =
                format!(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{guid}");
            let reg =
                winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(path)?;
            let static_servers = match reg.get_value("NameServer") {
                Ok(s) => s,
                Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e),
            };
            Ok(Servers {
                guid,
                static_servers,
            })
        }
        fn write(&self, key: &str, value: &Servers) -> io::Result<()> {
            let started = Instant::now();
            let guid = uuid::Uuid::parse_str(key).map_err(io::Error::other)?;
            let ip_list = value
                .static_servers
                .split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(|s| {
                    s.parse::<std::net::IpAddr>().map_err(io::Error::other)
                })
                .collect::<io::Result<Vec<_>>>()?;
            let all_ipv4 = ip_list.iter().all(std::net::IpAddr::is_ipv4);
            // Prefer the native API. Previous Windows 10 releases expose only the legacy path.
            if all_ipv4 {
                let joined = ip_list
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                match set_native(guid, &joined) {
                    Ok(()) if !ip_list.is_empty() || self.read(key)?.static_servers.is_empty() => {
                        diag_info!(
                            "dns",
                            "SetInterfaceDnsSettings succeeded guid={guid} servers={joined:?} elapsed_ms={}",
                            started.elapsed().as_millis()
                        );
                        return Ok(());
                    }
                    Ok(()) => {
                        diag_warn!(
                            "dns",
                            "SetInterfaceDnsSettings returned 0 for DHCP reset but NameServer remained set guid={guid} elapsed_ms={}",
                            started.elapsed().as_millis()
                        );
                    }
                    Err(code) => {
                        diag_warn!(
                            "dns",
                            "SetInterfaceDnsSettings failed guid={guid} code={code} elapsed_ms={}",
                            started.elapsed().as_millis()
                        );
                    }
                }
                if let Some(if_index) = interface_index(guid) {
                    let netsh_started = Instant::now();
                    match set_netsh(if_index, &ip_list) {
                        Ok(()) => {
                            diag_info!(
                                "dns",
                                "netsh DNS fallback succeeded guid={guid} if_index={if_index} elapsed_ms={}",
                                netsh_started.elapsed().as_millis()
                            );
                            return Ok(());
                        }
                        Err(err) => {
                            diag_warn!(
                                "dns",
                                "netsh DNS fallback failed guid={guid} if_index={if_index}: {err}"
                            );
                        }
                    }
                }
            }
            let ps_started = Instant::now();
            let mode = if ip_list.is_empty() {
                "-ResetServerAddresses".into()
            } else {
                format!("-ServerAddresses @('{}')", ip_list.iter().map(ToString::to_string).collect::<Vec<_>>().join("','"))
            };
            let script=format!("$ErrorActionPreference='Stop'; $nic=Get-NetAdapter -IncludeHidden | Where-Object InterfaceGuid -eq '{{{guid}}}'; if ($null -eq $nic) {{throw 1}}; Set-DnsClientServerAddress -InterfaceIndex $nic.ifIndex {mode}");
            let res = output(
                "powershell.exe",
                &["-NonInteractive", "-NoProfile", "-Command", &script],
            )
            .map(|_| ());
            diag_warn!(
                "dns",
                "powershell DNS fallback finished guid={guid} ok={} elapsed_ms={}",
                res.is_ok(),
                ps_started.elapsed().as_millis()
            );
            res
        }
        fn notify(&self) -> io::Result<()> {
            if unsafe { DnsFlushResolverCache() } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }
    }
    fn interface_index(id: uuid::Uuid) -> Option<u32> {
        let guid = GUID::from_u128(id.as_u128());
        let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
        let mut index = 0u32;
        unsafe {
            if ConvertInterfaceGuidToLuid(&guid, &mut luid) != 0 {
                return None;
            }
            if ConvertInterfaceLuidToIndex(&luid, &mut index) != 0 || index == 0 {
                return None;
            }
        }
        Some(index)
    }
    fn set_netsh(index: u32, ip_list: &[std::net::IpAddr]) -> io::Result<()> {
        let name_arg = format!("name={index}");
        if ip_list.is_empty() {
            output(
                "netsh",
                &["interface", "ipv4", "set", "dnsservers", &name_arg, "source=dhcp"],
            )?;
            return Ok(());
        }
        let first = format!("address={}", ip_list[0]);
        output(
            "netsh",
            &[
                "interface",
                "ipv4",
                "set",
                "dnsservers",
                &name_arg,
                "source=static",
                &first,
                "register=primary",
                "validate=no",
            ],
        )?;
        for ip in &ip_list[1..] {
            let addr = format!("address={ip}");
            output(
                "netsh",
                &[
                    "interface",
                    "ipv4",
                    "add",
                    "dnsservers",
                    &name_arg,
                    &addr,
                    "validate=no",
                ],
            )?;
        }
        Ok(())
    }
    fn set_native(id: uuid::Uuid, servers: &str) -> Result<(), u32> {
        let mut names = servers.encode_utf16().chain([0]).collect::<Vec<_>>();
        let settings = DNS_INTERFACE_SETTINGS {
            Version: DNS_INTERFACE_SETTINGS_VERSION1,
            Flags: DNS_SETTING_NAMESERVER as u64,
            NameServer: names.as_mut_ptr(),
            ..Default::default()
        };
        unsafe {
            let library = LoadLibraryExW(w!("iphlpapi.dll"), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library.is_null() { return Err(u32::MAX); }
            let set = GetProcAddress(library, c"SetInterfaceDnsSettings".as_ptr().cast());
            let status = if let Some(set) = set {
                let set: unsafe extern "system" fn(GUID, *const DNS_INTERFACE_SETTINGS) -> u32 = std::mem::transmute(set);
                set(GUID::from_u128(id.as_u128()), &settings)
            } else { u32::MAX };
            FreeLibrary(library);
            if status == 0 { Ok(()) } else { Err(status) }
        }
    }
    pub fn takeover(directory: &Path, id: uuid::Uuid) -> io::Result<()> {
        let guid = id.braced().to_string();
        transaction::apply_all(
            &directory.join("tun_dns_snapshot.json"),
            &Dns,
            vec![(
                guid.clone(),
                Servers {
                    guid,
                    static_servers: "198.18.0.2".into(),
                },
            )],
        )
    }
    pub fn flush_cache() {
        let _ = Dns.notify();
    }
    pub fn restore(directory: &Path) -> io::Result<()> {
        let snapshot = directory.join("tun_dns_snapshot.json");
        if snapshot.exists() {
            transaction::restore_all(&snapshot, &Dns)
        } else {
            flush_cache();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stale_resolved_links_with_tun_dns() {
        let sample = "\
Global: 1.1.1.1
Link 2 (eth0): 192.168.1.1
Link 3 (aurelix-tun): 198.18.0.2
Link 4 (wlan0): 198.18.0.2 8.8.8.8
";
        assert_eq!(
            parse_stale_resolved_links(sample),
            vec!["aurelix-tun".to_owned(), "wlan0".to_owned()]
        );
    }

    #[test]
    fn cleans_stale_resolv_file_without_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let resolv = dir.path().join("resolv.conf");
        std::fs::write(&resolv, "nameserver 198.18.0.2\nnameserver 192.168.1.1\n").unwrap();
        assert!(cleanup_stale_resolv_file(&resolv).unwrap());
        assert_eq!(
            std::fs::read_to_string(&resolv).unwrap(),
            "nameserver 192.168.1.1\n"
        );
        // Second call is a no-op
        assert!(!cleanup_stale_resolv_file(&resolv).unwrap());
    }
}
