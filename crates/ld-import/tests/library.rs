//! Imports the first 300 profiles of the installed reference library, if present.
use std::path::Path;

const DIR: &str = "/Applications/Lightkey.app/Contents/Resources/Fixture Profiles";

#[test]
fn imports_library_sample() {
    let dir = Path::new(DIR);
    if !dir.is_dir() {
        eprintln!("skipping: {DIR} not present");
        return;
    }
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("read dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("lightkeyfxt"))
        .collect();
    files.sort();
    if std::env::var_os("LD_FULL_LIBRARY").is_none() {
        files.truncate(300);
    }
    assert!(!files.is_empty());
    let mut ok = 0;
    let mut failures = Vec::new();
    for f in &files {
        match ld_import::import_fxt(f) {
            Ok((p, _)) if !p.modes.is_empty() => ok += 1,
            Ok(_) => failures.push(format!("{}: no modes", f.display())),
            Err(e) => failures.push(format!("{}: {e}", f.display())),
        }
    }
    let rate = ok as f64 / files.len() as f64;
    assert!(
        rate >= 0.95,
        "success rate {rate:.3}; failures: {failures:#?}"
    );

    // A known moving head has 16-bit pan.
    let aura = dir.join("Martin - MAC Aura.lightkeyfxt");
    if aura.exists() {
        let (p, _) = ld_import::import_fxt(&aura).expect("aura");
        assert_eq!(p.kind, ld_core::FixtureKind::MovingHead);
        let pan = p.modes[0]
            .channels
            .iter()
            .find(|c| c.attribute == ld_core::Attribute::Pan)
            .expect("pan");
        assert_eq!(pan.fine_offset, Some(pan.offset + 1));
        assert_eq!(p.physical.pan_range, 540.0);
    }
}

#[test]
fn imports_sample_project_if_present() {
    let p = Path::new(
        "/Users/shaneabraham/Desktop/lightkey-research/samples/Demo Project.lightkeyproj",
    );
    if !p.exists() {
        return;
    }
    let (project, _) = ld_import::import_lightkeyproj(p).expect("project");
    assert!(!project.fixtures.is_empty());
    assert!(project
        .fixtures
        .iter()
        .all(|f| (1..=512).contains(&f.address)));
}
