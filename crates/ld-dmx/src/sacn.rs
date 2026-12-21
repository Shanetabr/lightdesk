//! sACN (ANSI E1.31) DMX output over UDP (port 5568).
//!
//! Sends one E1.31 data packet per frame to the universe's multicast group
//! `239.255.hi.lo`, or to a unicast IPv4 target when one is given.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

use ld_core::{new_id, DmxOutput, OutputError, Universe, UNIVERSE_SIZE};

/// Standard sACN UDP port.
pub const SACN_PORT: u16 = 5568;
/// Length of an E1.31 data packet carrying a full 512-slot universe.
pub const E131_PACKET_LEN: usize = 638;
/// Default per-source priority (E1.31 range is 0..=200).
pub const DEFAULT_PRIORITY: u8 = 100;
/// Source name advertised in every packet.
pub const SOURCE_NAME: &str = "LightDesk";

/// Framing-layer option bit: the source is terminating this stream.
pub const OPTION_STREAM_TERMINATED: u8 = 0x40;
const ACN_PACKET_ID: &[u8; 12] = b"ASC-E1.17\0\0\0";
const SOURCE_NAME_LEN: usize = 64;
/// Valid E1.31 universe numbers.
pub const MIN_UNIVERSE: u16 = 1;
pub const MAX_UNIVERSE: u16 = 63999;

/// Multicast group for a universe: `239.255.hi.lo`.
pub fn multicast_addr(universe: u16) -> Ipv4Addr {
    let [hi, lo] = universe.to_be_bytes();
    Ipv4Addr::new(239, 255, hi, lo)
}

/// Flags (high nibble 0x7) and length field for a PDU that is `pdu_len`
/// bytes long, counted from the start of that field.
fn flags_length(pdu_len: usize) -> [u8; 2] {
    (0x7000u16 | (pdu_len as u16 & 0x0FFF)).to_be_bytes()
}

/// 64-byte source name field. Names are cut to 63 bytes on a character
/// boundary so the field always ends in a null byte.
fn source_name_field(name: &str) -> [u8; SOURCE_NAME_LEN] {
    let mut field = [0u8; SOURCE_NAME_LEN];
    let mut len = 0;
    for ch in name.chars() {
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf).as_bytes();
        if len + encoded.len() > SOURCE_NAME_LEN - 1 {
            break;
        }
        field[len..len + encoded.len()].copy_from_slice(encoded);
        len += encoded.len();
    }
    field
}

/// Encode an E1.31 data packet (638 bytes for a full universe).
///
/// Root layer (38 bytes): preamble 0x0010, postamble 0, ACN packet
/// identifier, flags+length, vector 0x00000004, CID.
/// Framing layer (77 bytes): flags+length, vector 0x00000002, source name,
/// priority, sync address 0, sequence, options 0, universe.
/// DMP layer (523 bytes): flags+length, vector 0x02, address type 0xa1,
/// first property address 0, increment 1, property count 513, start code 0,
/// then 512 slot values.
pub fn encode_e131(
    cid: [u8; 16],
    source_name: &str,
    universe: u16,
    sequence: u8,
    priority: u8,
    data: &Universe,
) -> Vec<u8> {
    let mut p = [0u8; E131_PACKET_LEN];
    encode_e131_into(
        &mut p,
        cid,
        source_name,
        universe,
        sequence,
        priority,
        0,
        data,
    );
    p.to_vec()
}

/// Allocation-free variant of [`encode_e131`] with an explicit framing
/// `options` byte (0, or [`OPTION_STREAM_TERMINATED`]).
#[allow(clippy::too_many_arguments)]
pub fn encode_e131_into(
    out: &mut [u8; E131_PACKET_LEN],
    cid: [u8; 16],
    source_name: &str,
    universe: u16,
    sequence: u8,
    priority: u8,
    options: u8,
    data: &Universe,
) {
    let mut p = Writer { buf: out, pos: 0 };

    // Root layer.
    p.extend_from_slice(&0x0010u16.to_be_bytes());
    p.extend_from_slice(&0u16.to_be_bytes());
    p.extend_from_slice(ACN_PACKET_ID);
    p.extend_from_slice(&flags_length(E131_PACKET_LEN - 16));
    p.extend_from_slice(&0x0000_0004u32.to_be_bytes());
    p.extend_from_slice(&cid);

    // Framing layer.
    p.extend_from_slice(&flags_length(E131_PACKET_LEN - 38));
    p.extend_from_slice(&0x0000_0002u32.to_be_bytes());
    p.extend_from_slice(&source_name_field(source_name));
    p.push(priority);
    p.extend_from_slice(&0u16.to_be_bytes()); // synchronization address
    p.push(sequence);
    p.push(options);
    p.extend_from_slice(&universe.to_be_bytes());

    // DMP layer.
    p.extend_from_slice(&flags_length(E131_PACKET_LEN - 115));
    p.push(0x02); // vector
    p.push(0xa1); // address and data type
    p.extend_from_slice(&0u16.to_be_bytes()); // first property address
    p.extend_from_slice(&1u16.to_be_bytes()); // address increment
    p.extend_from_slice(&((UNIVERSE_SIZE + 1) as u16).to_be_bytes()); // 513
    p.push(0); // DMX start code
    p.extend_from_slice(data);

    debug_assert_eq!(p.pos, E131_PACKET_LEN);
}

