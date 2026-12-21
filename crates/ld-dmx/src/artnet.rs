//! Art-Net ArtDmx output over UDP (port 6454).
//!
//! Only the ArtDmx packet is implemented: it is the only Art-Net packet a
//! DMX sender needs. Encoding is kept separate from I/O so the byte layout
//! can be tested without a network.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

use ld_core::{DmxOutput, OutputError, Universe, UNIVERSE_SIZE};

/// Standard Art-Net UDP port.
pub const ARTNET_PORT: u16 = 6454;
/// Total length of an ArtDmx packet carrying a full 512-slot universe.
pub const ARTDMX_LEN: usize = 18 + UNIVERSE_SIZE;

const ART_NET_ID: &[u8; 8] = b"Art-Net\0";
const OP_OUTPUT_DMX: u16 = 0x5000;
const PROTOCOL_VERSION: u16 = 14;
/// Art-Net port addresses are 15 bits wide.
const PORT_ADDRESS_MASK: u16 = 0x7FFF;

/// Encode an ArtDmx packet (530 bytes for a full universe).
///
/// Layout: ID "Art-Net\0" (8), OpCode 0x5000 little-endian (2), ProtVer 14
/// big-endian (2), Sequence (1), Physical (1), SubUni (1, low byte of the
/// port address), Net (1, bits 8-14 of the port address), Length 512
/// big-endian (2), then the 512 slot values.
pub fn encode_artdmx(
    sequence: u8,
    physical: u8,
    port_address: u16,
    data: &[u8; UNIVERSE_SIZE],
) -> Vec<u8> {
    let mut packet = [0u8; ARTDMX_LEN];
    encode_artdmx_into(&mut packet, sequence, physical, port_address, data);
    packet.to_vec()
}

/// Allocation-free variant of [`encode_artdmx`] used on the output thread.
pub fn encode_artdmx_into(
    out: &mut [u8; ARTDMX_LEN],
    sequence: u8,
    physical: u8,
    port_address: u16,
    data: &[u8; UNIVERSE_SIZE],
) {
    let port_address = port_address & PORT_ADDRESS_MASK;
    out[0..8].copy_from_slice(ART_NET_ID);
    out[8..10].copy_from_slice(&OP_OUTPUT_DMX.to_le_bytes());
    out[10..12].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    out[12] = sequence;
    out[13] = physical;
    out[14] = (port_address & 0xFF) as u8; // SubUni
    out[15] = (port_address >> 8) as u8; // Net
    out[16..18].copy_from_slice(&(UNIVERSE_SIZE as u16).to_be_bytes());
    out[18..].copy_from_slice(data);
}

/// Send one datagram without blocking. A full socket buffer drops the frame
/// (the next frame supersedes it anyway) instead of stalling the DMX thread.
pub(crate) fn send_nonblocking(
    socket: &UdpSocket,
    packet: &[u8],
    target: SocketAddr,
) -> Result<(), OutputError> {
    match socket.send_to(packet, target) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Next ArtDmx sequence number. Cycles through 1..=255; 0 is skipped because
/// it means "sequencing disabled" in Art-Net.
pub fn next_sequence(current: u8) -> u8 {
    if current == 255 {
        1
    } else {
        current.max(1) + 1
    }
}

/// Art-Net DMX output to one unicast or broadcast IPv4 target.
#[derive(Debug)]
pub struct ArtNetOutput {
    socket: UdpSocket,
    target: SocketAddr,
    port_address: u16,
    /// Sequence number that the next packet will carry.
    sequence: u8,
    /// Reused packet buffer so `send` does not allocate.
    buf: Box<[u8; ARTDMX_LEN]>,
}

impl ArtNetOutput {
    /// Create an output sending to `target_ip:6454`. Use `255.255.255.255`
    /// for limited broadcast; broadcast is enabled automatically for that
    /// address. For a subnet broadcast address call `set_broadcast(true)`.
    pub fn new(target_ip: &str, port_address: u16) -> Result<Self, OutputError> {
        let ip: Ipv4Addr = target_ip.trim().parse().map_err(|e| {
            OutputError::Other(format!("invalid Art-Net target '{target_ip}': {e}"))
        })?;
        Self::with_target(SocketAddr::new(IpAddr::V4(ip), ARTNET_PORT), port_address)
    }

    fn with_target(target: SocketAddr, port_address: u16) -> Result<Self, OutputError> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_nonblocking(true)?;
        if target.ip() == IpAddr::V4(Ipv4Addr::BROADCAST) {
            socket.set_broadcast(true)?;
        }
        Ok(Self {
            socket,
            target,
            port_address: port_address & PORT_ADDRESS_MASK,
            sequence: 1,
            buf: Box::new([0u8; ARTDMX_LEN]),
        })
    }

    /// Enable or disable sending to broadcast addresses (SO_BROADCAST).
    pub fn set_broadcast(&mut self, enabled: bool) -> Result<(), OutputError> {
        self.socket.set_broadcast(enabled)?;
        Ok(())
    }

    pub fn port_address(&self) -> u16 {
        self.port_address
    }

    pub fn target(&self) -> SocketAddr {
        self.target
    }
}

impl DmxOutput for ArtNetOutput {
    fn name(&self) -> String {
        format!(
            "Art-Net {} universe {}",
            self.target.ip(),
            self.port_address
        )
    }

