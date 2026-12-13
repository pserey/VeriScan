//! Drives the real workspace UI headlessly against the simulated scanner.
//!
//! Set `VERISCAN_UI_SHOTS=<dir>` to save rendered PNGs for review.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, CursorIcon, Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use veriscan::crop::Handle;
use veriscan::crop_set::Selected;
use veriscan::prefs::Prefs;
use veriscan::scanner::sim::{SimBackend, SimControl, SimDevice};
use veriscan::scanner::{Area, PreviewDpi, Scanner};
use veriscan::ui::app::VeriScanApp;
use veriscan::ui::theme;
use veriscan::workspace::{Action, CropTool, View, Workspace};

const REFERENCE: Vec2 = Vec2::new(1024.0, 720.0);
const TIMEOUT: Duration = Duration::from_secs(20);

fn harness(size: Vec2, zoom: f32) -> (Harness<'static, VeriScanApp>, Arc<SimControl>) {
    harness_with(SimDevice::flatbed_with_transparency("flatbed"), size, zoom)
}

fn harness_with(
    device: SimDevice,
    size: Vec2,
    zoom: f32,
) -> (Harness<'static, VeriScanApp>, Arc<SimControl>) {
    let (backend, control) = SimBackend::new(vec![device]);
    let mut backend = Some(backend);
    let harness = Harness::builder()
        .with_size(size)
        .wgpu()
        .build_eframe(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::ThemeMode::Dark);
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
    let crop = h.state().workspace().crop_area().expect("full-area crop");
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
    let dragged = h.state().workspace().crop_area().unwrap();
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
    let nudged = h.state().workspace().crop_area().unwrap();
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
    assert!(
        h.query_by_label_contains("Item 1").is_some(),
        "session thumbnail"
    );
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
    // the inspector moves beneath the canvas at the minimum window width.
    for (name, size, zoom) in [
        ("08-scaled-150", REFERENCE, 1.5),
        ("09-narrow", Vec2::new(560.0, 720.0), 1.0),
    ] {
        let (mut h, _) = harness(size, zoom);
        wait(&mut h, |ws| !ws.discovering);
        h.get_by_label("Open Simulated flatbed").click();
        wait(&mut h, |ws| ws.device.is_some());
        click_footer(&h, "Preview");
        wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
        h.get_by_role_and_label(Role::Image, "VeriScan");
        let refresh = h.get_by_label("Refresh").rect();
        let connected = h.get_by_label("Connected").rect();
        assert!(refresh.right() <= connected.left());
        assert!(connected.right() <= size.x);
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

#[test]
fn input_dropdowns_stay_aligned_when_switching_to_transparency() {
    for (name, size, zoom) in [
        ("film-selectors", REFERENCE, 1.0),
        ("film-selectors-scaled", REFERENCE, 1.5),
        ("film-selectors-narrow", Vec2::new(620.0, 720.0), 1.0),
    ] {
        let (mut h, _) = harness(size, zoom);
        wait(&mut h, |ws| !ws.discovering);
        h.get_by_label("Open Simulated flatbed").click();
        wait(&mut h, |ws| ws.device.is_some());

        let source = h.get_by_role_and_label(Role::ComboBox, "Source");
        let flatbed = source.rect();
        source.click_accesskit();
        h.run();
        h.get_by_label("Transparency Adapter").click();
        wait(&mut h, |ws| ws.sub_crops_enabled());

        let film = h.get_by_value("Transparency Adapter").rect();
        assert_eq!(flatbed.size(), film.size());
        for label in ["Mode", "Preview", "Capture", "Bit depth"] {
            let control = h.get_by_role_and_label(Role::ComboBox, label).rect();
            assert_eq!(film.left(), control.left(), "{label} left edge");
            assert_eq!(film.right(), control.right(), "{label} right edge");
        }
        shot(&mut h, name);
    }
}

#[test]
fn workspace_ui_distinguishes_preview_dpi_from_the_next_capture_estimate() {
    let (mut h, control) = harness(REFERENCE, 1.0);
    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    h.state_mut()
        .workspace_mut()
        .set_source("Transparency Adapter");
    wait(&mut h, Workspace::sub_crops_enabled);
    h.get_by_role_and_label(Role::ComboBox, "Capture")
        .click_accesskit();
    h.run();
    h.get_by_label("1200 dpi").click();
    wait(&mut h, |ws| {
        ws.device.as_ref().unwrap().settings.resolution == Some(1200.0)
    });
    h.get_by_value("Auto (600 dpi)");

    click_footer(&h, "Preview");
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    let ws = h.state().workspace();
    let preview = &ws.preview.as_ref().unwrap().image;
    assert_eq!(preview.dpi, 600.0);
    assert_eq!((preview.width, preview.height), (850, 5386));
    assert_eq!(
        ws.device.as_ref().unwrap().settings.resolution,
        Some(1200.0)
    );
    h.get_by_label_contains("Preview 600 dpi · Capture estimate 1200 dpi");
    shot(&mut h, "preview-and-capture-dpi");

    h.get_by_role_and_label(Role::ComboBox, "Preview")
        .click_accesskit();
    h.run();
    h.get_by_label("1200 dpi").click();
    h.step();
    assert_eq!(h.state().workspace().preview_dpi, PreviewDpi::Dpi(1200.0));
    h.get_by_label_contains("Preview 600 dpi · Capture estimate 1200 dpi");

    h.state_mut().workspace_mut().set_crop(Area {
        x: 0.0,
        y: 0.0,
        width: 25.4,
        height: 12.7,
    });
    h.step();
    click_footer(&h, "Scan");
    wait(&mut h, |ws| {
        ws.selected_capture().is_some() && !ws.is_busy()
    });
    let ws = h.state().workspace();
    let capture = &ws.selected_capture().unwrap().image;
    assert_eq!(capture.dpi, 1200.0);
    assert_eq!((capture.width, capture.height), (1200, 600));
    let acquisitions = control.acquisitions();
    assert_eq!(acquisitions.len(), 2);
    assert_eq!(
        (acquisitions[0].preview, acquisitions[0].dpi),
        (true, 600.0)
    );
    assert_eq!(
        (acquisitions[1].preview, acquisitions[1].dpi),
        (false, 1200.0)
    );
}

#[test]
fn workspace_ui_shows_incoming_preview_and_capture_rows() {
    let (mut h, control) = harness(REFERENCE, 1.0);
    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    {
        let mut behaviour = control.behaviour();
        behaviour.read_delay = Duration::from_millis(8);
        behaviour.chunk = 16 * 1024;
    }

    click_footer(&h, "Preview");
    wait(&mut h, |ws| ws.live_image.is_some());
    let ws = h.state().workspace();
    let live = ws.live_image.as_ref().unwrap();
    assert_eq!(live.view, View::Preview);
    assert!(ws.preview.is_none());
    let first_height = live.scan.height;
    wait(&mut h, |ws| {
        ws.live_image.as_ref().is_some_and(|image| {
            (first_height + 1..image.scan.expected_height).contains(&image.scan.height)
        })
    });
    h.get_by_role_and_label(Role::Image, "Live preview canvas");
    shot(&mut h, "live-preview");
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    assert!(h.state().workspace().live_image.is_none());
    h.get_by_role_and_label(Role::Image, "Preview canvas");

    click_footer(&h, "Scan");
    wait(&mut h, |ws| {
        ws.live_image.as_ref().is_some_and(|image| {
            (image.scan.expected_height / 4..image.scan.expected_height)
                .contains(&image.scan.height)
        })
    });
    let ws = h.state().workspace();
    assert_eq!(ws.live_image.as_ref().unwrap().view, View::Captured);
    assert!(ws.session.is_empty());
    h.get_by_role_and_label(Role::Image, "Live capture canvas");
    shot(&mut h, "live-capture");
    wait(&mut h, |ws| !ws.session.is_empty() && !ws.is_busy());
    assert!(h.state().workspace().live_image.is_none());
    h.get_by_role_and_label(Role::Image, "Captured image canvas");

    click_footer(&h, "Scan");
    wait(&mut h, |ws| ws.live_image.is_some());
    h.key_press(Key::Escape);
    h.step();
    assert!(h.state().workspace().live_image.is_none());
    wait(&mut h, |ws| !ws.is_busy());
    assert_eq!(h.state().workspace().session.len(), 1);
    h.get_by_role_and_label(Role::Image, "Captured image canvas");
}

#[test]
fn sub_crop_ui_film_strip_one_scan_three_items() {
    let (mut h, control) = harness(REFERENCE, 1.0);
    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    h.state_mut()
        .workspace_mut()
        .set_source("Transparency Adapter");
    wait(&mut h, |ws| ws.sub_crops_enabled());
    h.state_mut().workspace_mut().set_depth(16);
    wait(&mut h, |ws| {
        ws.device.as_ref().unwrap().settings.depth == Some(16)
    });
    click_footer(&h, "Preview");
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    h.get_by_label("Crop").click();
    h.step();

    let drag = |h: &mut Harness<'_, VeriScanApp>, from: (f64, f64), to: (f64, f64)| {
        let view = h.state().canvas_viewport().expect("canvas");
        let (a, b) = (view.to_screen(from.0, from.1), view.to_screen(to.0, to.1));
        h.drag_at(a);
        h.step();
        for i in 1..=6 {
            h.hover_at(a + (b - a) * (i as f32 / 6.0));
            h.step();
        }
        h.drop_at(b);
        h.step();
    };

    // Draw the main crop over most of the strip.
    drag(&mut h, (6.0, 8.0), (30.0, 150.0));
    let main = h.state().workspace().crop_area().expect("main crop");
    assert!(
        (main.width - 24.0).abs() < 0.5 && (main.height - 142.0).abs() < 0.5,
        "{main:?}"
    );
    assert_eq!(
        h.state().workspace().crop_tool,
        CropTool::Select,
        "back to selection"
    );

    // Inside a main crop smaller than the scan area, a drag moves it.
    drag(&mut h, (15.0, 60.0), (17.0, 61.0));
    let moved = h.state().workspace().crop_area().expect("main crop");
    assert!(
        (moved.x - main.x - 2.0).abs() < 0.5
            && (moved.y - main.y - 1.0).abs() < 0.5
            && (moved.width - main.width).abs() < 1e-6,
        "{moved:?}"
    );
    drag(&mut h, (17.0, 61.0), (15.0, 60.0));

    // An open hand where a drag moves the crop, none where it draws.
    let cursor = |h: &mut Harness<'_, VeriScanApp>, at: (f64, f64)| {
        let view = h.state().canvas_viewport().expect("canvas");
        h.hover_at(view.to_screen(at.0, at.1));
        h.step();
        h.output().platform_output.cursor_icon
    };
    assert_eq!(cursor(&mut h, (15.0, 60.0)), CursorIcon::Grab);
    assert_ne!(cursor(&mut h, (2.0, 60.0)), CursorIcon::Grab);

    // Three frames of different sizes with gaps.
    for (from, to) in [
        ((8.0, 12.0), (28.0, 44.0)),
        ((8.0, 52.0), (26.0, 80.0)),
        ((9.0, 90.0), (28.0, 140.0)),
    ] {
        h.get_by_label("Add sub-crop").click();
        h.step();
        drag(&mut h, from, to);
    }
    let crops = h.state().workspace().crop.clone().unwrap();
    assert_eq!(crops.subs.len(), 3);
    assert_eq!(
        crops.selected,
        Selected::Sub(crops.subs[2].id),
        "new sub-crop selected"
    );

    // Select the main crop by clicking an empty part of it, then rotate it
    // with the handle.
    let view = h.state().canvas_viewport().unwrap();
    h.get_by_label("Select main crop").click();
    h.step();
    let (cx, cy) = crops.centre();
    let centre = view.to_screen(cx, cy);
    let top = view.to_screen(cx, crops.main.y);
    let knob = top + (top - centre).normalized() * 26.0;
    let radius = knob.distance(centre);
    let turned = centre + Vec2::angled((-90.0f32 + 3.0).to_radians()) * radius;
    h.drag_at(knob);
    h.step();
    for i in 1..=6 {
        h.hover_at(knob + (turned - knob) * (i as f32 / 6.0));
        h.step();
    }
    h.drop_at(turned);
    h.step();
    let crops = h.state().workspace().crop.clone().unwrap();
    assert!((crops.angle - 3.0).abs() < 0.3, "angle {}", crops.angle);
    assert!(h.state().workspace().capture_blocker().is_none());
    shot(&mut h, "10-film-sub-crops");

    let before = control.acquisitions().len();
    click_footer(&h, "Scan");
    h.step();
    assert!(h.state().workspace().is_busy());
    wait(&mut h, |ws| !ws.is_busy());
    assert_eq!(
        control.acquisitions().len(),
        before + 1,
        "one capture request"
    );
    let ws = h.state().workspace();
    assert!(ws.notice.is_none(), "{:?}", ws.notice);
    assert_eq!(ws.session.len(), 3);
    for label in ["Item 1", "Item 2", "Item 3"] {
        assert!(h.query_by_label_contains(label).is_some(), "{label}");
    }
    shot(&mut h, "11-film-captured");
}

