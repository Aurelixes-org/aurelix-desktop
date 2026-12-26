use aurelix_shared::{diag_error, diag_info};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
#[cfg(unix)]
use std::{
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tempfile::NamedTempFile;

pub const CORE_PID_FILE: &str = "aurelix-core.pid.json";
pub const LEGACY_PID_FILE: &str = "kernel.pid.json";

pub fn recover_records(directory: &Path, executable: &Path, config: &Path) -> io::Result<()> {
    recover_records_for_owner(directory, executable, config, std::process::id())
}

pub fn recover_records_for_owner(
    directory: &Path,
    executable: &Path,
    config: &Path,
    caller_pid: u32,
) -> io::Result<()> {
    let mut result = Ok(());
    for name in [CORE_PID_FILE, LEGACY_PID_FILE] {
        let record = directory.join(name);
        if record.exists() {
            let recovered = config.canonicalize().and_then(|config| {
                MihomoProcessManager::new(record).recover_for_owner(executable, &config, caller_pid)
            });
            result = result.and(recovered);
        }
    }
    result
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
    let id = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[id]), true);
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

#[derive(Serialize, Deserialize)]
struct Identity {
    pid: u32,
    started: u64,
    executable: PathBuf,
    config: PathBuf,
    #[serde(default)]
    owner_pid: Option<u32>,
    #[serde(default)]
    owner_started: Option<u64>,
}
impl Identity {
    fn for_spawned(pid: u32, executable: &Path, config: &Path) -> io::Result<Self> {
        let started = process_start_time(pid).ok_or(io::ErrorKind::NotFound)?;
        let self_pid = std::process::id();
        Ok(Self {
            pid,
            started,
            executable: executable.to_owned(),
            config: config.to_owned(),
            owner_pid: Some(self_pid),
            owner_started: process_start_time(self_pid),
        })
    }

    fn read(pid: u32, executable: &Path, config: &Path) -> io::Result<Self> {
        let id = Pid::from_u32(pid);
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[id]),
            true,
            sysinfo::ProcessRefreshKind::nothing()
                .with_exe(sysinfo::UpdateKind::Always)
                .with_cmd(sysinfo::UpdateKind::Always),
        );
        let process = system.process(id).ok_or(io::ErrorKind::NotFound)?;
        if process.exe().and_then(|p| p.canonicalize().ok()).as_deref() != Some(executable)
            || !process
                .cmd()
                .windows(2)
                .any(|w| w[0] == "-f" && Path::new(&w[1]) == config)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let self_pid = std::process::id();
        Ok(Self {
            pid,
            started: process.start_time(),
            executable: executable.to_owned(),
            config: config.to_owned(),
            owner_pid: Some(self_pid),
            owner_started: process_start_time(self_pid),
        })
    }
}
pub struct MihomoProcessManager {
    child: Option<Child>,
    record: PathBuf,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}
impl MihomoProcessManager {
    pub fn new(record: PathBuf) -> Self {
        Self {
            record,
            #[cfg(windows)]
            job: None,
            child: None,
        }
    }
    pub fn start(&mut self, exe: &Path, dir: &Path, config: &Path) -> io::Result<()> {
        self.spawn(exe, dir, config, false)
    }

    pub fn start_privileged(&mut self, exe: &Path, dir: &Path, config: &Path) -> io::Result<()> {
        self.spawn(exe, dir, config, true)
    }

