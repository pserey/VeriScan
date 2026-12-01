//! Non-destructive colour adjustments. One `Pipeline` serves both the live
//! display copy and export, so what the user sees is what gets written.

use crate::scanner::{Samples, ScanImage};

/// One adjustable setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Black,
    White,
    Brightness,
    Gamma,
    Red,
    Green,
    Blue,
    Saturation,
}

impl Setting {
    pub const ALL: [Setting; 8] = [
        Setting::Black,
        Setting::White,
        Setting::Brightness,
        Setting::Gamma,
        Setting::Red,
        Setting::Green,
        Setting::Blue,
        Setting::Saturation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Setting::Black => "Black point",
            Setting::White => "White point",
            Setting::Brightness => "Brightness",
            Setting::Gamma => "Gamma",
            Setting::Red => "Red",
            Setting::Green => "Green",
            Setting::Blue => "Blue",
            Setting::Saturation => "Saturation",
        }
    }

    pub fn range(self) -> (f64, f64) {
        match self {
            Setting::Black | Setting::White => (0.0, 255.0),
            Setting::Gamma => (0.1, 5.0),
            _ => (-100.0, 100.0),
        }
    }

    /// The neutral value, marked on the slider.
    pub fn neutral(self) -> f64 {
        match self {
            Setting::Black => 0.0,
            Setting::White => 255.0,
            Setting::Gamma => 1.0,
            _ => 0.0,
        }
    }

    pub fn decimals(self) -> usize {
        match self {
            Setting::Gamma => 2,
            Setting::Black | Setting::White => 1,
            _ => 0,
        }
    }

    /// Only meaningful for colour images.
    pub fn colour_only(self) -> bool {
        matches!(
            self,
            Setting::Red | Setting::Green | Setting::Blue | Setting::Saturation
        )
    }
}

/// The smallest allowed distance between the black and white points.
pub const MIN_LEVELS_GAP: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Adjustments {
    pub black: f64,
    pub white: f64,
    pub brightness: f64,
    pub gamma: f64,
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub saturation: f64,
}

impl Default for Adjustments {
    fn default() -> Self {
        Self {
            black: 0.0,
            white: 255.0,
            brightness: 0.0,
            gamma: 1.0,
            red: 0.0,
            green: 0.0,
            blue: 0.0,
            saturation: 0.0,
        }
    }
}

impl Adjustments {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    pub fn get(&self, setting: Setting) -> f64 {
        match setting {
            Setting::Black => self.black,
            Setting::White => self.white,
            Setting::Brightness => self.brightness,
            Setting::Gamma => self.gamma,
            Setting::Red => self.red,
            Setting::Green => self.green,
            Setting::Blue => self.blue,
            Setting::Saturation => self.saturation,
        }
    }

    fn slot(&mut self, setting: Setting) -> &mut f64 {
        match setting {
            Setting::Black => &mut self.black,
            Setting::White => &mut self.white,
            Setting::Brightness => &mut self.brightness,
            Setting::Gamma => &mut self.gamma,
            Setting::Red => &mut self.red,
            Setting::Green => &mut self.green,
            Setting::Blue => &mut self.blue,
            Setting::Saturation => &mut self.saturation,
        }
    }

