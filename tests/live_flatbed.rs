//! Live operator run on real hardware through system SANE, driving the real
//! workspace UI headlessly. Ignored by default because it moves the scanner.
//!
//! ```text
//! VERISCAN_LIVE_MODEL=G4050 VERISCAN_LIVE_OUT=<dir> \
//!     cargo test --release --test live_flatbed -- --ignored --nocapture
//! ```
//!
//! It opens the only device whose model contains `VERISCAN_LIVE_MODEL`,
//! previews at Auto dpi, drags the crop to a 100 × 100 mm area at the top
//! left of the bed, scans it at 300 dpi and 16 bits per channel in colour,
//! and exports a TIFF into `VERISCAN_LIVE_OUT`, with screenshots of each step.
//! Saved preferences are not read or written.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use veriscan::crop::Handle;
use veriscan::prefs::Prefs;
use veriscan::scanner::Scanner;
use veriscan::ui::app::VeriScanApp;
use veriscan::ui::theme;
use veriscan::workspace::{StatusPhase, Workspace};

const STEP_TIMEOUT: Duration = Duration::from_secs(300);

struct Run {
    h: Harness<'static, VeriScanApp>,
    out: PathBuf,
}

impl Run {
    fn ws(&self) -> &Workspace {
        self.h.state().workspace()
    }

    /// Steps frames until `done`, printing each new job phase with its time.
    fn wait(&mut self, what: &str, done: impl Fn(&Workspace) -> bool) -> Duration {
        let start = Instant::now();
        let mut last: Option<StatusPhase> = None;
        while !done(self.ws()) {
            assert!(
                start.elapsed() < STEP_TIMEOUT,
                "{what}: timed out; notice {:?}",
                self.ws().notice
            );
            let phase = self.ws().job.as_ref().map(|j| j.phase);
            if let Some(current) = phase
                && phase != last
            {
                let progress = self.ws().job.as_ref().map(|j| j.progress);
                eprintln!(
                    "  {:>6.1} s  {}  {:?}",
                    start.elapsed().as_secs_f32(),
                    current.label(),
                    progress
                );
                last = phase;
            }
            self.h.step();
            std::thread::sleep(Duration::from_millis(20));
        }
        self.h.step();
        let took = start.elapsed();
        eprintln!("{what}: {:.1} s", took.as_secs_f32());
        took
    }

    fn shot(&mut self, name: &str) {
        let image = self.h.render().expect("render");
        image.save(self.out.join(format!("{name}.png"))).unwrap();
    }

    fn click_footer(&self, label: &str) {
        self.h
            .query_all_by_label(label)
            .max_by(|a, b| a.rect().center().y.total_cmp(&b.rect().center().y))
            .unwrap_or_else(|| panic!("no `{label}` button"))
            .click();
    }
}

