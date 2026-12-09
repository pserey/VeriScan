//! The VeriScan window: device bar, canvas, inspector, session thumbnails,
//! and the action and status footer.

use std::time::Duration;

use eframe::egui::{
    self, Align, ComboBox, CornerRadius, Frame, Key, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use super::canvas::{self, CanvasState, Textures};
use super::components::{ButtonState, action_button, focus_ring, format_bytes, job_status};
use super::inspector::{self, InspectorState, PaneId};
use super::theme::{self, CANVAS_MIN, INSPECTOR_MAX, INSPECTOR_MIN, INSPECTOR_WIDTH, tokens};
use crate::workspace::{Action, NoticeLevel, View, Workspace};

/// How often to repaint while a job runs, so elapsed time keeps moving even
/// when the scanner worker is blocked.
const JOB_REPAINT: Duration = Duration::from_millis(100);

pub struct VeriScanApp {
    ws: Workspace,
    canvas: CanvasState,
    textures: Textures,
    logo: Option<egui::TextureHandle>,
    inspector: InspectorState,
    confirm: Option<Confirm>,
    /// The user confirmed closing with unexported captures.
    allow_close: bool,
}

/// A question that must be answered before continuing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    NewSession,
    Close,
}

impl VeriScanApp {
    pub fn new(ws: Workspace) -> Self {
        Self {
            ws,
            canvas: CanvasState::default(),
            textures: Textures::default(),
            logo: None,
            inspector: InspectorState::default(),
            confirm: None,
            allow_close: false,
        }
    }
}

impl VeriScanApp {
    pub fn workspace(&self) -> &Workspace {
        &self.ws
    }

