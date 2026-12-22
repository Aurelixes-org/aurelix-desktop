//! Minimal RFC 8484 DNS-over-HTTPS (DoH) client over an already-bound physical-NIC TCP stream,
//! plus shared DNS A-record extraction and short-TTL caching for direct latency probing.
use hickory_proto::{
    op::{Message, MessageType, Query},
    rr::{Name, RData, RecordType},
};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::{IpAddr as PkiIpAddr, ServerName};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpStream},
    str::FromStr,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const DNS_CACHE_TTL: Duration = Duration::from_secs(60);
const DNS_CACHE_MAX_ENTRIES: usize = 512;
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const MAX_DOH_RESPONSE_BYTES: usize = 64 * 1024;

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub const DOH_SERVERS: [Ipv4Addr; 3] = [
    Ipv4Addr::new(223, 5, 5, 5),
    Ipv4Addr::new(1, 12, 12, 12),
    Ipv4Addr::new(1, 1, 1, 1),
];

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[allow(deprecated)]
fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("valid default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

fn cache() -> &'static Mutex<HashMap<String, (Ipv4Addr, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Ipv4Addr, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn is_fake_ip(ip: Ipv4Addr) -> bool {
    ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19)
}

pub fn cache_get(host: &str) -> Option<Ipv4Addr> {
    let key = host.to_ascii_lowercase();
    let now = Instant::now();
    let mut guard = cache().lock().ok()?;
    if let Some(&(ip, expires_at)) = guard.get(&key) {
        if expires_at > now {
            return Some(ip);
        }
        guard.remove(&key);
    }
    None
}

pub fn cache_put(host: &str, ip: Ipv4Addr) {
    if is_fake_ip(ip) {
        return;
    }
    let key = host.to_ascii_lowercase();
    let now = Instant::now();
    let Ok(mut guard) = cache().lock() else {
        return;
    };
    if guard.len() >= DNS_CACHE_MAX_ENTRIES {
        guard.retain(|_, (_, exp)| *exp > now);
    }
    guard.insert(key, (ip, now + DNS_CACHE_TTL));
}

pub fn build_a_query(host: &str, id: u16) -> io::Result<(Name, Message, Vec<u8>)> {
    let name = Name::from_str(host).map_err(io::Error::other)?;
    let mut msg = Message::new();
    msg.set_id(id)
        .set_recursion_desired(true)
        .add_query(Query::query(name.clone(), RecordType::A));
    let wire = msg.to_vec().map_err(io::Error::other)?;
    Ok((name, msg, wire))
}

pub fn extract_a_record(query: &Message, reply: &Message, initial_name: &Name) -> Option<Ipv4Addr> {
    if reply.id() != query.id()
        || reply.message_type() != MessageType::Response
        || reply.queries() != query.queries()
    {
        return None;
    }
    let mut target = initial_name.clone();
    for _ in 0..8 {
        let records = reply.answers().iter().filter(|r| r.name() == &target);
        if let Some(ip) = records.clone().find_map(|r| match r.data() {
            Some(RData::A(a)) if !is_fake_ip(a.0) => Some(a.0),
            _ => None,
        }) {
            return Some(ip);
        }
        if let Some(next) = records
            .filter_map(|r| match r.data() {
                Some(RData::CNAME(c)) => Some(c.0.clone()),
                _ => None,
            })
            .next()
        {
            target = next;
        } else {
            break;
        }
    }
    None
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub fn query_a_over_stream(
    stream: TcpStream,
    server: Ipv4Addr,
    host: &str,
) -> io::Result<Ipv4Addr> {
    // RFC 8484 recommends ID 0 for DoH queries.
    let (name, query_msg, wire) = build_a_query(host, 0)?;
    let server_name = ServerName::IpAddress(PkiIpAddr::V4(server.into()));
    let conn = ClientConnection::new(tls_config(), server_name).map_err(io::Error::other)?;
    let mut tls = StreamOwned::new(conn, stream);

    let req = format!(
        "POST /dns-query HTTP/1.1\r\n\
         Host: {server}\r\n\
         Content-Type: application/dns-message\r\n\
         Accept: application/dns-message\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        wire.len()
    );
    tls.write_all(req.as_bytes())?;
    tls.write_all(&wire)?;
    tls.flush()?;

    let raw = read_http_response(&mut tls)?;
    let body = parse_http_dns_body(&raw)?;
    let reply = Message::from_vec(&body).map_err(io::Error::other)?;
    extract_a_record(&query_msg, &reply, &name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no A record in DoH response"))
}

fn read_http_response<R: Read>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let mut header_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;

    loop {
        if buf.len() >= MAX_DOH_RESPONSE_BYTES {
            break;
        }
        let max_read = chunk.len().min(MAX_DOH_RESPONSE_BYTES - buf.len());
        match reader.read(&mut chunk[..max_read]) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = find_header_end(&buf) {
                        header_end = Some(pos);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        for line in headers.lines().skip(1) {
                            if let Some((k, v)) = line.split_once(':') {
                                let key = k.trim();
                                let val = v.trim();
                                if key.eq_ignore_ascii_case("content-length") {
                                    content_length = val.parse::<usize>().ok();
                                } else if key.eq_ignore_ascii_case("transfer-encoding")
                                    && val.to_ascii_lowercase().contains("chunked")
                                {
                                    is_chunked = true;
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    let body = &buf[end..];
                    if let Some(expected) = content_length {
                        if body.len() >= expected {
                            break;
                        }
                    } else if is_chunked && decode_chunked(body).is_ok() {
                        break;
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && header_end.is_some() => break,
            Err(e) => return Err(e),
        }
    }
    Ok(buf)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn parse_http_dns_body(raw: &[u8]) -> io::Result<Vec<u8>> {
    let header_end = find_header_end(raw)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed HTTP response"))?;
    let head = std::str::from_utf8(&raw[..header_end - 4])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF8 HTTP headers"))?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing HTTP status line"))?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP status line"))?;
    if status_code != 200 {
        return Err(io::Error::other(format!("DoH HTTP status {status_code}")));
    }

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse::<usize>().ok();
            } else if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
    }

    let body = &raw[header_end..];
    if is_chunked {
        decode_chunked(body)
    } else if let Some(len) = content_length {
        if body.len() < len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated DoH HTTP body",
            ));
        }
        Ok(body[..len].to_vec())
    } else {
        Ok(body.to_vec())
    }
}

