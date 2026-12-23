use super::*;
use std::process::Command;

fn output(program: &str, args: &[&str]) -> io::Result<String> {
    let result = Command::new(program).args(args).output()?;
    if !result.status.success() {
        return Err(io::Error::other(result.status.to_string()));
    }
    String::from_utf8(result.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(io::Error::other)
}
enum Adapter {
    Gnome,
    Kde { tool: String },
}
struct Field<'a> {
    adapter: &'a Adapter,
    section: &'static str,
    key: &'static str,
}
impl Setting for Field<'_> {
    type Value = String;
    fn read(&self) -> io::Result<String> {
        match self.adapter {
            Adapter::Gnome => output("gsettings", &["get", self.section, self.key]),
            Adapter::Kde { tool } => output(
                &format!("kreadconfig{tool}"),
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    self.section,
                    "--key",
                    self.key,
                ],
            ),
        }
    }
    fn write(&self, value: &String) -> io::Result<()> {
        match self.adapter {
            Adapter::Gnome => output("gsettings", &["set", self.section, self.key, value])?,
            Adapter::Kde { tool } => output(
                &format!("kwriteconfig{tool}"),
                &[
                    "--file",
                    "kioslaverc",
                    "--group",
                    self.section,
                    "--key",
                    self.key,
                    value,
                ],
            )?,
        };
        Ok(())
    }
}
pub struct LinuxSystemProxy {
    adapter: Adapter,
    dir: std::path::PathBuf,
}
impl LinuxSystemProxy {
    pub fn detect(dir: std::path::PathBuf) -> io::Result<Self> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let adapter = if desktop.contains("kde") {
            let tool = if output("kreadconfig6", &["--version"]).is_ok() {
                "6"
            } else {
                "5"
            }
            .to_owned();
            Adapter::Kde { tool }
        } else if ["gnome", "budgie", "cinnamon", "unity"]
            .iter()
            .any(|name| desktop.contains(name))
        {
            Adapter::Gnome
        } else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        Ok(Self { dir, adapter })
    }
    fn fields(&self, port: u16) -> Vec<(Field<'_>, String)> {
        let field = |section, key, value| {
            (
                Field {
                    adapter: &self.adapter,
                    section,
                    key,
                },
                value,
            )
        };
        match self.adapter {
            Adapter::Gnome => {
                let mut fields = Vec::new();
                for section in [
                    "org.gnome.system.proxy.http",
                    "org.gnome.system.proxy.https",
                    "org.gnome.system.proxy.socks",
                ] {
                    fields.push(field(section, "host", "'127.0.0.1'".into()));
                    fields.push(field(section, "port", port.to_string()));
                }
                fields.push(field(
                    "org.gnome.system.proxy",
                    "ignore-hosts",
                    format!(
                        "[{}]",
                        DEFAULT_BYPASS
                            .iter()
                            .map(|s| format!("'{s}'"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
                fields.push(field("org.gnome.system.proxy", "mode", "'manual'".into()));
                fields
            }
            Adapter::Kde { .. } => {
                let mut fields = Vec::new();
                for (key, scheme) in [
                    ("httpProxy", "http"),
                    ("httpsProxy", "http"),
                    ("socksProxy", "socks"),
                ] {
                    fields.push(field(
                        "Proxy Settings",
                        key,
                        format!("{scheme}://127.0.0.1 {port}"),
                    ));
                }
                fields.push(field(
                    "Proxy Settings",
                    "NoProxyFor",
                    DEFAULT_BYPASS.join(","),
                ));
                fields.push(field("Proxy Settings", "ProxyType", "1".into()));
                fields
            }
        }
    }
    fn broadcast(&self) -> io::Result<()> {
        if matches!(self.adapter, Adapter::Kde { .. }) {
            output(
                "dbus-send",
                &[
                    "--session",
                    "--type=signal",
                    "/KIO/Scheduler",
                    "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                    "string:",
                ],
            )?;
        }
        Ok(())
    }
    pub fn enable(&self, port: u16) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let changes = self
            .fields(port)
            .into_iter()
            .map(|(field, value)| (format!("{}/{}", field.section, field.key), value))
            .collect();
        transaction::apply_all(&self.dir.join("proxy_snapshot.json"), self, changes)
    }
    pub fn restore(&self) -> io::Result<()> {
        self.restore_for_owner(std::process::id()).map(|_| ())
    }
    pub fn restore_for_owner(&self, caller_pid: u32) -> io::Result<bool> {
        transaction::restore_all_for_caller(&self.dir.join("proxy_snapshot.json"), self, caller_pid)
    }
    fn field(&self, key: &str) -> io::Result<Field<'_>> {
        self.fields(0)
            .into_iter()
            .map(|(field, _)| field)
            .find(|f| key == format!("{}/{}", f.section, f.key))
            .ok_or(io::ErrorKind::InvalidInput.into())
    }
}
impl transaction::Settings for LinuxSystemProxy {
    type Value = String;
    fn read(&self, key: &str) -> io::Result<String> {
        self.field(key)?.read()
    }
    fn write(&self, key: &str, v: &String) -> io::Result<()> {
        self.field(key)?.write(v)
    }
    fn endpoint_group<'a>(&self, key: &'a str) -> Option<&'a str> {
        let (section, field) = key.split_once('/')?;
        match field {
            "host" | "port" => Some(section),
            "httpProxy" | "httpsProxy" | "socksProxy" => Some(field),
            _ => None,
        }
    }
    fn notify(&self) -> io::Result<()> {
        self.broadcast()
    }
}
