//! Design-system tokens, IBM Plex typography, Darkroom/Flatbed palettes,
//! and their application to egui.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle, Theme, Vec2,
};

pub use crate::prefs::ThemeMode;

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

static ACTIVE_MODE: AtomicU8 = AtomicU8::new(0); // 0 = Dark, 1 = Light

/// The currently applied theme mode.
pub fn mode() -> ThemeMode {
    match ACTIVE_MODE.load(Ordering::Relaxed) {
        1 => ThemeMode::Light,
        _ => ThemeMode::Dark,
    }
}

/// Semantic colours for Darkroom (dark) and Flatbed (light).
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub dark: bool,
    pub window: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub field_hover: Color32,
    pub field_active: Color32,
    pub matte: Color32,
    pub divider: Color32,
    pub control_outline: Color32,
    pub control_outline_hover: Color32,
    pub text: Color32,
    pub slate: Color32,
    pub muted_text: Color32,
    pub subtle_text: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_text: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub reticle_active: Color32,
    pub reticle_secondary: Color32,
    pub reticle_casing: Color32,
}

pub const DARK: Tokens = Tokens {
    dark: true,
    window: hex(0x141619),
    panel: hex(0x1B1E23),
    field: hex(0x23272E),
    field_hover: hex(0x2C313A),
    field_active: hex(0x343A45),
    matte: hex(0x0D0E10),
    divider: hex(0x2A2F37),
    control_outline: hex(0x464E5C),
    control_outline_hover: hex(0x677285),
    text: hex(0xF5F6F8),
    slate: hex(0xBCC5D4),
    muted_text: hex(0x9AA4B4),
    subtle_text: hex(0x7D8798),
    accent: hex(0xBF5454),
    accent_hover: hex(0xB04848),
    accent_pressed: hex(0x9E3E3E),
    accent_text: hex(0xDC7A7A),
    on_accent: hex(0xFFFFFF),
    success: hex(0x63A987),
    warning: hex(0xD9A75A),
    error: hex(0xF07878),
    reticle_active: hex(0xFFFFFF),
    reticle_secondary: hex(0xBCC5D4),
    reticle_casing: Color32::from_black_alpha(185),
};

pub const LIGHT: Tokens = Tokens {
    dark: false,
    window: hex(0xEDEEF1),
    panel: hex(0xF5F5F5),
    field: hex(0xFFFFFF),
    field_hover: hex(0xF0F2F6),
    field_active: hex(0xE4E8EF),
    matte: hex(0xE4E7ED),
    divider: hex(0xD6DCE6),
    control_outline: hex(0xB0BACB),
    control_outline_hover: hex(0x7D899E),
    text: hex(0x111317),
    slate: hex(0x4B5566),
    muted_text: hex(0x525D6F),
    subtle_text: hex(0x5F6A7D),
    accent: hex(0xBF5454),
    accent_hover: hex(0xAC4747),
    accent_pressed: hex(0x963C3C),
    accent_text: hex(0xA63E3E),
    on_accent: hex(0xFFFFFF),
    success: hex(0x2D7A56),
    warning: hex(0x8F5E0E),
    error: hex(0xC43232),
    reticle_active: hex(0xFFFFFF),
    reticle_secondary: hex(0xBCC5D4),
    reticle_casing: Color32::from_black_alpha(185),
};

/// The active palette.
pub fn tokens() -> &'static Tokens {
    match mode() {
        ThemeMode::Dark => &DARK,
        ThemeMode::Light => &LIGHT,
    }
}

pub const CONTROL_HEIGHT: f32 = 32.0;
pub const RADIUS_SM: u8 = 2;
pub const RADIUS: u8 = 4;
pub const RADIUS_LG: u8 = 6;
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

pub fn font_medium() -> FontFamily {
    FontFamily::Name("plex-medium".into())
}

pub fn font_semibold() -> FontFamily {
    FontFamily::Name("plex-semibold".into())
}

pub fn heading() -> FontId {
    FontId::new(15.0, font_semibold())
}

pub fn section() -> FontId {
    FontId::new(13.0, font_semibold())
}

pub fn body() -> FontId {
    FontId::new(14.0, FontFamily::Proportional)
}

pub fn button() -> FontId {
    FontId::new(14.0, font_medium())
}

pub fn small() -> FontId {
    FontId::new(12.0, FontFamily::Proportional)
}

pub fn mono() -> FontId {
    FontId::new(13.0, FontFamily::Monospace)
}

/// Registers the bundled IBM Plex Sans and IBM Plex Mono fonts with egui.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "plex-regular".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "fonts/IBMPlexSans-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "plex-medium".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "fonts/IBMPlexSans-Medium.ttf"
        ))),
    );
    fonts.font_data.insert(
        "plex-semibold".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "fonts/IBMPlexSans-SemiBold.ttf"
        ))),
    );
    fonts.font_data.insert(
        "plex-mono".into(),
        Arc::new(FontData::from_static(include_bytes!(
            "fonts/IBMPlexMono-Regular.ttf"
        ))),
    );

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "plex-regular".into());
    let fallback = proportional.clone();

    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "plex-mono".into());

    let mut medium = vec!["plex-medium".into()];
    medium.extend(fallback.iter().cloned());
    fonts.families.insert(font_medium(), medium);

    let mut semibold = vec!["plex-semibold".into()];
    semibold.extend(fallback);
    fonts.families.insert(font_semibold(), semibold);

    ctx.set_fonts(fonts);
}

/// Applies the selected theme tokens to every egui style the app can show.
pub fn apply(ctx: &egui::Context, selected: ThemeMode) {
    ACTIVE_MODE.store(
        match selected {
            ThemeMode::Dark => 0,
            ThemeMode::Light => 1,
        },
        Ordering::Relaxed,
    );
    let t = tokens();
    let egui_theme = if t.dark { Theme::Dark } else { Theme::Light };
    ctx.set_theme(egui_theme);
    ctx.style_mut_of(egui_theme, |style| {
        style.text_styles = [
            (TextStyle::Heading, heading()),
            (TextStyle::Body, body()),
            (TextStyle::Button, button()),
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
        v.dark_mode = t.dark;
        v.override_text_color = None;
        v.panel_fill = t.panel;
        v.window_fill = t.panel;
        v.window_stroke = Stroke::new(1.0, t.divider);
        v.window_corner_radius = CornerRadius::same(RADIUS_LG);
        v.extreme_bg_color = t.matte;
        v.faint_bg_color = t.window;
        v.code_bg_color = t.field;
        v.text_edit_bg_color = Some(t.field);
        v.warn_fg_color = t.warning;
        v.error_fg_color = t.error;
        v.hyperlink_color = t.accent_text;
        v.selection.bg_fill = t.accent.gamma_multiply(0.28);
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
            (&mut w.hovered, t.field_hover, t.control_outline_hover),
            (&mut w.active, t.field_active, t.accent),
            (&mut w.open, t.field_active, t.accent),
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

    #[test]
    fn theme_mode_switches_active_palette() {
        let ctx = egui::Context::default();
        apply(&ctx, ThemeMode::Light);
        assert_eq!(mode(), ThemeMode::Light);
        assert!(!tokens().dark);
        assert_eq!(tokens().panel, LIGHT.panel);

        apply(&ctx, ThemeMode::Dark);
        assert_eq!(mode(), ThemeMode::Dark);
        assert!(tokens().dark);
        assert_eq!(tokens().panel, DARK.panel);
    }
}
