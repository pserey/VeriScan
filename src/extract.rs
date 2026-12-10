//! Turns one acquisition of the main crop's bounds into the images its
//! sub-crops define.

use std::fmt;

use crate::crop_set::CropSet;
use crate::scanner::{Area, Samples, ScanImage};

const MM_PER_INCH: f64 = 25.4;
/// Rounding slack, in raster pixels, when checking coverage.
const COVERAGE_SLACK: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractError(pub String);

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ExtractError {}

trait Sample: Copy {
    fn to_f32(self) -> f32;
    fn from_f32(value: f32) -> Self;
}

impl Sample for u8 {
    fn to_f32(self) -> f32 {
        f32::from(self)
    }
    fn from_f32(value: f32) -> Self {
        value.round().clamp(0.0, 255.0) as u8
    }
}

impl Sample for u16 {
    fn to_f32(self) -> f32 {
        f32::from(self)
    }
    fn from_f32(value: f32) -> Self {
        value.round().clamp(0.0, 65535.0) as u16
    }
}

struct Raster<'a, T> {
    data: &'a [T],
    width: usize,
    height: usize,
    channels: usize,
}

/// Extracts every output of `crops` from `raster`, in creation order. Fails
/// as a whole if any output is not covered by the acquired area.
pub fn extract(raster: &ScanImage, crops: &CropSet) -> Result<Vec<ScanImage>, ExtractError> {
    let acquired = raster
        .area
        .ok_or_else(|| ExtractError("the scanner did not report the acquired area".into()))?;
    extract_in(raster, acquired, crops)
}

/// Like [`extract`], with the raster placed at `acquired` (mm) instead of
/// the area the scanner reported.
pub fn extract_in(
    raster: &ScanImage,
    acquired: Area,
    crops: &CropSet,
) -> Result<Vec<ScanImage>, ExtractError> {
    if raster.dpi <= 0.0 {
        return Err(ExtractError("the acquisition has no resolution".into()));
    }
    crops
        .outputs()
        .into_iter()
        .enumerate()
        .map(|(index, local)| {
            let (width, height, samples) = match &raster.samples {
                Samples::Eight(data) => {
                    let (w, h, out) = extract_one(
                        &view(raster, data),
                        raster.dpi,
                        acquired,
                        crops,
                        local,
                        index,
                    )?;
                    (w, h, Samples::Eight(out))
                }
                Samples::Sixteen(data) => {
                    let (w, h, out) = extract_one(
                        &view(raster, data),
                        raster.dpi,
                        acquired,
                        crops,
                        local,
                        index,
                    )?;
                    (w, h, Samples::Sixteen(out))
                }
            };
            Ok(ScanImage {
                width: width as u32,
                height: height as u32,
                channels: raster.channels,
                samples,
                dpi: raster.dpi,
                area: Some(source_bounds(crops, local)),
                source: raster.source.clone(),
            })
        })
        .collect()
}

fn view<'a, T>(raster: &ScanImage, data: &'a [T]) -> Raster<'a, T> {
    Raster {
        data,
        width: raster.width as usize,
        height: raster.height as usize,
        channels: usize::from(raster.channels),
    }
}

