# LightDesk UI

Use the Home (Live) screen as the visual standard for every new or updated page, panel, dialog and dropdown. Keep the stage, navigation and operator controls in their familiar locations.

- Reuse `src/theme.rs` for typography, spacing, corners, controls, dialog frames and primary actions. Extend shared styles there when a pattern repeats.
- Derive surfaces and input states from the current stage tint. Check the neutral gray-blue state and a saturated lighting scene. Keep the Home lilac accent consistent.
- Preserve meaningful colors for fixture output, graphs, playback and safety states. Pair status colors with labels.
- Check that labels, focus, selection, validation and actions remain legible at the minimum window size. Keep existing workflows intact when restyling.
