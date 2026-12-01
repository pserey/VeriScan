//! The canvas: Preview and Captured views, zoom and pan, and the crop
//! overlay with pointer and keyboard editing.

use std::collections::HashMap;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, EventFilter, Key, Layout, Modifiers, Rect,
    RichText, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};

use super::components::{ButtonState, action_button, focus_ring, hint};
use super::display::{DISPLAY_MAX_SIDE, THUMBNAIL_MAX_SIDE, color_image};
use super::theme::{self, tokens};
use crate::crop::{self, DragTarget, Handle, Viewport};
use crate::scanner::{Area, ScanImage};
use crate::workspace::{View, Workspace};

/// GPU textures for the preview and captures, rebuilt only when they change.
#[derive(Default)]
pub struct Textures {
    preview: Option<(u64, TextureHandle)>,
    captures: HashMap<u64, TextureHandle>,
    thumbnails: HashMap<u64, TextureHandle>,
}

fn max_side(ctx: &egui::Context) -> usize {
    ctx.input(|i| i.max_texture_side).min(DISPLAY_MAX_SIDE)
}

impl Textures {
    fn preview(&mut self, ctx: &egui::Context, ws: &Workspace) -> Option<TextureHandle> {
        let preview = ws.preview.as_ref()?;
        if self.preview.as_ref().map(|(rev, _)| *rev) != Some(preview.revision) {
            let image = color_image(&preview.image, max_side(ctx));
            let texture = ctx.load_texture("preview", image, TextureOptions::LINEAR);
            self.preview = Some((preview.revision, texture));
        }
        self.preview.as_ref().map(|(_, t)| t.clone())
    }

    fn capture(&mut self, ctx: &egui::Context, id: u64, image: &ScanImage) -> TextureHandle {
        self.captures
            .entry(id)
            .or_insert_with(|| {
                ctx.load_texture(
                    format!("capture-{id}"),
                    color_image(image, max_side(ctx)),
                    TextureOptions::LINEAR,
                )
            })
            .clone()
    }

    pub fn thumbnail(&mut self, ctx: &egui::Context, id: u64, image: &ScanImage) -> TextureHandle {
        self.thumbnails
            .entry(id)
            .or_insert_with(|| {
                ctx.load_texture(
                    format!("thumbnail-{id}"),
                    color_image(image, THUMBNAIL_MAX_SIDE),
                    TextureOptions::LINEAR,
                )
            })
            .clone()
    }

    /// Drops textures for captures that left the session.
    pub fn retain(&mut self, ids: &[u64]) {
        self.captures.retain(|id, _| ids.contains(id));
        self.thumbnails.retain(|id, _| ids.contains(id));
    }
}

#[derive(Debug, Clone, Copy)]
enum DragKind {
    Crop(DragTarget),
    Draw,
    Pan,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    kind: DragKind,
    start_area: Area,
    start_mm: (f64, f64),
}

/// Zoom, pan, and drag state per view.
#[derive(Debug, Default)]
pub struct CanvasState {
    /// Screen points per mm; `None` fits the image to the canvas.
    zoom: Option<f32>,
    pan: Vec2,
    drag: Option<Drag>,
    view: Option<View>,
    viewport: Option<Viewport>,
}

impl CanvasState {
    /// The viewport drawn in the last frame.
    pub fn viewport(&self) -> Option<Viewport> {
        self.viewport
    }

    pub fn fit(&mut self) {
        self.zoom = None;
        self.pan = Vec2::ZERO;
    }
}

/// Source bounds and dpi for the active view's image.
fn view_frame(ws: &Workspace) -> Option<(Area, f64)> {
    match ws.view {
        View::Preview => {
            let bounds = ws.bounds().or_else(|| {
                let image = &ws.preview.as_ref()?.image;
                Some(pixel_area(image))
            })?;
            let dpi = ws.preview.as_ref().map_or(75.0, |p| p.image.dpi);
            Some((bounds, dpi))
        }
        View::Captured => {
            let image = &ws.selected_capture()?.image;
            Some((pixel_area(image), image.dpi))
        }
    }
}

fn pixel_area(image: &ScanImage) -> Area {
    let dpi = if image.dpi > 0.0 { image.dpi } else { 25.4 };
    Area {
        x: 0.0,
        y: 0.0,
        width: f64::from(image.width) * 25.4 / dpi,
        height: f64::from(image.height) * 25.4 / dpi,
    }
}

