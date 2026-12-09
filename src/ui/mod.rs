//! The egui desktop interface.

use std::sync::{Arc, LazyLock};

use eframe::egui;

pub mod app;
pub mod canvas;
pub mod components;
pub mod dev_scene;
pub mod display;
pub mod icons;
pub mod inspector;
pub mod theme;

pub static APP_ICON: LazyLock<Arc<egui::IconData>> = LazyLock::new(|| {
    Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../../packaging/veriscan.png"))
            .expect("the embedded VeriScan icon must be a valid PNG"),
    )
});
