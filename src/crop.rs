//! Crop geometry in source millimetres and the canvas viewport transform.
//! No UI context is needed, so every rule here is unit-tested.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

use crate::scanner::Area;

/// Smallest crop edge, in mm.
pub const MIN_SIZE_MM: f64 = 1.0;
/// Arrow-key nudge, in mm; Shift uses [`NUDGE_LARGE_MM`].
pub const NUDGE_MM: f64 = 0.1;
pub const NUDGE_LARGE_MM: f64 = 1.0;
/// Pointer tolerance around handles and edges, in screen points.
pub const HANDLE_HIT: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Handle {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::NW,
        Handle::N,
        Handle::NE,
        Handle::E,
        Handle::SE,
        Handle::S,
        Handle::SW,
        Handle::W,
    ];

    /// Which edges the handle moves: (left, right, top, bottom).
    fn edges(self) -> (bool, bool, bool, bool) {
        match self {
            Handle::N => (false, false, true, false),
            Handle::S => (false, false, false, true),
            Handle::E => (false, true, false, false),
            Handle::W => (true, false, false, false),
            Handle::NE => (false, true, true, false),
            Handle::NW => (true, false, true, false),
            Handle::SE => (false, true, false, true),
            Handle::SW => (true, false, false, true),
        }
    }

    /// The handle position on `area`, in mm.
    pub fn position(self, area: Area) -> (f64, f64) {
        let (l, r, t, b) = self.edges();
        let x = if l {
            area.x
        } else if r {
            area.x + area.width
        } else {
            area.x + area.width / 2.0
        };
        let y = if t {
            area.y
        } else if b {
            area.y + area.height
        } else {
            area.y + area.height / 2.0
        };
        (x, y)
    }
}

/// What a pointer drag on the crop acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragTarget {
    Move,
    Handle(Handle),
}

/// Crop presets for the flatbed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    FullArea,
    Manual,
    A4,
    Letter,
}

impl Preset {
    pub const ALL: [Preset; 4] = [Preset::FullArea, Preset::Manual, Preset::A4, Preset::Letter];

    pub fn label(self) -> &'static str {
        match self {
            Preset::FullArea => "Full area",
            Preset::Manual => "Manual",
            Preset::A4 => "A4",
            Preset::Letter => "Letter",
        }
    }

    /// Physical portrait size in mm for paper presets.
    pub fn size_mm(self) -> Option<(f64, f64)> {
        match self {
            Preset::A4 => Some((210.0, 297.0)),
            Preset::Letter => Some((215.9, 279.4)),
            _ => None,
        }
    }

    /// Whether the preset fits on a bed of `bounds`.
    pub fn fits(self, bounds: Area) -> bool {
        self.size_mm()
            .is_none_or(|(w, h)| w <= bounds.width + 1e-6 && h <= bounds.height + 1e-6)
    }

    /// The crop after choosing this preset. Paper sizes are centred over the
    /// current crop, then shifted to stay on the bed.
    pub fn apply(self, current: Area, bounds: Area) -> Area {
        match self {
            Preset::FullArea => bounds,
            Preset::Manual => clamp(current, bounds),
            Preset::A4 | Preset::Letter => {
                let (w, h) = self.size_mm().unwrap_or_default();
                let (w, h) = (w.min(bounds.width), h.min(bounds.height));
                let (cx, cy) = (
                    current.x + current.width / 2.0,
                    current.y + current.height / 2.0,
                );
                shift_inside(
                    Area {
                        x: cx - w / 2.0,
                        y: cy - h / 2.0,
                        width: w,
                        height: h,
                    },
                    bounds,
                )
            }
        }
    }
}

/// Moves `area` so it lies inside `bounds`, keeping its size where possible.
pub fn shift_inside(area: Area, bounds: Area) -> Area {
    let width = area.width.min(bounds.width);
    let height = area.height.min(bounds.height);
    Area {
        x: area.x.clamp(bounds.x, bounds.x + bounds.width - width),
        y: area.y.clamp(bounds.y, bounds.y + bounds.height - height),
        width,
        height,
    }
}

/// Fits `area` into `bounds`: shrinks it to the bounds, enforces the minimum
/// size, then shifts it inside.
pub fn clamp(area: Area, bounds: Area) -> Area {
    let min_w = MIN_SIZE_MM.min(bounds.width);
    let min_h = MIN_SIZE_MM.min(bounds.height);
    shift_inside(
        Area {
            width: area.width.clamp(min_w, bounds.width),
            height: area.height.clamp(min_h, bounds.height),
            ..area
        },
        bounds,
    )
}

