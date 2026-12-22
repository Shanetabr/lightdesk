//! Dense attribute indexing so the tick path can use fixed-size arrays
//! instead of maps.

use ld_core::Attribute;

/// Number of `Attribute` variants.
pub const NATTR: usize = 27;

/// Every attribute, in index order.
pub const ALL: [Attribute; NATTR] = [
    Attribute::Intensity,
    Attribute::Red,
    Attribute::Green,
    Attribute::Blue,
    Attribute::White,
    Attribute::Amber,
    Attribute::Uv,
    Attribute::Cyan,
    Attribute::Magenta,
    Attribute::Yellow,
    Attribute::ColorWheel,
    Attribute::Cto,
    Attribute::Pan,
    Attribute::Tilt,
    Attribute::PanTiltSpeed,
    Attribute::Zoom,
    Attribute::Focus,
    Attribute::Iris,
    Attribute::Frost,
    Attribute::Gobo,
    Attribute::GoboRotation,
    Attribute::Prism,
    Attribute::PrismRotation,
    Attribute::Shutter,
    Attribute::Fog,
    Attribute::Control,
    Attribute::RotatingGobo,
];

/// Dense index of an attribute. Exhaustive match so a new variant in
/// ld-core is a compile error here rather than an out-of-bounds panic.
pub const fn idx(a: Attribute) -> usize {
    match a {
        Attribute::Intensity => 0,
        Attribute::Red => 1,
        Attribute::Green => 2,
        Attribute::Blue => 3,
        Attribute::White => 4,
        Attribute::Amber => 5,
        Attribute::Uv => 6,
        Attribute::Cyan => 7,
        Attribute::Magenta => 8,
        Attribute::Yellow => 9,
        Attribute::ColorWheel => 10,
        Attribute::Cto => 11,
        Attribute::Pan => 12,
        Attribute::Tilt => 13,
        Attribute::PanTiltSpeed => 14,
        Attribute::Zoom => 15,
        Attribute::Focus => 16,
        Attribute::Iris => 17,
        Attribute::Frost => 18,
        Attribute::Gobo => 19,
        Attribute::GoboRotation => 20,
        Attribute::Prism => 21,
        Attribute::PrismRotation => 22,
        Attribute::Shutter => 23,
        Attribute::Fog => 24,
        Attribute::Control => 25,
        Attribute::RotatingGobo => 26,
    }
}

pub const INTENSITY: usize = idx(Attribute::Intensity);
pub const RED: usize = idx(Attribute::Red);
pub const GREEN: usize = idx(Attribute::Green);
pub const BLUE: usize = idx(Attribute::Blue);
pub const WHITE: usize = idx(Attribute::White);
pub const AMBER: usize = idx(Attribute::Amber);
pub const UV: usize = idx(Attribute::Uv);
pub const CYAN: usize = idx(Attribute::Cyan);
pub const MAGENTA: usize = idx(Attribute::Magenta);
pub const YELLOW: usize = idx(Attribute::Yellow);
pub const COLOR_WHEEL: usize = idx(Attribute::ColorWheel);
pub const PAN: usize = idx(Attribute::Pan);
pub const TILT: usize = idx(Attribute::Tilt);
pub const ZOOM: usize = idx(Attribute::Zoom);
pub const GOBO: usize = idx(Attribute::Gobo);
pub const SHUTTER: usize = idx(Attribute::Shutter);

/// Attributes whose channel ranges are discrete slots: a value selects the
/// slot it falls in and the engine outputs that slot's centre byte.
pub fn is_stepped(a: usize) -> bool {
    matches!(
        ALL[a],
        Attribute::ColorWheel | Attribute::Gobo | Attribute::RotatingGobo | Attribute::Prism
    )
}

/// Attributes that must not crossfade (a fade through a wheel or a shutter
/// would flash intermediate slots / strobe ranges). They snap as soon as the
/// owning cue has any fade progress.
pub fn is_discrete(a: usize) -> bool {
    matches!(
        ALL[a],
        Attribute::ColorWheel
            | Attribute::Gobo
            | Attribute::RotatingGobo
            | Attribute::Prism
            | Attribute::Shutter
            | Attribute::Control
    )
}

/// Additive emitter colours scaled by a virtual dimmer when a fixture has no
/// intensity channel.
pub fn is_additive_color(a: usize) -> bool {
    matches!(
        ALL[a],
        Attribute::Red
            | Attribute::Green
            | Attribute::Blue
            | Attribute::White
            | Attribute::Amber
            | Attribute::Uv
    )
}

pub fn is_mwb_eligible(a: usize) -> bool {
    ALL[a].is_mwb_eligible()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_are_dense_and_consistent() {
        for (i, a) in ALL.iter().enumerate() {
            assert_eq!(idx(*a), i, "{a:?}");
        }
    }

    #[test]
    fn classification() {
        assert!(is_stepped(COLOR_WHEEL));
        assert!(!is_stepped(PAN));
        assert!(is_discrete(SHUTTER));
        assert!(!is_discrete(INTENSITY));
        assert!(is_additive_color(RED));
        assert!(!is_additive_color(CYAN));
        assert!(!is_mwb_eligible(INTENSITY));
        assert!(is_mwb_eligible(PAN));
    }
}
