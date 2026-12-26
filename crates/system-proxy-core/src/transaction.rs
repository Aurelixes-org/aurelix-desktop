use super::*;
use std::collections::BTreeMap;
pub trait Settings {
    type Value: Serialize + DeserializeOwned + Eq + Clone;
    fn read(&self, key: &str) -> io::Result<Self::Value>;
    fn write(&self, key: &str, value: &Self::Value) -> io::Result<()>;
    fn read_batch(&self, keys: &[&str]) -> BTreeMap<String, io::Result<Self::Value>> {
        keys.iter()
            .map(|&key| (key.to_owned(), self.read(key)))
            .collect()
    }
    fn write_batch(&self, updates: &[(&str, &Self::Value)]) -> io::Result<()> {
        for &(key, value) in updates {
            self.write(key, value)?;
        }
        Ok(())
    }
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

#[cfg(windows)]
fn process_start_time(pid: u32) -> Option<u64> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let owned = OwnedHandle::from_raw_handle(handle);
        let mut created: FILETIME = std::mem::zeroed();
        let mut exit: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        if GetProcessTimes(
            owned.as_raw_handle(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return None;
        }
        if exit.dwHighDateTime != 0 || exit.dwLowDateTime != 0 {
            return None;
        }
        let ticks = ((created.dwHighDateTime as u64) << 32) | (created.dwLowDateTime as u64);
        Some((ticks / 10_000_000).saturating_sub(WINDOWS_TO_UNIX_EPOCH_SECS))
    }
}

#[cfg(not(windows))]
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
    let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
    let mut read_results = settings.read_batch(&keys);
    for entry in entries {
        match read_results
            .remove(&entry.key)
            .unwrap_or_else(|| settings.read(&entry.key))
        {
            Ok(current) => {
                if let Some(group) = settings.endpoint_group(&entry.key) {
                    if current != entry.after && current != entry.before {
                        transferred.insert(group);
                    }
                }
                current_values.insert(&entry.key, current);
            }
            Err(cause) => {
                if let Some(group) = settings.endpoint_group(&entry.key) {
                    unreadable.insert(group);
                }
                error.get_or_insert(cause);
            }
        }
    }
    let to_restore: Vec<(&str, &S::Value)> = entries
        .iter()
        .rev()
        .filter(|entry| {
            !settings
                .endpoint_group(&entry.key)
                .map_or(!transferred.is_empty(), |group| {
                    transferred.contains(group) || unreadable.contains(group)
                })
                && current_values.get(&entry.key) == Some(&entry.after)
                && entry.before != entry.after
        })
        .map(|entry| (entry.key.as_str(), &entry.before))
        .collect();
    if !to_restore.is_empty() && settings.write_batch(&to_restore).is_err() {
        // Fall back to best-effort per-key restoration so one failing key does not block others.
        for &(key, value) in &to_restore {
            if let Err(cause) = settings.write(key, value) {
                error.get_or_insert(cause);
            }
        }
    }
    if let Err(cause) = settings.notify() {
        error.get_or_insert(cause);
    }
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
        let existing_keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        let existing_values = settings.read_batch(&existing_keys);
        if entries.len() == changes.len()
            && entries.iter().all(|e| {
                requested.get(&e.key).copied() == Some(&e.after)
                    && existing_values
                        .get(&e.key)
                        .and_then(|res| res.as_ref().ok())
                        == Some(&e.after)
            })
        {
            return Ok(());
        }
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let change_keys: Vec<&str> = changes.iter().map(|(k, _)| k.as_str()).collect();
    let mut before_values = settings.read_batch(&change_keys);
    let entries = changes
        .into_iter()
        .map(|(key, after)| {
            let before = before_values
                .remove(&key)
                .unwrap_or_else(|| settings.read(&key))?;
            Ok(Entry { before, key, after })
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
    let updates: Vec<(&str, &S::Value)> = entries
        .iter()
        .filter(|e| e.before != e.after)
        .map(|e| (e.key.as_str(), &e.after))
        .collect();
    let result = if updates.is_empty() {
        Ok(())
    } else {
        settings.write_batch(&updates)
    }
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

    #[test]
    fn batch_hooks_reduce_per_key_round_trips_and_preserve_restore() {
        struct BatchedOs {
            inner: Os,
            batch_reads: Cell<usize>,
            batch_writes: Cell<usize>,
        }
        impl Settings for BatchedOs {
            type Value = u16;
            fn read(&self, key: &str) -> io::Result<u16> {
                self.inner.read(key)
            }
            fn write(&self, key: &str, v: &u16) -> io::Result<()> {
                self.inner.write(key, v)
            }
            fn read_batch(&self, keys: &[&str]) -> BTreeMap<String, io::Result<u16>> {
                self.batch_reads.set(self.batch_reads.get() + 1);
                keys.iter()
                    .map(|&k| (k.to_owned(), self.inner.read(k)))
                    .collect()
            }
            fn write_batch(&self, updates: &[(&str, &u16)]) -> io::Result<()> {
                self.batch_writes.set(self.batch_writes.get() + 1);
                for &(k, v) in updates {
                    self.inner.write(k, v)?;
                }
                Ok(())
            }
            fn notify(&self) -> io::Result<()> {
                self.inner.notify()
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proxy_snapshot.json");
        let os = BatchedOs {
            inner: Os {
                values: RefCell::default(),
                fail: Cell::new(false),
                journal: file.clone(),
            },
            batch_reads: Cell::new(0),
            batch_writes: Cell::new(0),
        };
        apply_all(
            &file,
            &os,
            vec![("http".into(), 7890), ("https".into(), 7890), ("mode".into(), 1)],
        )
        .unwrap();
        assert_eq!(os.batch_reads.get(), 1);
        assert_eq!(os.batch_writes.get(), 1);
        restore_all(&file, &os).unwrap();
        assert_eq!(os.batch_reads.get(), 2);
        assert_eq!(os.batch_writes.get(), 2);
        assert_eq!(os.read("http").unwrap(), 0);
        assert!(!file.exists());
    }
}
