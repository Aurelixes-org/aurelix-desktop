//! QUIC version negotiation (RFC 9000 sections 6.3 and 17.2.1).
use std::{
    io,
    net::UdpSocket,
    time::{Duration, Instant},
};

const RESERVED_VERSION: [u8; 4] = [0x1a, 0x2a, 0x3a, 0x4a];

fn packet(destination: [u8; 8], source: [u8; 8]) -> [u8; 1200] {
    let mut packet = [0; 1200];
    packet[0] = 0xc0;
    packet[1..5].copy_from_slice(&RESERVED_VERSION);
    packet[5] = 8;
    packet[6..14].copy_from_slice(&destination);
    packet[14] = 8;
    packet[15..23].copy_from_slice(&source);
    packet
}
fn matches(response: &[u8], destination: &[u8; 8], source: &[u8; 8]) -> bool {
    response.len() >= 27
        && response[0] & 0x80 != 0
        && response[1..5] == [0; 4]
        && response[5] == 8
        && response[6..14] == *source
        && response[14] == 8
        && response[15..23] == *destination
        && (response.len() - 23).is_multiple_of(4)
        && response[23..]
            .chunks_exact(4)
            .all(|v| v != RESERVED_VERSION && v != [0; 4])
}
pub fn rtt(socket: UdpSocket, deadline: Instant) -> io::Result<Duration> {
    let destination = rand::random();
    let source = rand::random();
    let start = Instant::now();
    socket.send(&packet(destination, source))?;
    let mut response = [0; 2048];
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        socket.set_read_timeout(Some(remaining))?;
        let n = socket.recv(&mut response)?;
        if matches(&response[..n], &destination, &source) {
            return Ok(start.elapsed());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waits_for_matching_ids() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.connect(server.local_addr().unwrap()).unwrap();
        let worker = std::thread::spawn(move || {
            let mut data = [0; 1200];
            let (n, addr) = server.recv_from(&mut data).unwrap();
            assert_eq!(n, 1200);
            let mut reply = vec![0xc0, 0, 0, 0, 0, 8];
            reply.extend_from_slice(&data[15..23]);
            reply.push(8);
            reply.extend_from_slice(&data[6..14]);
            reply.extend_from_slice(&1u32.to_be_bytes());
            let mut unrelated = reply.clone();
            unrelated[6] ^= 1;
            server.send_to(&unrelated, addr).unwrap();
            server.send_to(&reply, addr).unwrap();
        });
        rtt(client, Instant::now() + Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
    }
}
