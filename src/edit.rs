//! Non-destructive edits for captured items: quarter-turn rotation, flips,
//! and a crop inside the item's frame. No UI context is needed, so every
//! rule here is unit-tested.

use crate::crop_set::CropSet;
use crate::extract;
use crate::scanner::{Area, Samples, ScanImage};

/// A rectangle in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    /// The whole of a `width` × `height` image.
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    /// The rectangle between two corners, in any order.
    fn spanning(a: (u32, u32), b: (u32, u32)) -> Self {
        Self {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            width: a.0.abs_diff(b.0),
            height: a.1.abs_diff(b.1),
        }
    }

    /// Moves and shrinks the rectangle into a `width` × `height` image,
    /// keeping at least one pixel.
    pub fn clamp_to(self, width: u32, height: u32) -> Self {
        let w = self.width.clamp(1, width.max(1));
        let h = self.height.clamp(1, height.max(1));
        Self {
            x: self.x.min(width.saturating_sub(w)),
            y: self.y.min(height.saturating_sub(h)),
            width: w,
            height: h,
        }
    }
}

/// One of the eight orientations a quarter-turn and a mirror can reach.
/// The image is mirrored left to right first, then turned clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Orientation {
    /// Clockwise quarter turns, `0..4`.
    pub turns: u8,
    pub mirrored: bool,
}

impl Orientation {
    pub fn is_identity(self) -> bool {
        self == Self::default()
    }

    /// The orientation after turning the displayed image a quarter turn.
    pub fn rotated(self, clockwise: bool) -> Self {
        let step = if clockwise { 1 } else { 3 };
        Self {
            turns: (self.turns + step) % 4,
            ..self
        }
    }

    /// The orientation after mirroring the displayed image left to right.
    pub fn flipped_horizontally(self) -> Self {
        // A mirror turns a rotation into its inverse: m·r(t) = r(-t)·m.
        Self {
            turns: (4 - self.turns) % 4,
            mirrored: !self.mirrored,
        }
    }

    /// The orientation after mirroring the displayed image top to bottom.
    pub fn flipped_vertically(self) -> Self {
        // A vertical flip is a horizontal one followed by a half turn.
        let flipped = self.flipped_horizontally();
        Self {
            turns: (flipped.turns + 2) % 4,
            ..flipped
        }
    }

    /// The orientation that undoes this one.
    pub fn inverse(self) -> Self {
        if self.mirrored {
            // Every mirrored orientation is a reflection, its own inverse.
            self
        } else {
            Self {
                turns: (4 - self.turns) % 4,
                mirrored: false,
            }
        }
    }

    /// The size of a `width` × `height` image after this orientation.
    pub fn size(self, width: u32, height: u32) -> (u32, u32) {
        if self.turns % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// Where a corner point (pixel edges, not centres) of a `width` ×
    /// `height` image lands after this orientation.
    fn map_corner(self, (mut x, mut y): (u32, u32), width: u32, height: u32) -> (u32, u32) {
        let (mut w, mut h) = (width, height);
        if self.mirrored {
            x = w - x;
        }
        for _ in 0..self.turns {
            // Clockwise: the left edge becomes the top edge.
            (x, y) = (h - y, x);
            (w, h) = (h, w);
        }
        (x, y)
    }

    /// A rectangle of a `width` × `height` image, after this orientation.
    pub fn map_rect(self, rect: PixelRect, width: u32, height: u32) -> PixelRect {
        let a = self.map_corner((rect.x, rect.y), width, height);
        let b = self.map_corner((rect.x + rect.width, rect.y + rect.height), width, height);
        PixelRect::spanning(a, b)
    }

    /// A rectangle of the oriented image, back in the unoriented `width` ×
    /// `height` image.
    pub fn unmap_rect(self, rect: PixelRect, width: u32, height: u32) -> PixelRect {
        let (w, h) = self.size(width, height);
        self.inverse().map_rect(rect, w, h)
    }
}

/// Edits applied to a captured item, in this order: crop, then orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edits {
    /// In the item's frame pixels, before `angle` turns it about its centre.
    pub crop: PixelRect,
    /// Degrees, clockwise in the frame.
    pub angle: f64,
    pub orientation: Orientation,
}

/// Degrees below which a crop counts as straight.
const STRAIGHT: f64 = 1e-6;

/// The crop rectangle in a `width` × `height` frame, turned by `angle`
/// about its centre, in pixel units.
pub fn crop_geometry(rect: PixelRect, angle: f64) -> CropSet {
    let mut crops = CropSet::new(Area {
        x: f64::from(rect.x),
        y: f64::from(rect.y),
        width: f64::from(rect.width),
        height: f64::from(rect.height),
    });
    crops.angle = angle;
    crops
}

/// Whether the turned crop stays on a `width` × `height` frame, within a
/// pixel of rounding.
pub fn crop_fits(rect: PixelRect, angle: f64, width: u32, height: u32) -> bool {
    let (w, h) = (f64::from(width), f64::from(height));
    crop_geometry(rect, angle)
        .corners()
        .iter()
        .all(|&(x, y)| x >= -1.0 && y >= -1.0 && x <= w + 1.0 && y <= h + 1.0)
}

