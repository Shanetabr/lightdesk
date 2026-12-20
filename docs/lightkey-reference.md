# Lightkey 6.2.1: reference findings (installed app)

Source: `/Applications/Lightkey.app`. The app was inspected on 2026-12-20 (bundle, resources and file formats), then launched and driven through its menus with AppleScript. Screenshots are in `../screenshots/`. Raw menu dump: `menus.txt`.

## Build and architecture
- Universal binary (arm64 + x86_64). It requires **macOS 26** or later. It is written in Swift and Obj-C, using AppKit with some SwiftUI and **Metal** (`default.metallib`).
- Bundled libraries: **OLA** (`libola`, `libolacommon`, protobuf) for DMX device I/O, **libartnet** for Art-Net, **MIKMIDI** for MIDI, **F53OSC** for OSC, and **Sparkle** for updates.
- Network: Art-Net, sACN, ESP Net, Philips Hue bridges, OSC and OS2L (Bonjour `_os2l._tcp`, a DJ-software beat protocol). It also ships Ableton Link (`LinkHut`) and Ableton Live templates (`ALS Templates`).
- Siri/Shortcuts intents give a good list of the operations the app treats as core: select live page, get/find cues, set cue state, intensity and modifier, set frame modifier, activate cue in frame, start/stop/pause/go-to in a cuelist, **Freeze Output**, **Set Blind Mode**, **Master Dimmer** and **Tempo**.
- Licensing: the free edition outputs **24 channels**, and paid tiers go up to 8192 (16 universes).

**Implication for us:** Lightkey is tied to macOS through AppKit, Metal and OLA, which confirms the 1.10 constraint. We should match its *behavior*, not its stack.

## File formats
All of them are **NSKeyedArchiver binary plists**. They are Apple-specific, so we will not reuse this format. Our cross-platform format stays versioned JSON, plus an *importer* for `.lightkeyproj` and `.lightkeyfxt`.
- `.lightkeyfxt` (fixture profile, class `LXFixtureProfile`) contains: name, manufacturer, type, `panRange`/`tiltRange`/`tiltCenter`, `beamType`/`beamShape`/`beamSpread`, `beamLayout` (Single, Rings, Strip, Grid, Hexagons, Rows, Corona, Array), embedded gobos, merge modes, RDM ids, and `personalities` (DMX modes). Each mode holds a list of capabilities.
- Capability taxonomy (from 7,938 bundled profiles, see `../samples/survey.txt`): Intensity(+Fine), ColorComponent (R, G, B, W, A, UV…), ColorWheel, ColorFilter (CTO/CTB with Kelvin range), GreenSaturation, XfadeToColor, Shutter/Strobe (modes, speed ranges, random), Pan/Tilt(+Fine, Infinite), PanTiltSpeed, Zoom (min/max angle), Focus, Iris, Frost, Gobo / GoboRotation / GoboAngle / GoboShake, Prism / PrismRotation / PrismAngle, Lamp, Fog, Mode, Command and Custom.
  **This is the capability model to adopt.** It maps directly onto the visualizer requirements in 1.9 (zoom angle, gobos, strobe, color mixing).
- `.lightkeyproj`: the key frequencies show cues (`fadeInDuration`, `fadeOutDuration`, `holdDuration`, `priority`, `intensity`, `activateAtStartup` / `activateAtShutdown`, `excludeFromLiveTriggers`), presets in a tree (`childNodes`, `presetsAreMutuallyExclusive`), MIDI/external bindings (`trigger`, `action`, `feedbackType`, `endpointName`, `commandType`), and live-page layout (`rect`, title font and alignment).
- Other document types: Bindings Configuration, Presets export, Activation Response.

## Interface (observed)
- **Single main window** (`02-demo-project.png`):
  - **Toolbar:** project name with output status ("No output — Locked"), a lock button, an **override bar** ("No overrides") with Blind (eye) and Freeze (hand) toggles, beam and effect menus, Edit, Add, Search and a layout toggle.
  - **Stage Preview:** a large **2D top-down/front stage plot**. It shows trusses (straight, curved and round types), fixtures labeled MH1…, W1…, BL1…, FS1…, *rendered beams in live color*, and silhouette artwork for performers. **This is a 2D preview, not 3D.** Our "expandable preview widget" should resemble it.
  - **Preset Palette (right):** a hierarchical folder tree (Outer Arc › Colors › Red…). It contains Color Effects and Sequences ("Red Sequence 1.7×", with a play button and speed multiplier).
  - **Bottom:** a **Design | Live** segmented switch. Design shows a fixture inspector built from property panes (Intensity, Color, ColorWheel, Gobo, Prism, Pan/Tilt, Zoom, Focus, Iris, Frost, Shutter, Fog, Speed). Live shows pages of cue buttons, frames and cuelists.
  - **Shortcuts panel (bottom right):** context-sensitive key hints.
- Separate windows: **External Control** (`05-external-control.png`, with DMX-In / MIDI / Keyboard tabs, Trigger → Action table and named configurations), **DMX Monitor** (a 24-column grid per universe with a universe/output selector), External Control Log, Mixing Tree, and additional **Live Windows** (Window › New Live Window, for second monitors).
- Opening the bundled demo shows "You don't own the file… Duplicate / Cancel". This is a read-only document guard worth copying.