    pub fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.ws
    }

    /// The open confirmation, if any.
    pub fn confirmation(&self) -> Option<Confirm> {
        self.confirm
    }

    /// Asks before clearing a session that has captures.
    pub fn request_new_session(&mut self) {
        if self.ws.session.is_empty() {
            self.ws.new_session();
        } else {
            self.confirm = Some(Confirm::NewSession);
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(confirm) = self.confirm else { return };
        let t = tokens();
        let unexported = self.ws.unexported_count();
        let count = self.ws.session.len();
        let (title, body, go) = match confirm {
            Confirm::NewSession => (
                "Start a new session?",
                if unexported > 0 {
                    format!(
                        "This removes {count} item{} from the session. {unexported} {} not been exported.",
                        plural(count),
                        if unexported == 1 { "has" } else { "have" }
                    )
                } else {
                    format!(
                        "This removes {count} item{} from the session. Exported files are kept.",
                        plural(count)
                    )
                },
                "New session",
            ),
            Confirm::Close => (
                "Close VeriScan?",
                format!(
                    "{unexported} item{} not exported yet, or changed since the last export. Closing discards {}.",
                    plural(unexported),
                    if unexported == 1 { "it" } else { "them" },
                ),
                "Close without exporting",
            ),
        };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.label(RichText::new(title).heading().strong());
            ui.add_space(6.0);
            ui.label(RichText::new(body).color(t.text));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let keep = ui.button("Keep working");
                if ui.button(go).clicked() {
                    answer = Some(true);
                }
                if keep.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    answer = Some(false);
                }
                if ui.memory(|m| m.focused().is_none()) {
                    keep.request_focus();
                }
            });
        });
        match answer {
            Some(true) => {
                self.confirm = None;
                match confirm {
                    Confirm::NewSession => self.ws.new_session(),
                    Confirm::Close => {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    /// The canvas viewport from the last frame, for tests and tools.
    pub fn canvas_viewport(&self) -> Option<crate::crop::Viewport> {
        self.canvas.viewport()
    }
}

impl eframe::App for VeriScanApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.ws.poll();
        if self.ws.is_busy() {
            ui.ctx().request_repaint_after(JOB_REPAINT);
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                self.ws.cancel();
            }
        }
        if ui.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.ws.unexported_count() > 0
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Confirm::Close);
        }
        item_shortcuts(ui, &mut self.ws);
        let ids: Vec<u64> = self.ws.session.iter().map(|c| c.id).collect();
        self.textures.retain(&ids);
        let t = tokens();
        let logo = self.logo.get_or_insert_with(|| {
            let logo = eframe::icon_data::from_png_bytes(include_bytes!("veriscan-logo-dark.png"))
                .expect("the embedded VeriScan logo must be a valid PNG");
            let size = [logo.width as usize, logo.height as usize];
            ui.ctx().load_texture(
                "VeriScan logo",
                egui::ColorImage::from_rgba_unmultiplied(size, &logo.rgba),
                egui::TextureOptions::LINEAR,
            )
        });

        egui::Panel::top("device-bar")
            .frame(
                Frame::NONE
                    .fill(t.panel)
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| device_bar(ui, &mut self.ws, logo));
        egui::Panel::bottom("footer")
            .frame(
                Frame::NONE
                    .fill(t.window)
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| footer(ui, &mut self.ws, self.inspector.active));
        if !self.ws.session.is_empty() {
            let request = egui::Panel::bottom("thumbnails")
                .frame(
                    Frame::NONE
                        .fill(t.window)
                        .inner_margin(Margin::symmetric(14, 8)),
                )
                .show(ui, |ui| thumbnails(ui, &mut self.ws, &mut self.textures))
                .inner;
            if request == Some(SessionRequest::NewSession) {
                self.request_new_session();
            }
        }

        let narrow = ui.available_width() < CANVAS_MIN + INSPECTOR_MIN;
        let inspector_frame = Frame::NONE.fill(t.panel).inner_margin(Margin::same(14));
        if narrow {
            let height = (ui.available_height() * 0.45).max(160.0);
            egui::Panel::bottom("inspector-narrow")
                .frame(inspector_frame)
                .resizable(true)
                .default_size(height)
                .show(ui, |ui| {
                    inspector::show(ui, &mut self.ws, &mut self.inspector)
                });
        } else {
            egui::Panel::right("inspector")
                .frame(inspector_frame)
                .resizable(true)
                .default_size(INSPECTOR_WIDTH)
                .size_range(INSPECTOR_MIN..=INSPECTOR_MAX)
                .show(ui, |ui| {
                    inspector::show(ui, &mut self.ws, &mut self.inspector)
                });
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(t.window))
            .show(ui, |ui| {
                canvas::show(ui, &mut self.ws, &mut self.textures, &mut self.canvas);
            });
        let ctx = ui.ctx().clone();
        self.confirm_dialog(&ctx);
    }
}

fn device_bar(ui: &mut Ui, ws: &mut Workspace, logo: &egui::TextureHandle) {
    let t = tokens();
    ui.horizontal(|ui| {
        let logo_size = logo.size_vec2();
        ui.add(
            egui::Image::new((logo.id(), logo_size * (24.0 / logo_size.y))).alt_text("VeriScan"),
        );
        ui.add_space(12.0);
        let picker_label = ui.label(RichText::new("Scanner").color(t.muted_text));
        // Leave room for Refresh and the connection status in narrow windows.
        let picker_width = (ui.available_width() - 170.0).clamp(100.0, 260.0);
        let current = match (&ws.device, &ws.opening) {
            (_, Some(name)) => format!("Opening {name}…"),
            (Some(device), None) => device.summary.label(),
            (None, None) if ws.devices.is_empty() => "No scanner".into(),
            (None, None) => "Choose a scanner".into(),
        };
        ui.add_enabled_ui(!ws.is_busy(), |ui| {
            ComboBox::from_id_salt("device.picker")
                .width(picker_width)
                .truncate()
                .selected_text(current)
                .show_ui(ui, |ui| {
                    let selected = ws.device.as_ref().map(|d| d.summary.name.clone());
                    for device in ws.devices.clone() {
                        let label = format!("{} ({})", device.label(), device.name);
                        if ui
                            .selectable_label(
                                selected.as_deref() == Some(device.name.as_str()),
                                label,
                            )
                            .clicked()
                        {
                            ws.select_device(&device.name);
                        }
                    }
                })
                .response
                .labelled_by(picker_label.id);
        });
        let refresh = if ws.discovering {
            ButtonState::Busy
        } else if ws.is_busy() {
            ButtonState::Disabled
        } else {
            ButtonState::Ready
        };
        if action_button(ui, "Refresh", false, refresh).clicked() {
            ws.refresh();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (text, colour) = match (&ws.device, &ws.opening) {
                (_, Some(_)) => ("Connecting", t.warning),
                (Some(_), None) => ("Connected", t.accent),
                (None, None) => ("Not connected", t.muted_text),
            };
            ui.label(RichText::new(text).color(t.muted_text));
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 3.5, colour);
        });
    });
}