/// Cursor over a fixed buffer, mirroring the `Vec` API used above.
struct Writer<'a> {
    buf: &'a mut [u8; E131_PACKET_LEN],
    pos: usize,
}

impl Writer<'_> {
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        self.buf[self.pos..self.pos + bytes.len()].copy_from_slice(bytes);
        self.pos += bytes.len();
    }
    fn push(&mut self, b: u8) {
        self.buf[self.pos] = b;
        self.pos += 1;
    }
}

fn check_universe(universe: u16) -> Result<(), OutputError> {
    if (MIN_UNIVERSE..=MAX_UNIVERSE).contains(&universe) {
        Ok(())
    } else {
        Err(OutputError::Other(format!(
            "sACN universe {universe} out of range {MIN_UNIVERSE}..={MAX_UNIVERSE}"
        )))
    }
}

/// sACN DMX output for one universe.
#[derive(Debug)]
pub struct SacnOutput {
    socket: UdpSocket,
    target: SocketAddr,
    universe: u16,
    cid: [u8; 16],
    priority: u8,
    /// Sequence number that the next packet will carry.
    sequence: u8,
    /// Last frame sent, replayed in the stream-terminated packets on drop.
    last: Box<Universe>,
    /// Reused packet buffer so `send` does not allocate.
    buf: Box<[u8; E131_PACKET_LEN]>,
}

impl SacnOutput {
    /// Send `universe` to its multicast group on port 5568, or to
    /// `unicast_target` (an IPv4 address) when given.
    pub fn new(universe: u16, unicast_target: Option<&str>) -> Result<Self, OutputError> {
        let target = match unicast_target {
            Some(ip) => {
                let ip: Ipv4Addr = ip
                    .trim()
                    .parse()
                    .map_err(|e| OutputError::Other(format!("invalid sACN target '{ip}': {e}")))?;
                SocketAddr::from((ip, SACN_PORT))
            }
            None => SocketAddr::from((multicast_addr(universe), SACN_PORT)),
        };
        Self::with_target(universe, target)
    }

    fn with_target(universe: u16, target: SocketAddr) -> Result<Self, OutputError> {
        check_universe(universe)?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            target,
            universe,
            cid: *new_id().as_bytes(),
            priority: DEFAULT_PRIORITY,
            sequence: 0,
            last: Box::new([0u8; UNIVERSE_SIZE]),
            buf: Box::new([0u8; E131_PACKET_LEN]),
        })
    }

    /// Set the E1.31 priority (0..=200). Values above 200 are clamped.
    pub fn set_priority(&mut self, priority: u8) {
        self.priority = priority.min(200);
    }

    pub fn universe(&self) -> u16 {
        self.universe
    }

    pub fn target(&self) -> SocketAddr {
        self.target
    }

    pub fn cid(&self) -> [u8; 16] {
        self.cid
    }
}

impl DmxOutput for SacnOutput {
    fn name(&self) -> String {
        format!("sACN universe {} ({})", self.universe, self.target.ip())
    }

    fn send(&mut self, data: &Universe) -> Result<(), OutputError> {
        *self.last = *data;
        self.send_packet(0)
    }
}

impl SacnOutput {
    fn send_packet(&mut self, options: u8) -> Result<(), OutputError> {
        encode_e131_into(
            &mut self.buf,
            self.cid,
            SOURCE_NAME,
            self.universe,
            self.sequence,
            self.priority,
            options,
            &self.last,
        );
        self.sequence = self.sequence.wrapping_add(1);
        crate::artnet::send_nonblocking(&self.socket, &self.buf[..], self.target)
    }
}

