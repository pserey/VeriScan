//! Application state shared by the device bar, canvas, inspector, and
//! footer. It does not depend on an egui context, so the rules are testable.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::crop::{self, Preset};
use crate::export;
use crate::prefs::{self, DeviceRef, InputPrefs, Prefs};
use crate::scanner::{
    Area, Capabilities, DeviceSummary, Event, JobId, JobKind, JobOutcome, Phase, PreviewDpi,
    Progress, ScanError, ScanImage, Scanner, Settings,
};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// What a job's status line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusPhase {
    Device(Phase),
    SavingFiles,
}

impl StatusPhase {
    pub fn label(self) -> &'static str {
        match self {
            StatusPhase::Device(phase) => phase.label(),
            StatusPhase::SavingFiles => "Saving files",
        }
    }
}

/// The action that started the current job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Preview,
    Scan,
    Export,
}

#[derive(Debug, Clone)]
pub struct JobStatus {
    pub action: Action,
    /// The scanner job, for device actions.
    pub job: Option<JobId>,
    pub started: Instant,
    pub phase: StatusPhase,
    pub progress: Progress,
    pub cancelling: bool,
}

impl JobStatus {
    fn new(action: Action, job: Option<JobId>, phase: StatusPhase) -> Self {
        Self {
            action,
            job,
            started: Instant::now(),
            phase,
            progress: Progress::Indeterminate,
            cancelling: false,
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn can_cancel(&self) -> bool {
        self.job.is_some() && !self.cancelling
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub level: NoticeLevel,
    pub text: String,
}

/// The open scanner with its latest capabilities and settings.
#[derive(Debug, Clone)]
pub struct OpenDevice {
    pub summary: DeviceSummary,
    pub capabilities: Capabilities,
    pub settings: Settings,
}

impl OpenDevice {
    pub fn key(&self) -> String {
        DeviceRef::of(&self.summary).key()
    }

    /// The source bounds, when the backend reports geometry in mm.
    pub fn bounds(&self) -> Option<Area> {
        self.capabilities.geometry.map(|g| g.full_area())
    }
}

/// A preview belongs to its device, source, and mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewKey {
    pub device: String,
    pub source: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PreviewImage {
    pub key: PreviewKey,
    pub image: Arc<ScanImage>,
    /// Changes whenever the image changes, for texture caching.
    pub revision: u64,
}

#[derive(Debug, Clone)]
pub struct Capture {
    pub id: u64,
    pub image: Arc<ScanImage>,
    pub saved_to: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Preview,
    Captured,
}

type ExportResult = (u64, Result<PathBuf, export::ExportError>);

pub struct Workspace {
    scanner: Scanner,
    prefs: Prefs,
    prefs_path: Option<PathBuf>,
    waker: Option<Waker>,

    pub devices: Vec<DeviceSummary>,
    pub discovering: bool,
    pub opening: Option<String>,
    pub device: Option<OpenDevice>,
    /// The user picked a device this session; do not auto-restore.
    chose_device: bool,
    /// Input changes sent to restore saved settings, not yet reported back.
    restoring: usize,
    pending_source_restore: Option<String>,

    pub preview_dpi: PreviewDpi,
    pub preview: Option<PreviewImage>,
    pub crop: Option<Area>,
    pub crop_preset: Preset,

    pub job: Option<JobStatus>,
    pub session: Vec<Capture>,
    pub selected: Option<u64>,
    pub view: View,
    pub notice: Option<Notice>,
    pub base_folder: PathBuf,

    next_revision: u64,
    next_capture: u64,
    export_results: Option<Receiver<ExportResult>>,
}

impl Workspace {
    /// Creates the workspace and starts discovery.
    pub fn new(
        scanner: Scanner,
        prefs: Prefs,
        prefs_path: Option<PathBuf>,
        waker: Option<Waker>,
    ) -> Self {
        let base_folder = prefs
            .base_folder
            .clone()
            .unwrap_or_else(prefs::default_base_folder);
        let mut workspace = Self {
            scanner,
            prefs,
            prefs_path,
            waker,
            devices: Vec::new(),
            discovering: false,
            opening: None,
            device: None,
            chose_device: false,
            restoring: 0,
            pending_source_restore: None,
            preview_dpi: PreviewDpi::Auto,
            preview: None,
            crop: None,
            crop_preset: Preset::FullArea,
            job: None,
            session: Vec::new(),
            selected: None,
            view: View::Preview,
            notice: None,
            base_folder,
            next_revision: 0,
            next_capture: 0,
            export_results: None,
        };
        workspace.refresh();
        workspace
    }

    // ----- state queries -------------------------------------------------

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    fn device_ready(&self) -> bool {
        self.device.is_some() && self.opening.is_none()
    }

    pub fn can_preview(&self) -> bool {
        self.device_ready() && !self.is_busy()
    }

    pub fn can_scan(&self) -> bool {
        self.device_ready() && !self.is_busy()
    }

    pub fn can_save(&self) -> bool {
        self.selected_capture().is_some() && !self.is_busy()
    }

    /// Settings may change only while the scanner is idle.
    pub fn can_change_input(&self) -> bool {
        self.device_ready() && !self.is_busy()
    }

    pub fn selected_capture(&self) -> Option<&Capture> {
        let id = self.selected?;
        self.session.iter().find(|c| c.id == id)
    }

    pub fn bounds(&self) -> Option<Area> {
        self.device.as_ref().and_then(OpenDevice::bounds)
    }

    /// The area the next Scan acquires.
    pub fn scan_area(&self) -> Option<Area> {
        self.crop.or_else(|| self.bounds())
    }

    // ----- discovery and device -------------------------------------------

    pub fn refresh(&mut self) {
        self.discovering = true;
        self.scanner.refresh_devices();
    }

    pub fn select_device(&mut self, name: &str) {
        if self.is_busy() || self.device.as_ref().is_some_and(|d| d.summary.name == name) {
            return;
        }
        self.chose_device = true;
        self.open(name);
    }

    fn open(&mut self, name: &str) {
        self.opening = Some(name.to_owned());
        self.device = None;
        self.clear_preview();
        self.restoring = 0;
        self.pending_source_restore = None;
        self.scanner.open(name);
    }

    // ----- Input ------------------------------------------------------------

    pub fn set_source(&mut self, source: &str) {
        let Some(device) = &self.device else { return };
        if !self.can_change_input() || device.settings.source.as_deref() == Some(source) {
            return;
        }
        let preferred = self
            .prefs
            .input(&device.key(), source)
            .and_then(|input| input.resolution);
        self.pending_source_restore = Some(source.to_owned());
        self.scanner.set_source(source, preferred);
    }

    pub fn set_mode(&mut self, mode: &str) {
        if self.can_change_input() {
            self.scanner.set_option("mode", mode);
        }
    }

    pub fn set_resolution(&mut self, dpi: f64) {
        if self.can_change_input() {
            self.scanner.set_option("resolution", dpi);
        }
    }

    pub fn set_depth(&mut self, depth: u32) {
        if self.can_change_input() {
            self.scanner.set_option("depth", depth as i32);
        }
    }

    /// Re-applies the saved Input selection for the current source.
    fn restore_input(&mut self) {
        let Some(device) = &self.device else { return };
        let source = device.settings.source.clone().unwrap_or_default();
        let Some(saved) = self.prefs.input(&device.key(), &source).cloned() else {
            return;
        };
        let caps = &device.capabilities;
        let current = &device.settings;
        let mut changes: Vec<(&str, crate::scanner::OptionValue)> = Vec::new();
        if let Some(mode) = saved.mode.filter(|m| caps.modes.contains(m))
            && current.mode.as_ref() != Some(&mode)
        {
            changes.push(("mode", mode.as_str().into()));
        }
        if let Some(depth) = saved.depth.filter(|d| caps.depths.contains(d))
            && current.depth != Some(depth)
        {
            changes.push(("depth", (depth as i32).into()));
        }
        if let Some(dpi) = saved
            .resolution
            .filter(|dpi| caps.resolutions.as_ref().is_some_and(|r| r.supports(*dpi)))
            && current.resolution != Some(dpi)
        {
            changes.push(("resolution", dpi.into()));
        }
        for (name, value) in changes {
            self.restoring += 1;
            self.scanner.set_option(name, value);
        }
    }

    fn remember_input(&mut self) {
        let Some(device) = &self.device else { return };
        if self.restoring > 0 || self.is_busy() {
            return;
        }
        let source = device.settings.source.clone().unwrap_or_default();
        let input = InputPrefs {
            mode: device.settings.mode.clone(),
            resolution: device.settings.resolution,
            depth: device.settings.depth,
        };
        let key = device.key();
        if self.prefs.remember_input(&key, &source, input) {
            self.save_prefs();
        }
    }

    fn save_prefs(&mut self) {
        if let Some(path) = &self.prefs_path
            && let Err(error) = self.prefs.save(path)
        {
            self.notice = Some(Notice {
                level: NoticeLevel::Warning,
                text: format!("Could not save preferences: {error}"),
            });
        }
    }

    // ----- crop -------------------------------------------------------------

    pub fn set_crop(&mut self, area: Area) {
        if let Some(bounds) = self.bounds() {
            self.crop = Some(crop::clamp(area, bounds));
            self.crop_preset = Preset::Manual;
        }
    }

    pub fn apply_preset(&mut self, preset: Preset) {
        let Some(bounds) = self.bounds() else { return };
        if !preset.fits(bounds) {
            return;
        }
        let current = self.crop.unwrap_or(bounds);
        self.crop = Some(preset.apply(current, bounds));
        self.crop_preset = preset;
    }

    pub fn nudge_crop(&mut self, dx: i8, dy: i8, large: bool) {
        if let (Some(area), Some(bounds)) = (self.crop, self.bounds()) {
            self.crop = Some(crop::nudge(area, dx, dy, large, bounds));
            self.crop_preset = Preset::Manual;
        }
    }

    fn clear_preview(&mut self) {
        self.preview = None;
        self.crop = None;
        self.crop_preset = Preset::FullArea;
    }

    fn preview_key(&self) -> Option<PreviewKey> {
        let device = self.device.as_ref()?;
        Some(PreviewKey {
            device: device.summary.name.clone(),
            source: device.settings.source.clone(),
            mode: device.settings.mode.clone(),
        })
    }

    /// Drops a preview whose device, source, or mode changed, and keeps the
    /// crop on the bed when the geometry changed.
    fn check_preview(&mut self) {
        let key = self.preview_key();
        if self
            .preview
            .as_ref()
            .is_some_and(|p| Some(&p.key) != key.as_ref())
        {
            self.clear_preview();
        }
        match (self.crop, self.bounds()) {
            (Some(area), Some(bounds)) => self.crop = Some(crop::clamp(area, bounds)),
            (Some(_), None) => self.crop = None,
            _ => {}
        }
    }

    // ----- jobs ---------------------------------------------------------------

    /// Starts a preview; the busy state is set before this returns.
    pub fn request_preview(&mut self) -> bool {
        if !self.can_preview() {
            return false;
        }
        let job = self.scanner.preview(self.preview_dpi);
        self.job = Some(JobStatus::new(
            Action::Preview,
            Some(job),
            StatusPhase::Device(Phase::Preparing),
        ));
        self.view = View::Preview;
        self.notice = None;
        true
    }

    /// Starts a capture of the crop, or of the full area before a preview.
    pub fn request_scan(&mut self) -> bool {
        if !self.can_scan() {
            return false;
        }
        let job = self.scanner.capture(self.scan_area());
        self.job = Some(JobStatus::new(
            Action::Scan,
            Some(job),
            StatusPhase::Device(Phase::Preparing),
        ));
        self.notice = None;
        true
    }

    pub fn cancel(&mut self) {
        if let Some(status) = &mut self.job
            && let Some(job) = status.job
            && !status.cancelling
        {
            status.cancelling = true;
            status.phase = StatusPhase::Device(Phase::Cancelling);
            self.scanner.cancel(job);
        }
    }

    /// Saves the selected capture as a TIFF in the base folder, off the UI
    /// thread.
    pub fn save_selected(&mut self) -> bool {
        if !self.can_save() {
            return false;
        }
        let Some(capture) = self.selected_capture() else {
            return false;
        };
        let (id, image) = (capture.id, Arc::clone(&capture.image));
        let dir = self.base_folder.clone();
        let (tx, rx) = mpsc::channel();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let date = chrono::Local::now().date_naive();
            let _ = tx.send((id, export::save_tiff(&image, &dir, date)));
            if let Some(waker) = waker {
                waker();
            }
        });
        self.export_results = Some(rx);
        self.job = Some(JobStatus::new(
            Action::Export,
            None,
            StatusPhase::SavingFiles,
        ));
        self.notice = None;
        true
    }

    pub fn set_base_folder(&mut self, folder: PathBuf) {
        if self.base_folder != folder {
            self.base_folder = folder.clone();
            self.prefs.base_folder = Some(folder);
            self.save_prefs();
        }
    }

    pub fn select_capture(&mut self, id: u64) {
        if self.session.iter().any(|c| c.id == id) {
            self.selected = Some(id);
            self.view = View::Captured;
        }
    }

    // ----- events -----------------------------------------------------------

    /// Applies every pending worker and export event.
    pub fn poll(&mut self) {
        while let Some(event) = self.scanner.try_recv() {
            self.apply(event);
        }
        if let Some(rx) = &self.export_results
            && let Ok((id, result)) = rx.try_recv()
        {
            self.export_results = None;
            self.job = None;
            self.notice = Some(match result {
                Ok(path) => {
                    let text = format!("Saved {}", path.display());
                    if let Some(capture) = self.session.iter_mut().find(|c| c.id == id) {
                        capture.saved_to = Some(path);
                    }
                    Notice {
                        level: NoticeLevel::Info,
                        text,
                    }
                }
                Err(error) => Notice {
                    level: NoticeLevel::Error,
                    text: format!("Could not save the TIFF: {error}"),
                },
            });
        }
    }

    fn is_current(&self, job: JobId) -> bool {
        self.job.as_ref().and_then(|s| s.job) == Some(job)
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Devices(result) => {
                self.discovering = false;
                match result {
                    Ok(devices) => {
                        self.devices = devices;
                        self.restore_last_device();
                    }
                    Err(error) => self.error("Could not list scanners", &error),
                }
            }
            Event::Opened {
                device,
                capabilities,
                settings,
            } => {
                if self.opening.as_deref() != Some(device.as_str()) {
                    return;
                }
                self.opening = None;
                let summary = self
                    .devices
                    .iter()
                    .find(|d| d.name == device)
                    .cloned()
                    .unwrap_or_else(|| DeviceSummary {
                        name: device.clone(),
                        vendor: String::new(),
                        model: device.clone(),
                        kind: String::new(),
                    });
                self.prefs.last_device = Some(DeviceRef::of(&summary));
                self.save_prefs();
                self.device = Some(OpenDevice {
                    summary,
                    capabilities,
                    settings,
                });
                self.restore_input();
            }
            Event::Closed => {
                self.device = None;
                self.clear_preview();
            }
            Event::Settings {
                capabilities,
                settings,
            } => {
                let Some(device) = &mut self.device else {
                    return;
                };
                device.capabilities = capabilities;
                device.settings = settings;
                self.check_preview();
                if self.restoring > 0 {
                    self.restoring -= 1;
                } else if let Some(source) = self.pending_source_restore.take()
                    && self
                        .device
                        .as_ref()
                        .and_then(|d| d.settings.source.as_deref())
                        == Some(source.as_str())
                {
                    self.restore_input();
                }
                self.remember_input();
            }
            Event::JobPhase { job, phase } => {
                if self.is_current(job)
                    && let Some(status) = &mut self.job
                {
                    status.cancelling |= phase == Phase::Cancelling;
                    if !status.cancelling || phase == Phase::Cancelling {
                        status.phase = StatusPhase::Device(phase);
                    }
                }
            }
            Event::JobProgress { job, progress } => {
                if self.is_current(job)
                    && let Some(status) = &mut self.job
                {
                    status.progress = progress;
                }
            }
            Event::JobImage { job, kind, image } => {
                if !self.is_current(job) {
                    return;
                }
                let image = Arc::new(image);
                match kind {
                    JobKind::Preview => {
                        let Some(key) = self.preview_key() else {
                            return;
                        };
                        self.next_revision += 1;
                        self.preview = Some(PreviewImage {
                            key,
                            image,
                            revision: self.next_revision,
                        });
                        if self.crop.is_none() {
                            self.crop = self.bounds();
                            self.crop_preset = Preset::FullArea;
                        }
                        self.view = View::Preview;
                    }
                    JobKind::Capture => {
                        self.next_capture += 1;
                        self.session.push(Capture {
                            id: self.next_capture,
                            image,
                            saved_to: None,
                        });
                        self.selected = Some(self.next_capture);
                        self.view = View::Captured;
                    }
                }
            }
            Event::JobFinished { job, outcome } => {
                if !self.is_current(job) {
                    return;
                }
                self.job = None;
                match outcome {
                    JobOutcome::Completed => {}
                    JobOutcome::Cancelled => {
                        self.notice = Some(Notice {
                            level: NoticeLevel::Info,
                            text: "Cancelled. Earlier previews and captures are unchanged.".into(),
                        });
                    }
                    JobOutcome::Failed(error) => self.error("The scan failed", &error),
                }
            }
            Event::Error { context, error } => {
                if self.opening.is_some() && context.starts_with("Could not open") {
                    self.opening = None;
                }
                self.error(&context, &error);
            }
        }
    }

