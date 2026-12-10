//! A simulated scanner for tests and hardware-free development.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use super::backend::{
    AcquireObserver, Backend, FrameFormat, FrameParams, FrameSource, RawFrame, Session, read_frames,
};
use super::policy::{BR_X, BR_Y, CALIBRATE, DEPTH, MODE, PREVIEW, RESOLUTION, SOURCE, TL_X, TL_Y};
use super::types::{
    Area, DeviceSummary, OptionConstraint, OptionInfo, OptionKind, OptionUnit, OptionValue,
    ScanError, SetOutcome,
};

#[derive(Debug, Clone)]
pub struct SimSource {
    pub name: String,
    pub resolutions: Vec<f64>,
    pub width_mm: f64,
    pub height_mm: f64,
}

#[derive(Debug, Clone)]
pub struct SimDevice {
    pub name: String,
    pub sources: Vec<SimSource>,
    pub modes: Vec<String>,
    pub depths: Vec<u32>,
    pub preview_flag: bool,
    /// Offers an active `calibrate` button option.
    pub calibrate: bool,
}

impl SimDevice {
    /// A flatbed with a transparency adapter whose resolutions differ.
    pub fn flatbed_with_transparency(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            sources: vec![
                SimSource {
                    name: "Flatbed".into(),
                    resolutions: vec![75.0, 100.0, 150.0, 200.0, 300.0, 600.0, 1200.0],
                    width_mm: 216.0,
                    height_mm: 297.0,
                },
                SimSource {
                    name: "Transparency Adapter".into(),
                    resolutions: vec![600.0, 1200.0, 2400.0, 4800.0],
                    width_mm: 36.0,
                    height_mm: 228.0,
                },
            ],
            modes: vec!["Gray".into(), "Color".into()],
            depths: vec![8, 16],
            preview_flag: true,
            calibrate: false,
        }
    }
}

/// Behaviour knobs, changeable while a session is open.
#[derive(Debug, Clone, Default)]
pub struct SimBehaviour {
    /// Blocks inside start, like a lamp warm-up or film approach.
    pub start_delay: Duration,
    /// Number of starts that report warming up before one succeeds.
    pub warm_up_starts: u32,
    pub read_delay: Duration,
    /// Bytes per read; 0 means 4096.
    pub chunk: usize,
    pub unknown_lines: bool,
    pub three_pass: bool,
    /// Fail with an I/O error after this many bytes.
    pub fail_read_after: Option<usize>,
    /// Reject setting this option.
    pub reject_option: Option<String>,
    /// Blocks inside a `calibrate` press.
    pub calibrate_delay: Duration,
    /// Rounds the delivered line width down to a multiple of this many
    /// pixels without changing the reported area, as genesys does; 0 or 1
    /// delivers the exact width.
    pub align_pixels_per_line: usize,
}

/// What the simulator saw at each start.
#[derive(Debug, Clone, PartialEq)]
pub struct SimAcquisition {
    pub source: String,
    pub mode: String,
    pub dpi: f64,
    pub depth: u32,
    pub preview: bool,
    pub area: Area,
}

#[derive(Debug, Default)]
pub struct SimControl {
    behaviour: Mutex<SimBehaviour>,
    acquisitions: Mutex<Vec<SimAcquisition>>,
    starts: AtomicUsize,
    calibrations: AtomicUsize,
}

impl SimControl {
    pub fn behaviour(&self) -> MutexGuard<'_, SimBehaviour> {
        self.behaviour.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn acquisitions(&self) -> Vec<SimAcquisition> {
        self.acquisitions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Number of start attempts entered so far.
    pub fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }

    /// Number of completed `calibrate` presses.
    pub fn calibrations(&self) -> usize {
        self.calibrations.load(Ordering::SeqCst)
    }
}

pub struct SimBackend {
    devices: Vec<SimDevice>,
    control: Arc<SimControl>,
}

impl SimBackend {
    pub fn new(devices: Vec<SimDevice>) -> (Self, Arc<SimControl>) {
        let control = Arc::new(SimControl::default());
        (
            Self {
                devices,
                control: Arc::clone(&control),
            },
            control,
        )
    }
}

