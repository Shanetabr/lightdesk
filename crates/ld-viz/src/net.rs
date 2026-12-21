//! Read-only frame input: JSON `VizFrame` datagrams on localhost UDP.
//!
//! One listener thread per stream (live and blind). Each blocks in `recv`
//! with a timeout (no spinning), parses off the render thread, and hands
//! the frame to the event loop. There is deliberately no send path: the
//! visualizer cannot issue commands.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use ld_core::{PreviewSource, VizFrame, VIZ_PORT_BLIND, VIZ_PORT_LIVE};

/// Maximum UDP payload.
const MAX_DATAGRAM: usize = 65_536;

pub fn port_for(source: PreviewSource) -> u16 {
    match source {
        PreviewSource::Live => VIZ_PORT_LIVE,
        PreviewSource::Blind => VIZ_PORT_BLIND,
    }
}

/// Parse one datagram. Frames claiming a different source than the port they
/// arrived on are dropped (defensive: never show blind data as live).
pub fn parse_datagram(bytes: &[u8], expected: PreviewSource) -> Option<VizFrame> {
    match serde_json::from_slice::<VizFrame>(bytes) {
        Ok(f) if f.source == expected => Some(f),
        Ok(f) => {
            log::debug!(
                "dropping {:?} frame received on the {:?} port",
                f.source,
                expected
            );
            None
        }
        Err(e) => {
            log::debug!("bad viz datagram: {e}");
            None
        }
    }
}

pub struct Listener {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Listener {
    /// Bind `127.0.0.1:port` and deliver frames through `deliver`, which
    /// returns false when the receiver is gone (thread then exits).
    pub fn spawn<F>(source: PreviewSource, port: u16, mut deliver: F) -> io::Result<Self>
    where
        F: FnMut(VizFrame) -> bool + Send + 'static,
    {
        let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        socket.set_read_timeout(Some(Duration::from_millis(250)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let handle = std::thread::Builder::new()
            .name(format!("viz-rx-{port}"))
            .spawn(move || {
                let mut buf = vec![0u8; MAX_DATAGRAM];
                while !stop_t.load(Ordering::Relaxed) {
                    match socket.recv(&mut buf) {
                        Ok(n) => {
                            if let Some(frame) = parse_datagram(&buf[..n], source) {
                                if !deliver(frame) {
                                    break;
                                }
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                            ) => {}
                        // Windows reports ICMP port-unreachable as a recv error; ignore and keep going.
                        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
                        Err(e) => {
                            log::warn!("viz receive error on port {port}: {e}");
                            // Avoid a hot loop on a persistent error.
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                }
            })?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn frame(source: PreviewSource, tick: u64) -> VizFrame {
        VizFrame {
            source,
            tick,
            time: tick as f64 / 44.0,
            fixtures: vec![],
        }
    }

    #[test]
    fn parse_checks_source() {
        let live = serde_json::to_vec(&frame(PreviewSource::Live, 3)).unwrap();
        assert_eq!(parse_datagram(&live, PreviewSource::Live).unwrap().tick, 3);
        assert!(parse_datagram(&live, PreviewSource::Blind).is_none());
        assert!(parse_datagram(b"not json", PreviewSource::Live).is_none());
    }

    #[test]
    fn ports() {
        assert_eq!(port_for(PreviewSource::Live), VIZ_PORT_LIVE);
        assert_eq!(port_for(PreviewSource::Blind), VIZ_PORT_BLIND);
    }

    #[test]
    fn receives_over_udp() {
        // Use an ephemeral port to avoid clashing with a running engine.
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, rx) = mpsc::channel();
        let listener =
            Listener::spawn(PreviewSource::Blind, port, move |f| tx.send(f).is_ok()).unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        // A wrong-source frame is ignored; the right one arrives.
        let bad = serde_json::to_vec(&frame(PreviewSource::Live, 1)).unwrap();
        let good = serde_json::to_vec(&frame(PreviewSource::Blind, 2)).unwrap();
        sender.send_to(&bad, ("127.0.0.1", port)).unwrap();
        sender.send_to(&good, ("127.0.0.1", port)).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(got.tick, 2);
        drop(listener); // joins the thread promptly
    }
}
