//! App-owned scanner types. Nothing here depends on the SANE binding.

use std::fmt;

/// A scanner found during discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSummary {
    /// The backend's unique device name, used to open it.
    pub name: String,
    pub vendor: String,
    pub model: String,
    pub kind: String,
}

impl DeviceSummary {
    /// A label combining the scanner's vendor and model.
    pub fn label(&self) -> String {
        format!("{} {}", self.vendor, self.model).trim().to_owned()
    }
}

/// The value of a backend option.
#[derive(Debug, Clone, PartialEq)]
pub enum OptionValue {
    Bool(bool),
    Int(i32),
    Float(f64),
    Text(String),
}

impl OptionValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(value) => Some(f64::from(*value)),
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

impl From<&str> for OptionValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<bool> for OptionValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i32> for OptionValue {
    fn from(value: i32) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for OptionValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

/// The type of value an option holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    Bool,
    Int,
    Float,
    Text,
    Button,
    Group,
}

/// The physical unit of an option value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionUnit {
    None,
    Pixel,
    Bit,
    Mm,
    Dpi,
    Percent,
    Microsecond,
}

/// The values an option accepts.
#[derive(Debug, Clone, PartialEq)]
pub enum OptionConstraint {
    None,
    Range { min: f64, max: f64, step: f64 },
    Numbers(Vec<f64>),
    Texts(Vec<String>),
}

/// A backend option as the worker reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct OptionInfo {
    pub name: String,
    pub title: String,
    pub kind: OptionKind,
    pub unit: OptionUnit,
    pub constraint: OptionConstraint,
    /// Number of values; geometry and scalar options hold one.
    pub len: usize,
    pub active: bool,
    pub settable: bool,
    pub readable: bool,
}

impl OptionInfo {
    /// Converts a number to the option's own numeric type.
    pub fn numeric(&self, value: f64) -> OptionValue {
        match self.kind {
            OptionKind::Int => OptionValue::Int(value.round() as i32),
            _ => OptionValue::Float(value),
        }
    }
}

/// What the backend reported after setting an option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SetOutcome {
    /// The backend rounded or clamped the value; read it back.
    pub inexact: bool,
    /// The option list changed and was read again.
    pub reloaded_options: bool,
}

/// The resolutions a device offers for the current source.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolutions {
    /// Discrete values, sorted ascending.
    List(Vec<f64>),
    /// A range; `step` of zero means any value.
    Range { min: f64, max: f64, step: f64 },
}

impl Resolutions {
    pub fn lowest(&self) -> f64 {
        match self {
            Self::List(values) => values.first().copied().unwrap_or(0.0),
            Self::Range { min, .. } => *min,
        }
    }

    pub fn highest(&self) -> f64 {
        match self {
            Self::List(values) => values.last().copied().unwrap_or(0.0),
            Self::Range { max, .. } => *max,
        }
    }

    pub fn supports(&self, dpi: f64) -> bool {
        match self {
            Self::List(values) => values.iter().any(|v| (v - dpi).abs() < 1e-6),
            Self::Range { min, max, step } => {
                if dpi < min - 1e-6 || dpi > max + 1e-6 {
                    return false;
                }
                if *step <= 0.0 {
                    return true;
                }
                let steps = (dpi - min) / step;
                (steps - steps.round()).abs() < 1e-6
            }
        }
    }

    /// The supported value nearest `target`. Ties go to the lower value.
    pub fn nearest(&self, target: f64) -> f64 {
        match self {
            Self::List(values) => values
                .iter()
                .copied()
                .min_by(|a, b| {
                    let (da, db) = ((a - target).abs(), (b - target).abs());
                    da.total_cmp(&db).then(a.total_cmp(b))
                })
                .unwrap_or(target),
            Self::Range { min, max, step } => {
                let clamped = target.clamp(*min, *max);
                if *step <= 0.0 {
                    return clamped;
                }
                let steps = (clamped - min) / step;
                // Round half down so a tie picks the lower value.
                let mut whole = steps.floor();
                if steps - whole > 0.5 + 1e-9 {
                    whole += 1.0;
                }
                (min + whole * step).min(*max)
            }
        }
    }

    /// The lowest supported value at or above `target`, or the highest value.
    pub fn at_least(&self, target: f64) -> f64 {
        match self {
            Self::List(values) => values
                .iter()
                .copied()
                .find(|v| *v >= target - 1e-6)
                .unwrap_or_else(|| self.highest()),
            Self::Range { min, max, step } => {
                if target >= *max {
                    return *max;
                }
                let clamped = target.max(*min);
                if *step <= 0.0 {
                    return clamped;
                }
                let steps = ((clamped - min) / step - 1e-9).ceil();
                (min + steps * step).min(*max)
            }
        }
    }
}

