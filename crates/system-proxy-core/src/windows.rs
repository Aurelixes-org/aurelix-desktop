use super::*;
use windows_sys::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};
use winreg::{enums::*, RegKey};

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
pub enum RegistryValue {
    Text(String),
    Number(u32),
    Absent,
}
struct RegistryField<'a> {
    reg: &'a RegKey,
    key: &'static str,
}
impl Setting for RegistryField<'_> {
    type Value = RegistryValue;
    fn read(&self) -> io::Result<RegistryValue> {
        let value = if self.key == "ProxyEnable" {
            self.reg.get_value(self.key).map(RegistryValue::Number)
        } else {
            self.reg.get_value(self.key).map(RegistryValue::Text)
        };
        match value {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(RegistryValue::Absent),
            other => other,
        }
    }
    fn write(&self, value: &RegistryValue) -> io::Result<()> {
        match value {
            RegistryValue::Absent => match self.reg.delete_value(self.key) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                v => v,
            },
            RegistryValue::Text(s) => self.reg.set_value(self.key, s),
            RegistryValue::Number(n) => self.reg.set_value(self.key, n),
        }
    }
}
fn refresh() -> io::Result<()> {
    let mut result = Ok(());
    for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
        if unsafe { InternetSetOptionW(std::ptr::null_mut(), option, std::ptr::null_mut(), 0) } == 0
        {
            result = result.and(Err(io::Error::last_os_error()));
        }
    }
    result
}
pub struct WindowsSystemProxy {
    dir: std::path::PathBuf,
    reg: RegKey,
}
impl WindowsSystemProxy {
    pub fn open(dir: std::path::PathBuf) -> io::Result<Self> {
        let reg = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            KEY_READ | KEY_WRITE,
        )?;
        Ok(Self { dir, reg })
    }
    pub fn enable(&self, port: u16) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let changes = [
            (
                "ProxyServer",
                RegistryValue::Text(format!("127.0.0.1:{port}")),
            ),
            (
                "ProxyOverride",
                RegistryValue::Text(default_bypass().join(";")),
            ),
            ("AutoConfigURL", RegistryValue::Absent),
            ("ProxyEnable", RegistryValue::Number(1)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        transaction::apply_all(&self.dir.join("proxy_snapshot.json"), self, changes)
    }
    pub fn restore(&self) -> io::Result<()> {
        self.restore_for_owner(std::process::id()).map(|_| ())
    }
    pub fn restore_for_owner(&self, caller_pid: u32) -> io::Result<bool> {
        transaction::restore_all_for_caller(&self.dir.join("proxy_snapshot.json"), self, caller_pid)
    }
    fn field(&self, key: &str) -> io::Result<RegistryField<'_>> {
        let key = [
            "ProxyServer",
            "ProxyOverride",
            "AutoConfigURL",
            "ProxyEnable",
        ]
        .into_iter()
        .find(|k| *k == key)
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(RegistryField {
            reg: &self.reg,
            key,
        })
    }
}
impl transaction::Settings for WindowsSystemProxy {
    type Value = RegistryValue;
    fn read(&self, key: &str) -> io::Result<RegistryValue> {
        self.field(key)?.read()
    }
    fn write(&self, key: &str, v: &RegistryValue) -> io::Result<()> {
        self.field(key)?.write(v)
    }
    fn endpoint_group<'a>(&self, key: &'a str) -> Option<&'a str> {
        (key == "ProxyServer").then_some(key)
    }
    fn notify(&self) -> io::Result<()> {
        refresh()
    }
}
