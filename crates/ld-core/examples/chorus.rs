//! Write the standalone, offline Chorus Drift showcase to the supplied file.
use ld_core::{chorus, Project};
fn main() {
    let mut show: Project =
        serde_json::from_str(include_str!("../../../examples/effects.json")).unwrap();
    show.name = "Chorus Drift".into();
    show.outputs.clear();
    let cue = chorus::cue(&show, &show.groups[0].fixtures).expect("showcase movers");
    show.frames[0].cues = vec![cue.id];
    show.cues = vec![cue];
    let file =
        std::fs::File::create_new(std::env::args_os().nth(1).expect("new .ldshow path")).unwrap();
    serde_json::to_writer(std::io::BufWriter::new(file), &show).unwrap();
}