/// A closed interval in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub min: f64,
    pub max: f64,
}

/// The scan area a source offers, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub x: Span,
    pub y: Span,
}

impl Geometry {
    pub fn full_area(&self) -> Area {
        Area {
            x: self.x.min,
            y: self.y.min,
            width: self.x.max - self.x.min,
            height: self.y.max - self.y.min,
        }
    }

    /// Clamps `area` into the source bounds.
    pub fn clamp(&self, area: Area) -> Area {
        let x = area.x.clamp(self.x.min, self.x.max);
        let y = area.y.clamp(self.y.min, self.y.max);
        Area {
            x,
            y,
            width: area.width.clamp(0.0, self.x.max - x),
            height: area.height.clamp(0.0, self.y.max - y),
        }
    }
}

/// A rectangle on the source, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    /// Pixel count at `dpi`.
    pub fn pixels_at(&self, dpi: f64) -> f64 {
        let px = |mm: f64| (mm / 25.4 * dpi).round();
        px(self.width) * px(self.height)
    }
}

/// `x,y WxH mm`, to a micrometre, for logs.
impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:.3},{:.3} {:.3}x{:.3} mm",
            self.x, self.y, self.width, self.height
        )
    }
}

/// Typed device capabilities for the current source.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Capabilities {
    pub sources: Vec<String>,
    pub modes: Vec<String>,
    pub resolutions: Option<Resolutions>,
    pub depths: Vec<u32>,
    pub geometry: Option<Geometry>,
    /// The backend has a `preview` flag.
    pub preview_flag: bool,
    /// The backend can calibrate on request, without a scan.
    pub calibrate: bool,
    /// Every option, for diagnostics and backend-specific controls.
    pub options: Vec<OptionInfo>,
}

/// Current values of the settings the app manages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    pub source: Option<String>,
    pub mode: Option<String>,
    pub resolution: Option<f64>,
    pub depth: Option<u32>,
    pub area: Option<Area>,
}

/// Image samples, interleaved by channel, row-major without padding.
#[derive(Clone, PartialEq)]
pub enum Samples {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
}

impl fmt::Debug for Samples {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Eight(data) => write!(f, "Eight({} samples)", data.len()),
            Self::Sixteen(data) => write!(f, "Sixteen({} samples)", data.len()),
        }
    }
}

/// A decoded acquisition with its metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanImage {
    pub width: u32,
    pub height: u32,
    /// 1 for grayscale, 3 for RGB.
    pub channels: u8,
    pub samples: Samples,
    /// The dpi the backend accepted for this acquisition.
    pub dpi: f64,
    /// The acquired area, when the device reports geometry.
    pub area: Option<Area>,
    pub source: Option<String>,
}

impl ScanImage {
    pub fn bits_per_channel(&self) -> u32 {
        match self.samples {
            Samples::Eight(_) => 8,
            Samples::Sixteen(_) => 16,
        }
    }
}

/// Identifies one preview or capture job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub(crate) u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Preview,
    Capture,
}

/// A user-visible job phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Preparing,
    WarmingUp,
    /// A requested calibration. SANE has no signal for calibration inside a scan.
    Calibrating,
    Scanning,
    Cancelling,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing scanner",
            Self::WarmingUp => "Warming up",
            Self::Calibrating => "Calibrating",
            Self::Scanning => "Scanning",
            Self::Cancelling => "Cancelling…",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    Indeterminate,
    /// Fraction in `0.0..=1.0`.
    Fraction(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobOutcome {
    Completed,
    Cancelled,
    Failed(ScanError),
}

/// Requested preview resolution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreviewDpi {
    /// The lowest dpi that yields about one megapixel over the source area.
    Auto,
    Dpi(f64),
}

/// Scanner errors, independent of the SANE binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    Cancelled,
    /// No device is open.
    NotOpen,
    DeviceBusy,
    /// The option or value is not supported.
    Unsupported(String),
    /// The backend rejected a value.
    Invalid(String),
    /// A hardware condition such as a jam, open cover, or I/O error.
    Device(String),
    /// SANE could not be initialised.
    Init(String),
    /// The backend returned data the app cannot decode.
    Protocol(String),
    /// The worker thread is gone.
    WorkerGone,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::NotOpen => f.write_str("no scanner is open"),
            Self::DeviceBusy => f.write_str("the scanner is busy"),
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
            Self::Invalid(what) => write!(f, "invalid value: {what}"),
            Self::Device(what) => write!(f, "scanner error: {what}"),
            Self::Init(what) => write!(f, "could not initialise SANE: {what}"),
            Self::Protocol(what) => write!(f, "unexpected scanner data: {what}"),
            Self::WorkerGone => f.write_str("the scanner worker stopped"),
        }
    }
}

impl std::error::Error for ScanError {}
