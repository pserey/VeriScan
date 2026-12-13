//! Film test on real hardware. The test expects 300 dpi on Flatbed, 600 dpi
//! after switching to Transparency, and 16-bit RGB at `VERISCAN_LIVE_DPI`
//! (1200 dpi by default).
//! Enable backend logging and choose a log substring that marks the start of
//! film feeding during preparation. The test presses Escape at that point.
//!
//! ```text
//! export VERISCAN_LIVE_MODEL="model substring" VERISCAN_LIVE_OUT="/path/to/fresh/output"
//! export VERISCAN_LIVE_APPROACH_MARKER="start of film feed log message"
//! mkdir -p "$VERISCAN_LIVE_OUT"
//! export VERISCAN_LIVE_TRACE="$VERISCAN_LIVE_OUT/run.log"
//! cargo test --release --test live_film -- --ignored --nocapture 2>&1 | tee "$VERISCAN_LIVE_TRACE"
//! ```
//!
//! After the preview it writes `preview.png` (full preview) and
//! `preview-small.png` with `preview.json` (dpi and source area), then waits
//! up to 30 minutes for `crops.json` in the same folder:
//!
//! ```json
//! {"main": [x, y, w, h], "angle": 0.0, "subs": [[u, v, w, h], ...]}
//! ```
//!
//! `main` is in source mm; `subs` are in mm from the main crop's top-left.
//! Draw three sub-crops. After the cancelled scan, one successful scan
//! produces three 48-bit RGB TIFFs through the saved profile.

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{Key, Pos2, Vec2, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use veriscan::crop_set::Selected;
use veriscan::export::{Format, Scope};
use veriscan::prefs::Prefs;
use veriscan::scanner::{Area, Phase, Samples, ScanImage, Scanner};
use veriscan::ui::app::VeriScanApp;
use veriscan::ui::theme;
use veriscan::workspace::{CropTool, NoticeLevel, ProfileState, StatusPhase, Workspace};

const STEP_TIMEOUT: Duration = Duration::from_secs(600);
const CROPS_TIMEOUT: Duration = Duration::from_secs(1800);

type App = Harness<'static, VeriScanApp>;

fn ws(h: &App) -> &Workspace {
    h.state().workspace()
}

fn wait(h: &mut App, what: &str, done: impl Fn(&Workspace) -> bool) {
    let start = Instant::now();
    let mut last: Option<StatusPhase> = None;
    while !done(ws(h)) {
        assert!(
            start.elapsed() < STEP_TIMEOUT,
            "{what}: timed out; {:?}",
            ws(h).notice
        );
        let phase = ws(h).job.as_ref().map(|j| j.phase);
        if let Some(current) = phase
            && phase != last
        {
            eprintln!(
                "  {:>6.1} s  {}",
                start.elapsed().as_secs_f32(),
                current.label()
            );
            last = phase;
        }
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    h.step();
    eprintln!("{what}: {:.1} s", start.elapsed().as_secs_f32());
}

fn click_footer(h: &App, label: &str) {
    h.query_all_by_label(label)
        .max_by(|a, b| a.rect().center().y.total_cmp(&b.rect().center().y))
        .unwrap_or_else(|| panic!("no `{label}` button"))
        .click();
}

fn assert_busy_repaints(h: &App) {
    let delay = h.output().viewport_output[&ViewportId::ROOT].repaint_delay;
    assert!(
        delay <= Duration::from_millis(100),
        "repaint delay {delay:?}"
    );
}

fn cancel_at_approach(h: &mut App, trace: &Path, marker: &str) {
    let mut trace = BufReader::new(File::open(trace).expect("open the backend trace"));
    trace.seek(SeekFrom::End(0)).unwrap();
    click_footer(h, "Scan");
    h.step();
    assert_busy_repaints(h);
    let start = Instant::now();
    let mut line = String::new();
    'approach: loop {
        while trace.read_line(&mut line).unwrap() > 0 {
            if line.ends_with('\n') {
                if line.contains(marker) {
                    break 'approach;
                }
                line.clear();
            }
        }
        assert!(ws(h).is_busy(), "scan ended before the approach");
        assert!(
            start.elapsed() < STEP_TIMEOUT,
            "no approach marker in backend trace: {marker}"
        );
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    let job = ws(h).job.as_ref().expect("scan ended before the approach");
    assert_eq!(job.phase, StatusPhase::Device(Phase::Preparing));
    assert!(job.elapsed() > Duration::ZERO);
    eprintln!(
        "approach seen after {:.2} s: {}",
        start.elapsed().as_secs_f32(),
        line.trim()
    );

    h.key_press(Key::Escape);
    h.step();
    assert_eq!(
        ws(h).job.as_ref().unwrap().phase,
        StatusPhase::Device(Phase::Cancelling)
    );
    assert_busy_repaints(h);
    wait(h, "cancel and park", |ws| !ws.is_busy());
    assert!(ws(h).session.is_empty());
    let notice = ws(h).notice.as_ref().expect("cancellation status");
    assert_eq!(notice.level, NoticeLevel::Info);
    assert!(notice.text.starts_with("Cancelled."));
}

fn drag(h: &mut App, a: Pos2, b: Pos2) {
    h.drag_at(a);
    h.step();
    for i in 1..=8 {
        h.hover_at(a + (b - a) * (i as f32 / 8.0));
        h.step();
    }
    h.drop_at(b);
    h.step();
}

fn save_png(image: &ScanImage, path: &Path, max_side: u32) {
    let rgb: Vec<u8> = match &image.samples {
        Samples::Eight(d) => d.clone(),
        Samples::Sixteen(d) => d.iter().map(|v| (v >> 8) as u8).collect(),
    };
    let rgb = if image.channels == 1 {
        rgb.iter().flat_map(|v| [*v; 3]).collect()
    } else {
        rgb
    };
    let full = image::RgbImage::from_raw(image.width, image.height, rgb).unwrap();
    let scale = (max_side as f32 / image.width.max(image.height) as f32).min(1.0);
    let out = if scale < 1.0 {
        image::imageops::thumbnail(
            &full,
            (image.width as f32 * scale) as u32,
            (image.height as f32 * scale) as u32,
        )
    } else {
        full
    };
    out.save(path).unwrap();
}

/// Minimal parser for the crops file: four-number arrays and one number.
fn parse_crops(text: &str) -> (Area, f64, Vec<Area>) {
    let numbers = |s: &str| -> Vec<f64> {
        s.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .filter(|t| !t.is_empty())
            .map(|t| t.parse().unwrap())
            .collect()
    };
    let field = |name: &str| -> &str {
        let start = text
            .find(&format!("\"{name}\""))
            .unwrap_or_else(|| panic!("no `{name}`"));
        let rest = &text[start + name.len() + 2..];
        let rest = &rest[rest.find(':').unwrap() + 1..];
        let end = match name {
            "subs" => rest.find("]]").map_or(rest.len(), |i| i + 2),
            "main" => rest.find(']').unwrap() + 1,
            _ => rest.find([',', '}']).unwrap(),
        };
        &rest[..end]
    };
    let area = |v: &[f64]| Area {
        x: v[0],
        y: v[1],
        width: v[2],
        height: v[3],
    };
    let main = area(&numbers(field("main")));
    let angle = numbers(field("angle")).first().copied().unwrap_or(0.0);
    let subs = numbers(field("subs")).chunks(4).map(area).collect();
    (main, angle, subs)
}

#[test]
#[ignore = "moves real scanner hardware and feeds film; run with --ignored"]
fn live_film_main_crop_sub_crops_one_pass() {
    let model = std::env::var("VERISCAN_LIVE_MODEL").expect("set VERISCAN_LIVE_MODEL");
    let out = PathBuf::from(std::env::var_os("VERISCAN_LIVE_OUT").expect("set VERISCAN_LIVE_OUT"));
    let trace =
        PathBuf::from(std::env::var_os("VERISCAN_LIVE_TRACE").expect("set VERISCAN_LIVE_TRACE"));
    let marker = std::env::var("VERISCAN_LIVE_APPROACH_MARKER")
        .expect("set VERISCAN_LIVE_APPROACH_MARKER to a backend trace message");
    assert!(!marker.trim().is_empty(), "the approach marker is empty");
    let dpi: f64 = std::env::var("VERISCAN_LIVE_DPI").map_or(1200.0, |v| v.parse().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let settings_path = out.join("settings.json");
    let crops_path = out.join("crops.json");
    assert!(
        !settings_path.exists() && !crops_path.exists(),
        "use a fresh output folder"
    );
    let base = out.clone();
    let prefs_path = settings_path.clone();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1024.0, 720.0))
        .wgpu()
        .build_eframe(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::ThemeMode::Dark);
            let mut ws = Workspace::new(
                Scanner::spawn_sane(None),
                Prefs::default(),
                Some(prefs_path.clone()),
                None,
            );
            ws.base_folder = base;
            VeriScanApp::new(ws)
        });

    wait(&mut h, "discovery", |ws| !ws.discovering);
    let device = ws(&h)
        .devices
        .iter()
        .find(|d| d.model.contains(&model))
        .unwrap_or_else(|| panic!("no `{model}`"))
        .name
        .clone();
    h.state_mut().workspace_mut().select_device(&device);
    wait(&mut h, "open", |ws| {
        ws.device.is_some() || ws.notice.is_some()
    });
    let film = ws(&h)
        .device
        .as_ref()
        .unwrap()
        .capabilities
        .sources
        .iter()
        .find(|s| s.contains("Transparency"))
        .cloned()
        .expect("the scanner's SANE backend must expose a Transparency source");
    h.state_mut().workspace_mut().set_source("Flatbed");
    wait(&mut h, "flatbed source", |ws| {
        ws.device.as_ref().unwrap().settings.source.as_deref() == Some("Flatbed")
    });
    h.state_mut().workspace_mut().set_resolution(300.0);
    wait(&mut h, "flatbed at 300 dpi", |ws| {
        ws.device.as_ref().unwrap().settings.resolution == Some(300.0)
    });
    h.state_mut().workspace_mut().set_source(&film);
    wait(&mut h, "source", |ws| ws.sub_crops_enabled());
    assert_eq!(
        ws(&h).device.as_ref().unwrap().settings.resolution,
        Some(600.0)
    );
    eprintln!("resolution after switch from Flatbed to {film}: 600 dpi");
    {
        let w = h.state_mut().workspace_mut();
        w.set_mode("Color");
        w.set_depth(16);
        w.set_resolution(dpi);
    }
    wait(&mut h, "settings", |ws| {
        let s = &ws.device.as_ref().unwrap().settings;
        s.mode.as_deref() == Some("Color") && s.depth == Some(16) && s.resolution == Some(dpi)
    });
    let caps = ws(&h).device.as_ref().unwrap().capabilities.clone();
    eprintln!(
        "film: {:?} {:?}, area {:?}",
        caps.resolutions, caps.depths, caps.geometry
    );

    eprintln!("preview:");
    click_footer(&h, "Preview");
    h.step();
    assert!(ws(&h).is_busy());
    assert_busy_repaints(&h);
    wait(&mut h, "preview", |ws| !ws.is_busy());
    let preview = ws(&h)
        .preview
        .clone()
        .unwrap_or_else(|| panic!("no preview: {:?}", ws(&h).notice))
        .image;
    eprintln!(
        "preview image: {} × {} px at {:.0} dpi, area {:?}",
        preview.width, preview.height, preview.dpi, preview.area
    );
    save_png(&preview, &out.join("preview.png"), u32::MAX);
    save_png(&preview, &out.join("preview-small.png"), 1400);
    let area = preview.area.unwrap();
    std::fs::write(
        out.join("preview.json"),
        format!(
            "{{\"dpi\": {}, \"area\": [{}, {}, {}, {}], \"pixels\": [{}, {}]}}\n",
            preview.dpi, area.x, area.y, area.width, area.height, preview.width, preview.height
        ),
    )
    .unwrap();
    h.render()
        .unwrap()
        .save(out.join("01-preview.png"))
        .unwrap();

    // Wait for the crops chosen from the preview.
    eprintln!("waiting for {}", crops_path.display());
    let start = Instant::now();
    while !crops_path.exists() {
        assert!(start.elapsed() < CROPS_TIMEOUT, "no crops.json");
        h.step();
        std::thread::sleep(Duration::from_millis(500));
    }
    std::thread::sleep(Duration::from_millis(300));
    let (main, angle, subs) = parse_crops(&std::fs::read_to_string(&crops_path).unwrap());
    assert_eq!(subs.len(), 3, "provide three sub-crops for the release run");
    eprintln!("crops: main {main:?}, angle {angle}, {} subs", subs.len());

    // Draw them through the canvas and Crop pane, as a user would.
    h.get_by_label("Crop").click();
    h.step();
    let view = h.state().canvas_viewport().unwrap();
    drag(
        &mut h,
        view.to_screen(main.x, main.y),
        view.to_screen(main.x + main.width, main.y + main.height),
    );
    assert_eq!(ws(&h).crop_tool, CropTool::Select);
    // Exact geometry through the numeric fields' model.
    {
        let w = h.state_mut().workspace_mut();
        w.set_crop(main);
        w.edit_crop(|c, b| c.rotate_to(angle, b));
    }
    for sub in &subs {
        h.get_by_label("Add sub-crop").click();
        h.step();
        let crops = ws(&h).crop.clone().unwrap();
        let view = h.state().canvas_viewport().unwrap();
        let (a, b) = (
            crops.to_source(sub.x, sub.y),
            crops.to_source(sub.x + sub.width, sub.y + sub.height),
        );
        drag(&mut h, view.to_screen(a.0, a.1), view.to_screen(b.0, b.1));
        // Snap to the requested geometry.
        if let Some(c) = h.state_mut().workspace_mut().crop.as_mut()
            && let Some(last) = c.subs.last_mut()
        {
            last.area = *sub;
        }
    }
    h.state_mut().workspace_mut().select_crop(Selected::Main);
    h.step();
    let crops = ws(&h).crop.clone().unwrap();
    assert_eq!(crops.subs.len(), subs.len());
    assert!(
        ws(&h).capture_blocker().is_none(),
        "{:?}",
        ws(&h).capture_blocker()
    );
    eprintln!("acquisition bounds: {:?}", crops.bounds());
    h.render().unwrap().save(out.join("02-crops.png")).unwrap();

    eprintln!("scan to cancel during approach:");
    cancel_at_approach(&mut h, &trace, &marker);

    eprintln!("recovery scan:");
    click_footer(&h, "Scan");
    h.step();
    assert!(ws(&h).is_busy());
    wait(&mut h, "scan", |ws| !ws.is_busy());
    assert!(ws(&h).notice.is_none(), "{:?}", ws(&h).notice);
    assert_eq!(ws(&h).session.len(), 3);
    for (i, capture) in ws(&h).session.iter().enumerate() {
        let image = &capture.image;
        eprintln!(
            "item {}: {} × {} px, {}-bit × {}, {:.0} dpi",
            i + 1,
            image.width,
            image.height,
            image.bits_per_channel(),
            image.channels,
            image.dpi
        );
        assert_eq!((image.bits_per_channel(), image.channels), (16, 3));
        save_png(image, &out.join(format!("item-{}.png", i + 1)), 1200);
    }
    h.render()
        .unwrap()
        .save(out.join("03-captured.png"))
        .unwrap();

    let profile_name = "Film TIFFs";
    {
        let ws = h.state_mut().workspace_mut();
        ws.export.format = Format::Tiff;
        ws.export.scope = Scope::All;
        ws.export.subfolder = Some("exports".into());
        ws.save_profile(profile_name).unwrap();
        ws.export.format = Format::Png;
        ws.export.subfolder = None;
        let prefs = Prefs::load(&settings_path);
        let profile = prefs
            .profiles
            .iter()
            .find(|profile| profile.name == profile_name)
            .unwrap();
        ws.apply_profile(&profile.id);
        assert!(matches!(ws.profile_state(), ProfileState::Applied { .. }));
    }
    h.step();
    click_footer(&h, "Export");
    h.step();
    wait(&mut h, "export profiled TIFFs", |ws| !ws.is_busy());
    for capture in &ws(&h).session {
        let tiff = capture.saved_to.as_ref().expect("saved TIFF");
        assert_eq!(tiff.parent(), Some(out.join("exports").as_path()));
        assert!(tiff.is_file() && tiff.extension().unwrap() == "tif");
        let mut image = tiff::decoder::Decoder::new(File::open(tiff).unwrap()).unwrap();
        assert_eq!(image.colortype().unwrap(), tiff::ColorType::RGB(16));
        eprintln!("saved {}", tiff.display());
    }
}

#[test]
fn live_film_crops_file_parses() {
    let (main, angle, subs) = parse_crops(
        r#"{"main": [12.5, 30, 36.2, 150.0], "angle": -1.25, "subs": [[1, 2, 34, 23.5], [1.5, 30, 34, 24]]}"#,
    );
    assert_eq!(
        (main.x, main.y, main.width, main.height),
        (12.5, 30.0, 36.2, 150.0)
    );
    assert_eq!(angle, -1.25);
    assert_eq!(subs.len(), 2);
    assert_eq!(
        (subs[1].x, subs[1].y, subs[1].width, subs[1].height),
        (1.5, 30.0, 34.0, 24.0)
    );
}
