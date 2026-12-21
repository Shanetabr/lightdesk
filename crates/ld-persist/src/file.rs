use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ld_core::{Project, SCHEMA_VERSION};
use serde_json::Value;

/// File extension (without dot) for project files.
pub const FILE_EXTENSION: &str = "ldshow";

#[derive(Debug, thiserror::Error)]
pub enum PersistError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid project file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("project file has no valid schema_version")]
    MissingVersion,
    #[error("project file schema v{found} is newer than supported v{supported}; update LightDesk to open it")]
    NewerSchema { found: u32, supported: u32 },
    #[error("no migration path from schema v{0}")]
    NoMigration(u32),
}

pub type Result<T> = std::result::Result<T, PersistError>;

fn schema_of(v: &Value) -> Result<u32> {
    v.get("schema_version")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(PersistError::MissingVersion)
}

/// Upgrade raw JSON to the current schema. v1 is current, so this only
/// validates the version; add `match` arms here when bumping SCHEMA_VERSION.
pub fn migrate(value: Value) -> Result<Value> {
    let v = schema_of(&value)?;
    if v > SCHEMA_VERSION {
        return Err(PersistError::NewerSchema {
            found: v,
            supported: SCHEMA_VERSION,
        });
    }
    match v {
        SCHEMA_VERSION => Ok(value),
        other => Err(PersistError::NoMigration(other)),
    }
}

pub fn load(path: impl AsRef<Path>) -> Result<Project> {
    let bytes = fs::read(path.as_ref())?;
    let value: Value = serde_json::from_slice(&bytes)?;
    let value = migrate(value)?;
    Ok(serde_json::from_value(value)?)
}

pub fn save(path: impl AsRef<Path>, project: &Project) -> Result<()> {
    write_atomic(path.as_ref(), |w| {
        serde_json::to_writer_pretty(w, project).map_err(Into::into)
    })
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Write via temp file + fsync + rename, keeping the previous file as `.bak`.
/// The target is untouched if `write` fails.
pub(crate) fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<()> {
    // Unique temp name so concurrent saves (manual + autosave) never share
    // a temp file.
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let unique = format!(
        ".{}.{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let tmp = sibling(path, &format!("{unique}.tmp"));
    let bak_tmp = sibling(path, &format!("{unique}.baktmp"));
    let result = (|| {
        let mut w = BufWriter::new(File::create(&tmp)?);
        write(&mut w)?;
        w.flush()?;
        w.get_ref().sync_all()?;
        drop(w);
        if path.exists() {
            // Copy then rename so the .bak is never half-written either.
            fs::copy(path, &bak_tmp)?;
            fs::rename(&bak_tmp, sibling(path, ".bak"))?;
        }
        fs::rename(&tmp, path)?;
        sync_parent_dir(path);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&bak_tmp);
    }
    result
}

/// Persist the rename itself. Best effort; not supported on Windows.
fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Ok(f) = File::open(dir) {
            let _ = f.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        let proj = Project::new("Sunday");
        save(&p, &proj).unwrap();
        assert_eq!(load(&p).unwrap(), proj);
        assert_eq!(
            fs::read_dir(d.path()).unwrap().count(),
            1,
            "no temp files left"
        );
        let text = fs::read_to_string(&p).unwrap();
        assert!(text.contains("\n  \""), "pretty-printed");
    }

    #[test]
    fn keeps_backup_of_previous() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        save(&p, &Project::new("one")).unwrap();
        save(&p, &Project::new("two")).unwrap();
        assert_eq!(load(&p).unwrap().name, "two");
        assert_eq!(load(sibling(&p, ".bak")).unwrap().name, "one");
    }

    #[test]
    fn failed_write_leaves_old_file_intact() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        save(&p, &Project::new("good")).unwrap();
        let r = write_atomic(&p, |w| {
            w.write_all(b"{\"partial\":")?;
            Err(PersistError::Io(io::Error::other("boom")))
        });
        assert!(r.is_err());
        assert_eq!(load(&p).unwrap().name, "good");
        assert!(
            !sibling(&p, ".bak").exists(),
            "failed save must not rotate backup"
        );
        let names: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "temp file cleaned up: {names:?}");
    }

    #[test]
    fn newer_schema_rejected() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        save(&p, &Project::new("x")).unwrap();
        let mut v: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        v["schema_version"] = (SCHEMA_VERSION + 1).into();
        fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        let e = load(&p).unwrap_err();
        assert!(matches!(e, PersistError::NewerSchema { .. }));
        assert!(e.to_string().contains("newer"));
    }

    #[test]
    fn concurrent_saves_do_not_corrupt() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        std::thread::scope(|s| {
            for t in 0..4 {
                let p = &p;
                s.spawn(move || {
                    for i in 0..20 {
                        save(p, &Project::new(format!("t{t}-{i}"))).unwrap();
                    }
                });
            }
        });
        assert!(load(&p).unwrap().name.starts_with('t'));
        assert!(load(sibling(&p, ".bak")).is_ok());
    }

    #[test]
    fn garbage_file_is_error_not_panic() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        fs::write(&p, b"\xff\x00not json").unwrap();
        assert!(matches!(load(&p), Err(PersistError::Json(_))));
        assert!(matches!(
            load(d.path().join("missing.ldshow")),
            Err(PersistError::Io(_))
        ));
        assert!(matches!(
            migrate(serde_json::json!({"schema_version": "1"})),
            Err(PersistError::MissingVersion)
        ));
    }

    #[test]
    fn missing_version_rejected() {
        assert!(matches!(
            migrate(serde_json::json!({})),
            Err(PersistError::MissingVersion)
        ));
    }
}
