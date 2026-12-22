//! Pure UI logic: selection rules and repaint decisions.

use std::time::Duration;

use ld_core::{EngineState, Id, PreviewSource, VizFrame};

/// Click on the plot: plain click selects only the hit fixture (or clears
/// on empty space); shift-click toggles the hit fixture and never clears.
pub fn apply_click(sel: &mut Vec<Id>, hit: Option<Id>, shift: bool) {
    match (hit, shift) {
        (Some(id), false) => {
            sel.clear();
            sel.push(id);
        }
        (Some(id), true) => {
            if let Some(i) = sel.iter().position(|s| *s == id) {
                sel.remove(i);
            } else {
                sel.push(id);
            }
        }
        (None, false) => sel.clear(),
        (None, true) => {}
    }
}

/// Drag-box: replaces the selection, or adds to it with shift.
pub fn apply_box(sel: &mut Vec<Id>, boxed: &[Id], shift: bool) {
    if !shift {
        sel.clear();
    }
    for id in boxed {
        if !sel.contains(id) {
            sel.push(*id);
        }
    }
}

/// Did anything the operator can see change? Ignores counters that move
/// every tick (tick, frames sent, jitter) so an idle show causes no repaint.
pub fn state_visibly_changed(a: &EngineState, b: &EngineState) -> bool {
    a.active_cues != b.active_cues
        || a.cue_progress != b.cue_progress
        || a.frame_levels != b.frame_levels
        || a.grand_master != b.grand_master
        || a.bpm != b.bpm
        || a.blind != b.blind
        || a.freeze != b.freeze
        || a.blackout != b.blackout
        || a.output_status.len() != b.output_status.len()
        || a.output_status
            .iter()
            .zip(&b.output_status)
            .any(|(x, y)| x.connected != y.connected || x.name != y.name)
}

pub fn viz_visibly_changed(a: Option<&VizFrame>, b: Option<&VizFrame>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.source != b.source || a.fixtures != b.fixtures,
        (None, None) => false,
        _ => true,
    }
}

/// Any cue still fading?
pub fn fades_running(s: &EngineState) -> bool {
    s.cue_progress.iter().any(|(_, p)| *p < 1.0)
}

/// Animation repaint rate while something moves (~30 fps).
pub const ACTIVE_REPAINT: Duration = Duration::from_millis(33);
/// Slow poll while idle: catches cuelist follows, output reconnects and a
/// visualizer exiting, at ~1 cheap frame per second.
pub const IDLE_REPAINT: Duration = Duration::from_millis(1000);

pub fn next_repaint(state: &EngineState, preview: PreviewSource, changed: bool) -> Duration {
    let playing = match preview {
        PreviewSource::Live => state.live_effects_running,
        PreviewSource::Blind => state.blind_effects_running,
    };
    if changed || playing || fades_running(state) {
        ACTIVE_REPAINT
    } else {
        IDLE_REPAINT
    }
}

/// Range the BPM field accepts from the operator.
pub const BPM_RANGE: std::ops::RangeInclusive<f32> = 20.0..=300.0;

/// Validate an operator BPM edit: returns the value to send, or None if it
/// is out of range, non-finite, or not actually a change. Guards against
/// widgets reporting a "change" that is only a clamp of a stale value.
pub fn bpm_edit(old: f32, new: f32) -> Option<f32> {
    (new.is_finite() && BPM_RANGE.contains(&new) && new != old).then_some(new)
}

