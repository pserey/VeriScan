//! Custom 32×32 SVG icons and theme-aware VeriScan brand lockups, loaded via
//! `egui_extras` and tinted to the active theme's foreground tokens.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    Widget, WidgetInfo,
};

use super::components::focus_ring;
use super::theme::{self, CONTROL_HEIGHT, RADIUS, ThemeMode, tokens};

const LOGO_ASPECT: f32 = 1269.962 / 392.693;

/// The theme-appropriate VeriScan wordmark lockup at `height` logical pixels.
pub fn logo_image(mode: ThemeMode, height: f32) -> egui::Image<'static> {
    let (uri, bytes): (&'static str, &'static [u8]) = match mode {
        ThemeMode::Dark => (
            "bytes://logo/veriscan-logo-dark.svg",
            include_bytes!("../../docs/images/veriscan-logo-dark.svg"),
        ),
        ThemeMode::Light => (
            "bytes://logo/veriscan-logo-light.svg",
            include_bytes!("../../docs/images/veriscan-logo-light.svg"),
        ),
    };
    egui::Image::from_bytes(uri, bytes)
        .fit_to_exact_size(Vec2::new(height * LOGO_ASPECT, height))
        .alt_text("VeriScan")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Crop,
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    MoveLeft,
    MoveRight,
    Remove,
    NewSession,
    Refresh,
    ThemeDark,
    ThemeLight,
    Reset,
    BrowseFolder,
}

impl Icon {
    /// Accessible name for screen readers and UI queries.
    pub fn label(self) -> &'static str {
        match self {
            Icon::Crop => "Crop item",
            Icon::RotateLeft => "Rotate left",
            Icon::RotateRight => "Rotate right",
            Icon::FlipHorizontal => "Flip horizontally",
            Icon::MoveLeft => "Move left",
            Icon::MoveRight => "Move right",
            Icon::Remove => "Remove",
            Icon::NewSession => "New session",
            Icon::Refresh => "Refresh",
            Icon::ThemeDark => "Darkroom",
            Icon::ThemeLight => "Flatbed",
            Icon::Reset => "Reset",
            Icon::BrowseFolder => "Browse…",
        }
    }

    /// Hover tooltip text (including keyboard shortcut where applicable).
    pub fn tooltip(self) -> &'static str {
        match self {
            Icon::Crop => "Crop item",
            Icon::RotateLeft => "Rotate left ([)",
            Icon::RotateRight => "Rotate right (])",
            Icon::FlipHorizontal => "Flip horizontally",
            Icon::MoveLeft => "Move left (Alt+Left)",
            Icon::MoveRight => "Move right (Alt+Right)",
            Icon::Remove => "Remove item (Delete)",
            Icon::NewSession => "Clear the session",
            Icon::Refresh => "Refresh scanners",
            Icon::ThemeDark => "Darkroom (Dark theme)",
            Icon::ThemeLight => "Flatbed (Light theme)",
            Icon::Reset => "Reset adjustments",
            Icon::BrowseFolder => "Choose the folder in your file manager",
        }
    }

    pub fn uri(self) -> &'static str {
        match self {
            Icon::Crop => "bytes://icons/crop.svg",
            Icon::RotateLeft => "bytes://icons/rotate-left.svg",
            Icon::RotateRight => "bytes://icons/rotate-right.svg",
            Icon::FlipHorizontal => "bytes://icons/flip-horizontal.svg",
            Icon::MoveLeft => "bytes://icons/move-left.svg",
            Icon::MoveRight => "bytes://icons/move-right.svg",
            Icon::Remove => "bytes://icons/remove.svg",
            Icon::NewSession => "bytes://icons/new-session.svg",
            Icon::Refresh => "bytes://icons/refresh.svg",
            Icon::ThemeDark => "bytes://icons/theme-dark.svg",
            Icon::ThemeLight => "bytes://icons/theme-light.svg",
            Icon::Reset => "bytes://icons/reset.svg",
            Icon::BrowseFolder => "bytes://icons/browse-folder.svg",
        }
    }

    pub fn bytes(self) -> &'static [u8] {
        match self {
            Icon::Crop => include_bytes!("../../assets/icons/crop.svg"),
            Icon::RotateLeft => include_bytes!("../../assets/icons/rotate-left.svg"),
            Icon::RotateRight => include_bytes!("../../assets/icons/rotate-right.svg"),
            Icon::FlipHorizontal => include_bytes!("../../assets/icons/flip-horizontal.svg"),
            Icon::MoveLeft => include_bytes!("../../assets/icons/move-left.svg"),
            Icon::MoveRight => include_bytes!("../../assets/icons/move-right.svg"),
            Icon::Remove => include_bytes!("../../assets/icons/remove.svg"),
            Icon::NewSession => include_bytes!("../../assets/icons/new-session.svg"),
            Icon::Refresh => include_bytes!("../../assets/icons/refresh.svg"),
            Icon::ThemeDark => include_bytes!("../../assets/icons/theme-dark.svg"),
            Icon::ThemeLight => include_bytes!("../../assets/icons/theme-light.svg"),
            Icon::Reset => include_bytes!("../../assets/icons/reset.svg"),
            Icon::BrowseFolder => include_bytes!("../../assets/icons/browse-folder.svg"),
        }
    }

    /// Paints the icon at `rect`, tinted to `colour`.
    pub fn paint(self, ui: &Ui, rect: Rect, colour: Color32) {
        egui::Image::from_bytes(self.uri(), self.bytes())
            .fit_to_exact_size(rect.size())
            .tint(colour)
            .paint_at(ui, rect);
    }
}

