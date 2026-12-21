//! The optional 3D visualizer child process (`ld-viz`). The UI only spawns
//! and supervises it; the engine streams VizFrames to it over localhost UDP
//! while publishing is enabled. The visualizer can never send commands.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};

use ld_core::PreviewSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    Low,
    #[default]
    Medium,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Medium, Quality::High];
    pub fn arg(self) -> &'static str {
        match self {
            Quality::Low => "low",
            Quality::Medium => "medium",
            Quality::High => "high",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Quality::Low => "Low",
            Quality::Medium => "Medium",
            Quality::High => "High",
        }
    }
}

pub const FPS_CHOICES: [u32; 3] = [15, 30, 60];

pub fn source_arg(s: PreviewSource) -> &'static str {
    match s {
        PreviewSource::Live => "live",
        PreviewSource::Blind => "blind",
    }
}

/// Command-line arguments for ld-viz (see crates/ld-viz/src/args.rs).
pub fn viz_args(project: &Path, source: PreviewSource, quality: Quality, fps: u32) -> Vec<String> {
    vec![
        "--project".into(),
        project.display().to_string(),
        "--source".into(),
        source_arg(source).into(),
        "--quality".into(),
        quality.arg().into(),
        "--fps".into(),
        fps.to_string(),
    ]
}

/// File name of the visualizer binary on this platform.
pub fn viz_exe_name() -> String {
    format!("ld-viz{}", std::env::consts::EXE_SUFFIX)
}

/// Look for ld-viz next to the running executable (cargo puts all workspace
/// binaries in the same target dir; installers ship them side by side).
pub fn find_viz_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join(viz_exe_name());
    candidate.is_file().then_some(candidate)
}

#[derive(Debug)]
pub enum VizStatus {
    Off,
    Running,
    Exited(String),
    Failed(String),
}

/// Supervises one visualizer child.
pub struct Visualizer {
    child: Option<Child>,
    temp_project: Option<PathBuf>,
    pub status: VizStatus,
}

impl Default for Visualizer {
    fn default() -> Self {
        Self {
            child: None,
            temp_project: None,
            status: VizStatus::Off,
        }
    }
}

pub fn describe_exit(status: ExitStatus) -> String {
    match status.code() {
        Some(0) => "Visualizer closed".to_string(),
        Some(2) => "Visualizer exited: bad arguments (code 2)".to_string(),
        Some(3) => "Visualizer exited: could not load project (code 3)".to_string(),
        Some(c) => format!("Visualizer exited with code {c}"),
        None => "Visualizer was terminated by a signal".to_string(),
    }
}

impl Visualizer {
    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    /// Spawn ld-viz on `project_file` (already written by the caller).
    pub fn spawn(
        &mut self,
        project_file: PathBuf,
        source: PreviewSource,
        quality: Quality,
        fps: u32,
    ) -> Result<(), String> {
        self.kill();
        let Some(bin) = find_viz_binary() else {
            let msg = format!(
                "Visualizer not found: {} is not installed next to LightDesk",
                viz_exe_name()
            );
            self.status = VizStatus::Failed(msg.clone());
            return Err(msg);
        };
        match Command::new(&bin)
            .args(viz_args(&project_file, source, quality, fps))
            .spawn()
        {
            Ok(c) => {
                self.child = Some(c);
                self.temp_project = Some(project_file);
                self.status = VizStatus::Running;
                Ok(())
            }
            Err(e) => {
                let msg = format!("Could not start visualizer: {e}");
                self.status = VizStatus::Failed(msg.clone());
                Err(msg)
            }
        }
    }

    /// Non-blocking check; returns true if the child exited since last poll.
    pub fn poll(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(Some(st)) => {
                self.status = VizStatus::Exited(describe_exit(st));
                self.child = None;
                self.cleanup_temp();
                true
            }
            Ok(None) => false,
            Err(e) => {
                self.status = VizStatus::Failed(format!("Lost track of visualizer: {e}"));
                self.child = None;
                self.cleanup_temp();
                true
            }
        }
    }

    /// Kill and reap the child (if any).
    pub fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            if let Err(e) = c.kill() {
                log::warn!("could not kill visualizer: {e}");
            }
            // Reap so no zombie remains; kill() makes this return promptly.
            let _ = c.wait();
            self.status = VizStatus::Off;
        }
        self.cleanup_temp();
    }

    fn cleanup_temp(&mut self) {
        if let Some(p) = self.temp_project.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Drop for Visualizer {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_match_viz_cli() {
        let a = viz_args(
            Path::new("/tmp/x.ldshow"),
            PreviewSource::Blind,
            Quality::High,
            60,
        );
        assert_eq!(
            a,
            vec![
                "--project",
                "/tmp/x.ldshow",
                "--source",
                "blind",
                "--quality",
                "high",
                "--fps",
                "60"
            ]
        );
        let a = viz_args(Path::new("p"), PreviewSource::Live, Quality::Low, 15);
        assert_eq!(a[3], "live");
        assert_eq!(a[5], "low");
    }

    #[test]
    fn exe_name_has_platform_suffix() {
        let n = viz_exe_name();
        assert!(n.starts_with("ld-viz"));
        assert!(n.ends_with(std::env::consts::EXE_SUFFIX));
    }

    #[test]
    fn idle_supervisor_is_inert() {
        let mut v = Visualizer::default();
        assert!(!v.is_running());
        assert!(!v.poll());
        v.kill();
        assert!(matches!(v.status, VizStatus::Off));
    }

    #[cfg(unix)]
    #[test]
    fn exit_descriptions() {
        use std::os::unix::process::ExitStatusExt;
        assert!(describe_exit(ExitStatus::from_raw(3 << 8)).contains("could not load"));
        assert!(describe_exit(ExitStatus::from_raw(7 << 8)).contains("code 7"));
        assert!(describe_exit(ExitStatus::from_raw(9)).contains("signal"));
    }
}
