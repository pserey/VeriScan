//! VeriScan desktop app.
//!
//! Options: `--simulated` uses a simulated scanner and does not touch saved
//! preferences; `--dev-scene` shows the shared controls; `--scale N` sets the
//! UI zoom factor.

use std::sync::Arc;

use eframe::egui;
use veriscan::logging;
use veriscan::prefs::{self, Prefs};
use veriscan::scanner::Scanner;
use veriscan::scanner::sim::{SimBackend, SimDevice};
use veriscan::ui::{APP_ICON, app::VeriScanApp, dev_scene::DevScene, theme};
use veriscan::workspace::Workspace;

struct Args {
    simulated: bool,
    dev_scene: bool,
    scale: Option<f32>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        simulated: false,
        dev_scene: false,
        scale: None,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--simulated" => args.simulated = true,
            "--dev-scene" => args.dev_scene = true,
            "--scale" => {
                let value = iter.next().ok_or("--scale needs a value")?;
                let scale: f32 = value
                    .parse()
                    .map_err(|_| format!("invalid scale `{value}`"))?;
                args.scale = Some(scale.clamp(0.5, 3.0));
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    Ok(args)
}

fn main() -> eframe::Result {
    let args = match parse_args() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("veriscan: {error}\nusage: veriscan [--simulated] [--dev-scene] [--scale N]");
            std::process::exit(2);
        }
    };
    if let Some(path) = logging::init(None) {
        log::info!("---- VeriScan started; logging to {}", path.display());
    }
    for (key, value) in logging::system_details() {
        log::info!("{key}: {value}");
    }
    log::info!(
        "scanner: {}",
        if args.simulated { "simulated" } else { "SANE" }
    );
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("VeriScan")
            .with_app_id("veriscan")
            .with_icon(Arc::clone(&APP_ICON))
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([560.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "VeriScan",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_fonts(&cc.egui_ctx);
            if let Some(scale) = args.scale {
                cc.egui_ctx.set_zoom_factor(scale);
            }
            if args.dev_scene {
                theme::apply(&cc.egui_ctx, theme::ThemeMode::Dark);
                return Ok(Box::new(DevScene::default()));
            }
            let ctx = cc.egui_ctx.clone();
            let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
            let (scanner, prefs, prefs_path) = if args.simulated {
                let devices = vec![SimDevice::flatbed_with_transparency("flatbed")];
                let scanner =
                    Scanner::spawn(move || Ok(SimBackend::new(devices).0), Some(waker.clone()));
                (scanner, Prefs::default(), None)
            } else {
                let path = prefs::default_path();
                let prefs = path.as_deref().map(Prefs::load).unwrap_or_default();
                (Scanner::spawn_sane(Some(waker.clone())), prefs, path)
            };
            theme::apply(&cc.egui_ctx, prefs.theme);
            let ws = Workspace::new(scanner, prefs, prefs_path, Some(waker));
            Ok(Box::new(VeriScanApp::new(ws)))
        }),
    )
}