/// BPM display text.
pub fn fmt_bpm(bpm: f32) -> String {
    if bpm.is_finite() && bpm > 0.0 {
        format!("{bpm:.1}")
    } else {
        "--".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ld_core::{new_id, FixtureVizState, OutputStatus, PreviewSource};

    #[test]
    fn click_rules() {
        let (a, b) = (new_id(), new_id());
        let mut sel = vec![];
        apply_click(&mut sel, Some(a), false);
        assert_eq!(sel, vec![a]);
        apply_click(&mut sel, Some(b), true);
        assert_eq!(sel, vec![a, b]);
        apply_click(&mut sel, Some(a), true);
        assert_eq!(sel, vec![b]);
        apply_click(&mut sel, None, true);
        assert_eq!(sel, vec![b]);
        apply_click(&mut sel, Some(a), false);
        assert_eq!(sel, vec![a]);
        apply_click(&mut sel, None, false);
        assert!(sel.is_empty());
    }

    #[test]
    fn box_rules() {
        let (a, b, c) = (new_id(), new_id(), new_id());
        let mut sel = vec![a];
        apply_box(&mut sel, &[b, c], false);
        assert_eq!(sel, vec![b, c]);
        apply_box(&mut sel, &[a, b], true);
        assert_eq!(sel, vec![b, c, a]);
    }

    #[test]
    fn counters_do_not_trigger_repaint() {
        let mut a = EngineState {
            output_status: vec![OutputStatus {
                universe: 0,
                name: "x".into(),
                connected: true,
                frames_sent: 1,
            }],
            ..Default::default()
        };
        let mut b = a.clone();
        b.tick = 99;
        b.tick_jitter_us = 500;
        b.output_status[0].frames_sent = 1000;
        assert!(!state_visibly_changed(&a, &b));
        b.output_status[0].connected = false;
        assert!(state_visibly_changed(&a, &b));
        a.grand_master = 0.5;
        assert!(state_visibly_changed(
            &a,
            &EngineState {
                grand_master: 0.25,
                ..a.clone()
            }
        ));
    }

    #[test]
    fn viz_change_ignores_time() {
        let fx = FixtureVizState {
            fixture: new_id(),
            intensity: 1.0,
            rgb: [1.0, 0.0, 0.0],
            pan: 0.5,
            tilt: 0.5,
            zoom: 0.0,
            gobo: 0.0,
            strobe_hz: 0.0,
        };
        let a = VizFrame {
            source: PreviewSource::Live,
            tick: 1,
            time: 0.1,
            fixtures: vec![fx.clone()],
        };
        let mut b = VizFrame {
            tick: 2,
            time: 0.2,
            ..a.clone()
        };
        assert!(!viz_visibly_changed(Some(&a), Some(&b)));
        b.fixtures[0].intensity = 0.5;
        assert!(viz_visibly_changed(Some(&a), Some(&b)));
        assert!(viz_visibly_changed(None, Some(&a)));
        assert!(!viz_visibly_changed(None, None));
    }

    #[test]
    fn duplicate_snapshot_during_chorus_keeps_preview_awake() {
        let project: ld_core::Project =
            serde_json::from_str(include_str!("../../../examples/Chorus-Drift.ldshow")).unwrap();
        let cue = project.cues[0].id;
        let mut core = ld_engine::core::Core::new(project, &[]);
        core.apply(ld_core::Command::ActivateCue { cue }, 0.0);
        for tick in 0..=220 {
            core.tick(tick as f64 / 44.0);
        }
        let mut s = EngineState::default();
        core.fill_state(&mut s);
        assert_eq!(s.cue_progress, vec![(cue, 1.0)]);
        let before = core.viz(PreviewSource::Live).to_vec();
        // A pointer event can redraw the same snapshot before the next tick.
        let delay = next_repaint(&s, PreviewSource::Live, false);
        core.tick(5.0 + 1.0 / 44.0);
        assert_ne!(before, core.viz(PreviewSource::Live));
        assert_eq!(delay, ACTIVE_REPAINT);
        // Simulate a redundant repaint on every tick for a full minute.
        for tick in 222..=2861 {
            core.tick(tick as f64 / 44.0);
            core.fill_state(&mut s);
            assert_eq!(next_repaint(&s, PreviewSource::Live, false), ACTIVE_REPAINT);
        }
    }

    #[test]
    fn repaint_policy() {
        let mut s = EngineState::default();
        assert!(!fades_running(&s));
        s.cue_progress.push((new_id(), 0.4));
        assert!(fades_running(&s));
        assert_eq!(next_repaint(&s, PreviewSource::Live, false), ACTIVE_REPAINT);
        s.cue_progress[0].1 = 1.0;
        assert_eq!(next_repaint(&s, PreviewSource::Live, true), ACTIVE_REPAINT);
        assert_eq!(next_repaint(&s, PreviewSource::Live, false), IDLE_REPAINT);
        s.blind_effects_running = true;
        assert_eq!(next_repaint(&s, PreviewSource::Live, false), IDLE_REPAINT);
        assert_eq!(
            next_repaint(&s, PreviewSource::Blind, false),
            ACTIVE_REPAINT
        );
    }

    #[test]
    fn bpm_edit_rejects_clamps_and_garbage() {
        assert_eq!(bpm_edit(120.0, 121.5), Some(121.5));
        assert_eq!(bpm_edit(120.0, 120.0), None);
        assert_eq!(
            bpm_edit(0.0, 0.0),
            None,
            "pre-tick default must not be sent"
        );
        assert_eq!(bpm_edit(120.0, 10.0), None);
        assert_eq!(bpm_edit(120.0, 301.0), None);
        assert_eq!(bpm_edit(120.0, f32::NAN), None);
        assert_eq!(bpm_edit(0.0, 20.0), Some(20.0));
    }

    #[test]
    fn bpm_text() {
        assert_eq!(fmt_bpm(120.0), "120.0");
        assert_eq!(fmt_bpm(0.0), "--");
        assert_eq!(fmt_bpm(f32::NAN), "--");
    }
}
