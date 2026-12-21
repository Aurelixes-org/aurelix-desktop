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
pub fn configure_windows_launcher(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    };
    // A host job that forbids breakaway cannot safely run the watchdog.
    command.creation_flags(
        CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB,
    );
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
        configure_windows_launcher(&mut command);
        let mut child = command.spawn()?;
        // Keep the pipe open while reaping the intermediary launcher.
        let pipe = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let mut ready = [0];
        let result = child
            .stdout
            .take()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .read_exact(&mut ready);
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