pub fn show(ui: &mut Ui, ws: &mut Workspace, textures: &mut Textures, state: &mut CanvasState) {
    if state.view != Some(ws.view) {
        state.fit();
        state.drag = None;
        state.view = Some(ws.view);
    }
    toolbar(ui, ws, state);
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, tokens().matte);
    let Some((bounds, _)) = view_frame(ws) else {
        state.viewport = None;
        empty_state(ui, ws, rect);
        return;
    };
    let id = ui.scope_id().with("canvas");
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let fit = Viewport::fit_zoom(rect, bounds);
    let mut view = Viewport {
        canvas: rect,
        bounds,
        zoom: state.zoom.unwrap_or(fit),
        pan: if state.zoom.is_some() {
            state.pan
        } else {
            Vec2::ZERO
        },
    };

    // Zoom with Ctrl+scroll or pinch about the pointer; scroll pans.
    if response.hovered() {
        let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
        if let Some(pointer) = response.hover_pos() {
            if (zoom - 1.0).abs() > f32::EPSILON {
                view.zoom_about(pointer, zoom);
                state.zoom = Some(view.zoom);
                state.pan = view.pan;
            } else if scroll != Vec2::ZERO && state.zoom.is_some() {
                view.pan += scroll;
                state.pan = view.pan;
            }
        }
    }

    state.viewport = Some(view);
    let painter = ui.painter_at(rect);
    let image_rect = view.area_rect(bounds);
    painter.add(Shape::rect_filled(
        image_rect.translate(Vec2::new(0.0, 6.0)),
        0.0,
        Color32::from_black_alpha(110),
    ));
    let texture = match ws.view {
        View::Preview => textures.preview(ui.ctx(), ws),
        View::Captured => ws
            .selected_capture()
            .map(|c| textures.capture(ui.ctx(), c.id, &c.image)),
    };
    match &texture {
        Some(texture) => {
            painter.image(
                texture.id(),
                image_rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(image_rect, 0.0, tokens().window);
            painter.rect_stroke(
                image_rect,
                0.0,
                Stroke::new(1.0, tokens().divider),
                StrokeKind::Inside,
            );
        }
    }

    if ws.view == View::Preview && ws.bounds().is_some() {
        crop_interaction(ui, ws, state, &view, &response);
        if ws.preview.is_none() {
            empty_state(ui, ws, rect);
        }
    } else if ws.view == View::Captured
        && let Some(capture) = ws.selected_capture()
    {
        let image = &capture.image;
        let number = ws
            .session
            .iter()
            .position(|c| c.id == capture.id)
            .map_or(0, |i| i + 1);
        let caption = format!(
            "Item {number} · {} × {} px · {:.0} dpi · {}-bit",
            image.width,
            image.height,
            image.dpi,
            image.bits_per_channel() * u32::from(image.channels)
        );
        let galley = painter.layout_no_wrap(caption, theme::small(), tokens().text);
        let pos = rect.left_top() + Vec2::new(12.0, 10.0);
        let bg = Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(6.0, 3.0));
        painter.rect_filled(bg, 3.0, tokens().window.gamma_multiply(0.9));
        painter.galley(pos, galley, tokens().text);
    }

    if response.has_focus() {
        focus_ring(ui, rect.shrink(3.0));
    }
}

fn toolbar(ui: &mut Ui, ws: &mut Workspace, state: &mut CanvasState) {
    egui::Frame::NONE
        .fill(tokens().window)
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let has_captures = !ws.session.is_empty();
                if ui
                    .add(egui::Button::selectable(
                        ws.view == View::Preview,
                        "Preview",
                    ))
                    .on_hover_text("The next capture")
                    .clicked()
                {
                    ws.view = View::Preview;
                }
                let captured = ui.add_enabled(
                    has_captures,
                    egui::Button::selectable(ws.view == View::Captured, "Captured"),
                );
                if captured.clicked() {
                    ws.view = View::Captured;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let frame = view_frame(ws);
                    let actual =
                        frame.map(|(_, dpi)| (dpi / 25.4) as f32 / ui.ctx().pixels_per_point());
                    if ui
                        .add_enabled(actual.is_some(), egui::Button::new("Actual size"))
                        .clicked()
                        && let Some(zoom) = actual
                    {
                        state.zoom = Some(zoom);
                        state.pan = Vec2::ZERO;
                    }
                    if ui
                        .add_enabled(frame.is_some(), egui::Button::new("Fit"))
                        .clicked()
                    {
                        state.fit();
                    }
                    if let (Some(zoom), Some(actual)) = (state.zoom, actual) {
                        ui.label(
                            RichText::new(format!("{:.0}%", zoom / actual * 100.0))
                                .font(theme::mono())
                                .color(tokens().muted_text),
                        );
                    }
                });
            });
        });
}