fn input_named<'a>(h: &'a Harness<'_, VeriScanApp>, label: &'a str) -> egui_kittest::Node<'a> {
    h.get(
        egui_kittest::kittest::By::new()
            .label(label)
            .role(egui::accesskit::Role::TextInput),
    )
}

fn tab_to(h: &mut Harness<'_, VeriScanApp>, label: &str) {
    for _ in 0..48 {
        if h.query_all_by_label(label).any(|node| node.is_focused()) {
            return;
        }
        h.key_press(Key::Tab);
        h.step();
    }
    panic!("Tab did not reach `{label}`");
}

fn press(h: &mut Harness<'_, VeriScanApp>, key: Key) {
    h.key_press(key);
    h.step();
}

fn type_width(h: &mut Harness<'_, VeriScanApp>, value: &str) {
    tab_to(h, "Width");
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.input_mut().events.push(egui::Event::Text(value.into()));
    h.step();
    press(h, Key::Enter);
}

#[test]
fn flatbed_preview_crop_scan_and_export_using_the_keyboard() {
    let (mut h, _) = harness(REFERENCE, 1.0);
    let base = std::env::temp_dir().join(format!("veriscan-ui-keyboard-{}", std::process::id()));
    h.state_mut().workspace_mut().set_base_folder(base.clone());
    wait(&mut h, |ws| !ws.discovering);
    tab_to(&mut h, "Open Simulated flatbed");
    press(&mut h, Key::Enter);
    wait(&mut h, |ws| ws.device.is_some());
    tab_to(&mut h, "Preview");
    press(&mut h, Key::Enter);
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    tab_to(&mut h, "Crop");
    press(&mut h, Key::Enter);
    type_width(&mut h, "90");
    assert_eq!(h.state().workspace().crop_area().unwrap().width, 90.0);
    tab_to(&mut h, "Scan");
    press(&mut h, Key::Enter);
    wait(&mut h, |ws| !ws.session.is_empty() && !ws.is_busy());
    tab_to(&mut h, "Export");
    press(&mut h, Key::Enter);
    wait(&mut h, |ws| !ws.is_busy());
    let capture = h.state().workspace().selected_capture().unwrap();
    assert!(capture.saved_to.as_ref().is_some_and(|path| path.is_file()));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn sub_crops_can_be_selected_edited_and_removed_with_the_keyboard() {
    let (mut h, _) = harness(REFERENCE, 1.0);
    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    h.state_mut()
        .workspace_mut()
        .set_source("Transparency Adapter");
    wait(&mut h, |ws| ws.sub_crops_enabled());
    click_footer(&h, "Preview");
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());

    let ws = h.state_mut().workspace_mut();
    for y in [10.0, 40.0] {
        ws.add_sub_crop(Area {
            x: 4.0,
            y,
            width: 20.0,
            height: 24.0,
        });
    }
    let [first, second] = ws.crop.as_ref().unwrap().subs[..] else {
        panic!("expected two sub-crops");
    };
    ws.select_crop(Selected::Main);

    tab_to(&mut h, "Crop");
    h.key_press(Key::Enter);
    h.step();
    tab_to(&mut h, "Preview canvas");
    h.key_press_modifiers(Modifiers::ALT, Key::ArrowRight);
    h.step();
    assert_eq!(
        h.state().workspace().crop.as_ref().unwrap().selected,
        Selected::Sub(first.id)
    );
    h.key_press_modifiers(Modifiers::ALT, Key::ArrowRight);
    h.step();
    assert_eq!(
        h.state().workspace().crop.as_ref().unwrap().selected,
        Selected::Sub(second.id)
    );
    h.key_press_modifiers(Modifiers::ALT, Key::ArrowLeft);
    h.step();
    h.key_press(Key::ArrowDown);
    h.step();
    let crops = h.state().workspace().crop.as_ref().unwrap();
    assert_eq!(crops.selected, Selected::Sub(first.id));
    assert!((crops.sub(first.id).unwrap().area.y - 10.1).abs() < 1e-6);

    type_width(&mut h, "18.5");
    assert_eq!(
        h.state()
            .workspace()
            .crop
            .as_ref()
            .unwrap()
            .sub(first.id)
            .unwrap()
            .area
            .width,
        18.5
    );

    tab_to(&mut h, "Preview canvas");
    h.key_press(Key::Delete);
    h.step();
    let crops = h.state().workspace().crop.as_ref().unwrap();
    assert_eq!(crops.selected, Selected::Main);
    assert_eq!(crops.subs, [second]);
}

