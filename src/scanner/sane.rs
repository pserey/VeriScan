//! System SANE through the `libsane` crate. This is the only file that sees
//! `libsane` types.

use std::thread;
use std::time::Duration;

use libsane::{Constraint, Fixed, Unit, Value, ValueType};

use super::backend::{
    AcquireObserver, Backend, FrameFormat, FrameParams, FrameSource, RawFrame, Session, read_frames,
};
use super::types::{
    DeviceSummary, OptionConstraint, OptionInfo, OptionKind, OptionUnit, OptionValue, ScanError,
    SetOutcome,
};

/// How long to wait before retrying a start that reported warming up.
const WARM_UP_RETRY: Duration = Duration::from_millis(500);

/// An initialised SANE library. Create it on the worker thread.
pub struct SaneBackend {
    sane: libsane::Sane,
}

impl SaneBackend {
    pub fn init() -> Result<Self, ScanError> {
        libsane::Sane::init()
            .map(|sane| Self { sane })
            .map_err(|error| ScanError::Init(error.to_string()))
    }

    /// The libsane version, for diagnostics.
    pub fn version(&self) -> String {
        self.sane.version().to_string()
    }
}

impl Backend for SaneBackend {
    type Session<'a> = SaneSession<'a>;

    fn devices(&self) -> Result<Vec<DeviceSummary>, ScanError> {
        let devices = self.sane.devices(false).map_err(map_error)?;
        Ok(devices
            .into_iter()
            .map(|device| DeviceSummary {
                name: device.name,
                vendor: device.vendor,
                model: device.model,
                kind: device.kind,
            })
            .collect())
    }

    fn open(&self, name: &str) -> Result<SaneSession<'_>, ScanError> {
        let device = self.sane.open(name).map_err(map_error)?;
        Ok(SaneSession { device })
    }
}

pub struct SaneSession<'a> {
    device: libsane::Device<'a>,
}

impl Session for SaneSession<'_> {
    fn name(&self) -> &str {
        self.device.name()
    }

    fn options(&self) -> Vec<OptionInfo> {
        self.device.options().iter().map(option_info).collect()
    }

    fn get(&self, name: &str) -> Result<OptionValue, ScanError> {
        let value = self.device.value(name).map_err(map_error)?;
        from_value(value).ok_or_else(|| ScanError::Unsupported(format!("value of `{name}`")))
    }

    fn set(&mut self, name: &str, value: &OptionValue) -> Result<SetOutcome, ScanError> {
        let kind = self
            .device
            .option(name)
            .map(|o| o.value_type)
            .ok_or_else(|| ScanError::Unsupported(format!("option `{name}`")))?;
        let value = to_value(kind, value)
            .ok_or_else(|| ScanError::Invalid(format!("{value:?} for `{name}`")))?;
        let requested = format!("{value:?}");
        let info = match self.device.set_value(name, value) {
            Ok(info) => info,
            Err(error) => {
                log::warn!("set {name} = {requested} failed: {error}");
                return Err(map_error(error));
            }
        };
        if info.inexact() {
            let actual = self.device.value(name).map(|v| format!("{v:?}"));
            log::info!(
                "set {name} = {requested}, inexact: now {}",
                actual.unwrap_or_else(|e| format!("unreadable ({e})"))
            );
        } else {
            log::info!("set {name} = {requested}");
        }
        if info.reload_options() {
            log::debug!("options reloaded after setting {name}");
        }
        Ok(SetOutcome {
            inexact: info.inexact(),
            reloaded_options: info.reload_options(),
        })
    }

    fn press(&mut self, name: &str) -> Result<SetOutcome, ScanError> {
        log::info!("press {name}");
        let info = self.device.press(name).map_err(|error| {
            log::warn!("press {name} failed: {error}");
            map_error(error)
        })?;
        Ok(SetOutcome {
            inexact: false,
            reloaded_options: info.reload_options(),
        })
    }

    fn acquire(&mut self, observer: &mut dyn AcquireObserver) -> Result<Vec<RawFrame>, ScanError> {
        loop {
            if !observer.should_continue() {
                return Err(ScanError::Cancelled);
            }
            // `sane_start` may block for a long time (lamp, film approach).
            match self.device.start() {
                Ok(scan) => {
                    // Dropping `source` calls `sane_cancel`, which ends every
                    // acquisition, complete or not.
                    let mut source = SaneFrames { scan };
                    return read_frames(&mut source, observer);
                }
                Err(libsane::Error::WarmingUp) => {
                    log::debug!("sane_start: warming up");
                    observer.warming_up();
                    thread::sleep(WARM_UP_RETRY);
                }
                Err(error) => {
                    log::warn!("sane_start failed: {error}");
                    return Err(map_error(error));
                }
            }
        }
    }
}

struct SaneFrames<'d, 's> {
    scan: libsane::Scan<'d, 's>,
}