/// `[` and `]` turn the selected items left and right, unless text is being
/// typed.
fn item_shortcuts(ui: &mut Ui, ws: &mut Workspace) {
    if ws.view != View::Captured || ui.ctx().text_edit_focused() || ws.selected.is_none() {
        return;
    }
    let (left, right) = ui.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::OpenBracket),
            i.consume_key(egui::Modifiers::NONE, Key::CloseBracket),
        )
    });
    if left || right {
        ws.rotate_selected(right);
    }
}

/// Edit actions for the selected items, for an item's context menu.
fn item_edit_menu(ui: &mut Ui, ws: &mut Workspace) {
    let enabled = ws.can_edit_items();
    let edited = ws
        .session
        .iter()
        .any(|c| ws.is_selected(c.id) && c.is_edited());
    let item = |ui: &mut Ui, label: &str, shortcut: &str, on: bool| {
        let mut button = egui::Button::new(label);
        if !shortcut.is_empty() {
            button = button.shortcut_text(shortcut);
        }
        ui.add_enabled(enabled && on, button).clicked()
    };
    if item(ui, "Rotate left", "[", true) {
        ws.rotate_selected(false);
    }
    if item(ui, "Rotate right", "]", true) {
        ws.rotate_selected(true);
    }
    if item(ui, "Flip horizontally", "", true) {
        ws.flip_selected();
    }
    ui.separator();
    if item(ui, "Crop…", "", ws.can_crop_selected()) {
        ws.begin_post_crop();
        ui.close();
    }
    if item(ui, "Reset edits", "", edited) {
        ws.reset_selected_edits();
        ui.close();
    }
}

/// What the session strip asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionRequest {
    NewSession,
}

fn thumbnail_id(id: u64) -> egui::Id {
    egui::Id::unique(("session-item", id))
}

