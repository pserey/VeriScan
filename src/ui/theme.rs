//! Design-system tokens and their application to egui's style.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Theme, Vec2,
};

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Semantic colours. The v1 built-in theme is dark; a light or Omarchy
/// palette can provide another `Tokens` later.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub window: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub field_hover: Color32,
    pub matte: Color32,
    pub divider: Color32,
    pub control_outline: Color32,
    pub text: Color32,
    pub muted_text: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warning: Color32,
    pub error: Color32,
}

pub const DARK: Tokens = Tokens {
    window: hex(0x17191C),
    panel: hex(0x202328),
    field: hex(0x2B3036),
    field_hover: hex(0x363D44),
    matte: hex(0x131313),
    divider: hex(0x3B4148),
    control_outline: hex(0x78828C),
    text: hex(0xF0F2F3),
    muted_text: hex(0xABB3BC),
    accent: hex(0x8EDBC4),
    on_accent: hex(0x10221D),
    warning: hex(0xE7BC7B),
    error: hex(0xFF9D9D),
};

/// The active palette.
pub fn tokens() -> &'static Tokens {
    &DARK
}

pub const CONTROL_HEIGHT: f32 = 32.0;
pub const RADIUS: u8 = 4;
pub const GAP: f32 = 8.0;
pub const GROUP_GAP: f32 = 16.0;
pub const REGION_GAP: f32 = 24.0;
pub const FOCUS_WIDTH: f32 = 2.0;
pub const INSPECTOR_WIDTH: f32 = 332.0;
pub const INSPECTOR_MIN: f32 = 272.0;
pub const CANVAS_MIN: f32 = 400.0;

/// The widest the inspector may grow in a window of `total` width: as wide as
/// leaves the canvas its minimum, and never narrower than the inspector's own
/// minimum.
pub fn inspector_max(total: f32) -> f32 {
    (total - CANVAS_MIN).max(INSPECTOR_MIN)
}

pub fn body() -> FontId {
    FontId::new(14.0, FontFamily::Proportional)
}

pub fn small() -> FontId {
    FontId::new(12.0, FontFamily::Proportional)
}

pub fn mono() -> FontId {
    FontId::new(13.0, FontFamily::Monospace)
}

/// Applies the tokens to every egui style the app can show.
pub fn apply(ctx: &egui::Context) {
    let t = tokens();
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(15.0, FontFamily::Proportional),
            ),
            (TextStyle::Body, body()),
            (TextStyle::Button, body()),
            (TextStyle::Small, small()),
            (TextStyle::Monospace, mono()),
        ]
        .into();
        let spacing = &mut style.spacing;
        spacing.item_spacing = Vec2::new(GAP, GAP);
        spacing.button_padding = Vec2::new(10.0, 6.0);
        spacing.interact_size = Vec2::new(40.0, CONTROL_HEIGHT);
        spacing.combo_width = 150.0;
        spacing.window_margin = Margin::same(16);

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = None;
        v.panel_fill = t.panel;
        v.window_fill = t.panel;
        v.window_stroke = Stroke::new(1.0, t.divider);
        v.extreme_bg_color = t.matte;
        v.faint_bg_color = t.window;
        v.code_bg_color = t.field;
        v.text_edit_bg_color = Some(t.field);
        v.warn_fg_color = t.warning;
        v.error_fg_color = t.error;
        v.hyperlink_color = t.accent;
        v.selection.bg_fill = t.accent.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(FOCUS_WIDTH, t.accent);
        let radius = CornerRadius::same(RADIUS);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = t.panel;
        w.noninteractive.weak_bg_fill = t.panel;
        w.noninteractive.bg_stroke = Stroke::new(1.0, t.divider);
        w.noninteractive.fg_stroke = Stroke::new(1.0, t.text);
        w.noninteractive.corner_radius = radius;
        for (state, fill, outline) in [
            (&mut w.inactive, t.field, t.control_outline),
            (&mut w.hovered, t.field_hover, t.control_outline),
            (&mut w.active, t.field_hover, t.accent),
            (&mut w.open, t.field_hover, t.accent),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, outline);
            state.fg_stroke = Stroke::new(1.0, t.text);
            state.corner_radius = radius;
            state.expansion = 0.0;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_grows_until_the_canvas_reaches_its_minimum() {
        assert_eq!(inspector_max(1600.0), 1200.0);
        assert_eq!(inspector_max(CANVAS_MIN + INSPECTOR_MIN), INSPECTOR_MIN);
        assert_eq!(inspector_max(500.0), INSPECTOR_MIN);
    }
}