/// Replaces the text of a field and commits it with Enter.
fn type_into(h: &mut Harness<'_, VeriScanApp>, label: &str, text: &str) {
    input_named(h, label).focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    input_named(h, label).type_text(text);
    h.step();
    h.key_press(Key::Enter);
    h.step();
}

#[test]
fn session_ui_colour_reorder_export_profile_and_confirmations() {
    let (mut h, control) = harness(REFERENCE, 1.0);
    let base = std::env::temp_dir().join(format!("veriscan-ui-phase4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    h.state_mut().workspace_mut().base_folder = base.clone();
    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    click_footer(&h, "Preview");
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    for _ in 0..3 {
        click_footer(&h, "Scan");
        h.step();
        wait(&mut h, |ws| !ws.is_busy());
    }
    let ids: Vec<u64> = h.state().workspace().session.iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), 3);

    // Colour: item 1 gets a typed gamma; item 2 keeps its own settings.
    h.get_by_label_contains("Item 1").click();
    h.step();
    h.get_by_label("Color").click();
    h.step();
    type_into(&mut h, "Gamma", "1.8");
    let ws = h.state().workspace();
    assert_eq!(ws.session[0].adjust.gamma, 1.8, "typed value committed");
    assert_eq!(ws.session[1].adjust.gamma, 1.0);
    // An invalid commit is rejected with a reason and changes nothing.
    type_into(&mut h, "Black point", "250");
    type_into(&mut h, "White point", "100");
    assert!(h.query_by_label_contains("above the black point").is_some());
    assert_eq!(h.state().workspace().session[0].adjust.white, 255.0);
    type_into(&mut h, "Black point", "0");
    shot(&mut h, "12-color-pane");
    h.get_by_label_contains("Item 2").click();
    h.step();
    assert_eq!(h.state().workspace().active_adjust().gamma, 1.0);

    // Reorder with the keyboard: Alt+Left on item 2 makes it first.
    h.get_by_label_contains("Item 2").focus();
    h.step();
    h.key_press_modifiers(Modifiers::ALT, Key::ArrowLeft);
    h.step();
    h.step();
    let order: Vec<u64> = h.state().workspace().session.iter().map(|c| c.id).collect();
    assert_eq!(order, [ids[1], ids[0], ids[2]]);

    // Output: PDF of the whole session into a profile subfolder.
    h.get_by_label("Output").click();
    h.step();
    {
        let ws = h.state_mut().workspace_mut();
        ws.export.format = veriscan::export::Format::Pdf;
        ws.export.subfolder = Some("exports".into());
    }
    h.step();
    type_into(&mut h, "Name", "Session PDF");
    h.get_by_label("Save profile").click();
    h.step();
    assert!(h.query_by_label_contains("Saved “Session PDF”").is_some());
    assert!(
        !base.join("exports").exists(),
        "saving a profile writes no files"
    );
    assert!(matches!(
        h.state().workspace().profile_state(),
        veriscan::workspace::ProfileState::Applied { ref name, .. } if name == "Session PDF"
    ));
    h.step();
    shot(&mut h, "13-output-pane");
    let acquisitions = control.acquisitions().len();
    click_footer(&h, "Export");
    h.step();
    wait(&mut h, |ws| !ws.is_busy());
    let pdf = h.state().workspace().session[0].saved_to.clone().unwrap();
    assert!(pdf.starts_with(base.join("exports")) && pdf.extension().unwrap() == "pdf");
    assert_eq!(
        control.acquisitions().len(),
        acquisitions,
        "export starts no device job"
    );
    shot(&mut h, "14-exported-pdf");

    // A colour change marks the item again, and closing asks first.
    h.get_by_label_contains("Item 3").click();
    h.step();
    h.get_by_label("Color").click();
    h.step();
    type_into(&mut h, "Brightness", "20");
    assert_eq!(h.state().workspace().unexported_count(), 1);
    h.input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    h.step();
    let cancelled = h
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(cancelled, "close held for confirmation");
    h.step();
    assert!(h.query_by_label("Close VeriScan?").is_some());
    shot(&mut h, "15-close-confirm");
    h.get_by_label("Keep working").click();
    h.step();
    assert!(h.state().confirmation().is_none());

    // New session asks while there are captures, then clears.
    h.get_by_label("New session").click();
    h.step();
    assert!(h.query_by_label("Start a new session?").is_some());
    // The dialog's button, above the session strip's.
    h.query_all_by_label("New session")
        .min_by(|a, b| a.rect().center().y.total_cmp(&b.rect().center().y))
        .unwrap()
        .click();
    h.step();
    h.step();
    assert!(h.state().workspace().session.is_empty());
    std::fs::remove_dir_all(&base).unwrap();
}

