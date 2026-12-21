//! Wait for the actual process object and interrupt the wait when the owner disarms it.
use std::{io, thread};

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use std::os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    };

    pub struct Monitor(UnixStream);

    impl Drop for Monitor {
        fn drop(&mut self) {
            // EOF alone wakes the poller, even when dropping during shutdown.
            let _ = self.0.shutdown(std::net::Shutdown::Both);
        }
    }

    pub fn identity(pid: u32) -> io::Result<(u64, bool)> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
        let (_, fields) = stat.rsplit_once(") ").ok_or(io::ErrorKind::InvalidData)?;
        let state = fields
            .split_ascii_whitespace()
            .next()
            .ok_or(io::ErrorKind::InvalidData)?;
        let started = fields
            .split_ascii_whitespace()
            .nth(19)
            .and_then(|start| start.parse().ok())
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok((started, state != "Z" && state != "X"))
    }

    pub fn monitor(pid: u32, exited: impl FnOnce() + Send + 'static) -> io::Result<Monitor> {
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        let (process, legacy) = if fd >= 0 {
            (Some(unsafe { OwnedFd::from_raw_fd(fd as i32) }), None)
        } else {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ESRCH) => {
                    exited();
                    return UnixStream::pair().map(|(cancel, _)| Monitor(cancel));
                }
                Some(libc::ENOSYS | libc::EINVAL | libc::EPERM) => (None, Some(identity(pid)?.0)),
                _ => return Err(error),
            }
        };
        let (cancel, wait) = UnixStream::pair()?;
        thread::Builder::new()
            .name("aurelix-process-exit".into())
            .spawn(move || {
                let mut poll = [
                    libc::pollfd {
                        fd: wait.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: process.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                loop {
                    if let Some(started) = legacy {
                        match identity(pid) {
                            Ok((now, true)) if now == started => (),
                            Ok(_) => {
                                exited();
                                break;
                            }
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                                exited();
                                break;
                            }
                            Err(error) => {
                                super::warn("read legacy process identity", &error);
                                break;
                            }
                        }
                    }
                    let count = unsafe {
                        libc::poll(
                            poll.as_mut_ptr(),
                            poll.len() as _,
                            if legacy.is_some() { 250 } else { -1 },
                        )
                    };
                    if count < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        super::warn("wait for process exit", &error);
                        break;
                    }
                    if poll[0].revents != 0 {
                        break;
                    }
                    if poll[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                        exited();
                        break;
                    }
                }
            })?;
        Ok(Monitor(cancel))
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        sync::Arc,
    };
    use windows_sys::Win32::{
        Foundation::{WAIT_FAILED, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, OpenProcess, SetEvent, WaitForMultipleObjects, INFINITE,
            PROCESS_SYNCHRONIZE,
        },
    };

    pub struct Monitor(Arc<OwnedHandle>);
    impl Drop for Monitor {
        fn drop(&mut self) {
            if unsafe { SetEvent(self.0.as_raw_handle()) } == 0 {
                super::warn("cancel process exit wait", &io::Error::last_os_error());
            }
        }
    }

    pub fn monitor(pid: u32, exited: impl FnOnce() + Send + 'static) -> io::Result<Monitor> {
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        let cancel = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if cancel.is_null() {
            return Err(io::Error::last_os_error());
        }
        let cancel = Arc::new(unsafe { OwnedHandle::from_raw_handle(cancel) });
        let wait = cancel.clone();
        thread::Builder::new()
            .name("aurelix-process-exit".into())
            .spawn(move || {
                let handles = [wait.as_raw_handle(), process.as_raw_handle()];
                let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if result == WAIT_OBJECT_0 + 1 {
                    exited();
                }
                if result == WAIT_FAILED {
                    super::warn("wait for process exit", &io::Error::last_os_error());
                }
            })?;
        Ok(Monitor(cancel))
    }
}

fn warn(operation: &str, error: &io::Error) {
    aurelix_shared::diag_warn!("process-exit", "{operation} failed: {error}");
}

#[cfg(target_os = "linux")]
pub use native::identity;
pub use native::{monitor, Monitor};
