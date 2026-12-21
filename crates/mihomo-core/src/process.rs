use aurelix_shared::{diag_error, diag_info};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tempfile::NamedTempFile;

#[derive(Serialize, Deserialize)]
struct Identity {
    pid: u32,
    started: u64,
    executable: PathBuf,
    config: PathBuf,
}
impl Identity {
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
        Ok(Self {
            pid,
            started: process.start_time(),
            executable: executable.to_owned(),
            config: config.to_owned(),
        })
    }
}
pub struct MihomoProcessManager {
    child: Option<Child>,
    record: PathBuf,
}
impl MihomoProcessManager {
    pub fn new(record: PathBuf) -> Self {
        Self {
            record,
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
        let save = (|| {
            let id = Identity::read(pid, &exe, &config)?;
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
        Ok(())
    }
    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }

    pub fn recover(&self, exe: &Path, config: &Path) -> io::Result<()> {
        let data = match fs::read(&self.record) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            v => v?,
        };
        let old: Identity = serde_json::from_slice(&data)?;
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
    pub fn stop(&mut self) -> io::Result<()> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        if child.try_wait()?.is_none() {
            #[cfg(unix)]
            unsafe {
                libc::kill(child.id() as i32, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_millis(700);
            while child.try_wait()?.is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20))
            }
            if child.try_wait()?.is_none() {
                child.kill()?;
            }
            child.wait()?;
        }
        self.child = None;
        fs::remove_file(&self.record)
    }
}
impl Drop for MihomoProcessManager {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
