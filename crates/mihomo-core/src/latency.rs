use hickory_proto::{
    op::{Message, MessageType, Query},
    rr::{Name, RData, RecordType},
};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    process::Command,
    str::FromStr,
    time::{Duration, Instant},
};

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
            let cmd=Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$physical = @(Get-NetAdapter -Physical | Where-Object Status -eq Up | Select-Object -ExpandProperty ifIndex); Get-NetRoute -AddressFamily IPv4 -DestinationPrefix 0.0.0.0/0 | Where-Object { $physical -contains $_.ifIndex } | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1 -ExpandProperty ifIndex"]).output()?;
            let index = String::from_utf8_lossy(&cmd.stdout)
                .trim()
                .parse()
                .map_err(|_| io::ErrorKind::NetworkUnreachable)?;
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
        let ip = self.resolve(host, deadline)?;
        if ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if matches!(protocol, "hysteria2" | "hy2" | "tuic") {
            let socket: UdpSocket = self.socket(Type::DGRAM, Protocol::UDP)?.into();
            socket.connect(SocketAddrV4::new(ip, port))?;
            return crate::quic_probe::rtt(socket, deadline);
        }
        let sock = self.socket(Type::STREAM, Protocol::TCP)?;
        let start = Instant::now();
        sock.connect_timeout(
            &SocketAddrV4::new(ip, port).into(),
            deadline.saturating_duration_since(start),
        )?;
        Ok(start.elapsed())
    }
}
