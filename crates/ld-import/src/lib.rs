//! ld-import: importers for the reference app's file formats.
//!
//! * `.lightkeyfxt` fixture profiles -> [`ld_core::FixtureProfile`]
//! * `.lightkeyproj` projects -> [`ld_core::Project`] (profiles + patch only)
//!
//! Both are NSKeyedArchiver binary plists; see [`archive`]. Unknown content
//! never panics: it is skipped and recorded in [`ImportReport::warnings`].

pub mod archive;
mod fxt;
mod proj;

use std::path::Path;

use ld_core::{FixtureProfile, Project};

pub use archive::{Archive, Node};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("i/o error: {0}")]
    Io(String),
    #[error("plist error: {0}")]
    Plist(String),
    #[error("not an NSKeyedArchiver file: {0}")]
    NotArchive(String),
    #[error("unexpected structure: {0}")]
    Structure(String),
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ImportReport {
    pub warnings: Vec<String>,
}

impl ImportReport {
    pub fn warn(&mut self, msg: impl Into<String>) {
        self.warnings.push(msg.into());
    }
}

/// Import a fixture profile from archive bytes.
pub fn import_fxt_bytes(bytes: &[u8]) -> Result<(FixtureProfile, ImportReport), ImportError> {
    let ar = Archive::from_bytes(bytes)?;
    let mut report = ImportReport::default();
    let node = ar
        .top("fixtureProfile")
        .ok_or_else(|| ImportError::Structure("no fixtureProfile in $top".into()))?;
    let profile = fxt::profile_from_node(&node, &mut report).ok_or_else(|| {
        ImportError::Structure("fixtureProfile is not an LXFixtureProfile".into())
    })?;
    Ok((profile, report))
}

/// Import a `.lightkeyfxt` file.
pub fn import_fxt(path: impl AsRef<Path>) -> Result<(FixtureProfile, ImportReport), ImportError> {
    let path = path.as_ref();
    let bytes =
        std::fs::read(path).map_err(|e| ImportError::Io(format!("{}: {e}", path.display())))?;
    import_fxt_bytes(&bytes)
}

/// Import a project from archive bytes (profiles and patch only).
pub fn import_project_bytes(
    bytes: &[u8],
    name: &str,
) -> Result<(Project, ImportReport), ImportError> {
    let ar = Archive::from_bytes(bytes)?;
    proj::project_from_archive(&ar, name)
}

/// Import a `.lightkeyproj` file. Best effort: profiles and patched fixtures
/// (name, universe, address, mode); cues, presets and stage are not imported.
pub fn import_lightkeyproj(path: impl AsRef<Path>) -> Result<(Project, ImportReport), ImportError> {
    let path = path.as_ref();
    let bytes =
        std::fs::read(path).map_err(|e| ImportError::Io(format!("{}: {e}", path.display())))?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported");
    import_project_bytes(&bytes, name)
}

#[cfg(test)]
mod tests;
