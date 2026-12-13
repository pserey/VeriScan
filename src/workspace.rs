//! Application state shared by the device bar, canvas, inspector, and
//! footer. It does not depend on an egui context, so the rules are testable.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::color::{self, Adjustments, Setting};
use crate::crop::{Field, Preset};
use crate::crop_set::{self, CropSet, Selected};
use crate::edit::{self, Edits, Orientation, PixelRect};
use crate::export::{self, ExportSettings, Scope};
use crate::extract;
use crate::prefs::{self, DeviceRef, InputPrefs, Prefs, ThemeMode};
use crate::scanner::{
    Area, Capabilities, DeviceSummary, Event, JobId, JobKind, JobOutcome, LiveScan, Phase,
    PreviewDpi, Progress, ScanError, ScanImage, Scanner, Settings,
};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// What a job's status line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusPhase {
    Device(Phase),
    ProcessingCrops,
    SavingFiles,
}

impl StatusPhase {
    pub fn label(self) -> &'static str {
        match self {
            StatusPhase::Device(phase) => phase.label(),
            StatusPhase::ProcessingCrops => "Processing crops",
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
    Calibrate,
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
        // A calibration press cannot be interrupted.
        self.job.is_some() && !self.cancelling && self.action != Action::Calibrate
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

/// Raster pixels requested on each side of a Scan that is cut afterwards.
/// Backends may deliver fewer pixels per line than the area predicts: the
/// genesys G4050 rounds the line down to a multiple of 16 (issue #1).
const CUT_MARGIN_PX: f64 = 32.0;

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
    /// The item as shown and exported: `original` with its edits.
    pub image: Arc<ScanImage>,
    /// The acquired (or extracted) samples, never modified.
    pub original: Arc<ScanImage>,
    /// The area a crop edit can reach: the main crop for a sub-crop, else
    /// the original itself. Shared by every item of one pass.
    pub frame: Arc<ScanImage>,
    /// Where `original` lies in `frame`.
    pub origin: PixelRect,
    pub edits: Edits,
    pub adjust: Adjustments,
    /// Changes with the adjustments and edits, for texture caching.
    pub revision: u64,
    /// The last file this item was exported to.
    pub saved_to: Option<PathBuf>,
    /// Exported, and unchanged since.
    pub exported: bool,
}

impl Capture {
    fn new(id: u64, original: Arc<ScanImage>, frame: Option<(Arc<ScanImage>, PixelRect)>) -> Self {
        let (frame, origin) = frame.unwrap_or_else(|| {
            let full = PixelRect::full(original.width, original.height);
            (Arc::clone(&original), full)
        });
        Self {
            id,
            image: Arc::clone(&original),
            original,
            frame,
            origin,
            edits: Edits {
                crop: origin,
                angle: 0.0,
                orientation: Orientation::default(),
            },
            adjust: Adjustments::default(),
            revision: 0,
            saved_to: None,
            exported: false,
        }
    }

    /// Whether the item differs from what was captured.
    pub fn is_edited(&self) -> bool {
        self.edits.crop != self.origin
            || self.edits.angle != 0.0
            || !self.edits.orientation.is_identity()
    }

    /// Renders `image` from the original or the frame, and the edits.
    fn render(&self) -> Arc<ScanImage> {
        let orientation = self.edits.orientation;
        let cropped = if self.edits.crop == self.origin && self.edits.angle == 0.0 {
            // Unchanged crop: the original, exactly as extracted.
            if orientation.is_identity() {
                return Arc::clone(&self.original);
            }
            return Arc::new(edit::orient(&self.original, orientation));
        } else {
            edit::crop_rotated(&self.frame, self.edits.crop, self.edits.angle)
        };
        Arc::new(edit::orient(&cropped, orientation))
    }
}

/// A crop edit in progress on a captured item.
#[derive(Debug, Clone)]
pub struct PostCrop {
    pub id: u64,
    /// The item's frame with the item's orientation, as the canvas shows it.
    pub frame: Arc<ScanImage>,
    pub orientation: Orientation,
    /// The crop being edited, in unoriented frame pixels, before `angle`.
    pub draft: PixelRect,
    /// Degrees, clockwise in the unoriented frame.
    pub angle: f64,
    /// Changes with `frame`, for texture caching.
    pub revision: u64,
}

impl PostCrop {
    /// The draft as the canvas shows it, in `frame` pixels.
    pub fn shown_draft(&self) -> PixelRect {
        let (w, h) = self.orientation.size(self.frame.width, self.frame.height);
        self.orientation.map_rect(self.draft, w, h)
    }

    /// The draft's angle as the canvas shows it: a mirror reverses it.
    pub fn shown_angle(&self) -> f64 {
        if self.orientation.mirrored {
            -self.angle
        } else {
            self.angle
        }
    }

    /// Whether the turned draft stays on the frame, so it can be applied.
    pub fn fits(&self) -> bool {
        let (w, h) = self.orientation.size(self.frame.width, self.frame.height);
        edit::crop_fits(self.draft, self.angle, w, h)
    }
}

/// Whether the export settings match a saved profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileState {
    None,
    Applied {
        id: String,
        name: String,
    },
    /// Edited after applying the profile.
    Custom {
        id: String,
        name: String,
    },
}

enum ExportMessage {
    Progress(usize, usize),
    Done(export::BatchReport),
}

/// What a primary drag on the preview does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CropTool {
    /// Select, move, resize, and rotate existing crops, or draw a new main
    /// crop where a drag moves none.
    #[default]
    Select,
    /// Draw a sub-crop inside the main crop, then return to Select.
    AddSubCrop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Preview,
    Captured,
}

pub struct LiveImage {
    pub scan: LiveScan,
    pub view: View,
    pub revision: u64,
}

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
    pub crop: Option<CropSet>,
    pub crop_preset: Preset,
    pub crop_tool: CropTool,

    pub job: Option<JobStatus>,
    pub live_image: Option<LiveImage>,
    pub session: Vec<Capture>,
    /// The item the canvas shows.
    pub selected: Option<u64>,
    /// Further items selected with Shift or Ctrl; rotate and flip apply to
    /// them along with `selected`.
    pub also_selected: Vec<u64>,
    /// Where a Shift range starts.
    anchor: Option<u64>,
    pub view: View,
    pub notice: Option<Notice>,
    pub base_folder: PathBuf,
    pub export: ExportSettings,
    applied_profile: Option<String>,
    /// Adjustments for the Preview view; new captures start from them.
    pub preview_adjust: Adjustments,
    pub preview_adjust_revision: u64,
    /// The crop edit open on a captured item.
    pub post_crop: Option<PostCrop>,

    next_revision: u64,
    next_capture: u64,
    export_results: Option<Receiver<ExportMessage>>,
    /// The crop set of the running Scan, when its output needs extraction.
    scan_crops: Option<CropSet>,
    extraction: Option<Receiver<Result<Extracted, ExtractFailure>>>,
}

