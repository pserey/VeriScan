//! The canvas: Preview and Captured views, zoom and pan, and the crop
//! overlay with pointer and keyboard editing.

use std::collections::HashMap;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, EventFilter, Key, Layout, Modifiers,
    Rect, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
    Vec2, WidgetInfo,
};

use super::components::{ButtonState, action_button, focus_ring, hairline_divider, hint};
use super::display::{DISPLAY_MAX_SIDE, THUMBNAIL_MAX_SIDE, adjusted_image};
use super::icons::{Icon, IconButton, IconTextButton};
use super::theme::{self, RADIUS, RADIUS_LG, RADIUS_SM, tokens};
use crate::crop::{self, HANDLE_HIT, Handle, Viewport};
use crate::crop_set::{CropSet, Selected};
use crate::edit::PixelRect;
use crate::scanner::{Area, ScanImage};
use crate::workspace::{Capture, CropTool, LiveImage, PostCrop, View, Workspace};

/// GPU textures for the preview and captures, rebuilt only when the image
/// or its adjustments change.
#[derive(Default)]
pub struct Textures {
    preview: Option<((u64, u64), TextureHandle)>,
    live: Option<(u64, TextureHandle)>,
    captures: HashMap<u64, (u64, TextureHandle)>,
    thumbnails: HashMap<u64, (u64, TextureHandle)>,
    /// The frame of an item being cropped, keyed by frame and colour revision.
    post_crop: Option<((u64, u64), TextureHandle)>,
}

fn max_side(ctx: &egui::Context) -> usize {
    ctx.input(|i| i.max_texture_side).min(DISPLAY_MAX_SIDE)
}

fn cached(
    cache: &mut HashMap<u64, (u64, TextureHandle)>,
    ctx: &egui::Context,
    name: &str,
    capture: &Capture,
    side: usize,
) -> TextureHandle {
    match cache.get(&capture.id) {
        Some((revision, texture)) if *revision == capture.revision => texture.clone(),
        _ => {
            let texture = ctx.load_texture(
                format!("{name}-{}", capture.id),
                adjusted_image(&capture.image, side, &capture.adjust),
                TextureOptions::LINEAR,
            );
            cache.insert(capture.id, (capture.revision, texture.clone()));
            texture
        }
    }
}

impl Textures {
    fn live(&mut self, ctx: &egui::Context, image: &LiveImage) -> &TextureHandle {
        let pixels = || {
            let scan = &image.scan;
            egui::ColorImage::from_rgb([scan.width, scan.height], &scan.rgb)
        };
        let (revision, texture) = self.live.get_or_insert_with(|| {
            (
                image.revision,
                ctx.load_texture("live scan", pixels(), TextureOptions::LINEAR),
            )
        });
        if *revision != image.revision {
            texture.set(pixels(), TextureOptions::LINEAR);
            *revision = image.revision;
        }
        texture
    }

    fn preview(&mut self, ctx: &egui::Context, ws: &Workspace) -> Option<TextureHandle> {
        let preview = ws.preview.as_ref()?;
        let key = (preview.revision, ws.preview_adjust_revision);
        if self.preview.as_ref().map(|(k, _)| *k) != Some(key) {
            let image = adjusted_image(&preview.image, max_side(ctx), &ws.preview_adjust);
            let texture = ctx.load_texture("preview", image, TextureOptions::LINEAR);
            self.preview = Some((key, texture));
        }
        self.preview.as_ref().map(|(_, t)| t.clone())
    }

    fn post_crop(
        &mut self,
        ctx: &egui::Context,
        post: &PostCrop,
        capture: &Capture,
    ) -> TextureHandle {
        let key = (post.revision, capture.revision);
        match &self.post_crop {
            Some((k, texture)) if *k == key => texture.clone(),
            _ => {
                let image = adjusted_image(&post.frame, max_side(ctx), &capture.adjust);
                let texture = ctx.load_texture("post-crop", image, TextureOptions::LINEAR);
                self.post_crop = Some((key, texture.clone()));
                texture
            }
        }
    }

    fn capture(&mut self, ctx: &egui::Context, capture: &Capture) -> TextureHandle {
        let side = max_side(ctx);
        cached(&mut self.captures, ctx, "capture", capture, side)
    }

    pub fn thumbnail(&mut self, ctx: &egui::Context, capture: &Capture) -> TextureHandle {
        cached(
            &mut self.thumbnails,
            ctx,
            "thumbnail",
            capture,
            THUMBNAIL_MAX_SIDE,
        )
    }

    /// Drops textures for captures that left the session.
    pub fn retain(&mut self, ids: &[u64]) {
        self.captures.retain(|id, _| ids.contains(id));
        self.thumbnails.retain(|id, _| ids.contains(id));
    }
}

#[derive(Debug, Clone)]
enum DragKind {
    Pan,
    /// A new main crop from an anchor in source mm.
    Draw,
    /// A new sub-crop from an anchor in local mm.
    AddSub {
        anchor: (f64, f64),
    },
    MoveMain,
    ResizeMain(Handle),
    MoveSub(u64),
    ResizeSub(u64, Handle),
    Rotate,
}

