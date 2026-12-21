//! USB-DMX outputs over a serial port (FTDI): Enttec DMX USB Pro and Open DMX.
//!
//! Ports show up as `/dev/cu.usbserial-*` on macOS and `COMx` on Windows, so
//! devices are matched by FTDI serial number (portable) rather than port name.
//!
//! Open DMX timing note: the BREAK / MAB are produced from userspace with
//! `set_break` + `thread::sleep`. OS sleep granularity (often 0.1-1 ms, up to
//! ~15 ms on Windows) means the break is usually longer than requested. Most
//! fixtures tolerate this, but timing is best-effort and the USB Pro (which
//! has onboard timing) is strongly preferred.

use ld_core::{DmxOutput, OutputError, Universe};
use serialport::{
    ClearBuffer, DataBits, Parity, SerialPort, SerialPortInfo, SerialPortType, StopBits,
};
use std::io::Write;
use std::thread::sleep;
use std::time::Duration;

pub const FTDI_VID: u16 = 0x0403;
pub const FTDI_PID: u16 = 0x6001;

const START: u8 = 0x7E;
const END: u8 = 0xE7;
const LABEL_SEND_DMX: u8 = 6;
const LABEL_SERIAL: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbDmxKind {
    UsbPro,
    OpenDmx,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDmxDevice {
    pub kind: UsbDmxKind,
    pub port_name: String,
    pub serial: Option<String>,
    pub vid: u16,
    pub pid: u16,
    pub product: Option<String>,
}

/// Size of a label-6 packet: 4 header bytes + start code + 512 slots + end.
pub const USBPRO_DMX_PACKET_LEN: usize = 518;
/// Size of a raw Open DMX frame: start code + 512 slots.
pub const OPEN_DMX_FRAME_LEN: usize = 513;

/// Encode an "Output Only Send DMX" (label 6) widget packet.
pub fn encode_usbpro_dmx(data: &[u8; 512]) -> Vec<u8> {
    let mut out = [0u8; USBPRO_DMX_PACKET_LEN];
    encode_usbpro_dmx_into(data, &mut out);
    out.to_vec()
}

/// Allocation-free variant of [`encode_usbpro_dmx`] used on the send path.
pub fn encode_usbpro_dmx_into(data: &[u8; 512], out: &mut [u8; USBPRO_DMX_PACKET_LEN]) {
    const LEN: usize = 513; // start code + 512 slots
    out[0] = START;
    out[1] = LABEL_SEND_DMX;
    out[2] = (LEN & 0xFF) as u8;
    out[3] = (LEN >> 8) as u8;
    out[4] = 0x00; // DMX start code
    out[5..517].copy_from_slice(data);
    out[517] = END;
}

/// Encode a "Get Widget Serial Number" (label 10) request with empty payload.
pub fn encode_usbpro_serial_request() -> Vec<u8> {
    vec![START, LABEL_SERIAL, 0, 0, END]
}

/// Pure device filter over a port list: FTDI 0403:6001 USB ports only.
///
/// Both models use the same VID/PID, so the kind is guessed from the USB
/// product string ("DMX USB PRO" -> USB Pro, anything else -> Open DMX).
/// On macOS each FTDI device is listed as both `/dev/cu.X` and `/dev/tty.X`;
/// the `tty` twin is dropped so the device picker shows each device once.
pub fn filter_usb_dmx(ports: &[SerialPortInfo]) -> Vec<UsbDmxDevice> {
    let has_port = |name: &str| ports.iter().any(|p| p.port_name == name);
    ports
        .iter()
        .filter(|p| match p.port_name.strip_prefix("/dev/tty.") {
            Some(rest) => !has_port(&format!("/dev/cu.{rest}")),
            None => true,
        })
        .filter_map(|p| match &p.port_type {
            SerialPortType::UsbPort(u) if u.vid == FTDI_VID && u.pid == FTDI_PID => {
                let is_pro = u
                    .product
                    .as_deref()
                    .map(|s| s.to_ascii_uppercase().contains("PRO"))
                    .unwrap_or(false);
                Some(UsbDmxDevice {
                    kind: if is_pro {
                        UsbDmxKind::UsbPro
                    } else {
                        UsbDmxKind::OpenDmx
                    },
                    port_name: p.port_name.clone(),
                    serial: u.serial_number.clone(),
                    vid: u.vid,
                    pid: u.pid,
                    product: u.product.clone(),
                })
            }
            _ => None,
        })
        .collect()
}

/// Choose a device: by serial if given, otherwise first of the wanted kind.
/// On macOS each FTDI device appears as both `cu.` and `tty.`; prefer `cu.`.
pub fn select_device(
    devices: &[UsbDmxDevice],
    kind: UsbDmxKind,
    serial: Option<&str>,
) -> Option<UsbDmxDevice> {
    let mut matches = devices.iter().filter(|d| match serial {
        Some(s) => d.serial.as_deref() == Some(s),
        None => d.kind == kind,
    });
    let first = matches.next()?;
    if let Some(rest) = first.port_name.strip_prefix("/dev/tty.") {
        let cu_name = format!("/dev/cu.{rest}");
        if let Some(cu) = devices.iter().find(|d| d.port_name == cu_name) {
            return Some(cu.clone());
        }
    }
    Some(first.clone())
}

/// Enumerate attached USB-DMX devices (for the UI device picker).
pub fn list_usb_dmx_devices() -> Vec<UsbDmxDevice> {
    serialport::available_ports()
        .map(|p| filter_usb_dmx(&p))
        .unwrap_or_default()
}

fn find(kind: UsbDmxKind, serial: Option<&str>) -> Result<UsbDmxDevice, OutputError> {
    select_device(&list_usb_dmx_devices(), kind, serial).ok_or_else(|| {
        OutputError::NotFound(match serial {
            Some(s) => format!("USB DMX device with serial {s}"),
            None => format!("USB DMX device ({kind:?})"),
        })
    })
}

/// Any write failure on an open FTDI port means the device went away.
fn map_err(_e: std::io::Error) -> OutputError {
    OutputError::Disconnected
}

fn map_serial(e: serialport::Error) -> OutputError {
    OutputError::Other(e.to_string())
}

pub struct EnttecUsbPro {
    port: Option<Box<dyn SerialPort>>,
    serial: Option<String>,
    port_name: String,
    /// Widget serial number reported by the device, if requested and read.
    pub widget_serial: Option<String>,
    /// Reused packet buffer so `send` does not allocate.
    buf: [u8; USBPRO_DMX_PACKET_LEN],
}

impl EnttecUsbPro {
    /// Open by FTDI serial number, or the first USB Pro found when `None`.
    pub fn open(serial: Option<&str>) -> Result<Self, OutputError> {
        let dev = find(UsbDmxKind::UsbPro, serial)?;
        let port = Self::open_port(&dev.port_name)?;
        Ok(Self {
            port: Some(port),
            serial: dev.serial.or_else(|| serial.map(str::to_owned)),
            port_name: dev.port_name,
            widget_serial: None,
            buf: [0u8; USBPRO_DMX_PACKET_LEN],
        })
    }

    fn open_port(name: &str) -> Result<Box<dyn SerialPort>, OutputError> {
        serialport::new(name, 57_600) // baud ignored by the USB Pro
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(map_serial)
    }

    /// Ask the widget for its serial number (label 10). Best-effort.
    pub fn request_widget_serial(&mut self) -> Option<String> {
        let port = self.port.as_mut()?;
        // Drop any stale bytes so the reply is what we read.
        let _ = port.clear(ClearBuffer::Input);
        port.write_all(&encode_usbpro_serial_request()).ok()?;
        port.flush().ok()?;
        let mut buf = [0u8; 32];
        let mut got = 0;
        while got < buf.len() {
            match std::io::Read::read(port, &mut buf[got..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        let s = parse_serial_reply(&buf[..got])?;
        self.widget_serial = Some(s.clone());
        Some(s)
    }
}

/// Parse a label-10 reply: 7E 0A 04 00 b0 b1 b2 b3 E7 (BCD, little-endian).
/// The reply may be preceded by other bytes; the first valid packet wins.
pub fn parse_serial_reply(buf: &[u8]) -> Option<String> {
    buf.windows(9)
        .find(|b| b[0] == START && b[1] == LABEL_SERIAL && b[2] == 4 && b[3] == 0 && b[8] == END)
        .map(|b| format!("{:02X}{:02X}{:02X}{:02X}", b[7], b[6], b[5], b[4]))
}

impl DmxOutput for EnttecUsbPro {
    fn name(&self) -> String {
        format!(
            "Enttec USB Pro ({})",
            self.serial.as_deref().unwrap_or(&self.port_name)
        )
    }

    fn send(&mut self, data: &Universe) -> Result<(), OutputError> {
        let port = self.port.as_mut().ok_or(OutputError::Disconnected)?;
        encode_usbpro_dmx_into(data, &mut self.buf);
        if let Err(e) = port.write_all(&self.buf).and_then(|_| port.flush()) {
            self.port = None;
            return Err(map_err(e));
        }
        Ok(())
    }

    fn reconnect(&mut self) -> Result<(), OutputError> {
        let dev = find(UsbDmxKind::UsbPro, self.serial.as_deref())?;
        self.port = Some(Self::open_port(&dev.port_name)?);
        self.port_name = dev.port_name;
        Ok(())
    }
}

/// Raw FTDI "Open DMX" interface: no onboard timing, host generates BREAK.
pub struct OpenDmx {
    port: Option<Box<dyn SerialPort>>,
    serial: Option<String>,
    port_name: String,
    /// Reused frame buffer so `send` does not allocate.
    buf: [u8; OPEN_DMX_FRAME_LEN],
}

impl OpenDmx {
    pub fn open(serial: Option<&str>) -> Result<Self, OutputError> {
        let dev = find(UsbDmxKind::OpenDmx, serial)?;
        let port = Self::open_port(&dev.port_name)?;
        Ok(Self {
            port: Some(port),
            serial: dev.serial.or_else(|| serial.map(str::to_owned)),
            port_name: dev.port_name,
            buf: [0u8; OPEN_DMX_FRAME_LEN],
        })
    }

    fn open_port(name: &str) -> Result<Box<dyn SerialPort>, OutputError> {
        let mut port = serialport::new(name, 250_000)
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::Two)
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(map_serial)?;
        // Open DMX wires RTS to the RS-485 driver enable; the reference
        // driver clears RTS after opening. Best-effort: ignore failures.
        let _ = port.write_request_to_send(false);
        let _ = port.clear(ClearBuffer::All);
        Ok(port)
    }
}

/// Start code + 512 channels.
pub fn encode_open_dmx(data: &[u8; 512]) -> Vec<u8> {
    let mut out = [0u8; OPEN_DMX_FRAME_LEN];
    encode_open_dmx_into(data, &mut out);
    out.to_vec()
}

/// Allocation-free variant of [`encode_open_dmx`] used on the send path.
pub fn encode_open_dmx_into(data: &[u8; 512], out: &mut [u8; OPEN_DMX_FRAME_LEN]) {
    out[0] = 0x00;
    out[1..].copy_from_slice(data);
}

impl DmxOutput for OpenDmx {
    fn name(&self) -> String {
        format!(
            "Open DMX ({})",
            self.serial.as_deref().unwrap_or(&self.port_name)
        )
    }

    fn send(&mut self, data: &Universe) -> Result<(), OutputError> {
        let port = self.port.as_mut().ok_or(OutputError::Disconnected)?;
        encode_open_dmx_into(data, &mut self.buf);
        let frame = &self.buf;
        // `flush` (tcdrain) waits until the previous frame is on the wire, so
        // the next BREAK never truncates it.
        let res = (|| -> Result<(), OutputError> {
            port.set_break().map_err(|_| OutputError::Disconnected)?;
            sleep(Duration::from_micros(110)); // BREAK (>= 88us; sleep overshoots)
            port.clear_break().map_err(|_| OutputError::Disconnected)?;
            sleep(Duration::from_micros(12)); // MAB (>= 8us)
            port.write_all(frame)
                .and_then(|_| port.flush())
                .map_err(map_err)
        })();
        if res.is_err() {
            self.port = None;
        }
        res
    }

    fn reconnect(&mut self) -> Result<(), OutputError> {
        let dev = find(UsbDmxKind::OpenDmx, self.serial.as_deref())?;
        self.port = Some(Self::open_port(&dev.port_name)?);
        self.port_name = dev.port_name;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serialport::UsbPortInfo;

    fn usb(name: &str, vid: u16, pid: u16, sn: Option<&str>, prod: Option<&str>) -> SerialPortInfo {
        SerialPortInfo {
            port_name: name.into(),
            port_type: SerialPortType::UsbPort(UsbPortInfo {
                vid,
                pid,
                serial_number: sn.map(Into::into),
                manufacturer: None,
                product: prod.map(Into::into),
            }),
        }
    }

    #[test]
    fn usbpro_frame_byte_exact() {
        let mut d = [0u8; 512];
        d[0] = 255;
        d[511] = 7;
        let p = encode_usbpro_dmx(&d);
        assert_eq!(p.len(), 518);
        assert_eq!(&p[..5], &[0x7E, 6, 0x01, 0x02, 0x00]);
        assert_eq!(p[5], 255);
        assert_eq!(p[516], 7);
        assert_eq!(p[517], 0xE7);
    }

    #[test]
    fn usbpro_frame_full_compare() {
        let mut d = [0u8; 512];
        for (i, b) in d.iter_mut().enumerate() {
            *b = (i * 7 % 256) as u8;
        }
        let mut expected = vec![0x7E, 0x06, 0x01, 0x02, 0x00];
        expected.extend_from_slice(&d);
        expected.push(0xE7);
        assert_eq!(encode_usbpro_dmx(&d), expected);
        let mut buf = [0xAAu8; USBPRO_DMX_PACKET_LEN];
        encode_usbpro_dmx_into(&d, &mut buf);
        assert_eq!(&buf[..], &expected[..]);
        // Declared length (LSB/MSB) matches the payload actually carried.
        let len = buf[2] as usize | (buf[3] as usize) << 8;
        assert_eq!(len, USBPRO_DMX_PACKET_LEN - 5);
    }

    #[test]
    fn open_dmx_frame_full_compare() {
        let mut d = [0u8; 512];
        for (i, b) in d.iter_mut().enumerate() {
            *b = (255 - i % 256) as u8;
        }
        let mut buf = [0xFFu8; OPEN_DMX_FRAME_LEN];
        encode_open_dmx_into(&d, &mut buf);
        assert_eq!(buf[0], 0x00);
        assert_eq!(&buf[1..], &d[..]);
        assert_eq!(encode_open_dmx(&d), buf.to_vec());
    }

    #[test]
    fn serial_reply_with_leading_noise() {
        let r = [
            0x00, 0xE7, 0x7E, 10, 4, 0, 0x01, 0x00, 0x23, 0x45, 0xE7, 0x11,
        ];
        assert_eq!(parse_serial_reply(&r).as_deref(), Some("45230001"));
        // Wrong label / length / end byte are rejected.
        assert_eq!(parse_serial_reply(&[0x7E, 5, 4, 0, 1, 2, 3, 4, 0xE7]), None);
        assert_eq!(
            parse_serial_reply(&[0x7E, 10, 5, 0, 1, 2, 3, 4, 0xE7]),
            None
        );
        assert_eq!(
            parse_serial_reply(&[0x7E, 10, 4, 0, 1, 2, 3, 4, 0x00]),
            None
        );
        assert_eq!(parse_serial_reply(&[]), None);
    }

    #[test]
    fn filter_dedupes_macos_tty_twins() {
        let d = filter_usb_dmx(&ports());
        assert!(d.iter().all(|x| !x.port_name.starts_with("/dev/tty.")));
        // A lone tty entry (no cu twin) is kept.
        let lone = [usb(
            "/dev/tty.usbserial-Z",
            FTDI_VID,
            FTDI_PID,
            Some("Z"),
            None,
        )];
        assert_eq!(filter_usb_dmx(&lone).len(), 1);
    }

    #[test]
    fn windows_com_ports() {
        let p = [
            usb(
                "COM3",
                FTDI_VID,
                FTDI_PID,
                Some("ENA1"),
                Some("DMX USB PRO"),
            ),
            usb("COM4", FTDI_VID, FTDI_PID, None, Some("FT232R USB UART")),
        ];
        let d = filter_usb_dmx(&p);
        assert_eq!(d.len(), 2);
        let pro = select_device(&d, UsbDmxKind::UsbPro, None).unwrap();
        assert_eq!(pro.port_name, "COM3");
        let od = select_device(&d, UsbDmxKind::OpenDmx, None).unwrap();
        assert_eq!(od.port_name, "COM4");
        assert!(od.serial.is_none());
    }

    #[test]
    fn tty_fallback_does_not_jump_to_other_serialless_device() {
        // Two different devices without serials: picking the tty one must not
        // redirect to an unrelated cu port.
        let d = vec![
            UsbDmxDevice {
                kind: UsbDmxKind::OpenDmx,
                port_name: "/dev/tty.usbserial-A".into(),
                serial: None,
                vid: FTDI_VID,
                pid: FTDI_PID,
                product: None,
            },
            UsbDmxDevice {
                kind: UsbDmxKind::UsbPro,
                port_name: "/dev/cu.usbserial-B".into(),
                serial: None,
                vid: FTDI_VID,
                pid: FTDI_PID,
                product: Some("DMX USB PRO".into()),
            },
        ];
        let s = select_device(&d, UsbDmxKind::OpenDmx, None).unwrap();
        assert_eq!(s.port_name, "/dev/tty.usbserial-A");
    }

    #[test]
    fn serial_request_and_reply() {
        assert_eq!(encode_usbpro_serial_request(), vec![0x7E, 10, 0, 0, 0xE7]);
        let r = [0x7E, 10, 4, 0, 0x78, 0x56, 0x34, 0x12, 0xE7];
        assert_eq!(parse_serial_reply(&r).as_deref(), Some("12345678"));
        assert_eq!(parse_serial_reply(&r[..5]), None);
    }

    #[test]
    fn open_dmx_frame() {
        let d = [9u8; 512];
        let f = encode_open_dmx(&d);
        assert_eq!(f.len(), 513);
        assert_eq!(f[0], 0);
        assert_eq!(f[1], 9);
    }

    fn ports() -> Vec<SerialPortInfo> {
        vec![
            usb(
                "/dev/cu.usbserial-EN1",
                FTDI_VID,
                FTDI_PID,
                Some("EN1"),
                Some("DMX USB PRO"),
            ),
            usb(
                "/dev/tty.usbserial-EN1",
                FTDI_VID,
                FTDI_PID,
                Some("EN1"),
                Some("DMX USB PRO"),
            ),
            usb(
                "/dev/cu.usbserial-OD1",
                FTDI_VID,
                FTDI_PID,
                Some("OD1"),
                Some("FT232R USB UART"),
            ),
            usb("/dev/cu.other", 0x1234, FTDI_PID, Some("X"), None),
            usb("/dev/cu.ft2232", FTDI_VID, 0x6010, Some("Y"), None),
            SerialPortInfo {
                port_name: "/dev/cu.Bluetooth".into(),
                port_type: SerialPortType::BluetoothPort,
            },
            SerialPortInfo {
                port_name: "COM1".into(),
                port_type: SerialPortType::PciPort,
            },
        ]
    }

    #[test]
    fn filter_keeps_only_ftdi() {
        let d = filter_usb_dmx(&ports());
        assert_eq!(d.len(), 2); // tty twin of EN1 dropped
        assert_eq!(d[0].kind, UsbDmxKind::UsbPro);
        assert_eq!(d[0].port_name, "/dev/cu.usbserial-EN1");
        assert_eq!(d[1].kind, UsbDmxKind::OpenDmx);
        assert!(d.iter().all(|x| x.vid == FTDI_VID && x.pid == FTDI_PID));
    }

    #[test]
    fn select_by_serial_and_kind() {
        let d = filter_usb_dmx(&ports());
        let s = select_device(&d, UsbDmxKind::OpenDmx, Some("EN1")).unwrap();
        assert_eq!(s.port_name, "/dev/cu.usbserial-EN1");
        let k = select_device(&d, UsbDmxKind::OpenDmx, None).unwrap();
        assert_eq!(k.serial.as_deref(), Some("OD1"));
        assert!(select_device(&d, UsbDmxKind::UsbPro, Some("nope")).is_none());
        assert!(select_device(&[], UsbDmxKind::UsbPro, None).is_none());
    }

    #[test]
    fn prefers_cu_over_tty() {
        // Unfiltered list with the tty twin listed first.
        let mut d: Vec<UsbDmxDevice> = ports()[..2]
            .iter()
            .flat_map(|p| filter_usb_dmx(std::slice::from_ref(p)))
            .collect();
        d.swap(0, 1);
        assert!(d[0].port_name.starts_with("/dev/tty."));
        let s = select_device(&d, UsbDmxKind::UsbPro, None).unwrap();
        assert!(s.port_name.contains("/cu."));
    }

    #[test]
    fn open_missing_device_errors() {
        // No hardware in CI: must be NotFound, not a panic.
        assert!(matches!(
            EnttecUsbPro::open(Some("definitely-not-a-serial")),
            Err(OutputError::NotFound(_))
        ));
    }
}