fn decode_chunked(mut data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(crlf) = data.windows(2).position(|w| w == b"\r\n") else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete chunk header",
            ));
        };
        let size_str = std::str::from_utf8(&data[..crlf])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid chunk size"))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid hex chunk size"))?;
        data = &data[crlf + 2..];
        if size == 0 {
            if data.starts_with(b"\r\n") {
                return Ok(out);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "missing chunked terminator",
            ));
        }
        if data.len() < size + 2 || &data[size..size + 2] != b"\r\n" {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete chunk payload",
            ));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_proto::rr::Record;
    use hickory_proto::rr::rdata::A;

    #[test]
    fn parses_content_length_and_chunked_doh_responses() {
        let (name, query, _) = build_a_query("node.example.com", 0).unwrap();
        let mut reply = Message::new();
        reply
            .set_id(0)
            .set_message_type(MessageType::Response)
            .add_query(Query::query(name.clone(), RecordType::A))
            .add_answer(Record::from_rdata(
                name.clone(),
                60,
                RData::A(A(Ipv4Addr::new(1, 2, 3, 4))),
            ));
        let wire = reply.to_vec().unwrap();

        let mut plain = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\nContent-Length: {}\r\n\r\n",
            wire.len()
        )
        .into_bytes();
        plain.extend_from_slice(&wire);
        let body = parse_http_dns_body(&plain).unwrap();
        let parsed = Message::from_vec(&body).unwrap();
        assert_eq!(
            extract_a_record(&query, &parsed, &name),
            Some(Ipv4Addr::new(1, 2, 3, 4))
        );

        let split = wire.len() / 2;
        let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        chunked.extend_from_slice(format!("{:x}\r\n", split).as_bytes());
        chunked.extend_from_slice(&wire[..split]);
        chunked.extend_from_slice(b"\r\n");
        chunked.extend_from_slice(format!("{:x}\r\n", wire.len() - split).as_bytes());
        chunked.extend_from_slice(&wire[split..]);
        chunked.extend_from_slice(b"\r\n0\r\n\r\n");
        let chunked_body = parse_http_dns_body(&chunked).unwrap();
        assert_eq!(chunked_body, wire);
    }

    #[test]
    fn rejects_fake_ip_in_answers_and_cache() {
        let (name, query, _) = build_a_query("fake.example.com", 0).unwrap();
        let mut reply = Message::new();
        reply
            .set_id(0)
            .set_message_type(MessageType::Response)
            .add_query(Query::query(name.clone(), RecordType::A))
            .add_answer(Record::from_rdata(
                name.clone(),
                60,
                RData::A(A(Ipv4Addr::new(198, 18, 0, 5))),
            ));
        assert_eq!(extract_a_record(&query, &reply, &name), None);

        cache_put("fake.example.com", Ipv4Addr::new(198, 18, 0, 5));
        assert_eq!(cache_get("fake.example.com"), None);

        cache_put("real.example.com", Ipv4Addr::new(8, 8, 4, 4));
        assert_eq!(cache_get("REAL.example.com"), Some(Ipv4Addr::new(8, 8, 4, 4)));
    }

    #[test]
    fn rejects_non_200_doh_status() {
        let raw = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
        assert!(parse_http_dns_body(raw).is_err());
    }

    #[test]
    fn read_http_response_handles_unexpected_eof_after_body() {
        struct EofAfterData<'a>(&'a [u8], bool);
        impl Read for EofAfterData<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.1 {
                    self.1 = true;
                    let n = self.0.len().min(buf.len());
                    buf[..n].copy_from_slice(&self.0[..n]);
                    Ok(n)
                } else {
                    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no close_notify"))
                }
            }
        }
        let mut reader = EofAfterData(b"HTTP/1.1 200 OK\r\n\r\nabcd", false);
        let raw = read_http_response(&mut reader).unwrap();
        assert_eq!(parse_http_dns_body(&raw).unwrap(), b"abcd");
    }
}
