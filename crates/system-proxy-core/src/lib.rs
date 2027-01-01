use fs2::FileExt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};
use tempfile::NamedTempFile;

pub const STATIC_BYPASS: &[&str] = &[
    "127.0.0.1",
    "localhost",
    "::1",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "*.local",
];

pub fn default_bypass() -> Vec<String> {
    let mut entries: Vec<String> = STATIC_BYPASS.iter().map(|s| (*s).to_owned()).collect();
    for host in aurelix_shared::endpoints::proxy_bypass_hosts() {
        if !entries.iter().any(|existing| existing == host) {
            entries.push(host.clone());
        }
    }
    entries
}

/// A single independently mutable OS setting. Composite adapters must snapshot
/// each setting separately so partially applied updates can be recovered.
pub trait Setting {
    type Value: Eq + Serialize + DeserializeOwned;
    fn read(&self) -> io::Result<Self::Value>;
    fn write(&self, value: &Self::Value) -> io::Result<()>;
}
#[derive(Deserialize, Serialize)]
struct Snapshot<V> {
    original: V,
    applied: V,
}

fn lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    file.lock_exclusive()?;
    Ok(file)
}
fn load<V: DeserializeOwned>(path: &Path) -> io::Result<Option<Snapshot<V>>> {
    match File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(file)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()?;
    Ok(())
}
pub fn apply<S: Setting>(path: &Path, setting: &S, desired: S::Value) -> io::Result<()> {
    let _guard = lock(path)?;
    let current = setting.read()?;
    if let Some(saved) = load::<S::Value>(path)? {
        if current == saved.applied && desired == saved.applied {
            return Ok(());
        }
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if current == desired {
        return Ok(());
    }
    let mut tmp = NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let snapshot = Snapshot {
        original: current,
        applied: desired,
    };
    serde_json::to_writer(&mut tmp, &snapshot)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    sync_parent(path)?;
    setting.write(&snapshot.applied)
}
pub fn restore<S: Setting>(path: &Path, setting: &S) -> io::Result<bool> {
    let _guard = lock(path)?;
    let Some(saved) = load::<S::Value>(path)? else {
        return Ok(false);
    };
    let owned = setting.read()? == saved.applied;
    if owned {
        setting.write(&saved.original)?;
    }
    std::fs::remove_file(path)?;
    sync_parent(path)?;
    Ok(owned)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct Local(Cell<u16>);
    impl Setting for Local {
        type Value = u16;
        fn read(&self) -> io::Result<u16> {
            Ok(self.0.get())
        }
        fn write(&self, value: &u16) -> io::Result<()> {
            self.0.set(*value);
            Ok(())
        }
    }
    #[test]
    fn recovery_preserves_manual_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proxy_snapshot.json");
        let setting = Local(Cell::new(1000));
        apply(&path, &setting, 7890).unwrap();
        apply(&path, &setting, 7890).unwrap();
        assert!(restore(&path, &setting).unwrap());
        assert_eq!(setting.0.get(), 1000);
        apply(&path, &setting, 7890).unwrap();
        setting.0.set(8888);
        assert!(!restore(&path, &setting).unwrap());
        assert_eq!(setting.0.get(), 8888);
    }
}
#[cfg(any(windows, target_os = "linux", test))]
pub mod dns;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod transaction;
#[cfg(windows)]
pub mod windows;
