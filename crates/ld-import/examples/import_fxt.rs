//! Usage: cargo run -p ld-import --example import_fxt -- <file.lightkeyfxt|file.lightkeyproj>
fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: import_fxt <file.lightkeyfxt|file.lightkeyproj>");
        std::process::exit(2);
    };
    let is_proj = path.ends_with(".lightkeyproj");
    let result = if is_proj {
        ld_import::import_lightkeyproj(&path).map(|(p, r)| (serde_json::to_string_pretty(&p), r))
    } else {
        ld_import::import_fxt(&path).map(|(p, r)| (serde_json::to_string_pretty(&p), r))
    };
    match result {
        Ok((json, report)) => {
            match json {
                Ok(j) => println!("{j}"),
                Err(e) => eprintln!("serialize error: {e}"),
            }
            for w in report.warnings {
                eprintln!("warning: {w}");
            }
        }
        Err(e) => {
            eprintln!("import failed: {e}");
            std::process::exit(1);
        }
    }
}
