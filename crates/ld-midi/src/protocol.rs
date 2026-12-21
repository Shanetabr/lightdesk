//! Pure Mackie Control Universal (MCU) protocol for the Behringer X-Touch
//! (full size, MC mode). No I/O.

/// Strip index used for the master fader.
pub const MASTER: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ButtonKind {
    Rec,
    Solo,
    Mute,
    Select,
}

impl ButtonKind {
    pub const ALL: [ButtonKind; 4] = [
        ButtonKind::Rec,
        ButtonKind::Solo,
        ButtonKind::Mute,
        ButtonKind::Select,
    ];

    /// MCU note number for this button on `strip` (0..8). Also the LED note.
    pub fn note(self, strip: u8) -> u8 {
        let row = match self {
            ButtonKind::Rec => 0,
            ButtonKind::Solo => 1,
            ButtonKind::Mute => 2,
            ButtonKind::Select => 3,
        };
        row * 8 + (strip & 7)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transport {
    BankLeft,
    BankRight,
    ChannelLeft,
    ChannelRight,
    Flip,
    Cycle,
    Rewind,
    FastForward,
    Stop,
    Play,
    Record,
    CursorUp,
    CursorDown,
    CursorLeft,
    CursorRight,
    Zoom,
    Scrub,
}

impl Transport {
    fn from_note(n: u8) -> Option<Self> {
        Some(match n {
            0x2E => Self::BankLeft,
            0x2F => Self::BankRight,
            0x30 => Self::ChannelLeft,
            0x31 => Self::ChannelRight,
            0x32 => Self::Flip,
            0x56 => Self::Cycle,
            0x5B => Self::Rewind,
            0x5C => Self::FastForward,
            0x5D => Self::Stop,
            0x5E => Self::Play,
            0x5F => Self::Record,
            0x60 => Self::CursorUp,
            0x61 => Self::CursorDown,
            0x62 => Self::CursorLeft,
            0x63 => Self::CursorRight,
            0x64 => Self::Zoom,
            0x65 => Self::Scrub,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SurfaceEvent {
    /// strip 0..=7, 8 = master. value 0..=1.
    Fader {
        strip: u8,
        value: f32,
    },
    FaderTouch {
        strip: u8,
        touched: bool,
    },
    Button {
        kind: ButtonKind,
        strip: u8,
        pressed: bool,
    },
    /// Encoder push (V-Select).
    EncoderPush {
        strip: u8,
        pressed: bool,
    },
    Transport {
        button: Transport,
        pressed: bool,
    },
    Encoder {
        strip: u8,
        delta: i8,
    },
    Jog {
        delta: i8,
    },
}

/// Relative encoder value: bit 6 = negative, bits 0..5 = magnitude.
fn relative(v: u8) -> i8 {
    let mag = (v & 0x3F) as i8;
    if v & 0x40 != 0 {
        -mag
    } else {
        mag
    }
}

/// Decode one complete MIDI message. Unknown/irrelevant messages give None.
pub fn decode(bytes: &[u8]) -> Option<SurfaceEvent> {
    let status = *bytes.first()?;
    match status & 0xF0 {
        0xE0 if bytes.len() >= 3 => {
            let strip = status & 0x0F;
            if strip > MASTER {
                return None;
            }
            let raw = ((bytes[2] & 0x7F) as u16) << 7 | (bytes[1] & 0x7F) as u16;
            Some(SurfaceEvent::Fader {
                strip,
                value: raw as f32 / 16383.0,
            })
        }
        0x90 | 0x80 if bytes.len() >= 3 => {
            let note = bytes[1] & 0x7F;
            let pressed = status & 0xF0 == 0x90 && bytes[2] & 0x7F > 0;
            match note {
                0x00..=0x1F => {
                    let kind = ButtonKind::ALL[(note / 8) as usize];
                    Some(SurfaceEvent::Button {
                        kind,
                        strip: note % 8,
                        pressed,
                    })
                }
                0x20..=0x27 => Some(SurfaceEvent::EncoderPush {
                    strip: note - 0x20,
                    pressed,
                }),
                0x68..=0x70 => Some(SurfaceEvent::FaderTouch {
                    strip: note - 0x68,
                    touched: pressed,
                }),
                _ => Transport::from_note(note)
                    .map(|button| SurfaceEvent::Transport { button, pressed }),
            }
        }
        0xB0 if bytes.len() >= 3 => match bytes[1] & 0x7F {
            c @ 0x10..=0x17 => {
                let delta = relative(bytes[2]);
                Some(SurfaceEvent::Encoder {
                    strip: c - 0x10,
                    delta,
                })
            }
            0x3C => Some(SurfaceEvent::Jog {
                delta: relative(bytes[2]),
            }),
            _ => None,
        },
        _ => None,
    }
}

// ---------------------------------------------------------------- encode

/// 14-bit fader position from a 0..=1 value.
pub fn fader_raw(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * 16383.0).round() as u16
}

pub fn encode_fader(strip: u8, value: f32) -> [u8; 3] {
    let raw = fader_raw(value);
    [
        0xE0 | (strip.min(MASTER)),
        (raw & 0x7F) as u8,
        (raw >> 7) as u8,
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Led {
    Off,
    On,
    Blink,
}

pub fn encode_led(note: u8, led: Led) -> [u8; 3] {
    let vel = match led {
        Led::Off => 0x00,
        Led::On => 0x7F,
        Led::Blink => 0x01,
    };
    [0x90, note & 0x7F, vel]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingMode {
    SingleDot = 0,
    BoostCut = 1,
    Wrap = 2,
    Spread = 3,
}

/// LED ring: CC 0x30+strip. `position` 0..=11 (0 = off), `centre_led` lights the bottom dot.
pub fn encode_ring(strip: u8, mode: RingMode, position: u8, centre_led: bool) -> [u8; 3] {
    let v = (position.min(11)) | ((mode as u8) << 4) | if centre_led { 0x40 } else { 0 };
    [0xB0, 0x30 + (strip & 7), v]
}

const MCU_HEADER: [u8; 5] = [0xF0, 0x00, 0x00, 0x66, 0x14];

fn ascii7(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| {
            if (' '..='~').contains(&c) {
                c as u8
            } else {
                b'?'
            }
        })
        .collect()
}

/// Fit text to exactly 7 ASCII cells (truncate / pad with spaces).
pub fn fit7(text: &str) -> String {
    let mut b = ascii7(text);
    b.resize(7, b' ');
    b.truncate(7);
    String::from_utf8_lossy(&b).into_owned()
}

/// Scribble strip text. `row` 0 = top, 1 = bottom. Always 7 characters.
pub fn encode_scribble(strip: u8, row: u8, text: &str) -> Vec<u8> {
    let offset = (row.min(1)) * 0x38 + (strip & 7) * 7;
    let mut m = MCU_HEADER.to_vec();
    m.push(0x12);
    m.push(offset);
    m.extend(fit7(text).bytes());
    m.push(0xF7);
    m
}

/// Scribble strip backlight colours. Values follow the X-Touch convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScribbleColor {
    Off = 0,
    Red = 1,
    Green = 2,
    Yellow = 3,
    Blue = 4,
    Magenta = 5,
    Cyan = 6,
    White = 7,
}

/// Per-strip colour SysEx in the format given in the task spec:
/// `F0 00 20 32 41 4C <strip> <color> F7`.
/// UNCERTAIN: not verified on hardware. The widely documented X-Touch MC-mode
/// form is [`encode_scribble_colors_mcu`] (all 8 strips at once).
pub fn encode_scribble_color(strip: u8, color: ScribbleColor) -> Vec<u8> {
    vec![
        0xF0,
        0x00,
        0x20,
        0x32,
        0x41,
        0x4C,
        strip & 7,
        color as u8,
        0xF7,
    ]
}

/// X-Touch MC-mode colours for all 8 strips: `F0 00 00 66 14 72 c0..c7 F7`.
pub fn encode_scribble_colors_mcu(colors: [ScribbleColor; 8]) -> Vec<u8> {
    let mut m = MCU_HEADER.to_vec();
    m.push(0x72);
    m.extend(colors.iter().map(|c| *c as u8));
    m.push(0xF7);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_decode_extremes() {
        assert_eq!(
            decode(&[0xE0, 0, 0]),
            Some(SurfaceEvent::Fader {
                strip: 0,
                value: 0.0
            })
        );
        assert_eq!(
            decode(&[0xE8, 0x7F, 0x7F]),
            Some(SurfaceEvent::Fader {
                strip: 8,
                value: 1.0
            })
        );
        assert_eq!(decode(&[0xE9, 0, 0]), None);
    }

    #[test]
    fn fader_roundtrip_all_values() {
        for raw in (0..=16383u16).step_by(7) {
            let v = raw as f32 / 16383.0;
            let m = encode_fader(3, v);
            match decode(&m) {
                Some(SurfaceEvent::Fader { strip: 3, value }) => assert!((value - v).abs() < 1e-4),
                o => panic!("{o:?}"),
            }
        }
    }

    #[test]
    fn touch_and_buttons() {
        assert_eq!(
            decode(&[0x90, 0x68, 0x7F]),
            Some(SurfaceEvent::FaderTouch {
                strip: 0,
                touched: true
            })
        );
        assert_eq!(
            decode(&[0x90, 0x70, 0x00]),
            Some(SurfaceEvent::FaderTouch {
                strip: 8,
                touched: false
            })
        );
        assert_eq!(
            decode(&[0x90, 0x00, 0x7F]),
            Some(SurfaceEvent::Button {
                kind: ButtonKind::Rec,
                strip: 0,
                pressed: true
            })
        );
        assert_eq!(
            decode(&[0x90, 0x0A, 0x7F]),
            Some(SurfaceEvent::Button {
                kind: ButtonKind::Solo,
                strip: 2,
                pressed: true
            })
        );
        assert_eq!(
            decode(&[0x90, 0x17, 0x00]),
            Some(SurfaceEvent::Button {
                kind: ButtonKind::Mute,
                strip: 7,
                pressed: false
            })
        );
        assert_eq!(
            decode(&[0x80, 0x1B, 0x40]),
            Some(SurfaceEvent::Button {
                kind: ButtonKind::Select,
                strip: 3,
                pressed: false
            })
        );
        assert_eq!(
            decode(&[0x90, 0x22, 0x7F]),
            Some(SurfaceEvent::EncoderPush {
                strip: 2,
                pressed: true
            })
        );
    }

    #[test]
    fn note_numbers_match_kind() {
        for k in ButtonKind::ALL {
            for s in 0..8 {
                let n = k.note(s);
                assert_eq!(
                    decode(&[0x90, n, 0x7F]),
                    Some(SurfaceEvent::Button {
                        kind: k,
                        strip: s,
                        pressed: true
                    })
                );
            }
        }
    }

    #[test]
    fn transport_and_bank() {
        assert_eq!(
            decode(&[0x90, 0x5E, 0x7F]),
            Some(SurfaceEvent::Transport {
                button: Transport::Play,
                pressed: true
            })
        );
        assert_eq!(
            decode(&[0x90, 0x2F, 0x7F]),
            Some(SurfaceEvent::Transport {
                button: Transport::BankRight,
                pressed: true
            })
        );
        assert_eq!(decode(&[0x90, 0x7E, 0x7F]), None);
    }

    #[test]
    fn encoders_relative() {
        assert_eq!(
            decode(&[0xB0, 0x10, 0x01]),
            Some(SurfaceEvent::Encoder { strip: 0, delta: 1 })
        );
        assert_eq!(
            decode(&[0xB0, 0x13, 0x41]),
            Some(SurfaceEvent::Encoder {
                strip: 3,
                delta: -1
            })
        );
        assert_eq!(
            decode(&[0xB0, 0x17, 0x45]),
            Some(SurfaceEvent::Encoder {
                strip: 7,
                delta: -5
            })
        );
        assert_eq!(
            decode(&[0xB0, 0x3C, 0x03]),
            Some(SurfaceEvent::Jog { delta: 3 })
        );
        assert_eq!(decode(&[0xB0, 0x20, 0x03]), None);
    }

    #[test]
    fn garbage_is_none() {
        assert_eq!(decode(&[]), None);
        assert_eq!(decode(&[0xE0]), None);
        assert_eq!(decode(&[0xF8]), None);
        assert_eq!(decode(&[0xF0, 0x00, 0xF7]), None);
    }

    #[test]
    fn led_encoding() {
        assert_eq!(encode_led(0x18, Led::On), [0x90, 0x18, 0x7F]);
        assert_eq!(encode_led(0x18, Led::Blink), [0x90, 0x18, 0x01]);
        assert_eq!(encode_led(0x18, Led::Off), [0x90, 0x18, 0x00]);
    }

    #[test]
    fn ring_encoding() {
        assert_eq!(encode_ring(2, RingMode::Wrap, 6, false), [0xB0, 0x32, 0x26]);
        assert_eq!(
            encode_ring(0, RingMode::SingleDot, 99, true),
            [0xB0, 0x30, 0x4B]
        );
    }

    #[test]
    fn scribble_encoding() {
        let m = encode_scribble(1, 0, "Haze");
        assert_eq!(&m[..6], &[0xF0, 0, 0, 0x66, 0x14, 0x12]);
        assert_eq!(m[6], 7);
        assert_eq!(&m[7..14], b"Haze   ");
        assert_eq!(*m.last().unwrap(), 0xF7);
        let b = encode_scribble(7, 1, "Long name here é");
        assert_eq!(b[6], 0x38 + 49);
        assert_eq!(&b[7..14], b"Long na");
        assert_eq!(b.len(), 15);
        assert!(m.iter().skip(1).take(m.len() - 2).all(|x| *x < 0x80));
        assert_eq!(&encode_scribble(0, 0, "é")[7..14], b"?      ");
    }

    #[test]
    fn colour_sysex() {
        assert_eq!(
            encode_scribble_color(3, ScribbleColor::Blue),
            vec![0xF0, 0, 0x20, 0x32, 0x41, 0x4C, 3, 4, 0xF7]
        );
        let c = encode_scribble_colors_mcu([ScribbleColor::Red; 8]);
        assert_eq!(c.len(), 15);
        assert_eq!(c[5], 0x72);
    }
}
