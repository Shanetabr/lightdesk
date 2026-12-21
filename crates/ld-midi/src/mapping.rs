//! SurfaceEvent -> ld_core::Command.

use std::collections::HashMap;

use ld_core::{Command, EngineState, Frame, Id, Project};

use crate::protocol::{ButtonKind, SurfaceEvent, Transport, MASTER};

/// Speed change per encoder detent.
pub const SPEED_STEP: f32 = 0.02;
pub const MAX_SPEED: f32 = 4.0;

/// Tracks which page/bank the surface shows and turns events into commands.
///
/// Strip i shows frame `offset + i` of the current page. BANK moves by 8,
/// CHANNEL by 1. REC/SOLO/MUTE rows toggle cue 1/2/3 of the strip's frame;
/// SELECT activates the frame's next cue (cycling, starting at the first).
#[derive(Debug, Clone, Default)]
pub struct SurfaceMapper {
    page: usize,
    offset: usize,
    speeds: HashMap<Id, f32>,
}

impl SurfaceMapper {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn page(&self) -> usize {
        self.page
    }
    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn set_page(&mut self, page: usize) {
        self.page = page;
        self.offset = 0;
    }

    /// Seed the encoder speed cache (e.g. after the UI changed a frame's
    /// speed) so the next encoder turn continues from `speed`.
    pub fn set_frame_speed(&mut self, frame: Id, speed: f32) {
        self.speeds.insert(frame, speed.clamp(0.0, MAX_SPEED));
    }

    /// Forget cached speeds (call after loading a project) so encoders start
    /// from each frame's stored speed again.
    pub fn clear_speeds(&mut self) {
        self.speeds.clear();
    }