fn empty_state(ui: &mut Ui, ws: &mut Workspace, rect: Rect) {
    let centre = rect.center();
    let area = Rect::from_center_size(centre, Vec2::new(rect.width().min(360.0), 110.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(Layout::top_down(Align::Center)),
    );
    let ui = &mut child;
    if ws.device.is_none() {
        let text = if ws.opening.is_some() {
            "Opening the scanner…"
        } else if ws.discovering {
            "Looking for scanners…"
        } else if ws.devices.is_empty() {
            "No scanners found. Connect one and choose Refresh."
        } else if ws.devices.len() == 1 {
            "One scanner found."
        } else {
            "Choose a scanner in the bar above."
        };
        ui.label(RichText::new(text).color(tokens().text));
        if ws.discovering || ws.opening.is_some() {
            return;
        }
        // One action to get started: open the scanner when there is exactly
        // one, otherwise look again.
        if let [only] = ws.devices.as_slice() {
            let (name, label) = (only.name.clone(), format!("Open {}", only.label()));
            if action_button(ui, &label, true, ButtonState::Ready).clicked() {
                ws.select_device(&name);
            }
        } else if ws.devices.is_empty()
            && action_button(ui, "Refresh", true, ButtonState::Ready).clicked()
        {
            ws.refresh();
        }
    } else {
        if ws.is_busy() {
            return;
        }
        ui.label(RichText::new("Preview the bed to place a crop.").color(tokens().text));
        let state = if ws.can_preview() {
            ButtonState::Ready
        } else {
            ButtonState::Disabled
        };
        if action_button(ui, "Preview", true, state).clicked() {
            ws.request_preview();
        }
        hint(ui, "Or Scan now to capture the full area.");
    }
}

fn cursor_for(target: DragTarget) -> CursorIcon {
    match target {
        DragTarget::Move => CursorIcon::Move,
        DragTarget::Handle(Handle::N | Handle::S) => CursorIcon::ResizeVertical,
        DragTarget::Handle(Handle::E | Handle::W) => CursorIcon::ResizeHorizontal,
        DragTarget::Handle(Handle::NE | Handle::SW) => CursorIcon::ResizeNeSw,
        DragTarget::Handle(Handle::NW | Handle::SE) => CursorIcon::ResizeNwSe,
    }
}

fn crop_interaction(
    ui: &mut Ui,
    ws: &mut Workspace,
    state: &mut CanvasState,
    view: &Viewport,
    response: &egui::Response,
) {
    let Some(bounds) = ws.bounds() else { return };
    let editable = ws.preview.is_some();

    // Keyboard: arrows nudge the crop while the canvas has focus.
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
        if editable {
            for (key, dx, dy) in [
                (Key::ArrowLeft, -1, 0),
                (Key::ArrowRight, 1, 0),
                (Key::ArrowUp, 0, -1),
                (Key::ArrowDown, 0, 1),
            ] {
                // `consume_key` ignores Shift when matching, so take the
                // Shift variant first.
                let (shifted, plain) = ui.input_mut(|i| {
                    let shifted = i.consume_key(Modifiers::SHIFT, key);
                    (shifted, !shifted && i.consume_key(Modifiers::NONE, key))
                });
                if plain || shifted {
                    ws.nudge_crop(dx, dy, shifted);
                }
            }
        }
    }

    // Pointer.
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let crop_area = ws.crop;
    if editable
        && state.drag.is_none()
        && let (Some(pointer), Some(area)) = (response.hover_pos(), crop_area)
        && let Some(target) = view.hit_test(area, pointer)
    {
        ui.ctx().set_cursor_icon(cursor_for(target));
    }
    // Hit-test where the button went down: by the time egui reports a drag,
    // the pointer has moved past its threshold and may have left a handle.
    let press_origin = ui.input(|i| i.pointer.press_origin());
    if response.drag_started()
        && let Some(pointer) = press_origin.or(pointer)
    {
        let start_mm = view.to_mm(pointer);
        let secondary = ui.input(|i| i.pointer.secondary_down() || i.pointer.middle_down());
        let kind = if secondary || !editable {
            Some(DragKind::Pan)
        } else if let Some(target) = crop_area.and_then(|a| view.hit_test(a, pointer)) {
            Some(DragKind::Crop(target))
        } else {
            let inside = start_mm.0 >= bounds.x
                && start_mm.0 <= bounds.x + bounds.width
                && start_mm.1 >= bounds.y
                && start_mm.1 <= bounds.y + bounds.height;
            inside.then_some(DragKind::Draw)
        };
        state.drag = kind.map(|kind| Drag {
            kind,
            start_area: crop_area.unwrap_or(bounds),
            start_mm,
        });
    }
    if response.dragged()
        && let (Some(drag), Some(pointer)) = (state.drag, pointer)
    {
        let now = view.to_mm(pointer);
        let (dx, dy) = (now.0 - drag.start_mm.0, now.1 - drag.start_mm.1);
        match drag.kind {
            DragKind::Pan => {
                state.zoom = Some(view.zoom);
                state.pan = view.pan + response.drag_delta();
            }
            DragKind::Crop(DragTarget::Move) => {
                ws.set_crop(crop::move_by(drag.start_area, dx, dy, bounds));
            }
            DragKind::Crop(DragTarget::Handle(handle)) => {
                ws.set_crop(crop::resize(drag.start_area, handle, dx, dy, bounds));
            }
            DragKind::Draw => {
                let (x0, x1) = (drag.start_mm.0.min(now.0), drag.start_mm.0.max(now.0));
                let (y0, y1) = (drag.start_mm.1.min(now.1), drag.start_mm.1.max(now.1));
                if x1 - x0 >= crop::MIN_SIZE_MM && y1 - y0 >= crop::MIN_SIZE_MM {
                    ws.set_crop(Area {
                        x: x0,
                        y: y0,
                        width: x1 - x0,
                        height: y1 - y0,
                    });
                }
            }
        }
    }
    if response.drag_stopped() {
        state.drag = None;
    }

    if let Some(area) = ws.crop
        && editable
    {
        paint_crop(ui, view, area, response.has_focus());
    }
}

