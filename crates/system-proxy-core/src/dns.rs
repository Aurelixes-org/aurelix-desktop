//! DNS overrides run only in the privileged service. The journal stays in its
//! private state directory, independently of the interactive user's proxy state.
use super::*;
use std::process::Command;
fn output(program: &str, args: &[&str]) -> io::Result<String> {
    let output = Command::new(program).args(args).output()?;
    if !output.status.success() {
        return Err(io::Error::other(output.status.to_string()));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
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
    pub fn restore(directory: &Path) -> io::Result<()> {
        transaction::restore_all(&directory.join("tun_dns_snapshot.json"), &Resolver)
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
    pub fn restore(directory: &Path) -> io::Result<()> {
        transaction::restore_all(&directory.join("tun_dns_snapshot.json"), &Dns)
    }
}
