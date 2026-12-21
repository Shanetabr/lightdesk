use ld_core::OutputConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    EnttecUsbPro,
    OpenDmx,
}

/// A DMX device currently attached to this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub kind: DeviceKind,
    pub serial: Option<String>,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchBy {
    /// Network output; no device needed.
    NotApplicable,
    Serial,
    VidPid,
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputMatch {
    /// `device` indexes `available`; `None` for network outputs.
    Matched {
        output: usize,
        device: Option<usize>,
        by: MatchBy,
    },
    /// The UI should ask the user to reassign this output.
    Unmatched { output: usize },
}

/// VID:PID a saved output of this kind is expected to have (FTDI).
fn expected_ids(kind: DeviceKind) -> (u16, u16) {
    match kind {
        DeviceKind::EnttecUsbPro => (0x0403, 0x6001),
        DeviceKind::OpenDmx => (0x0403, 0x6001),
    }
}

fn kind_hint(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::EnttecUsbPro => "pro",
        DeviceKind::OpenDmx => "open",
    }
}

fn wanted(o: &OutputConfig) -> Option<(DeviceKind, Option<&str>)> {
    match o {
        OutputConfig::EnttecUsbPro { serial_number, .. } => {
            Some((DeviceKind::EnttecUsbPro, serial_number.as_deref()))
        }
        OutputConfig::OpenDmx { serial_number, .. } => {
            Some((DeviceKind::OpenDmx, serial_number.as_deref()))
        }
        _ => None,
    }
}

/// Match saved outputs to attached devices: serial first (across all outputs,
/// so exact matches are never stolen), then VID:PID, then name. Each device is
/// used at most once.
pub fn match_outputs(saved: &[OutputConfig], available: &[DeviceInfo]) -> Vec<OutputMatch> {
    let mut used = vec![false; available.len()];
    let mut out: Vec<Option<OutputMatch>> = saved
        .iter()
        .enumerate()
        .map(|(i, o)| {
            wanted(o).is_none().then_some(OutputMatch::Matched {
                output: i,
                device: None,
                by: MatchBy::NotApplicable,
            })
        })
        .collect();

    type Pred = Box<dyn Fn(&DeviceInfo, DeviceKind, Option<&str>) -> bool>;
    let tiers: [(MatchBy, Pred); 3] = [
        (
            MatchBy::Serial,
            Box::new(|d, k, s| d.kind == k && s.is_some() && d.serial.as_deref() == s),
        ),
        (
            MatchBy::VidPid,
            Box::new(|d, k, _| d.kind == k && (d.vid, d.pid) == expected_ids(k)),
        ),
        (
            MatchBy::Name,
            Box::new(|d, k, _| d.kind == k && d.name.to_lowercase().contains(kind_hint(k))),
        ),
    ];
    for (by, pred) in &tiers {
        for (i, o) in saved.iter().enumerate() {
            if out[i].is_some() {
                continue;
            }
            let Some((kind, serial)) = wanted(o) else {
                continue;
            };
            if let Some(di) =
                (0..available.len()).find(|&j| !used[j] && pred(&available[j], kind, serial))
            {
                used[di] = true;
                out[i] = Some(OutputMatch::Matched {
                    output: i,
                    device: Some(di),
                    by: *by,
                });
            }
        }
    }
    out.into_iter()
        .enumerate()
        .map(|(i, m)| m.unwrap_or(OutputMatch::Unmatched { output: i }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(kind: DeviceKind, serial: Option<&str>, vid: u16, name: &str) -> DeviceInfo {
        DeviceInfo {
            kind,
            serial: serial.map(Into::into),
            vid,
            pid: 0x6001,
            name: name.into(),
        }
    }
    fn pro(s: Option<&str>) -> OutputConfig {
        OutputConfig::EnttecUsbPro {
            universe: 0,
            serial_number: s.map(Into::into),
        }
    }

    #[test]
    fn network_always_matched() {
        let r = match_outputs(
            &[OutputConfig::ArtNet {
                universe: 0,
                target: "x".into(),
                net_universe: 0,
            }],
            &[],
        );
        assert_eq!(
            r,
            vec![OutputMatch::Matched {
                output: 0,
                device: None,
                by: MatchBy::NotApplicable
            }]
        );
    }

    #[test]
    fn serial_wins_over_earlier_device() {
        let avail = [
            dev(DeviceKind::EnttecUsbPro, Some("B"), 0x0403, "Pro"),
            dev(DeviceKind::EnttecUsbPro, Some("A"), 0x0403, "Pro"),
        ];
        let r = match_outputs(&[pro(Some("A"))], &avail);
        assert_eq!(
            r,
            vec![OutputMatch::Matched {
                output: 0,
                device: Some(1),
                by: MatchBy::Serial
            }]
        );
    }

    #[test]
    fn serial_not_stolen_by_fallback() {
        let avail = [dev(DeviceKind::EnttecUsbPro, Some("A"), 0x0403, "Pro")];
        let r = match_outputs(&[pro(Some("gone")), pro(Some("A"))], &avail);
        assert_eq!(
            r[1],
            OutputMatch::Matched {
                output: 1,
                device: Some(0),
                by: MatchBy::Serial
            }
        );
        assert_eq!(r[0], OutputMatch::Unmatched { output: 0 });
    }

    #[test]
    fn vidpid_fallback_when_serial_changed() {
        let avail = [dev(DeviceKind::EnttecUsbPro, Some("NEW"), 0x0403, "x")];
        let r = match_outputs(&[pro(Some("OLD"))], &avail);
        assert_eq!(
            r,
            vec![OutputMatch::Matched {
                output: 0,
                device: Some(0),
                by: MatchBy::VidPid
            }]
        );
    }

    #[test]
    fn name_fallback() {
        let avail = [dev(DeviceKind::OpenDmx, None, 0x1234, "Open DMX USB")];
        let saved = [OutputConfig::OpenDmx {
            universe: 0,
            serial_number: None,
        }];
        assert_eq!(
            match_outputs(&saved, &avail),
            vec![OutputMatch::Matched {
                output: 0,
                device: Some(0),
                by: MatchBy::Name
            }]
        );
    }

    #[test]
    fn unmatched_and_single_use() {
        let avail = [dev(DeviceKind::EnttecUsbPro, None, 0x0403, "Pro")];
        let r = match_outputs(&[pro(None), pro(None)], &avail);
        assert!(matches!(r[0], OutputMatch::Matched { .. }));
        assert_eq!(r[1], OutputMatch::Unmatched { output: 1 });
        assert_eq!(
            match_outputs(&[pro(None)], &[]),
            vec![OutputMatch::Unmatched { output: 0 }]
        );
    }

    #[test]
    fn wrong_kind_not_matched() {
        let avail = [dev(DeviceKind::OpenDmx, Some("A"), 0x0403, "Open")];
        assert_eq!(
            match_outputs(&[pro(Some("A"))], &avail),
            vec![OutputMatch::Unmatched { output: 0 }]
        );
    }
}