#[derive(Debug, Clone)]
struct Drag {
    kind: DragKind,
    /// The crop set when the drag started; edits apply to a copy of it.
    start: Option<CropSet>,
    start_mm: (f64, f64),
}

/// Zoom, pan, and drag state per view.
#[derive(Debug, Default)]
pub struct CanvasState {
    /// Screen points per mm; `None` fits the image to the canvas.
    zoom: Option<f32>,
    pan: Vec2,
    drag: Option<Drag>,
    /// The rectangle being drawn, in source mm corners.
    draft: Option<[(f64, f64); 4]>,
    view: Option<View>,
    /// The item whose crop is open, to refit when it opens or closes.
    post_crop: Option<u64>,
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
            let image = match &ws.post_crop {
                Some(post) => &post.frame,
                None => &ws.selected_capture()?.image,
            };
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
    let post_crop = ws.post_crop.as_ref().map(|p| p.id);
    let opened_post_crop = state.post_crop != post_crop && post_crop.is_some();
    if state.view != Some(ws.view) || state.post_crop != post_crop {
        state.fit();
        state.drag = None;
        state.draft = None;
        state.view = Some(ws.view);
        state.post_crop = post_crop;
    }
    if post_crop.is_none() {
        textures.post_crop = None;
    }
    toolbar(ui, ws, state);
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, tokens().matte);
    if let Some(image) = &ws.live_image {
        state.viewport = None;
        state.drag = None;
        state.draft = None;
        draw_live(ui, rect, textures, image);
        return;
    }
    textures.live = None;
    let Some((bounds, _)) = view_frame(ws) else {
        state.viewport = None;
        empty_state(ui, ws, rect);
        return;
    };
    let id = ui.scope_id().with("canvas");
    let response = ui.interact(rect, id, Sense::click_and_drag());
    if opened_post_crop {
        response.request_focus();
    }
    let label = match ws.view {
        View::Preview => "Preview canvas",
        View::Captured => "Captured image canvas",
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, label));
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
    if response.contains_pointer() {
        let (zoom, scroll, pointer) = ui.input(|i| {
            (
                i.zoom_delta(),
                i.smooth_scroll_delta,
                i.pointer.hover_pos().or(i.pointer.latest_pos()),
            )
        });
        if let Some(pointer) = response.hover_pos().or(pointer) {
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
        View::Captured => match (&ws.post_crop, ws.selected_capture()) {
            (Some(post), Some(c)) => Some(textures.post_crop(ui.ctx(), post, c)),
            (None, Some(c)) => Some(textures.capture(ui.ctx(), c)),
            _ => None,
        },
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
        let texture = texture.as_ref().map(TextureHandle::id);
        crop_interaction(ui, ws, state, &view, &response, texture);
        if ws.preview.is_none() {
            empty_state(ui, ws, rect);
        }
    } else if ws.view == View::Captured && ws.post_crop.is_some() {
        let texture = texture.as_ref().map(TextureHandle::id);
        post_crop_interaction(ui, ws, state, &view, &response, texture);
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
        let caption_text = Color32::from_rgb(0xF5, 0xF6, 0xF8);
        let galley = painter.layout_no_wrap(caption, theme::small(), caption_text);
        let pos = rect.left_top() + Vec2::new(12.0, 10.0);
        let bg = Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(6.0, 3.0));
        painter.rect_filled(
            bg,
            CornerRadius::same(RADIUS_SM),
            Color32::from_rgba_unmultiplied(13, 14, 16, 224),
        );
        painter.galley(pos, galley, caption_text);
    }

    if response.has_focus() {
        focus_ring(ui, rect.shrink(3.0));
    }
}

fn draw_live(ui: &mut Ui, canvas: Rect, textures: &mut Textures, image: &LiveImage) {
    let label = match image.view {
        View::Preview => "Live preview canvas",
        View::Captured => "Live capture canvas",
    };
    ui.interact(canvas, ui.scope_id().with("live-canvas"), Sense::hover())
        .widget_info(|| WidgetInfo::labeled(Role::Image, true, label));

    let scan = &image.scan;
    let bounds = Area {
        x: 0.0,
        y: 0.0,
        width: scan.width as f64,
        height: scan.expected_height as f64,
    };
    let view = Viewport {
        canvas,
        bounds,
        zoom: Viewport::fit_zoom(canvas, bounds),
        pan: Vec2::ZERO,
    };
    let full = view.area_rect(bounds);
    let received = view.area_rect(Area {
        height: scan.height as f64,
        ..bounds
    });
    let painter = ui.painter_at(canvas);
    painter.rect_filled(full, 0.0, tokens().window);
    painter.image(
        textures.live(ui.ctx(), image).id(),
        received,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.rect_stroke(
        full,
        0.0,
        Stroke::new(1.0, tokens().divider),
        StrokeKind::Inside,
    );
}

fn toolbar(ui: &mut Ui, ws: &mut Workspace, state: &mut CanvasState) {
    let t = tokens();
    let bar = egui::Frame::NONE
        .fill(t.window)
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let live = ws.live_image.as_ref().map(|image| image.view);
                let view = live.unwrap_or(ws.view);
                view_switch(ui, ws, live, view);
                if live.is_none() && view == View::Captured {
                    hairline_divider(ui);
                    item_tools(ui, ws);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let frame = if live.is_none() { view_frame(ws) } else { None };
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
                                .color(t.muted_text),
                        );
                    }
                });
            });
        });
    let rect = bar.response.rect;
    ui.painter().line_segment(
        [
            egui::pos2(rect.left(), rect.bottom()),
            egui::pos2(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0, t.divider),
    );
}