/// Opens the simulated flatbed and scans the full area once.
fn one_full_scan(h: &mut Harness<'_, VeriScanApp>) {
    wait(h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(h, |ws| ws.device.is_some());
    click_footer(h, "Scan");
    h.step();
    wait(h, |ws| ws.session.len() == 1 && !ws.is_busy());
}

#[test]
fn captured_items_rotate_flip_and_crop_from_the_session_and_canvas() {
    let (mut h, _control) = harness(REFERENCE, 1.0);
    one_full_scan(&mut h);
    for label in [
        "Crop item",
        "Rotate left",
        "Rotate right",
        "Flip horizontally",
    ] {
        assert_eq!(
            h.query_all_by_label(label).count(),
            1,
            "`{label}` should appear only once (in the canvas toolbar)"
        );
    }
    let (w, hgt) = {
        let c = &h.state().workspace().session[0];
        (c.image.width, c.image.height)
    };

    // `]` turns the shown item right and `[` turns it back.
    h.key_press(Key::CloseBracket);
    h.step();
    let c = &h.state().workspace().session[0];
    assert_eq!((c.image.width, c.image.height), (hgt, w));
    shot(&mut h, "15-rotated-right");
    h.key_press(Key::OpenBracket);
    h.step();
    assert!(!h.state().workspace().session[0].is_edited());

    // The flip icon mirrors the item; the item's context menu resets it.
    icon(&h, "Flip horizontally").click();
    h.step();
    h.step();
    assert!(h.state().workspace().session[0].edits.orientation.mirrored);
    shot(&mut h, "16-edit-icons");
    h.get_by_label_contains("Item 1").click_secondary();
    h.step();
    h.step();
    h.get_by_label("Reset edits").click();
    h.step();
    h.step();
    assert!(!h.state().workspace().session[0].is_edited());
    assert!(h.query_by_label("Reset edits").is_none(), "the menu closed");

    // The canvas toolbar's Crop opens the whole scan with the crop on top.
    crop_tool_click(&mut h);
    let view = h.state().canvas_viewport().expect("canvas drawn");
    let dpi = h.state().workspace().session[0].image.dpi;
    let mm = |px: u32| f64::from(px) * 25.4 / dpi;
    // Drag the bottom-right corner to the middle of the scan.
    let from = view.to_screen(mm(w), mm(hgt));
    let to = view.to_screen(mm(w) / 2.0, mm(hgt) / 2.0);
    h.drag_at(from);
    h.step();
    for i in 1..=5 {
        h.hover_at(from + (to - from) * (i as f32 / 5.0));
        h.step();
    }
    h.drop_at(to);
    h.step();
    shot(&mut h, "17-post-crop");
    let draft = h.state().workspace().post_crop.as_ref().unwrap().draft;
    assert!(draft.width.abs_diff(w / 2) <= 2, "{draft:?}");
    assert!(draft.height.abs_diff(hgt / 2) <= 2, "{draft:?}");
    // Enter applies the crop.
    h.key_press(Key::Enter);
    h.step();
    let ws = h.state().workspace();
    assert!(ws.post_crop.is_none());
    assert_eq!(
        (ws.session[0].image.width, ws.session[0].image.height),
        (draft.width, draft.height)
    );
    // Escape leaves a crop edit without changing the item.
    crop_tool_click(&mut h);
    h.key_press(Key::Escape);
    h.step();
    assert!(h.state().workspace().post_crop.is_none());
    assert_eq!(h.state().workspace().session[0].edits.crop, draft);

    // Output has Browse; this scanner offers no calibration.
    h.get_by_label("Output").click();
    h.step();
    assert!(h.query_by_label("Browse…").is_some());
    h.get_by_label("Input").click();
    h.step();
    assert!(h.query_by_label("Calibrate").is_none());
}

/// The canvas toolbar's copy of an edit icon (the session strip has one too).
fn icon<'a>(h: &'a Harness<'_, VeriScanApp>, label: &'a str) -> egui_kittest::Node<'a> {
    h.query_all_by_label(label)
        .min_by(|a, b| a.rect().center().y.total_cmp(&b.rect().center().y))
        .unwrap_or_else(|| panic!("no `{label}` icon"))
}

