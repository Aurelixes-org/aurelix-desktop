use super::*;
use std::collections::BTreeMap;
pub trait Settings {
    type Value: Serialize + DeserializeOwned + Eq + Clone;
    fn read(&self, key: &str) -> io::Result<Self::Value>;
    fn write(&self, key: &str, value: &Self::Value) -> io::Result<()>;
    fn notify(&self) -> io::Result<()>;
    /// Changing a proxy endpoint transfers ownership of the session back to its user.
    fn endpoint_group<'a>(&self, _key: &'a str) -> Option<&'a str> {
        None
    }
}
#[derive(Serialize, Deserialize)]
struct Entry<V> {
    key: String,
    before: V,
    after: V,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SnapshotFile<V> {
    Owned {
        owner_pid: u32,
        #[serde(default)]
        owner_started: Option<u64>,
        entries: Vec<Entry<V>>,
    },
    Legacy(Vec<Entry<V>>),
}

fn process_start_time(pid: u32) -> Option<u64> {
    let id = sysinfo::Pid::from_u32(pid);
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id]), true);
    system.process(id).map(|p| p.start_time())
}

fn is_other_owner_alive(owner_pid: u32, owner_started: Option<u64>, caller_pid: u32) -> bool {
    if owner_pid == 0 || owner_pid == caller_pid {
        return false;
    }
    match process_start_time(owner_pid) {
        Some(started) => owner_started.is_none_or(|expected| expected == started),
        None => false,
    }
}