fn view_switch(ui: &mut Ui, ws: &mut Workspace, live: Option<View>, view: View) {
    let t = tokens();
    egui::Frame::NONE
        .fill(t.matte)
        .stroke(Stroke::new(1.0, t.divider))
        .corner_radius(CornerRadius::same(RADIUS_LG))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if view_segment(
                    ui,
                    "Preview",
                    view == View::Preview,
                    live.is_none(),
                    Some("The next capture"),
                )
                .clicked()
                {
                    ws.view = View::Preview;
                }
                if view_segment(
                    ui,
                    "Captured",
                    view == View::Captured,
                    live.is_none() && !ws.session.is_empty(),
                    None,
                )
                .clicked()
                {
                    ws.view = View::Captured;
                }
            });
        });
}

fn view_segment(
    ui: &mut Ui,
    label: &str,
    active: bool,
    enabled: bool,
    tooltip: Option<&str>,
) -> egui::Response {
    let t = tokens();
    let font = theme::button();
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), t.text);
    let size = Vec2::new(galley.size().x + 24.0, 28.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, active, label));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let (fill, outline, fg) = if active {
            (
                t.field_hover,
                Some(t.control_outline),
                if enabled { t.text } else { t.subtle_text },
            )
        } else if !enabled {
            (Color32::TRANSPARENT, None, t.subtle_text)
        } else if hovered {
            (t.field, None, t.text)
        } else {
            (Color32::TRANSPARENT, None, t.muted_text)
        };
        let painter = ui.painter();
        if fill != Color32::TRANSPARENT {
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
        painter.text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
        if response.has_focus() {
            focus_ring(ui, rect);
        }
    }
    match tooltip {
        Some(tip) => response.on_hover_text(tip),
        None => response,
    }
}

/// Rotate and crop the shown item, or finish its crop edit.
fn item_tools(ui: &mut Ui, ws: &mut Workspace) {
    if ws.post_crop.is_some() {
        // The canvas caption names the keys: Enter applies, Esc cancels.
        let fits = ws.post_crop.as_ref().is_some_and(PostCrop::fits);
        if ui
            .add_enabled(fits, egui::Button::new("Apply crop"))
            .clicked()
        {
            ws.apply_post_crop();
        }
        if ui.button("Cancel").clicked() {
            ws.cancel_post_crop();
        }
        if ui
            .add(IconTextButton::new(Icon::Reset, "Reset").tooltip("Back to the captured crop"))
            .clicked()
        {
            ws.reset_post_crop_draft();
        }
        return;
    }
    edit_tools(ui, ws);
}

/// Crop, rotate, and flip buttons in the canvas toolbar. Rotate and flip
/// apply to every selected item; crop only to a single one.
fn edit_tools(ui: &mut Ui, ws: &mut Workspace) {
    let enabled =
        ws.view == View::Captured && ws.selected_capture().is_some() && ws.can_edit_items();
    let icons = [
        Icon::Crop,
        Icon::RotateLeft,
        Icon::RotateRight,
        Icon::FlipHorizontal,
    ];
    for icon in icons {
        let on = match icon {
            Icon::Crop => ws.can_crop_selected() && ws.post_crop.is_none(),
            _ => enabled,
        };
        if !ui.add_enabled(on, IconButton::new(icon)).clicked() {
            continue;
        }
        match icon {
            Icon::Crop => {
                ws.begin_post_crop();
            }
            Icon::RotateLeft => {
                ws.rotate_selected(false);
            }
            Icon::RotateRight => {
                ws.rotate_selected(true);
            }
            Icon::FlipHorizontal => {
                ws.flip_selected();
            }
            _ => {}
        }
    }
}

/// Pixels of the shown frame to mm on the canvas, and back.
fn px_to_mm(rect: PixelRect, dpi: f64) -> Area {
    let mm = 25.4 / if dpi > 0.0 { dpi } else { 25.4 };
    Area {
        x: f64::from(rect.x) * mm,
        y: f64::from(rect.y) * mm,
        width: f64::from(rect.width) * mm,
        height: f64::from(rect.height) * mm,
    }
}

