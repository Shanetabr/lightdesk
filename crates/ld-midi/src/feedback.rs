//! EngineState -> outgoing MIDI (motor faders, LEDs, scribble strips),
//! diffed against what was last sent.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ld_core::{EngineState, Project};

use crate::mapping::SurfaceMapper;
use crate::protocol::{
    encode_fader, encode_led, encode_scribble, fader_raw, fit7, ButtonKind, Led, SurfaceEvent,
    MASTER,
};

/// Minimum spacing between fader update batches (<= 50 Hz).
pub const FADER_INTERVAL: Duration = Duration::from_millis(20);

/// After the operator lets go of a fader, keep the motor still this long so
/// the engine can catch up with the last surface value (avoids the fader
/// snapping back to a stale level for one frame).
pub const TOUCH_RELEASE_HOLD: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct Feedback {
    faders: [Option<u16>; 9],
    touched: [bool; 9],
    /// Released since the last `build`; the hold starts at that build's `now`.
    release_pending: [bool; 9],
    hold_until: [Option<Instant>; 9],
    last_fader_batch: Option<Instant>,
    leds: HashMap<u8, Led>,
    scribble: [Option<(String, String)>; 8],
}

impl Feedback {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget what was sent (call after reconnecting) so everything is resent.
    pub fn reset(&mut self) {
        let touched = self.touched;
        *self = Self::default();
        self.touched = touched;
        // Holds are cleared: after a reconnect the engine value is the truth.
    }

    /// Feed every surface event here so fader touch and operator moves are
    /// tracked. After a touch is released the motor stays put for
    /// [`TOUCH_RELEASE_HOLD`], then the normal diff resyncs it to the engine.
    pub fn observe(&mut self, ev: &SurfaceEvent) {
        if let SurfaceEvent::FaderTouch { strip, touched } = *ev {
            let s = strip as usize;
            if s > MASTER as usize {
                return;
            }
            let was = self.touched[s];
            self.touched[s] = touched;
            if was && !touched {
                self.release_pending[s] = true;
            } else if touched {
                self.release_pending[s] = false;
                self.hold_until[s] = None;
            }
        }
        if let SurfaceEvent::Fader { strip, value } = *ev {
            // The surface itself is the source of truth for this position.
            if let Some(slot) = self.faders.get_mut(strip as usize) {
                *slot = Some(fader_raw(value));
            }
        }
    }

    pub fn is_touched(&self, strip: u8) -> bool {
        self.touched.get(strip as usize).copied().unwrap_or(false)
    }

    /// Build the messages needed to bring the surface in line with the engine.
    pub fn build(
        &mut self,
        state: &EngineState,
        project: &Project,
        mapper: &SurfaceMapper,
        now: Instant,
    ) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = vec![];

        // Scribble strips and LEDs (not rate limited; only on change).
        for strip in 0..8u8 {
            let frame = mapper.strip_frame(project, strip);
            let active_idx =
                frame.and_then(|f| f.cues.iter().position(|c| state.active_cues.contains(c)));
            let top = frame.map(|f| fit7(&f.name)).unwrap_or_else(|| fit7(""));
            let bottom = match (frame, active_idx) {
                (Some(f), Some(i)) => project
                    .cue(f.cues[i])
                    .map(|c| fit7(&c.name))
                    .unwrap_or_else(|| fit7("")),
                _ => fit7(""),
            };
            let want = (top, bottom);
            let slot = &mut self.scribble[strip as usize];
            if slot.as_ref() != Some(&want) {
                // Send only the row that changed (both on first send).
                let (ot, ob) = slot.clone().unzip();
                if ot.as_ref() != Some(&want.0) {
                    out.push(encode_scribble(strip, 0, &want.0));
                }
                if ob.as_ref() != Some(&want.1) {
                    out.push(encode_scribble(strip, 1, &want.1));
                }
                *slot = Some(want);
            }

            for (kind, idx) in [
                (ButtonKind::Rec, 0usize),
                (ButtonKind::Solo, 1),
                (ButtonKind::Mute, 2),
            ] {
                let on = matches!((frame, active_idx), (Some(_), Some(a)) if a == idx);
                self.led(
                    &mut out,
                    kind.note(strip),
                    if on { Led::On } else { Led::Off },
                );
            }
            let sel = if active_idx.is_some() {
                Led::On
            } else {
                Led::Off
            };
            self.led(&mut out, ButtonKind::Select.note(strip), sel);
        }