fn thumbnails(ui: &mut Ui, ws: &mut Workspace, textures: &mut Textures) -> Option<SessionRequest> {
    let t = tokens();
    let mut request = None;
    let mut focus_next: Option<u64> = None;
    ui.horizontal(|ui| {
        let count = ws.selected_ids().len();
        let heading = if count > 1 && ws.view == View::Captured {
            format!("Session · {count} selected")
        } else {
            "Session".to_owned()
        };
        ui.label(RichText::new(heading).color(t.muted_text));
        // Controls stay on the right, away from Preview, Scan, and Export.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let idle = !ws.is_busy();
            if ui
                .add_enabled(idle, egui::Button::new("New session"))
                .on_hover_text("Clear the session")
                .clicked()
            {
                request = Some(SessionRequest::NewSession);
            }
            ui.separator();
            let selected = ws
                .selected_capture()
                .map(|c| c.id)
                .filter(|_| ws.view == View::Captured);
            let position = selected.and_then(|id| ws.session.iter().position(|c| c.id == id));
            let last = ws.session.len().saturating_sub(1);
            if ui
                .add_enabled(idle && selected.is_some(), egui::Button::new("Remove"))
                .on_hover_text("Remove the selected item (Delete)")
                .clicked()
                && let Some(id) = selected
            {
                ws.remove_capture(id);
            }
            if ui
                .add_enabled(
                    idle && position.is_some_and(|p| p < last),
                    egui::Button::new("Move right"),
                )
                .on_hover_text("Alt+Right")
                .clicked()
                && let Some(id) = selected
            {
                ws.move_capture(id, 1);
            }
            if ui
                .add_enabled(
                    idle && position.is_some_and(|p| p > 0),
                    egui::Button::new("Move left"),
                )
                .on_hover_text("Alt+Left")
                .clicked()
                && let Some(id) = selected
            {
                ws.move_capture(id, -1);
            }
            ui.separator();
            canvas::edit_tools(ui, ws);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("thumbnails")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let captures: Vec<_> = ws.session.clone();
                            for (index, capture) in captures.iter().enumerate() {
                                let id = capture.id;
                                let texture = textures.thumbnail(ui.ctx(), capture);
                                let selected = ws.is_selected(id) && ws.view == View::Captured;
                                let shown = ws.selected == Some(id) && ws.view == View::Captured;
                                let size = Vec2::new(72.0, 56.0);
                                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                                let response = ui.interact(rect, thumbnail_id(id), Sense::click());
                                let pending = if capture.exported {
                                    ""
                                } else {
                                    ", not exported"
                                };
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::ListBoxOption,
                                        true,
                                        selected,
                                        format!("Item {}{pending}", index + 1),
                                    )
                                });
                                let painter = ui.painter();
                                painter.rect_filled(rect, CornerRadius::same(3), t.panel);
                                let [w, h] = texture.size();
                                let scale = ((rect.width() - 8.0) / w as f32)
                                    .min((rect.height() - 8.0) / h as f32);
                                let image_rect = egui::Rect::from_center_size(
                                    rect.center(),
                                    Vec2::new(w as f32, h as f32) * scale,
                                );
                                painter.image(
                                    texture.id(),
                                    image_rect,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                                let outline = if selected {
                                    Stroke::new(2.0, t.accent)
                                } else {
                                    Stroke::new(1.0, t.divider)
                                };
                                painter.rect_stroke(
                                    rect,
                                    CornerRadius::same(3),
                                    outline,
                                    StrokeKind::Inside,
                                );
                                let label = (index + 1).to_string();
                                let galley = painter.layout_no_wrap(
                                    label,
                                    theme::small(),
                                    if shown { t.on_accent } else { t.text },
                                );
                                let tag = egui::Rect::from_min_size(
                                    rect.left_top() + Vec2::new(3.0, 3.0),
                                    galley.size() + Vec2::new(6.0, 2.0),
                                );
                                painter.rect_filled(
                                    tag,
                                    2.0,
                                    if shown {
                                        t.accent
                                    } else {
                                        t.window.gamma_multiply(0.9)
                                    },
                                );
                                painter.galley(tag.min + Vec2::new(3.0, 1.0), galley, t.text);
                                if !capture.exported {
                                    // A small dot marks items with changes to export.
                                    painter.circle_filled(
                                        rect.right_top() + Vec2::new(-7.0, 7.0),
                                        3.0,
                                        t.warning,
                                    );
                                }
                                if response.has_focus() {
                                    focus_ring(ui, rect);
                                    ui.memory_mut(|m| {
                                        m.set_focus_lock_filter(
                                            response.id,
                                            egui::EventFilter {
                                                horizontal_arrows: true,
                                                ..Default::default()
                                            },
                                        )
                                    });
                                    let (alt_left, alt_right, left, right, delete) =
                                        ui.input_mut(|i| {
                                            (
                                                i.consume_key(egui::Modifiers::ALT, Key::ArrowLeft),
                                                i.consume_key(
                                                    egui::Modifiers::ALT,
                                                    Key::ArrowRight,
                                                ),
                                                i.consume_key(
                                                    egui::Modifiers::NONE,
                                                    Key::ArrowLeft,
                                                ),
                                                i.consume_key(
                                                    egui::Modifiers::NONE,
                                                    Key::ArrowRight,
                                                ),
                                                i.consume_key(egui::Modifiers::NONE, Key::Delete),
                                            )
                                        });
                                    if !ws.is_busy() {
                                        if alt_left || alt_right {
                                            ws.select_capture(id);
                                            ws.move_capture(id, if alt_left { -1 } else { 1 });
                                            focus_next = Some(id);
                                        } else if left || right {
                                            ws.select_capture(id);
                                            ws.select_neighbour(if left { -1 } else { 1 });
                                            focus_next = ws.selected;
                                        } else if delete {
                                            ws.select_capture(id);
                                            ws.remove_capture(id);
                                            focus_next = ws.selected;
                                        }
                                    }
                                }
                                if response.clicked() {
                                    response.request_focus();
                                    let modifiers = ui.input(|i| i.modifiers);
                                    if modifiers.shift {
                                        ws.select_range(id);
                                    } else if modifiers.command {
                                        ws.toggle_selected(id);
                                    } else {
                                        ws.select_capture(id);
                                    }
                                }
                                // A right-click inside the selection keeps it.
                                if response.secondary_clicked() && !ws.is_selected(id) {
                                    ws.select_capture(id);
                                }
                                response.context_menu(|ui| {
                                    item_edit_menu(ui, ws);
                                    ui.separator();
                                    let position = ws.session.iter().position(|c| c.id == id);
                                    let last = ws.session.len().saturating_sub(1);
                                    let idle = !ws.is_busy();
                                    if ui
                                        .add_enabled(
                                            idle && position.is_some_and(|p| p > 0),
                                            egui::Button::new("Move left"),
                                        )
                                        .clicked()
                                    {
                                        ws.move_capture(id, -1);
                                    }
                                    if ui
                                        .add_enabled(
                                            idle && position.is_some_and(|p| p < last),
                                            egui::Button::new("Move right"),
                                        )
                                        .clicked()
                                    {
                                        ws.move_capture(id, 1);
                                    }
                                    if ui.add_enabled(idle, egui::Button::new("Remove")).clicked() {
                                        ws.remove_capture(id);
                                        ui.close();
                                    }
                                });
                            }
                        });
                    });
            });
        });
    });
    if let Some(id) = focus_next {
        ui.memory_mut(|m| m.request_focus(thumbnail_id(id)));
    }
    request
}

