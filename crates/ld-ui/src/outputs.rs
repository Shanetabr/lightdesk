//! Building DMX outputs from `Project::outputs`, and USB device matching.

use ld_core::{DmxOutput, NullOutput, OutputConfig, Project};
use ld_dmx::enttec::{UsbDmxDevice, UsbDmxKind};
use ld_persist::{DeviceInfo, DeviceKind};

/// Outputs ready for `EngineHandle::start`, plus human-readable problems.
pub struct BuiltOutputs {
    pub outputs: Vec<(u16, Box<dyn DmxOutput>)>,
    pub errors: Vec<String>,
}

/// A NullOutput with a descriptive name, so the output status shows why a
/// universe is not going anywhere.
struct NamedNull {
    inner: NullOutput,
    name: String,
}

impl DmxOutput for NamedNull {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn send(&mut self, data: &ld_core::Universe) -> Result<(), ld_core::OutputError> {
        self.inner.send(data)
    }
}

fn null(name: impl Into<String>) -> Box<dyn DmxOutput> {
    Box::new(NamedNull {
        inner: NullOutput::default(),
        name: name.into(),
    })
}

/// Universes used by patched fixtures that have no configured output. They
/// still get a NullOutput so the engine computes them (DMX monitor, viz).
pub fn uncovered_universes(project: &Project) -> Vec<u16> {
    let mut u: Vec<u16> = project
        .fixtures
        .iter()
        .map(|f| f.universe)
        .filter(|u| !project.outputs.iter().any(|o| o.universe() == *u))
        .collect();
    u.sort_unstable();
    u.dedup();
    u
}

/// What determines the engine's output set: if this changes between two
/// projects the engine must be restarted (its universes are fixed at start).
pub fn output_key(project: &Project) -> (Vec<OutputConfig>, Vec<u16>) {
    (project.outputs.clone(), uncovered_universes(project))
}

fn open(cfg: &OutputConfig) -> Result<Box<dyn DmxOutput>, ld_core::OutputError> {
    Ok(match cfg {
        OutputConfig::ArtNet {
            target,
            net_universe,
            ..
        } => Box::new(ld_dmx::artnet::ArtNetOutput::new(target, *net_universe)?),
        OutputConfig::Sacn {
            sacn_universe,
            unicast,
            ..
        } => Box::new(ld_dmx::sacn::SacnOutput::new(
            *sacn_universe,
            unicast.as_deref(),
        )?),
        OutputConfig::EnttecUsbPro { serial_number, .. } => Box::new(
            ld_dmx::enttec::EnttecUsbPro::open(serial_number.as_deref())?,
        ),
        OutputConfig::OpenDmx { serial_number, .. } => {
            Box::new(ld_dmx::enttec::OpenDmx::open(serial_number.as_deref())?)
        }
    })
}

pub fn describe(cfg: &OutputConfig) -> String {
    match cfg {
        OutputConfig::ArtNet {
            universe,
            target,
            net_universe,
        } => {
            format!("U{} Art-Net {target} #{net_universe}", universe + 1)
        }
        OutputConfig::Sacn {
            universe,
            sacn_universe,
            unicast,
        } => match unicast {
            Some(ip) => format!("U{} sACN {sacn_universe} -> {ip}", universe + 1),
            None => format!("U{} sACN {sacn_universe} (multicast)", universe + 1),
        },
        OutputConfig::EnttecUsbPro {
            universe,
            serial_number,
        } => {
            format!(
                "U{} Enttec USB Pro {}",
                universe + 1,
                serial_number.as_deref().unwrap_or("(any)")
            )
        }
        OutputConfig::OpenDmx {
            universe,
            serial_number,
        } => {
            format!(
                "U{} Open DMX {}",
                universe + 1,
                serial_number.as_deref().unwrap_or("(any)")
            )
        }
    }
}

/// Open every configured output; failures fall back to a NullOutput so the
/// show still runs. With `disabled`, every universe gets a NullOutput.
pub fn build_outputs(project: &Project, disabled: bool) -> BuiltOutputs {
    let mut outputs: Vec<(u16, Box<dyn DmxOutput>)> = vec![];
    let mut errors = vec![];
    for cfg in &project.outputs {
        let u = cfg.universe();
        if disabled {
            outputs.push((u, null("No output (disabled)")));
            continue;
        }
        match open(cfg) {
            Ok(o) => outputs.push((u, o)),
            Err(e) => {
                let d = describe(cfg);
                log::warn!("output {d} unavailable: {e}");
                errors.push(format!("{d}: {e}"));
                outputs.push((u, null(format!("No output ({d} unavailable)"))));
            }
        }
    }
    for u in uncovered_universes(project) {
        outputs.push((u, null("No output")));
    }
    if outputs.is_empty() {
        outputs.push((0, null("No output")));
    }
    BuiltOutputs { outputs, errors }
}

