#![cfg(any(windows, target_os = "linux"))]

use fs2::FileExt;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
};

#[derive(Default)]
pub struct Watchdog(Option<ChildStdin>);

pub fn recovery_lock(dir: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("watchdog.lock"))?;
    FileExt::lock_exclusive(&lock)?;
    Ok(lock)
}

#[cfg(windows)]
fn windows_job_requires_breakaway() -> bool {
    use std::{mem::size_of, ptr};
    use windows_sys::Win32::System::{
        JobObjects::{
            IsProcessInJob, JobObjectExtendedLimitInformation, QueryInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
        },
        Threading::GetCurrentProcess,
    };

    let mut in_job = 0;
    if unsafe { IsProcessInJob(GetCurrentProcess(), ptr::null_mut(), &mut in_job) } == 0 {
        return true;
    }
    if in_job == 0 {
        return false;
    }

    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        QueryInformationJobObject(
            ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return true;
    }

    let limit_flags = info.BasicLimitInformation.LimitFlags;
    let allows_breakaway =
        (limit_flags & (JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)) != 0;
    let kill_on_close = (limit_flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) != 0;

    // Break away whenever permitted, or when the job would kill children on close
    // (failing safely if breakaway is forbidden). Omit breakaway for benign host jobs
    // such as the Windows PCA/installer job that neither sets KILL_ON_JOB_CLOSE nor
    // permits breakaway.
    allows_breakaway || kill_on_close
}

#[cfg(windows)]
pub fn configure_windows_launcher(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    };
    let mut flags = CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW;
    if windows_job_requires_breakaway() {
        flags |= CREATE_BREAKAWAY_FROM_JOB;
    }
    command.creation_flags(flags);
}

impl Watchdog {
    pub fn arm(&mut self, directory: &Path) -> io::Result<()> {
        if self.0.is_some() {
            return Ok(());
        }
        let executable = std::env::current_exe()?.with_file_name(if cfg!(windows) {
            "aurelix-watchdog.exe"
        } else {
            "aurelix-watchdog"
        });
        let mut command = Command::new(executable);
        command
            .arg(std::process::id().to_string())
            .arg(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            // Windows has no zombie processes, so launch the detached watchdog directly
            // in a single spawn instead of going through an intermediary launcher process.
            command.arg("--detached");
            configure_windows_launcher(&mut command);
        }
        let mut child = command.spawn()?;
        let pipe = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let mut ready = [0];
        let result = child
            .stdout
            .take()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .read_exact(&mut ready);
        #[cfg(not(windows))]
        if !child.wait()?.success() {
            return Err(io::Error::other("watchdog launcher failed"));
        }
        result?;
        if ready != [b'A'] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0 = Some(pipe);
        Ok(())
    }

    pub fn disarm(&mut self) -> io::Result<()> {
        if let Some(mut pipe) = self.0.take() {
            pipe.write_all(b"C")?;
        }
        Ok(())
    }
}