/// A square icon-only button with an accessible label and hover tooltip.
pub struct IconButton {
    icon: Icon,
    side: f32,
    busy: bool,
    tooltip: Option<&'static str>,
}

impl IconButton {
    pub fn new(icon: Icon) -> Self {
        Self {
            icon,
            side: CONTROL_HEIGHT,
            busy: false,
            tooltip: None,
        }
    }

    pub fn side(mut self, side: f32) -> Self {
        self.side = side;
        self
    }

    /// Shows a spinner instead of the icon and ignores clicks.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn tooltip(mut self, tooltip: &'static str) -> Self {
        self.tooltip = Some(tooltip);
        self
    }
}

impl Widget for IconButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let enabled = ui.is_enabled();
        let sense = if self.busy {
            Sense::hover()
        } else {
            Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(self.side), sense);
        let label = self.icon.label();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
        if ui.is_rect_visible(rect) {
            let t = tokens();
            let ready = enabled && !self.busy;
            let pressed = ready && response.is_pointer_button_down_on();
            let hovered = ready && response.hovered();
            let (fill, fg, outline) = if !enabled {
                (t.field, t.subtle_text, t.divider)
            } else if pressed {
                (t.field_active, t.text, t.accent)
            } else if hovered {
                (t.field_hover, t.text, t.control_outline_hover)
            } else {
                (t.field, t.text, t.control_outline)
            };
            let painter = ui.painter();
            painter.rect(
                rect,
                CornerRadius::same(RADIUS),
                fill,
                Stroke::new(1.0, outline),
                StrokeKind::Inside,
            );
            let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
            if self.busy {
                egui::Spinner::new().color(fg).paint_at(ui, icon_rect);
            } else {
                self.icon.paint(ui, icon_rect, fg);
            }
            if response.has_focus() {
                focus_ring(ui, rect);
            }
        }
        response.on_hover_text(self.tooltip.unwrap_or_else(|| self.icon.tooltip()))
    }
}

/// A compact secondary button combining a 16×16 SVG icon with a text label.
pub struct IconTextButton<'a> {
    icon: Icon,
    label: &'a str,
    tooltip: Option<&'a str>,
}

impl<'a> IconTextButton<'a> {
    pub fn new(icon: Icon, label: &'a str) -> Self {
        Self {
            icon,
            label,
            tooltip: None,
        }
    }

    pub fn tooltip(mut self, tooltip: &'a str) -> Self {
        self.tooltip = Some(tooltip);
        self
    }
}

impl Widget for IconTextButton<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let t = tokens();
        let enabled = ui.is_enabled();
        let font = theme::button();
        let galley = ui
            .painter()
            .layout_no_wrap(self.label.to_owned(), font.clone(), t.text);
        let icon_side = 16.0;
        let pad_left = 10.0;
        let gap = 6.0;
        let pad_right = 12.0;
        let size = Vec2::new(
            pad_left + icon_side + gap + galley.size().x + pad_right,
            CONTROL_HEIGHT,
        );
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, self.label));
        if ui.is_rect_visible(rect) {
            let pressed = enabled && response.is_pointer_button_down_on();
            let hovered = enabled && response.hovered();
            let (fill, fg, outline) = if !enabled {
                (t.field, t.subtle_text, t.divider)
            } else if pressed {
                (t.field_active, t.text, t.accent)
            } else if hovered {
                (t.field_hover, t.text, t.control_outline_hover)
            } else {
                (t.field, t.text, t.control_outline)
            };
            let painter = ui.painter();
            painter.rect(
                rect,
                CornerRadius::same(RADIUS),
                fill,
                Stroke::new(1.0, outline),
                StrokeKind::Inside,
            );
            let icon_rect = Rect::from_center_size(
                egui::pos2(rect.left() + pad_left + icon_side / 2.0, rect.center().y),
                Vec2::splat(icon_side),
            );
            self.icon.paint(ui, icon_rect, fg);
            painter.text(
                egui::pos2(icon_rect.right() + gap, rect.center().y),
                Align2::LEFT_CENTER,
                self.label,
                font,
                fg,
            );
            if response.has_focus() {
                focus_ring(ui, rect);
            }
        }
        match self.tooltip {
            Some(tip) => response.on_hover_text(tip),
            None => response,
        }
    }
}