## Feature model (from the menus)
- **Presets:** new from selection or snapshot, groups, **sequences** (with start), apply / apply to selected, overrides, show in cue, select unused, shuffle, and import/export.
- **Live:** buttons, frames, cues, groups, pages (previous/next/manage), **cuelists** (start/pause/next/previous/go to), ad-hoc properties, overrides, renumber, and shrink-wrap.
- **View:** Blind Mode, Cancel Blind Mode, **Freeze Output**, Split Preset Palette, Split Live View, Show Master & Beat, Set Beat.
- **Layout:** beam direction/color, fixture options, flip, group, align/distribute, and highlight mode.
- **Fixture:** select/show/clear properties, add effect (Wave / Pattern / Movement choosers), beams, lamp, send command, open profile, and show DMX output.
- **Effects** (from the FED icons): constant, increasing, decreasing, bounce, pulse (opening, closing, alternating), burst, shake, strobe, rotation CW/CCW.
- **Calibration HUD:** home, limits, perspective and rotation for pan/tilt. This maps a real fixture's position onto the 2D plot.

## Gaps versus our spec (Lightkey does not have these, so they are ours to design)
- No real 3D visualizer (only the 2D plot), so section 1.9 goes beyond Lightkey.
- No Windows build.
- No explicit Move While Black UI was seen in the menus. This needs hands-on confirmation in the Live/cue inspector.
- X-Touch support works through generic MIDI bindings, not a dedicated surface profile. This also needs confirmation in the MIDI tab.

## Still to investigate hands-on
This needs click-level control. So far only menu scripting and screenshots were used.
- Live view pages, the cue and frame inspector, and the cue fade/MWB options.
- The effect editor parameters for Wave, Pattern and Movement.
- The MIDI learn flow and feedback options for X-Touch.
- The fixture manager / patch workflow, and the Configure Universes dialog.
- The Blind Mode and Freeze Output visual indicators.

## Hands-on session 2 (CoreGraphics clicks, screenshots 06–09)
- **06: Design inspector.** Clicking MH1 selected the whole moving-head group and turned the bottom panel into property panes in a row: Dimmer (vertical fader), Color Wheel (pie of slots, with rotate/random/sound buttons), Gobo Wheel (slot pie, with rotate/index/shake), Position (polar pan/tilt dial with ±90/180° rings and a fine-expand button), Shutter/Strobe (Open/Closed/Strobe/Pulse), Movement Speed (Tracking vs Vector), Prism (facet icons, plus rotate/index), Focus, Zoom, Iris, and Frost (Linear). Panes appear only for capabilities the selection has. The Shortcuts panel switches to ⇧+letter per pane (D dimmer, C color, P position, G gobo, S shutter, M prism, F focus, Z zoom, I iris).
- **07: Live panel.**
  - On the left are a **Master** fader ("Full") and a **BPM** readout (90).
  - Next is the page selector ("Manual Control ⌃").
  - The rest are **frames** per fixture group (Outer Arc, Inner Arc, Spots, Blinders). Each frame is a grid of mutually exclusive cue buttons with color-coded labels, header toggles (speed/fade/intensity icons), its own dimmer fader, a flash (⚡) button, a zoom segment (30°/45°/65°), Animate In/Out, and a position column (Front/Inward/Movement 1–3).
  - The active cue is shown as a white button, and the preview updates live.
- **08: Add Effect** (toolbar sparkle) asks "Add Effect for:" Dimmer, Position, Focus, Zoom, Iris or Frost. Effects are per property, not global.
- **09: Sequence** expanded in the Preset Palette: steps are listed with per-step durations (Step 1–4 at 00:01.0, Step 5 at 00:05.0), with a 1.7× speed multiplier and a play button.

**Design takeaways for our app:**
- Use frames as exclusive cue groups per fixture group, each with its own submaster. This maps cleanly onto X-Touch channel strips: 8 faders give 8 frames.
- Make inspector panes driven by capabilities.
- Apply effects per property.
- Give sequences per-step timing plus a global speed multiplier.

## Hands-on session 3 (writable copy at `scratch/Demo Copy.lightkeyproj`, screenshots 10–18)
- **Only one project can be open at a time.** Opening a second shows an error, and closing asks "Are you sure you want to close…".
- **Live Edit mode (11, 12):** the Edit button turns the Live panel into a layout grid. Buttons get resize handles, frame headers show modifier toggles (speed, fade, hue/dimmer), and toolbar tools appear for adding a button, frame, text, or fader. "Done" exits.
- **Cue inspector (13–15)**, via Live › Get Info, with these sections:
  - **Contents:** "Ad hoc properties" plus the presets the cue uses, grouped by fixture group (e.g. Outer Arc: Violet/Magenta, Movement, Spiral/Twist).
  - **Timing:** Fade In and Fade Out, each with a curve picker and a duration (default 00:00.5).
  - **Appearance and behavior:** Priority (e.g. "5 — Normal"), Color (Automatic), Alignment, Fonts, Activate (At startup, Before quitting), and Group: Always active.
  - **Modifiers:** an Add Modifier button.
  - **Options:** Requires unlocked app, and Exclude from Live Triggers.
- No explicit **Move While Black** option exists on cues. Our MWB feature therefore goes beyond Lightkey and is ours to design.
- **Modifiers (16)**, which are dragged onto a cue button or frame: Speed, Beat Multiplier, Time Offset, Fade Time, Dimmer, Hue, Color Temperature, Green Saturation, Xfade to Color, Pan, Tilt, Focus, Zoom Angle, and more below. Modifiers act as live "submaster-style" offsets on a property. They map well to X-Touch encoders.
- **MIDI bindings (17, 18):**
  - The window has a named Configuration and an Input device picker ("Any").
  - The table pairs each Trigger with an Action. Adding a row creates "Channel 1: C-2", i.e. learn-style capture.
  - The detail pane has a Trigger type (Button, …), a Command (Note On/Off, …), and an Action picker.
  - There is no dedicated X-Touch/MCU profile. Feedback must be set up per binding.
  - **Our opportunity:** a built-in X-Touch surface profile with motor faders, LED rings and a scribble-strip sync.