fn mm_to_px(area: Area, dpi: f64) -> PixelRect {
    let px = if dpi > 0.0 { dpi } else { 25.4 } / 25.4;
    let edge = |mm: f64| (mm * px).round().max(0.0) as u32;
    let (x0, y0) = (edge(area.x), edge(area.y));
    let (x1, y1) = (edge(area.x + area.width), edge(area.y + area.height));
    PixelRect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(1),
        height: (y1 - y0).max(1),
    }
}

/// The draft crop as the canvas shows it, in mm: a rectangle turned about
/// its centre.
fn shown_crop(post: &PostCrop) -> CropSet {
    let mut crops = CropSet::new(px_to_mm(post.shown_draft(), post.frame.dpi));
    crops.angle = post.shown_angle();
    crops
}

/// Moving, resizing, turning, nudging, or redrawing the crop of a captured
/// item inside its frame. Enter applies; Escape cancels.
fn post_crop_interaction(
    ui: &mut Ui,
    ws: &mut Workspace,
    state: &mut CanvasState,
    view: &Viewport,
    response: &egui::Response,
    texture: Option<egui::TextureId>,
) {
    let Some(post) = ws.post_crop.clone() else {
        return;
    };
    let dpi = post.frame.dpi;
    let bounds = pixel_area(&post.frame);
    let crops = shown_crop(&post);
    let px_mm = 25.4 / if dpi > 0.0 { dpi } else { 25.4 };

    if !ui.ctx().text_edit_focused() {
        let (apply, cancel) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Enter),
                !ws.is_busy() && i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if apply && ws.apply_post_crop() {
            return;
        }
        if cancel {
            ws.cancel_post_crop();
            return;
        }
    }

    let config = CropEditorConfig {
        editable: true,
        allow_rotation: true,
        allow_sub_crops: false,
        tool: CropTool::Select,
        min_draw_mm: px_mm,
        nudge_mm: (
            crop::NUDGE_MM.max(px_mm),
            crop::NUDGE_LARGE_MM.max(10.0 * px_mm),
        ),
    };
    run_crop_interaction(
        ui,
        state,
        view,
        response,
        bounds,
        Some(&crops),
        config,
        |action| match action {
            CropAction::Update(next) => {
                ws.set_post_crop_draft(mm_to_px(next.main, dpi), next.angle);
            }
            CropAction::Draw(rect) => {
                let next = crop::clamp(rect, bounds);
                ws.set_post_crop_draft(mm_to_px(next, dpi), 0.0);
            }
            CropAction::Nudge(dx, dy) => {
                let mut next = crops.clone();
                next.nudge_by(dx, dy, bounds);
                ws.set_post_crop_draft(mm_to_px(next.main, dpi), next.angle);
            }
            CropAction::Select(_)
            | CropAction::AddSub(_)
            | CropAction::FinishSubTool
            | CropAction::SelectNeighbour(_)
            | CropAction::RemoveSelectedSub => {}
        },
    );

    // Shade the frame around the turned crop.
    let Some(post) = &ws.post_crop else { return };
    let crops = shown_crop(post);
    let painter = ui.painter_at(view.canvas);
    let t = tokens();
    shade_outside(&painter, view, &crops, bounds, texture, 150);
    let corners = polygon(view, crops.corners());
    let fits = post.fits();
    let under = Stroke::new(3.0, t.reticle_casing);
    let colour = if fits { t.reticle_active } else { t.error };
    outline(&painter, &corners, under, false);
    outline(&painter, &corners, Stroke::new(1.5, colour), false);
    paint_handles(&painter, view, &crops, crops.local_bounds());
    paint_rotation_handle(&painter, view, &crops);
    if let Some(draft) = state.draft {
        paint_draft(ui, view, draft);
    }

    let shown = post.shown_draft();
    let angle = if crops.is_rotated() {
        format!(" · {:.1}°", crops.angle)
    } else {
        String::new()
    };
    let hint = if fits {
        "Enter applies, Esc cancels"
    } else {
        "The turned crop leaves the scan; make it smaller"
    };
    let caption = format!(
        "Crop · {} × {} px{angle} · {hint}",
        shown.width, shown.height
    );
    let caption_text = Color32::from_rgb(0xF5, 0xF6, 0xF8);
    let galley = painter.layout_no_wrap(caption, theme::small(), caption_text);
    let pos = view.canvas.left_top() + Vec2::new(12.0, 10.0);
    let bg = Rect::from_min_size(pos, galley.size()).expand2(Vec2::new(6.0, 3.0));
    painter.rect_filled(
        bg,
        CornerRadius::same(RADIUS_SM),
        Color32::from_rgba_unmultiplied(13, 14, 16, 224),
    );
    painter.galley(pos, galley, caption_text);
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

fn cursor_for(handle: Handle) -> CursorIcon {
    match handle {
        Handle::N | Handle::S => CursorIcon::ResizeVertical,
        Handle::E | Handle::W => CursorIcon::ResizeHorizontal,
        Handle::NE | Handle::SW => CursorIcon::ResizeNeSw,
        Handle::NW | Handle::SE => CursorIcon::ResizeNwSe,
    }
}