    fn frames<'a>(&self, project: &'a Project) -> &'a [Id] {
        project
            .pages
            .get(self.page)
            .map(|p| p.frames.as_slice())
            .unwrap_or(&[])
    }

    /// Frame shown on `strip` (0..8), if any.
    pub fn strip_frame<'a>(&self, project: &'a Project, strip: u8) -> Option<&'a Frame> {
        let id = *self.frames(project).get(self.offset + strip as usize)?;
        project.frame(id)
    }

    fn shift(&mut self, project: &Project, delta: isize, step_limit: bool) {
        let n = self.frames(project).len();
        let max = if step_limit {
            n.saturating_sub(8)
        } else {
            n.saturating_sub(1)
        };
        self.offset = (self.offset as isize + delta).clamp(0, max as isize) as usize;
    }

    pub fn map(
        &mut self,
        ev: SurfaceEvent,
        project: &Project,
        state: &EngineState,
    ) -> Vec<Command> {
        match ev {
            SurfaceEvent::Fader { strip, value } => {
                let value = value.clamp(0.0, 1.0);
                if strip == MASTER {
                    return vec![Command::SetGrandMaster(value)];
                }
                match self.strip_frame(project, strip) {
                    Some(f) => vec![Command::SetFrameLevel {
                        frame: f.id,
                        level: value,
                    }],
                    None => vec![],
                }
            }
            SurfaceEvent::Button {
                kind,
                strip,
                pressed: true,
            } if strip < 8 => {
                let Some(frame) = self.strip_frame(project, strip) else {
                    return vec![];
                };
                match kind {
                    ButtonKind::Select => {
                        if frame.cues.is_empty() {
                            return vec![];
                        }
                        let cur = frame
                            .cues
                            .iter()
                            .position(|c| state.active_cues.contains(c));
                        let next = cur.map_or(0, |i| (i + 1) % frame.cues.len());
                        vec![Command::ActivateCue {
                            cue: frame.cues[next],
                        }]
                    }
                    _ => {
                        let idx = match kind {
                            ButtonKind::Rec => 0,
                            ButtonKind::Solo => 1,
                            _ => 2,
                        };
                        match frame.cues.get(idx) {
                            Some(&cue) if state.active_cues.contains(&cue) => {
                                vec![Command::ReleaseCue { cue }]
                            }
                            Some(&cue) => vec![Command::ActivateCue { cue }],
                            None => vec![],
                        }
                    }
                }
            }
            SurfaceEvent::Encoder { strip, delta } if strip < 8 => {
                let Some(frame) = self.strip_frame(project, strip) else {
                    return vec![];
                };
                let cur = self.speeds.get(&frame.id).copied().unwrap_or(frame.speed);
                let speed = (cur + delta as f32 * SPEED_STEP).clamp(0.0, MAX_SPEED);
                self.speeds.insert(frame.id, speed);
                vec![Command::SetFrameSpeed {
                    frame: frame.id,
                    speed,
                }]
            }
            SurfaceEvent::EncoderPush {
                strip,
                pressed: true,
            } if strip < 8 => {
                // Reset speed to 1.0.
                let Some(frame) = self.strip_frame(project, strip) else {
                    return vec![];
                };
                self.speeds.insert(frame.id, 1.0);
                vec![Command::SetFrameSpeed {
                    frame: frame.id,
                    speed: 1.0,
                }]
            }
            SurfaceEvent::Transport {
                button,
                pressed: true,
            } => {
                match button {
                    Transport::BankLeft => self.shift(project, -8, true),
                    Transport::BankRight => self.shift(project, 8, true),
                    Transport::ChannelLeft => self.shift(project, -1, false),
                    Transport::ChannelRight => self.shift(project, 1, false),
                    _ => {}
                }
                vec![]
            }
            _ => vec![],
        }
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use ld_core::{new_id, Cue, Frame, Id, LivePage, Project, Timing};

    pub fn cue(p: &mut Project, name: &str) -> Id {
        let id = new_id();
        p.cues.push(Cue {
            id,
            name: name.into(),
            number: None,
            presets: vec![],
            values: Default::default(),
            effects: vec![],
            timing: Timing::default(),
            priority: 5,
            move_while_black: true,
            color: None,
        });
        id
    }

    /// `n` frames each with 3 cues on one page.
    pub fn project(n: usize) -> Project {
        let mut p = Project::new("t");
        let mut frames = vec![];
        for i in 0..n {
            let cues = (0..3).map(|j| cue(&mut p, &format!("c{i}{j}"))).collect();
            let id = new_id();
            p.frames.push(Frame {
                id,
                name: format!("Frame {i}"),
                cues,
                level: 1.0,
                speed: 1.0,
            });
            frames.push(id);
        }
        p.pages.push(LivePage {
            id: new_id(),
            name: "P".into(),
            frames,
        });
        p
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::project;
    use super::*;

    fn btn(kind: ButtonKind, strip: u8) -> SurfaceEvent {
        SurfaceEvent::Button {
            kind,
            strip,
            pressed: true,
        }
    }

    #[test]
    fn faders() {
        let p = project(3);
        let mut m = SurfaceMapper::new();
        let s = EngineState::default();
        let cmds = m.map(
            SurfaceEvent::Fader {
                strip: 1,
                value: 0.5,
            },
            &p,
            &s,
        );
        assert_eq!(
            cmds,
            vec![Command::SetFrameLevel {
                frame: p.frames[1].id,
                level: 0.5
            }]
        );
        assert!(m
            .map(
                SurfaceEvent::Fader {
                    strip: 5,
                    value: 0.5
                },
                &p,
                &s
            )
            .is_empty());
        assert_eq!(
            m.map(
                SurfaceEvent::Fader {
                    strip: 8,
                    value: 0.25
                },
                &p,
                &s
            ),
            vec![Command::SetGrandMaster(0.25)]
        );
    }

    #[test]
    fn cue_rows_toggle() {
        let p = project(2);
        let mut m = SurfaceMapper::new();
        let mut s = EngineState::default();
        let f = &p.frames[0];
        assert_eq!(
            m.map(btn(ButtonKind::Solo, 0), &p, &s),
            vec![Command::ActivateCue { cue: f.cues[1] }]
        );
        s.active_cues.push(f.cues[1]);
        assert_eq!(
            m.map(btn(ButtonKind::Solo, 0), &p, &s),
            vec![Command::ReleaseCue { cue: f.cues[1] }]
        );
        assert_eq!(
            m.map(btn(ButtonKind::Mute, 0), &p, &s),
            vec![Command::ActivateCue { cue: f.cues[2] }]
        );
        assert!(m.map(btn(ButtonKind::Rec, 4), &p, &s).is_empty());
        let rel = SurfaceEvent::Button {
            kind: ButtonKind::Rec,
            strip: 0,
            pressed: false,
        };
        assert!(m.map(rel, &p, &s).is_empty());
    }

    #[test]
    fn select_cycles() {
        let p = project(1);
        let mut m = SurfaceMapper::new();
        let mut s = EngineState::default();
        let c = &p.frames[0].cues;
        assert_eq!(
            m.map(btn(ButtonKind::Select, 0), &p, &s),
            vec![Command::ActivateCue { cue: c[0] }]
        );
        s.active_cues = vec![c[0]];
        assert_eq!(
            m.map(btn(ButtonKind::Select, 0), &p, &s),
            vec![Command::ActivateCue { cue: c[1] }]
        );
        s.active_cues = vec![c[2]];
        assert_eq!(
            m.map(btn(ButtonKind::Select, 0), &p, &s),
            vec![Command::ActivateCue { cue: c[0] }]
        );
    }

    #[test]
    fn encoder_speed_accumulates_and_clamps() {
        let p = project(1);
        let mut m = SurfaceMapper::new();
        let s = EngineState::default();
        let id = p.frames[0].id;
        let c = m.map(SurfaceEvent::Encoder { strip: 0, delta: 5 }, &p, &s);
        let Command::SetFrameSpeed { frame, speed } = c[0].clone() else {
            panic!()
        };
        assert_eq!(frame, id);
        assert!((speed - 1.1).abs() < 1e-5);
        let c = m.map(
            SurfaceEvent::Encoder {
                strip: 0,
                delta: -63,
            },
            &p,
            &s,
        );
        let Command::SetFrameSpeed { speed, .. } = c[0].clone() else {
            panic!()
        };
        assert_eq!(speed, 0.0);
        let c = m.map(
            SurfaceEvent::EncoderPush {
                strip: 0,
                pressed: true,
            },
            &p,
            &s,
        );
        assert_eq!(
            c,
            vec![Command::SetFrameSpeed {
                frame: id,
                speed: 1.0
            }]
        );
    }

    #[test]
    fn speed_cache_seed_and_clear() {
        let p = project(1);
        let mut m = SurfaceMapper::new();
        let s = EngineState::default();
        let id = p.frames[0].id;
        m.set_frame_speed(id, 2.0);
        let c = m.map(SurfaceEvent::Encoder { strip: 0, delta: 1 }, &p, &s);
        let Command::SetFrameSpeed { speed, .. } = c[0] else {
            panic!()
        };
        assert!((speed - 2.02).abs() < 1e-5);
        m.clear_speeds();
        let c = m.map(
            SurfaceEvent::Encoder {
                strip: 0,
                delta: -1,
            },
            &p,
            &s,
        );
        let Command::SetFrameSpeed { speed, .. } = c[0] else {
            panic!()
        };
        assert!((speed - 0.98).abs() < 1e-5);
    }

    #[test]
    fn master_touch_and_jog_do_nothing_and_page_switch_resets_bank() {
        let mut p = project(10);
        let mut m = SurfaceMapper::new();
        let s = EngineState::default();
        assert!(m.map(SurfaceEvent::Jog { delta: 3 }, &p, &s).is_empty());
        assert!(m
            .map(
                SurfaceEvent::FaderTouch {
                    strip: 0,
                    touched: true
                },
                &p,
                &s
            )
            .is_empty());
        m.map(
            SurfaceEvent::Transport {
                button: Transport::BankRight,
                pressed: true,
            },
            &p,
            &s,
        );
        assert_eq!(m.offset(), 2);
        p.pages.push(ld_core::LivePage {
            id: ld_core::new_id(),
            name: "Q".into(),
            frames: vec![],
        });
        m.set_page(1);
        assert_eq!(m.offset(), 0);
        assert!(m
            .map(
                SurfaceEvent::Fader {
                    strip: 0,
                    value: 0.5
                },
                &p,
                &s
            )
            .is_empty());
        // Missing page is safe too.
        m.set_page(9);
        assert!(m
            .map(
                SurfaceEvent::Button {
                    kind: ButtonKind::Rec,
                    strip: 0,
                    pressed: true
                },
                &p,
                &s
            )
            .is_empty());
    }

    #[test]
    fn banking() {
        let p = project(20);
        let mut m = SurfaceMapper::new();
        let s = EngineState::default();
        let tr = |b| SurfaceEvent::Transport {
            button: b,
            pressed: true,
        };
        m.map(tr(Transport::BankRight), &p, &s);
        assert_eq!(m.offset(), 8);
        m.map(tr(Transport::BankRight), &p, &s);
        m.map(tr(Transport::BankRight), &p, &s);
        assert_eq!(m.offset(), 12); // clamped so last bank is full
        m.map(tr(Transport::ChannelLeft), &p, &s);
        assert_eq!(m.offset(), 11);
        let c = m.map(
            SurfaceEvent::Fader {
                strip: 0,
                value: 1.0,
            },
            &p,
            &s,
        );
        assert_eq!(
            c,
            vec![Command::SetFrameLevel {
                frame: p.frames[11].id,
                level: 1.0
            }]
        );
        m.map(tr(Transport::BankLeft), &p, &s);
        m.map(tr(Transport::BankLeft), &p, &s);
        assert_eq!(m.offset(), 0);
    }

    #[test]
    fn empty_project_is_safe() {
        let p = Project::new("e");
        let mut m = SurfaceMapper::new();
        let s = EngineState::default();
        assert!(m.map(btn(ButtonKind::Select, 0), &p, &s).is_empty());
        assert!(m
            .map(SurfaceEvent::Encoder { strip: 0, delta: 1 }, &p, &s)
            .is_empty());
    }
}
