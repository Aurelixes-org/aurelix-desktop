use crate::doh;
use hickory_proto::op::Message;
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket},
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use std::process::Command;

pub struct DirectNodeLatencyProber {
    #[cfg(target_os = "linux")]
    device: String,
    #[cfg(windows)]
    index: std::num::NonZeroU32,
}
impl DirectNodeLatencyProber {
    pub fn discover() -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            let cmd = Command::new("ip")
                .args(["-j", "-4", "route", "show", "table", "main", "default"])
                .output()?;
            if !cmd.status.success() {
                return Err(io::ErrorKind::NetworkUnreachable.into());
            }
            let routes: Vec<serde_json::Value> = serde_json::from_slice(&cmd.stdout)?;
            let device = routes
                .iter()
                .filter(|r| {
                    r["dev"].as_str().is_some_and(|d| {
                        !d.contains('/')
                            && std::path::Path::new("/sys/class/net")
                                .join(d)
                                .join("device")
                                .exists()
                    })
                })
                .min_by_key(|r| r["metric"].as_u64().unwrap_or(0))
                .and_then(|r| r["dev"].as_str())
                .ok_or(io::ErrorKind::NetworkUnreachable)?
                .to_owned();
            Ok(Self { device })
        }
        #[cfg(windows)]
        {
            let index = discover_windows_physical_interface()?;
            Ok(Self { index })
        }
    }
    fn socket(&self, kind: Type, protocol: Protocol) -> io::Result<Socket> {
        let sock = Socket::new(Domain::IPV4, kind, Some(protocol))?;
        #[cfg(target_os = "linux")]
        sock.bind_device(Some(self.device.as_bytes()))?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            use windows_sys::Win32::Networking::WinSock::{
                setsockopt, WSAGetLastError, IPPROTO_IP, IP_UNICAST_IF, SOCKET_ERROR,
            };
            let value = self.index.get().to_be_bytes();
            let rc = unsafe {
                setsockopt(
                    sock.as_raw_socket() as _,
                    IPPROTO_IP,
                    IP_UNICAST_IF,
                    value.as_ptr(),
                    4,
                )
            };
            if rc == SOCKET_ERROR {
                return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
            }
        }
        Ok(sock)
    }
    fn resolve_udp(&self, host: &str, deadline: Instant) -> Option<Ipv4Addr> {
        let (name, msg, data) = doh::build_a_query(host, rand::random()).ok()?;
        for server in [Ipv4Addr::new(223, 5, 5, 5), Ipv4Addr::new(119, 29, 29, 29)] {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let Ok(sock) = self.socket(Type::DGRAM, Protocol::UDP) else {
                continue;
            };
            let sock: UdpSocket = sock.into();
            if let Err(err) = sock.connect(SocketAddrV4::new(server, 53)) {
                if err.kind() == io::ErrorKind::PermissionDenied {
                    break;
                }
                continue;
            }
            let _ = sock.set_read_timeout(Some(remaining.min(Duration::from_millis(650))));
            if let Err(err) = sock.send(&data) {
                if err.kind() == io::ErrorKind::PermissionDenied {
                    break;
                }
                continue;
            }
            let mut buf = [0u8; 4096];
            let Ok(n) = sock.recv(&mut buf) else {
                continue;
            };
            let Ok(reply) = Message::from_vec(&buf[..n]) else {
                continue;
            };
            if let Some(ip) = doh::extract_a_record(&msg, &reply, &name) {
                return Some(ip);
            }
        }
        None
    }
    fn resolve_doh(&self, host: &str, deadline: Instant) -> Option<Ipv4Addr> {
        for server in doh::DOH_SERVERS {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let budget = remaining.min(Duration::from_millis(1200));
            let Ok(sock) = self.socket(Type::STREAM, Protocol::TCP) else {
                continue;
            };
            if let Err(err) = sock.connect_timeout(&SocketAddrV4::new(server, 443).into(), budget) {
                aurelix_shared::diag_warn!("probe", "DoH connect to {server}:443 failed: {err}");
                continue;
            }
            let stream: TcpStream = sock.into();
            let io_timeout = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(1200));
            if io_timeout.is_zero() {
                break;
            }
            let _ = stream.set_read_timeout(Some(io_timeout));
            let _ = stream.set_write_timeout(Some(io_timeout));
            match doh::query_a_over_stream(stream, server, host) {
                Ok(ip) => return Some(ip),
                Err(err) => {
                    aurelix_shared::diag_warn!("probe", "DoH query via {server}:443 failed: {err}");
                }
            }
        }
        None
    }
    fn resolve(&self, host: &str, deadline: Instant, prefer_doh: bool) -> io::Result<Ipv4Addr> {
        if let Ok(addr) = host.parse() {
            return Ok(addr);
        }
        if let Some(cached) = doh::cache_get(host) {
            return Ok(cached);
        }
        if !prefer_doh {
            if let Some(ip) = self.resolve_udp(host, deadline) {
                doh::cache_put(host, ip);
                return Ok(ip);
            }
        }
        if let Some(ip) = self.resolve_doh(host, deadline) {
            doh::cache_put(host, ip);
            return Ok(ip);
        }
        Err(io::ErrorKind::HostUnreachable.into())
    }
    fn tcp_probe_ip(&self, ip: Ipv4Addr, port: u16, deadline: Instant) -> io::Result<Duration> {
        let sock = self.socket(Type::STREAM, Protocol::TCP)?;
        let start = Instant::now();
        let timeout = deadline
            .checked_duration_since(start)
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        sock.connect_timeout(&SocketAddrV4::new(ip, port).into(), timeout)
            .map_err(|e| io::Error::new(e.kind(), format!("TCP probe failed: {e}")))?;
        Ok(start.elapsed())
    }
    pub fn tcp_rtt(&self, host: &str, port: u16) -> io::Result<Duration> {
        self.probe(host, port, "tcp")
    }
    pub fn probe(&self, host: &str, port: u16, protocol: &str) -> io::Result<Duration> {
        self.probe_with_options(host, port, protocol, false)
    }
    pub fn probe_with_options(
        &self,
        host: &str,
        port: u16,
        protocol: &str,
        prefer_doh: bool,
    ) -> io::Result<Duration> {
        let dns_deadline = Instant::now() + Duration::from_secs(2);
        let ip = self.resolve(host, dns_deadline, prefer_doh).map_err(|e| {
            io::Error::new(e.kind(), format!("direct DNS resolve failed: {e}"))
        })?;
        if doh::is_fake_ip(ip) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("resolved fake-ip {ip}"),
            ));
        }
        let probe_deadline = Instant::now() + Duration::from_secs(3);
        if matches!(protocol, "hysteria2" | "hy2" | "tuic") {
            let quic_result = self
                .socket(Type::DGRAM, Protocol::UDP)
                .and_then(|sock| {
                    let socket: UdpSocket = sock.into();
                    socket.connect(SocketAddrV4::new(ip, port))?;
                    crate::quic_probe::rtt(socket, probe_deadline)
                });
            if let Ok(rtt) = quic_result {
                return Ok(rtt);
            }
            // Graceful fallback if a QUIC server drops Version Negotiation datagrams.
            let fallback_deadline = Instant::now() + Duration::from_secs(2);
            return self.tcp_probe_ip(ip, port, fallback_deadline).map_err(|_| {
                let err = quic_result.unwrap_err();
                io::Error::new(err.kind(), format!("QUIC probe failed: {err}"))
            });
        }
        self.tcp_probe_ip(ip, port, probe_deadline)
    }
}