/// Preview resolution and estimated capture size, or the captured item's metadata.
fn idle_summary(ws: &Workspace) -> Option<String> {
    match ws.view {
        View::Preview => {
            let device = ws.device.as_ref()?;
            let area = ws.scan_area()?;
            let dpi = device.settings.resolution?;
            let depth = device.settings.depth.unwrap_or(8);
            let channels = if device.settings.mode.as_deref() == Some("Color") {
                3.0
            } else {
                1.0
            };
            let px = |mm: f64| (mm / 25.4 * dpi).round();
            let (w, h) = (px(area.width), px(area.height));
            let bytes = w * h * channels * f64::from(depth) / 8.0;
            let preview = ws
                .preview
                .as_ref()
                .filter(|preview| preview.image.dpi > 0.0)
                .map(|preview| format!("Preview {:.0} dpi · ", preview.image.dpi))
                .unwrap_or_default();
            // With sub-crops, the dimensions are the main crop's acquisition.
            let subs = match &ws.crop {
                Some(crops) if ws.sub_crops_enabled() => match crops.subs.len() {
                    1 => " · 1 sub-crop".to_owned(),
                    n => format!(" · {n} sub-crops"),
                },
                _ => String::new(),
            };
            Some(format!(
                "{preview}Capture estimate {dpi:.0} dpi · {:.1} × {:.1} mm · {w:.0} × {h:.0} px · {}{subs}",
                area.width,
                area.height,
                format_bytes(bytes)
            ))
        }
        View::Captured => {
            let capture = ws.selected_capture()?;
            let image = &capture.image;
            let saved = capture
                .saved_to
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| format!(" · saved as {}", n.to_string_lossy()))
                .unwrap_or_default();
            Some(format!(
                "{} × {} px · {:.0} dpi · {}-bit{saved}",
                image.width,
                image.height,
                image.dpi,
                image.bits_per_channel() * u32::from(image.channels)
            ))
        }
    }
}

