//! Generic MIDI learn: capture the next message, bind it to a command template.

use ld_core::{Command, Id};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    Note { channel: u8, note: u8 },
    Cc { channel: u8, controller: u8 },
    PitchBend { channel: u8 },
}

impl Trigger {
    /// Parse a message into (trigger, normalized value 0..=1). Note-off gives 0.
    /// Sysex, realtime and unsupported messages give None.
    pub fn parse(bytes: &[u8]) -> Option<(Trigger, f32)> {
        let status = *bytes.first()?;
        let channel = status & 0x0F;
        match status & 0xF0 {
            0x90 | 0x80 if bytes.len() >= 3 => {
                let on = status & 0xF0 == 0x90 && bytes[2] > 0;
                let v = if on { bytes[2] as f32 / 127.0 } else { 0.0 };
                Some((
                    Trigger::Note {
                        channel,
                        note: bytes[1] & 0x7F,
                    },
                    v,
                ))
            }
            0xB0 if bytes.len() >= 3 => Some((
                Trigger::Cc {
                    channel,
                    controller: bytes[1] & 0x7F,
                },
                (bytes[2] & 0x7F) as f32 / 127.0,
            )),
            0xE0 if bytes.len() >= 3 => {
                let raw = ((bytes[2] & 0x7F) as u16) << 7 | (bytes[1] & 0x7F) as u16;
                Some((Trigger::PitchBend { channel }, raw as f32 / 16383.0))
            }
            _ => None,
        }
    }
}

/// What a bound control does. `value` (0..=1) comes from the message;
/// buttons are "pressed" when the value is > 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CommandTemplate {
    FrameLevel(Id),
    /// Maps 0..=1 onto 0..=`max` speed.
    FrameSpeed {
        frame: Id,
        max: f32,
    },
    GrandMaster,
    ActivateCue(Id),
    ReleaseCue(Id),
    FlashCue(Id),
    CuelistGo(Id),
    CuelistBack(Id),
    TapTempo,
    Blackout,
    Freeze,
}

