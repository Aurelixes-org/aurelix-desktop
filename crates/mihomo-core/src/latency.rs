use hickory_proto::{
    op::{Message, MessageType, Query},
    rr::{Name, RData, RecordType},
};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    str::FromStr,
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
    fn resolve(&self, host: &str, deadline: Instant) -> io::Result<Ipv4Addr> {
        if let Ok(addr) = host.parse() {
            return Ok(addr);
        }
        let name = Name::from_str(host).map_err(io::Error::other)?;
        let mut msg = Message::new();
        msg.set_id(rand::random())
            .set_recursion_desired(true)
            .add_query(Query::query(name.clone(), RecordType::A));
        let data = msg.to_vec().map_err(io::Error::other)?;
        for server in [Ipv4Addr::new(223, 5, 5, 5), Ipv4Addr::new(119, 29, 29, 29)] {
            let sock: UdpSocket = self.socket(Type::DGRAM, Protocol::UDP)?.into();
            sock.connect(SocketAddrV4::new(server, 53))?;
            sock.set_read_timeout(Some(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(650)),
            ))?;
            sock.send(&data)?;
            let mut buf = [0u8; 4096];
            let Ok(n) = sock.recv(&mut buf) else { continue };
            let Ok(reply) = Message::from_vec(&buf[..n]) else {
                continue;
            };
            if reply.id() != msg.id()
                || reply.message_type() != MessageType::Response
                || reply.queries() != msg.queries()
            {
                continue;
            }
            let mut target = name.clone();
            for _ in 0..8 {
                let records = reply.answers().iter().filter(|r| r.name() == &target);
                if let Some(ip) = records.clone().find_map(|r| match r.data() {
                    Some(RData::A(a)) => Some(a.0),
                    _ => None,
                }) {
                    return Ok(ip);
                }
                if let Some(next) = records
                    .filter_map(|r| match r.data() {
                        Some(RData::CNAME(c)) => Some(c.0.clone()),
                        _ => None,
                    })
                    .next()
                {
                    target = next
                } else {
                    break;
                }
            }
        }
        Err(io::ErrorKind::HostUnreachable.into())
    }
    pub fn tcp_rtt(&self, host: &str, port: u16) -> io::Result<Duration> {
        self.probe(host, port, "tcp")
    }
    pub fn probe(&self, host: &str, port: u16, protocol: &str) -> io::Result<Duration> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let ip = self.resolve(host, deadline).map_err(|e| {
            io::Error::new(e.kind(), format!("direct DNS resolve failed: {e}"))
        })?;
        if ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("resolved fake-ip {ip}"),
            ));
        }
        if matches!(protocol, "hysteria2" | "hy2" | "tuic") {
            let socket: UdpSocket = self.socket(Type::DGRAM, Protocol::UDP)?.into();
            socket.connect(SocketAddrV4::new(ip, port))?;
            return crate::quic_probe::rtt(socket, deadline).map_err(|e| {
                io::Error::new(e.kind(), format!("QUIC probe failed: {e}"))
            });
        }
        let sock = self.socket(Type::STREAM, Protocol::TCP)?;
        let start = Instant::now();
        sock.connect_timeout(
            &SocketAddrV4::new(ip, port).into(),
            deadline.saturating_duration_since(start),
        )
        .map_err(|e| io::Error::new(e.kind(), format!("TCP probe failed: {e}")))?;
        Ok(start.elapsed())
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