    fn send(&mut self, data: &Universe) -> Result<(), OutputError> {
        encode_artdmx_into(&mut self.buf, self.sequence, 0, self.port_address, data);
        self.sequence = next_sequence(self.sequence);
        send_nonblocking(&self.socket, &self.buf[..], self.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ramp() -> [u8; UNIVERSE_SIZE] {
        let mut d = [0u8; UNIVERSE_SIZE];
        for (i, v) in d.iter_mut().enumerate() {
            *v = (i % 256) as u8;
        }
        d
    }

    #[test]
    fn header_bytes_are_exact() {
        let p = encode_artdmx(7, 3, 0x0000, &[0u8; UNIVERSE_SIZE]);
        assert_eq!(&p[0..8], b"Art-Net\0");
        assert_eq!(&p[8..10], &[0x00, 0x50], "OpCode 0x5000 little-endian");
        assert_eq!(&p[10..12], &[0x00, 0x0e], "ProtVer 14 big-endian");
        assert_eq!(p[12], 7, "sequence");
        assert_eq!(p[13], 3, "physical");
        assert_eq!(p[14], 0, "SubUni");
        assert_eq!(p[15], 0, "Net");
        assert_eq!(&p[16..18], &[0x02, 0x00], "length 512 big-endian");
    }

    #[test]
    fn packet_length_and_payload() {
        let data = ramp();
        let p = encode_artdmx(1, 0, 5, &data);
        assert_eq!(p.len(), ARTDMX_LEN);
        assert_eq!(ARTDMX_LEN, 530);
        assert_eq!(&p[18..], &data[..]);
    }

    #[test]
    fn port_address_splits_into_net_and_subuni() {
        // 0x1234: Net = bits 8-14 = 0x12, SubUni = low byte = 0x34.
        let p = encode_artdmx(1, 0, 0x1234, &[0u8; UNIVERSE_SIZE]);
        assert_eq!(p[14], 0x34);
        assert_eq!(p[15], 0x12);
    }

    #[test]
    fn port_address_is_masked_to_15_bits() {
        let p = encode_artdmx(1, 0, 0xFFFF, &[0u8; UNIVERSE_SIZE]);
        assert_eq!(p[14], 0xFF);
        assert_eq!(p[15], 0x7F);
    }

    #[test]
    fn sequence_skips_zero_and_wraps() {
        assert_eq!(next_sequence(1), 2);
        assert_eq!(next_sequence(254), 255);
        assert_eq!(next_sequence(255), 1);
        assert_eq!(
            next_sequence(0),
            2,
            "0 is never produced as a real sequence"
        );
        let mut s = 1u8;
        for _ in 0..1000 {
            s = next_sequence(s);
            assert_ne!(s, 0);
        }
    }

    #[test]
    fn into_variant_matches_vec_encoder() {
        let data = ramp();
        let mut buf = [0xEEu8; ARTDMX_LEN];
        encode_artdmx_into(&mut buf, 9, 1, 0x0102, &data);
        assert_eq!(&buf[..], &encode_artdmx(9, 1, 0x0102, &data)[..]);
    }

    #[test]
    fn full_byte_exact_packet() {
        let mut data = [0u8; UNIVERSE_SIZE];
        data[0] = 0xFF;
        data[511] = 0x80;
        let p = encode_artdmx(0x2A, 0x01, 0x0213, &data);
        let mut expected = vec![
            b'A', b'r', b't', b'-', b'N', b'e', b't', 0, 0x00, 0x50, 0x00, 14, 0x2A, 0x01, 0x13,
            0x02, 0x02, 0x00,
        ];
        expected.extend_from_slice(&data);
        assert_eq!(p, expected);
    }

    #[test]
    fn new_rejects_bad_address() {
        assert!(ArtNetOutput::new("", 0).is_err());
        assert!(ArtNetOutput::new("::1", 0).is_err(), "IPv6 not supported");
        assert!(ArtNetOutput::new("not an ip", 0).is_err());
        assert!(ArtNetOutput::new("256.0.0.1", 0).is_err());
    }

    #[test]
    fn broadcast_target_enables_broadcast() {
        let out = ArtNetOutput::new("255.255.255.255", 0).expect("bind");
        assert!(out.socket.broadcast().expect("query"));
        assert_eq!(out.target().port(), ARTNET_PORT);
    }

    #[test]
    fn sends_over_localhost_with_sequence_wrap() {
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut out =
            ArtNetOutput::with_target(receiver.local_addr().expect("addr"), 9).expect("output");
        out.sequence = 255;

        let data = ramp();
        out.send(&data).expect("send 1");
        out.send(&data).expect("send 2");

        let mut buf = [0u8; 1024];
        let (n, _) = receiver.recv_from(&mut buf).expect("recv 1");
        assert_eq!(n, ARTDMX_LEN);
        assert_eq!(buf[12], 255);
        assert_eq!(buf[14], 9);
        assert_eq!(&buf[18..n], &data[..]);

        let (n, _) = receiver.recv_from(&mut buf).expect("recv 2");
        assert_eq!(n, ARTDMX_LEN);
        assert_eq!(buf[12], 1, "sequence wraps past 255 to 1");
    }

    #[test]
    fn name_mentions_target_and_universe() {
        let out = ArtNetOutput::new("127.0.0.1", 4).expect("output");
        assert_eq!(out.name(), "Art-Net 127.0.0.1 universe 4");
    }
}
