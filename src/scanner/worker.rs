//! The worker thread: the only place that talks to a scanner session.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::backend::{AcquireObserver, Backend, FrameParams, RawFrame, Session};
use super::decode::decode;
use super::live::{self, LiveScan};
use super::policy::{self, BR_X, BR_Y, DEPTH, PREVIEW, RESOLUTION, SOURCE, TL_X, TL_Y};
use super::types::{
    Area, Capabilities, DeviceSummary, JobId, JobKind, JobOutcome, OptionValue, Phase, PreviewDpi,
    Progress, ScanError, ScanImage, Settings,
};

/// Requests to the worker.
#[derive(Debug, Clone)]
pub(crate) enum Command {
    RefreshDevices,
    Open(String),
    Close,
    SetSource {
        source: String,
        preferred_dpi: Option<f64>,
    },
    SetOption {
        name: String,
        value: OptionValue,
    },
    Preview {
        job: JobId,
        dpi: PreviewDpi,
    },
    Capture {
        job: JobId,
        area: Option<Area>,
    },
    /// Presses the backend's `calibrate` button with the current settings.
    Calibrate {
        job: JobId,
    },
    Shutdown,
}

/// Notifications from the worker. Job events carry the job's ID so a stale
/// result can be ignored.
#[derive(Debug, Clone)]
pub enum Event {
    Devices(Result<Vec<DeviceSummary>, ScanError>),
    Opened {
        device: String,
        capabilities: Capabilities,
        settings: Settings,
    },
    Closed,
    /// Capabilities and settings after any change or reload.
    Settings {
        capabilities: Capabilities,
        settings: Settings,
    },
    JobPhase {
        job: JobId,
        phase: Phase,
    },
    JobProgress {
        job: JobId,
        progress: Progress,
    },
    JobImage {
        job: JobId,
        kind: JobKind,
        image: ScanImage,
    },
    JobFinished {
        job: JobId,
        outcome: JobOutcome,
    },
    /// An error outside a job, or a non-fatal error within one.
    Error {
        context: String,
        error: ScanError,
    },
}

pub(crate) type Waker = Arc<dyn Fn() + Send + Sync>;

/// State shared by the `Scanner` handle and the worker.
pub(crate) struct Shared {
    events: Sender<Event>,
    waker: Option<Waker>,
    /// Keep only the latest display image if the UI falls behind.
    live_scan: Mutex<Option<(JobId, LiveScan)>>,
    /// The job currently owning the scanner; guarded so a Cancelling event
    /// can never follow the job's Finished event.
    active: Mutex<Option<JobId>>,
    cancel: AtomicU64,
}

impl Shared {
    pub(crate) fn new(events: Sender<Event>, waker: Option<Waker>) -> Self {
        Self {
            events,
            waker,
            live_scan: Mutex::new(None),
            active: Mutex::new(None),
            cancel: AtomicU64::new(0),
        }
    }

    pub(crate) fn emit(&self, event: Event) {
        // The receiver is gone only during shutdown.
        let _ = self.events.send(event);
        self.wake();
    }

    fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    fn publish_live_scan(&self, job: JobId, scan: LiveScan) {
        *self.live_scan.lock().unwrap_or_else(|e| e.into_inner()) = Some((job, scan));
        self.wake();
    }