fn crop_tool_click(h: &mut Harness<'_, VeriScanApp>) {
    icon(h, "Crop item").click();
    h.step();
    h.step();
    assert!(h.state().workspace().post_crop.is_some());
}

#[test]
fn calibrate_button_runs_the_drivers_calibration() {
    let device = SimDevice {
        calibrate: true,
        ..SimDevice::flatbed_with_transparency("flatbed")
    };
    let (mut h, control) = harness_with(device, REFERENCE, 1.0);
    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    control.behaviour().calibrate_delay = Duration::from_millis(300);
    h.get_by_label("Calibrate").click();
    h.step();
    h.step();
    assert_eq!(
        h.state().workspace().job.as_ref().map(|j| j.action),
        Some(Action::Calibrate)
    );
    assert!(h.query_by_label_contains("Calibrating").is_some());
    shot(&mut h, "18-calibrating");
    wait(&mut h, |ws| !ws.is_busy());
    assert_eq!(control.calibrations(), 1);
    assert!(
        h.query_by_label_contains("Calibrated for Flatbed")
            .is_some()
    );
}

#[test]
fn shift_selected_items_rotate_and_flip_together() {
    let (mut h, _control) = harness(REFERENCE, 1.0);
    one_full_scan(&mut h);
    for _ in 0..2 {
        click_footer(&h, "Scan");
        h.step();
        wait(&mut h, |ws| !ws.is_busy());
    }
    let size = |h: &Harness<'_, VeriScanApp>, i: usize| {
        let c = &h.state().workspace().session[i];
        (c.image.width, c.image.height)
    };
    let (w, hgt) = size(&h, 0);

    h.get_by_label_contains("Item 1").click();
    h.step();
    h.get_by_label_contains("Item 2")
        .click_modifiers(Modifiers::SHIFT);
    h.step();
    h.step();
    assert_eq!(h.state().workspace().selected_ids().len(), 2);
    assert!(
        h.query_by_label("Session").is_some(),
        "the heading stays the same"
    );

    // `]` turns both selected items; item 3 is untouched.
    h.key_press(Key::CloseBracket);
    h.step();
    assert_eq!(size(&h, 0), (hgt, w));
    assert_eq!(size(&h, 1), (hgt, w));
    assert_eq!(size(&h, 2), (w, hgt));
    icon(&h, "Flip horizontally").click();
    h.step();
    h.step();
    let ws = h.state().workspace();
    assert!(ws.session[0].edits.orientation.mirrored && ws.session[1].edits.orientation.mirrored);
    assert!(!ws.session[2].is_edited());
    shot(&mut h, "19-batch-selection");

    // Crop is for one item at a time.
    icon(&h, "Crop item").click();
    h.step();
    assert!(h.state().workspace().post_crop.is_none());
}