impl Backend for SimBackend {
    type Session<'a> = SimSession;

    fn devices(&self) -> Result<Vec<DeviceSummary>, ScanError> {
        Ok(self
            .devices
            .iter()
            .map(|d| DeviceSummary {
                name: d.name.clone(),
                vendor: "Simulated".into(),
                model: d.name.clone(),
                kind: "flatbed scanner".into(),
            })
            .collect())
    }

    fn open(&self, name: &str) -> Result<SimSession, ScanError> {
        let device = self
            .devices
            .iter()
            .find(|d| d.name == name)
            .cloned()
            .ok_or_else(|| ScanError::Invalid(format!("no device `{name}`")))?;
        let mut session = SimSession {
            device,
            source: 0,
            values: HashMap::new(),
            control: Arc::clone(&self.control),
        };
        session.reset_for_source(0);
        session
            .values
            .insert(MODE.into(), OptionValue::Text("Color".into()));
        session.values.insert(DEPTH.into(), OptionValue::Int(8));
        session
            .values
            .insert(PREVIEW.into(), OptionValue::Bool(false));
        Ok(session)
    }
}

pub struct SimSession {
    device: SimDevice,
    source: usize,
    values: HashMap<String, OptionValue>,
    control: Arc<SimControl>,
}

impl SimSession {
    fn current(&self) -> &SimSource {
        &self.device.sources[self.source]
    }

    /// Resets the area to the new source and, like backends that validate
    /// only at start, keeps a resolution the new source may not support.
    fn reset_for_source(&mut self, index: usize) {
        self.source = index;
        let source = self.device.sources[index].clone();
        if self.number(RESOLUTION).is_none() {
            self.values.insert(
                RESOLUTION.into(),
                OptionValue::Int(source.resolutions[0] as i32),
            );
        }
        for (name, value) in [
            (TL_X, 0.0),
            (TL_Y, 0.0),
            (BR_X, source.width_mm),
            (BR_Y, source.height_mm),
        ] {
            self.values.insert(name.into(), OptionValue::Float(value));
        }
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.values.get(name).and_then(OptionValue::as_f64)
    }

    fn text(&self, name: &str) -> String {
        self.values
            .get(name)
            .and_then(|v| v.as_text())
            .unwrap_or_default()
            .to_owned()
    }

    fn frames(&self, behaviour: &SimBehaviour) -> (SimAcquisition, Vec<(FrameParams, Vec<u8>)>) {
        let dpi = self.number(RESOLUTION).unwrap_or(75.0);
        let depth = self.number(DEPTH).unwrap_or(8.0) as u32;
        let (x, y) = (
            self.number(TL_X).unwrap_or(0.0),
            self.number(TL_Y).unwrap_or(0.0),
        );
        let area = Area {
            x,
            y,
            width: self.number(BR_X).unwrap_or(0.0) - x,
            height: self.number(BR_Y).unwrap_or(0.0) - y,
        };
        let mode = self.text(MODE);
        let acquisition = SimAcquisition {
            source: self.current().name.clone(),
            mode: mode.clone(),
            dpi,
            depth,
            preview: self.values.get(PREVIEW).and_then(OptionValue::as_bool) == Some(true),
            area,
        };
        let px = |mm: f64| ((mm / 25.4 * dpi).round() as usize).max(1);
        let (mut width, height) = (px(area.width), px(area.height));
        let align = behaviour.align_pixels_per_line;
        if align > 1 && width >= align {
            width -= width % align;
        }
        let bytes = (depth / 8) as usize;
        let colour = mode == "Color";
        let lines = (!behaviour.unknown_lines).then_some(height);
        let frame = |format: FrameFormat, channels: usize, offset: usize| {
            let params = FrameParams {
                format,
                last_frame: !format.is_single_channel() || format == FrameFormat::Blue,
                bytes_per_line: width * channels * bytes,
                pixels_per_line: width,
                lines,
                depth,
            };
            let mut data = Vec::with_capacity(params.bytes_per_line * height);
            for row in 0..height {
                for col in 0..width {
                    for channel in 0..channels {
                        let value = pattern(col, row, channel + offset);
                        if depth == 16 {
                            data.extend_from_slice(&value.to_ne_bytes());
                        } else {
                            data.push((value >> 8) as u8);
                        }
                    }
                }
            }
            (params, data)
        };
        let frames = match (colour, behaviour.three_pass) {
            (false, _) => vec![frame(FrameFormat::Gray, 1, 0)],
            (true, false) => vec![frame(FrameFormat::Rgb, 3, 0)],
            (true, true) => vec![
                frame(FrameFormat::Red, 1, 0),
                frame(FrameFormat::Green, 1, 1),
                frame(FrameFormat::Blue, 1, 2),
            ],
        };
        (acquisition, frames)
    }
}

