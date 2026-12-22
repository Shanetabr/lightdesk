//! LightDesk Home is the source of all application chrome, including detached popups.
use eframe::egui::{self, vec2, Button, Color32, FontId, RichText, Stroke};

pub const ACCENT: Color32 = Color32::from_rgb(206, 179, 255);
pub const MUTED: Color32 = Color32::from_rgb(202, 198, 217);
const TEXT: Color32 = Color32::from_rgb(241, 238, 249);

pub fn home_style(style: &mut egui::Style) {
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::proportional(20.0));
    for text in [egui::TextStyle::Body, egui::TextStyle::Button] {
        style.text_styles.insert(text, FontId::proportional(14.5));
    }
    style.spacing.button_padding = vec2(9.0, 5.0);
    style.spacing.item_spacing = vec2(7.0, 4.0);
    style.spacing.interact_size.y = 23.0;
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.window_margin = egui::Margin::same(16);
    apply(&mut style.visuals, panel(crate::stage::NEUTRAL));
}

pub fn panel(tint: Color32) -> Color32 {
    Color32::from_rgb(23, 24, 34).lerp_to_gamma(tint, 0.53)
}

pub fn apply(v: &mut egui::Visuals, base: Color32) {
    let raised = |amount| base.lerp_to_gamma(Color32::WHITE, amount);
    v.panel_fill = base;
    v.window_fill = raised(0.035);
    v.window_stroke = Stroke::new(1.0, raised(0.19));
    v.window_corner_radius = 16.into();
    v.menu_corner_radius = 10.into();
    v.extreme_bg_color = base.lerp_to_gamma(Color32::BLACK, 0.30);
    v.faint_bg_color = Color32::from_white_alpha(10);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = base.lerp_to_gamma(ACCENT, 0.32);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    let w = &mut v.widgets;
    for (widget, level) in [
        (&mut w.noninteractive, 0.055),
        (&mut w.inactive, 0.12),
        (&mut w.hovered, 0.19),
        (&mut w.active, 0.24),
        (&mut w.open, 0.20),
    ] {
        widget.corner_radius = 7.into();
        widget.bg_fill = raised(level);
        widget.weak_bg_fill = widget.bg_fill;
        widget.fg_stroke.color = TEXT;
        widget.bg_stroke = Stroke::NONE;
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, raised(0.13));
    w.hovered.bg_stroke = Stroke::new(1.0, raised(0.30));
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.open.bg_stroke = w.active.bg_stroke;
}

pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style()).inner_margin(18)
}

pub fn primary(label: &str) -> Button<'static> {
    Button::new(
        RichText::new(label.to_owned())
            .strong()
            .color(Color32::from_rgb(30, 23, 39)),
    )
    .fill(ACCENT)
    .min_size(vec2(0.0, 32.0))
}

pub fn playback(label: &str, running: bool, width: f32) -> Button<'static> {
    let button = primary(label).min_size(vec2(width, 33.0));
    if running {
        button.fill(Color32::from_rgb(255, 141, 174))
    } else {
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlays_and_fields_follow_the_stage_while_the_accent_stays_constant() {
        let mut v = egui::Visuals::dark();
        apply(&mut v, panel(crate::stage::NEUTRAL));
        let neutral = v.clone();
        apply(&mut v, panel(Color32::from_rgb(131, 42, 68)));
        assert_ne!(neutral.panel_fill, v.panel_fill);
        assert_ne!(neutral.window_fill, v.window_fill);
        assert_ne!(neutral.extreme_bg_color, v.extreme_bg_color);
        assert_ne!(neutral.widgets.inactive.bg_fill, v.widgets.inactive.bg_fill);
        assert_eq!(neutral.selection.stroke, v.selection.stroke);
    }
}