fn screen_of(view: &Viewport, crops: &CropSet, u: f64, v: f64) -> egui::Pos2 {
    let (x, y) = crops.to_source(u, v);
    view.to_screen(x, y)
}

/// The handle of a local rectangle under the pointer.
fn handle_at(view: &Viewport, crops: &CropSet, local: Area, pointer: egui::Pos2) -> Option<Handle> {
    Handle::ALL.into_iter().find(|handle| {
        let (u, v) = handle.position(local);
        screen_of(view, crops, u, v).distance(pointer) <= HANDLE_HIT
    })
}

/// Distance of the rotation handle above the main crop's top edge.
const ROTATE_OFFSET: f32 = 26.0;

/// The rotation handle and the top-centre point it hangs from.
fn rotation_handle(view: &Viewport, crops: &CropSet) -> (egui::Pos2, egui::Pos2) {
    let top = screen_of(view, crops, crops.main.width / 2.0, 0.0);
    let up = (screen_of(view, crops, crops.main.width / 2.0, -1.0) - top).normalized();
    (top + up * ROTATE_OFFSET, top)
}

fn angle_about(centre: egui::Pos2, point: egui::Pos2) -> f64 {
    f64::from((point.y - centre.y).atan2(point.x - centre.x)).to_degrees()
}

fn local_rect(a: (f64, f64), b: (f64, f64)) -> Area {
    Area {
        x: a.0.min(b.0),
        y: a.1.min(b.1),
        width: (a.0 - b.0).abs(),
        height: (a.1 - b.1).abs(),
    }
}

struct CropEditorConfig {
    editable: bool,
    allow_rotation: bool,
    allow_sub_crops: bool,
    tool: CropTool,
    min_draw_mm: f64,
    nudge_mm: (f64, f64),
}

enum CropAction {
    Update(CropSet),
    Draw(Area),
    Select(Selected),
    AddSub(Area),
    FinishSubTool,
    Nudge(f64, f64),
    SelectNeighbour(isize),
    RemoveSelectedSub,
}