fn restore_entries<S: Settings>(settings: &S, entries: &[Entry<S::Value>]) -> io::Result<()> {
    let mut transferred = std::collections::BTreeSet::new();
    let mut unreadable = std::collections::BTreeSet::new();
    let mut error = None;
    let mut current_values = BTreeMap::new();
    for entry in entries {
        match settings.read(&entry.key) {
            Ok(current) => {
                if let Some(group) = settings.endpoint_group(&entry.key) {
                    if current != entry.after && current != entry.before { transferred.insert(group); }
                }
                current_values.insert(&entry.key, current);
            }
            Err(cause) => {
                if let Some(group) = settings.endpoint_group(&entry.key) { unreadable.insert(group); }
                error.get_or_insert(cause);
            }
        }
    }
    for entry in entries.iter().rev() {
        if settings.endpoint_group(&entry.key).map_or(!transferred.is_empty(), |group| {
            transferred.contains(group) || unreadable.contains(group)
        }) {
            continue;
        }
        if current_values.get(&entry.key) == Some(&entry.after) && entry.before != entry.after {
            if let Err(cause) = settings.write(&entry.key, &entry.before) {
                error.get_or_insert(cause);
            }
        }
    }
    if let Err(cause) = settings.notify() { error.get_or_insert(cause); }
    error.map_or(Ok(()), Err)
}
pub fn apply_all<S: Settings>(
    file: &Path,
    settings: &S,
    changes: Vec<(String, S::Value)>,
) -> io::Result<()> {
    let _guard = lock(file)?;
    let self_pid = std::process::id();
    if file.exists() {
        let existing: SnapshotFile<S::Value> = serde_json::from_reader(File::open(file)?)?;
        let entries = match existing {
            SnapshotFile::Owned {
                owner_pid,
                owner_started,
                entries,
            } => {
                if is_other_owner_alive(owner_pid, owner_started, self_pid) {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                entries
            }
            SnapshotFile::Legacy(entries) => entries,
        };
        let requested: BTreeMap<_, _> = changes.iter().map(|(k, v)| (k, v)).collect();
        if entries.len() == changes.len()
            && entries.iter().all(|e| {
                requested.get(&e.key).copied() == Some(&e.after)
                    && settings.read(&e.key).as_ref().ok() == Some(&e.after)
            })
        {
            return Ok(());
        }
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let entries = changes
        .into_iter()
        .map(|(key, after)| {
            Ok(Entry {
                before: settings.read(&key)?,
                key,
                after,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let snapshot = SnapshotFile::Owned {
        owner_pid: self_pid,
        owner_started: process_start_time(self_pid),
        entries,
    };
    let mut temp = NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    serde_json::to_writer(&mut temp, &snapshot)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(file)?;
    sync_parent(file)?;
    let SnapshotFile::Owned { entries, .. } = snapshot else {
        unreachable!()
    };
    let result = entries
        .iter()
        .filter(|e| e.before != e.after)
        .try_for_each(|e| settings.write(&e.key, &e.after))
        .and_then(|_| settings.notify());
    if let Err(error) = result {
        restore_entries(settings, &entries)?;
        std::fs::remove_file(file)?;
        sync_parent(file)?;
        return Err(error);
    }
    Ok(())
}
pub fn restore_all<S: Settings>(file: &Path, settings: &S) -> io::Result<()> {
    restore_all_for_caller(file, settings, std::process::id()).map(|_| ())
}
pub fn restore_all_for_caller<S: Settings>(
    file: &Path,
    settings: &S,
    caller_pid: u32,
) -> io::Result<bool> {
    if !file.exists() {
        return Ok(false);
    }
    let _guard = lock(file)?;
    let source = match File::open(file) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let snapshot: SnapshotFile<S::Value> = serde_json::from_reader(source)?;
    let entries = match snapshot {
        SnapshotFile::Owned {
            owner_pid,
            owner_started,
            entries,
        } => {
            if is_other_owner_alive(owner_pid, owner_started, caller_pid) {
                return Ok(false);
            }
            entries
        }
        SnapshotFile::Legacy(entries) => entries,
    };
    restore_entries(settings, &entries)?;
    std::fs::remove_file(file)?;
    sync_parent(file)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    struct Os {
        values: RefCell<BTreeMap<String, u16>>,
        fail: Cell<bool>,
        journal: std::path::PathBuf,
    }
    impl Settings for Os {
        type Value = u16;
        fn read(&self, key: &str) -> io::Result<u16> {
            Ok(*self.values.borrow().get(key).unwrap_or(&0))
        }
        fn write(&self, key: &str, v: &u16) -> io::Result<()> {
            assert!(self.journal.is_file());
            if key == "mode" && self.fail.replace(false) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.values.borrow_mut().insert(key.into(), *v);
            Ok(())
        }
        fn endpoint_group<'a>(&self, key: &'a str) -> Option<&'a str> {
            (key == "port").then_some(key)
        }
        fn notify(&self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn partial_mutation_rolls_back_and_manual_edits_survive() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proxy_snapshot.json");
        let os = Os {
            values: RefCell::default(),
            fail: Cell::new(true),
            journal: file.clone(),
        };
        let changes = vec![("port".into(), 7890), ("mode".into(), 1)];
        assert!(apply_all(&file, &os, changes.clone()).is_err());
        assert_eq!(os.read("port").unwrap(), 0);
        assert!(!file.exists());
        apply_all(&file, &os, changes).unwrap();
        os.write("port", &3128).unwrap();
        restore_all(&file, &os).unwrap();
        assert_eq!(os.read("port").unwrap(), 3128);
        assert_eq!(os.read("mode").unwrap(), 1);
        assert!(!file.exists());
    }

    #[test]
    fn proxy_recovery_keeps_trying_after_a_read_and_a_write_fail() {
        struct Faults {
            inner: Os,
            recovering: Cell<bool>,
            notified: Cell<bool>,
        }
        impl Settings for Faults {
            type Value = u16;
            fn read(&self, key: &str) -> io::Result<u16> {
                if key == "http" && self.recovering.get() { return Err(io::ErrorKind::PermissionDenied.into()); }
                self.inner.read(key)
            }
            fn write(&self, key: &str, value: &u16) -> io::Result<()> {
                if key == "https" && self.recovering.get() { return Err(io::ErrorKind::PermissionDenied.into()); }
                self.inner.write(key, value)
            }
            fn notify(&self) -> io::Result<()> { self.notified.set(true); Ok(()) }
            fn endpoint_group<'a>(&self, key: &'a str) -> Option<&'a str> {
                matches!(key, "http" | "https" | "socks").then_some(key)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proxy_snapshot.json");
        let settings = Faults {
            inner: Os { values: RefCell::default(), fail: Cell::new(false), journal: file.clone() },
            recovering: Cell::new(false), notified: Cell::new(false),
        };
        apply_all(&file, &settings, ["socks", "bypass", "https", "http"].into_iter().map(|key| (key.into(), 1)).collect()).unwrap();
        settings.notified.set(false);
        settings.recovering.set(true);
        assert!(restore_all(&file, &settings).is_err());
        assert_eq!(settings.read("socks").unwrap(), 0);
        assert_eq!(settings.read("bypass").unwrap(), 0);
        assert!(settings.notified.get());
        assert!(file.exists());
        settings.recovering.set(false);
        restore_all(&file, &settings).unwrap();
        assert_eq!(settings.read("https").unwrap(), 0);
        assert_eq!(settings.read("http").unwrap(), 0);
        assert!(!file.exists());
    }

    #[test]
    fn live_other_owner_snapshot_is_preserved_and_legacy_restores() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proxy_snapshot.json");
        let os = Os {
            values: RefCell::default(),
            fail: Cell::new(false),
            journal: file.clone(),
        };
        apply_all(&file, &os, vec![("port".into(), 7890), ("mode".into(), 1)]).unwrap();
        // Calling restore_all_for_caller as a different PID while current process is alive must skip
        let other_pid = std::process::id().wrapping_add(1).max(1);
        assert!(!restore_all_for_caller(&file, &os, other_pid).unwrap());
        assert!(file.exists());
        assert_eq!(os.read("port").unwrap(), 7890);

        // Calling as the owning PID restores and deletes the snapshot
        assert!(restore_all_for_caller(&file, &os, std::process::id()).unwrap());
        assert!(!file.exists());
        assert_eq!(os.read("port").unwrap(), 0);

        // Legacy format (plain array) still restores
        let legacy = vec![Entry {
            key: "port".to_owned(),
            before: 0u16,
            after: 7890u16,
        }];
        std::fs::write(&file, serde_json::to_vec(&legacy).unwrap()).unwrap();
        os.write("port", &7890).unwrap();
        assert!(restore_all_for_caller(&file, &os, other_pid).unwrap());
        assert!(!file.exists());
        assert_eq!(os.read("port").unwrap(), 0);
    }
}