/// Width below which the status line wraps above the actions.
const FOOTER_WRAP: f32 = 820.0;

fn footer(ui: &mut Ui, ws: &mut Workspace, active_pane: PaneId) {
    if ui.available_width() < FOOTER_WRAP {
        ui.horizontal(|ui| footer_status(ui, ws));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            footer_actions(ui, ws, active_pane);
        });
    } else {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            footer_actions(ui, ws, active_pane);
            ui.separator();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                footer_status(ui, ws)
            });
        });
    }
}

/// Phase, elapsed time, and progress during a job; otherwise the latest
/// notice or the output summary.
fn footer_status(ui: &mut Ui, ws: &Workspace) {
    let t = tokens();
    if let Some(job) = &ws.job {
        job_status(ui, job.phase.label(), job.elapsed(), job.progress);
    } else if let Some(notice) = &ws.notice {
        let colour = match notice.level {
            NoticeLevel::Info => t.text,
            NoticeLevel::Warning => t.warning,
            NoticeLevel::Error => t.error,
        };
        ui.add(egui::Label::new(RichText::new(&notice.text).color(colour)).truncate());
    } else if let Some(reason) = ws.capture_blocker()
        && ws.view == View::Preview
    {
        ui.add(egui::Label::new(RichText::new(reason).color(t.warning)).truncate());
    } else if let Some(summary) = idle_summary(ws) {
        ui.add(
            egui::Label::new(
                RichText::new(summary)
                    .font(theme::mono())
                    .color(t.muted_text),
            )
            .truncate(),
        );
    }
}

/// Preview, Scan, and Export keep their places on the right; Cancel joins
/// them during a cancellable job. Call inside a right-to-left layout.
fn footer_actions(ui: &mut Ui, ws: &mut Workspace, active_pane: PaneId) {
    let busy_action = ws.job.as_ref().map(|j| j.action);
    let state = |ready: bool, action: Action| {
        if busy_action == Some(action) {
            ButtonState::Busy
        } else if ready {
            ButtonState::Ready
        } else {
            ButtonState::Disabled
        }
    };
    let has_captures = !ws.session.is_empty();
    let export_primary = active_pane == PaneId::Output && has_captures;
    let scan_primary = ws.preview.is_some() && !export_primary;
    let preview_primary = ws.preview.is_none() && !export_primary;

    let export = state(ws.can_save(), Action::Export);
    if action_button(ui, "Export", export_primary, export).clicked() {
        ws.request_export();
    }
    let scan = state(ws.can_scan(), Action::Scan);
    if action_button(ui, "Scan", scan_primary, scan).clicked() {
        ws.request_scan();
    }
    let preview = state(ws.can_preview(), Action::Preview);
    if action_button(ui, "Preview", preview_primary, preview).clicked() {
        ws.request_preview();
    }
    // A calibration press cannot be cancelled, so it offers no Cancel.
    if let Some(job) = &ws.job
        && job.job.is_some()
        && job.action != Action::Calibrate
    {
        let cancel = if job.can_cancel() {
            ButtonState::Ready
        } else {
            ButtonState::Disabled
        };
        if action_button(ui, "Cancel", false, cancel).clicked() {
            ws.cancel();
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
