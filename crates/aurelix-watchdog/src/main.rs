#[cfg(not(any(windows, target_os = "linux")))]
fn main() {}

#[cfg(any(windows, target_os = "linux"))]
mod watchdog {
    use helper_client::{PrivilegedHelperClient, Request};
    use mihomo_core::{process, process_exit};
    use std::{
        fs::OpenOptions,
        io::{self, Read, Write},
        path::{Path, PathBuf},
        sync::mpsc,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    #[derive(Debug, PartialEq)]
    enum Event {
        Disarm,
        PipeClosed,
        ParentExited,
    }

    fn log(file: &mut std::fs::File, event: &str) {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        if let Err(error) = writeln!(file, "{time} {event}") {
            eprintln!("watchdog log failed: {error}");
        }
    }

    #[cfg(target_os = "linux")]
    fn detach() -> io::Result<()> {
        // Fork before creating threads. The launcher exits immediately and the app reaps it.
        unsafe {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGPIPE] {
                if libc::signal(signal, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
            }
            match libc::fork() {
                -1 => Err(io::Error::last_os_error()),
                0 => Ok(()),
                _ => libc::_exit(0),
            }
        }
    }

    #[cfg(windows)]
    fn detach() -> io::Result<()> {
        use windows_sys::Win32::System::Console::{
            GetConsoleCP, SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
        };
        unsafe extern "system" fn ignore(event: u32) -> i32 {
            matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT).into()
        }
        if unsafe { GetConsoleCP() != 0 && SetConsoleCtrlHandler(Some(ignore), 1) == 0 } {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn restore_proxy(dir: &Path, owner_pid: u32) -> io::Result<()> {
        if !dir.join("proxy_snapshot.json").exists() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        let proxy = system_proxy_core::linux::LinuxSystemProxy::detect(dir.to_owned())?;
        #[cfg(windows)]
        let proxy = system_proxy_core::windows::WindowsSystemProxy::open(dir.to_owned())?;
        proxy.restore_for_owner(owner_pid).map(|_| ())
    }

    fn restore_core(dir: &Path, owner_pid: u32) -> io::Result<()> {
        if ![process::CORE_PID_FILE, process::LEGACY_PID_FILE]
            .iter()
            .any(|name| dir.join(name).exists())
        {
            return Ok(());
        }
        let exe = std::env::current_exe()?
            .with_file_name(if cfg!(windows) {
                "aurelix-core.exe"
            } else {
                "aurelix-core"
            })
            .canonicalize()?;
        process::recover_records_for_owner(dir, &exe, &dir.join("runtime.yaml"), owner_pid)
    }

    pub fn run() -> io::Result<()> {
        let mut args = std::env::args_os().skip(1);
        let parent = args
            .next()
            .and_then(|arg| arg.to_str()?.parse::<u32>().ok())
            .filter(|pid| *pid > 0)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let dir = PathBuf::from(args.next().ok_or(io::ErrorKind::InvalidInput)?);
        #[cfg(windows)]
        if args.next().as_deref() != Some(std::ffi::OsStr::new("--detached")) {
            // Wait for the short-lived launcher to exit before the app changes networking.
            let mut command = std::process::Command::new(std::env::current_exe()?);
            command
                .arg(parent.to_string())
                .arg(&dir)
                .arg("--detached")
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::null());
            aurelix_watchdog::configure_windows_launcher(&mut command);
            command.spawn()?;
            return Ok(());
        }
        detach()?;
        let _lock = aurelix_watchdog::recovery_lock(&dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("watchdog.log"))?;
        let (send, receive) = mpsc::channel();
        let exit_send = send.clone();
        let _parent = match process_exit::monitor(parent, move || {
            let _ = exit_send.send(Event::ParentExited);
        }) {
            Ok(monitor) => Some(monitor),
            Err(error) => {
                log(
                    &mut file,
                    &format!("parent monitor unavailable, using pipe EOF: {error}"),
                );
                None
            }
        };
        std::thread::Builder::new()
            .name("aurelix-watchdog-pipe".into())
            .spawn(move || {
                let mut byte = [0];
                let event = if io::stdin().read_exact(&mut byte).is_ok() && byte == [b'C'] {
                    Event::Disarm
                } else {
                    Event::PipeClosed
                };
                let _ = send.send(event);
            })?;
        log(
            &mut file,
            &format!("armed pid={parent} watchdog_pid={}", std::process::id()),
        );
        // A parent lost during arm is still eligible for cleanup even if this write fails.
        if let Err(error) = io::stdout()
            .write_all(b"A")
            .and_then(|_| io::stdout().flush())
        {
            log(&mut file, &format!("readiness pipe closed: {error}"));
        }
        let first = receive.recv().unwrap_or(Event::PipeClosed);
        let deadline = Instant::now() + Duration::from_millis(150);
        let mut event = first;
        while event != Event::Disarm {
            let Ok(next) = receive.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                break;
            };
            event = next;
        }
        if event == Event::Disarm {
            log(&mut file, "disarmed");
            return Ok(());
        }
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        log(&mut file, &format!("triggered {event:?}"));
        let proxy = restore_proxy(&dir, parent);
        log(&mut file, &format!("system proxy: {proxy:?}"));
        let core = restore_core(&dir, parent);
        log(&mut file, &format!("user core: {core:?}"));
        let helper = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(|runtime| {
                runtime.block_on(async {
                    tokio::time::timeout(
                        Duration::from_millis(700),
                        PrivilegedHelperClient::call(Request::RecoverOwner { pid: parent }),
                    )
                    .await
                })
            });
        log(&mut file, &format!("helper core / TUN DNS: {helper:?}"));
        log(&mut file, "completed");
        proxy.and(core)
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn main() -> std::io::Result<()> {
    watchdog::run()
}