#[test]
fn item_crop_turns_with_its_rotation_handle() {
    let (mut h, _control) = harness(REFERENCE, 1.0);
    one_full_scan(&mut h);
    let (w, hgt) = {
        let c = &h.state().workspace().session[0];
        (c.image.width, c.image.height)
    };
    crop_tool_click(&mut h);
    // Shrink the crop to the middle so a turn fits on the scan.
    let inner = veriscan::edit::PixelRect {
        x: w / 4,
        y: hgt / 4,
        width: w / 2,
        height: hgt / 2,
    };
    h.state_mut()
        .workspace_mut()
        .set_post_crop_draft(inner, 0.0);
    h.step();
    let view = h.state().canvas_viewport().expect("canvas drawn");
    let dpi = h.state().workspace().session[0].image.dpi;
    let mm = |px: u32| f64::from(px) * 25.4 / dpi;
    // The knob hangs above the top edge's centre; drag it to the right.
    let top = view.to_screen(mm(w / 2), mm(hgt / 4));
    let knob = top - Vec2::new(0.0, 26.0);
    let centre = view.to_screen(mm(w / 2), mm(hgt / 2));
    let to = centre + (knob - centre).length() * Vec2::new(0.26, -0.97);
    h.drag_at(knob);
    h.step();
    for i in 1..=5 {
        h.hover_at(knob + (to - knob) * (i as f32 / 5.0));
        h.step();
    }
    h.drop_at(to);
    h.step();
    shot(&mut h, "20-item-crop-turned");
    let angle = h.state().workspace().post_crop.as_ref().unwrap().angle;
    assert!(
        (angle - 15.0).abs() < 2.0,
        "turned clockwise about 15°: {angle}"
    );
    h.key_press(Key::Enter);
    h.step();
    let c = &h.state().workspace().session[0];
    assert!(h.state().workspace().post_crop.is_none());
    assert!((c.edits.angle - angle).abs() < 1e-9);
    assert_eq!((c.image.width, c.image.height), (inner.width, inner.height));
}