/// The pixels of `rect` turned by `angle`, resampled upright. A straight
/// crop copies whole pixels.
pub fn crop_rotated(image: &ScanImage, rect: PixelRect, angle: f64) -> ScanImage {
    if angle.abs() < STRAIGHT || image.dpi <= 0.0 {
        return crop(image, rect);
    }
    // `extract` works in mm at the image's dpi.
    let mm = 25.4 / image.dpi;
    let acquired = Area {
        x: 0.0,
        y: 0.0,
        width: f64::from(image.width) * mm,
        height: f64::from(image.height) * mm,
    };
    let mut crops = CropSet::new(Area {
        x: f64::from(rect.x) * mm,
        y: f64::from(rect.y) * mm,
        width: f64::from(rect.width) * mm,
        height: f64::from(rect.height) * mm,
    });
    crops.angle = angle;
    match extract::extract_in(image, acquired, &crops) {
        Ok(mut images) if images.len() == 1 => {
            let mut out = images.remove(0);
            out.area = None;
            out
        }
        // Off the frame: keep the straight crop rather than nothing.
        _ => crop(image, rect),
    }
}

fn map_samples<T: Copy>(data: &[T], channels: usize, f: impl Fn(&mut Vec<T>, &[T])) -> Vec<T> {
    let mut out = Vec::with_capacity(data.len());
    f(&mut out, data);
    debug_assert_eq!(out.len() % channels.max(1), 0);
    out
}

/// The pixels of `rect`, which must lie inside `image`.
pub fn crop(image: &ScanImage, rect: PixelRect) -> ScanImage {
    let rect = rect.clamp_to(image.width, image.height);
    let ch = usize::from(image.channels);
    let (width, x, y, w, h) = (
        image.width as usize,
        rect.x as usize,
        rect.y as usize,
        rect.width as usize,
        rect.height as usize,
    );
    fn rows<T: Copy>(
        data: &[T],
        (width, ch, x, y, w, h): (usize, usize, usize, usize, usize, usize),
    ) -> Vec<T> {
        map_samples(data, ch, |out, data| {
            for row in y..y + h {
                let start = (row * width + x) * ch;
                out.extend_from_slice(&data[start..start + w * ch]);
            }
        })
    }
    let geometry = (width, ch, x, y, w, h);
    let samples = match &image.samples {
        Samples::Eight(data) => Samples::Eight(rows(data, geometry)),
        Samples::Sixteen(data) => Samples::Sixteen(rows(data, geometry)),
    };
    let unchanged = rect == PixelRect::full(image.width, image.height);
    ScanImage {
        width: rect.width,
        height: rect.height,
        channels: image.channels,
        samples,
        dpi: image.dpi,
        area: if unchanged { image.area } else { None },
        source: image.source.clone(),
    }
}