pub fn device_info(d: &UsbDmxDevice) -> DeviceInfo {
    DeviceInfo {
        kind: match d.kind {
            UsbDmxKind::UsbPro => DeviceKind::EnttecUsbPro,
            UsbDmxKind::OpenDmx => DeviceKind::OpenDmx,
        },
        serial: d.serial.clone(),
        vid: d.vid,
        pid: d.pid,
        name: d.product.clone().unwrap_or_else(|| d.port_name.clone()),
    }
}

/// Point a USB output at a specific device (by serial; and switch kind if
/// the chosen device is the other widget type). Network outputs unchanged.
pub fn reassign(cfg: &OutputConfig, dev: &DeviceInfo) -> OutputConfig {
    let universe = cfg.universe();
    match cfg {
        OutputConfig::EnttecUsbPro { .. } | OutputConfig::OpenDmx { .. } => match dev.kind {
            DeviceKind::EnttecUsbPro => OutputConfig::EnttecUsbPro {
                universe,
                serial_number: dev.serial.clone(),
            },
            DeviceKind::OpenDmx => OutputConfig::OpenDmx {
                universe,
                serial_number: dev.serial.clone(),
            },
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ld_core::{new_id, PatchedFixture};

    fn fixture(universe: u16) -> PatchedFixture {
        PatchedFixture {
            id: new_id(),
            name: "F".into(),
            profile: new_id(),
            mode: "m".into(),
            universe,
            address: 1,
            position: [0.0; 3],
            rotation: [0.0; 3],
            invert_pan: false,
            invert_tilt: false,
        }
    }

    #[test]
    fn uncovered_universes_dedup_and_skip_configured() {
        let mut p = Project::new("t");
        p.fixtures = vec![fixture(0), fixture(2), fixture(2), fixture(1)];
        p.outputs = vec![OutputConfig::Sacn {
            universe: 1,
            sacn_universe: 2,
            unicast: None,
        }];
        assert_eq!(uncovered_universes(&p), vec![0, 2]);
    }

    #[test]
    fn disabled_outputs_are_null_and_cover_all_universes() {
        let mut p = Project::new("t");
        p.fixtures = vec![fixture(3)];
        p.outputs = vec![OutputConfig::ArtNet {
            universe: 0,
            target: "127.0.0.1".into(),
            net_universe: 0,
        }];
        let b = build_outputs(&p, true);
        let us: Vec<u16> = b.outputs.iter().map(|(u, _)| *u).collect();
        assert_eq!(us, vec![0, 3]);
        assert!(b.errors.is_empty());
        assert!(b.outputs[0].1.name().contains("No output"));
    }

    #[test]
    fn bad_target_falls_back_to_null() {
        let mut p = Project::new("t");
        p.outputs = vec![OutputConfig::ArtNet {
            universe: 0,
            target: "not-an-ip".into(),
            net_universe: 0,
        }];
        let b = build_outputs(&p, false);
        assert_eq!(b.outputs.len(), 1);
        assert_eq!(b.errors.len(), 1);
        assert!(b.outputs[0].1.name().contains("unavailable"));
    }

    #[test]
    fn empty_project_still_gets_one_output() {
        let b = build_outputs(&Project::new("t"), true);
        assert_eq!(b.outputs.len(), 1);
    }

    #[test]
    fn reassign_switches_serial_and_kind() {
        let cfg = OutputConfig::EnttecUsbPro {
            universe: 2,
            serial_number: Some("OLD".into()),
        };
        let dev = DeviceInfo {
            kind: DeviceKind::OpenDmx,
            serial: Some("NEW".into()),
            vid: 1,
            pid: 2,
            name: "x".into(),
        };
        assert_eq!(
            reassign(&cfg, &dev),
            OutputConfig::OpenDmx {
                universe: 2,
                serial_number: Some("NEW".into())
            }
        );
        let net = OutputConfig::Sacn {
            universe: 0,
            sacn_universe: 1,
            unicast: None,
        };
        assert_eq!(reassign(&net, &dev), net);
    }
}