/// The 16-bit test value of a sample; 8-bit data uses its high byte.
pub fn pattern(col: usize, row: usize, channel: usize) -> u16 {
    ((col * 7 + row * 13 + channel * 101) % 256) as u16 * 257
}

impl Session for SimSession {
    fn name(&self) -> &str {
        &self.device.name
    }

    fn options(&self) -> Vec<OptionInfo> {
        let option = |name: &str, kind, unit, constraint| OptionInfo {
            name: name.into(),
            title: name.into(),
            kind,
            unit,
            constraint,
            len: 1,
            active: true,
            settable: true,
            readable: true,
        };
        let source = self.current();
        let mm = |max| OptionConstraint::Range {
            min: 0.0,
            max,
            step: 0.0,
        };
        let mut options = vec![
            option(
                SOURCE,
                OptionKind::Text,
                OptionUnit::None,
                OptionConstraint::Texts(
                    self.device.sources.iter().map(|s| s.name.clone()).collect(),
                ),
            ),
            option(
                MODE,
                OptionKind::Text,
                OptionUnit::None,
                OptionConstraint::Texts(self.device.modes.clone()),
            ),
            option(
                RESOLUTION,
                OptionKind::Int,
                OptionUnit::Dpi,
                OptionConstraint::Numbers(source.resolutions.clone()),
            ),
            option(
                DEPTH,
                OptionKind::Int,
                OptionUnit::Bit,
                OptionConstraint::Numbers(
                    self.device.depths.iter().map(|d| f64::from(*d)).collect(),
                ),
            ),
            option(TL_X, OptionKind::Float, OptionUnit::Mm, mm(source.width_mm)),
            option(
                TL_Y,
                OptionKind::Float,
                OptionUnit::Mm,
                mm(source.height_mm),
            ),
            option(BR_X, OptionKind::Float, OptionUnit::Mm, mm(source.width_mm)),
            option(
                BR_Y,
                OptionKind::Float,
                OptionUnit::Mm,
                mm(source.height_mm),
            ),
        ];
        if self.device.preview_flag {
            options.push(option(
                PREVIEW,
                OptionKind::Bool,
                OptionUnit::None,
                OptionConstraint::None,
            ));
        }
        if self.device.calibrate {
            options.push(OptionInfo {
                len: 0,
                readable: false,
                ..option(
                    CALIBRATE,
                    OptionKind::Button,
                    OptionUnit::None,
                    OptionConstraint::None,
                )
            });
        }
        options
    }

    fn get(&self, name: &str) -> Result<OptionValue, ScanError> {
        if name == SOURCE {
            return Ok(OptionValue::Text(self.current().name.clone()));
        }
        self.values
            .get(name)
            .cloned()
            .ok_or_else(|| ScanError::Unsupported(format!("option `{name}`")))
    }

