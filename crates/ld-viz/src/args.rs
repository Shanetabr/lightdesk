//! Command-line arguments and quality presets.
//!
//! `ld-viz --project <path> --source live|blind --quality low|medium|high
//!         --fps 15|30|60 [--fullscreen] [--monitor N]`

use std::fmt;
use std::path::PathBuf;

use ld_core::PreviewSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Low,
    Medium,
    High,
}

/// Everything a quality preset decides (spec 1.9 "Quality presets").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualitySettings {
    /// Fraction of the window resolution the 3D scene is rendered at.
    pub render_scale: f32,
    /// Requested MSAA sample count (1 = off). Falls back to 1 if unsupported.
    pub msaa: u32,
    /// Segments around each beam cone / floor pool.
    pub cone_segments: u32,
    /// Soft-edge falloff shader on beams (otherwise flat additive cones).
    pub soft_edges: bool,
    /// Projected light pools on floor / back wall.
    pub floor_pools: bool,
    /// Approximate gobo pattern in the light pools.
    pub gobos: bool,
    /// Maximum beam length in metres.
    pub render_distance: f32,
    /// Prefer the low-power (integrated) GPU.
    pub low_power: bool,
}

impl Quality {
    pub fn settings(self) -> QualitySettings {
        match self {
            Quality::Low => QualitySettings {
                render_scale: 0.5,
                msaa: 1,
                cone_segments: 12,
                soft_edges: false,
                floor_pools: false,
                gobos: false,
                render_distance: 30.0,
                low_power: true,
            },
            Quality::Medium => QualitySettings {
                render_scale: 0.75,
                msaa: 1,
                cone_segments: 24,
                soft_edges: true,
                floor_pools: true,
                gobos: true,
                render_distance: 60.0,
                low_power: false,
            },
            Quality::High => QualitySettings {
                render_scale: 1.0,
                msaa: 4,
                cone_segments: 48,
                soft_edges: true,
                floor_pools: true,
                gobos: true,
                render_distance: 150.0,
                low_power: false,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub project: PathBuf,
    pub source: PreviewSource,
    pub quality: Quality,
    pub fps: u32,
    pub fullscreen: bool,
    pub monitor: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgError(pub String);

impl fmt::Display for ArgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\n\n{}", self.0, USAGE)
    }
}

impl std::error::Error for ArgError {}

pub const USAGE: &str = "usage: ld-viz --project <file.ldshow|file.json> [--source live|blind] \
[--quality low|medium|high] [--fps 15|30|60] [--fullscreen] [--monitor N]";

fn err(msg: impl Into<String>) -> ArgError {
    ArgError(msg.into())
}

/// Parse arguments (without the program name). Defaults: live, medium, 30 FPS.
pub fn parse<I, S>(args: I) -> Result<Args, ArgError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut project = None;
    let mut source = PreviewSource::Live;
    let mut quality = Quality::Medium;
    let mut fps = 30;
    let mut fullscreen = false;
    let mut monitor = None;

    let mut it = args.into_iter().map(Into::into);
    while let Some(arg) = it.next() {
        // Accept both `--flag value` and `--flag=value`.
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| -> Result<String, ArgError> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => it
                    .next()
                    .ok_or_else(|| err(format!("{name} needs a value"))),
            }
        };
        match flag.as_str() {
            "--project" => project = Some(PathBuf::from(value("--project")?)),
            "--source" => {
                source = match value("--source")?.to_ascii_lowercase().as_str() {
                    "live" => PreviewSource::Live,
                    "blind" => PreviewSource::Blind,
                    other => return Err(err(format!("unknown source '{other}'"))),
                }
            }
            "--quality" => {
                quality = match value("--quality")?.to_ascii_lowercase().as_str() {
                    "low" => Quality::Low,
                    "medium" => Quality::Medium,
                    "high" => Quality::High,
                    other => return Err(err(format!("unknown quality '{other}'"))),
                }
            }
            "--fps" => {
                let v = value("--fps")?;
                fps = match v.parse::<u32>() {
                    Ok(n @ (15 | 30 | 60)) => n,
                    _ => return Err(err(format!("--fps must be 15, 30 or 60 (got '{v}')"))),
                }
            }
            "--fullscreen" => fullscreen = true,
            "--monitor" => {
                let v = value("--monitor")?;
                monitor = Some(
                    v.parse::<usize>()
                        .map_err(|_| err(format!("bad monitor index '{v}'")))?,
                );
            }
            "--help" | "-h" => return Err(err("help requested")),
            other => return Err(err(format!("unknown argument '{other}'"))),
        }
    }

    let project = project.ok_or_else(|| err("--project is required"))?;
    Ok(Args {
        project,
        source,
        quality,
        fps,
        fullscreen,
        monitor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_args() {
        let a = parse([
            "--project",
            "show.ldshow",
            "--source",
            "blind",
            "--quality",
            "high",
            "--fps",
            "60",
            "--fullscreen",
            "--monitor",
            "1",
        ])
        .unwrap();
        assert_eq!(a.project, PathBuf::from("show.ldshow"));
        assert_eq!(a.source, PreviewSource::Blind);
        assert_eq!(a.quality, Quality::High);
        assert_eq!(a.fps, 60);
        assert!(a.fullscreen);
        assert_eq!(a.monitor, Some(1));
    }

    #[test]
    fn defaults_and_equals_syntax() {
        let a = parse(["--project=x.json"]).unwrap();
        assert_eq!(a.source, PreviewSource::Live);
        assert_eq!(a.quality, Quality::Medium);
        assert_eq!(a.fps, 30);
        assert!(!a.fullscreen);
        assert_eq!(a.monitor, None);
        let a = parse(["--project=x.json", "--fps=15", "--quality=LOW"]).unwrap();
        assert_eq!(a.fps, 15);
        assert_eq!(a.quality, Quality::Low);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(Vec::<String>::new()).is_err());
        assert!(parse(["--project", "a", "--fps", "25"]).is_err());
        assert!(parse(["--project", "a", "--source", "dmx"]).is_err());
        assert!(parse(["--project", "a", "--bogus"]).is_err());
        assert!(parse(["--project"]).is_err());
        assert!(parse(["--project", "a", "--monitor", "-1"]).is_err());
    }

    #[test]
    fn presets_follow_spec() {
        let l = Quality::Low.settings();
        let m = Quality::Medium.settings();
        let h = Quality::High.settings();
        assert_eq!(
            (l.render_scale, m.render_scale, h.render_scale),
            (0.5, 0.75, 1.0)
        );
        assert!(!l.floor_pools && !l.soft_edges && l.low_power);
        assert!(m.floor_pools && m.soft_edges && m.msaa == 1);
        assert_eq!(h.msaa, 4);
        assert!(h.cone_segments > m.cone_segments && m.cone_segments > l.cone_segments);
    }
}