fn source_bounds(crops: &CropSet, local: Area) -> Area {
    let corners = crops.corners_of(local);
    let x0 = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let x1 = corners
        .iter()
        .map(|c| c.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let y0 = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let y1 = corners
        .iter()
        .map(|c| c.1)
        .fold(f64::NEG_INFINITY, f64::max);
    Area {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

fn not_covered(index: usize, crops: &CropSet) -> ExtractError {
    let what = if crops.subs.is_empty() {
        "the main crop".to_owned()
    } else {
        format!("sub-crop {}", index + 1)
    };
    ExtractError(format!("the acquired area does not cover {what}"))
}

fn extract_one<T: Sample>(
    raster: &Raster<'_, T>,
    dpi: f64,
    acquired: Area,
    crops: &CropSet,
    local: Area,
    index: usize,
) -> Result<(usize, usize, Vec<T>), ExtractError> {
    let px_per_mm = dpi / MM_PER_INCH;
    let out_w = ((local.width * px_per_mm).round() as usize).max(1);
    let out_h = ((local.height * px_per_mm).round() as usize).max(1);
    let ch = raster.channels;
    // Raster pixel coordinates (pixel centres at +0.5) of a source point.
    let to_raster =
        |(x, y): (f64, f64)| ((x - acquired.x) * px_per_mm, (y - acquired.y) * px_per_mm);
    let inside = |(px, py): (f64, f64)| {
        px >= -COVERAGE_SLACK
            && py >= -COVERAGE_SLACK
            && px <= raster.width as f64 + COVERAGE_SLACK
            && py <= raster.height as f64 + COVERAGE_SLACK
    };
    let corners = crops.corners_of(local).map(to_raster);
    if !corners.iter().all(|c| inside(*c)) {
        let corners = corners.map(|(x, y)| format!("({x:.2}, {y:.2})"));
        log::warn!(
            "output {index} not covered: corners {} px (TL, TR, BR, BL) vs raster {} x {} px \
             (slack {COVERAGE_SLACK} px); acquired {acquired} at {dpi} dpi, angle {}°, local {local}",
            corners.join(" "),
            raster.width,
            raster.height,
            crops.angle,
        );
        return Err(not_covered(index, crops));
    }
    let mut out = Vec::with_capacity(out_w * out_h * ch);

    if !crops.is_rotated() {
        // Exact copy: whole raster pixels, no resampling.
        let (px, py) = to_raster(crops.to_source(local.x, local.y));
        let w = out_w.min(raster.width);
        let h = out_h.min(raster.height);
        let x0 = (px.round().max(0.0) as usize).min(raster.width - w);
        let y0 = (py.round().max(0.0) as usize).min(raster.height - h);
        for y in y0..y0 + h {
            let row = (y * raster.width + x0) * ch;
            out.extend_from_slice(&raster.data[row..row + w * ch]);
        }
        return Ok((w, h, out));
    }

    // Rotated: bilinear sampling. One output pixel steps one raster pixel
    // along the rotated axes.
    let (sin, cos) = crops.angle.to_radians().sin_cos();
    let step_mm = 1.0 / px_per_mm;
    let (ox, oy) = to_raster(crops.to_source(local.x + step_mm / 2.0, local.y + step_mm / 2.0));
    let max_x = raster.width as f64 - 1.0;
    let max_y = raster.height as f64 - 1.0;
    for j in 0..out_h {
        let (rx, ry) = (ox - j as f64 * sin, oy + j as f64 * cos);
        for i in 0..out_w {
            // Pixel-centre coordinates to sample-index space.
            let fx = (rx + i as f64 * cos - 0.5).clamp(0.0, max_x);
            let fy = (ry + i as f64 * sin - 0.5).clamp(0.0, max_y);
            let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
            let (x1, y1) = (
                (x0 + 1).min(raster.width - 1),
                (y0 + 1).min(raster.height - 1),
            );
            let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
            for c in 0..ch {
                let at = |x: usize, y: usize| raster.data[(y * raster.width + x) * ch + c].to_f32();
                let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                out.push(T::from_f32(top * (1.0 - ty) + bottom * ty));
            }
        }
    }
    Ok((out_w, out_h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DPI: f64 = 254.0; // 10 px per mm

    fn area(x: f64, y: f64, width: f64, height: f64) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    /// A 16-bit RGB raster of `crops.bounds()` where each sample encodes its
    /// position: `x * 100 + y` with a per-channel offset.
    fn raster(crops: &CropSet) -> ScanImage {
        let acquired = crops.bounds();
        let (w, h) = (
            (acquired.width * 10.0).round() as usize,
            (acquired.height * 10.0).round() as usize,
        );
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    data.push((x * 100 + y + c * 7) as u16);
                }
            }
        }
        ScanImage {
            width: w as u32,
            height: h as u32,
            channels: 3,
            samples: Samples::Sixteen(data),
            dpi: DPI,
            area: Some(acquired),
            source: Some("Transparency Adapter".into()),
        }
    }

    fn sample(image: &ScanImage, x: usize, y: usize, c: usize) -> u16 {
        let Samples::Sixteen(data) = &image.samples else {
            panic!("16-bit")
        };
        data[(y * image.width as usize + x) * usize::from(image.channels) + c]
    }

    #[test]
    fn sub_crop_extract_exact_copies_in_creation_order() {
        let mut crops = CropSet::new(area(10.0, 20.0, 30.0, 60.0));
        // Different sizes, a gap, and an overlap; created out of position order.
        crops.add_sub(area(2.0, 30.0, 20.0, 10.0));
        crops.add_sub(area(1.0, 1.0, 25.0, 20.0));
        crops.add_sub(area(5.0, 15.0, 10.0, 10.0));
        let raw = raster(&crops);
        let images = extract(&raw, &crops).unwrap();
        assert_eq!(images.len(), 3);
        let sizes: Vec<_> = images.iter().map(|i| (i.width, i.height)).collect();
        assert_eq!(sizes, [(200, 100), (250, 200), (100, 100)]);
        // Creation order: the first image starts at local (2, 30) mm.
        assert_eq!(sample(&images[0], 0, 0, 0), 20 * 100 + 300);
        assert_eq!(sample(&images[1], 3, 4, 2), (10 + 3) * 100 + 10 + 4 + 14);
        for image in &images {
            assert_eq!(image.bits_per_channel(), 16);
            assert_eq!(image.channels, 3);
        }
    }

    #[test]
    fn sub_crop_extract_zero_sub_crops_is_the_whole_main_crop() {
        let crops = CropSet::new(area(10.0, 20.0, 30.0, 60.0));
        let raw = raster(&crops);
        let images = extract(&raw, &crops).unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!((images[0].width, images[0].height), (raw.width, raw.height));
        assert_eq!(images[0].samples, raw.samples);
    }

    #[test]
    fn sub_crop_extract_straightens_a_rotated_main_crop() {
        let mut crops = CropSet::new(area(40.0, 40.0, 30.0, 50.0));
        crops.add_sub(area(5.0, 5.0, 10.0, 20.0));
        crops.rotate_to(12.0, area(0.0, 0.0, 200.0, 200.0));
        let raw = raster(&crops);
        let images = extract(&raw, &crops).unwrap();
        let image = &images[0];
        assert_eq!((image.width, image.height), (100, 200));
        // Samples are linear in position, so bilinear sampling is exact up to
        // rounding: compare against the transform at a few pixel centres.
        let acquired = raw.area.unwrap();
        for (i, j) in [(0, 0), (50, 100), (99, 199)] {
            let (u, v) = (5.0 + (i as f64 + 0.5) / 10.0, 5.0 + (j as f64 + 0.5) / 10.0);
            let (x, y) = crops.to_source(u, v);
            let (px, py) = ((x - acquired.x) * 10.0 - 0.5, (y - acquired.y) * 10.0 - 0.5);
            let expected = px * 100.0 + py;
            let got = f64::from(sample(image, i, j, 0));
            assert!(
                (got - expected).abs() <= 1.0,
                "({i}, {j}): {got} vs {expected}"
            );
        }
    }

    #[test]
    fn sub_crop_extract_fails_whole_batch_when_not_covered() {
        let mut crops = CropSet::new(area(10.0, 20.0, 30.0, 60.0));
        crops.add_sub(area(1.0, 1.0, 10.0, 10.0));
        crops.add_sub(area(1.0, 40.0, 10.0, 10.0));
        let mut raw = raster(&crops);
        // The scanner accepted a shorter area than requested.
        let mut short = raw.area.unwrap();
        short.height = 30.0;
        raw.area = Some(short);
        raw.height = 300;
        if let Samples::Sixteen(data) = &mut raw.samples {
            data.truncate(300 * raw.width as usize * 3);
        }
        let error = extract(&raw, &crops).unwrap_err();
        assert!(error.0.contains("sub-crop 2"), "{error}");
    }

    #[test]
    fn sub_crop_extract_keeps_8_bit_gray() {
        let crops = {
            let mut c = CropSet::new(area(0.0, 0.0, 4.0, 4.0));
            c.add_sub(area(1.0, 1.0, 2.0, 2.0));
            c
        };
        let raw = ScanImage {
            width: 40,
            height: 40,
            channels: 1,
            samples: Samples::Eight((0..1600).map(|i| (i % 251) as u8).collect()),
            dpi: DPI,
            area: Some(area(0.0, 0.0, 4.0, 4.0)),
            source: None,
        };
        let images = extract(&raw, &crops).unwrap();
        assert_eq!(
            (images[0].width, images[0].height, images[0].channels),
            (20, 20, 1)
        );
        let Samples::Eight(data) = &images[0].samples else {
            panic!("8-bit")
        };
        assert_eq!(data[0], ((10 * 40 + 10) % 251) as u8);
    }
}