/// Shared pointer and keyboard interaction core for both Preview cropping and
/// Captured item re-cropping.
#[allow(clippy::too_many_arguments)]
fn run_crop_interaction(
    ui: &mut Ui,
    state: &mut CanvasState,
    view: &Viewport,
    response: &egui::Response,
    bounds: Area,
    crops: Option<&CropSet>,
    config: CropEditorConfig,
    mut on_action: impl FnMut(CropAction),
) {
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
        if config.editable && !ui.ctx().text_edit_focused() {
            if config.allow_sub_crops && crops.is_some() {
                let (previous, next) = ui.input_mut(|i| {
                    (
                        i.consume_key(Modifiers::ALT, Key::ArrowLeft),
                        i.consume_key(Modifiers::ALT, Key::ArrowRight),
                    )
                });
                if previous || next {
                    on_action(CropAction::SelectNeighbour(if previous { -1 } else { 1 }));
                }
            }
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
                    let step = if shifted {
                        config.nudge_mm.1
                    } else {
                        config.nudge_mm.0
                    };
                    on_action(CropAction::Nudge(
                        f64::from(dx) * step,
                        f64::from(dy) * step,
                    ));
                }
            }
            if config.allow_sub_crops
                && ui.input_mut(|i| {
                    i.consume_key(Modifiers::NONE, Key::Delete)
                        || i.consume_key(Modifiers::NONE, Key::Backspace)
                })
            {
                on_action(CropAction::RemoveSelectedSub);
            }
        }
    }

    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    // Hover cursor.
    if config.editable
        && state.drag.is_none()
        && config.tool == CropTool::Select
        && let (Some(pointer), Some(crops)) = (response.hover_pos(), crops)
    {
        let (x, y) = view.to_mm(pointer);
        let icon = if config.allow_rotation
            && crops.selected == Selected::Main
            && rotation_handle(view, crops).0.distance(pointer) <= HANDLE_HIT
        {
            Some(CursorIcon::Alias)
        } else if let Some(handle) = handle_at(view, crops, crops.selected_local(), pointer) {
            Some(cursor_for(handle))
        } else {
            crops.moved_by_drag(x, y, bounds).map(|_| CursorIcon::Grab)
        };
        if let Some(icon) = icon {
            ui.ctx().set_cursor_icon(icon);
        }
    } else if config.editable && config.tool != CropTool::Select && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    // A move keeps the closed hand even when the pointer leaves the crop.
    if state
        .drag
        .as_ref()
        .is_some_and(|d| matches!(d.kind, DragKind::MoveMain | DragKind::MoveSub(_)))
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }

    // A plain click selects the crop under the pointer.
    if response.clicked()
        && config.editable
        && config.tool == CropTool::Select
        && let (Some(pointer), Some(crops)) = (pointer, crops)
    {
        let (x, y) = view.to_mm(pointer);
        if let Some(selected) = crops.pick(x, y) {
            on_action(CropAction::Select(selected));
        }
    }

    // Hit-test where the button went down: by the time egui reports a drag,
    // the pointer has moved past its threshold and may have left a handle.
    let press_origin = ui.input(|i| i.pointer.press_origin());
    if response.drag_started()
        && let Some(press) = press_origin.or(pointer)
    {
        let start_mm = view.to_mm(press);
        let secondary = ui.input(|i| i.pointer.secondary_down() || i.pointer.middle_down());
        let inside_bounds = start_mm.0 >= bounds.x
            && start_mm.0 <= bounds.x + bounds.width
            && start_mm.1 >= bounds.y
            && start_mm.1 <= bounds.y + bounds.height;
        let kind = if secondary || !config.editable {
            Some(DragKind::Pan)
        } else {
            match (config.tool, crops) {
                (CropTool::AddSubCrop, Some(crops)) if config.allow_sub_crops => {
                    Some(DragKind::AddSub {
                        anchor: crops.to_local(start_mm.0, start_mm.1),
                    })
                }
                (CropTool::AddSubCrop, _) => None,
                (CropTool::Select, None) => inside_bounds.then_some(DragKind::Draw),
                (CropTool::Select, Some(crops)) => {
                    let rotate = config.allow_rotation
                        && crops.selected == Selected::Main
                        && rotation_handle(view, crops).0.distance(press) <= HANDLE_HIT;
                    let handle = handle_at(view, crops, crops.selected_local(), press);
                    if rotate {
                        Some(DragKind::Rotate)
                    } else if let Some(handle) = handle {
                        Some(match crops.selected {
                            Selected::Main => DragKind::ResizeMain(handle),
                            Selected::Sub(id) => DragKind::ResizeSub(id, handle),
                        })
                    } else {
                        match crops.moved_by_drag(start_mm.0, start_mm.1, bounds) {
                            Some(Selected::Sub(id)) => {
                                on_action(CropAction::Select(Selected::Sub(id)));
                                Some(DragKind::MoveSub(id))
                            }
                            Some(Selected::Main) => {
                                on_action(CropAction::Select(Selected::Main));
                                Some(DragKind::MoveMain)
                            }
                            None => inside_bounds.then_some(DragKind::Draw),
                        }
                    }
                }
            }
        };
        state.drag = kind.map(|kind| Drag {
            kind,
            start: crops.cloned(),
            start_mm,
        });
    }

    if response.dragged()
        && let (Some(drag), Some(pointer)) = (state.drag.clone(), pointer)
    {
        let now = view.to_mm(pointer);
        let (dx, dy) = (now.0 - drag.start_mm.0, now.1 - drag.start_mm.1);
        let mut apply_to_start = |apply: &dyn Fn(&mut CropSet)| {
            if let Some(mut next) = drag.start.clone() {
                apply(&mut next);
                on_action(CropAction::Update(next));
            }
        };
        match drag.kind {
            DragKind::Pan => {
                state.zoom = Some(view.zoom);
                state.pan = view.pan + response.drag_delta();
            }
            DragKind::Draw => {
                let rect = local_rect(drag.start_mm, now);
                state.draft = Some([
                    (rect.x, rect.y),
                    (rect.x + rect.width, rect.y),
                    (rect.x + rect.width, rect.y + rect.height),
                    (rect.x, rect.y + rect.height),
                ]);
                if rect.width >= config.min_draw_mm && rect.height >= config.min_draw_mm {
                    on_action(CropAction::Draw(rect));
                }
            }
            DragKind::AddSub { anchor } => {
                if let Some(crops) = crops {
                    let rect = local_rect(anchor, crops.to_local(now.0, now.1));
                    state.draft = Some(crops.corners_of(rect));
                }
            }
            DragKind::MoveMain => apply_to_start(&|c| c.move_main(dx, dy, bounds)),
            DragKind::ResizeMain(handle) => {
                apply_to_start(&|c| c.resize_main(handle, dx, dy, bounds))
            }
            DragKind::MoveSub(id) => apply_to_start(&|c| c.move_sub(id, dx, dy)),
            DragKind::ResizeSub(id, handle) => {
                apply_to_start(&|c| c.resize_sub(id, handle, dx, dy))
            }
            DragKind::Rotate => {
                if let Some(start) = &drag.start {
                    let (cx, cy) = start.centre();
                    let centre = view.to_screen(cx, cy);
                    let press = view.to_screen(drag.start_mm.0, drag.start_mm.1);
                    let turn = angle_about(centre, pointer) - angle_about(centre, press);
                    let angle = start.angle + turn;
                    apply_to_start(&|c| c.rotate_to(angle, bounds));
                }
            }
        }
    }

    if response.drag_stopped() {
        if let Some(Drag {
            kind: DragKind::AddSub { anchor },
            ..
        }) = &state.drag
            && let (Some(pointer), Some(crops)) = (pointer, crops)
        {
            let (x, y) = view.to_mm(pointer);
            let rect = local_rect(*anchor, crops.to_local(x, y));
            if rect.width >= config.min_draw_mm && rect.height >= config.min_draw_mm {
                on_action(CropAction::AddSub(rect));
            }
        }
        if matches!(
            state.drag.as_ref().map(|d| &d.kind),
            Some(DragKind::AddSub { .. })
        ) {
            on_action(CropAction::FinishSubTool);
        }
        state.drag = None;
        state.draft = None;
    }
}