#[test]
#[ignore = "moves real scanner hardware; run with --ignored"]
fn live_flatbed_preview_crop_scan_export() {
    let model = std::env::var("VERISCAN_LIVE_MODEL").expect("set VERISCAN_LIVE_MODEL");
    let out = PathBuf::from(std::env::var_os("VERISCAN_LIVE_OUT").expect("set VERISCAN_LIVE_OUT"));
    std::fs::create_dir_all(&out).unwrap();

    let h = Harness::builder()
        .with_size(Vec2::new(1024.0, 720.0))
        .wgpu()
        .build_eframe(|cc| {
            theme::apply(&cc.egui_ctx);
            let mut ws = Workspace::new(Scanner::spawn_sane(None), Prefs::default(), None, None);
            ws.base_folder = std::env::var_os("VERISCAN_LIVE_OUT")
                .map(PathBuf::from)
                .unwrap();
            VeriScanApp::new(ws)
        });
    let mut run = Run { h, out };

    run.wait("discovery", |ws| !ws.discovering);
    let matches: Vec<_> = run
        .ws()
        .devices
        .iter()
        .filter(|d| d.model.contains(&model))
        .cloned()
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "want exactly one `{model}`: {:?}",
        run.ws().devices
    );
    let device = matches[0].name.clone();
    eprintln!("device: {device} ({})", matches[0].label());
    run.h.state_mut().workspace_mut().select_device(&device);
    run.wait("open", |ws| ws.device.is_some() || ws.notice.is_some());
    assert!(
        run.ws().device.is_some(),
        "open failed: {:?}",
        run.ws().notice
    );
    let caps = run.ws().device.as_ref().unwrap().capabilities.clone();
    eprintln!(
        "sources {:?}, modes {:?}, depths {:?}, resolutions {:?}",
        caps.sources, caps.modes, caps.depths, caps.resolutions
    );

    // Capture settings: colour, 300 dpi, 16 bits per channel.
    {
        let ws = run.h.state_mut().workspace_mut();
        ws.set_mode("Color");
        ws.set_resolution(300.0);
        ws.set_depth(16);
    }
    run.wait("settings", |ws| {
        let s = &ws.device.as_ref().unwrap().settings;
        s.mode.as_deref() == Some("Color") && s.resolution == Some(300.0) && s.depth == Some(16)
    });
    run.shot("01-opened");

    eprintln!("preview (Auto dpi):");
    run.click_footer("Preview");
    run.h.step();
    assert!(run.ws().is_busy(), "busy on the accepting frame");
    run.wait("preview", |ws| !ws.is_busy());
    let preview = run
        .ws()
        .preview
        .clone()
        .unwrap_or_else(|| panic!("no preview: {:?}", run.ws().notice));
    eprintln!(
        "preview image: {} × {} px, {} channels, {}-bit, {:.0} dpi",
        preview.image.width,
        preview.image.height,
        preview.image.channels,
        preview.image.bits_per_channel(),
        preview.image.dpi
    );
    let settings = run.ws().device.as_ref().unwrap().settings.clone();
    assert_eq!(
        (settings.resolution, settings.depth),
        (Some(300.0), Some(16)),
        "restored after preview"
    );
    run.shot("02-preview");

    // Drag the bottom-right handle so the crop is 100 × 100 mm at the top left.
    let view = run.h.state().canvas_viewport().expect("canvas");
    let crop = run.ws().crop_area().expect("crop");
    let (x, y) = Handle::SE.position(crop);
    let from = view.to_screen(x, y);
    let to = view.to_screen(crop.x + 100.0, crop.y + 100.0);
    run.h.drag_at(from);
    run.h.step();
    for i in 1..=8 {
        run.h.hover_at(from + (to - from) * (i as f32 / 8.0));
        run.h.step();
    }
    run.h.drop_at(to);
    run.h.step();
    let crop = run.ws().crop_area().unwrap();
    eprintln!("crop: {crop:?}");
    assert!((crop.width - 100.0).abs() < 1.5 && (crop.height - 100.0).abs() < 1.5);
    run.shot("03-cropped");

    eprintln!("scan:");
    run.click_footer("Scan");
    run.h.step();
    assert!(run.ws().is_busy());
    run.wait("scan", |ws| !ws.is_busy());
    let capture = run
        .ws()
        .selected_capture()
        .cloned()
        .unwrap_or_else(|| panic!("no capture: {:?}", run.ws().notice));
    eprintln!(
        "capture: {} × {} px, {} channels, {}-bit, {:.0} dpi, area {:?}",
        capture.image.width,
        capture.image.height,
        capture.image.channels,
        capture.image.bits_per_channel(),
        capture.image.dpi,
        capture.image.area
    );
    assert_eq!(capture.image.bits_per_channel(), 16);
    assert_eq!(capture.image.channels, 3);
    run.shot("04-captured");

    run.click_footer("Export");
    run.h.step();
    run.wait("export", |ws| !ws.is_busy());
    let saved = run.ws().selected_capture().unwrap().saved_to.clone();
    eprintln!("saved: {saved:?}");
    assert!(saved.is_some_and(|p| p.exists()), "{:?}", run.ws().notice);
    run.shot("05-exported");

    run.h.state_mut().workspace_mut().refresh();
    run.wait("idle", |ws| !ws.discovering);
}
