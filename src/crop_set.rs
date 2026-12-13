//! A main crop with optional rotation and its sub-crops.
//!
//! The main crop is a rectangle `main` in source mm, rotated by `angle`
//! degrees about its centre (clockwise on screen, where y points down).
//! Sub-crops are rectangles in the main crop's *local* frame: mm from its
//! unrotated top-left corner. Moving or rotating the main crop carries the
//! sub-crops along.

use crate::crop::{self, Field, Handle};
use crate::scanner::Area;

const EPS: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubCrop {
    pub id: u64,
    /// Local mm, relative to the main crop's unrotated top-left.
    pub area: Area,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selected {
    Main,
    Sub(u64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CropSet {
    pub main: Area,
    /// Degrees, clockwise on screen.
    pub angle: f64,
    /// In creation order.
    pub subs: Vec<SubCrop>,
    pub selected: Selected,
    next_id: u64,
}

fn rotate(dx: f64, dy: f64, degrees: f64) -> (f64, f64) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    (dx * cos - dy * sin, dx * sin + dy * cos)
}

impl CropSet {
    pub fn new(main: Area) -> Self {
        Self {
            main,
            angle: 0.0,
            subs: Vec::new(),
            selected: Selected::Main,
            next_id: 0,
        }
    }

    pub fn is_rotated(&self) -> bool {
        self.angle.abs() > EPS
    }

    pub fn centre(&self) -> (f64, f64) {
        (
            self.main.x + self.main.width / 2.0,
            self.main.y + self.main.height / 2.0,
        )
    }

    /// The main crop's own rectangle in its local frame.
    pub fn local_bounds(&self) -> Area {
        Area {
            x: 0.0,
            y: 0.0,
            width: self.main.width,
            height: self.main.height,
        }
    }

    /// Local mm → source mm.
    pub fn to_source(&self, u: f64, v: f64) -> (f64, f64) {
        let (cx, cy) = self.centre();
        let (dx, dy) = rotate(
            u - self.main.width / 2.0,
            v - self.main.height / 2.0,
            self.angle,
        );
        (cx + dx, cy + dy)
    }

    /// Source mm → local mm.
    pub fn to_local(&self, x: f64, y: f64) -> (f64, f64) {
        let (cx, cy) = self.centre();
        let (du, dv) = rotate(x - cx, y - cy, -self.angle);
        (du + self.main.width / 2.0, dv + self.main.height / 2.0)
    }

    /// A source-space delta in the local frame.
    pub fn delta_to_local(&self, dx: f64, dy: f64) -> (f64, f64) {
        rotate(dx, dy, -self.angle)
    }

    /// Corners of a local rectangle in source mm: TL, TR, BR, BL.
    pub fn corners_of(&self, local: Area) -> [(f64, f64); 4] {
        [
            (local.x, local.y),
            (local.x + local.width, local.y),
            (local.x + local.width, local.y + local.height),
            (local.x, local.y + local.height),
        ]
        .map(|(u, v)| self.to_source(u, v))
    }

    pub fn corners(&self) -> [(f64, f64); 4] {
        self.corners_of(self.local_bounds())
    }

    /// The axis-aligned source area that holds the whole main crop: the one
    /// area the scanner acquires.
    pub fn bounds(&self) -> Area {
        let corners = self.corners();
        let xs = corners.map(|c| c.0);
        let ys = corners.map(|c| c.1);
        let (x0, x1) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (y0, y1) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        Area {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }

    /// Whether the rotated main crop lies on the source.
    pub fn fits(&self, source: Area) -> bool {
        let b = self.bounds();
        b.x >= source.x - EPS
            && b.y >= source.y - EPS
            && b.x + b.width <= source.x + source.width + EPS
            && b.y + b.height <= source.y + source.height + EPS
    }

    pub fn sub(&self, id: u64) -> Option<&SubCrop> {
        self.subs.iter().find(|s| s.id == id)
    }

    /// 1-based display number in creation order.
    pub fn number(&self, id: u64) -> Option<usize> {
        self.subs.iter().position(|s| s.id == id).map(|i| i + 1)
    }

    /// Moves between the main crop and its sub-crops in creation order.
    pub fn select_neighbour(&mut self, offset: isize) {
        let index = match self.selected {
            Selected::Main => 0,
            Selected::Sub(id) => self.number(id).unwrap_or(0),
        };
        let next = index.saturating_add_signed(offset).min(self.subs.len());
        self.selected = next
            .checked_sub(1)
            .map_or(Selected::Main, |index| Selected::Sub(self.subs[index].id));
    }

    pub fn sub_is_inside(&self, sub: &SubCrop) -> bool {
        let a = sub.area;
        a.x >= -EPS
            && a.y >= -EPS
            && a.x + a.width <= self.main.width + EPS
            && a.y + a.height <= self.main.height + EPS
    }

    /// Sub-crops that fall outside the main crop.
    pub fn outside(&self) -> Vec<u64> {
        self.subs
            .iter()
            .filter(|s| !self.sub_is_inside(s))
            .map(|s| s.id)
            .collect()
    }

    /// Why Scan is blocked, if it is.
    pub fn capture_blocker(&self, source: Area) -> Option<String> {
        if !self.fits(source) {
            return Some("The rotated main crop extends past the scan area.".into());
        }
        let outside = self.outside();
        if !outside.is_empty() {
            let numbers: Vec<String> = outside
                .iter()
                .filter_map(|id| self.number(*id))
                .map(|n| n.to_string())
                .collect();
            return Some(format!(
                "Sub-crop {} is outside the main crop. Move it or remove it.",
                numbers.join(", ")
            ));
        }
        None
    }

    /// Adds a sub-crop (local mm), clamped into the main crop, and selects it.
    pub fn add_sub(&mut self, local: Area) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let area = crop::clamp(local, self.local_bounds());
        self.subs.push(SubCrop { id, area });
        self.selected = Selected::Sub(id);
        id
    }

    pub fn remove_sub(&mut self, id: u64) {
        self.subs.retain(|s| s.id != id);
        if self.selected == Selected::Sub(id) {
            self.selected = Selected::Main;
        }
    }

    /// Moves the main crop (and its sub-crops) by a source delta, stopping
    /// at the source edges.
    pub fn move_main(&mut self, dx: f64, dy: f64, source: Area) {
        let bounds = self.bounds();
        let moved = crop::move_by(bounds, dx, dy, source);
        if bounds.width <= source.width + EPS && bounds.height <= source.height + EPS {
            self.main.x += moved.x - bounds.x;
            self.main.y += moved.y - bounds.y;
        }
    }

    /// Keeps the main crop on the source by shifting it, when it fits.
    fn shift_onto(&mut self, source: Area) {
        self.move_main(0.0, 0.0, source);
    }

    /// Sets the angle, then shifts the crop back onto the source if it can.
    pub fn rotate_to(&mut self, degrees: f64, source: Area) {
        if !degrees.is_finite() {
            return;
        }
        self.angle = ((degrees + 180.0).rem_euclid(360.0)) - 180.0;
        self.shift_onto(source);
    }

    /// Replaces the main rectangle from new local edges, keeping sub-crops
    /// fixed in source space.
    fn set_local_edges(&mut self, left: f64, top: f64, right: f64, bottom: f64) {
        let (cx, cy) = self.to_source((left + right) / 2.0, (top + bottom) / 2.0);
        let (width, height) = (right - left, bottom - top);
        self.main = Area {
            x: cx - width / 2.0,
            y: cy - height / 2.0,
            width,
            height,
        };
        for sub in &mut self.subs {
            sub.area.x -= left;
            sub.area.y -= top;
        }
    }

    /// Resizes the main crop with a handle by a *source* delta. Sub-crops
    /// keep their source geometry.
    pub fn resize_main(&mut self, handle: Handle, dx: f64, dy: f64, source: Area) {
        let before = self.clone();
        if !self.is_rotated() {
            let resized = crop::resize(self.main, handle, dx, dy, source);
            let (left, top) = (resized.x - self.main.x, resized.y - self.main.y);
            self.set_local_edges(left, top, left + resized.width, top + resized.height);
            return;
        }
        let (du, dv) = self.delta_to_local(dx, dy);
        let local = crop::resize(
            self.local_bounds(),
            handle,
            du,
            dv,
            Area {
                x: -1e6,
                y: -1e6,
                width: 2e6,
                height: 2e6,
            },
        );
        self.set_local_edges(
            local.x,
            local.y,
            local.x + local.width,
            local.y + local.height,
        );
        if !self.fits(source) {
            *self = before;
        }
    }

    /// Moves a sub-crop by a *source* delta, within the main crop.
    pub fn move_sub(&mut self, id: u64, dx: f64, dy: f64) {
        let (du, dv) = self.delta_to_local(dx, dy);
        let bounds = self.local_bounds();
        if let Some(sub) = self.subs.iter_mut().find(|s| s.id == id) {
            sub.area = crop::move_by(sub.area, du, dv, bounds);
        }
    }

    /// Resizes a sub-crop with a handle by a *source* delta, within the main
    /// crop.
    pub fn resize_sub(&mut self, id: u64, handle: Handle, dx: f64, dy: f64) {
        let (du, dv) = self.delta_to_local(dx, dy);
        let bounds = self.local_bounds();
        if let Some(sub) = self.subs.iter_mut().find(|s| s.id == id) {
            sub.area = crop::resize(sub.area, handle, du, dv, bounds);
        }
    }

    /// Arrow-key nudge of the selected crop, in screen directions.
    pub fn nudge(&mut self, dx: i8, dy: i8, large: bool, source: Area) {
        let step = if large {
            crop::NUDGE_LARGE_MM
        } else {
            crop::NUDGE_MM
        };
        self.nudge_by(f64::from(dx) * step, f64::from(dy) * step, source);
    }

    /// Moves the selected crop by `(dx, dy)` in source mm.
    pub fn nudge_by(&mut self, dx: f64, dy: f64, source: Area) {
        match self.selected {
            Selected::Main => self.move_main(dx, dy, source),
            Selected::Sub(id) => self.move_sub(id, dx, dy),
        }
    }

    /// Applies a committed numeric edit to the selected crop. Main crop
    /// fields are in source mm; sub-crop fields in mm from the main crop's
    /// top-left.
    pub fn set_field(&mut self, field: Field, value: f64, source: Area) {
        if !value.is_finite() {
            return;
        }
        match self.selected {
            Selected::Main => {
                if self.is_rotated() {
                    self.set_rotated_field(field, value, source);
                } else {
                    let updated = crop::set_field(self.main, field, value, source);
                    let (left, top) = (updated.x - self.main.x, updated.y - self.main.y);
                    match field {
                        // Position edits move everything together.
                        Field::X | Field::Y => self.main = updated,
                        Field::Width | Field::Height => self.set_local_edges(
                            left,
                            top,
                            left + updated.width,
                            top + updated.height,
                        ),
                    }
                }
            }
            Selected::Sub(id) => {
                let bounds = self.local_bounds();
                if let Some(sub) = self.subs.iter_mut().find(|s| s.id == id) {
                    sub.area = crop::set_field(sub.area, field, value, bounds);
                }
            }
        }
    }

    /// Applies a numeric edit to a rotated main crop, shrinking it to stay on
    /// `source` instead of rejecting inputs that would overflow an edge.
    fn set_rotated_field(&mut self, field: Field, value: f64, source: Area) {
        let before = self.clone();
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (s, c) = (sin.abs(), cos.abs());
        let min_w = crop::MIN_SIZE_MM.min(source.width);
        let min_h = crop::MIN_SIZE_MM.min(source.height);
        let (sx0, sx1) = (source.x, source.x + source.width);
        let (sy0, sy1) = (source.y, source.y + source.height);
        match field {
            Field::X => {
                let h = self.main.height;
                let cy = self.main.y + h / 2.0;
                let x_max = sx1 - (min_w * (1.0 + c) + h * s) / 2.0;
                let mut x = value.min(x_max);
                let w_right = (2.0 * (sx1 - x) - h * s) / (1.0 + c);
                let w_vert = if s > EPS {
                    (2.0 * (cy - sy0).min(sy1 - cy) - h * c) / s
                } else {
                    f64::INFINITY
                };
                let mut w = self.main.width.min(w_right).min(w_vert);
                if w >= min_w {
                    let x_min = sx0 + (h * s - w * (1.0 - c)) / 2.0;
                    if x < x_min {
                        x = x_min;
                        w = w.min((2.0 * (sx1 - x) - h * s) / (1.0 + c));
                    }
                }
                if w >= min_w {
                    self.main.x = x;
                    self.main.width = w;
                }
            }
            Field::Y => {
                let w = self.main.width;
                let cx = self.main.x + w / 2.0;
                let y_max = sy1 - (min_h * (1.0 + c) + w * s) / 2.0;
                let mut y = value.min(y_max);
                let h_bottom = (2.0 * (sy1 - y) - w * s) / (1.0 + c);
                let h_horiz = if s > EPS {
                    (2.0 * (cx - sx0).min(sx1 - cx) - w * c) / s
                } else {
                    f64::INFINITY
                };
                let mut h = self.main.height.min(h_bottom).min(h_horiz);
                if h >= min_h {
                    let y_min = sy0 + (w * s - h * (1.0 - c)) / 2.0;
                    if y < y_min {
                        y = y_min;
                        h = h.min((2.0 * (sy1 - y) - w * s) / (1.0 + c));
                    }
                }
                if h >= min_h {
                    self.main.y = y;
                    self.main.height = h;
                }
            }
            Field::Width => {
                let height = self.main.height;
                self.fit_rotated_size(value.max(min_w), min_w, source, |crop, w| {
                    crop.set_local_edges(0.0, 0.0, w, height);
                });
            }
            Field::Height => {
                let width = self.main.width;
                self.fit_rotated_size(value.max(min_h), min_h, source, |crop, h| {
                    crop.set_local_edges(0.0, 0.0, width, h);
                });
            }
        }
        if !self.fits(source) {
            *self = before;
        }
    }

    fn fit_rotated_size(
        &mut self,
        target: f64,
        min_size: f64,
        source: Area,
        apply: impl Fn(&mut Self, f64),
    ) {
        let before = self.clone();
        apply(self, target);
        if self.fits(source) {
            return;
        }
        let mut lo_crop = before.clone();
        apply(&mut lo_crop, min_size);
        if !lo_crop.fits(source) {
            *self = before;
            return;
        }
        let (mut lo, mut hi) = (min_size, target);
        for _ in 0..50 {
            let mid = (lo + hi) / 2.0;
            let mut probe = before.clone();
            apply(&mut probe, mid);
            if probe.fits(source) {
                lo = mid;
                lo_crop = probe;
            } else {
                hi = mid;
            }
        }
        *self = lo_crop;
    }

    /// The rectangle edited by handles for the current selection, in local
    /// mm (the main crop's own rectangle for `Main`).
    pub fn selected_local(&self) -> Area {
        match self.selected {
            Selected::Main => self.local_bounds(),
            Selected::Sub(id) => self.sub(id).map_or(self.local_bounds(), |s| s.area),
        }
    }

    /// The topmost crop under a source point: the newest sub-crop, then the
    /// main crop.
    pub fn pick(&self, x: f64, y: f64) -> Option<Selected> {
        let (u, v) = self.to_local(x, y);
        let inside = |a: &Area| u >= a.x && u <= a.x + a.width && v >= a.y && v <= a.y + a.height;
        self.subs
            .iter()
            .rev()
            .find(|s| inside(&s.area))
            .map(|s| Selected::Sub(s.id))
            .or_else(|| inside(&self.local_bounds()).then_some(Selected::Main))
    }

    /// Whether the main crop is straight and covers the whole source, as it
    /// does after the first preview.
    pub fn covers(&self, source: Area) -> bool {
        const TOLERANCE_MM: f64 = 0.01;
        !self.is_rotated()
            && self.main.x <= source.x + TOLERANCE_MM
            && self.main.y <= source.y + TOLERANCE_MM
            && self.main.x + self.main.width >= source.x + source.width - TOLERANCE_MM
            && self.main.y + self.main.height >= source.y + source.height - TOLERANCE_MM
    }

    /// The crop that a drag starting at a source point moves. A sub-crop
    /// always moves; the main crop moves only once it no longer covers the
    /// whole source, so dragging inside a full-area crop draws a new one.
    pub fn moved_by_drag(&self, x: f64, y: f64, source: Area) -> Option<Selected> {
        match self.pick(x, y) {
            Some(Selected::Main) if self.covers(source) => None,
            picked => picked,
        }
    }

    /// The local rectangles to extract, in creation order: the sub-crops, or
    /// the whole main crop when there are none.
    pub fn outputs(&self) -> Vec<Area> {
        if self.subs.is_empty() {
            vec![self.local_bounds()]
        } else {
            self.subs.iter().map(|s| s.area).collect()
        }
    }

    /// Whether Scan output differs from the raw acquisition.
    pub fn needs_extraction(&self) -> bool {
        self.is_rotated() || !self.subs.is_empty()
    }
}

/// Whether a source holds film, so sub-crops and rotation apply.
pub fn is_transparency(source: Option<&str>) -> bool {
    source.is_some_and(|s| {
        let s = s.to_ascii_lowercase();
        ["transparen", "film", "slide", "negative", "tma"]
            .iter()
            .any(|k| s.contains(k))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 259.94,
    };

    fn area(x: f64, y: f64, width: f64, height: f64) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    fn strip() -> CropSet {
        let mut set = CropSet::new(area(20.0, 30.0, 40.0, 150.0));
        set.add_sub(area(2.0, 2.0, 36.0, 24.0));
        set.add_sub(area(2.0, 30.0, 30.0, 20.0));
        set.add_sub(area(5.0, 55.0, 34.0, 30.0));
        set.selected = Selected::Main;
        set
    }

    #[test]
    fn a_drag_inside_a_full_area_crop_draws_and_inside_a_smaller_one_moves() {
        let mut set = CropSet::new(FILM);
        assert!(set.covers(FILM));
        assert_eq!(set.moved_by_drag(100.0, 100.0, FILM), None);
        let id = set.add_sub(area(10.0, 10.0, 30.0, 30.0));
        assert_eq!(set.moved_by_drag(20.0, 20.0, FILM), Some(Selected::Sub(id)));

        set.rotate_to(5.0, FILM);
        assert!(!set.covers(FILM));
        assert_eq!(set.moved_by_drag(100.0, 130.0, FILM), Some(Selected::Main));

        let set = strip();
        assert!(!set.covers(FILM));
        assert_eq!(set.moved_by_drag(50.0, 140.0, FILM), Some(Selected::Main));
        assert_eq!(set.moved_by_drag(150.0, 140.0, FILM), None);
    }

    #[test]
    fn sub_crop_transforms_round_trip_under_rotation() {
        let mut set = strip();
        set.rotate_to(17.0, FILM);
        for (u, v) in [(0.0, 0.0), (12.5, 70.0), (40.0, 150.0)] {
            let (x, y) = set.to_source(u, v);
            assert!(close(set.to_local(x, y), (u, v)));
        }
        // The centre is fixed by rotation.
        assert!(close(set.to_source(20.0, 75.0), set.centre()));
        // A 90° turn swaps the bounds' sides.
        set.rotate_to(90.0, FILM);
        let b = set.bounds();
        assert!((b.width - 150.0).abs() < 1e-9 && (b.height - 40.0).abs() < 1e-9);
    }

    #[test]
    fn sub_crop_moves_and_rotations_carry_sub_crops() {
        let mut set = strip();
        let before = set.corners_of(set.subs[1].area);
        set.move_main(10.0, -5.0, FILM);
        let after = set.corners_of(set.subs[1].area);
        assert!(close(after[0], (before[0].0 + 10.0, before[0].1 - 5.0)));
        let local = set.subs[1].area;
        set.rotate_to(5.0, FILM);
        assert_eq!(set.subs[1].area, local, "local geometry unchanged");
        assert!(set.outside().is_empty());
    }

    #[test]
    fn sub_crop_resizing_the_main_crop_keeps_sub_crops_in_place() {
        for angle in [0.0, 12.0] {
            let mut set = strip();
            set.rotate_to(angle, FILM);
            let fixed: Vec<_> = set.subs.iter().map(|s| set.corners_of(s.area)).collect();
            set.resize_main(Handle::NW, -3.0, -4.0, FILM);
            set.resize_main(Handle::E, 2.0, 0.0, FILM);
            for (sub, corners) in set.subs.iter().zip(&fixed) {
                let now = set.corners_of(sub.area);
                for (a, b) in now.iter().zip(corners) {
                    assert!(
                        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6,
                        "angle {angle}"
                    );
                }
            }
            assert!(set.main.width > 40.0);
        }
    }

    #[test]
    fn sub_crop_outside_main_blocks_capture() {
        let mut set = strip();
        assert_eq!(set.capture_blocker(FILM), None);
        // Shrinking from the bottom leaves sub-crop 3 hanging out.
        set.resize_main(Handle::S, 0.0, -80.0, FILM);
        assert_eq!(set.outside(), vec![set.subs[2].id]);
        let blocker = set.capture_blocker(FILM).unwrap();
        assert!(blocker.contains("Sub-crop 3"), "{blocker}");
        set.remove_sub(set.subs[2].id);
        assert_eq!(set.capture_blocker(FILM), None);
    }

    #[test]
    fn sub_crop_rotated_main_must_fit_the_source() {
        let mut set = CropSet::new(area(0.0, 0.0, 200.0, 100.0));
        set.rotate_to(30.0, FILM);
        assert!(set.capture_blocker(FILM).unwrap().contains("rotated"));
        // A smaller crop is shifted back onto the source instead.
        let mut small = CropSet::new(area(0.0, 0.0, 30.0, 30.0));
        small.rotate_to(45.0, FILM);
        assert!(small.fits(FILM));
    }

    #[test]
    fn sub_crop_numbering_selection_and_picking() {
        let mut set = strip();
        let ids: Vec<u64> = set.subs.iter().map(|s| s.id).collect();
        assert_eq!(set.number(ids[2]), Some(3));
        set.remove_sub(ids[1]);
        assert_eq!(set.number(ids[2]), Some(2), "renumbered in creation order");
        let (x, y) = set.to_source(20.0, 70.0);
        assert_eq!(set.pick(x, y), Some(Selected::Sub(ids[2])));
        let (x, y) = set.to_source(20.0, 120.0);
        assert_eq!(set.pick(x, y), Some(Selected::Main));
        assert_eq!(set.pick(150.0, 250.0), None);
        // Overlap: the newest wins.
        let top = set.add_sub(area(0.0, 0.0, 40.0, 40.0));
        let (x, y) = set.to_source(10.0, 10.0);
        assert_eq!(set.pick(x, y), Some(Selected::Sub(top)));
    }

    #[test]
    fn sub_crop_edits_clamp_inside_the_main_crop() {
        let mut set = strip();
        let id = set.subs[0].id;
        set.move_sub(id, 100.0, 0.0);
        assert!((set.sub(id).unwrap().area.x - 4.0).abs() < 1e-9);
        set.resize_sub(id, Handle::S, 0.0, 500.0);
        assert!((set.sub(id).unwrap().area.height - 148.0).abs() < 1e-9);
        set.selected = Selected::Sub(id);
        set.nudge(-1, 0, true, FILM);
        assert!((set.sub(id).unwrap().area.x - 3.0).abs() < 1e-9);
        set.set_field(Field::Width, 1000.0, FILM);
        assert!((set.sub(id).unwrap().area.width - 37.0).abs() < 1e-9);
    }

    #[test]
    fn typed_fields_shrink_main_crop_to_source_when_straight_or_rotated() {
        // Straight full-bed crop: typing X shrinks width so the right edge stays at the bed edge.
        let mut full = CropSet::new(FILM);
        full.set_field(Field::X, 50.0, FILM);
        assert!((full.main.x - 50.0).abs() < 1e-6);
        assert!((full.main.width - 150.0).abs() < 1e-6);
        full.set_field(Field::Y, 60.0, FILM);
        assert!((full.main.y - 60.0).abs() < 1e-6);
        assert!((full.main.height - (FILM.height - 60.0)).abs() < 1e-6);

        // Rotated crop: typing X, Y, Width, or Height shrinks to fit instead of ignoring input.
        let mut rotated = CropSet::new(area(20.0, 30.0, 140.0, 100.0));
        rotated.rotate_to(5.0, FILM);
        assert!(rotated.fits(FILM));

        rotated.set_field(Field::X, 80.0, FILM);
        assert!((rotated.main.x - 80.0).abs() < 1e-6);
        assert!(rotated.main.width < 140.0);
        assert!(rotated.fits(FILM));
        let b = rotated.bounds();
        assert!((b.x + b.width - FILM.width).abs() < 1e-4);

        rotated.set_field(Field::Y, 180.0, FILM);
        assert!((rotated.main.y - 180.0).abs() < 1e-6);
        assert!(rotated.main.height < 100.0);
        assert!(rotated.fits(FILM));
        let b = rotated.bounds();
        assert!((b.y + b.height - FILM.height).abs() < 1e-4);

        let before_w = rotated.main.width;
        rotated.set_field(Field::Width, 500.0, FILM);
        assert!(rotated.fits(FILM));
        assert!(rotated.main.width >= before_w - 1e-6);

        let mut wide = CropSet::new(area(20.0, 30.0, 40.0, 40.0));
        wide.rotate_to(10.0, FILM);
        wide.set_field(Field::Width, 500.0, FILM);
        assert!(wide.fits(FILM));
        assert!(wide.main.width > 100.0);
        wide.set_field(Field::Height, 500.0, FILM);
        assert!(wide.fits(FILM));
        assert!(wide.main.height > 100.0);
    }

    #[test]
    fn sub_crop_outputs_and_transparency_detection() {
        let set = CropSet::new(area(0.0, 0.0, 30.0, 40.0));
        assert_eq!(set.outputs(), vec![area(0.0, 0.0, 30.0, 40.0)]);
        assert!(!set.needs_extraction());
        assert_eq!(strip().outputs().len(), 3);
        assert!(is_transparency(Some("Transparency Adapter")));
        assert!(!is_transparency(Some("Flatbed")) && !is_transparency(None));
    }
}