fn crop_interaction(
    ui: &mut Ui,
    ws: &mut Workspace,
    state: &mut CanvasState,
    view: &Viewport,
    response: &egui::Response,
    texture: Option<egui::TextureId>,
) {
    let Some(bounds) = ws.bounds() else { return };
    let editable = ws.preview.is_some();
    let sub_crops = ws.sub_crops_enabled();
    let crops = ws.crop.clone();

    let config = CropEditorConfig {
        editable,
        allow_rotation: sub_crops,
        allow_sub_crops: sub_crops,
        tool: ws.crop_tool,
        min_draw_mm: crop::MIN_SIZE_MM,
        nudge_mm: (crop::NUDGE_MM, crop::NUDGE_LARGE_MM),
    };
    run_crop_interaction(
        ui,
        state,
        view,
        response,
        bounds,
        crops.as_ref(),
        config,
        |action| match action {
            CropAction::Update(next) => ws.edit_crop(|current, _| {
                let selected = current.selected;
                *current = next;
                current.selected = selected;
            }),
            CropAction::Draw(rect) => ws.set_crop(rect),
            CropAction::Select(selected) => ws.select_crop(selected),
            CropAction::AddSub(rect) => ws.add_sub_crop(rect),
            CropAction::FinishSubTool => ws.crop_tool = CropTool::Select,
            CropAction::Nudge(dx, dy) => {
                if ws.crop.is_some() {
                    ws.edit_crop(|crops, bounds| crops.nudge_by(dx, dy, bounds));
                }
            }
            CropAction::SelectNeighbour(offset) => {
                if let Some(crops) = &mut ws.crop {
                    crops.select_neighbour(offset);
                }
            }
            CropAction::RemoveSelectedSub => ws.remove_selected_sub_crop(),
        },
    );

    if editable && let Some(crops) = &ws.crop {
        paint_crops(
            ui,
            view,
            crops,
            bounds,
            texture,
            sub_crops,
            response.has_focus(),
        );
    }
    if let Some(draft) = state.draft {
        paint_draft(ui, view, draft);
    }
}

fn polygon(view: &Viewport, corners: [(f64, f64); 4]) -> Vec<egui::Pos2> {
    corners
        .iter()
        .map(|(x, y)| view.to_screen(*x, *y))
        .collect()
}

fn outline(painter: &egui::Painter, points: &[egui::Pos2], stroke: Stroke, dashed: bool) {
    let mut closed = points.to_vec();
    closed.push(points[0]);
    if dashed {
        painter.extend(Shape::dashed_line(&closed, stroke, 6.0, 4.0));
    } else {
        painter.add(Shape::line(closed, stroke));
    }
}

fn label(
    painter: &egui::Painter,
    at: egui::Pos2,
    text: String,
    fill: Color32,
    colour: Color32,
    clip: Rect,
) {
    let galley = painter.layout_no_wrap(text, theme::small(), colour);
    let pos = egui::pos2(at.x, (at.y - galley.size().y - 6.0).max(clip.top() + 2.0));
    let bg = Rect::from_min_size(pos, galley.size() + Vec2::new(8.0, 2.0));
    painter.rect_filled(bg, CornerRadius::same(RADIUS_SM), fill);
    painter.galley(pos + Vec2::new(4.0, 1.0), galley, colour);
}

fn paint_handles(painter: &egui::Painter, view: &Viewport, crops: &CropSet, local: Area) {
    let t = tokens();
    for handle in Handle::ALL {
        let (u, v) = handle.position(local);
        let r = Rect::from_center_size(screen_of(view, crops, u, v), Vec2::splat(8.0));
        painter.rect_filled(r, CornerRadius::ZERO, t.reticle_active);
        painter.rect_stroke(
            r,
            CornerRadius::ZERO,
            Stroke::new(1.0, Color32::BLACK),
            StrokeKind::Inside,
        );
    }
}

fn paint_rotation_handle(painter: &egui::Painter, view: &Viewport, crops: &CropSet) {
    let t = tokens();
    let (knob, top) = rotation_handle(view, crops);
    painter.line_segment([top, knob], Stroke::new(3.0, t.reticle_casing));
    painter.line_segment([top, knob], Stroke::new(1.5, t.reticle_active));
    painter.circle_filled(knob, 5.5, t.accent);
    painter.circle_stroke(knob, 5.5, Stroke::new(1.5, t.reticle_active));
}

