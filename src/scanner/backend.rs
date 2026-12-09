//! The seam between the worker and a scanner implementation.

use super::types::{DeviceSummary, OptionInfo, OptionValue, ScanError, SetOutcome};

/// Opens sessions. Implemented for system SANE and for the simulator.
pub trait Backend {
    type Session<'a>: Session
    where
        Self: 'a;

    fn devices(&self) -> Result<Vec<DeviceSummary>, ScanError>;
    fn open(&self, name: &str) -> Result<Self::Session<'_>, ScanError>;
}

/// An open device.
pub trait Session {
    fn name(&self) -> &str;
    fn options(&self) -> Vec<OptionInfo>;
    fn get(&self, name: &str) -> Result<OptionValue, ScanError>;
    fn set(&mut self, name: &str, value: &OptionValue) -> Result<SetOutcome, ScanError>;
    /// Presses a button option, such as `calibrate`. It may block until the
    /// backend finishes the action.
    fn press(&mut self, name: &str) -> Result<SetOutcome, ScanError>;
    /// Runs one acquisition with the current settings. The session ends the
    /// acquisition (`sane_cancel`) before returning, whatever the outcome.
    fn acquire(&mut self, observer: &mut dyn AcquireObserver) -> Result<Vec<RawFrame>, ScanError>;
}

/// Receives acquisition progress and decides whether to continue.
pub trait AcquireObserver {
    /// Called at safe points: before each start attempt and after it returns.
    fn should_continue(&mut self) -> bool;
    /// The backend reported that the lamp is warming up; the start is retried.
    fn warming_up(&mut self);
    fn frame_started(&mut self, params: &FrameParams);
    /// `len` more bytes arrived. Returns whether to keep reading.
    fn data(&mut self, len: usize) -> bool;
    /// Borrows the bytes received so far. At EOF the backend can still be parking.
    fn frame_updated(&mut self, _frame: &RawFrame, _finished: &[RawFrame], _at_eof: bool) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFormat {
    Gray,
    Rgb,
    Red,
    Green,
    Blue,
    Other(u32),
}

impl FrameFormat {
    /// Whether this frame is one channel of a three-pass acquisition.
    pub fn is_single_channel(self) -> bool {
        matches!(self, Self::Red | Self::Green | Self::Blue)
    }
}

/// `SANE_Parameters` for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameParams {
    pub format: FrameFormat,
    pub last_frame: bool,
    pub bytes_per_line: usize,
    pub pixels_per_line: usize,
    /// `None` when the backend does not know the line count in advance.
    pub lines: Option<usize>,
    pub depth: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub params: FrameParams,
    pub data: Vec<u8>,
}

/// A started acquisition that yields frame data.
pub trait FrameSource {
    fn params(&self) -> FrameParams;
    /// Reads into `buf`; 0 marks the end of the current frame.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ScanError>;
    /// Starts the next frame of a three-pass acquisition; `false` at the end.
    fn next_frame(&mut self) -> Result<bool, ScanError>;
}

const CHUNK: usize = 64 * 1024;
const MAX_PREALLOCATION: usize = 64 << 20;

/// Reads every frame of a started acquisition, checking for cancellation
/// between reads.
pub fn read_frames(
    source: &mut impl FrameSource,
    observer: &mut dyn AcquireObserver,
) -> Result<Vec<RawFrame>, ScanError> {
    let mut frames = Vec::new();
    let mut chunk = vec![0; CHUNK];
    loop {
        if !observer.should_continue() {
            return Err(ScanError::Cancelled);
        }
        let params = source.params();
        observer.frame_started(&params);
        let expected = params
            .lines
            .map_or(0, |lines| lines.saturating_mul(params.bytes_per_line));
        let mut frame = RawFrame {
            params,
            data: Vec::with_capacity(expected.min(MAX_PREALLOCATION)),
        };
        loop {
            let len = source.read(&mut chunk)?;
            if len == 0 {
                observer.frame_updated(&frame, &frames, true);
                break;
            }
            frame.data.extend_from_slice(&chunk[..len]);
            if !observer.data(len) {
                return Err(ScanError::Cancelled);
            }
            observer.frame_updated(&frame, &frames, false);
        }
        frames.push(frame);
        if !params.format.is_single_channel() || frames.len() == 3 || !source.next_frame()? {
            return Ok(frames);
        }
    }
}