    /// Commits one value: rejects it, leaving the settings unchanged, when it
    /// is out of range or breaks the black/white constraint.
    pub fn set(&mut self, setting: Setting, value: f64) -> Result<(), String> {
        let (min, max) = setting.range();
        if !value.is_finite() || value < min - 1e-9 || value > max + 1e-9 {
            return Err(format!(
                "{} must be between {min} and {max}.",
                setting.label()
            ));
        }
        let mut next = *self;
        *next.slot(setting) = value;
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Like `set`, but clamps into the allowed range first: for sliders and
    /// arrow keys, which cannot produce an invalid commit.
    pub fn set_clamped(&mut self, setting: Setting, value: f64) {
        let (min, max) = setting.range();
        let mut value = value.clamp(min, max);
        match setting {
            Setting::Black => value = value.min(self.white - MIN_LEVELS_GAP),
            Setting::White => value = value.max(self.black + MIN_LEVELS_GAP),
            _ => {}
        }
        *self.slot(setting) = value;
    }

    pub fn validate(&self) -> Result<(), String> {
        for setting in Setting::ALL {
            let (min, max) = setting.range();
            let v = self.get(setting);
            if !(min - 1e-9..=max + 1e-9).contains(&v) {
                return Err(format!("{} is out of range.", setting.label()));
            }
        }
        if self.white - self.black < MIN_LEVELS_GAP - 1e-9 {
            return Err("The white point must be above the black point.".into());
        }
        Ok(())
    }

    pub fn pipeline(&self) -> Pipeline {
        Pipeline::new(self)
    }

    /// The pipeline for an image with `channels` channels: grey images
    /// ignore balance and saturation.
    pub fn pipeline_for(&self, channels: u8) -> Pipeline {
        Pipeline::new(&effective(self, channels))
    }
}

/// Lookup tables over the full 16-bit input range for levels, balance,
/// brightness, and gamma, plus the saturation factor applied per pixel.
pub struct Pipeline {
    luts: [Vec<f32>; 3],
    saturation: f32,
    identity: bool,
}

impl Pipeline {
    pub fn new(adjust: &Adjustments) -> Self {
        let black = adjust.black / 255.0;
        let range = ((adjust.white - adjust.black) / 255.0).max(1e-6);
        let offset = adjust.brightness / 200.0;
        let exponent = 1.0 / adjust.gamma;
        let lut = |balance: f64| -> Vec<f32> {
            let gain = 1.0 + balance / 100.0;
            (0..=u16::MAX)
                .map(|i| {
                    let v = f64::from(i) / 65535.0;
                    let v = ((v - black) / range).clamp(0.0, 1.0);
                    let v = (v * gain + offset).clamp(0.0, 1.0);
                    v.powf(exponent) as f32
                })
                .collect()
        };
        Self {
            luts: [lut(adjust.red), lut(adjust.green), lut(adjust.blue)],
            saturation: (1.0 + adjust.saturation / 100.0) as f32,
            identity: adjust.is_identity(),
        }
    }

    /// Maps one pixel of 16-bit-scale samples to [0, 1]. Build grey
    /// pipelines with `Adjustments::pipeline_for` so balance is neutral.
    #[inline]
    pub fn pixel(&self, input: &[u16], out: &mut [f32]) {
        if input.len() == 1 {
            out[0] = self.luts[1][usize::from(input[0])];
            return;
        }
        let (r, g, b) = (
            self.luts[0][usize::from(input[0])],
            self.luts[1][usize::from(input[1])],
            self.luts[2][usize::from(input[2])],
        );
        if (self.saturation - 1.0).abs() < f32::EPSILON {
            out[..3].copy_from_slice(&[r, g, b]);
            return;
        }
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        for (o, c) in out.iter_mut().zip([r, g, b]) {
            *o = (luma + (c - luma) * self.saturation).clamp(0.0, 1.0);
        }
    }

