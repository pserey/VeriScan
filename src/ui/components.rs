//! Shared controls: inspector sections, option rows, action buttons, and the
//! job status line.

use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, CornerRadius, Layout, Response, RichText, Role, Sense, Stroke, StrokeKind,
    Ui, Vec2, WidgetInfo,
};

use super::icons::Icon;
use super::theme::{
    self, CONTROL_HEIGHT, FOCUS_WIDTH, GAP, GROUP_GAP, RADIUS, RADIUS_LG, RADIUS_SM, ThemeMode,
    tokens,
};
use crate::scanner::Progress;

/// A short heading followed by aligned option rows.
pub fn section<R>(ui: &mut Ui, heading: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(GROUP_GAP / 2.0);
    ui.label(
        RichText::new(heading)
            .font(theme::section())
            .color(tokens().text),
    );
    ui.add_space(2.0);
    let result = contents(ui);
    ui.add_space(GROUP_GAP / 2.0);
    result
}

/// Width given to option labels so values line up.
const LABEL_WIDTH: f32 = 116.0;

/// Label on the left and value on the right. On narrow widths the label sits
/// above the value. The label names the control for assistive technology.
pub fn option_row(ui: &mut Ui, label: &str, value: impl FnOnce(&mut Ui) -> Response) -> Response {
    let text = RichText::new(label).color(tokens().muted_text);
    let narrow = ui.available_width() < LABEL_WIDTH + 140.0;
    if narrow {
        let label = ui.label(text);
        return value(ui).labelled_by(label.id);
    }
    ui.horizontal(|ui| {
        let label = ui
            .allocate_ui_with_layout(
                Vec2::new(LABEL_WIDTH, CONTROL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(LABEL_WIDTH);
                    ui.label(text)
                },
            )
            .inner;
        value(ui).labelled_by(label.id)
    })
    .inner
}

/// A muted explanatory line, for example why a control is disabled.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(tokens().subtle_text));
}

/// An inline validation message paired with the error colour.
pub fn invalid(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(tokens().error));
}

/// How an action button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonState {
    Ready,
    /// Not available right now; drawn dimmed and not clickable.
    Disabled,
    /// This button started the current job: keeps its label, shows a spinner,
    /// and ignores clicks.
    Busy,
}

/// A verb button. `primary` draws the accent fill (one per context).
pub fn action_button(ui: &mut Ui, label: &str, primary: bool, state: ButtonState) -> Response {
    let t = tokens();
    let font = theme::button();
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), t.text);
    let spinner = 14.0;
    let busy = state == ButtonState::Busy;
    let extra = if busy { spinner + 6.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 24.0 + extra, CONTROL_HEIGHT);
    let sense = if state == ButtonState::Ready {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response
        .widget_info(|| WidgetInfo::labeled(Role::Button, state != ButtonState::Disabled, label));
    if ui.is_rect_visible(rect) {
        let ready = state == ButtonState::Ready;
        let pressed = ready && response.is_pointer_button_down_on();
        let hovered = ready && response.hovered();
        let (fill, text, outline) = match (primary, state) {
            (true, ButtonState::Disabled) => (t.field, t.subtle_text, t.divider),
            (true, _) if pressed => (t.accent_pressed, t.on_accent, t.accent_pressed),
            (true, _) if hovered => (t.accent_hover, t.on_accent, t.accent_hover),
            (true, _) => (t.accent, t.on_accent, t.accent),
            (false, ButtonState::Disabled) => (t.field, t.subtle_text, t.divider),
            (false, _) if pressed => (t.field_active, t.text, t.accent),
            (false, _) if hovered => (t.field_hover, t.text, t.control_outline_hover),
            (false, _) => (t.field, t.text, t.control_outline),
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(RADIUS), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(RADIUS),
            Stroke::new(1.0, outline),
            StrokeKind::Inside,
        );
        let mut x = rect.left() + 12.0;
        if busy {
            let spin_rect = egui::Rect::from_center_size(
                egui::pos2(x + spinner / 2.0, rect.center().y),
                Vec2::splat(spinner),
            );
            egui::Spinner::new().color(text).paint_at(ui, spin_rect);
            x += spinner + 6.0;
        }
        painter.text(
            egui::pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            text,
        );
        if response.has_focus() {
            focus_ring(ui, rect);
        }
    }
    response
}

/// A subtle 1 px vertical hairline separator for bars and toolbars.
pub fn hairline_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let x = rect.center().x;
        ui.painter().line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(1.0, tokens().divider),
        );
    }
}

