use super::*;
use std::{
    collections::BTreeMap,
    io::Write,
    process::{Command, Stdio},
};

fn output(program: &str, args: &[&str]) -> io::Result<String> {
    let result = Command::new(program).args(args).output()?;
    if !result.status.success() {
        return Err(io::Error::other(result.status.to_string()));
    }
    String::from_utf8(result.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(io::Error::other)
}

fn gnome_key_to_dconf(key: &str) -> Option<(&'static str, &'static str)> {
    match key {
        "org.gnome.system.proxy/mode" => Some(("/", "mode")),
        "org.gnome.system.proxy/ignore-hosts" => Some(("/", "ignore-hosts")),
        "org.gnome.system.proxy.http/host" => Some(("http", "host")),
        "org.gnome.system.proxy.http/port" => Some(("http", "port")),
        "org.gnome.system.proxy.https/host" => Some(("https", "host")),
        "org.gnome.system.proxy.https/port" => Some(("https", "port")),
        "org.gnome.system.proxy.socks/host" => Some(("socks", "host")),
        "org.gnome.system.proxy.socks/port" => Some(("socks", "port")),
        _ => None,
    }
}

fn dconf_section_to_schema(section: &str) -> Option<&'static str> {
    match section {
        "/" => Some("org.gnome.system.proxy"),
        "http" => Some("org.gnome.system.proxy.http"),
        "https" => Some("org.gnome.system.proxy.https"),
        "socks" => Some("org.gnome.system.proxy.socks"),
        _ => None,
    }
}

fn parse_dconf_dump(dump: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut current_schema: Option<&'static str> = None;
    for raw in dump.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            current_schema = dconf_section_to_schema(section);
            continue;
        }
        if let (Some(schema), Some((k, v))) = (current_schema, line.split_once('=')) {
            map.insert(format!("{schema}/{}", k.trim()), v.trim().to_owned());
        }
    }
    map
}

fn format_dconf_load(updates: &[(&str, &String)]) -> Option<String> {
    let mut grouped: BTreeMap<&'static str, Vec<(&'static str, &str)>> = BTreeMap::new();
    for &(key, val) in updates {
        let (section, field) = gnome_key_to_dconf(key)?;
        grouped.entry(section).or_default().push((field, val.as_str()));
    }
    let mut out = String::new();
    for (section, pairs) in grouped {
        out.push('[');
        out.push_str(section);
        out.push_str("]\n");
        for (field, val) in pairs {
            out.push_str(field);
            out.push('=');
            out.push_str(val);
            out.push('\n');
        }
        out.push('\n');
    }
    Some(out)
}

fn dconf_load(payload: &str) -> io::Result<()> {
    let mut child = Command::new("dconf")
        .args(["load", "/system/proxy/"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(payload.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(io::Error::other(out.status.to_string()));
    }
    Ok(())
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
                        default_bypass()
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
                    default_bypass().join(","),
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
    fn read_batch(&self, keys: &[&str]) -> BTreeMap<String, io::Result<String>> {
        let mut results = BTreeMap::new();
        let mut remaining: Vec<&str> = Vec::new();
        if matches!(self.adapter, Adapter::Gnome) {
            if let Ok(dump) = output("dconf", &["dump", "/system/proxy/"]) {
                let parsed = parse_dconf_dump(&dump);
                for &key in keys {
                    if let Some(val) = parsed.get(key) {
                        results.insert(key.to_owned(), Ok(val.clone()));
                    } else {
                        remaining.push(key);
                    }
                }
            } else {
                remaining.extend_from_slice(keys);
            }
        } else {
            remaining.extend_from_slice(keys);
        }
        if !remaining.is_empty() {
            // Read remaining keys (e.g. GNOME schema defaults not in dconf, or KDE keys) in parallel.
            std::thread::scope(|scope| {
                let handles: Vec<_> = remaining
                    .into_iter()
                    .map(|key| (key, scope.spawn(move || self.read(key))))
                    .collect();
                for (key, handle) in handles {
                    let res = handle
                        .join()
                        .unwrap_or_else(|_| Err(io::Error::other("proxy read thread panicked")));
                    results.insert(key.to_owned(), res);
                }
            });
        }
        results
    }
    fn write_batch(&self, updates: &[(&str, &String)]) -> io::Result<()> {
        if matches!(self.adapter, Adapter::Gnome) {
            if let Some(payload) = format_dconf_load(updates) {
                if dconf_load(&payload).is_ok() {
                    return Ok(());
                }
            }
        }
        for &(key, value) in updates {
            self.write(key, value)?;
        }
        Ok(())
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