    /// Applies the adjustments to a whole image at its own depth. 16-bit stays
    /// 16-bit; 8-bit is read at 16-bit scale and written back as 8-bit.
    pub fn apply(&self, image: &ScanImage) -> ScanImage {
        if self.identity {
            return image.clone();
        }
        let ch = usize::from(image.channels);
        let mut px = [0u16; 3];
        let mut out = [0f32; 3];
        let samples = match &image.samples {
            Samples::Sixteen(data) => {
                let mut result = Vec::with_capacity(data.len());
                for chunk in data.chunks_exact(ch) {
                    self.pixel(chunk, &mut out[..ch]);
                    result.extend(out[..ch].iter().map(|v| (v * 65535.0).round() as u16));
                }
                Samples::Sixteen(result)
            }
            Samples::Eight(data) => {
                let mut result = Vec::with_capacity(data.len());
                for chunk in data.chunks_exact(ch) {
                    for (p, v) in px.iter_mut().zip(chunk) {
                        *p = u16::from(*v) * 257;
                    }
                    self.pixel(&px[..ch], &mut out[..ch]);
                    result.extend(out[..ch].iter().map(|v| (v * 255.0).round() as u8));
                }
                Samples::Eight(result)
            }
        };
        ScanImage {
            samples,
            ..image.clone()
        }
    }
}

/// Grey images ignore balance and saturation: the controls are hidden, but
/// a profile or earlier edit could carry values over.
pub fn effective(adjust: &Adjustments, channels: u8) -> Adjustments {
    if channels == 1 {
        Adjustments {
            red: 0.0,
            green: 0.0,
            blue: 0.0,
            saturation: 0.0,
            ..*adjust
        }
    } else {
        *adjust
    }
}

/// Black and white points at the 0.1 % and 99.9 % levels of all samples in
/// `region` (pixel rectangle `x, y, w, h`, or the whole image). Other
/// settings are kept.
pub fn auto_levels(
    image: &ScanImage,
    region: Option<(u32, u32, u32, u32)>,
    current: &Adjustments,
) -> Adjustments {
    let (x0, y0, w, h) = region.unwrap_or((0, 0, image.width, image.height));
    let (x1, y1) = ((x0 + w).min(image.width), (y0 + h).min(image.height));
    let ch = usize::from(image.channels);
    let mut histogram = vec![0u64; 256];
    // Subsample large images: about a million pixels is plenty.
    let pixels = u64::from(x1.saturating_sub(x0)) * u64::from(y1.saturating_sub(y0));
    let step = ((pixels / 1_000_000) as f64).sqrt().ceil().max(1.0) as usize;
    for y in (y0 as usize..y1 as usize).step_by(step) {
        for x in (x0 as usize..x1 as usize).step_by(step) {
            let base = (y * image.width as usize + x) * ch;
            for c in 0..ch {
                let v = match &image.samples {
                    Samples::Eight(d) => d[base + c],
                    Samples::Sixteen(d) => (d[base + c] >> 8) as u8,
                };
                histogram[usize::from(v)] += 1;
            }
        }
    }
    let total: u64 = histogram.iter().sum();
    if total == 0 {
        return *current;
    }
    let level = |fraction: f64| -> f64 {
        let target = (total as f64 * fraction).ceil() as u64;
        let mut seen = 0;
        for (i, n) in histogram.iter().enumerate() {
            seen += n;
            if seen >= target.max(1) {
                return i as f64;
            }
        }
        255.0
    };
    let mut black = level(0.001);
    let mut white = level(0.999);
    if white - black < MIN_LEVELS_GAP {
        black = black.min(254.0);
        white = black + MIN_LEVELS_GAP;
    }
    Adjustments {
        black,
        white,
        ..*current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb16(pixels: &[[u16; 3]]) -> ScanImage {
        ScanImage {
            width: pixels.len() as u32,
            height: 1,
            channels: 3,
            samples: Samples::Sixteen(pixels.iter().flatten().copied().collect()),
            dpi: 300.0,
            area: None,
            source: None,
        }
    }

    #[test]
    fn color_identity_keeps_samples() {
        let image = rgb16(&[[0, 1, 65535], [12345, 54321, 7]]);
        let out = Adjustments::default().pipeline().apply(&image);
        assert_eq!(out.samples, image.samples);
    }

    #[test]
    fn color_levels_stretch_at_16_bit_precision() {
        let adjust = Adjustments {
            black: 64.0,
            white: 192.0,
            ..Default::default()
        };
        let image = rgb16(&[[64 * 257, 128 * 257, 192 * 257], [0, 65535, 100 * 257]]);
        let Samples::Sixteen(out) = adjust.pipeline().apply(&image).samples else {
            panic!("16-bit")
        };
        assert_eq!(out[0], 0);
        assert!((i32::from(out[1]) - 32768).abs() < 300, "{}", out[1]);
        assert_eq!(out[2], 65535);
        assert_eq!((out[3], out[4]), (0, 65535));
        // Many distinct output values: no 8-bit quantisation.
        let ramp = ScanImage {
            width: 4096,
            samples: Samples::Sixteen((0..4096u32).flat_map(|i| [(i * 16) as u16; 3]).collect()),
            ..rgb16(&[[0; 3]])
        };
        let Samples::Sixteen(out) = adjust.pipeline().apply(&ramp).samples else {
            panic!()
        };
        let mut distinct: Vec<u16> = out.iter().step_by(3).copied().collect();
        distinct.dedup();
        assert!(distinct.len() > 1000, "{}", distinct.len());
    }

    #[test]
    fn color_commit_validates_ranges_and_levels_order() {
        let mut adjust = Adjustments::default();
        assert!(adjust.set(Setting::Gamma, 0.05).is_err());
        assert!(adjust.set(Setting::Brightness, 101.0).is_err());
        adjust.set(Setting::White, 100.0).unwrap();
        let error = adjust.set(Setting::Black, 100.0).unwrap_err();
        assert!(error.contains("white point"), "{error}");
        assert_eq!(adjust.black, 0.0, "rejected commit leaves the value");
        adjust.set_clamped(Setting::Black, 180.0);
        assert_eq!(adjust.black, 99.0);
    }

    #[test]
    fn color_slider_and_numeric_commits_agree() {
        let mut typed = Adjustments::default();
        let mut dragged = Adjustments::default();
        for (setting, value) in [
            (Setting::Gamma, 1.8),
            (Setting::Red, -25.0),
            (Setting::Saturation, 40.0),
            (Setting::White, 230.0),
        ] {
            typed.set(setting, value).unwrap();
            dragged.set_clamped(setting, value);
        }
        assert_eq!(typed, dragged);
        let image = rgb16(&[[1000, 30000, 50000]]);
        assert_eq!(
            typed.pipeline().apply(&image).samples,
            dragged.pipeline().apply(&image).samples
        );
    }

    #[test]
    fn color_balance_saturation_and_grey() {
        let warm = Adjustments {
            red: 50.0,
            ..Default::default()
        };
        let mut out = [0.0; 3];
        warm.pipeline().pixel(&[20000, 20000, 20000], &mut out);
        assert!(out[0] > out[1] && (out[1] - out[2]).abs() < 1e-6);
        let grey = Adjustments {
            saturation: -100.0,
            ..Default::default()
        };
        grey.pipeline().pixel(&[60000, 10000, 10000], &mut out);
        assert!((out[0] - out[1]).abs() < 1e-5 && (out[1] - out[2]).abs() < 1e-5);
        // Grey images ignore colour-only settings.
        assert_eq!(effective(&warm, 1).red, 0.0);
        let mut g = [0.0];
        warm.pipeline_for(1).pixel(&[20000], &mut g);
        assert!((g[0] - 20000.0 / 65535.0).abs() < 1e-5);
    }

    #[test]
    fn color_auto_levels_finds_the_tails() {
        let pixels: Vec<[u16; 3]> = (0..1000u32)
            .map(|i| [((30 + i % 150) * 257) as u16; 3])
            .collect();
        let image = rgb16(&pixels);
        let base = Adjustments {
            gamma: 1.4,
            ..Default::default()
        };
        let auto = auto_levels(&image, None, &base);
        assert_eq!((auto.black, auto.white), (30.0, 179.0));
        assert_eq!(auto.gamma, 1.4, "other settings kept");
        assert!(auto.validate().is_ok());
        // A region limits the samples.
        let region = auto_levels(&image, Some((0, 0, 10, 1)), &base);
        assert_eq!((region.black, region.white), (30.0, 39.0));
    }

    #[test]
    fn color_eight_bit_stays_eight_bit() {
        let image = ScanImage {
            width: 2,
            height: 1,
            channels: 1,
            samples: Samples::Eight(vec![10, 200]),
            dpi: 300.0,
            area: None,
            source: None,
        };
        let adjust = Adjustments {
            gamma: 2.0,
            ..Default::default()
        };
        let out = adjust.pipeline().apply(&image);
        let Samples::Eight(data) = out.samples else {
            panic!()
        };
        let expect = |v: f64| ((v / 255.0).powf(0.5) * 255.0).round() as u8;
        assert_eq!(data, vec![expect(10.0), expect(200.0)]);
    }
}