/// Darkens the frame outside the main crop at any angle: shades the whole
/// frame, then shows the crop at full brightness through a mesh that follows
/// its corners. The mesh is clipped to the frame, so a crop that runs off the
/// frame does not smear its edge pixels.
fn shade_outside(
    painter: &egui::Painter,
    view: &Viewport,
    crops: &CropSet,
    bounds: Area,
    texture: Option<egui::TextureId>,
    alpha: u8,
) {
    let frame = view.area_rect(bounds);
    painter.rect_filled(frame, 0.0, Color32::from_black_alpha(alpha));
    let Some(texture) = texture else { return };
    let mut mesh = egui::Mesh::with_texture(texture);
    for (x, y) in crops.corners() {
        let uv = egui::pos2(
            ((x - bounds.x) / bounds.width) as f32,
            ((y - bounds.y) / bounds.height) as f32,
        );
        mesh.vertices.push(egui::epaint::Vertex {
            pos: view.to_screen(x, y),
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    painter
        .with_clip_rect(painter.clip_rect().intersect(frame))
        .add(Shape::mesh(mesh));
}

fn paint_crops(
    ui: &Ui,
    view: &Viewport,
    crops: &CropSet,
    bounds: Area,
    texture: Option<egui::TextureId>,
    sub_crops: bool,
    focused: bool,
) {
    let t = tokens();
    let painter = ui.painter_at(view.canvas);
    let under = Stroke::new(3.0, t.reticle_casing);
    let chip_bg = Color32::from_rgba_unmultiplied(13, 14, 16, 224);
    let chip_fg = Color32::from_rgb(0xF5, 0xF6, 0xF8);
    let main_points = polygon(view, crops.corners());
    let main_selected = crops.selected == Selected::Main;

    shade_outside(&painter, view, crops, bounds, texture, 120);

    // Optical reticle: #FFFFFF active / #BCC5D4 secondary over a 3 px dark
    // under-stroke so lines stay legible on both white paper and orange film.
    let fits = crops.fits(bounds);
    let main_colour = if !fits {
        t.error
    } else if main_selected {
        t.reticle_active
    } else {
        t.reticle_secondary
    };
    let width = if main_selected && focused { 2.0 } else { 1.5 };
    outline(&painter, &main_points, under, false);
    outline(
        &painter,
        &main_points,
        Stroke::new(width, main_colour),
        sub_crops,
    );
    let main_label = if sub_crops {
        let count = crops.subs.len();
        let rotation = if crops.is_rotated() {
            format!(" · {:.1}°", crops.angle)
        } else {
            String::new()
        };
        format!(
            "Main crop · {count} sub-crop{}{rotation}",
            if count == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "Crop · {:.1} × {:.1} mm",
            crops.main.width, crops.main.height
        )
    };
    let (label_fill, label_text) = if main_selected {
        (t.accent, t.on_accent)
    } else {
        (chip_bg, chip_fg)
    };
    let top_left = main_points
        .iter()
        .copied()
        .fold(main_points[0], |a, b| if b.y < a.y { b } else { a });
    label(
        &painter,
        top_left,
        if fits {
            main_label
        } else {
            "Main crop · outside the scan area".into()
        },
        if fits { label_fill } else { t.error },
        if fits { label_text } else { t.on_accent },
        view.canvas,
    );

    // Sub-crops, numbered in creation order.
    for sub in &crops.subs {
        let number = crops.number(sub.id).unwrap_or(0);
        let inside = crops.sub_is_inside(sub);
        let selected = crops.selected == Selected::Sub(sub.id);
        let points = polygon(view, crops.corners_of(sub.area));
        let colour = if !inside {
            t.error
        } else if selected {
            t.reticle_active
        } else {
            t.reticle_secondary
        };
        outline(&painter, &points, under, false);
        outline(
            &painter,
            &points,
            Stroke::new(if selected { 2.0 } else { 1.5 }, colour),
            !inside,
        );
        let tag = if inside {
            number.to_string()
        } else {
            format!("{number} · Outside")
        };
        let (fill, text) = if !inside {
            (t.error, t.on_accent)
        } else if selected {
            (t.accent, t.on_accent)
        } else {
            (chip_bg, chip_fg)
        };
        let galley = painter.layout_no_wrap(tag, theme::small(), text);
        let at = points[0] + Vec2::new(4.0, 4.0);
        painter.rect_filled(
            Rect::from_min_size(at, galley.size() + Vec2::new(8.0, 2.0)),
            CornerRadius::same(RADIUS_SM),
            fill,
        );
        painter.galley(at + Vec2::new(4.0, 1.0), galley, text);
    }

    // Handles for the selection, plus the rotation handle on the main crop.
    paint_handles(&painter, view, crops, crops.selected_local());
    if sub_crops && main_selected {
        paint_rotation_handle(&painter, view, crops);
    }
}

fn paint_draft(ui: &Ui, view: &Viewport, corners: [(f64, f64); 4]) {
    let t = tokens();
    let painter = ui.painter_at(view.canvas);
    let points = polygon(view, corners);
    painter.add(Shape::convex_polygon(
        points.clone(),
        t.reticle_active.gamma_multiply(0.08),
        Stroke::NONE,
    ));
    outline(&painter, &points, Stroke::new(3.0, t.reticle_casing), false);
    outline(&painter, &points, Stroke::new(1.5, t.reticle_active), true);
}