/// Moves the whole crop by `(dx, dy)` mm, stopping at the bounds.
pub fn move_by(area: Area, dx: f64, dy: f64, bounds: Area) -> Area {
    shift_inside(
        Area {
            x: area.x + dx,
            y: area.y + dy,
            ..area
        },
        bounds,
    )
}

/// Arrow-key nudge: 0.1 mm, or 1 mm with Shift.
pub fn nudge(area: Area, dx: i8, dy: i8, large: bool, bounds: Area) -> Area {
    let step = if large { NUDGE_LARGE_MM } else { NUDGE_MM };
    move_by(area, f64::from(dx) * step, f64::from(dy) * step, bounds)
}

/// Moves the edges a handle controls by `(dx, dy)` mm. Edges stop at the
/// bounds and never cross, keeping [`MIN_SIZE_MM`].
pub fn resize(area: Area, handle: Handle, dx: f64, dy: f64, bounds: Area) -> Area {
    let (l, r, t, b) = handle.edges();
    let mut left = area.x;
    let mut right = area.x + area.width;
    let mut top = area.y;
    let mut bottom = area.y + area.height;
    let (bx0, bx1) = (bounds.x, bounds.x + bounds.width);
    let (by0, by1) = (bounds.y, bounds.y + bounds.height);
    if l {
        left = (left + dx).clamp(bx0, (right - MIN_SIZE_MM).max(bx0));
    }
    if r {
        right = (right + dx).clamp((left + MIN_SIZE_MM).min(bx1), bx1);
    }
    if t {
        top = (top + dy).clamp(by0, (bottom - MIN_SIZE_MM).max(by0));
    }
    if b {
        bottom = (bottom + dy).clamp((top + MIN_SIZE_MM).min(by1), by1);
    }
    Area {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// A numeric crop field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    X,
    Y,
    Width,
    Height,
}

/// Applies a committed numeric edit. When a value would place part of the
/// crop outside `bounds`, the typed edge is kept (clamped so at least the
/// minimum size fits) and the crop shrinks to the edge of `bounds`.
pub fn set_field(area: Area, field: Field, value: f64, bounds: Area) -> Area {
    if !value.is_finite() {
        return area;
    }
    let min_w = MIN_SIZE_MM.min(bounds.width);
    let min_h = MIN_SIZE_MM.min(bounds.height);
    let max_x = bounds.x + bounds.width;
    let max_y = bounds.y + bounds.height;
    match field {
        Field::X => {
            let x = value.clamp(bounds.x, max_x - min_w);
            let width = area.width.min(max_x - x).max(min_w);
            Area { x, width, ..area }
        }
        Field::Y => {
            let y = value.clamp(bounds.y, max_y - min_h);
            let height = area.height.min(max_y - y).max(min_h);
            Area { y, height, ..area }
        }
        Field::Width => {
            let width = value.clamp(min_w, max_x - area.x);
            Area { width, ..area }
        }
        Field::Height => {
            let height = value.clamp(min_h, max_y - area.y);
            Area { height, ..area }
        }
    }
}

/// Maps source millimetres to canvas screen points.
///
/// `zoom` is screen points per mm; `pan` offsets the source centre from the
/// canvas centre in screen points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub canvas: Rect,
    pub bounds: Area,
    pub zoom: f32,
    pub pan: Vec2,
}

impl Viewport {
    /// Fits the whole source into the canvas with a small margin.
    pub fn fit(canvas: Rect, bounds: Area) -> Self {
        let zoom = Self::fit_zoom(canvas, bounds);
        Self {
            canvas,
            bounds,
            zoom,
            pan: Vec2::ZERO,
        }
    }

    pub fn fit_zoom(canvas: Rect, bounds: Area) -> f32 {
        let margin = 0.94;
        let zx = canvas.width() / bounds.width.max(1e-3) as f32;
        let zy = canvas.height() / bounds.height.max(1e-3) as f32;
        (zx.min(zy) * margin).max(1e-3)
    }

    fn source_centre(&self) -> (f64, f64) {
        (
            self.bounds.x + self.bounds.width / 2.0,
            self.bounds.y + self.bounds.height / 2.0,
        )
    }

