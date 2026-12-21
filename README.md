# LightDesk

LightDesk is a DMX lighting control application for church and worship services. It is written in Rust and targets Windows and macOS from one codebase.

**Status: working prototype.** Every crate is implemented and tested, and the operator UI runs the bundled demo show end to end. USB DMX interfaces, the X-Touch and real Art-Net/sACN receivers have not been tested on hardware yet, and Windows has only been checked by CI. Do not rely on it for live services yet.

## Features

- Cues grouped in frames, with fade timing, HTP intensity and LTP attributes, effects, a grand master, blackout, freeze, BPM/tap tempo and Move While Black.
- Cue lists with GO and Back.
- A live programmer and a blind programmer (blind edits never reach the wire).
- DMX output over Art-Net, sACN (E1.31), Enttec DMX USB Pro and Open DMX, with automatic reconnect.
- A top-down stage plot with fixture selection and a DMX monitor.
- Behringer X-Touch support over MIDI (Mackie Control mode): faders, buttons, encoders and motor/LED feedback.
- Show files saved as JSON (`.ldshow`) with atomic writes, a `.bak` copy and a background autosave. USB devices are matched again by serial number when a show is opened on another machine.
- Import of fixture profiles and patch from another lighting application's archive format (File > Import show).
- An optional 3D visualizer (`ld-viz`) that runs as its own process, started from the UI only when asked for.

## Architecture

The code is a Cargo workspace under `crates/`. The design is described in [docs/1.9-1.11-visualizer-platform-stack.md](docs/1.9-1.11-visualizer-platform-stack.md). That document uses the names `lk-*` and Slint; the workspace uses `ld-*` and the prototype UI uses egui (see `crates/ld-ui/src/main.rs`).

| Crate | Role |
|---|---|
| `ld-core` | Shared types and contracts: projects, fixture profiles, attributes, cues, frames, commands, engine state, visualizer frames and the `DmxOutput` trait. |
| `ld-engine` | Headless real-time engine. One compute thread ticks at 44 Hz on a deadline schedule; each DMX output has its own thread. Readers never block the engine. No GPU dependency. |
| `ld-dmx` | DMX output backends: Art-Net, sACN, Enttec DMX USB Pro and Open DMX, plus USB device discovery. |
| `ld-midi` | MIDI input and output, X-Touch protocol, mapping and motor-fader/LED feedback. |
| `ld-import` | Importer for fixture profiles and patch from the reference application's archive files. |
| `ld-persist` | Show files: load, save, schema migration, autosave and device re-matching. |
| `ld-ui` | Operator application (egui). It runs the engine in-process through `ld_engine::EngineHandle`, and starts the MIDI worker, the DMX outputs and autosave. |
| `ld-viz` | 3D visualizer (wgpu/winit), a separate read-only process. |

Process model: `ld-ui` hosts the engine on its own high-rate threads, so a slow UI frame does not delay DMX. When the operator clicks **3D Visualizer**, the UI writes the show to a temp file and spawns `ld-viz` from the same directory as `ld-ui`. The engine then publishes JSON `VizFrame` datagrams to `127.0.0.1:47801` (live) and `127.0.0.1:47802` (blind). The visualizer only listens: it cannot send commands, and if it crashes, hangs or is killed, DMX output carries on. `crates/ld-viz/tests/dmx_safety.rs` checks this by toggling publishing 100 times and spawning and killing real `ld-viz` processes while it measures the DMX frame timing.

Stage coordinates (metres): x right, y up, z towards the audience. The floor is centred on x = 0 and runs from the back wall at z = 0 to the downstage edge at z = depth (`Stage::size` is `[width, depth, height]`).

## Build and run

Requirements:

- Rust 1.96 or newer (the toolchain is pinned to `stable` in `rust-toolchain.toml`, with clippy and rustfmt).
- Linux only, for CI and development builds: `libudev-dev libasound2-dev pkg-config libxkbcommon-dev libgtk-3-dev`.

```sh
cargo build --workspace
cargo test --workspace
cargo run -p ld-ui --release -- examples/sanctuary.json            # real outputs from the show
cargo run -p ld-ui --release -- examples/sanctuary.json --no-output # no DMX sent
```

`ld-ui [SHOW_FILE] [--no-output]` opens the bundled demo (`examples/sanctuary.json`) when no file is given and it can be found. The demo patches one Art-Net universe to broadcast address 255.255.255.255, so use `--no-output` if you don't want packets on your network.

Build `ld-viz` as well (`cargo build --workspace` does this) so the UI can find it next to its own binary. You can also run it on its own:

```sh
ld-viz --project <file.ldshow|file.json> [--source live|blind] [--quality low|medium|high] [--fps 15|30|60] [--fullscreen] [--monitor N]
```

Exit codes: 0 ok, 2 bad arguments, 3 project could not be loaded.

## Continuous integration

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) runs on Ubuntu, macOS and Windows. It checks formatting (Ubuntu only), runs clippy and tests across the workspace, and builds the release binaries for `ld-ui` and `ld-viz`.

## Documentation

- [docs/1.9-1.11-visualizer-platform-stack.md](docs/1.9-1.11-visualizer-platform-stack.md): architecture, technology choices and performance design.
- [docs/lightkey-reference.md](docs/lightkey-reference.md): notes on the reference application whose behaviour LightDesk studies. LightDesk copies behaviour only, not branding or assets.

## License

MIT. See [LICENSE](LICENSE).
