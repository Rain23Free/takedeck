//! Remote-controlled cameras (PTZ = pan, tilt, zoom) over the network with the
//! common VISCA-over-IP protocol (UDP, normally port 52381).

use std::net::UdpSocket;
use std::sync::atomic::{AtomicU32, Ordering};

static SEQ: AtomicU32 = AtomicU32::new(1);

/// Direction of a pan/tilt move: -1, 0, +1 each.
pub fn drive(addr: &str, pan: i8, tilt: i8, speed: u8) -> Result<(), String> {
    let x = match pan {
        -1 => 0x01,
        1 => 0x02,
        _ => 0x03,
    };
    let y = match tilt {
        1 => 0x01,
        -1 => 0x02,
        _ => 0x03,
    };
    let s = speed.clamp(1, 0x14);
    send(addr, &[0x81, 0x01, 0x06, 0x01, s, s.min(0x12), x, y, 0xFF])
}

/// Zoom: +1 closer, -1 wider, 0 stop.
pub fn zoom(addr: &str, dir: i8) -> Result<(), String> {
    let v = match dir {
        1 => 0x24,
        -1 => 0x34,
        _ => 0x00,
    };
    send(addr, &[0x81, 0x01, 0x04, 0x07, v, 0xFF])
}

pub fn home(addr: &str) -> Result<(), String> {
    send(addr, &[0x81, 0x01, 0x06, 0x04, 0xFF])
}

/// Go to a stored position (0-based).
pub fn recall(addr: &str, n: u8) -> Result<(), String> {
    send(addr, &[0x81, 0x01, 0x04, 0x3F, 0x02, n, 0xFF])
}

/// Store the current position.
pub fn store(addr: &str, n: u8) -> Result<(), String> {
    send(addr, &[0x81, 0x01, 0x04, 0x3F, 0x01, n, 0xFF])
}

/// The message as it goes over the network (header + command).
pub fn packet(payload: &[u8], seq: u32) -> Vec<u8> {
    let mut p = vec![0x01, 0x00];
    p.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

fn send(addr: &str, payload: &[u8]) -> Result<(), String> {
    let a = addr.trim();
    if a.is_empty() {
        return Err("Keine Kamera-Adresse eingetragen".into());
    }
    let target = if a.contains(':') { a.to_string() } else { format!("{a}:52381") };
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    let pkt = packet(payload, SEQ.fetch_add(1, Ordering::Relaxed));
    sock.send_to(&pkt, &target).map(|_| ()).map_err(|e| format!("Kamera nicht erreichbar: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_layout() {
        let p = packet(&[0x81, 0x01, 0x06, 0x04, 0xFF], 7);
        assert_eq!(p, vec![0x01, 0x00, 0x00, 0x05, 0, 0, 0, 7, 0x81, 0x01, 0x06, 0x04, 0xFF]);
    }

    #[test]
    fn sends_over_udp() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = rx.local_addr().unwrap().port();
        recall(&format!("127.0.0.1:{port}"), 2).unwrap();
        let mut buf = [0u8; 64];
        let (n, _) = rx.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[8..n], &[0x81, 0x01, 0x04, 0x3F, 0x02, 0x02, 0xFF]);
    }
}