    pub(crate) fn take_live_scan(&self) -> Option<(JobId, LiveScan)> {
        self.live_scan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn is_cancelled(&self, job: JobId) -> bool {
        self.cancel.load(Ordering::SeqCst) == job.0
    }

    /// Requests cancellation. Returns whether the job is the active one, in
    /// which case **Cancelling** has been emitted.
    pub(crate) fn cancel(&self, job: JobId) -> bool {
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        self.cancel.store(job.0, Ordering::SeqCst);
        if *active == Some(job) {
            self.emit(Event::JobPhase {
                job,
                phase: Phase::Cancelling,
            });
            true
        } else {
            false
        }
    }

    pub(crate) fn cancel_active(&self) {
        let active = *self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = active {
            self.cancel(job);
        }
    }

    fn begin(&self, job: JobId) -> bool {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_cancelled(job) {
            return false;
        }
        *active = Some(job);
        true
    }

    fn finish(&self, job: JobId, outcome: JobOutcome) {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        *active = None;
        self.take_live_scan();
        self.emit(Event::JobFinished { job, outcome });
    }

    /// Emits a phase unless the job is being cancelled.
    fn phase(&self, job: JobId, phase: Phase) {
        if !self.is_cancelled(job) {
            self.emit(Event::JobPhase { job, phase });
        }
    }
}

pub(crate) fn run<B: Backend>(backend: B, commands: Receiver<Command>, shared: Arc<Shared>) {
    let mut session: Option<B::Session<'_>> = None;
    while let Ok(command) = commands.recv() {
        match command {
            Command::Shutdown => break,
            Command::RefreshDevices => shared.emit(Event::Devices(backend.devices())),
            Command::Open(name) => {
                session = None;
                match backend.open(&name) {
                    Ok(opened) => {
                        let (capabilities, settings) = read_state(&opened);
                        shared.emit(Event::Opened {
                            device: opened.name().to_owned(),
                            capabilities,
                            settings,
                        });
                        session = Some(opened);
                    }
                    Err(error) => shared.emit(Event::Error {
                        context: format!("Could not open {name}"),
                        error,
                    }),
                }
            }
            Command::Close => {
                if session.take().is_some() {
                    shared.emit(Event::Closed);
                }
            }
            Command::SetSource {
                source,
                preferred_dpi,
            } => with_session(&mut session, &shared, "Could not change the source", |s| {
                set_source(s, &source, preferred_dpi)
            }),
            Command::SetOption { name, value } => {
                with_session(&mut session, &shared, "Could not change a setting", |s| {
                    s.set(&name, &value).map(|_| ())
                })
            }
            Command::Preview { job, dpi } => run_job(&mut session, &shared, job, |s, obs| {
                preview(s, obs, dpi).map(|image| Some((JobKind::Preview, image)))
            }),
            Command::Capture { job, area } => run_job(&mut session, &shared, job, |s, obs| {
                capture(s, obs, area).map(|image| Some((JobKind::Capture, image)))
            }),
            Command::Calibrate { job } => run_job(&mut session, &shared, job, |s, obs| {
                calibrate(s, obs).map(|()| None)
            }),
        }
    }
}

/// Runs a settings change and always reports the resulting state.
fn with_session<S: Session>(
    session: &mut Option<S>,
    shared: &Shared,
    context: &str,
    change: impl FnOnce(&mut S) -> Result<(), ScanError>,
) {
    let Some(session) = session.as_mut() else {
        shared.emit(Event::Error {
            context: context.to_owned(),
            error: ScanError::NotOpen,
        });
        return;
    };
    if let Err(error) = change(session) {
        shared.emit(Event::Error {
            context: context.to_owned(),
            error,
        });
    }
    emit_state(session, shared);
}

fn emit_state<S: Session>(session: &S, shared: &Shared) {
    let (capabilities, settings) = read_state(session);
    shared.emit(Event::Settings {
        capabilities,
        settings,
    });
}

/// Reads typed capabilities and the current settings.
pub(crate) fn read_state<S: Session>(session: &S) -> (Capabilities, Settings) {
    let options = session.options();
    let capabilities = policy::capabilities(&options);
    let read = |name| {
        policy::find(&options, name)
            .filter(|o| o.readable)
            .and_then(|_| session.get(name).ok())
    };
    let number = |name| read(name).and_then(|v| v.as_f64());
    let area = capabilities.geometry.and(
        match (number(TL_X), number(TL_Y), number(BR_X), number(BR_Y)) {
            (Some(x), Some(y), Some(br_x), Some(br_y)) => Some(Area {
                x,
                y,
                width: br_x - x,
                height: br_y - y,
            }),
            _ => None,
        },
    );
    let settings = Settings {
        source: read(SOURCE).and_then(|v| v.as_text().map(str::to_owned)),
        mode: read(policy::MODE).and_then(|v| v.as_text().map(str::to_owned)),
        resolution: number(RESOLUTION),
        depth: number(DEPTH).map(|d| d as u32),
        area,
    };
    (capabilities, settings)
}

fn set_numeric<S: Session>(session: &mut S, name: &str, value: f64) -> Result<(), ScanError> {
    let options = session.options();
    let option = policy::find(&options, name)
        .ok_or_else(|| ScanError::Unsupported(format!("option `{name}`")))?;
    session.set(name, &option.numeric(value)).map(|_| ())
}

fn set_source<S: Session>(
    session: &mut S,
    source: &str,
    preferred_dpi: Option<f64>,
) -> Result<(), ScanError> {
    let previous = read_state(session).1.resolution;
    session.set(SOURCE, &OptionValue::Text(source.to_owned()))?;
    let (capabilities, settings) = read_state(session);
    if let Some(resolutions) = &capabilities.resolutions {
        let dpi =
            policy::choose_resolution(resolutions, preferred_dpi, settings.resolution, previous);
        if settings.resolution != Some(dpi) {
            set_numeric(session, RESOLUTION, dpi)?;
        }
    }
    Ok(())
}

fn set_area<S: Session>(session: &mut S, area: Area) -> Result<(), ScanError> {
    let current = read_state(session).1.area;
    let axes = [
        (
            TL_X,
            BR_X,
            area.x,
            area.x + area.width,
            current.map(|a| a.x + a.width),
        ),
        (
            TL_Y,
            BR_Y,
            area.y,
            area.y + area.height,
            current.map(|a| a.y + a.height),
        ),
    ];
    for (tl, br, start, end, current_end) in axes {
        // Move the far edge first when the new start lies beyond it, so the
        // top-left never passes the bottom-right.
        if current_end.is_some_and(|current_end| start >= current_end) {
            set_numeric(session, br, end)?;
            set_numeric(session, tl, start)?;
        } else {
            set_numeric(session, tl, start)?;
            set_numeric(session, br, end)?;
        }
    }
    Ok(())
}

type JobResult = Result<ScanImage, ScanError>;

/// Runs one job. `body` returns the image to deliver, if the job makes one.
fn run_job<S: Session>(
    session: &mut Option<S>,
    shared: &Arc<Shared>,
    job: JobId,
    body: impl FnOnce(&mut S, &mut JobObserver) -> Result<Option<(JobKind, ScanImage)>, ScanError>,
) {
    if !shared.begin(job) {
        shared.finish(job, JobOutcome::Cancelled);
        return;
    }
    shared.phase(job, Phase::Preparing);
    let Some(session) = session.as_mut() else {
        shared.finish(job, JobOutcome::Failed(ScanError::NotOpen));
        return;
    };
    let mut observer = JobObserver::new(job, Arc::clone(shared));
    let result = body(session, &mut observer);
    emit_state(session, shared);
    let outcome = match result {
        Ok(image) => {
            if let Some((kind, image)) = image {
                shared.emit(Event::JobImage { job, kind, image });
            }
            JobOutcome::Completed
        }
        Err(_) if shared.is_cancelled(job) => JobOutcome::Cancelled,
        Err(ScanError::Cancelled) => JobOutcome::Cancelled,
        Err(error) => JobOutcome::Failed(error),
    };
    shared.finish(job, outcome);
}

fn acquire<S: Session>(session: &mut S, observer: &mut JobObserver) -> JobResult {
    let (_, settings) = read_state(session);
    let frames = session.acquire(observer)?;
    let decoded = decode(&frames)?;
    Ok(ScanImage {
        width: decoded.width,
        height: decoded.height,
        channels: decoded.channels,
        samples: decoded.samples,
        dpi: settings.resolution.unwrap_or(0.0),
        area: settings.area,
        source: settings.source,
    })
}

fn capture<S: Session>(
    session: &mut S,
    observer: &mut JobObserver,
    area: Option<Area>,
) -> JobResult {
    if let Some(area) = area {
        let (capabilities, _) = read_state(session);
        let geometry = capabilities
            .geometry
            .ok_or_else(|| ScanError::Unsupported("scan area".into()))?;
        set_area(session, geometry.clamp(area))?;
    }
    acquire(session, observer)
}

/// Calibrates for the current source and resolution. The press blocks
/// until the backend is done and cannot be interrupted.
fn calibrate<S: Session>(session: &mut S, observer: &mut JobObserver) -> Result<(), ScanError> {
    if !read_state(session).0.calibrate {
        return Err(ScanError::Unsupported("calibration".into()));
    }
    observer.shared.phase(observer.job, Phase::Calibrating);
    session.press(policy::CALIBRATE).map(|_| ())
}

/// Values changed for a preview, restored afterwards in this order.
const PREVIEW_SNAPSHOT: [&str; 7] = [PREVIEW, DEPTH, RESOLUTION, TL_X, TL_Y, BR_X, BR_Y];

fn preview<S: Session>(session: &mut S, observer: &mut JobObserver, dpi: PreviewDpi) -> JobResult {
    let options = session.options();
    let snapshot: Vec<(&str, OptionValue)> = PREVIEW_SNAPSHOT
        .iter()
        .filter(|name| policy::find(&options, name).is_some_and(|o| o.readable && o.settable))
        .filter_map(|name| session.get(name).ok().map(|value| (*name, value)))
        .collect();
    let result = prepare_preview(session, dpi).and_then(|()| acquire(session, observer));
    if let Err(error) = restore(session, &snapshot) {
        observer.shared.emit(Event::Error {
            context: "Could not restore the settings after the preview".into(),
            error,
        });
    }
    result
}

fn prepare_preview<S: Session>(session: &mut S, dpi: PreviewDpi) -> Result<(), ScanError> {
    let (capabilities, settings) = read_state(session);
    if let Some(geometry) = capabilities.geometry {
        set_area(session, geometry.full_area())?;
    }
    if capabilities.depths.contains(&8) && settings.depth != Some(8) {
        set_numeric(session, DEPTH, 8.0)?;
    }
    if capabilities.preview_flag {
        session.set(PREVIEW, &OptionValue::Bool(true))?;
    }
    // Options may have reloaded; use the current list.
    let capabilities = read_state(session).0;
    if let Some(resolutions) = &capabilities.resolutions {
        let dpi = match dpi {
            PreviewDpi::Auto => policy::auto_preview_dpi(resolutions, capabilities.geometry),
            PreviewDpi::Dpi(dpi) => resolutions.nearest(dpi),
        };
        set_numeric(session, RESOLUTION, dpi)?;
    }
    Ok(())
}

/// Restores every snapshot value, continuing past failures.
fn restore<S: Session>(session: &mut S, snapshot: &[(&str, OptionValue)]) -> Result<(), ScanError> {
    let mut first_error = None;
    for (name, value) in snapshot {
        if let Err(error) = session.set(name, value) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Publishes phase and throttled progress for one job.
pub(crate) struct JobObserver {
    job: JobId,
    shared: Arc<Shared>,
    total: Option<u64>,
    received: u64,
    scanning: bool,
    warming: bool,
    last_percent: Option<u32>,
    last_emit: Instant,
    last_live: Option<(Instant, usize, usize)>,
}

impl JobObserver {
    fn new(job: JobId, shared: Arc<Shared>) -> Self {
        Self {
            job,
            shared,
            total: None,
            received: 0,
            scanning: false,
            warming: false,
            last_percent: None,
            last_emit: Instant::now(),
            last_live: None,
        }
    }

    fn update_live_scan(&mut self, frame: &RawFrame, finished: &[RawFrame], at_eof: bool) {
        let rows = frame
            .data
            .len()
            .checked_div(frame.params.bytes_per_line)
            .unwrap_or(0);
        if rows == 0
            || self.last_live.is_some_and(|(sent, pass, previous_rows)| {
                (!at_eof && sent.elapsed() < LIVE_INTERVAL)
                    || (pass == finished.len() && rows == previous_rows)
            })
        {
            return;
        }
        if let Some(scan) = live::sample(frame, finished) {
            self.last_live = Some((Instant::now(), finished.len(), rows));
            self.shared.publish_live_scan(self.job, scan);
        }
    }
}

const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);
const LIVE_INTERVAL: Duration = Duration::from_millis(125);

impl AcquireObserver for JobObserver {
    fn should_continue(&mut self) -> bool {
        !self.shared.is_cancelled(self.job)
    }

    fn warming_up(&mut self) {
        if !self.warming {
            self.warming = true;
            self.shared.phase(self.job, Phase::WarmingUp);
        }
    }

    fn frame_started(&mut self, params: &FrameParams) {
        if self.received > 0 {
            return;
        }
        let passes = if params.format.is_single_channel() {
            3
        } else {
            1
        };
        self.total = params
            .lines
            .map(|lines| (lines * params.bytes_per_line * passes) as u64)
            .filter(|total| *total > 0);
    }

    fn data(&mut self, len: usize) -> bool {
        if self.shared.is_cancelled(self.job) {
            return false;
        }
        if !self.scanning {
            self.scanning = true;
            self.shared.phase(self.job, Phase::Scanning);
            if self.total.is_none() {
                self.shared.emit(Event::JobProgress {
                    job: self.job,
                    progress: Progress::Indeterminate,
                });
            }
        }
        self.received += len as u64;
        if let Some(total) = self.total {
            let fraction = (self.received as f64 / total as f64).min(1.0);
            let percent = (fraction * 100.0) as u32;
            let due = self.last_emit.elapsed() >= PROGRESS_INTERVAL || percent == 100;
            if self.last_percent != Some(percent) && (due || self.last_percent.is_none()) {
                self.last_percent = Some(percent);
                self.last_emit = Instant::now();
                self.shared.emit(Event::JobProgress {
                    job: self.job,
                    progress: Progress::Fraction(fraction as f32),
                });
            }
        }
        true
    }

    fn frame_updated(&mut self, frame: &RawFrame, finished: &[RawFrame], at_eof: bool) {
        if !self.shared.is_cancelled(self.job) {
            self.update_live_scan(frame, finished, at_eof);
        }
    }
}