impl CommandTemplate {
    pub fn instantiate(&self, value: f32) -> Option<Command> {
        let pressed = value > 0.0;
        match self {
            Self::FrameLevel(f) => Some(Command::SetFrameLevel {
                frame: *f,
                level: value,
            }),
            Self::FrameSpeed { frame, max } => Some(Command::SetFrameSpeed {
                frame: *frame,
                speed: value * max,
            }),
            Self::GrandMaster => Some(Command::SetGrandMaster(value)),
            Self::ActivateCue(c) => pressed.then_some(Command::ActivateCue { cue: *c }),
            Self::ReleaseCue(c) => pressed.then_some(Command::ReleaseCue { cue: *c }),
            Self::FlashCue(c) => Some(Command::FlashCue {
                cue: *c,
                on: pressed,
            }),
            Self::CuelistGo(c) => pressed.then_some(Command::CuelistGo { cuelist: *c }),
            Self::CuelistBack(c) => pressed.then_some(Command::CuelistBack { cuelist: *c }),
            Self::TapTempo => pressed.then_some(Command::TapTempo),
            Self::Blackout => Some(Command::SetBlackout(pressed)),
            Self::Freeze => Some(Command::SetFreeze(pressed)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub trigger: Trigger,
    pub target: CommandTemplate,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MidiLearn {
    pub bindings: Vec<Binding>,
    #[serde(skip)]
    armed: Option<CommandTemplate>,
}

impl MidiLearn {
    pub fn new() -> Self {
        Self::default()
    }

    /// Capture the next suitable message for `target`.
    pub fn arm(&mut self, target: CommandTemplate) {
        self.armed = Some(target);
    }
    pub fn cancel(&mut self) {
        self.armed = None;
    }
    pub fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    /// Feed a raw message. If armed, learns a binding (replacing any binding on
    /// the same trigger) and returns it; the message is then consumed.
    /// Otherwise returns the commands produced by existing bindings.
    pub fn feed(&mut self, bytes: &[u8]) -> (Option<Binding>, Vec<Command>) {
        let Some((trigger, value)) = Trigger::parse(bytes) else {
            return (None, vec![]);
        };
        if let Some(target) = self.armed.as_ref() {
            // For button-like targets wait for the press, ignore the release.
            if value == 0.0 && !matches!(trigger, Trigger::PitchBend { .. } | Trigger::Cc { .. }) {
                return (None, vec![]);
            }
            let b = Binding {
                trigger,
                target: target.clone(),
            };
            self.armed = None;
            self.bindings.retain(|x| x.trigger != trigger);
            self.bindings.push(b.clone());
            return (Some(b), vec![]);
        }
        let cmds = self
            .bindings
            .iter()
            .filter(|b| b.trigger == trigger)
            .filter_map(|b| b.target.instantiate(value))
            .collect();
        (None, cmds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ld_core::new_id;

    #[test]
    fn parse_messages() {
        assert_eq!(
            Trigger::parse(&[0x92, 60, 127]),
            Some((
                Trigger::Note {
                    channel: 2,
                    note: 60
                },
                1.0
            ))
        );
        assert_eq!(
            Trigger::parse(&[0x92, 60, 0]),
            Some((
                Trigger::Note {
                    channel: 2,
                    note: 60
                },
                0.0
            ))
        );
        assert_eq!(
            Trigger::parse(&[0x82, 60, 40]),
            Some((
                Trigger::Note {
                    channel: 2,
                    note: 60
                },
                0.0
            ))
        );
        assert_eq!(
            Trigger::parse(&[0xB0, 7, 127]),
            Some((
                Trigger::Cc {
                    channel: 0,
                    controller: 7
                },
                1.0
            ))
        );
        assert_eq!(
            Trigger::parse(&[0xE1, 0x7F, 0x7F]),
            Some((Trigger::PitchBend { channel: 1 }, 1.0))
        );
        assert_eq!(Trigger::parse(&[0xF8]), None);
        assert_eq!(Trigger::parse(&[0xF0, 1, 0xF7]), None);
        assert_eq!(Trigger::parse(&[]), None);
    }

    #[test]
    fn learn_then_use() {
        let frame = new_id();
        let cue = new_id();
        let mut l = MidiLearn::new();
        assert_eq!(l.feed(&[0xB0, 7, 64]), (None, vec![]));
        l.arm(CommandTemplate::FrameLevel(frame));
        let (b, c) = l.feed(&[0xB0, 7, 127]);
        assert!(b.is_some() && c.is_empty());
        assert!(!l.is_armed());
        l.arm(CommandTemplate::ActivateCue(cue));
        // release ignored while armed
        assert_eq!(l.feed(&[0x90, 36, 0]), (None, vec![]));
        assert!(l.is_armed());
        l.feed(&[0x90, 36, 100]);
        let (_, c) = l.feed(&[0xB0, 7, 0]);
        assert_eq!(c, vec![Command::SetFrameLevel { frame, level: 0.0 }]);
        let (_, c) = l.feed(&[0x90, 36, 100]);
        assert_eq!(c, vec![Command::ActivateCue { cue }]);
        let (_, c) = l.feed(&[0x80, 36, 0]);
        assert!(c.is_empty());
    }

    #[test]
    fn relearn_replaces_and_serde() {
        let a = new_id();
        let b = new_id();
        let mut l = MidiLearn::new();
        l.arm(CommandTemplate::FlashCue(a));
        l.feed(&[0x90, 1, 127]);
        l.arm(CommandTemplate::FlashCue(b));
        l.feed(&[0x90, 1, 127]);
        assert_eq!(l.bindings.len(), 1);
        let (_, c) = l.feed(&[0x90, 1, 127]);
        assert_eq!(c, vec![Command::FlashCue { cue: b, on: true }]);
        let (_, c) = l.feed(&[0x80, 1, 0]);
        assert_eq!(c, vec![Command::FlashCue { cue: b, on: false }]);
        let json = serde_json::to_string(&l).unwrap();
        let back: MidiLearn = serde_json::from_str(&json).unwrap();
        assert_eq!(back.bindings, l.bindings);
    }

    #[test]
    fn templates() {
        let f = new_id();
        assert_eq!(
            CommandTemplate::FrameSpeed { frame: f, max: 4.0 }.instantiate(0.5),
            Some(Command::SetFrameSpeed {
                frame: f,
                speed: 2.0
            })
        );
        assert_eq!(
            CommandTemplate::Blackout.instantiate(0.0),
            Some(Command::SetBlackout(false))
        );
        assert_eq!(CommandTemplate::TapTempo.instantiate(0.0), None);
    }
}
