//! Thin midir wrapper. No hardware tests; every failure is an `Err`.

use crossbeam_channel::{bounded, Receiver, TrySendError};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

use crate::protocol::{decode, SurfaceEvent};

#[derive(Debug, thiserror::Error)]
pub enum MidiError {
    #[error("MIDI init failed: {0}")]
    Init(String),
    #[error("no MIDI input port matching '{0}'")]
    NoPort(String),
    #[error("MIDI connect failed: {0}")]
    Connect(String),
    #[error("MIDI send failed: {0}")]
    Send(String),
    #[error("no MIDI output connected")]
    NoOutput,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortList {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

pub fn list_ports() -> Result<PortList, MidiError> {
    let i = MidiInput::new("lightdesk-list").map_err(|e| MidiError::Init(e.to_string()))?;
    let o = MidiOutput::new("lightdesk-list").map_err(|e| MidiError::Init(e.to_string()))?;
    Ok(PortList {
        inputs: i
            .ports()
            .iter()
            .filter_map(|p| i.port_name(p).ok())
            .collect(),
        outputs: o
            .ports()
            .iter()
            .filter_map(|p| o.port_name(p).ok())
            .collect(),
    })
}

/// A connected control surface. Drop to disconnect; on error just call
/// `connect` again.
/// A short channel message (status + up to 2 data bytes, zero padded), as
/// forwarded for MIDI learn. Fixed size so the input callback never allocates.
pub type ShortMessage = [u8; 3];

pub struct MidiSurface {
    _input: MidiInputConnection<()>,
    output: Option<MidiOutputConnection>,
    events: Receiver<SurfaceEvent>,
    raw: Receiver<ShortMessage>,
    pub input_name: String,
}

impl MidiSurface {
    /// Connect to the first input whose name contains `substr` (case
    /// insensitive), and to the matching output if there is one.
    pub fn connect(substr: &str) -> Result<Self, MidiError> {
        let needle = substr.to_lowercase();
        let mut input =
            MidiInput::new("lightdesk-in").map_err(|e| MidiError::Init(e.to_string()))?;
        // Drop SysEx, clock and active sensing: we never parse them on input and
        // clock alone can flood the channels.
        input.ignore(Ignore::All);
        let (port, name) = input
            .ports()
            .into_iter()
            .find_map(|p| {
                let n = input.port_name(&p).ok()?;
                n.to_lowercase().contains(&needle).then_some((p, n))
            })
            .ok_or_else(|| MidiError::NoPort(substr.to_string()))?;

        let (ev_tx, events) = bounded::<SurfaceEvent>(1024);
        let (raw_tx, raw) = bounded::<ShortMessage>(256);
        let conn = input
            .connect(
                &port,
                "lightdesk-surface-in",
                move |_ts, bytes, _| {
                    // Never block or allocate on the MIDI thread: drop when the consumer lags.
                    if let Some(ev) = decode(bytes) {
                        if let Err(TrySendError::Disconnected(_)) = ev_tx.try_send(ev) {
                            return;
                        }
                    }
                    if let Some(m) = short_message(bytes) {
                        let _ = raw_tx.try_send(m);
                    }
                },
                (),
            )
            .map_err(|e| MidiError::Connect(e.to_string()))?;

        let output = match MidiOutput::new("lightdesk-out") {
            Ok(out) => out
                .ports()
                .into_iter()
                .find(|p| {
                    out.port_name(p)
                        .map(|n| n.to_lowercase().contains(&needle))
                        .unwrap_or(false)
                })
                .and_then(|p| match out.connect(&p, "lightdesk-surface-out") {
                    Ok(c) => Some(c),
                    Err(e) => {
                        log::warn!("MIDI output connect failed: {e}");
                        None
                    }
                }),
            Err(e) => {
                log::warn!("MIDI output init failed: {e}");
                None
            }
        };
        Ok(Self {
            _input: conn,
            output,
            events,
            raw,
            input_name: name,
        })
    }

    /// Decoded surface events.
    pub fn events(&self) -> &Receiver<SurfaceEvent> {
        &self.events
    }

    /// Raw channel messages (for MIDI learn: `MidiLearn::feed(&msg)`).
    /// Unread messages are dropped once the buffer is full.
    pub fn raw(&self) -> &Receiver<ShortMessage> {
        &self.raw
    }

    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    pub fn send(&mut self, msg: &[u8]) -> Result<(), MidiError> {
        let out = self.output.as_mut().ok_or(MidiError::NoOutput)?;
        out.send(msg).map_err(|e| MidiError::Send(e.to_string()))
    }

    /// Send a batch; stops at the first error (caller should reconnect).
    pub fn send_all(&mut self, msgs: &[Vec<u8>]) -> Result<(), MidiError> {
        for m in msgs {
            self.send(m)?;
        }
        Ok(())
    }
}

/// Copy a channel voice message (0x80..=0xEF status, at most 3 bytes) into a
/// fixed buffer. Anything else gives None.
fn short_message(bytes: &[u8]) -> Option<ShortMessage> {
    let status = *bytes.first()?;
    if !(0x80..=0xEF).contains(&status) || bytes.len() > 3 {
        return None;
    }
    let mut m = [0u8; 3];
    m[..bytes.len()].copy_from_slice(bytes);
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_message_filter() {
        assert_eq!(short_message(&[0x90, 1, 2]), Some([0x90, 1, 2]));
        assert_eq!(short_message(&[0xC0, 5]), Some([0xC0, 5, 0]));
        assert_eq!(short_message(&[0xF8]), None);
        assert_eq!(short_message(&[0xF0, 0, 0xF7, 0]), None);
        assert_eq!(short_message(&[]), None);
        assert_eq!(short_message(&[0x40, 1, 2]), None);
    }
}