    fn spawn(
        &mut self,
        exe: &Path,
        dir: &Path,
        config: &Path,
        _privileged: bool,
    ) -> io::Result<()> {
        if self.child.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let exe = exe.canonicalize()?;
        let config = config.canonicalize()?;
        self.recover(&exe, &config)?;
        let mut command = Command::new(&exe);
        #[cfg(target_os = "linux")]
        if !_privileged {
            use std::os::unix::process::CommandExt;
            let parent_pid = std::process::id() as libc::pid_t;
            // Covers a parent crash between spawning the kernel and persisting its PID.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut acl = String::from("D:P(D;;GA;;;NU)(A;;GA;;;SY)");
            if !_privileged {
                let sid = crate::windows_identity::current_user_sid()?;
                acl.push_str(&format!("(A;;GA;;;{sid})"));
            }
            command
                .creation_flags(0x08000000)
                .env("LISTEN_NAMEDPIPE_SDDL", acl);
        }
        let diag_stdio = || {
            if aurelix_shared::diag::is_enabled() {
                Stdio::inherit()
            } else {
                Stdio::null()
            }
        };
        diag_info!(
            "process",
            "spawning kernel exe={} config={}",
            exe.display(),
            config.display()
        );
        let mut child = command
            .args(["-d"])
            .arg(dir)
            .arg("-f")
            .arg(&config)
            .stdin(Stdio::null())
            .stdout(diag_stdio())
            .stderr(diag_stdio())
            .spawn()
            .map_err(|e| {
                diag_error!("process", "failed to spawn kernel {}: {e}", exe.display());
                e
            })?;
        let pid = child.id();
        #[cfg(windows)]
        let job = match kill_on_close_job(&child) {
            Ok(job) => job,
            Err(error) => {
                diag_error!("process", "failed to attach core to a kill-on-close job: {error}");
                if let Err(cause) = child.kill().and_then(|_| child.wait().map(|_| ())) {
                    diag_error!("process", "cleanup after failed job assignment failed: {cause}");
                }
                return Err(error);
            }
        };
        let save = (|| {
            let id = Identity::for_spawned(pid, &exe, &config)?;
            let mut file =
                NamedTempFile::new_in(self.record.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            serde_json::to_writer(&mut file, &id)?;
            file.as_file().sync_all()?;
            file.persist(&self.record)?;
            Ok::<(), io::Error>(())
        })();
        if let Err(e) = save {
            diag_error!("process", "failed to persist kernel pid record (pid={pid}): {e}");
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        diag_info!("process", "kernel spawned pid={pid}");
        self.child = Some(child);
        #[cfg(windows)]
        { self.job = Some(job); }
        Ok(())
    }
    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }

    pub fn recover(&self, exe: &Path, config: &Path) -> io::Result<()> {
        self.recover_for_owner(exe, config, std::process::id())
    }

    pub fn recover_for_owner(&self, exe: &Path, config: &Path, caller_pid: u32) -> io::Result<()> {
        let data = match fs::read(&self.record) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            v => v?,
        };
        let old: Identity = serde_json::from_slice(&data)?;
        if let Some(owner_pid) = old.owner_pid {
            if is_other_owner_alive(owner_pid, old.owner_started, caller_pid) {
                diag_info!(
                    "process",
                    "skipping kernel pid record owned by live pid={owner_pid}"
                );
                return Ok(());
            }
        }
        if old.executable != exe || old.config != config {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match Identity::read(old.pid, exe, config) {
            Ok(now) if now.started == old.started => {
                let id = Pid::from_u32(old.pid);
                let mut sys = System::new();
                sys.refresh_processes(ProcessesToUpdate::Some(&[id]), true);
                if let Some(p) = sys.process(id) {
                    if p.start_time() == old.started && !p.kill() {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                }
            }
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                return Err(e)
            }
            _ => {}
        }
        fs::remove_file(&self.record)
    }
    pub fn is_running(&mut self) -> io::Result<bool> {
        match self.child.as_mut() {
            Some(child) => Ok(child.try_wait()?.is_none()),
            None => Ok(false),
        }
    }
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
    pub fn stop(&mut self) -> io::Result<()> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        if child.try_wait()?.is_none() {
            #[cfg(unix)]
            {
                unsafe {
                    libc::kill(child.id() as i32, libc::SIGTERM);
                }
                let deadline = Instant::now() + Duration::from_millis(700);
                while child.try_wait()?.is_none() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(20))
                }
            }
            if child.try_wait()?.is_none() {
                child.kill()?;
            }
            child.wait()?;
        }
        self.child = None;
        #[cfg(windows)]
        { self.job = None; }
        match fs::remove_file(&self.record) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(windows)]
fn kill_on_close_job(child: &Child) -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, SetInformationJobObject,
        JobObjectExtendedLimitInformation, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() { return Err(io::Error::last_os_error()); }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe { SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of_val(&limits) as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 { return Err(io::Error::last_os_error()); }
    Ok(job)
}
impl Drop for MihomoProcessManager {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