impl Drop for SacnOutput {
    /// E1.31 section 6.7.1: send three stream-terminated packets so
    /// receivers release this source immediately instead of waiting for the
    /// 2.5 s data-loss timeout. Best effort; errors are ignored.
    fn drop(&mut self) {
        for _ in 0..3 {
            let _ = self.send_packet(OPTION_STREAM_TERMINATED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ramp() -> Universe {
        let mut d = [0u8; UNIVERSE_SIZE];
        for (i, v) in d.iter_mut().enumerate() {
            *v = (i % 251) as u8;
        }
        d
    }

    const CID: [u8; 16] = [0xAB; 16];

    #[test]
    fn packet_length_and_root_layer() {
        let p = encode_e131(CID, "LightDesk", 1, 0, 100, &[0u8; UNIVERSE_SIZE]);
        assert_eq!(p.len(), 638);
        assert_eq!(E131_PACKET_LEN, 638);
        assert_eq!(&p[0..2], &[0x00, 0x10], "preamble size");
        assert_eq!(&p[2..4], &[0x00, 0x00], "postamble size");
        assert_eq!(&p[4..16], b"ASC-E1.17\0\0\0", "ACN packet identifier");
        assert_eq!(&p[16..18], &[0x72, 0x6E], "root flags+length 0x726E");
        assert_eq!(&p[18..22], &[0x00, 0x00, 0x00, 0x04], "root vector");
        assert_eq!(&p[22..38], &CID, "CID");
    }

    #[test]
    fn framing_layer_fields() {
        let p = encode_e131(CID, "LightDesk", 0x1234, 42, 150, &[0u8; UNIVERSE_SIZE]);
        assert_eq!(&p[38..40], &[0x72, 0x58], "framing flags+length 0x7258");
        assert_eq!(&p[40..44], &[0x00, 0x00, 0x00, 0x02], "framing vector");
        assert_eq!(&p[44..53], b"LightDesk");
        assert!(
            p[53..108].iter().all(|&b| b == 0),
            "source name null padded"
        );
        assert_eq!(p[108], 150, "priority");
        assert_eq!(&p[109..111], &[0x00, 0x00], "sync address");
        assert_eq!(p[111], 42, "sequence");
        assert_eq!(p[112], 0, "options");
        assert_eq!(&p[113..115], &[0x12, 0x34], "universe big-endian");
    }

    #[test]
    fn dmp_layer_fields_and_data() {
        let data = ramp();
        let p = encode_e131(CID, "x", 1, 0, 100, &data);
        assert_eq!(&p[115..117], &[0x72, 0x0B], "DMP flags+length 0x720B");
        assert_eq!(p[117], 0x02, "DMP vector");
        assert_eq!(p[118], 0xa1, "address and data type");
        assert_eq!(&p[119..121], &[0x00, 0x00], "first property address");
        assert_eq!(&p[121..123], &[0x00, 0x01], "address increment");
        assert_eq!(&p[123..125], &[0x02, 0x01], "property count 513");
        assert_eq!(p[125], 0, "DMX start code");
        assert_eq!(&p[126..638], &data[..]);
    }

    #[test]
    fn source_name_is_truncated_and_null_terminated() {
        let long = "a".repeat(100);
        let p = encode_e131(CID, &long, 1, 0, 100, &[0u8; UNIVERSE_SIZE]);
        assert!(p[44..107].iter().all(|&b| b == b'a'));
        assert_eq!(p[107], 0, "last byte of the 64-byte field stays null");
    }

    #[test]
    fn source_name_truncation_respects_utf8() {
        // 62 bytes of 'a' then a 2-byte char: the char does not fit in 63.
        let name = format!("{}é", "a".repeat(62));
        let field = source_name_field(&name);
        assert_eq!(&field[..62], "a".repeat(62).as_bytes());
        assert_eq!(field[62], 0);
    }

    #[test]
    fn into_variant_matches_vec_encoder_and_sets_options() {
        let data = ramp();
        let mut buf = [0xEEu8; E131_PACKET_LEN];
        encode_e131_into(&mut buf, CID, "LD", 9, 3, 100, 0, &data);
        assert_eq!(&buf[..], &encode_e131(CID, "LD", 9, 3, 100, &data)[..]);
        encode_e131_into(
            &mut buf,
            CID,
            "LD",
            9,
            3,
            100,
            OPTION_STREAM_TERMINATED,
            &data,
        );
        assert_eq!(buf[112], 0x40);
    }

    #[test]
    fn flags_length_values() {
        // Each PDU length runs from its own flags+length field to the end.
        assert_eq!(flags_length(638 - 16), [0x72, 0x6E]);
        assert_eq!(flags_length(638 - 38), [0x72, 0x58]);
        assert_eq!(flags_length(638 - 115), [0x72, 0x0B]);
    }

    #[test]
    fn drop_sends_three_stream_terminated_packets() {
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut out =
            SacnOutput::with_target(2, receiver.local_addr().expect("addr")).expect("output");
        let data = ramp();
        out.send(&data).expect("send");
        drop(out);

        let mut buf = [0u8; 1024];
        let (_, _) = receiver.recv_from(&mut buf).expect("data packet");
        assert_eq!(buf[112], 0);
        for i in 0..3u8 {
            let (n, _) = receiver.recv_from(&mut buf).expect("terminate packet");
            assert_eq!(n, E131_PACKET_LEN);
            assert_eq!(buf[112], OPTION_STREAM_TERMINATED);
            assert_eq!(buf[111], 1 + i, "sequence keeps counting");
            assert_eq!(&buf[126..n], &data[..], "last frame is held");
        }
    }

    #[test]
    fn multicast_address_math() {
        assert_eq!(multicast_addr(1), Ipv4Addr::new(239, 255, 0, 1));
        assert_eq!(multicast_addr(0x1234), Ipv4Addr::new(239, 255, 0x12, 0x34));
        assert_eq!(multicast_addr(63999), Ipv4Addr::new(239, 255, 0xF9, 0xFF));
    }

    #[test]
    fn default_target_is_multicast_port_5568() {
        let out = SacnOutput::new(300, None).expect("output");
        assert_eq!(
            out.target(),
            SocketAddr::from((Ipv4Addr::new(239, 255, 1, 44), SACN_PORT))
        );
    }

    #[test]
    fn universe_range_is_enforced() {
        assert!(SacnOutput::new(0, None).is_err());
        assert!(SacnOutput::new(64000, None).is_err());
        assert!(SacnOutput::new(1, None).is_ok());
        assert!(SacnOutput::new(63999, None).is_ok());
    }

    #[test]
    fn bad_unicast_target_is_rejected() {
        assert!(SacnOutput::new(1, Some("nope")).is_err());
        let out = SacnOutput::new(1, Some("10.0.0.5")).expect("output");
        assert_eq!(
            out.target(),
            SocketAddr::from((Ipv4Addr::new(10, 0, 0, 5), SACN_PORT))
        );
    }

    #[test]
    fn cid_is_random_per_output() {
        let a = SacnOutput::new(1, None).expect("a");
        let b = SacnOutput::new(1, None).expect("b");
        assert_ne!(a.cid(), b.cid());
        assert_ne!(a.cid(), [0u8; 16]);
    }

    #[test]
    fn sends_over_localhost_with_sequence_wrap() {
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut out =
            SacnOutput::with_target(7, receiver.local_addr().expect("addr")).expect("output");
        out.sequence = 255;
        out.set_priority(255);
        assert_eq!(out.priority, 200, "priority clamps to 200");

        let data = ramp();
        out.send(&data).expect("send 1");
        out.send(&data).expect("send 2");

        let mut buf = [0u8; 1024];
        let (n, _) = receiver.recv_from(&mut buf).expect("recv 1");
        assert_eq!(n, E131_PACKET_LEN);
        assert_eq!(buf[111], 255);
        assert_eq!(&buf[113..115], &[0x00, 0x07]);
        assert_eq!(buf[108], 200);
        assert_eq!(&buf[22..38], &out.cid());
        assert_eq!(&buf[126..n], &data[..]);

        let (n, _) = receiver.recv_from(&mut buf).expect("recv 2");
        assert_eq!(n, E131_PACKET_LEN);
        assert_eq!(buf[111], 0, "sequence wraps past 255 to 0");
    }

    #[test]
    fn name_mentions_universe() {
        let out = SacnOutput::new(5, Some("127.0.0.1")).expect("output");
        assert_eq!(out.name(), "sACN universe 5 (127.0.0.1)");
    }
}
