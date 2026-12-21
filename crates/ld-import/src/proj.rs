//! `.lightkeyproj` -> `ld_core::Project` (profiles + patch only).

use std::collections::HashMap;

use ld_core::{PatchedFixture, Project};

use crate::archive::Archive;
use crate::{fxt, ImportError, ImportReport};

pub(crate) fn project_from_archive(
    ar: &Archive,
    name: &str,
) -> Result<(Project, ImportReport), ImportError> {
    let mut report = ImportReport::default();
    let mut project = Project::new(name);

    if let Some(profiles) = ar.top("fixtureProfiles") {
        for p in profiles.items() {
            if let Some(profile) = fxt::profile_from_node(&p, &mut report) {
                if project.profile(profile.id).is_none() {
                    project.profiles.push(profile);
                }
            }
        }
    } else {
        report.warn("no fixtureProfiles in project");
    }
    let by_id: HashMap<_, _> = project.profiles.iter().map(|p| (p.id, p.clone())).collect();

    let universes = ar
        .top("universes")
        .ok_or_else(|| ImportError::Structure("no universes in $top".into()))?;
    for (ui, u) in universes.items().iter().enumerate() {
        let index = u
            .get("index")
            .and_then(|i| i.i64())
            .unwrap_or(ui as i64 + 1);
        // The reference app numbers universes from 1.
        let universe = (index - 1).clamp(0, u16::MAX as i64) as u16;
        let fixtures = u.get("fixtures").map(|f| f.items()).unwrap_or_default();
        for f in fixtures {
            let label = f
                .get("shortName")
                .and_then(|s| s.str().map(str::to_string))
                .unwrap_or_default();
            let Some(pid) = f.get("fixtureProfileUUID").and_then(|x| x.uuid()) else {
                report.warn(format!("fixture '{label}' has no profile UUID; skipped"));
                continue;
            };
            let Some(profile) = by_id.get(&pid) else {
                report.warn(format!(
                    "fixture '{label}' references unknown profile {pid}; skipped"
                ));
                continue;
            };
            let pi = f
                .get("personalityIndex")
                .and_then(|x| x.i64())
                .unwrap_or(0)
                .max(0) as usize;
            let Some(mode) = profile.modes.get(pi).or_else(|| profile.modes.first()) else {
                report.warn(format!(
                    "fixture '{label}': profile {} has no modes; skipped",
                    profile.model
                ));
                continue;
            };
            if f.get("instanceCount").and_then(|x| x.i64()).unwrap_or(1) > 1 {
                report.warn(format!(
                    "fixture '{label}': multiple instances imported as one"
                ));
            }
            // Stored address is 0-based; ours is 1-based.
            let address =
                (f.get("address").and_then(|x| x.i64()).unwrap_or(0) + 1).clamp(1, 512) as u16;
            let id = f
                .get("UUID")
                .and_then(|x| x.uuid())
                .unwrap_or_else(ld_core::new_id);
            project.fixtures.push(PatchedFixture {
                id,
                name: if label.is_empty() {
                    profile.model.clone()
                } else {
                    label
                },
                profile: pid,
                mode: mode.name.clone(),
                universe,
                address,
                position: [0.0; 3],
                rotation: [0.0; 3],
                invert_pan: false,
                invert_tilt: false,
            });
        }
    }
    Ok((project, report))
}
