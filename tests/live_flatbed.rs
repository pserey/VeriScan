//! Live operator run on real hardware through system SANE, driving the real
//! workspace UI headlessly. Ignored by default because it moves the scanner.
//!
//! ```text
//! VERISCAN_LIVE_MODEL="model substring" VERISCAN_LIVE_OUT="/path/to/fresh/output" \
//!     cargo test --release --test live_flatbed -- --ignored --nocapture
//! ```
//!
//! It opens the only device whose model contains `VERISCAN_LIVE_MODEL`,
//! previews and scans two differently sized crops at 300 dpi, then exports an
//! ordered PDF. Start with the first page on the bed. When prompted, replace it
//! with a visibly different second page, then create `page-2-ready` in the
//! fresh output folder. Put both pages at the top-left of the bed. Inspect the
//! exported PDF with `pdfinfo -f 1 -l 2` and render it with `pdftoppm -png`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use veriscan::crop::Handle;
use veriscan::export::{Format, Scope};
use veriscan::prefs::Prefs;
use veriscan::scanner::Scanner;
use veriscan::ui::app::VeriScanApp;
use veriscan::ui::theme;
use veriscan::workspace::{StatusPhase, Workspace};

const STEP_TIMEOUT: Duration = Duration::from_secs(300);
const PAGE_SWAP_TIMEOUT: Duration = Duration::from_secs(900);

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

    fn crop_size(&mut self, width: f64, height: f64) {
        let view = self.h.state().canvas_viewport().expect("canvas");
        let crop = self.ws().crop_area().expect("crop");
        let (x, y) = Handle::SE.position(crop);
        let from = view.to_screen(x, y);
        let to = view.to_screen(crop.x + width, crop.y + height);
        self.h.drag_at(from);
        self.h.step();
        for i in 1..=8 {
            self.h.hover_at(from + (to - from) * (i as f32 / 8.0));
            self.h.step();
        }
        self.h.drop_at(to);
        self.h.step();
        let crop = self.ws().crop_area().unwrap();
        eprintln!("crop: {crop:?}");
        assert!((crop.width - width).abs() < 1.5 && (crop.height - height).abs() < 1.5);
    }
}

#[test]
#[ignore = "moves real scanner hardware; run with --ignored"]
fn live_flatbed_two_pages_export_in_order() {
    let model = std::env::var("VERISCAN_LIVE_MODEL").expect("set VERISCAN_LIVE_MODEL");
    let out = PathBuf::from(std::env::var_os("VERISCAN_LIVE_OUT").expect("set VERISCAN_LIVE_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let page_ready = out.join("page-2-ready");
    assert!(!page_ready.exists(), "use a fresh output folder");

    let h = Harness::builder()
        .with_size(Vec2::new(1024.0, 720.0))
        .wgpu()
        .build_eframe(|cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::ThemeMode::Dark);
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

    run.crop_size(100.0, 100.0);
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

    eprintln!(
        "Swap in the second page, then create {}",
        page_ready.display()
    );
    let start = Instant::now();
    while !page_ready.is_file() {
        assert!(
            start.elapsed() < PAGE_SWAP_TIMEOUT,
            "second page not confirmed"
        );
        run.h.step();
        std::thread::sleep(Duration::from_millis(200));
    }

    let first_preview = run.ws().preview.as_ref().unwrap().revision;
    run.click_footer("Preview");
    run.h.step();
    run.wait("second preview", |ws| !ws.is_busy());
    assert!(run.ws().preview.as_ref().unwrap().revision > first_preview);
    run.crop_size(80.0, 120.0);
    run.shot("05-second-crop");
    run.click_footer("Scan");
    run.h.step();
    run.wait("second scan", |ws| !ws.is_busy());
    let [first, second] = run.ws().session.as_slice() else {
        panic!("expected two captures: {:?}", run.ws().notice);
    };
    assert_eq!(first.id, capture.id);
    assert!(first.image.width > second.image.width && first.image.height < second.image.height);
    eprintln!(
        "PDF page 1: {} × {} px, page 2: {} × {} px",
        first.image.width, first.image.height, second.image.width, second.image.height
    );

    {
        let ws = run.h.state_mut().workspace_mut();
        ws.export.format = Format::Pdf;
        ws.export.scope = Scope::All;
    }
    run.h.step();
    run.click_footer("Export");
    run.h.step();
    run.wait("export", |ws| !ws.is_busy());
    let pdf = run.ws().session[0].saved_to.as_ref().expect("PDF export");
    assert_eq!(run.ws().session[1].saved_to.as_ref(), Some(pdf));
    assert!(pdf.is_file() && pdf.extension().unwrap() == "pdf");
    eprintln!("saved {}", pdf.display());
    run.shot("06-exported-pdf");

    run.h.state_mut().workspace_mut().refresh();
    run.wait("idle", |ws| !ws.discovering);
}