    fn set(&mut self, name: &str, value: &OptionValue) -> Result<SetOutcome, ScanError> {
        if self.control.behaviour().reject_option.as_deref() == Some(name) {
            return Err(ScanError::Invalid(format!("`{name}` rejected")));
        }
        let options = self.options();
        let option = options
            .iter()
            .find(|o| o.name == name)
            .ok_or_else(|| ScanError::Unsupported(format!("option `{name}`")))?;
        let invalid = || ScanError::Invalid(format!("{value:?} for `{name}`"));
        if name == SOURCE {
            let text = value.as_text().ok_or_else(invalid)?;
            let index = self
                .device
                .sources
                .iter()
                .position(|s| s.name == text)
                .ok_or_else(invalid)?;
            self.reset_for_source(index);
            return Ok(SetOutcome {
                inexact: false,
                reloaded_options: true,
            });
        }
        let mut inexact = false;
        let stored = match (&option.constraint, value) {
            (OptionConstraint::Texts(values), OptionValue::Text(text)) => values
                .contains(text)
                .then(|| value.clone())
                .ok_or_else(invalid)?,
            (OptionConstraint::Numbers(values), value) => {
                let number = value.as_f64().ok_or_else(invalid)?;
                values.contains(&number).then_some(()).ok_or_else(invalid)?;
                option.numeric(number)
            }
            (OptionConstraint::Range { min, max, .. }, value) => {
                let number = value.as_f64().ok_or_else(invalid)?;
                let clamped = number.clamp(*min, *max);
                inexact = clamped != number;
                option.numeric(clamped)
            }
            (OptionConstraint::None, OptionValue::Bool(_)) => value.clone(),
            _ => return Err(invalid()),
        };
        self.values.insert(name.into(), stored);
        Ok(SetOutcome {
            inexact,
            reloaded_options: false,
        })
    }

    fn press(&mut self, name: &str) -> Result<SetOutcome, ScanError> {
        if name != CALIBRATE || !self.device.calibrate {
            return Err(ScanError::Unsupported(format!("option `{name}`")));
        }
        let delay = self.control.behaviour().calibrate_delay;
        thread::sleep(delay);
        self.control.calibrations.fetch_add(1, Ordering::SeqCst);
        Ok(SetOutcome::default())
    }

    fn acquire(&mut self, observer: &mut dyn AcquireObserver) -> Result<Vec<RawFrame>, ScanError> {
        loop {
            if !observer.should_continue() {
                return Err(ScanError::Cancelled);
            }
            self.control.starts.fetch_add(1, Ordering::SeqCst);
            let behaviour = self.control.behaviour().clone();
            thread::sleep(behaviour.start_delay);
            if behaviour.warm_up_starts > 0 {
                self.control.behaviour().warm_up_starts -= 1;
                observer.warming_up();
                continue;
            }
            let (acquisition, frames) = self.frames(&behaviour);
            self.control
                .acquisitions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(acquisition);
            let mut source = SimFrames {
                frames,
                index: 0,
                position: 0,
                sent: 0,
                behaviour,
            };
            return read_frames(&mut source, observer);
        }
    }
}

struct SimFrames {
    frames: Vec<(FrameParams, Vec<u8>)>,
    index: usize,
    position: usize,
    sent: usize,
    behaviour: SimBehaviour,
}

impl FrameSource for SimFrames {
    fn params(&self) -> FrameParams {
        self.frames[self.index].0
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ScanError> {
        let data = &self.frames[self.index].1;
        if self.position >= data.len() {
            return Ok(0);
        }
        if self
            .behaviour
            .fail_read_after
            .is_some_and(|limit| self.sent >= limit)
        {
            return Err(ScanError::Device("Error during device I/O".into()));
        }
        thread::sleep(self.behaviour.read_delay);
        let chunk = if self.behaviour.chunk == 0 {
            4096
        } else {
            self.behaviour.chunk
        };
        let len = chunk.min(buf.len()).min(data.len() - self.position);
        buf[..len].copy_from_slice(&data[self.position..self.position + len]);
        self.position += len;
        self.sent += len;
        Ok(len)
    }

    fn next_frame(&mut self) -> Result<bool, ScanError> {
        if self.index + 1 >= self.frames.len() {
            return Ok(false);
        }
        self.index += 1;
        self.position = 0;
        Ok(true)
    }
}
