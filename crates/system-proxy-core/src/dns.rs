//! DNS overrides run only in the privileged service. The journal stays in its
//! private state directory, independently of the interactive user's proxy state.
use super::*;
#[cfg(any(windows, target_os = "linux"))]
use std::process::Command;

pub const TUN_DNS_IP: &str = "198.18.0.2";

#[cfg(any(windows, target_os = "linux"))]
fn output(program: &str, args: &[&str]) -> io::Result<String> {
    let output = Command::new(program).args(args).output()?;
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
                (format!("dns/{tun}"), "198.18.0.2".to_owned()),
                (format!("domain/{tun}"), "~.".to_owned()),
            ]
        } else {
            vec![(RESOLV.to_owned(), "nameserver 198.18.0.2\n".to_owned())]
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
        // Fallback cleanup even if snapshot was missing or partial: revert any link still pointing to 198.18.0.2
        if let Ok(dns_out) = output("resolvectl", &["dns"]) {
            for link in parse_stale_resolved_links(&dns_out) {
                let _ = output("resolvectl", &["revert", &link]);
            }
        }
        let _ = cleanup_stale_resolv_file(Path::new(RESOLV));
        flush_cache();
        snapshot_result
    }
}
#[cfg(windows)]
pub mod windows {
    use super::*;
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
            let guid = uuid::Uuid::parse_str(key)
                .map_err(io::Error::other)?
                .to_string();
            let ip_list = value
                .static_servers
                .split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(|s| {
                    s.parse::<std::net::IpAddr>()
                        .map(|ip| format!("'{ip}'"))
                        .map_err(io::Error::other)
                })
                .collect::<io::Result<Vec<_>>>()?;
            let mode = if ip_list.is_empty() {
                "-ResetServerAddresses".into()
            } else {
                format!("-ServerAddresses @({})", ip_list.join(","))
            };
            let script=format!("$ErrorActionPreference='Stop'; $nic=Get-NetAdapter -IncludeHidden | Where-Object InterfaceGuid -eq '{{{guid}}}'; if ($null -eq $nic) {{throw 1}}; Set-DnsClientServerAddress -InterfaceIndex $nic.ifIndex {mode}");
            output(
                "powershell.exe",
                &["-NonInteractive", "-NoProfile", "-Command", &script],
            )
            .map(|_| ())
        }
        fn notify(&self) -> io::Result<()> {
            output("ipconfig.exe", &["/flushdns"]).map(|_| ())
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
        let _ = output("ipconfig.exe", &["/flushdns"]);
    }
    pub fn restore(directory: &Path) -> io::Result<()> {
        let snapshot = directory.join("tun_dns_snapshot.json");
        let snapshot_result = if snapshot.exists() {
            transaction::restore_all(&snapshot, &Dns)
        } else {
            Ok(())
        };
        // Fallback cleanup even if snapshot was missing: reset any active adapter still pointing to 198.18.0.2
        let fallback_script = "$ErrorActionPreference='SilentlyContinue'; Get-DnsClientServerAddress -AddressFamily IPv4 | Where-Object { $_.ServerAddresses -contains '198.18.0.2' } | ForEach-Object { Set-DnsClientServerAddress -InterfaceIndex $_.InterfaceIndex -ResetServerAddresses }";
        let _ = output(
            "powershell.exe",
            &["-NonInteractive", "-NoProfile", "-Command", fallback_script],
        );
        flush_cache();
        snapshot_result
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