/// Images cut from one pass, each with the frame a later crop can reach.
type Extracted = Vec<(ScanImage, Option<(Arc<ScanImage>, PixelRect)>)>;
/// A failed cut gives back the uncut acquisition, so the scan is kept.
type ExtractFailure = (extract::ExtractError, Arc<ScanImage>);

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
            crop_tool: CropTool::Select,
            job: None,
            live_image: None,
            session: Vec::new(),
            selected: None,
            also_selected: Vec::new(),
            anchor: None,
            view: View::Preview,
            notice: None,
            base_folder,
            export: ExportSettings::default(),
            applied_profile: None,
            preview_adjust: Adjustments::default(),
            preview_adjust_revision: 0,
            post_crop: None,
            next_revision: 0,
            next_capture: 0,
            export_results: None,
            scan_crops: None,
            extraction: None,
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
        self.device_ready() && !self.is_busy() && self.capture_blocker().is_none()
    }

    /// Why Scan is unavailable for the current crop, if it is.
    pub fn capture_blocker(&self) -> Option<String> {
        let (crops, bounds) = (self.crop.as_ref()?, self.bounds()?);
        crops.capture_blocker(bounds)
    }

    /// Sub-crops and rotation apply to transparency sources.
    pub fn sub_crops_enabled(&self) -> bool {
        crop_set::is_transparency(
            self.device
                .as_ref()
                .and_then(|d| d.settings.source.as_deref()),
        )
    }

    /// The main crop's own rectangle (unrotated), in source mm.
    pub fn crop_area(&self) -> Option<Area> {
        self.crop.as_ref().map(|c| c.main)
    }

    pub fn can_save(&self) -> bool {
        !self.is_busy() && !self.export_items().is_empty() && self.export.validate().is_ok()
    }

    /// The items Export writes, in session order.
    pub fn export_items(&self) -> Vec<&Capture> {
        if self.export.format.whole_session() || self.export.scope == Scope::All {
            self.session.iter().collect()
        } else {
            self.selected_capture().into_iter().collect()
        }
    }

    /// Captures not exported since they were captured or last adjusted.
    pub fn unexported_count(&self) -> usize {
        self.session.iter().filter(|c| !c.exported).count()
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

    /// The area to request for the next Scan: [`Self::scan_area`], plus
    /// [`CUT_MARGIN_PX`] on each side inside the source when the result is
    /// cut afterwards.
    fn capture_area(&self) -> Option<Area> {
        let area = self.scan_area()?;
        let dpi = self.device.as_ref().and_then(|d| d.settings.resolution);
        let (Some(_), Some(bounds), Some(dpi)) = (&self.scan_crops, self.bounds(), dpi) else {
            return Some(area);
        };
        if dpi <= 0.0 {
            return Some(area);
        }
        let margin = CUT_MARGIN_PX * 25.4 / dpi;
        let x0 = (area.x - margin).max(bounds.x);
        let y0 = (area.y - margin).max(bounds.y);
        let x1 = (area.x + area.width + margin).min(bounds.x + bounds.width);
        let y1 = (area.y + area.height + margin).min(bounds.y + bounds.height);
        Some(Area {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }

    /// The area the next Scan acquires.
    pub fn scan_area(&self) -> Option<Area> {
        self.crop
            .as_ref()
            .map(CropSet::bounds)
            .or_else(|| self.bounds())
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
            log::warn!("could not save preferences to {}: {error}", path.display());
            self.notice = Some(Notice {
                level: NoticeLevel::Warning,
                text: format!("Could not save preferences: {error}"),
            });
        }
    }

    // ----- crop -------------------------------------------------------------

    /// Replaces the main crop with an axis-aligned rectangle, as drawn.
    /// Sub-crops keep their local geometry and may end up outside.
    pub fn set_crop(&mut self, area: Area) {
        let Some(bounds) = self.bounds() else { return };
        let area = crate::crop::clamp(area, bounds);
        match &mut self.crop {
            Some(crops) => {
                crops.main = area;
                crops.angle = 0.0;
                crops.selected = Selected::Main;
            }
            None => self.crop = Some(CropSet::new(area)),
        }
        self.crop_preset = Preset::Manual;
    }

    /// Applies an edit to the crop set with the source bounds.
    pub fn edit_crop(&mut self, edit: impl FnOnce(&mut CropSet, Area)) {
        let Some(bounds) = self.bounds() else { return };
        let crops = self.crop.get_or_insert_with(|| CropSet::new(bounds));
        edit(crops, bounds);
        self.crop_preset = Preset::Manual;
    }

    pub fn apply_preset(&mut self, preset: Preset) {
        let Some(bounds) = self.bounds() else { return };
        if !preset.fits(bounds) {
            return;
        }
        let current = self.crop_area().unwrap_or(bounds);
        let area = preset.apply(current, bounds);
        self.set_crop(area);
        self.crop_preset = preset;
    }

    pub fn nudge_crop(&mut self, dx: i8, dy: i8, large: bool) {
        if self.crop.is_some() {
            self.edit_crop(|crops, bounds| crops.nudge(dx, dy, large, bounds));
        }
    }

    /// A committed numeric edit of the selected crop.
    pub fn crop_field(&mut self, field: Field, value: f64) {
        self.edit_crop(|crops, bounds| crops.set_field(field, value, bounds));
    }

    /// Adds a sub-crop in the main crop's local mm and selects it.
    pub fn add_sub_crop(&mut self, local: Area) {
        if self.sub_crops_enabled() {
            self.edit_crop(|crops, _| {
                crops.add_sub(local);
            });
        }
    }

    pub fn remove_selected_sub_crop(&mut self) {
        if let Some(crops) = &mut self.crop
            && let Selected::Sub(id) = crops.selected
        {
            crops.remove_sub(id);
        }
    }

    pub fn select_crop(&mut self, selected: Selected) {
        if let Some(crops) = &mut self.crop {
            crops.selected = selected;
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
        let bounds = self.bounds();
        match (&mut self.crop, bounds) {
            (Some(crops), Some(bounds)) => crops.move_main(0.0, 0.0, bounds),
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
        // One acquisition of the main crop's bounds; sub-crops are cut from it.
        self.scan_crops = self.crop.clone().filter(CropSet::needs_extraction);
        let area = self.capture_area();
        let acquiring = area.map_or_else(|| "the current area".into(), |a| a.to_string());
        if let Some(crops) = &self.crop {
            log::info!(
                "scan requested: main crop {}, angle {}°, {} sub-crop(s), acquiring {acquiring}",
                crops.main,
                crops.angle,
                crops.subs.len(),
            );
        } else {
            log::info!("scan requested: no crop, acquiring {acquiring}");
        }
        let job = self.scanner.capture(area);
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
            && status.can_cancel()
        {
            status.cancelling = true;
            status.phase = StatusPhase::Device(Phase::Cancelling);
            self.live_image = None;
            self.scanner.cancel(job);
        }
    }

    /// Exports with the current settings, off the UI thread.
    pub fn request_export(&mut self) -> bool {
        if !self.can_save() {
            return false;
        }
        let items: Vec<export::Item> = self
            .export_items()
            .into_iter()
            .map(|c| export::Item {
                id: c.id,
                image: Arc::clone(&c.image),
                adjust: c.adjust,
            })
            .collect();
        let settings = self.export.clone();
        let base = self.base_folder.clone();
        let (tx, rx) = mpsc::channel();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let date = chrono::Local::now().date_naive();
            let wake = || {
                if let Some(waker) = &waker {
                    waker();
                }
            };
            let report = export::run(&items, &settings, &base, date, |done, total| {
                let _ = tx.send(ExportMessage::Progress(done, total));
                wake();
            });
            let _ = tx.send(ExportMessage::Done(report));
            wake();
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

    fn finish_export(&mut self, report: export::BatchReport) {
        self.job = None;
        for (id, path) in &report.saved {
            if let Some(capture) = self.session.iter_mut().find(|c| c.id == *id) {
                capture.saved_to = Some(path.clone());
                capture.exported = true;
            }
        }
        let saved = report.files.len();
        match &report.failure {
            None => log::info!("export saved {saved} file(s)"),
            Some(error) => log::error!(
                "export saved {saved} of {} file(s), then failed: {error}",
                report.total_files
            ),
        }
        let place = |files: &[PathBuf]| match files {
            [one] => one.display().to_string(),
            _ => files
                .first()
                .and_then(|f| f.parent())
                .map_or_else(String::new, |d| format!("in {}", d.display())),
        };
        self.notice = Some(match (&report.failure, saved) {
            (None, 1) => Notice {
                level: NoticeLevel::Info,
                text: format!("Saved {}", place(&report.files)),
            },
            (None, n) => Notice {
                level: NoticeLevel::Info,
                text: format!("Saved {n} files {}", place(&report.files)),
            },
            (Some(error), 0) => Notice {
                level: NoticeLevel::Error,
                text: format!("Nothing was saved. Could not save {error}"),
            },
            (Some(error), n) => Notice {
                level: NoticeLevel::Error,
                text: format!(
                    "Saved {n} of {} files {}, then could not save {error}",
                    report.total_files,
                    place(&report.files)
                ),
            },
        });
    }

    pub fn theme(&self) -> ThemeMode {
        self.prefs.theme
    }

    pub fn set_theme(&mut self, theme: ThemeMode) {
        if self.prefs.theme != theme {
            self.prefs.theme = theme;
            self.save_prefs();
        }
    }

    pub fn set_base_folder(&mut self, folder: PathBuf) {
        if self.base_folder != folder {
            self.base_folder = folder.clone();
            self.prefs.base_folder = Some(folder);
            self.save_prefs();
        }
    }

    /// Shows and selects one item, dropping any other selection.
    pub fn select_capture(&mut self, id: u64) {
        if self.session.iter().any(|c| c.id == id) {
            self.selected = Some(id);
            self.also_selected.clear();
            self.anchor = Some(id);
            self.view = View::Captured;
        }
    }

    /// Shift-click: selects every item from the anchor to `id` and shows `id`.
    pub fn select_range(&mut self, id: u64) {
        let Some(to) = self.position(id) else { return };
        let from = self
            .anchor
            .or(self.selected)
            .and_then(|a| self.position(a))
            .unwrap_or(to);
        let (lo, hi) = (from.min(to), from.max(to));
        self.also_selected = self.session[lo..=hi]
            .iter()
            .map(|c| c.id)
            .filter(|c| *c != id)
            .collect();
        self.selected = Some(id);
        self.view = View::Captured;
    }

    /// Ctrl-click: adds `id` to the selection and shows it, or takes it out.
    /// The last selected item stays selected.
    pub fn toggle_selected(&mut self, id: u64) {
        if !self.session.iter().any(|c| c.id == id) {
            return;
        }
        self.view = View::Captured;
        if self.selected == Some(id) {
            if let Some(next) = self.selected_ids().into_iter().find(|c| *c != id) {
                self.also_selected.retain(|c| *c != next);
                self.selected = Some(next);
            }
        } else if self.also_selected.contains(&id) {
            self.also_selected.retain(|c| *c != id);
        } else {
            if let Some(current) = self.selected {
                self.also_selected.push(current);
            }
            self.selected = Some(id);
        }
        self.anchor = Some(id);
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected == Some(id) || self.also_selected.contains(&id)
    }

    /// Every selected item, in session order.
    pub fn selected_ids(&self) -> Vec<u64> {
        self.session
            .iter()
            .map(|c| c.id)
            .filter(|id| self.is_selected(*id))
            .collect()
    }

    // ----- session ------------------------------------------------------------

    fn position(&self, id: u64) -> Option<usize> {
        self.session.iter().position(|c| c.id == id)
    }

    /// Moves a capture by `delta` places; returns whether it moved.
    pub fn move_capture(&mut self, id: u64, delta: isize) -> bool {
        let Some(from) = self.position(id) else {
            return false;
        };
        let to = from as isize + delta;
        if to < 0 || to as usize >= self.session.len() || delta == 0 {
            return false;
        }
        let capture = self.session.remove(from);
        self.session.insert(to as usize, capture);
        true
    }

    /// Removes a capture and selects its neighbour.
    pub fn remove_capture(&mut self, id: u64) {
        let Some(index) = self.position(id) else {
            return;
        };
        if self.export_results.is_some() {
            return;
        }
        self.session.remove(index);
        if self.selected == Some(id) {
            self.selected = self
                .session
                .get(index)
                .or_else(|| self.session.last())
                .map(|c| c.id);
        }
        self.also_selected.retain(|c| *c != id);
        if self.anchor == Some(id) {
            self.anchor = self.selected;
        }
        if self.session.is_empty() {
            self.view = View::Preview;
        }
        self.check_post_crop();
    }

    /// Selects the capture `delta` places from the selected one.
    pub fn select_neighbour(&mut self, delta: isize) {
        let index = self.selected.and_then(|id| self.position(id)).unwrap_or(0) as isize;
        let target = (index + delta).clamp(0, self.session.len() as isize - 1);
        if let Some(capture) = self.session.get(target as usize) {
            let id = capture.id;
            self.select_capture(id);
        }
    }

    /// Clears the session. The UI confirms first when it has captures.
    pub fn new_session(&mut self) {
        if self.export_results.is_some() || self.extraction.is_some() {
            return;
        }
        self.session.clear();
        self.selected = None;
        self.also_selected.clear();
        self.anchor = None;
        self.view = View::Preview;
        self.notice = None;
        self.post_crop = None;
    }

    // ----- calibration --------------------------------------------------------

    /// Whether the open scanner's driver can calibrate without a scan.
    pub fn calibration_supported(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|d| d.capabilities.calibrate)
    }

    pub fn can_calibrate(&self) -> bool {
        self.can_change_input() && self.calibration_supported()
    }

    /// Calibrates for the current source, mode, and resolution.
    pub fn request_calibrate(&mut self) -> bool {
        if !self.can_calibrate() {
            return false;
        }
        let job = self.scanner.calibrate();
        self.job = Some(JobStatus::new(
            Action::Calibrate,
            Some(job),
            StatusPhase::Device(Phase::Calibrating),
        ));
        self.notice = None;
        true
    }

    fn calibrated_notice(&self) -> Notice {
        let settings = self.device.as_ref().map(|d| &d.settings);
        let what = match (
            settings.and_then(|s| s.source.as_deref()),
            settings.and_then(|s| s.resolution),
        ) {
            (Some(source), Some(dpi)) => format!(" for {source} at {dpi:.0} dpi"),
            (None, Some(dpi)) => format!(" at {dpi:.0} dpi"),
            (Some(source), None) => format!(" for {source}"),
            (None, None) => String::new(),
        };
        Notice {
            level: NoticeLevel::Info,
            text: format!("Calibrated{what}."),
        }
    }

    // ----- item edits ---------------------------------------------------------

    /// Items can be edited except while an export reads them.
    pub fn can_edit_items(&self) -> bool {
        self.export_results.is_none()
    }

    fn update_edits(&mut self, id: u64, change: impl Fn(&Capture) -> Edits + Sync) -> bool {
        self.update_many(&[id], change)
    }

    /// Changes the edits of several items, rendering them in parallel.
    /// Returns whether any changed.
    fn update_many(&mut self, ids: &[u64], change: impl Fn(&Capture) -> Edits + Sync) -> bool {
        if !self.can_edit_items() {
            return false;
        }
        let mut changed: Vec<&mut Capture> = self
            .session
            .iter_mut()
            .filter(|c| ids.contains(&c.id))
            .filter_map(|c| {
                let edits = change(c);
                (edits != c.edits).then(|| {
                    c.edits = edits;
                    c
                })
            })
            .collect();
        if changed.is_empty() {
            return false;
        }
        std::thread::scope(|scope| {
            for capture in &mut changed {
                scope.spawn(move || capture.image = capture.render());
            }
        });
        for capture in changed {
            capture.revision += 1;
            capture.exported = false;
        }
        self.sync_post_crop();
        true
    }

    /// Turns the item a quarter turn: `[` turns left, `]` turns right.
    pub fn rotate_item(&mut self, id: u64, clockwise: bool) -> bool {
        self.update_edits(id, |c| Edits {
            orientation: c.edits.orientation.rotated(clockwise),
            ..c.edits
        })
    }

    /// Mirrors the item as shown, left to right or top to bottom.
    pub fn flip_item(&mut self, id: u64, horizontal: bool) -> bool {
        self.update_edits(id, |c| {
            let o = c.edits.orientation;
            Edits {
                orientation: if horizontal {
                    o.flipped_horizontally()
                } else {
                    o.flipped_vertically()
                },
                ..c.edits
            }
        })
    }

    /// Turns every selected item a quarter turn.
    pub fn rotate_selected(&mut self, clockwise: bool) -> bool {
        let ids = self.selected_ids();
        self.update_many(&ids, |c| Edits {
            orientation: c.edits.orientation.rotated(clockwise),
            ..c.edits
        })
    }

    /// Mirrors every selected item left to right.
    pub fn flip_selected(&mut self) -> bool {
        let ids = self.selected_ids();
        self.update_many(&ids, |c| Edits {
            orientation: c.edits.orientation.flipped_horizontally(),
            ..c.edits
        })
    }

    /// Returns every selected item to what was captured. Colour is kept.
    pub fn reset_selected_edits(&mut self) -> bool {
        let ids = self.selected_ids();
        self.update_many(&ids, |c| Edits {
            crop: c.origin,
            angle: 0.0,
            orientation: Orientation::default(),
        })
    }

    /// Crop edits one item at a time.
    pub fn can_crop_selected(&self) -> bool {
        self.view == View::Captured
            && self.selected.is_some()
            && self.also_selected.is_empty()
            && self.can_edit_items()
    }

    /// Sets the item's crop, in its frame's pixels, turned by `angle`
    /// degrees about its centre. A turned crop must stay on the frame.
    pub fn crop_item(&mut self, id: u64, rect: PixelRect, angle: f64) -> bool {
        self.update_edits(id, |c| {
            let crop = rect.clamp_to(c.frame.width, c.frame.height);
            let fits = edit::crop_fits(crop, angle, c.frame.width, c.frame.height);
            if !fits {
                return c.edits;
            }
            Edits {
                crop,
                angle: if angle.abs() < 1e-6 { 0.0 } else { angle },
                ..c.edits
            }
        })
    }

    /// Returns the item to what was captured. Colour is kept.
    pub fn reset_item_edits(&mut self, id: u64) -> bool {
        self.update_edits(id, |c| Edits {
            crop: c.origin,
            angle: 0.0,
            orientation: Orientation::default(),
        })
    }

    /// Opens a crop edit on the selected item.
    pub fn begin_post_crop(&mut self) -> bool {
        if !self.can_crop_selected() {
            return false;
        }
        let Some(capture) = self.selected_capture() else {
            return false;
        };
        let (id, draft, angle) = (capture.id, capture.edits.crop, capture.edits.angle);
        self.post_crop = None;
        self.sync_post_crop_for(id, draft, angle);
        self.post_crop.is_some()
    }

    /// Re-renders the open crop edit's frame after the item changed.
    fn sync_post_crop(&mut self) {
        if let Some(post) = &self.post_crop {
            let (id, draft, angle) = (post.id, post.draft, post.angle);
            self.sync_post_crop_for(id, draft, angle);
        }
    }

    fn sync_post_crop_for(&mut self, id: u64, draft: PixelRect, angle: f64) {
        let Some(capture) = self.session.iter().find(|c| c.id == id) else {
            self.post_crop = None;
            return;
        };
        let orientation = capture.edits.orientation;
        if let Some(post) = &mut self.post_crop
            && post.id == id
            && post.orientation == orientation
        {
            post.draft = draft;
            post.angle = angle;
            return;
        }
        self.next_revision += 1;
        self.post_crop = Some(PostCrop {
            id,
            frame: Arc::new(edit::orient(&capture.frame, orientation)),
            orientation,
            draft,
            angle,
            revision: self.next_revision,
        });
    }

    /// Moves the draft crop, given as the canvas shows it: a rectangle and
    /// the degrees it is turned clockwise about its centre.
    pub fn set_post_crop_draft(&mut self, shown: PixelRect, shown_angle: f64) {
        if let Some(post) = &mut self.post_crop {
            post.angle = if post.orientation.mirrored {
                -shown_angle
            } else {
                shown_angle
            };
            let (fw, fh) = (post.frame.width, post.frame.height);
            // Quarter turns only swap the sides, so this is the unoriented size.
            let (w, h) = post.orientation.size(fw, fh);
            post.draft = post
                .orientation
                .unmap_rect(shown.clamp_to(fw, fh), w, h)
                .clamp_to(w, h);
        }
    }

    /// Puts the draft back on the item's captured crop.
    pub fn reset_post_crop_draft(&mut self) {
        if let Some(post) = &mut self.post_crop
            && let Some(capture) = self.session.iter().find(|c| c.id == post.id)
        {
            post.draft = capture.origin;
            post.angle = 0.0;
        }
    }

    /// Applies the draft crop and closes the crop edit. A turned crop that
    /// leaves the frame stays open instead.
    pub fn apply_post_crop(&mut self) -> bool {
        match &self.post_crop {
            Some(post) if post.fits() => {
                let (id, draft, angle) = (post.id, post.draft, post.angle);
                self.post_crop = None;
                self.crop_item(id, draft, angle);
                true
            }
            _ => false,
        }
    }

    pub fn cancel_post_crop(&mut self) {
        self.post_crop = None;
    }

    /// Closes a crop edit whose item is no longer shown.
    fn check_post_crop(&mut self) {
        let shown = self.view == View::Captured && self.selected.is_some();
        if let Some(post) = &self.post_crop
            && (!shown || self.selected != Some(post.id) || !self.can_edit_items())
        {
            self.post_crop = None;
        }
    }

    // ----- colour -------------------------------------------------------------

    /// The channel count of the image the Color pane edits.
    pub fn adjust_channels(&self) -> Option<u8> {
        match self.view {
            View::Captured => self.selected_capture().map(|c| c.image.channels),
            View::Preview => self.preview.as_ref().map(|p| p.image.channels),
        }
    }

    /// The adjustments of the image in the active view.
    pub fn active_adjust(&self) -> Adjustments {
        match (self.view, self.selected_capture()) {
            (View::Captured, Some(capture)) => capture.adjust,
            _ => self.preview_adjust,
        }
    }

    fn replace_adjust(&mut self, adjust: Adjustments) {
        let view = self.view;
        let selected = self.selected;
        match (
            view,
            selected.and_then(|id| self.session.iter_mut().find(|c| c.id == id)),
        ) {
            (View::Captured, Some(capture)) => {
                if capture.adjust != adjust {
                    capture.adjust = adjust;
                    capture.revision += 1;
                    capture.exported = false;
                }
            }
            _ => {
                if self.preview_adjust != adjust {
                    self.preview_adjust = adjust;
                    self.preview_adjust_revision += 1;
                }
            }
        }
    }

    /// Commits a typed value; rejected values leave the setting unchanged.
    pub fn commit_adjust(&mut self, setting: Setting, value: f64) -> Result<(), String> {
        let mut adjust = self.active_adjust();
        adjust.set(setting, value)?;
        self.replace_adjust(adjust);
        Ok(())
    }

    /// A slider drag or arrow key: clamped into the valid range.
    pub fn drag_adjust(&mut self, setting: Setting, value: f64) {
        let mut adjust = self.active_adjust();
        adjust.set_clamped(setting, value);
        self.replace_adjust(adjust);
    }

    pub fn reset_adjust(&mut self) {
        self.replace_adjust(Adjustments::default());
    }

    /// Black and white points from the selected item, or from the preview
    /// inside the crop.
    pub fn auto_levels(&mut self) {
        let current = self.active_adjust();
        let adjust = match (self.view, self.selected_capture(), &self.preview) {
            (View::Captured, Some(capture), _) => {
                color::auto_levels(&capture.image, None, &current)
            }
            (View::Preview, _, Some(preview)) => {
                let image = &preview.image;
                let region = match (image.area, self.scan_area()) {
                    (Some(acquired), Some(crop)) if image.dpi > 0.0 => {
                        let px = image.dpi / 25.4;
                        let x = ((crop.x - acquired.x) * px).max(0.0) as u32;
                        let y = ((crop.y - acquired.y) * px).max(0.0) as u32;
                        Some((
                            x,
                            y,
                            (crop.width * px).ceil() as u32,
                            (crop.height * px).ceil() as u32,
                        ))
                    }
                    _ => None,
                };
                color::auto_levels(image, region, &current)
            }
            _ => return,
        };
        self.replace_adjust(adjust);
    }

    // ----- export settings and profiles ------------------------------------------

    pub fn profiles(&self) -> &[prefs::ExportProfile] {
        &self.prefs.profiles
    }

    pub fn profile_state(&self) -> ProfileState {
        let Some(profile) = self
            .applied_profile
            .as_deref()
            .and_then(|id| self.prefs.profile(id))
        else {
            return ProfileState::None;
        };
        let (id, name) = (profile.id.clone(), profile.name.clone());
        if profile.settings == self.export {
            ProfileState::Applied { id, name }
        } else {
            ProfileState::Custom { id, name }
        }
    }

    fn profile_result<T>(&mut self, result: Result<T, String>) -> Result<T, String> {
        if result.is_ok() {
            self.save_prefs();
        }
        result
    }

    /// Saves the current settings as a new profile and applies it.
    pub fn save_profile(&mut self, name: &str) -> Result<(), String> {
        let result = self.prefs.add_profile(name, self.export.clone());
        let id = self.profile_result(result)?;
        self.applied_profile = Some(id);
        Ok(())
    }

    /// Applies a profile's settings; the base folder stays as it is.
    pub fn apply_profile(&mut self, id: &str) {
        if let Some(profile) = self.prefs.profile(id) {
            self.export = profile.settings.clone();
            self.applied_profile = Some(id.to_owned());
        }
    }

    /// Stores the current settings in the applied profile.
    pub fn update_profile(&mut self) -> Result<(), String> {
        let id = self
            .applied_profile
            .clone()
            .ok_or("No profile is applied.")?;
        let result = self.prefs.update_profile(&id, self.export.clone());
        self.profile_result(result)
    }

    pub fn rename_profile(&mut self, id: &str, name: &str) -> Result<(), String> {
        let result = self.prefs.rename_profile(id, name);
        self.profile_result(result)
    }

    pub fn delete_profile(&mut self, id: &str) {
        if self.prefs.delete_profile(id) {
            if self.applied_profile.as_deref() == Some(id) {
                self.applied_profile = None;
            }
            self.save_prefs();
        }
    }

    /// For tests: the preferences as they would be saved.
    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    // ----- events -----------------------------------------------------------

    /// Applies every pending worker and export event.
    pub fn poll(&mut self) {
        while let Some(event) = self.scanner.try_recv() {
            self.apply(event);
        }
        if let Some((job, scan)) = self.scanner.take_live_scan()
            && let Some(status) = &self.job
            && status.job == Some(job)
            && !status.cancelling
        {
            let view = match status.action {
                Action::Preview => View::Preview,
                Action::Scan => View::Captured,
                Action::Export | Action::Calibrate => {
                    unreachable!("only previews and scans stream images")
                }
            };
            self.next_revision += 1;
            self.live_image = Some(LiveImage {
                scan,
                view,
                revision: self.next_revision,
            });
        }
        self.poll_extraction();
        self.check_post_crop();
        while let Some(rx) = &self.export_results
            && let Ok(message) = rx.try_recv()
        {
            match message {
                ExportMessage::Progress(done, total) => {
                    if let Some(status) = &mut self.job
                        && total > 1
                    {
                        status.progress = Progress::Fraction(done as f32 / total as f32);
                    }
                }
                ExportMessage::Done(report) => {
                    self.export_results = None;
                    self.finish_export(report);
                }
            }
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
                            self.crop = self.bounds().map(CropSet::new);
                            self.crop_preset = Preset::FullArea;
                        }
                        self.view = View::Preview;
                    }
                    JobKind::Capture => {
                        if let Some(crops) = self.scan_crops.take() {
                            self.start_extraction(image, crops);
                            return;
                        }
                        self.push_capture(image, None);
                    }
                }
            }
            Event::JobFinished { job, outcome } => {
                if !self.is_current(job) {
                    return;
                }
                self.scan_crops = None;
                if self.extraction.is_some()
                    && outcome == JobOutcome::Completed
                    && let Some(status) = &mut self.job
                {
                    // The scanner is done; the crops are still being cut.
                    status.job = None;
                    status.phase = StatusPhase::ProcessingCrops;
                    status.progress = Progress::Indeterminate;
                    return;
                }
                let action = self.job.take().map(|j| j.action);
                self.live_image = None;
                match outcome {
                    JobOutcome::Completed if action == Some(Action::Calibrate) => {
                        self.notice = Some(self.calibrated_notice());
                    }
                    JobOutcome::Completed => {}
                    JobOutcome::Cancelled => {
                        self.notice = Some(Notice {
                            level: NoticeLevel::Info,
                            text: "Cancelled. Earlier previews and captures are unchanged.".into(),
                        });
                    }
                    JobOutcome::Failed(error) if action == Some(Action::Calibrate) => {
                        self.error("Calibration failed", &error)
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

    fn push_capture(&mut self, image: Arc<ScanImage>, frame: Option<(Arc<ScanImage>, PixelRect)>) {
        self.next_capture += 1;
        self.session.push(Capture {
            adjust: self.preview_adjust,
            ..Capture::new(self.next_capture, image, frame)
        });
        self.selected = Some(self.next_capture);
        self.also_selected.clear();
        self.anchor = self.selected;
        self.view = View::Captured;
    }

    /// Cuts the sub-crops from `raster` off the UI thread.
    fn start_extraction(&mut self, raster: Arc<ScanImage>, crops: CropSet) {
        log::info!(
            "cutting {} output(s) from {} x {} px at {} dpi, acquired {}",
            crops.outputs().len(),
            raster.width,
            raster.height,
            raster.dpi,
            raster
                .area
                .map_or_else(|| "unknown".into(), |a| a.to_string()),
        );
        let (tx, rx) = mpsc::channel();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let result = extract_with_frames(&raster, &crops).map_err(|error| (error, raster));
            let _ = tx.send(result);
            if let Some(waker) = waker {
                waker();
            }
        });
        self.extraction = Some(rx);
        if let Some(status) = &mut self.job {
            status.phase = StatusPhase::ProcessingCrops;
            status.progress = Progress::Indeterminate;
        }
    }

    /// Appends every extracted image at once, or only the uncut scan on
    /// failure.
    fn poll_extraction(&mut self) {
        let Some(rx) = &self.extraction else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.extraction = None;
        self.live_image = None;
        let scanner_done = self.job.as_ref().is_some_and(|j| j.job.is_none());
        match result {
            Ok(images) => {
                log::info!("cut {} image(s)", images.len());
                for (image, frame) in images {
                    self.push_capture(Arc::new(image), frame);
                }
            }
            Err((error, raster)) => {
                log::error!("could not cut the scan, keeping it uncut: {error}");
                self.push_capture(raster, None);
                self.notice = Some(Notice {
                    level: NoticeLevel::Warning,
                    text: format!("Could not cut the scan: {error}. Added the uncut scan instead."),
                });
            }
        }
        if scanner_done {
            self.job = None;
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
        log::error!("{context}: {error}");
        self.notice = Some(Notice {
            level: NoticeLevel::Error,
            text: format!("{context}: {error}."),
        });
    }
}

/// Extracts every output of `crops`. With sub-crops, also extracts the
/// whole main crop once, so each item can later be re-cropped inside it.
fn extract_with_frames(
    raster: &ScanImage,
    crops: &CropSet,
) -> Result<Extracted, extract::ExtractError> {
    let images = extract::extract(raster, crops)?;
    let frame = if crops.subs.is_empty() {
        None
    } else {
        let mut main = crops.clone();
        main.subs.clear();
        extract::extract(raster, &main)
            .ok()
            .and_then(|mut v| v.pop())
            .map(Arc::new)
    };
    let px_per_mm = raster.dpi / 25.4;
    Ok(images
        .into_iter()
        .zip(crops.outputs())
        .map(|(image, local)| {
            let framed = frame.as_ref().map(|frame| {
                let origin = PixelRect {
                    x: (local.x * px_per_mm).round().max(0.0) as u32,
                    y: (local.y * px_per_mm).round().max(0.0) as u32,
                    width: image.width,
                    height: image.height,
                }
                .clamp_to(frame.width, frame.height);
                (Arc::clone(frame), origin)
            });
            (image, framed)
        })
        .collect())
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
        assert_eq!(
            ws.crop_area(),
            ws.bounds(),
            "first preview starts at Full area"
        );
        ws.set_crop(Area {
            x: 10.0,
            y: 10.0,
            width: 50.0,
            height: 60.0,
        });
        let edited = ws.crop_area();

        // Capture dpi and depth keep the preview and crop.
        ws.set_resolution(300.0);
        ws.set_depth(16);
        settle(&mut ws);
        assert!(ws.preview.is_some());
        assert_eq!(ws.crop_area(), edited);

        // Retaking the preview keeps manual geometry and adds no page.
        preview(&mut ws);
        assert_eq!(ws.crop_area(), edited);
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
        assert!(ws.request_export());
        assert_eq!(ws.job.as_ref().unwrap().phase, StatusPhase::SavingFiles);
        pump(&mut ws, |ws| !ws.is_busy());
        let saved = ws.selected_capture().unwrap().saved_to.clone().unwrap();
        assert!(saved.starts_with(&dir) && saved.exists());
        assert_eq!(ws.notice.as_ref().unwrap().level, NoticeLevel::Info);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn film_preview(ws: &mut Workspace) {
        ws.set_source("Transparency Adapter");
        settle(ws);
        ws.set_depth(16);
        settle(ws);
        assert!(ws.sub_crops_enabled());
        preview(ws);
    }

    #[test]
    fn sub_crop_workspace_one_capture_yields_items_in_creation_order() {
        let (mut ws, control) = opened();
        film_preview(&mut ws);
        let before = control.acquisitions().len();
        ws.set_crop(Area {
            x: 2.0,
            y: 10.0,
            width: 30.0,
            height: 120.0,
        });
        // Different sizes, gaps, and an overlap; created bottom first.
        ws.add_sub_crop(Area {
            x: 1.0,
            y: 80.0,
            width: 26.0,
            height: 30.0,
        });
        ws.add_sub_crop(Area {
            x: 2.0,
            y: 2.0,
            width: 24.0,
            height: 20.0,
        });
        ws.add_sub_crop(Area {
            x: 3.0,
            y: 15.0,
            width: 10.0,
            height: 40.0,
        });
        ws.edit_crop(|crops, bounds| crops.rotate_to(2.0, bounds));
        let expected_bounds = ws.crop.as_ref().unwrap().bounds();
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        assert!(ws.notice.is_none(), "{:?}", ws.notice);

        let acquisitions = control.acquisitions();
        assert_eq!(
            acquisitions.len(),
            before + 1,
            "exactly one capture request"
        );
        // The crop's bounds plus at most the cut margin on each side.
        let last = acquisitions.last().unwrap();
        let (area, b) = (last.area, expected_bounds);
        let margin = CUT_MARGIN_PX * 25.4 / last.dpi + 1e-6;
        assert!(area.x <= b.x && b.x - area.x <= margin, "{area} vs {b}");
        assert!(area.y <= b.y && b.y - area.y <= margin, "{area} vs {b}");
        let (right, b_right) = (area.x + area.width, b.x + b.width);
        let (bottom, b_bottom) = (area.y + area.height, b.y + b.height);
        assert!(
            right >= b_right && right - b_right <= margin,
            "{area} vs {b}"
        );
        assert!(
            bottom >= b_bottom && bottom - b_bottom <= margin,
            "{area} vs {b}"
        );
        assert_eq!(ws.session.len(), 3);
        let dpi = ws.session[0].image.dpi;
        let px = |mm: f64| (mm / 25.4 * dpi).round() as u32;
        let sizes: Vec<_> = ws
            .session
            .iter()
            .map(|c| (c.image.width, c.image.height))
            .collect();
        assert_eq!(
            sizes,
            [
                (px(26.0), px(30.0)),
                (px(24.0), px(20.0)),
                (px(10.0), px(40.0))
            ]
        );
        assert!(ws.session.iter().all(|c| c.image.bits_per_channel() == 16));
        assert_eq!(
            ws.selected,
            Some(ws.session[2].id),
            "last new item selected"
        );
    }

    #[test]
    fn sub_crop_workspace_zero_sub_crops_is_one_image() {
        let (mut ws, _) = opened();
        film_preview(&mut ws);
        ws.set_crop(Area {
            x: 2.0,
            y: 10.0,
            width: 30.0,
            height: 40.0,
        });
        ws.edit_crop(|crops, bounds| crops.rotate_to(-3.0, bounds));
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        assert_eq!(ws.session.len(), 1);
        let image = &ws.session[0].image;
        let px = |mm: f64| (mm / 25.4 * image.dpi).round() as u32;
        assert_eq!((image.width, image.height), (px(30.0), px(40.0)));
    }

    #[test]
    fn sub_crop_workspace_outside_sub_crop_blocks_scan() {
        let (mut ws, control) = opened();
        film_preview(&mut ws);
        ws.set_crop(Area {
            x: 2.0,
            y: 10.0,
            width: 30.0,
            height: 120.0,
        });
        ws.add_sub_crop(Area {
            x: 1.0,
            y: 90.0,
            width: 20.0,
            height: 20.0,
        });
        ws.edit_crop(|crops, bounds| crops.resize_main(crate::crop::Handle::S, 0.0, -60.0, bounds));
        assert!(ws.capture_blocker().is_some());
        let before = control.acquisitions().len();
        assert!(!ws.request_scan());
        assert_eq!(control.acquisitions().len(), before);
        ws.remove_selected_sub_crop();
        assert!(ws.capture_blocker().is_none() && ws.can_scan());
    }

    #[test]
    fn sub_crop_workspace_extraction_error_keeps_the_uncut_scan() {
        let (mut ws, _) = opened();
        film_preview(&mut ws);
        ws.set_crop(Area {
            x: 2.0,
            y: 10.0,
            width: 30.0,
            height: 50.0,
        });
        ws.add_sub_crop(Area {
            x: 1.0,
            y: 1.0,
            width: 10.0,
            height: 10.0,
        });
        ws.add_sub_crop(Area {
            x: 1.0,
            y: 20.0,
            width: 10.0,
            height: 10.0,
        });
        let crops = ws.crop.clone().unwrap();
        // A raster that does not cover the second sub-crop.
        let raster = ScanImage {
            width: 100,
            height: 100,
            channels: 3,
            samples: crate::scanner::Samples::Sixteen(vec![0; 100 * 100 * 3]),
            dpi: 254.0,
            area: Some(Area {
                x: 2.0,
                y: 10.0,
                width: 10.0,
                height: 10.0,
            }),
            source: None,
        };
        ws.job = Some(JobStatus::new(
            Action::Scan,
            None,
            StatusPhase::ProcessingCrops,
        ));
        ws.start_extraction(Arc::new(raster), crops);
        pump(&mut ws, |ws| !ws.is_busy());
        assert_eq!(
            ws.session.len(),
            1,
            "only the uncut scan, no partial append"
        );
        let kept = &ws.session[0].image;
        assert_eq!((kept.width, kept.height), (100, 100));
        let notice = ws.notice.clone().unwrap();
        assert_eq!(notice.level, NoticeLevel::Warning);
        assert!(notice.text.contains("uncut scan"), "{}", notice.text);
        assert!(
            notice.text.contains("sub-crop 1") || notice.text.contains("sub-crop 2"),
            "{}",
            notice.text
        );
    }

    /// Issue #1: a backend that delivers fewer pixels per line than the
    /// area predicts must not break the cut of a rotated main crop.
    #[test]
    fn rotated_crop_is_cut_when_the_backend_trims_lines() {
        let (mut ws, control) = opened();
        film_preview(&mut ws);
        control.behaviour().align_pixels_per_line = 16;
        // 30 mm is 709 px at 600 dpi; the backend delivers 704.
        ws.set_crop(Area {
            x: 2.0,
            y: 30.0,
            width: 30.0,
            height: 35.4,
        });
        ws.edit_crop(|crops, bounds| crops.rotate_to(0.3, bounds));
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        assert_eq!(ws.session.len(), 1, "{:?}", ws.notice);
        assert!(ws.notice.is_none(), "{:?}", ws.notice);
        let image = &ws.session[0].image;
        let dpi = image.dpi;
        let px = |mm: f64| (mm / 25.4 * dpi).round() as u32;
        assert_eq!((image.width, image.height), (px(30.0), px(35.4)));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("veriscan-ws-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Opens the simulator and scans `n` items.
    fn with_captures(n: usize) -> (Workspace, Arc<SimControl>) {
        let (mut ws, control) = opened();
        for _ in 0..n {
            assert!(ws.request_scan());
            pump(&mut ws, |ws| !ws.is_busy());
        }
        assert_eq!(ws.session.len(), n);
        (ws, control)
    }

    fn ids(ws: &Workspace) -> Vec<u64> {
        ws.session.iter().map(|c| c.id).collect()
    }

    #[test]
    fn session_reorder_remove_select_and_clear() {
        let (mut ws, _) = with_captures(3);
        let [a, b, c] = ids(&ws)[..] else { panic!() };
        assert_eq!(ws.selected, Some(c));
        assert!(ws.move_capture(c, -2));
        assert_eq!(ids(&ws), [c, a, b]);
        assert!(!ws.move_capture(c, -1), "already first");
        ws.select_neighbour(1);
        assert_eq!(ws.selected, Some(a));
        ws.remove_capture(a);
        assert_eq!(ids(&ws), [c, b]);
        assert_eq!(ws.selected, Some(b), "the next item is selected");
        ws.remove_capture(b);
        assert_eq!(ws.selected, Some(c));
        ws.new_session();
        assert!(ws.session.is_empty() && ws.selected.is_none());
        assert_eq!(ws.view, View::Preview);
    }

    #[test]
    fn color_edits_stay_with_their_item() {
        let (mut ws, _) = opened();
        preview(&mut ws);
        ws.commit_adjust(Setting::Gamma, 1.5).unwrap();
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        let [first, second] = ids(&ws)[..] else {
            panic!()
        };
        assert_eq!(ws.session[0].adjust.gamma, 1.5, "seeded from Preview");
        ws.select_capture(first);
        ws.commit_adjust(Setting::Brightness, 30.0).unwrap();
        ws.drag_adjust(Setting::Red, -20.0);
        assert!(ws.commit_adjust(Setting::Black, 300.0).is_err());
        ws.select_capture(second);
        assert_eq!(ws.active_adjust().brightness, 0.0, "second item untouched");
        ws.view = View::Preview;
        assert_eq!(ws.active_adjust().brightness, 0.0, "preview untouched");
        ws.select_capture(first);
        let first_adjust = ws.active_adjust();
        assert_eq!((first_adjust.brightness, first_adjust.red), (30.0, -20.0));
        assert_eq!(ws.session[0].revision, 2);
        // Auto levels sets only the points.
        ws.auto_levels();
        let auto = ws.active_adjust();
        assert_eq!(auto.brightness, 30.0);
        assert!(auto.white - auto.black >= color::MIN_LEVELS_GAP);
    }

    #[test]
    fn export_again_after_a_colour_change_without_a_device_job() {
        let dir = scratch("reexport");
        let (mut ws, control) = with_captures(1);
        ws.base_folder = dir.clone();
        let acquisitions = control.acquisitions().len();
        assert!(ws.request_export());
        pump(&mut ws, |ws| !ws.is_busy());
        let first = ws.session[0].saved_to.clone().unwrap();
        assert!(ws.session[0].exported && ws.unexported_count() == 0);
        ws.commit_adjust(Setting::Gamma, 2.0).unwrap();
        assert_eq!(ws.unexported_count(), 1, "the change needs exporting");
        assert!(ws.request_export());
        pump(&mut ws, |ws| !ws.is_busy());
        let second = ws.session[0].saved_to.clone().unwrap();
        assert_ne!(first, second);
        assert_ne!(
            std::fs::read(&first).unwrap(),
            std::fs::read(&second).unwrap()
        );
        assert_eq!(control.acquisitions().len(), acquisitions, "no device job");
        assert_eq!(ws.session.len(), 1, "session kept after export");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_all_items_and_pdf_in_session_order_with_progress() {
        let dir = scratch("all");
        let (mut ws, _) = with_captures(3);
        ws.base_folder = dir.clone();
        let [a, b, c] = ids(&ws)[..] else { panic!() };
        ws.move_capture(a, 2);
        ws.export = ExportSettings {
            format: export::Format::Png,
            scope: Scope::All,
            ..Default::default()
        };
        assert!(ws.request_export());
        let mut fractions = Vec::new();
        pump(&mut ws, |ws| {
            if let Some(Progress::Fraction(f)) = ws.job.as_ref().map(|j| j.progress) {
                fractions.push(f);
            }
            !ws.is_busy()
        });
        assert!(
            ws.notice
                .as_ref()
                .unwrap()
                .text
                .starts_with("Saved 3 files")
        );
        let names: Vec<_> = [b, c, a]
            .iter()
            .map(|id| {
                let capture = ws.session.iter().find(|x| x.id == *id).unwrap();
                capture
                    .saved_to
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "numbered in session order");
        assert!(fractions.iter().all(|f| *f <= 1.0));

        ws.export.format = export::Format::Pdf;
        ws.export.scope = Scope::Selected;
        assert_eq!(ws.export_items().len(), 3, "PDF holds the whole session");
        assert!(ws.request_export());
        pump(&mut ws, |ws| !ws.is_busy());
        let pdf = ws.session[0].saved_to.clone().unwrap();
        assert_eq!(pdf.extension().unwrap(), "pdf");
        assert!(ws.session.iter().all(|c| c.saved_to.as_ref() == Some(&pdf)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_failure_keeps_the_session_and_reports() {
        let dir = scratch("failure");
        std::fs::create_dir_all(&dir).unwrap();
        // The subfolder path is taken by a file, so it cannot be created.
        std::fs::write(dir.join("exports"), b"x").unwrap();
        let (mut ws, _) = with_captures(2);
        ws.base_folder = dir.clone();
        ws.export.scope = Scope::All;
        ws.export.subfolder = Some("exports".into());
        assert!(ws.request_export());
        pump(&mut ws, |ws| !ws.is_busy());
        let notice = ws.notice.clone().unwrap();
        assert_eq!(notice.level, NoticeLevel::Error);
        assert!(
            notice.text.starts_with("Nothing was saved"),
            "{}",
            notice.text
        );
        assert_eq!(ws.session.len(), 2);
        assert_eq!(ws.unexported_count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_profile_reloads_and_applies_against_another_base_folder() {
        let root = scratch("profile");
        let settings_path = root.join("config/settings.json");
        let (backend, _) = SimBackend::new(vec![SimDevice::flatbed_with_transparency("sim")]);
        let scanner = Scanner::spawn(move || Ok(backend), None);
        let mut ws = Workspace::new(scanner, Prefs::default(), Some(settings_path.clone()), None);
        ws.export = ExportSettings {
            format: export::Format::Tiff,
            scope: Scope::All,
            subfolder: Some("exports".into()),
            naming: export::Naming::Automatic,
            ..Default::default()
        };
        ws.save_profile("Raw Subfolder").unwrap();
        assert!(matches!(ws.profile_state(), ProfileState::Applied { .. }));
        ws.export.format = export::Format::Png;
        assert!(matches!(ws.profile_state(), ProfileState::Custom { .. }));
        drop(ws);

        // A fresh workspace from the saved settings, with a different base folder.
        let (mut ws, _) = workspace_with(Prefs::load(&settings_path));
        pump(&mut ws, |ws| !ws.discovering);
        ws.select_device("sim");
        pump(&mut ws, |ws| ws.device.is_some());
        let other = root.join("elsewhere");
        ws.base_folder = other.clone();
        let id = ws.profiles()[0].id.clone();
        ws.apply_profile(&id);
        assert_eq!(ws.base_folder, other, "base folder kept");
        assert_eq!(ws.export.subfolder.as_deref(), Some("exports"));
        for _ in 0..2 {
            ws.request_scan();
            pump(&mut ws, |ws| !ws.is_busy());
        }
        assert!(
            !other.join("exports").exists(),
            "nothing written before Export"
        );
        assert!(ws.request_export());
        pump(&mut ws, |ws| !ws.is_busy());
        let files: Vec<_> = std::fs::read_dir(other.join("exports")).unwrap().collect();
        assert_eq!(files.len(), 2);
        // Rename and delete persist too.
        ws.rename_profile(&id, "Raw").unwrap();
        assert_eq!(
            Prefs::load(&settings_path).profiles.len(),
            1,
            "workspace without a path does not save"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn session_survives_a_device_disconnect() {
        let dir = scratch("disconnect");
        let (mut ws, _) = with_captures(2);
        ws.base_folder = dir.clone();
        ws.apply(Event::Closed);
        assert!(ws.device.is_none());
        assert_eq!(ws.session.len(), 2);
        ws.select_neighbour(-1);
        ws.commit_adjust(Setting::Gamma, 1.4).unwrap();
        ws.export.scope = Scope::All;
        assert!(ws.request_export());
        pump(&mut ws, |ws| !ws.is_busy());
        assert_eq!(ws.unexported_count(), 0, "{:?}", ws.notice);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ----- item edits ----------------------------------------------------------

    fn same_samples(a: &ScanImage, b: &ScanImage) -> bool {
        (a.width, a.height, &a.samples) == (b.width, b.height, &b.samples)
    }

    #[test]
    fn item_edits_rotate_flip_and_reset_keep_the_original() {
        let (mut ws, _control) = with_captures(1);
        let id = ws.session[0].id;
        let original = Arc::clone(&ws.session[0].original);
        ws.session[0].exported = true;
        let (w, h) = (original.width, original.height);

        assert!(ws.rotate_item(id, true));
        let c = &ws.session[0];
        assert_eq!((c.image.width, c.image.height), (h, w));
        assert!(c.is_edited() && !c.exported && c.revision == 1);
        assert!(Arc::ptr_eq(&c.original, &original), "the original is kept");

        // Right then left, and two flips, are no change.
        assert!(ws.rotate_item(id, false));
        assert!(ws.flip_item(id, true));
        assert!(ws.flip_item(id, true));
        assert!(!ws.session[0].is_edited());
        assert!(Arc::ptr_eq(&ws.session[0].image, &original));

        assert!(ws.flip_item(id, false));
        let flipped = edit::orient(&original, Orientation::default().flipped_vertically());
        assert!(same_samples(&ws.session[0].image, &flipped));
        assert!(ws.reset_item_edits(id));
        assert!(!ws.reset_item_edits(id), "nothing left to reset");
        assert!(Arc::ptr_eq(&ws.session[0].image, &original));
    }

    #[test]
    fn post_crop_of_a_full_scan_reaches_the_whole_scan() {
        let (mut ws, _control) = with_captures(1);
        let c = &ws.session[0];
        assert!(
            Arc::ptr_eq(&c.frame, &c.original),
            "a plain scan is its own frame"
        );
        let (w, h) = (c.original.width, c.original.height);
        assert_eq!(c.origin, PixelRect::full(w, h));

        // Only the shown item can be cropped.
        ws.view = View::Preview;
        assert!(!ws.begin_post_crop());
        ws.view = View::Captured;
        assert!(ws.begin_post_crop());
        let inner = PixelRect {
            x: 10,
            y: 20,
            width: w / 2,
            height: h / 3,
        };
        ws.set_post_crop_draft(inner, 0.0);
        ws.apply_post_crop();
        assert!(ws.post_crop.is_none());
        let c = &ws.session[0];
        assert_eq!(c.edits.crop, inner);
        assert!(same_samples(&c.image, &edit::crop(&c.original, inner)));

        // Back out to the whole scan again.
        assert!(ws.begin_post_crop());
        ws.set_post_crop_draft(PixelRect::full(w, h), 0.0);
        ws.apply_post_crop();
        assert!(!ws.session[0].is_edited());
    }

    #[test]
    fn post_crop_draft_follows_the_items_orientation() {
        let (mut ws, _control) = with_captures(1);
        let id = ws.session[0].id;
        let (w, h) = (ws.session[0].original.width, ws.session[0].original.height);
        ws.rotate_item(id, true);
        assert!(ws.begin_post_crop());
        let post = ws.post_crop.as_ref().unwrap();
        assert_eq!(
            (post.frame.width, post.frame.height),
            (h, w),
            "shown turned"
        );
        // The top-left 5 × 7 of what is shown.
        let shown = PixelRect {
            x: 0,
            y: 0,
            width: 5,
            height: 7,
        };
        ws.set_post_crop_draft(shown, 0.0);
        assert_eq!(ws.post_crop.as_ref().unwrap().shown_draft(), shown);
        ws.apply_post_crop();
        let c = &ws.session[0];
        assert_eq!((c.image.width, c.image.height), (5, 7));
        let expected = edit::crop(&edit::orient(&c.original, c.edits.orientation), shown);
        assert!(same_samples(&c.image, &expected));

        // Rotating with the crop open keeps the draft on the same pixels.
        assert!(ws.begin_post_crop());
        let draft = ws.post_crop.as_ref().unwrap().draft;
        ws.rotate_item(id, false);
        let post = ws.post_crop.as_ref().expect("still open");
        assert_eq!(post.draft, draft);
        assert_eq!((post.frame.width, post.frame.height), (w, h));
        // Leaving the item closes the crop edit.
        ws.view = View::Preview;
        ws.poll();
        assert!(ws.post_crop.is_none());
    }

    #[test]
    fn sub_crop_items_can_be_recropped_inside_the_main_crop() {
        let (mut ws, _control) = opened();
        film_preview(&mut ws);
        ws.set_crop(Area {
            x: 2.0,
            y: 10.0,
            width: 30.0,
            height: 120.0,
        });
        let first = Area {
            x: 2.0,
            y: 4.0,
            width: 24.0,
            height: 30.0,
        };
        ws.add_sub_crop(first);
        ws.add_sub_crop(Area {
            x: 2.0,
            y: 60.0,
            width: 24.0,
            height: 30.0,
        });
        assert!(ws.request_scan());
        pump(&mut ws, |ws| !ws.is_busy());
        assert_eq!(ws.session.len(), 2, "{:?}", ws.notice);

        let (a, b) = (&ws.session[0], &ws.session[1]);
        assert!(Arc::ptr_eq(&a.frame, &b.frame), "one frame per pass");
        let dpi = a.original.dpi;
        let px = |mm: f64| (mm / 25.4 * dpi).round() as u32;
        assert_eq!((a.frame.width, a.frame.height), (px(30.0), px(120.0)));
        assert_eq!((a.origin.x, a.origin.y), (px(first.x), px(first.y)));
        // The captured crop is the same pixels as its place in the frame.
        assert!(same_samples(&a.original, &edit::crop(&a.frame, a.origin)));

        // Grow the first item to the whole main crop.
        let id = a.id;
        ws.select_capture(id);
        assert!(ws.begin_post_crop());
        let full = PixelRect::full(px(30.0), px(120.0));
        ws.set_post_crop_draft(full, 0.0);
        ws.apply_post_crop();
        let a = &ws.session[0];
        assert_eq!((a.image.width, a.image.height), (full.width, full.height));
        assert!(ws.reset_item_edits(id));
        assert!(Arc::ptr_eq(&ws.session[0].image, &ws.session[0].original));
    }

    #[test]
    fn item_edits_wait_for_a_running_export() {
        let (mut ws, _control) = with_captures(1);
        let id = ws.session[0].id;
        ws.base_folder = scratch("edits-during-export");
        assert!(ws.request_export());
        assert!(!ws.can_edit_items());
        assert!(!ws.rotate_item(id, true));
        assert!(!ws.begin_post_crop());
        pump(&mut ws, |ws| !ws.is_busy());
        assert!(ws.session[0].exported);
        assert!(ws.rotate_item(id, true));
        assert!(!ws.session[0].exported, "an edit needs exporting again");
    }

    // ----- calibration ---------------------------------------------------------

    #[test]
    fn calibrate_is_hidden_when_the_driver_has_no_calibrate_button() {
        let (mut ws, control) = opened();
        assert!(!ws.calibration_supported());
        assert!(!ws.request_calibrate());
        assert!(ws.job.is_none());
        assert_eq!(control.calibrations(), 0);
    }

    #[test]
    fn calibrate_runs_as_an_uncancellable_device_job() {
        let device = SimDevice {
            calibrate: true,
            ..SimDevice::flatbed_with_transparency("sim")
        };
        let (backend, control) = SimBackend::new(vec![device]);
        let scanner = Scanner::spawn(move || Ok(backend), None);
        let mut ws = Workspace::new(scanner, Prefs::default(), None, None);
        pump(&mut ws, |ws| !ws.discovering);
        ws.select_device("sim");
        pump(&mut ws, |ws| ws.device.is_some());
        assert!(ws.calibration_supported());

        control.behaviour().calibrate_delay = Duration::from_millis(150);
        assert!(ws.request_calibrate());
        let status = ws.job.clone().expect("busy at once");
        assert_eq!(status.action, Action::Calibrate);
        assert_eq!(status.phase, StatusPhase::Device(Phase::Calibrating));
        assert!(!status.can_cancel());
        assert!(!ws.can_change_input() && !ws.request_scan() && !ws.request_calibrate());
        ws.cancel();
        assert!(
            !ws.job.as_ref().unwrap().cancelling,
            "a press cannot be cancelled"
        );
        pump(&mut ws, |ws| !ws.is_busy());
        assert_eq!(control.calibrations(), 1);
        assert_eq!(control.acquisitions().len(), 0, "no scan to calibrate");
        let notice = ws.notice.clone().expect("a result");
        assert_eq!(notice.level, NoticeLevel::Info);
        assert!(
            notice.text.starts_with("Calibrated for Flatbed at"),
            "{notice:?}"
        );
    }

    #[test]
    fn post_crop_turns_the_crop_and_refuses_one_that_leaves_the_scan() {
        let (mut ws, _control) = with_captures(1);
        let id = ws.session[0].id;
        let (w, h) = (ws.session[0].original.width, ws.session[0].original.height);
        ws.flip_item(id, true);
        assert!(ws.begin_post_crop());
        let inner = PixelRect {
            x: w / 4,
            y: h / 4,
            width: w / 2,
            height: h / 2,
        };
        // A mirror reverses the angle between the canvas and the frame.
        ws.set_post_crop_draft(inner, 10.0);
        let post = ws.post_crop.as_ref().unwrap();
        assert_eq!((post.angle, post.shown_angle()), (-10.0, 10.0));
        assert!(post.fits());
        assert!(ws.apply_post_crop());
        let c = &ws.session[0];
        assert_eq!(c.edits.angle, -10.0);
        assert!(c.is_edited());
        assert_eq!((c.image.width, c.image.height), (w / 2, h / 2));
        let expected = edit::orient(
            &edit::crop_rotated(&c.frame, c.edits.crop, -10.0),
            c.edits.orientation,
        );
        assert!(same_samples(&c.image, &expected));

        // The whole scan turned no longer fits: Apply keeps the crop open.
        assert!(ws.begin_post_crop());
        assert_eq!(ws.post_crop.as_ref().unwrap().shown_angle(), 10.0);
        ws.set_post_crop_draft(PixelRect::full(w, h), 20.0);
        assert!(!ws.post_crop.as_ref().unwrap().fits());
        assert!(!ws.apply_post_crop());
        assert!(ws.post_crop.is_some());
        assert_eq!(ws.session[0].edits.angle, -10.0, "unchanged");
        ws.cancel_post_crop();

        assert!(ws.reset_item_edits(id));
        assert_eq!(ws.session[0].edits.angle, 0.0);
        assert!(!ws.session[0].is_edited());
    }

    // ----- multi-selection -----------------------------------------------------

    #[test]
    fn shift_and_ctrl_select_several_items_for_rotate_and_flip() {
        let (mut ws, _control) = with_captures(4);
        let [a, b, c, d] = ids(&ws)[..] else {
            unreachable!()
        };
        ws.select_capture(b);
        ws.select_range(d);
        assert_eq!(ws.selected, Some(d), "the clicked item is shown");
        assert_eq!(ws.selected_ids(), [b, c, d]);
        // A second Shift-click keeps the anchor.
        ws.select_range(a);
        assert_eq!(ws.selected_ids(), [a, b]);
        // Ctrl adds and removes single items.
        ws.toggle_selected(d);
        assert_eq!(ws.selected_ids(), [a, b, d]);
        ws.toggle_selected(b);
        assert_eq!(ws.selected_ids(), [a, d]);
        assert!(!ws.can_crop_selected(), "crop takes one item");
        assert!(!ws.begin_post_crop());

        let sizes = |ws: &Workspace| -> Vec<(u32, u32)> {
            ws.session
                .iter()
                .map(|c| (c.image.width, c.image.height))
                .collect()
        };
        let before = sizes(&ws);
        assert!(ws.rotate_selected(true));
        let after = sizes(&ws);
        for (i, id) in [a, b, c, d].into_iter().enumerate() {
            let turned = (before[i].1, before[i].0);
            let expected = if ws.is_selected(id) {
                turned
            } else {
                before[i]
            };
            assert_eq!(after[i], expected, "item {}", i + 1);
        }
        assert!(ws.flip_selected());
        assert!(ws.session[0].edits.orientation.mirrored);
        assert!(!ws.session[1].is_edited() && !ws.session[2].is_edited());
        assert!(ws.reset_selected_edits());
        assert!(ws.session.iter().all(|c| !c.is_edited()));

        // A plain click, removal, and a new capture each narrow the selection.
        ws.toggle_selected(c);
        ws.remove_capture(c);
        assert!(!ws.selected_ids().contains(&c));
        ws.select_capture(b);
        assert_eq!(ws.selected_ids(), [b]);
        assert!(ws.can_crop_selected());
    }
}
