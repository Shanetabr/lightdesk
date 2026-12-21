//! `ld-viz`: LightDesk's on-demand 3D visualizer (spec 1.9).
//!
//! A separate, read-only process: it listens for `VizFrame`s on localhost
//! UDP and renders them with a small wgpu forward renderer. Killing it never
//! affects DMX output. Exit codes: 0 ok, 2 bad arguments, 3 project load
//! failure, 4 window/GPU init failure, 5 GPU lost and not recoverable.

mod app;
mod args;
mod math;
mod net;
mod priority;
mod renderer;
mod scene;

use std::path::Path;
use std::process::ExitCode;

use ld_core::{PreviewSource, Project};
use winit::event_loop::EventLoop;

use crate::app::{App, UserEvent};

const EXIT_ARGS: u8 = 2;
const EXIT_PROJECT: u8 = 3;

/// Load a project file (`.ldshow` is JSON, as is `.json`).
fn load_project(path: &Path) -> Result<Project, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.starts_with(b"PK") {
        return Err(format!(
            "{}: zipped project files are not supported yet",
            path.display()
        ));
    }
    let project: Project = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid project {}: {e}", path.display()))?;
    if project.schema_version > ld_core::SCHEMA_VERSION {
        log::warn!(
            "project schema v{} is newer than v{}; rendering what we understand",
            project.schema_version,
            ld_core::SCHEMA_VERSION
        );
    }
    Ok(project)
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn"),
    )
    .init();
    priority::lower_process_priority();

    let args = match args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ld-viz: {e}");
            return ExitCode::from(EXIT_ARGS);
        }
    };
    let project = match load_project(&args.project) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ld-viz: {e}");
            return ExitCode::from(EXIT_PROJECT);
        }
    };
    log::info!(
        "project '{}': {} fixtures, quality {:?}, {} FPS cap",
        project.name,
        project.fixtures.len(),
        args.quality,
        args.fps
    );

    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ld-viz: cannot start event loop: {e}");
            return ExitCode::from(app::EXIT_GPU_INIT);
        }
    };

    // Listen on both streams so L/B switching is instant; only the active
    // one is drawn. Listener threads stop when dropped at the end of main.
    let mut listeners = Vec::new();
    for source in [PreviewSource::Live, PreviewSource::Blind] {
        let port = net::port_for(source);
        let proxy = event_loop.create_proxy();
        match net::Listener::spawn(source, port, move |f| {
            proxy.send_event(UserEvent::Frame(Box::new(f))).is_ok()
        }) {
            Ok(l) => listeners.push(l),
            Err(e) => log::error!("cannot listen for {source:?} frames on 127.0.0.1:{port}: {e}"),
        }
    }

    let mut app = App::new(args, project);
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("ld-viz: event loop error: {e}");
        return ExitCode::from(app::EXIT_GPU_INIT);
    }
    drop(listeners);
    ExitCode::from(app.exit_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_project_json_and_errors() {
        let dir = std::env::temp_dir().join(format!("ld-viz-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("a.ldshow");
        let p = Project::new("x");
        std::fs::write(&ok, serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(load_project(&ok).unwrap(), p);

        let zip = dir.join("b.ldshow");
        std::fs::write(&zip, b"PK\x03\x04rest").unwrap();
        assert!(load_project(&zip).unwrap_err().contains("zipped"));

        let bad = dir.join("c.json");
        std::fs::write(&bad, b"{").unwrap();
        assert!(load_project(&bad).is_err());
        assert!(load_project(&dir.join("missing.json")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
