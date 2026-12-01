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
    inspector: InspectorState,
}

impl VeriScanApp {
    pub fn new(ws: Workspace) -> Self {
        Self {
            ws,
            canvas: CanvasState::default(),
            textures: Textures::default(),
            inspector: InspectorState::default(),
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
        let ids: Vec<u64> = self.ws.session.iter().map(|c| c.id).collect();
        self.textures.retain(&ids);
        let t = tokens();

        egui::Panel::top("device-bar")
            .frame(
                Frame::NONE
                    .fill(t.panel)
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| device_bar(ui, &mut self.ws));
        egui::Panel::bottom("footer")
            .frame(
                Frame::NONE
                    .fill(t.window)
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| footer(ui, &mut self.ws, self.inspector.active));
        if !self.ws.session.is_empty() {
            egui::Panel::bottom("thumbnails")
                .frame(
                    Frame::NONE
                        .fill(t.window)
                        .inner_margin(Margin::symmetric(14, 8)),
                )
                .show(ui, |ui| thumbnails(ui, &mut self.ws, &mut self.textures));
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
    }
}

fn device_bar(ui: &mut Ui, ws: &mut Workspace) {
    let t = tokens();
    ui.horizontal(|ui| {
        ui.label(RichText::new("VeriScan").strong().size(15.0).color(t.text));
        ui.add_space(12.0);
        let picker_label = ui.label(RichText::new("Scanner").color(t.muted_text));
        let current = match (&ws.device, &ws.opening) {
            (_, Some(name)) => format!("Opening {name}…"),
            (Some(device), None) => device.summary.label(),
            (None, None) if ws.devices.is_empty() => "No scanner".into(),
            (None, None) => "Choose a scanner".into(),
        };
        ui.add_enabled_ui(!ws.is_busy(), |ui| {
            ComboBox::from_id_salt("device.picker")
                .width(260.0)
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

fn thumbnails(ui: &mut Ui, ws: &mut Workspace, textures: &mut Textures) {
    let t = tokens();
    egui::ScrollArea::horizontal()
        .id_salt("thumbnails")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Session").color(t.muted_text));
                let captures: Vec<_> = ws.session.iter().map(|c| (c.id, c.image.clone())).collect();
                for (index, (id, image)) in captures.into_iter().enumerate() {
                    let texture = textures.thumbnail(ui.ctx(), id, &image);
                    let selected = ws.selected == Some(id) && ws.view == View::Captured;
                    let size = Vec2::new(72.0, 56.0);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::ListBoxOption,
                            true,
                            selected,
                            format!("Item {}", index + 1),
                        )
                    });
                    let painter = ui.painter();
                    painter.rect_filled(rect, CornerRadius::same(3), t.panel);
                    let [w, h] = texture.size();
                    let scale =
                        ((rect.width() - 8.0) / w as f32).min((rect.height() - 8.0) / h as f32);
                    let image_rect = egui::Rect::from_center_size(
                        rect.center(),
                        Vec2::new(w as f32, h as f32) * scale,
                    );
                    painter.image(
                        texture.id(),
                        image_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    let outline = if selected {
                        Stroke::new(2.0, t.accent)
                    } else {
                        Stroke::new(1.0, t.divider)
                    };
                    painter.rect_stroke(rect, CornerRadius::same(3), outline, StrokeKind::Inside);
                    painter.text(
                        rect.left_top() + Vec2::new(4.0, 2.0),
                        egui::Align2::LEFT_TOP,
                        (index + 1).to_string(),
                        theme::small(),
                        if selected { t.accent } else { t.text },
                    );
                    if response.has_focus() {
                        focus_ring(ui, rect);
                    }
                    if response.clicked() {
                        ws.select_capture(id);
                    }
                }
            });
        });
}

/// Output size for the next capture, or the selected item's metadata.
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
            // With sub-crops, the dimensions are the main crop's acquisition.
            let subs = match &ws.crop {
                Some(crops) if ws.sub_crops_enabled() => match crops.subs.len() {
                    1 => " · 1 sub-crop".to_owned(),
                    n => format!(" · {n} sub-crops"),
                },
                _ => String::new(),
            };
            Some(format!(
                "{:.1} × {:.1} mm · {w:.0} × {h:.0} px · {dpi:.0} dpi · {}{subs}",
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
    if let Some(job) = &ws.job
        && job.job.is_some()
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