    pub fn to_screen(&self, x_mm: f64, y_mm: f64) -> Pos2 {
        let (cx, cy) = self.source_centre();
        self.canvas.center()
            + self.pan
            + vec2(
                ((x_mm - cx) as f32) * self.zoom,
                ((y_mm - cy) as f32) * self.zoom,
            )
    }

    pub fn to_mm(&self, point: Pos2) -> (f64, f64) {
        let (cx, cy) = self.source_centre();
        let offset = point - self.canvas.center() - self.pan;
        (
            cx + f64::from(offset.x / self.zoom),
            cy + f64::from(offset.y / self.zoom),
        )
    }

    pub fn area_rect(&self, area: Area) -> Rect {
        Rect::from_min_max(
            self.to_screen(area.x, area.y),
            self.to_screen(area.x + area.width, area.y + area.height),
        )
    }

    /// A screen-space delta in mm.
    pub fn delta_mm(&self, delta: Vec2) -> (f64, f64) {
        (
            f64::from(delta.x / self.zoom),
            f64::from(delta.y / self.zoom),
        )
    }

    /// Zooms by `factor`, keeping the source point under `anchor` fixed.
    pub fn zoom_about(&mut self, anchor: Pos2, factor: f32) {
        let fixed = self.to_mm(anchor);
        let fit = Self::fit_zoom(self.canvas, self.bounds);
        let min = (fit * 0.25).min(0.05);
        let max = (fit * 64.0).max(400.0);
        self.zoom = (self.zoom * factor).clamp(min, max);
        let moved = self.to_screen(fixed.0, fixed.1);
        self.pan += anchor - moved;
    }

    /// What the pointer would drag on `area`, if anything.
    pub fn hit_test(&self, area: Area, pointer: Pos2) -> Option<DragTarget> {
        for handle in Handle::ALL {
            let (x, y) = handle.position(area);
            if self.to_screen(x, y).distance(pointer) <= HANDLE_HIT {
                return Some(DragTarget::Handle(handle));
            }
        }
        self.area_rect(area)
            .contains(pointer)
            .then_some(DragTarget::Move)
    }
}