/// A compact 2-icon `[ Darkroom | Flatbed ]` segmented pill. Returns the newly
/// chosen mode if the user clicked a different segment.
pub fn theme_switcher(ui: &mut Ui, current: ThemeMode) -> Option<ThemeMode> {
    let t = tokens();
    let mut chosen = None;
    egui::Frame::NONE
        .fill(t.matte)
        .stroke(Stroke::new(1.0, t.divider))
        .corner_radius(CornerRadius::same(RADIUS_LG))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(28.0 * 2.0 + 2.0, 28.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (mode, icon) in [
                        (ThemeMode::Dark, Icon::ThemeDark),
                        (ThemeMode::Light, Icon::ThemeLight),
                    ] {
                        let active = current == mode;
                        let (rect, response) =
                            ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                        response.widget_info(|| {
                            WidgetInfo::selected(Role::Button, true, active, icon.label())
                        });
                        if ui.is_rect_visible(rect) {
                            let hovered = response.hovered();
                            let (fill, outline, fg) = if active {
                                (t.field_hover, Some(t.control_outline), t.text)
                            } else if hovered {
                                (t.field, None, t.text)
                            } else {
                                (egui::Color32::TRANSPARENT, None, t.muted_text)
                            };
                            let painter = ui.painter();
                            if fill != egui::Color32::TRANSPARENT {
                                painter.rect_filled(rect, CornerRadius::same(RADIUS), fill);
                            }
                            if let Some(outline) = outline {
                                painter.rect_stroke(
                                    rect,
                                    CornerRadius::same(RADIUS),
                                    Stroke::new(1.0, outline),
                                    StrokeKind::Inside,
                                );
                            }
                            let icon_rect =
                                egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0));
                            icon.paint(ui, icon_rect, fg);
                            if response.has_focus() {
                                focus_ring(ui, rect);
                            }
                        }
                        if response.on_hover_text(icon.tooltip()).clicked() && !active {
                            chosen = Some(mode);
                        }
                    }
                },
            );
        });
    chosen
}

/// The 2 pt accent focus outline.
pub fn focus_ring(ui: &Ui, rect: egui::Rect) {
    ui.painter().rect_stroke(
        rect.expand(2.0),
        CornerRadius::same(RADIUS + 2),
        Stroke::new(FOCUS_WIDTH, tokens().accent),
        StrokeKind::Outside,
    );
}

/// `m:ss` for the elapsed counter.
pub fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Phase, elapsed time, and progress, shared by every job type.
pub fn job_status(ui: &mut Ui, phase: &str, elapsed: Duration, progress: Progress) {
    let t = tokens();
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(14.0).color(t.accent));
        ui.label(RichText::new(phase).color(t.text).strong());
        ui.label(
            RichText::new(format_elapsed(elapsed))
                .font(theme::mono())
                .color(t.muted_text),
        );
        let width = (ui.available_width() - GAP).clamp(60.0, 220.0);
        match progress {
            Progress::Fraction(fraction) => {
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(width)
                        .desired_height(8.0)
                        .corner_radius(CornerRadius::same(RADIUS_SM))
                        .fill(t.accent),
                );
                ui.label(
                    RichText::new(format!("{:.0}%", fraction * 100.0))
                        .font(theme::mono())
                        .color(t.muted_text),
                );
            }
            Progress::Indeterminate => {
                ui.add(
                    egui::ProgressBar::new(0.0)
                        .desired_width(width)
                        .desired_height(8.0)
                        .corner_radius(CornerRadius::same(RADIUS_SM))
                        .animate(true)
                        .fill(t.accent),
                );
            }
        }
    });
}

/// Human-readable byte count.
pub fn format_bytes(bytes: f64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_status_formats() {
        assert_eq!(format_elapsed(Duration::from_secs(75)), "1:15");
        assert_eq!(format_elapsed(Duration::from_millis(999)), "0:00");
        assert_eq!(format_bytes(999.0), "999 B");
        assert_eq!(format_bytes(49_800_000.0), "49.8 MB");
    }

    #[test]
    fn adjustment_slider_double_click_commits_neutral() {
        let ctx = egui::Context::default();
        let setting = crate::color::Setting::Gamma;
        let (min, max) = setting.range();
        let mut buffer = None;

        let mut step = |time: f64,
                        value: f64,
                        events: Vec<egui::Event>|
         -> (Option<AdjustEvent>, egui::Rect, egui::Rect) {
            let mut got = None;
            let mut slider_rect = egui::Rect::NOTHING;
            let mut label_rect = egui::Rect::NOTHING;
            let raw = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let inner = ui
                        .scope(|ui| {
                            ui.set_width(260.0);
                            got = adjustment_slider(ui, setting, value, &mut buffer);
                        })
                        .response
                        .rect;
                    slider_rect = egui::Rect::from_min_max(
                        egui::pos2(inner.left(), inner.bottom() - 18.0),
                        inner.right_bottom(),
                    );
                    label_rect =
                        egui::Rect::from_min_size(inner.left_top(), egui::vec2(50.0, 18.0));
                });
            });
            out.textures_delta.clear();
            (got, slider_rect, label_rect)
        };

        let (_, slider_rect, label_rect) = step(0.0, 1.8, vec![]);
        let rail = slider_rect.shrink2(Vec2::new(slider_rect.height() / 2.0, 0.0));
        let handle_x = rail.left() + ((1.8 - min) / (max - min)) as f32 * rail.width();
        let handle = egui::pos2(handle_x, rail.center().y);

        let press = |pos: egui::Pos2| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let release = |pos: egui::Pos2| {
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };

        step(0.10, 1.8, vec![egui::Event::PointerMoved(handle)]);
        let e1 = step(0.12, 1.8, press(handle)).0;
        let e2 = step(0.14, 1.8, release(handle)).0;
        let e3 = step(0.18, 1.8, press(handle)).0;
        let e4 = step(0.20, 1.8, release(handle)).0;
        assert!(
            [e1, e2, e3, e4]
                .iter()
                .any(|e| *e == Some(AdjustEvent::Commit(setting.neutral()))),
            "expected Commit(neutral) on handle double-click"
        );

        step(
            1.00,
            1.8,
            vec![egui::Event::PointerMoved(label_rect.center())],
        );
        let l1 = step(1.02, 1.8, press(label_rect.center())).0;
        let l2 = step(1.04, 1.8, release(label_rect.center())).0;
        let l3 = step(1.08, 1.8, press(label_rect.center())).0;
        let l4 = step(1.10, 1.8, release(label_rect.center())).0;
        assert!(
            [l1, l2, l3, l4]
                .iter()
                .any(|e| *e == Some(AdjustEvent::Commit(setting.neutral()))),
            "expected Commit(neutral) on label double-click"
        );
    }
}