/// `image` turned and mirrored by `orientation`.
pub fn orient(image: &ScanImage, orientation: Orientation) -> ScanImage {
    if orientation.is_identity() {
        return image.clone();
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let (ow, oh) = orientation.size(image.width, image.height);
    let inverse = orientation.inverse();
    let ch = usize::from(image.channels);
    // For each output pixel, the source pixel whose centre lands on it.
    let source_of = |ox: usize, oy: usize| {
        // Map the output pixel's unit square back and take its top-left.
        let rect = inverse.map_rect(
            PixelRect {
                x: ox as u32,
                y: oy as u32,
                width: 1,
                height: 1,
            },
            ow,
            oh,
        );
        (rect.y as usize * w + rect.x as usize) * ch
    };
    fn gather<T: Copy>(
        data: &[T],
        ch: usize,
        (ow, oh): (usize, usize),
        source_of: &dyn Fn(usize, usize) -> usize,
    ) -> Vec<T> {
        map_samples(data, ch, |out, data| {
            for oy in 0..oh {
                for ox in 0..ow {
                    let at = source_of(ox, oy);
                    out.extend_from_slice(&data[at..at + ch]);
                }
            }
        })
    }
    let size = (ow as usize, oh as usize);
    debug_assert_eq!(w * h, size.0 * size.1);
    let samples = match &image.samples {
        Samples::Eight(data) => Samples::Eight(gather(data, ch, size, &source_of)),
        Samples::Sixteen(data) => Samples::Sixteen(gather(data, ch, size, &source_of)),
    };
    ScanImage {
        width: ow,
        height: oh,
        channels: image.channels,
        samples,
        dpi: image.dpi,
        area: None,
        source: image.source.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3 × 2 gray image whose samples are 1..=6, row by row.
    fn image() -> ScanImage {
        ScanImage {
            width: 3,
            height: 2,
            channels: 1,
            samples: Samples::Eight(vec![1, 2, 3, 4, 5, 6]),
            dpi: 300.0,
            area: None,
            source: None,
        }
    }

    fn pixels(image: &ScanImage) -> Vec<u8> {
        match &image.samples {
            Samples::Eight(data) => data.clone(),
            Samples::Sixteen(_) => unreachable!(),
        }
    }

    const ALL: [Orientation; 8] = {
        let mut all = [Orientation {
            turns: 0,
            mirrored: false,
        }; 8];
        let mut i = 0;
        while i < 8 {
            all[i] = Orientation {
                turns: (i % 4) as u8,
                mirrored: i >= 4,
            };
            i += 1;
        }
        all
    };

    #[test]
    fn rotate_right_turns_the_image_clockwise() {
        let o = Orientation::default().rotated(true);
        let out = orient(&image(), o);
        assert_eq!((out.width, out.height), (2, 3));
        // 1 2 3      4 1
        // 4 5 6  ->  5 2
        //            6 3
        assert_eq!(pixels(&out), vec![4, 1, 5, 2, 6, 3]);
    }

    #[test]
    fn rotate_left_turns_the_image_counter_clockwise() {
        let out = orient(&image(), Orientation::default().rotated(false));
        assert_eq!((out.width, out.height), (2, 3));
        assert_eq!(pixels(&out), vec![3, 6, 2, 5, 1, 4]);
    }

    #[test]
    fn flips_mirror_the_displayed_image() {
        let h = orient(&image(), Orientation::default().flipped_horizontally());
        assert_eq!(pixels(&h), vec![3, 2, 1, 6, 5, 4]);
        let v = orient(&image(), Orientation::default().flipped_vertically());
        assert_eq!(pixels(&v), vec![4, 5, 6, 1, 2, 3]);
    }

    #[test]
    fn edits_compose_on_what_is_displayed() {
        // Turn right, then flip the turned image left to right.
        let o = Orientation::default().rotated(true).flipped_horizontally();
        let turned = orient(&image(), Orientation::default().rotated(true));
        let expected = orient(&turned, Orientation::default().flipped_horizontally());
        assert_eq!(pixels(&orient(&image(), o)), pixels(&expected));
        // Four turns and two flips are no change.
        let mut o = Orientation::default();
        for _ in 0..4 {
            o = o.rotated(true);
        }
        assert!(o.is_identity());
        assert!(o.flipped_vertically().flipped_vertically().is_identity());
        assert!(o.rotated(true).rotated(false).is_identity());
    }

    #[test]
    fn inverse_undoes_every_orientation() {
        for o in ALL {
            let there = orient(&image(), o);
            let back = orient(&there, o.inverse());
            assert_eq!(pixels(&back), pixels(&image()), "{o:?}");
        }
    }

    #[test]
    fn rects_map_with_the_pixels_and_back() {
        let rect = PixelRect {
            x: 1,
            y: 0,
            width: 2,
            height: 1,
        };
        for o in ALL {
            let mapped = o.map_rect(rect, 3, 2);
            // The mapped rect holds the same samples as the oriented crop.
            let oriented_crop = orient(&crop(&image(), rect), o);
            let crop_of_oriented = crop(&orient(&image(), o), mapped);
            assert_eq!(pixels(&oriented_crop), pixels(&crop_of_oriented), "{o:?}");
            assert_eq!(o.unmap_rect(mapped, 3, 2), rect, "{o:?}");
        }
    }

    #[test]
    fn rotated_crop_resamples_and_straight_crop_copies() {
        // A 40 × 40 image whose value is the column, so a half turn reverses it.
        let data: Vec<u8> = (0..40 * 40).map(|i| (i % 40) as u8).collect();
        let image = ScanImage {
            width: 40,
            height: 40,
            channels: 1,
            samples: Samples::Eight(data),
            dpi: 254.0,
            area: None,
            source: None,
        };
        let rect = PixelRect {
            x: 10,
            y: 10,
            width: 20,
            height: 10,
        };
        assert_eq!(
            pixels(&crop_rotated(&image, rect, 0.0)),
            pixels(&crop(&image, rect))
        );
        let turned = crop_rotated(&image, rect, 180.0);
        assert_eq!((turned.width, turned.height), (20, 10));
        let row: Vec<u8> = pixels(&turned)[..20].to_vec();
        assert!(row[0] > row[19], "a half turn reads right to left: {row:?}");
        assert!((i32::from(row[0]) - 29).abs() <= 1 && (i32::from(row[19]) - 10).abs() <= 1);

        assert!(crop_fits(rect, 30.0, 40, 40));
        let whole = PixelRect::full(40, 40);
        assert!(crop_fits(whole, 0.0, 40, 40));
        assert!(
            !crop_fits(whole, 30.0, 40, 40),
            "turned corners leave the frame"
        );
    }

    #[test]
    fn crop_copies_whole_pixels_and_clamps() {
        let out = crop(
            &image(),
            PixelRect {
                x: 1,
                y: 1,
                width: 2,
                height: 1,
            },
        );
        assert_eq!((out.width, out.height), (2, 1));
        assert_eq!(pixels(&out), vec![5, 6]);
        let clamped = PixelRect {
            x: 9,
            y: 9,
            width: 0,
            height: 5,
        }
        .clamp_to(3, 2);
        assert_eq!(
            clamped,
            PixelRect {
                x: 2,
                y: 0,
                width: 1,
                height: 2
            }
        );
    }
}
