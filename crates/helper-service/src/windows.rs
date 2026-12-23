use crate::{
    install,
    runtime::{self, Runtime},
};
use aurelix_shared::{diag_error, diag_info, AppNotice};
use helper_client::{PIPE, SERVICE_NAME};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{watch, Mutex, Semaphore},
};
use uuid::Uuid;
use windows_service::{
    define_windows_service,
    service::{
        ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    System::{
        Pipes::GetNamedPipeClientProcessId,
        Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

pub const TUN_DEVICE: &str = "aurelix-tun";
const CONTROLLER_PIPE: &str = r"\\.\pipe\aurelix-core-service";

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

pub fn state_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let dir = base.join("AurelixHelper");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn kernel_path() -> io::Result<PathBuf> {
    Ok(state_dir()?.join("aurelix-core.exe"))
}

fn daemon_path() -> io::Result<PathBuf> {
    Ok(state_dir()?.join("aurelix-helper.exe"))
}

pub fn controller() -> io::Result<PathBuf> {
    Ok(PathBuf::from(CONTROLLER_PIPE))
}

fn primary_adapter_guid() -> io::Result<Uuid> {
    let script = "$ErrorActionPreference='Stop'; \
        $r = Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object RouteMetric, InterfaceMetric | Select-Object -First 1; \
        $nic = Get-NetAdapter -InterfaceIndex $r.InterfaceIndex; \
        $nic.InterfaceGuid";
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NonInteractive", "-NoProfile", "-Command", script]);
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "primary adapter lookup failed: {}",
            out.status
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(io::Error::other)?;
    Uuid::parse_str(text.trim()).map_err(io::Error::other)
}

pub fn takeover_dns(home: &Path) -> io::Result<()> {
    let guid = primary_adapter_guid()?;
    system_proxy_core::dns::windows::takeover(home, guid)
}

pub fn restore_dns(home: &Path) -> io::Result<()> {
    system_proxy_core::dns::windows::restore(home)
}

pub struct Peer {
    pid: u32,
    created: u64,
}

fn process_creation_time(pid: u32) -> io::Result<u64> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let owned = OwnedHandle::from_raw_handle(handle);
        let mut created: FILETIME = zeroed();
        let mut exit: FILETIME = zeroed();
        let mut kernel: FILETIME = zeroed();
        let mut user: FILETIME = zeroed();
        if GetProcessTimes(
            owned.as_raw_handle(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if exit.dwHighDateTime != 0 || exit.dwLowDateTime != 0 {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(((created.dwHighDateTime as u64) << 32) | (created.dwLowDateTime as u64))
    }
}

impl Peer {
    pub fn pid(&self) -> u32 { self.pid }
    pub fn same_process(&self, other: &Self) -> bool {
        self.pid == other.pid && self.created == other.created
    }
    pub fn alive(&self) -> Result<bool, AppNotice> {
        match process_creation_time(self.pid) {
            Ok(created) => Ok(created == self.created),
            Err(_) => Ok(false),
        }
    }
}

fn is_valid_sid(sid: &str) -> bool {
    sid.starts_with("S-1-")
        && sid.len() <= 128
        && sid
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'S' | b'-'))
}

fn install_geodata(geodata_dir: Option<&Path>, state: &Path) {
    const MIN_BYTES: u64 = 64 * 1024;
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let Some(dir) = geodata_dir else { return };
    for name in ["GeoSite.dat", "GeoIP.dat"] {
        let src = dir.join(name);
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if !meta.is_file() || meta.len() < MIN_BYTES || meta.len() > MAX_BYTES {
            continue;
        }
        if let Ok(mut file) = File::open(&src) {
            let mut data = Vec::with_capacity(meta.len() as usize);
            if io::Read::read_to_end(&mut file, &mut data).is_ok() {
                let _ = runtime::atomic_file(&state.join(name), &data);
            }
        }
    }
}

fn manage(installing: bool, owner_sid: Option<String>, geodata_dir: Option<PathBuf>) -> io::Result<()> {
    let state = state_dir()?;
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(io::Error::other)?;

    if let Ok(existing) = manager.open_service(
        SERVICE_NAME,
        ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
    ) {
        let _ = existing.stop();
        for _ in 0..30 {
            if existing
                .query_status()
                .is_ok_and(|s| s.current_state == ServiceState::Stopped)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = existing.delete();
        drop(existing);
        std::thread::sleep(Duration::from_millis(200));
    }

    let _ = restore_dns(&state);

    if installing {
        let sid = owner_sid
            .filter(|s| is_valid_sid(s))
            .ok_or(io::ErrorKind::InvalidInput)?;
        let current_exe = std::env::current_exe()?;
        let src_kernel = current_exe.with_file_name("aurelix-core.exe");
        install::install_kernel(&src_kernel, &kernel_path()?)?;
        let _ = install::remove(&state.join("mihomo.exe"));
        let target_daemon = daemon_path()?;
        if current_exe.canonicalize().ok() != target_daemon.canonicalize().ok() {
            install::install_file(File::open(&current_exe)?, &target_daemon)?;
        }
        let fallback_geo = current_exe.parent().map(|d| d.join("resources"));
        install_geodata(geodata_dir.as_deref().or(fallback_geo.as_deref()), &state);
        runtime::atomic_file(&state.join("owner"), sid.as_bytes())?;

        let info = ServiceInfo {
            name: OsString::from(SERVICE_NAME),
            display_name: OsString::from("Aurelix System Network Service"),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: target_daemon,
            launch_arguments: vec![OsString::from("serve")],
            dependencies: vec![],
            account_name: None,
            account_password: None,
        };
        let service = manager
            .create_service(&info, ServiceAccess::START | ServiceAccess::CHANGE_CONFIG)
            .map_err(io::Error::other)?;
        service
            .start::<&OsStr>(&[])
            .map_err(io::Error::other)?;
        Ok(())
    } else {
        let _ = install::remove(&daemon_path()?);
        let _ = install::remove(&kernel_path()?);
        let _ = install::remove(&state.join("mihomo.exe"));
        let _ = install::remove(&state.join("owner"));
        let _ = install::remove(&state.join("active.yaml"));
        Ok(())
    }
}

fn create_pipe(owner_sid: &str, first: bool) -> io::Result<NamedPipeServer> {
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{owner_sid})");
    let wide_sddl = wide(sddl);
    let mut sd = null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let mut opts = ServerOptions::new();
        opts.first_pipe_instance(first).reject_remote_clients(true);
        let res = opts.create_with_security_attributes_raw(PIPE, (&mut attrs as *mut SECURITY_ATTRIBUTES).cast());
        LocalFree(sd);
        res
    }
}

async fn run_server(mut shutdown: watch::Receiver<bool>) -> io::Result<()> {
    let state = state_dir()?;
    let owner_sid = fs::read_to_string(state.join("owner"))?.trim().to_owned();
    if !is_valid_sid(&owner_sid) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let runtime = Arc::new(Mutex::new(Runtime::new()?));
    let slots = Arc::new(Semaphore::new(32));
    let mut server = create_pipe(&owner_sid, true)?;

    diag_info!("helper", "Windows helper service listening on {PIPE}");
    let result = loop {
        tokio::select! {
            _ = shutdown.changed() => break Ok(()),
            connected = server.connect() => {
                if let Err(e) = connected {
                    diag_error!("helper", "pipe connect failed: {e}");
                    break Err(e);
                }
                let client_pipe = server;
                server = create_pipe(&owner_sid, false)?;
                let mut pid = 0u32;
                let ok = unsafe { GetNamedPipeClientProcessId(client_pipe.as_raw_handle(), &mut pid) } != 0;
                if !ok || pid == 0 {
                    continue;
                }
                let Ok(created) = process_creation_time(pid) else {
                    continue;
                };
                runtime::serve_connection(
                    Box::pin(client_pipe),
                    Peer { pid, created },
                    runtime.clone(),
                    slots.clone(),
                );
            }
        }
    };

    let _ = runtime.lock().await.stop();
    result
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_args: Vec<OsString>) {
    let (tx, rx) = watch::channel(false);
    let stop_tx = tx.clone();
    let status_handle = match service_control_handler::register(SERVICE_NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop_tx.send(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) {
        Ok(h) => h,
        Err(_) => return,
    };

    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    });

    let exit_code = match tokio::runtime::Runtime::new() {
        Ok(rt) => match rt.block_on(run_server(rx)) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Err(_) => 1,
    };

    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(exit_code),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    });
}

pub fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("install") => {
            let sid = args.next();
            let geo = args.next().map(PathBuf::from);
            manage(true, sid, geo)
        }
        Some("uninstall") => manage(false, args.next(), None),
        Some("serve") => service_dispatcher::start(SERVICE_NAME, ffi_service_main)
            .map_err(io::Error::other),
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}