/// What happened to an adjustment control this frame.
#[derive(Debug, Clone, PartialEq)]
pub enum AdjustEvent {
    /// Slider drag or arrow key: apply at once.
    Drag(f64),
    /// A typed value was committed with Enter or by leaving the field.
    Commit(f64),
    /// The typed text is not a number.
    Unreadable(String),
}

/// Label and a right-aligned editable value above a full-width slider, with
/// a marker at the neutral value. Slider, keys, and typing all edit one
/// setting.
pub fn adjustment_slider(
    ui: &mut Ui,
    setting: crate::color::Setting,
    value: f64,
    buffer: &mut Option<String>,
) -> Option<AdjustEvent> {
    let t = tokens();
    let (min, max) = setting.range();
    let decimals = setting.decimals();
    let mut event = None;
    let field_id = ui.make_persistent_id(("adjust-value", setting.label()));
    let label = ui
        .horizontal(|ui| {
            let label = ui.add(
                egui::Label::new(RichText::new(setting.label()).color(t.text))
                    .selectable(false)
                    .sense(Sense::click()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let focused = ui.memory(|m| m.has_focus(field_id));
                let mut text = if focused {
                    buffer
                        .get_or_insert_with(|| format!("{value:.decimals$}"))
                        .clone()
                } else {
                    *buffer = None;
                    format!("{value:.decimals$}")
                };
                let response = ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .id(field_id)
                            .desired_width(68.0)
                            .align(egui::Align2::RIGHT_CENTER)
                            .font(theme::mono()),
                    )
                    .labelled_by(label.id);
                if response.has_focus() || response.lost_focus() {
                    *buffer = Some(text.clone());
                }
                if response.lost_focus() {
                    let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let typed = buffer.take().unwrap_or_default();
                    if !cancelled {
                        event = Some(match typed.trim().replace(',', ".").parse::<f64>() {
                            Ok(v) => AdjustEvent::Commit(v),
                            Err(_) => AdjustEvent::Unreadable(format!(
                                "{} needs a number between {min} and {max}.",
                                setting.label()
                            )),
                        });
                    }
                }
            });
            label
        })
        .inner;
    let mut slider_value = value;
    ui.spacing_mut().slider_width = ui.available_width() - 4.0;
    let response = ui
        .add(
            egui::Slider::new(&mut slider_value, min..=max)
                .show_value(false)
                .smallest_positive(10f64.powi(-(decimals as i32))),
        )
        .labelled_by(label.id);
    // The neutral marker sits just under the rail.
    let rail = response
        .rect
        .shrink2(Vec2::new(response.rect.height() / 2.0, 0.0));
    let x = rail.left() + ((setting.neutral() - min) / (max - min)) as f32 * rail.width();
    ui.painter().line_segment(
        [
            egui::pos2(x, rail.bottom() - 2.0),
            egui::pos2(x, rail.bottom() + 2.0),
        ],
        Stroke::new(1.5, t.muted_text),
    );
    let handle_x = rail.left() + ((slider_value - min) / (max - min)) as f32 * rail.width();
    let handle_radius = (response.rect.height() / 2.0).max(10.0);
    let (double_clicked, pointer) = ui.input(|i| {
        (
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary),
            i.pointer.interact_pos().or(i.pointer.latest_pos()),
        )
    });
    let handle_double_clicked = (response.double_clicked()
        || (response.contains_pointer() && double_clicked))
        && pointer
            .is_some_and(|p| p.distance(egui::pos2(handle_x, rail.center().y)) <= handle_radius);
    if label.double_clicked() || handle_double_clicked {
        *buffer = None;
        event = Some(AdjustEvent::Commit(setting.neutral()));
    } else if response.changed() && event.is_none() {
        event = Some(AdjustEvent::Drag(slider_value));
    }
    event
}