#[test]
fn theme_switcher_toggles_between_darkroom_and_flatbed_and_persists() {
    let dir = std::env::temp_dir().join(format!("veriscan-ui-theme-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let prefs_path = dir.join("settings.json");
    let path_for_ws = prefs_path.clone();

    let (backend, _control) =
        SimBackend::new(vec![SimDevice::flatbed_with_transparency("flatbed")]);
    let mut backend = Some(backend);
    let mut h = Harness::builder()
        .with_size(REFERENCE)
        .wgpu()
        .build_eframe(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::ThemeMode::Dark);
            let backend = backend.take().expect("built once");
            let scanner = Scanner::spawn(move || Ok(backend), None);
            VeriScanApp::new(Workspace::new(
                scanner,
                Prefs::default(),
                Some(path_for_ws.clone()),
                None,
            ))
        });

    wait(&mut h, |ws| !ws.discovering);
    h.get_by_label("Open Simulated flatbed").click();
    wait(&mut h, |ws| ws.device.is_some());
    assert_eq!(h.state().workspace().theme(), theme::ThemeMode::Dark);

    // Switch to Flatbed (light) and verify state + persistence.
    h.get_by_label("Flatbed").click();
    h.step();
    h.step();
    assert_eq!(h.state().workspace().theme(), theme::ThemeMode::Light);
    assert_eq!(Prefs::load(&prefs_path).theme, theme::ThemeMode::Light);

    click_footer(&h, "Preview");
    wait(&mut h, |ws| ws.preview.is_some() && !ws.is_busy());
    shot(&mut h, "21-flatbed-preview");

    click_footer(&h, "Scan");
    h.step();
    wait(&mut h, |ws| !ws.session.is_empty() && !ws.is_busy());
    h.get_by_label("Output").click();
    h.step();
    h.step();
    shot(&mut h, "22-flatbed-captured-output");

    // Switch back to Darkroom (dark) and verify persistence.
    h.get_by_label("Darkroom").click();
    h.step();
    h.step();
    assert_eq!(h.state().workspace().theme(), theme::ThemeMode::Dark);
    assert_eq!(Prefs::load(&prefs_path).theme, theme::ThemeMode::Dark);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn export_numbering_toggle_controls_custom_and_automatic_names() {
    let dir = std::env::temp_dir().join(format!("veriscan-ui-numbering-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let (mut h, _control) = harness(Vec2::new(1280.0, 960.0), 1.0);
    one_full_scan(&mut h);
    h.state_mut().workspace_mut().base_folder = dir.clone();
    h.get_by_label("Output").click();
    h.step();
    h.step();

    // Numbering starts enabled: Automatic shows `-001.tif`.
    assert!(h.state().workspace().export.numbering);
    assert!(h.query_by_label_contains("-001.tif").is_some());

    // Turning numbering off drops the suffix on Automatic naming too.
    h.get_by_label("Numbering").click();
    h.step();
    h.step();
    assert!(!h.state().workspace().export.numbering);
    assert!(h.query_by_label_contains("-001.tif").is_none());

    // Custom naming with numbering off previews and writes `Scan.tif`, then falls back to `Scan-001.tif`.
    h.get_by_label("Custom").click();
    h.step();
    h.step();
    assert!(h.query_by_label("Next: Scan.tif").is_some());

    click_footer(&h, "Export");
    h.step();
    wait(&mut h, |ws| !ws.is_busy());
    h.step();
    assert!(dir.join("Scan.tif").exists());
    assert!(h.query_by_label("Next: Scan-001.tif").is_some());

    click_footer(&h, "Export");
    h.step();
    wait(&mut h, |ws| !ws.is_busy());
    assert!(dir.join("Scan-001.tif").exists());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn double_clicking_colour_slider_handle_or_label_resets_to_neutral() {
    let double_click_at = |h: &mut Harness<'_, VeriScanApp>, pos: egui::Pos2| {
        h.hover_at(pos);
        h.step();
        for _ in 0..2 {
            h.input_mut().events.push(egui::Event::PointerMoved(pos));
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            });
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
            h.step();
        }
    };

    let (mut h, _control) = harness(Vec2::new(1280.0, 960.0), 1.0);
    one_full_scan(&mut h);
    h.get_by_label("Color").click();
    h.step();
    h.step();

    // Move Gamma and Brightness away from their neutral values.
    {
        let ws = h.state_mut().workspace_mut();
        ws.commit_adjust(veriscan::color::Setting::Gamma, 1.8)
            .unwrap();
        ws.commit_adjust(veriscan::color::Setting::Brightness, 40.0)
            .unwrap();
    }
    h.step();
    h.step();

    // Double-click the Gamma slider's handle to reset it to 1.00.
    let slider = h.get_by_role_and_label(Role::Slider, "Gamma").rect();
    let rail = slider.shrink2(Vec2::new(slider.height() / 2.0, 0.0));
    let (min, max) = veriscan::color::Setting::Gamma.range();
    let handle_x = rail.left() + ((1.8 - min) / (max - min)) as f32 * rail.width();
    let handle = egui::pos2(handle_x, rail.center().y);
    double_click_at(&mut h, handle);
    h.step();
    assert!(
        (h.state().workspace().active_adjust().gamma - 1.0).abs() < 1e-6,
        "gamma reset to neutral: {}",
        h.state().workspace().active_adjust().gamma
    );
    assert_eq!(
        h.get_by_role_and_label(Role::TextInput, "Gamma")
            .value()
            .as_deref(),
        Some("1.00")
    );

    // Double-click the Brightness label to reset it to 0.
    let label = h
        .get_by_role_and_label(Role::Label, "Brightness")
        .rect()
        .center();
    double_click_at(&mut h, label);
    h.step();
    assert!(
        h.state().workspace().active_adjust().brightness.abs() < 1e-6,
        "brightness reset to neutral: {}",
        h.state().workspace().active_adjust().brightness
    );
    assert_eq!(
        h.get_by_role_and_label(Role::TextInput, "Brightness")
            .value()
            .as_deref(),
        Some("0")
    );
}

#[test]
fn post_crop_matches_preview_draw_cursor_nudge_and_zoom() {
    let (mut h, _control) = harness(REFERENCE, 1.0);
    one_full_scan(&mut h);
    let (w, hgt, dpi) = {
        let c = &h.state().workspace().session[0];
        (c.image.width, c.image.height, c.image.dpi)
    };
    let mm = |px: f64| px * 25.4 / dpi;

    crop_tool_click(&mut h);
    let view = h.state().canvas_viewport().expect("canvas");

    // 1. On a full-frame re-crop, hovering inside does NOT show a hand cursor.
    let mid = view.to_screen(mm(f64::from(w) / 2.0), mm(f64::from(hgt) / 2.0));
    h.hover_at(mid);
    h.step();
    assert_ne!(h.output().platform_output.cursor_icon, CursorIcon::Grab);

    // 2. Ctrl+scroll zooms in during re-crop, and plain scroll pans once zoomed.
    let zoom_before = h.state().canvas_viewport().unwrap().zoom;
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0.0, 2.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::CTRL,
        source: egui::MouseWheelSource::Wheel,
    });
    h.step();
    h.step();
    let after_zoom = h.state().canvas_viewport().unwrap();
    assert!(
        after_zoom.zoom > zoom_before,
        "Ctrl+scroll should zoom in during re-crop ({} -> {})",
        zoom_before,
        after_zoom.zoom
    );

    let pan_before = after_zoom.pan;
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(30.0, -20.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    });
    h.step();
    h.step();
    let after_pan = h.state().canvas_viewport().unwrap();
    assert_ne!(after_pan.pan, pan_before, "scroll should pan while zoomed");

    // Reset zoom to Fit before dragging.
    h.get_by_label("Fit").click();
    h.step();
    h.step();
    let view = h.state().canvas_viewport().expect("canvas");

    // 3. First drag inside a full-frame re-crop draws a new crop.
    let from = view.to_screen(mm(f64::from(w) * 0.2), mm(f64::from(hgt) * 0.2));
    let to = view.to_screen(mm(f64::from(w) * 0.6), mm(f64::from(hgt) * 0.6));
    h.drag_at(from);
    h.step();
    for i in 1..=5 {
        h.hover_at(from + (to - from) * (i as f32 / 5.0));
        h.step();
    }
    h.drop_at(to);
    h.step();
    let drawn = h.state().workspace().post_crop.as_ref().unwrap().draft;
    assert!(
        drawn.width < w * 3 / 4 && drawn.height < hgt * 3 / 4,
        "dragging inside full frame should draw a new crop: {drawn:?}"
    );

    // 4. Hand cursor appears inside the smaller crop, and not outside it.
    let inside = view.to_screen(
        mm(f64::from(drawn.x) + f64::from(drawn.width) / 2.0),
        mm(f64::from(drawn.y) + f64::from(drawn.height) / 2.0),
    );
    let outside = view.to_screen(mm(f64::from(w) * 0.85), mm(f64::from(hgt) * 0.85));
    h.hover_at(inside);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Grab);
    h.hover_at(outside);
    h.step();
    assert_ne!(h.output().platform_output.cursor_icon, CursorIcon::Grab);

    // 5. Arrow keys nudge the re-crop; Shift moves by a larger step.
    let before_nudge = h.state().workspace().post_crop.as_ref().unwrap().draft;
    h.key_press(Key::ArrowRight);
    h.step();
    let after_right = h.state().workspace().post_crop.as_ref().unwrap().draft;
    assert!(
        after_right.x > before_nudge.x,
        "ArrowRight should nudge right: {before_nudge:?} -> {after_right:?}"
    );
    let small_step = after_right.x - before_nudge.x;

    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    h.step();
    let after_shift_down = h.state().workspace().post_crop.as_ref().unwrap().draft;
    assert!(
        after_shift_down.y - after_right.y > small_step,
        "Shift+ArrowDown should nudge by a larger step: {after_right:?} -> {after_shift_down:?}"
    );
}