/// A screen point from a pair of coordinates; handy in tests.
pub fn screen(x: f32, y: f32) -> Pos2 {
    pos2(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BED: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 216.0,
        height: 297.0,
    };

    fn area(x: f64, y: f64, width: f64, height: f64) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    fn close(a: Area, b: Area) -> bool {
        [
            (a.x, b.x),
            (a.y, b.y),
            (a.width, b.width),
            (a.height, b.height),
        ]
        .iter()
        .all(|(p, q)| (p - q).abs() < 1e-6)
    }

    #[test]
    fn crop_move_stops_at_bounds_and_keeps_size() {
        let moved = move_by(area(200.0, 10.0, 10.0, 10.0), 50.0, -30.0, BED);
        assert!(close(moved, area(206.0, 0.0, 10.0, 10.0)));
    }

    #[test]
    fn crop_handles_resize_without_crossing_or_leaving_bounds() {
        let start = area(10.0, 10.0, 50.0, 50.0);
        assert!(close(
            resize(start, Handle::SE, 5.0, 7.0, BED),
            area(10.0, 10.0, 55.0, 57.0)
        ));
        assert!(close(
            resize(start, Handle::NW, -20.0, -20.0, BED),
            area(0.0, 0.0, 60.0, 60.0)
        ));
        // Dragging past the opposite edge stops at the minimum size.
        let squashed = resize(start, Handle::W, 500.0, 0.0, BED);
        assert!((squashed.width - MIN_SIZE_MM).abs() < 1e-9);
        assert!((squashed.x + squashed.width - 60.0).abs() < 1e-9);
        // Edge handles move one axis only.
        let tall = resize(start, Handle::N, 99.0, -5.0, BED);
        assert!(close(tall, area(10.0, 5.0, 50.0, 55.0)));
    }

    #[test]
    fn crop_keyboard_nudge_steps() {
        let start = area(10.0, 10.0, 20.0, 20.0);
        assert!(close(
            nudge(start, 1, 0, false, BED),
            area(10.1, 10.0, 20.0, 20.0)
        ));
        assert!(close(
            nudge(start, 0, -1, true, BED),
            area(10.0, 9.0, 20.0, 20.0)
        ));
        assert!(close(
            nudge(area(0.0, 0.0, 5.0, 5.0), -1, -1, true, BED),
            area(0.0, 0.0, 5.0, 5.0)
        ));
    }

    #[test]
    fn crop_presets_centre_and_clamp() {
        let current = area(100.0, 100.0, 20.0, 20.0);
        // Centred over the crop centre (110, 110), then shifted onto the bed.
        let a4 = Preset::A4.apply(current, BED);
        assert!(close(a4, area(5.0, 0.0, 210.0, 297.0)));
        let letter = Preset::Letter.apply(area(100.0, 10.0, 10.0, 10.0), BED);
        assert!(close(letter, area(0.0, 0.0, 215.9, 279.4)));
        assert!(close(Preset::FullArea.apply(current, BED), BED));
        assert!(close(Preset::Manual.apply(current, BED), current));
        let film = area(0.0, 0.0, 36.0, 228.0);
        assert!(!Preset::A4.fits(film) && Preset::FullArea.fits(film));
    }

    #[test]
    fn crop_numeric_fields_clamp_and_shrink_to_bounds() {
        // Typing X or Y on a full-bed crop moves that edge and shrinks to the far edge.
        assert!(close(
            set_field(BED, Field::X, 50.0, BED),
            area(50.0, 0.0, 166.0, 297.0)
        ));
        assert!(close(
            set_field(BED, Field::Y, 40.0, BED),
            area(0.0, 40.0, 216.0, 257.0)
        ));

        let start = area(10.0, 10.0, 20.0, 20.0);
        // When the shifted crop fits, its size is preserved.
        assert!(close(
            set_field(start, Field::X, 50.0, BED),
            area(50.0, 10.0, 20.0, 20.0)
        ));
        // Past the far edge, it shrinks to fit; past max - MIN_SIZE_MM, it clamps to MIN_SIZE_MM.
        assert!(close(
            set_field(start, Field::X, 210.0, BED),
            area(210.0, 10.0, 6.0, 20.0)
        ));
        assert!(close(
            set_field(start, Field::X, 300.0, BED),
            area(215.0, 10.0, 1.0, 20.0)
        ));
        assert!(close(
            set_field(start, Field::Y, 290.0, BED),
            area(10.0, 290.0, 20.0, 7.0)
        ));
        assert!(close(
            set_field(start, Field::Width, 500.0, BED),
            area(10.0, 10.0, 206.0, 20.0)
        ));
        assert!(close(
            set_field(start, Field::Height, 0.0, BED),
            area(10.0, 10.0, 20.0, 1.0)
        ));
        assert!(close(set_field(start, Field::Y, f64::NAN, BED), start));
    }

    #[test]
    fn crop_viewport_round_trips_under_zoom_and_pan() {
        let canvas = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
        let mut view = Viewport::fit(canvas, BED);
        let probe = (54.0, 200.0);
        let anchor = view.to_screen(probe.0, probe.1);
        view.zoom_about(anchor, 3.0);
        // The anchored source point stays under the pointer.
        assert!(view.to_screen(probe.0, probe.1).distance(anchor) < 1e-3);
        view.pan += vec2(-40.0, 25.0);
        let (x, y) = view.to_mm(view.to_screen(12.5, 280.0));
        assert!((x - 12.5).abs() < 1e-3 && (y - 280.0).abs() < 1e-3);
        let (dx, dy) = view.delta_mm(vec2(view.zoom * 2.0, -view.zoom));
        assert!((dx - 2.0).abs() < 1e-5 && (dy + 1.0).abs() < 1e-5);
    }

    #[test]
    fn crop_hit_test_prefers_handles() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(432.0, 594.0));
        let view = Viewport {
            canvas,
            bounds: BED,
            zoom: 2.0,
            pan: Vec2::ZERO,
        };
        let crop = area(10.0, 10.0, 50.0, 50.0);
        assert_eq!(
            view.hit_test(crop, screen(20.0, 20.0)),
            Some(DragTarget::Handle(Handle::NW))
        );
        assert_eq!(
            view.hit_test(crop, screen(120.0, 70.0)),
            Some(DragTarget::Handle(Handle::E))
        );
        assert_eq!(
            view.hit_test(crop, screen(60.0, 80.0)),
            Some(DragTarget::Move)
        );
        assert_eq!(view.hit_test(crop, screen(300.0, 300.0)), None);
    }
}
