//! LightDesk operator application.
//!
//! UI toolkit note: the architecture doc (docs/1.9-1.11-visualizer-platform-stack.md)
//! picks Slint for the operator UI. This prototype deliberately uses
//! eframe/egui instead: it is faster to iterate on, and its immediate-mode
//! model with repaint-on-demand (`request_repaint_after`) gives the same
//! "no work while idle" property. The engine API is UI-agnostic, so swapping
//! the toolkit later does not touch the engine.
//!
//! Usage: `ld-ui [SHOW_FILE] [--no-output]`. With no file, the bundled demo
//! (examples/sanctuary.json) is opened if it can be found.

mod app;
mod color_effect;
mod geometry;
mod logic;
mod midi;
mod outputs;
mod panels;
mod patch;
mod plot;
mod position;
mod stage;
mod theme;
mod visualizer;
mod wheels;

use std::path::PathBuf;

use eframe::egui;
use ld_core::Project;

#[derive(Debug, Default, PartialEq)]
struct Cli {
    file: Option<PathBuf>,
    no_output: bool,
}

fn parse_cli(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
    let mut cli = Cli::default();
    for a in args {
        match a.as_str() {
            "--no-output" => cli.no_output = true,
            "-h" | "--help" => return Err("usage: ld-ui [SHOW_FILE] [--no-output]".into()),
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ if cli.file.is_none() => cli.file = Some(PathBuf::from(a)),
            _ => return Err("only one show file may be given".into()),
        }
    }
    Ok(cli)
}

/// The demo show: next to the working directory, or in the source tree.
fn demo_path() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("examples/sanctuary.json"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary.json"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn initial_project(cli: &Cli) -> (Project, Option<PathBuf>, Option<String>) {
    let path = cli.file.clone().or_else(demo_path);
    match path {
        Some(p) => match ld_persist::load(&p) {
            // A .json demo is opened untitled-on-disk: Save asks for a .ldshow path.
            Ok(proj) => {
                let is_show = p
                    .extension()
                    .is_some_and(|e| e == ld_persist::FILE_EXTENSION);
                (proj, is_show.then_some(p), None)
            }
            Err(e) => (
                Project::new("Untitled Show"),
                None,
                Some(format!("Could not open {}: {e}", p.display())),
            ),
        },
        None => (Project::new("Untitled Show"), None, None),
    }
}

/// Keep macOS from App-Napping or timer-coalescing the process while the
/// window is hidden or in the background: DMX must keep its 44 Hz. The
/// returned token holds the activity open until it is dropped.
#[cfg(target_os = "macos")]
fn prevent_app_nap() -> impl Sized {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical,
        &NSString::from_str("Live DMX output"),
    )
}

#[cfg(not(target_os = "macos"))]
fn prevent_app_nap() -> impl Sized {}

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    // Held for the whole run; dropped (activity ended) when main returns.
    let _activity = prevent_app_nap();
    let cli = match parse_cli(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let (project, path, message) = initial_project(&cli);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("LightDesk")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "LightDesk",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            #[cfg(target_os = "windows")]
            if let Ok(font) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
                let mut fonts = egui::FontDefinitions::default();
                fonts
                    .font_data
                    .insert("Segoe UI".into(), egui::FontData::from_owned(font).into());
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .insert(0, "Segoe UI".into());
                cc.egui_ctx.set_fonts(fonts);
            }
            cc.egui_ctx.global_style_mut(theme::home_style);
            Ok(Box::new(app::LightDeskApp::new(
                cc.egui_ctx.clone(),
                project,
                path,
                cli.no_output,
                message,
            )))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn cli_parsing() {
        assert_eq!(parse_cli(args(&[])).unwrap(), Cli::default());
        let c = parse_cli(args(&["show.ldshow", "--no-output"])).unwrap();
        assert_eq!(c.file, Some(PathBuf::from("show.ldshow")));
        assert!(c.no_output);
        assert!(parse_cli(args(&["a", "b"])).is_err());
        assert!(parse_cli(args(&["--bogus"])).is_err());
    }

    #[test]
    fn demo_project_loads() {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary.json");
        let proj = ld_persist::load(&p).expect("demo show loads");
        assert!(!proj.fixtures.is_empty());
        let cli = Cli {
            file: Some(p),
            no_output: true,
        };
        let (loaded, path, msg) = initial_project(&cli);
        assert_eq!(loaded.name, proj.name);
        assert!(path.is_none(), "json demo should not be saved over");
        assert!(msg.is_none());
    }

    #[test]
    fn missing_file_gives_message() {
        let cli = Cli {
            file: Some(PathBuf::from("/nonexistent/x.ldshow")),
            no_output: true,
        };
        let (p, path, msg) = initial_project(&cli);
        assert!(p.fixtures.is_empty() && path.is_none());
        assert!(msg.is_some());
    }
}
