//! Display copies of scans: 8-bit RGB, downsampled to fit the renderer,
//! with the item's colour adjustments applied through the same pipeline as
//! export. Original samples are never modified.

use eframe::egui::ColorImage;

use crate::color::{Adjustments, Pipeline};
use crate::scanner::{Samples, ScanImage};

/// Largest texture side used for a display image.
pub const DISPLAY_MAX_SIDE: usize = 4096;
/// Session thumbnail size.
pub const THUMBNAIL_MAX_SIDE: usize = 96;

/// An 8-bit RGB copy whose longest side is at most `max_side`, sampled with
/// an integer step so pixels stay square.
pub fn color_image(image: &ScanImage, max_side: usize) -> ColorImage {
    adjusted_image(image, max_side, &Adjustments::default())
}

/// Like `color_image`, with `adjust` applied.
pub fn adjusted_image(image: &ScanImage, max_side: usize, adjust: &Adjustments) -> ColorImage {
    let pipeline: Option<Pipeline> =
        (!adjust.is_identity()).then(|| adjust.pipeline_for(image.channels));
    let (width, height) = (image.width as usize, image.height as usize);
    let longest = width.max(height).max(1);
    let step = longest.div_ceil(max_side.max(1)).max(1);
    let (out_w, out_h) = (width.div_ceil(step).max(1), height.div_ceil(step).max(1));
    let channels = usize::from(image.channels);
    let mut rgb = Vec::with_capacity(out_w * out_h * 3);
    for oy in 0..out_h {
        let y = (oy * step).min(height.saturating_sub(1));
        for ox in 0..out_w {
            let x = (ox * step).min(width.saturating_sub(1));
            let base = (y * width + x) * channels;
            let wide = |c: usize| -> u16 {
                match &image.samples {
                    Samples::Eight(data) => {
                        u16::from(data.get(base + c).copied().unwrap_or(0)) * 257
                    }
                    Samples::Sixteen(data) => data.get(base + c).copied().unwrap_or(0),
                }
            };
            let sample = |c: usize| -> u8 { (wide(c) >> 8) as u8 };
            if let Some(pipeline) = &pipeline {
                let input = [
                    wide(0),
                    wide(channels.min(2) - 1),
                    wide(channels.min(3) - 1),
                ];
                let mut out = [0f32; 3];
                pipeline.pixel(&input[..channels.min(3)], &mut out[..channels.min(3)]);
                let byte = |v: f32| (v * 255.0).round() as u8;
                if channels == 1 {
                    let v = byte(out[0]);
                    rgb.extend_from_slice(&[v, v, v]);
                } else {
                    rgb.extend_from_slice(&[byte(out[0]), byte(out[1]), byte(out[2])]);
                }
            } else if channels == 1 {
                let v = sample(0);
                rgb.extend_from_slice(&[v, v, v]);
            } else {
                rgb.extend_from_slice(&[sample(0), sample(1), sample(2)]);
            }
        }
    }
    ColorImage::from_rgb([out_w, out_h], &rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_display_copy_is_bounded_and_8_bit() {
        let image = ScanImage {
            width: 1000,
            height: 10,
            channels: 1,
            samples: Samples::Sixteen((0..10_000).map(|i| (i % 1000) as u16 * 65).collect()),
            dpi: 300.0,
            area: None,
            source: None,
        };
        let display = color_image(&image, 256);
        assert_eq!(display.size, [250, 3]);
        let first = display.pixels[1];
        let expected = ((4 * 65) >> 8) as u8;
        assert_eq!([first.r(), first.g(), first.b()], [expected; 3]);
    }
}