fn paint_crop(ui: &Ui, view: &Viewport, area: Area, focused: bool) {
    let t = tokens();
    let painter = ui.painter_at(view.canvas);
    let crop_rect = view.area_rect(area);
    let image_rect = view.area_rect(view.bounds);
    // Dim everything outside the crop.
    let shade = Color32::from_black_alpha(120);
    for band in [
        Rect::from_min_max(
            image_rect.min,
            egui::pos2(image_rect.max.x, crop_rect.min.y),
        ),
        Rect::from_min_max(
            egui::pos2(image_rect.min.x, crop_rect.max.y),
            image_rect.max,
        ),
        Rect::from_min_max(
            egui::pos2(image_rect.min.x, crop_rect.min.y),
            egui::pos2(crop_rect.min.x, crop_rect.max.y),
        ),
        Rect::from_min_max(
            egui::pos2(crop_rect.max.x, crop_rect.min.y),
            egui::pos2(image_rect.max.x, crop_rect.max.y),
        ),
    ] {
        if band.is_positive() {
            painter.rect_filled(band, 0.0, shade);
        }
    }
    // A dark under-stroke keeps the accent border legible on light scans.
    painter.rect_stroke(
        crop_rect,
        0.0,
        Stroke::new(3.0, Color32::from_black_alpha(160)),
        StrokeKind::Middle,
    );
    painter.rect_stroke(
        crop_rect,
        0.0,
        Stroke::new(if focused { 2.0 } else { 1.5 }, t.accent),
        StrokeKind::Middle,
    );
    for handle in Handle::ALL {
        let (x, y) = handle.position(area);
        let centre = view.to_screen(x, y);
        let r = Rect::from_center_size(centre, Vec2::splat(8.0));
        painter.rect_filled(r, CornerRadius::ZERO, t.accent);
        painter.rect_stroke(
            r,
            CornerRadius::ZERO,
            Stroke::new(1.0, t.on_accent),
            StrokeKind::Inside,
        );
    }
    let label = format!("Crop · {:.1} × {:.1} mm", area.width, area.height);
    let galley = painter.layout_no_wrap(label, theme::small(), t.on_accent);
    let pos = crop_rect.left_top() + Vec2::new(0.0, -galley.size().y - 6.0);
    let pos = egui::pos2(pos.x, pos.y.max(view.canvas.top() + 2.0));
    let bg = Rect::from_min_size(pos, galley.size() + Vec2::new(2.0 * 4.0, 2.0 * 1.0));
    painter.rect_filled(bg, 2.0, t.accent);
    painter.galley(pos + Vec2::new(4.0, 1.0), galley, t.on_accent);
}