        // Faders, rate limited with touch suppression.
        let due = self
            .last_fader_batch
            .is_none_or(|t| now.duration_since(t) >= FADER_INTERVAL);
        if due {
            let mut sent = false;
            for strip in 0..=MASTER {
                let i = strip as usize;
                if self.release_pending[i] {
                    self.release_pending[i] = false;
                    self.hold_until[i] = Some(now + TOUCH_RELEASE_HOLD);
                }
                if self.touched[i] || self.hold_until[i].is_some_and(|t| now < t) {
                    continue;
                }
                self.hold_until[i] = None;
                let level = if strip == MASTER {
                    state.grand_master
                } else {
                    match mapper.strip_frame(project, strip) {
                        Some(f) => state
                            .frame_levels
                            .iter()
                            .find(|(id, _)| *id == f.id)
                            .map(|(_, l)| *l)
                            .unwrap_or(f.level),
                        None => 0.0,
                    }
                };
                let raw = fader_raw(level);
                if self.faders[strip as usize] != Some(raw) {
                    self.faders[strip as usize] = Some(raw);
                    out.push(encode_fader(strip, level).to_vec());
                    sent = true;
                }
            }
            if sent {
                self.last_fader_batch = Some(now);
            }
        }
        out
    }

    fn led(&mut self, out: &mut Vec<Vec<u8>>, note: u8, led: Led) {
        if self.leds.get(&note) != Some(&led) {
            self.leds.insert(note, led);
            out.push(encode_led(note, led).to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::testutil::project;

    fn faders(msgs: &[Vec<u8>]) -> Vec<&Vec<u8>> {
        msgs.iter().filter(|m| m[0] & 0xF0 == 0xE0).collect()
    }

    #[test]
    fn first_build_sends_everything_second_nothing() {
        let p = project(2);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let s = EngineState::default();
        let t = Instant::now();
        let a = fb.build(&s, &p, &m, t);
        // 8 strips * (2 scribble + 4 leds) + faders for frames 0,1 (level 1.0) ; others 0.0, master 0.0
        assert_eq!(a.iter().filter(|m| m[0] == 0xF0).count(), 16);
        assert_eq!(a.iter().filter(|m| m[0] == 0x90).count(), 32);
        assert_eq!(faders(&a).len(), 9);
        let b = fb.build(&s, &p, &m, t + Duration::from_secs(1));
        assert!(b.is_empty(), "{b:?}");
    }

    #[test]
    fn led_follows_active_cue() {
        let p = project(1);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        s.active_cues = vec![p.frames[0].cues[1]];
        let out = fb.build(&s, &p, &m, t);
        assert!(out.contains(&vec![0x90, ButtonKind::Solo.note(0), 0x7F]));
        assert!(out.contains(&vec![0x90, ButtonKind::Select.note(0), 0x7F]));
        // Bottom scribble row shows cue name, top unchanged.
        let scribbles: Vec<_> = out.iter().filter(|m| m[0] == 0xF0).collect();
        assert_eq!(scribbles.len(), 1);
        assert_eq!(scribbles[0][7], b'c');
        assert_eq!(scribbles[0][6], 0x38);
        s.active_cues = vec![p.frames[0].cues[2]];
        let out = fb.build(&s, &p, &m, t);
        assert!(out.contains(&vec![0x90, ButtonKind::Solo.note(0), 0x00]));
        assert!(out.contains(&vec![0x90, ButtonKind::Mute.note(0), 0x7F]));
    }

    #[test]
    fn fader_rate_limited_and_coalesced() {
        let p = project(1);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        s.frame_levels = vec![(p.frames[0].id, 0.5)];
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_millis(5))).is_empty());
        s.frame_levels = vec![(p.frames[0].id, 0.6)];
        let out = fb.build(&s, &p, &m, t + Duration::from_millis(25));
        let f = faders(&out);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0][0], 0xE0);
        assert_eq!(decode_val(f[0]), fader_raw(0.6));
        // Another change too soon is held back.
        s.frame_levels = vec![(p.frames[0].id, 0.7)];
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_millis(30))).is_empty());
        assert_eq!(
            faders(&fb.build(&s, &p, &m, t + Duration::from_millis(50))).len(),
            1
        );
    }

    fn decode_val(m: &[u8]) -> u16 {
        (m[2] as u16) << 7 | m[1] as u16
    }

    #[test]
    fn touch_suppresses_and_resyncs() {
        let p = project(1);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: true,
        });
        assert!(fb.is_touched(0));
        s.frame_levels = vec![(p.frames[0].id, 0.3)];
        s.grand_master = 0.9;
        let out = fb.build(&s, &p, &m, t + Duration::from_secs(1));
        let f = faders(&out);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0][0], 0xE8); // master only
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: false,
        });
        assert!(!fb.is_touched(0));
        // Held still right after release...
        let t2 = t + Duration::from_secs(2);
        assert!(faders(&fb.build(&s, &p, &m, t2)).is_empty());
        assert!(faders(&fb.build(&s, &p, &m, t2 + Duration::from_millis(100))).is_empty());
        // ...then resynced to the engine value.
        let out = fb.build(&s, &p, &m, t2 + TOUCH_RELEASE_HOLD);
        let f = faders(&out);
        assert_eq!(f.len(), 1);
        assert_eq!(decode_val(f[0]), fader_raw(0.3));
    }

    #[test]
    fn release_does_not_snap_back_when_engine_agrees() {
        let p = project(1);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: true,
        });
        fb.observe(&SurfaceEvent::Fader {
            strip: 0,
            value: 0.42,
        });
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: false,
        });
        // Engine still shows the old level for a moment (stale snapshot).
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_millis(30))).is_empty());
        // Engine catches up before the hold expires: nothing is ever sent.
        s.frame_levels = vec![(p.frames[0].id, 0.42)];
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_millis(60))).is_empty());
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_secs(1))).is_empty());
    }

    #[test]
    fn retouch_during_hold_keeps_suppressing() {
        let p = project(1);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: true,
        });
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: false,
        });
        fb.build(&s, &p, &m, t + Duration::from_millis(30));
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 0,
            touched: true,
        });
        s.frame_levels = vec![(p.frames[0].id, 0.2)];
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_secs(5))).is_empty());
    }

    #[test]
    fn out_of_range_touch_is_ignored() {
        let mut fb = Feedback::new();
        fb.observe(&SurfaceEvent::FaderTouch {
            strip: 200,
            touched: true,
        });
        assert!(!fb.is_touched(MASTER));
        assert!(!fb.is_touched(200));
    }

    #[test]
    fn master_follows_grand_master() {
        let p = project(0);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        s.grand_master = 0.75;
        let out = fb.build(&s, &p, &m, t + Duration::from_millis(20));
        assert_eq!(faders(&out), vec![&encode_fader(MASTER, 0.75).to_vec()]);
    }

    #[test]
    fn operator_moves_not_echoed() {
        let p = project(1);
        let m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let mut s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        fb.observe(&SurfaceEvent::Fader {
            strip: 0,
            value: 0.4,
        });
        s.frame_levels = vec![(p.frames[0].id, 0.4)];
        assert!(faders(&fb.build(&s, &p, &m, t + Duration::from_secs(1))).is_empty());
    }

    #[test]
    fn reset_resends_and_bank_change_rescribbles() {
        let p = project(12);
        let mut m = SurfaceMapper::new();
        let mut fb = Feedback::new();
        let s = EngineState::default();
        let t = Instant::now();
        fb.build(&s, &p, &m, t);
        m.map(
            SurfaceEvent::Transport {
                button: crate::protocol::Transport::BankRight,
                pressed: true,
            },
            &p,
            &s,
        );
        let out = fb.build(&s, &p, &m, t + Duration::from_secs(1));
        // frames 8..11 now present, strips 4..7 now empty: scribble top changes on all 8.
        assert_eq!(out.iter().filter(|m| m[0] == 0xF0).count(), 8);
        fb.reset();
        let out = fb.build(&s, &p, &m, t + Duration::from_secs(2));
        assert!(!out.is_empty());
    }
}