    fn restore_last_device(&mut self) {
        if self.chose_device || self.device.is_some() || self.opening.is_some() {
            return;
        }
        let found = self
            .prefs
            .last_device
            .as_ref()
            .and_then(|saved| saved.find_in(&self.devices))
            .map(|d| d.name.clone());
        if let Some(name) = found {
            self.open(&name);
        }
    }

    fn error(&mut self, context: &str, error: &ScanError) {
        self.notice = Some(Notice {
            level: NoticeLevel::Error,
            text: format!("{context}: {error}."),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::scanner::sim::{SimBackend, SimControl, SimDevice};

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn workspace_with(prefs: Prefs) -> (Workspace, Arc<SimControl>) {
        let (backend, control) = SimBackend::new(vec![SimDevice::flatbed_with_transparency("sim")]);
        let scanner = Scanner::spawn(move || Ok(backend), None);
        (Workspace::new(scanner, prefs, None, None), control)
    }

    fn pump(ws: &mut Workspace, mut done: impl FnMut(&Workspace) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !done(ws) {
            assert!(Instant::now() < deadline, "timed out");
            ws.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn opened() -> (Workspace, Arc<SimControl>) {
        let (mut ws, control) = workspace_with(Prefs::default());
        pump(&mut ws, |ws| !ws.discovering);
        assert!(ws.device.is_none(), "no saved device, nothing auto-opens");
        ws.select_device("sim");
        pump(&mut ws, |ws| ws.device.is_some());
        (ws, control)
    }

    fn settle(ws: &mut Workspace) {
        // Every request produces one Settings event; wait for the queue.
        std::thread::sleep(Duration::from_millis(30));
        ws.poll();
    }

    fn preview(ws: &mut Workspace) {
        assert!(ws.request_preview());
        pump(ws, |ws| !ws.is_busy());
        assert!(ws.preview.is_some(), "{:?}", ws.notice);
    }

    #[test]
    fn workspace_busy_state_is_immediate_and_blocks_duplicates() {
        let (mut ws, control) = opened();
        control.behaviour().start_delay = Duration::from_millis(300);
        assert!(ws.request_preview());
        // No worker event has been polled yet.
        let status = ws.job.clone().expect("busy at once");
        assert_eq!(status.action, Action::Preview);
        assert_eq!(status.phase, StatusPhase::Device(Phase::Preparing));
        assert!(
            !ws.request_scan() && !ws.request_preview(),
            "no conflicting jobs"
        );
        assert!(!ws.can_change_input());
        // Elapsed time advances while the worker is blocked in start.
        let first = status.elapsed();
        std::thread::sleep(Duration::from_millis(50));
        ws.poll();
        assert!(ws.job.as_ref().unwrap().elapsed() > first);
        pump(&mut ws, |ws| !ws.is_busy());
        assert!(ws.preview.is_some());
    }

    #[test]
    fn workspace_preview_invalidation_rules() {
        let (mut ws, _) = opened();
        preview(&mut ws);
        assert_eq!(ws.crop, ws.bounds(), "first preview starts at Full area");
        ws.set_crop(Area {
            x: 10.0,
            y: 10.0,
            width: 50.0,
            height: 60.0,
        });
        let edited = ws.crop;

        // Capture dpi and depth keep the preview and crop.
        ws.set_resolution(300.0);
        ws.set_depth(16);
        settle(&mut ws);
        assert!(ws.preview.is_some());
        assert_eq!(ws.crop, edited);

        // Retaking the preview keeps manual geometry and adds no page.
        preview(&mut ws);
        assert_eq!(ws.crop, edited);
        assert!(ws.session.is_empty());

        // Mode clears the preview and its crop.
        ws.set_mode("Gray");
        settle(&mut ws);
        assert!(ws.preview.is_none() && ws.crop.is_none());

        // So does the source.
        preview(&mut ws);
        ws.set_source("Transparency Adapter");
        settle(&mut ws);
        assert!(ws.preview.is_none() && ws.crop.is_none());
    }

    #[test]
    fn workspace_scan_before_preview_uses_full_area() {
        let (mut ws, control) = opened();
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        let acquisition = control.acquisitions().pop().unwrap();
        assert_eq!(acquisition.area.width, 216.0);
        assert_eq!(acquisition.area.height, 297.0);
        assert_eq!(ws.session.len(), 1);
        assert_eq!(ws.view, View::Captured);
    }

    #[test]
    fn workspace_preview_crop_scan_produces_a_capture() {
        let (mut ws, control) = opened();
        ws.set_depth(16);
        settle(&mut ws);
        preview(&mut ws);
        ws.apply_preset(Preset::A4);
        assert_eq!(ws.crop_preset, Preset::A4);
        ws.nudge_crop(1, 0, true);
        ws.nudge_crop(0, -1, false);
        assert_eq!(ws.crop_preset, Preset::Manual);
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        let acquisition = control.acquisitions().pop().unwrap();
        assert_eq!(acquisition.depth, 16, "capture keeps its depth");
        assert!((acquisition.area.width - 210.0).abs() < 1e-6);
        let capture = ws.selected_capture().unwrap();
        assert_eq!(capture.image.bits_per_channel(), 16);
        assert!(ws.preview.is_some(), "a capture keeps the preview");
    }

    #[test]
    fn workspace_cancel_keeps_earlier_work() {
        let (mut ws, control) = opened();
        preview(&mut ws);
        control.behaviour().start_delay = Duration::from_millis(200);
        assert!(ws.request_scan());
        ws.cancel();
        let status = ws.job.as_ref().unwrap();
        assert!(status.cancelling && !status.can_cancel());
        assert_eq!(status.phase, StatusPhase::Device(Phase::Cancelling));
        pump(&mut ws, |ws| !ws.is_busy());
        assert!(ws.session.is_empty());
        assert!(ws.preview.is_some());
        assert_eq!(ws.notice.as_ref().unwrap().level, NoticeLevel::Info);
    }

    #[test]
    fn workspace_restores_last_device_and_input_by_source() {
        let mut prefs = Prefs {
            last_device: Some(DeviceRef {
                name: "old-usb-name".into(),
                vendor: "Simulated".into(),
                model: "sim".into(),
            }),
            ..Prefs::default()
        };
        let input = |mode: &str, dpi, depth| InputPrefs {
            mode: Some(mode.into()),
            resolution: Some(dpi),
            depth: Some(depth),
        };
        prefs.remember_input("Simulated sim", "Flatbed", input("Gray", 300.0, 16));
        prefs.remember_input(
            "Simulated sim",
            "Transparency Adapter",
            input("Color", 2400.0, 16),
        );
        let (mut ws, _) = workspace_with(prefs);
        pump(&mut ws, |ws| ws.device.is_some() && ws.restoring == 0);
        settle(&mut ws);
        let settings = &ws.device.as_ref().unwrap().settings;
        assert_eq!(settings.mode.as_deref(), Some("Gray"));
        assert_eq!(settings.resolution, Some(300.0));
        assert_eq!(settings.depth, Some(16));

        ws.set_source("Transparency Adapter");
        pump(&mut ws, |ws| {
            ws.device.as_ref().unwrap().settings.mode.as_deref() == Some("Color")
        });
        settle(&mut ws);
        assert_eq!(
            ws.device.as_ref().unwrap().settings.resolution,
            Some(2400.0)
        );

        // A change is remembered for the current source only.
        ws.set_resolution(1200.0);
        settle(&mut ws);
        assert_eq!(
            ws.prefs
                .input("Simulated sim", "Transparency Adapter")
                .unwrap()
                .resolution,
            Some(1200.0)
        );
        assert_eq!(
            ws.prefs
                .input("Simulated sim", "Flatbed")
                .unwrap()
                .resolution,
            Some(300.0)
        );
    }

    #[test]
    fn workspace_saves_the_selected_capture_as_tiff() {
        let (mut ws, _) = opened();
        let dir = std::env::temp_dir().join(format!("veriscan-ws-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ws.base_folder = dir.clone();
        assert!(!ws.can_save(), "nothing captured yet");
        ws.request_scan();
        pump(&mut ws, |ws| !ws.is_busy());
        assert!(ws.save_selected());
        assert_eq!(ws.job.as_ref().unwrap().phase, StatusPhase::SavingFiles);
        pump(&mut ws, |ws| !ws.is_busy());
        let saved = ws.selected_capture().unwrap().saved_to.clone().unwrap();
        assert!(saved.starts_with(&dir) && saved.exists());
        assert_eq!(ws.notice.as_ref().unwrap().level, NoticeLevel::Info);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