impl FrameSource for SaneFrames<'_, '_> {
    fn params(&self) -> FrameParams {
        let p = self.scan.parameters();
        FrameParams {
            format: match p.format {
                libsane::FrameFormat::Gray => FrameFormat::Gray,
                libsane::FrameFormat::Rgb => FrameFormat::Rgb,
                libsane::FrameFormat::Red => FrameFormat::Red,
                libsane::FrameFormat::Green => FrameFormat::Green,
                libsane::FrameFormat::Blue => FrameFormat::Blue,
                libsane::FrameFormat::Unknown(code) => FrameFormat::Other(code),
                _ => FrameFormat::Other(u32::MAX),
            },
            last_frame: p.last_frame,
            bytes_per_line: p.bytes_per_line,
            pixels_per_line: p.pixels_per_line,
            lines: p.lines,
            depth: p.depth,
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ScanError> {
        self.scan.read(buf).map_err(map_error)
    }

    fn next_frame(&mut self) -> Result<bool, ScanError> {
        self.scan.next_frame().map_err(map_error)
    }
}

fn option_info(o: &libsane::OptionDescriptor) -> OptionInfo {
    let numbers =
        |values: &mut dyn Iterator<Item = f64>| OptionConstraint::Numbers(values.collect());
    OptionInfo {
        name: o.name.clone(),
        title: o.title.clone(),
        kind: match o.value_type {
            ValueType::Bool => OptionKind::Bool,
            ValueType::Int => OptionKind::Int,
            ValueType::Fixed => OptionKind::Float,
            ValueType::String => OptionKind::Text,
            ValueType::Button => OptionKind::Button,
            _ => OptionKind::Group,
        },
        unit: match o.unit {
            Unit::Pixel => OptionUnit::Pixel,
            Unit::Bit => OptionUnit::Bit,
            Unit::Mm => OptionUnit::Mm,
            Unit::Dpi => OptionUnit::Dpi,
            Unit::Percent => OptionUnit::Percent,
            Unit::Microsecond => OptionUnit::Microsecond,
            _ => OptionUnit::None,
        },
        constraint: match &o.constraint {
            Constraint::IntRange(r) => OptionConstraint::Range {
                min: f64::from(r.min),
                max: f64::from(r.max),
                step: f64::from(r.quant),
            },
            Constraint::FixedRange(r) => OptionConstraint::Range {
                min: r.min.to_f64(),
                max: r.max.to_f64(),
                step: r.quant.to_f64(),
            },
            Constraint::IntList(values) => numbers(&mut values.iter().map(|v| f64::from(*v))),
            Constraint::FixedList(values) => numbers(&mut values.iter().map(|v| v.to_f64())),
            Constraint::StringList(values) => OptionConstraint::Texts(values.clone()),
            _ => OptionConstraint::None,
        },
        len: o.len(),
        active: o.is_active(),
        settable: o.is_settable(),
        readable: o.is_readable(),
    }
}

fn from_value(value: Value) -> Option<OptionValue> {
    Some(match value {
        Value::Bool(v) => OptionValue::Bool(v),
        Value::Int(v) => OptionValue::Int(v),
        Value::Fixed(v) => OptionValue::Float(v.to_f64()),
        Value::String(v) => OptionValue::Text(v),
        _ => return None,
    })
}

fn to_value(kind: ValueType, value: &OptionValue) -> Option<Value> {
    Some(match (kind, value) {
        (ValueType::Bool, OptionValue::Bool(v)) => Value::Bool(*v),
        (ValueType::Int, OptionValue::Int(v)) => Value::Int(*v),
        (ValueType::Int, OptionValue::Float(v)) => Value::Int(v.round() as i32),
        (ValueType::Fixed, OptionValue::Float(v)) => Value::Fixed(Fixed::from_f64(*v)),
        (ValueType::Fixed, OptionValue::Int(v)) => Value::Fixed(Fixed::from_f64(f64::from(*v))),
        (ValueType::String, OptionValue::Text(v)) => Value::String(v.clone()),
        _ => return None,
    })
}

fn map_error(error: libsane::Error) -> ScanError {
    use libsane::Error as E;
    match error {
        E::Cancelled => ScanError::Cancelled,
        E::DeviceBusy => ScanError::DeviceBusy,
        E::Unsupported => ScanError::Unsupported("operation".into()),
        E::Invalid => ScanError::Invalid("rejected by the backend".into()),
        E::UnknownOption(name) | E::InactiveOption(name) => {
            ScanError::Unsupported(format!("option `{name}`"))
        }
        E::ReadOnlyOption(_) | E::WriteOnlyOption(_) | E::TypeMismatch { .. } => {
            ScanError::Invalid(error.to_string())
        }
        E::InvalidValue { .. } | E::NulByte => ScanError::Invalid(error.to_string()),
        E::AlreadyInitialized => ScanError::Init(error.to_string()),
        E::Protocol(_) | E::InvalidState(_) | E::UnsupportedFrame { .. } => {
            ScanError::Protocol(error.to_string())
        }
        _ => ScanError::Device(error.to_string()),
    }
}
