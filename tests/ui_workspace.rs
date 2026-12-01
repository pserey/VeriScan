//! Drives the real workspace UI headlessly against the simulated scanner.
//!
//! Set `VERISCAN_UI_SHOTS=<dir>` to save rendered PNGs for review.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use veriscan::crop::Handle;
use veriscan::prefs::Prefs;
use veriscan::scanner::Scanner;
use veriscan::scanner::sim::{SimBackend, SimControl, SimDevice};
use veriscan::ui::app::VeriScanApp;
use veriscan::ui::theme;
use veriscan::workspace::{Action, View, Workspace};

const REFERENCE: Vec2 = Vec2::new(1024.0, 720.0);
const TIMEOUT: Duration = Duration::from_secs(20);

fn harness(size: Vec2, zoom: f32) -> (Harness<'static, VeriScanApp>, Arc<SimControl>) {
    let (backend, control) = SimBackend::new(vec![SimDevice::flatbed_with_transparency("flatbed")]);
    let mut backend = Some(backend);
    let harness = Harness::builder()
        .with_size(size)
        .wgpu()
        .build_eframe(move |cc| {
            theme::apply(&cc.egui_ctx);
            cc.egui_ctx.set_zoom_factor(zoom);
            let backend = backend.take().expect("built once");
            let scanner = Scanner::spawn(move || Ok(backend), None);
            VeriScanApp::new(Workspace::new(scanner, Prefs::default(), None, None))
        });
    (harness, control)
}

/// Steps frames in real time until `done` holds.
fn wait(h: &mut Harness<'_, VeriScanApp>, done: impl Fn(&Workspace) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !done(h.state().workspace()) {
        assert!(Instant::now() < deadline, "timed out");
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    h.step();
}

/// The lowest (footer) button with this label.
fn click_footer(h: &Harness<'_, VeriScanApp>, label: &str) {
    let node = h
        .query_all_by_label(label)
        .max_by(|a, b| a.rect().center().y.total_cmp(&b.rect().center().y))
        .unwrap_or_else(|| panic!("no `{label}` button"));
    node.click();
}

fn shot(h: &mut Harness<'_, VeriScanApp>, name: &str) {
    let Some(dir) = std::env::var_os("VERISCAN_UI_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let image = h.render().expect("render");
    image.save(dir.join(format!("{name}.png"))).unwrap();
}

#[test]
fn workspace_ui_preview_crop_scan_export_at_reference_size() {
    let (mut h, control) = harness(REFERENCE, 1.0);
    wait(&mut h, |ws| !ws.discovering);
    shot(&mut h, "01-found");

    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    shot(&mut h, "02-opened");

    // Busy feedback appears on the frame that accepts the click.
    control.behaviour().start_delay = Duration::from_millis(400);
    click_footer(&h, "Preview");
    h.step();
    let job = h
        .state()
        .workspace()
        .job
        .clone()
        .expect("busy on the same frame");
    assert_eq!(job.action, Action::Preview);
    // The worker is blocked in start; the app keeps asking for repaints so
    // the elapsed counter advances.
    let repaint = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(
        repaint <= Duration::from_millis(100),
        "repaint delay {repaint:?}"
    );
    std::thread::sleep(Duration::from_millis(150));
    h.step();
    assert!(h.state().workspace().job.as_ref().unwrap().elapsed() >= Duration::from_millis(150));
    shot(&mut h, "03-preparing");
    control.behaviour().start_delay = Duration::ZERO;
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    shot(&mut h, "04-preview");

    // Drag the bottom-right handle up and left by 50 mm.
    let view = h.state().canvas_viewport().expect("canvas drawn");
    let crop = h.state().workspace().crop.expect("full-area crop");
    let (x, y) = Handle::SE.position(crop);
    let from = view.to_screen(x, y);
    let to = view.to_screen(x - 50.0, y - 50.0);
    h.drag_at(from);
    h.step();
    for i in 1..=5 {
        h.hover_at(from + (to - from) * (i as f32 / 5.0));
        h.step();
    }
    h.drop_at(to);
    h.step();
    let dragged = h.state().workspace().crop.unwrap();
    assert!(
        (dragged.width - (crop.width - 50.0)).abs() < 0.5,
        "{dragged:?}"
    );
    assert!(
        (dragged.height - (crop.height - 50.0)).abs() < 0.5,
        "{dragged:?}"
    );

    // The canvas has focus after the drag: Shift+Right nudges 1 mm.
    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowRight);
    h.step();
    h.key_press(Key::ArrowDown);
    h.step();
    let nudged = h.state().workspace().crop.unwrap();
    assert!((nudged.x - (dragged.x + 1.0)).abs() < 1e-6, "{nudged:?}");
    assert!((nudged.y - (dragged.y + 0.1)).abs() < 1e-6, "{nudged:?}");
    shot(&mut h, "05-cropped");

    click_footer(&h, "Scan");
    h.step();
    assert_eq!(
        h.state().workspace().job.as_ref().unwrap().action,
        Action::Scan
    );
    wait(&mut h, |ws| !ws.session.is_empty() && !ws.is_busy());
    let ws = h.state().workspace();
    assert_eq!(ws.view, View::Captured);
    let acquired = control.acquisitions().pop().unwrap();
    assert!((acquired.area.width - nudged.width).abs() < 1e-6);
    assert!(h.query_by_label("Item 1").is_some(), "session thumbnail");
    shot(&mut h, "06-captured");

    let dir = std::env::temp_dir().join(format!("veriscan-ui-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    h.state_mut().workspace_mut().set_base_folder(dir.clone());
    click_footer(&h, "Export");
    h.step();
    let job = h.state().workspace().job.clone();
    assert_eq!(
        job.map(|j| j.action),
        Some(Action::Export),
        "Saving files at once"
    );
    wait(&mut h, |ws| !ws.is_busy());
    let saved = h
        .state()
        .workspace()
        .selected_capture()
        .unwrap()
        .saved_to
        .clone();
    assert!(saved.is_some_and(|p| p.exists()));
    shot(&mut h, "07-exported");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn workspace_ui_with_enlarged_text_and_narrow_window() {
    // 150% UI scale at the reference size, then a window narrow enough that
    // the inspector moves beneath the canvas.
    for (name, size, zoom) in [
        ("08-scaled-150", REFERENCE, 1.5),
        ("09-narrow", Vec2::new(620.0, 720.0), 1.0),
    ] {
        let (mut h, _) = harness(size, zoom);
        wait(&mut h, |ws| !ws.discovering);
        h.get_by_label("Open Simulated flatbed").click();
        wait(&mut h, |ws| ws.device.is_some());
        click_footer(&h, "Preview");
        wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
        // Every action stays reachable.
        for label in [
            "Preview", "Scan", "Export", "Input", "Crop", "Color", "Output",
        ] {
            assert!(
                h.query_all_by_label(label).next().is_some(),
                "{name}: `{label}` missing"
            );
        }
        shot(&mut h, name);
    }
}