#[cfg(windows)]
fn discover_windows_physical_interface() -> io::Result<std::num::NonZeroU32> {
    use crate::windows_interface::{
        select_best_windows_interface, utf16_cstr, WindowsDefaultRoute, WindowsInterfaceCandidate,
    };
    use std::ptr;
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetIfTable2, GetIpForwardTable2, GetIpInterfaceEntry,
            InitializeIpInterfaceEntry, MIB_IF_ROW2, MIB_IF_TABLE2, MIB_IPFORWARD_ROW2,
            MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW,
        },
        Ndis::IfOperStatusUp,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;

    struct MibTableGuard<T>(*mut T);
    impl<T> Drop for MibTableGuard<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { FreeMibTable(self.0.cast()) };
            }
        }
    }

    let mut if_table_ptr: *mut MIB_IF_TABLE2 = ptr::null_mut();
    let status = unsafe { GetIfTable2(&mut if_table_ptr) };
    if status != 0 || if_table_ptr.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _if_guard = MibTableGuard(if_table_ptr);

    let if_count = unsafe { (*if_table_ptr).NumEntries as usize };
    let if_rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*if_table_ptr).Table).cast::<MIB_IF_ROW2>(),
            if_count,
        )
    };
    let interfaces: Vec<WindowsInterfaceCandidate> = if_rows
        .iter()
        .map(|row| WindowsInterfaceCandidate {
            index: row.InterfaceIndex,
            oper_up: row.OperStatus == IfOperStatusUp,
            if_type: row.Type,
            flags: row.InterfaceAndOperStatusFlags._bitfield,
            alias: utf16_cstr(&row.Alias),
            description: utf16_cstr(&row.Description),
        })
        .collect();

    let mut route_table_ptr: *mut MIB_IPFORWARD_TABLE2 = ptr::null_mut();
    let status = unsafe { GetIpForwardTable2(AF_INET, &mut route_table_ptr) };
    if status != 0 || route_table_ptr.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _route_guard = MibTableGuard(route_table_ptr);

    let route_count = unsafe { (*route_table_ptr).NumEntries as usize };
    let route_rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*route_table_ptr).Table).cast::<MIB_IPFORWARD_ROW2>(),
            route_count,
        )
    };

    let mut default_routes = Vec::new();
    for route in route_rows {
        if route.DestinationPrefix.PrefixLength != 0 {
            continue;
        }
        let dest_addr = unsafe { route.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr };
        if dest_addr != 0 {
            continue;
        }

        let mut iface_row = MIB_IPINTERFACE_ROW::default();
        unsafe { InitializeIpInterfaceEntry(&mut iface_row) };
        iface_row.Family = AF_INET;
        iface_row.InterfaceLuid = route.InterfaceLuid;
        let iface_metric = if unsafe { GetIpInterfaceEntry(&mut iface_row) } == 0 {
            iface_row.Metric
        } else {
            0
        };
        default_routes.push(WindowsDefaultRoute {
            interface_index: route.InterfaceIndex,
            total_metric: route.Metric.saturating_add(iface_metric),
        });
    }

    match select_best_windows_interface(&interfaces, &default_routes) {
        Some(selected) => {
            aurelix_shared::diag_info!(
                "probe",
                "selected Windows physical interface index={} tier={} type={} flags=0x{:02x} metric={}",
                selected.index.get(),
                selected.tier,
                selected.if_type,
                selected.flags,
                selected.total_metric
            );
            Ok(selected.index)
        }
        None => {
            aurelix_shared::diag_warn!(
                "probe",
                "no eligible Windows physical interface found (interfaces={}, default_routes={})",
                interfaces.len(),
                default_routes.len()
            );
            Err(io::ErrorKind::NetworkUnreachable.into())
        }
    }
}
