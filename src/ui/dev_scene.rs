//! Development-only scene that shows every shared control in its idle,
//! busy, disabled, invalid, and focus states. Run with `--dev-scene`.

use std::time::{Duration, Instant};

use eframe::egui::{self, ComboBox, DragValue, Frame, Margin, RichText, ScrollArea, Ui};

use super::components::{
    ButtonState, action_button, hint, invalid, job_status, option_row, section,
};
use super::theme::{self, ThemeMode, tokens};
use crate::scanner::Progress;

pub struct DevScene {
    started: Instant,
    dpi: f64,
    mode: &'static str,
    focus_requested: bool,
}

impl Default for DevScene {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            dpi: 300.0,
            mode: "Color",
            focus_requested: false,
        }
    }
}

impl eframe::App for DevScene {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(tokens().panel)
                    .inner_margin(Margin::same(24)),
            )
            .show(ui, |ui| {
                ScrollArea::vertical().show(ui, |ui| self.contents(ui));
            });
    }
}

impl DevScene {
    fn contents(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("VeriScan shared controls").font(theme::heading()));
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let current = theme::mode();
                    if ui
                        .selectable_label(current == ThemeMode::Light, "Flatbed")
                        .clicked()
                    {
                        theme::apply(ui.ctx(), ThemeMode::Light);
                    }
                    if ui
                        .selectable_label(current == ThemeMode::Dark, "Darkroom")
                        .clicked()
                    {
                        theme::apply(ui.ctx(), ThemeMode::Dark);
                    }
                },
            );
        });
        hint(
            ui,
            "Development scene. Tab moves focus; the first button starts focused.",
        );

        section(ui, "Action buttons", |ui| {
            ui.horizontal(|ui| {
                let focused = action_button(ui, "Preview", true, ButtonState::Ready);
                if !self.focus_requested {
                    focused.request_focus();
                    self.focus_requested = true;
                }
                action_button(ui, "Scan", false, ButtonState::Ready);
                action_button(ui, "Scan", true, ButtonState::Busy);
                action_button(ui, "Preview", false, ButtonState::Busy);
                action_button(ui, "Export", false, ButtonState::Disabled);
                action_button(ui, "Export", true, ButtonState::Disabled);
            });
        });

        section(ui, "Option rows", |ui| {
            ui.set_max_width(320.0);
            option_row(ui, "Mode", |ui| {
                ComboBox::from_id_salt("dev.mode")
                    .selected_text(self.mode)
                    .show_ui(ui, |ui| {
                        for mode in ["Color", "Gray"] {
                            ui.selectable_value(&mut self.mode, mode, mode);
                        }
                    })
                    .response
            });
            option_row(ui, "Capture", |ui| {
                ui.add(
                    DragValue::new(&mut self.dpi)
                        .range(50.0..=4800.0)
                        .suffix(" dpi"),
                )
            });
            ui.add_enabled_ui(false, |ui| {
                option_row(ui, "Source", |ui| {
                    ComboBox::from_id_salt("dev.source")
                        .selected_text("Flatbed")
                        .show_ui(ui, |_| {})
                        .response
                });
            });
            hint(ui, "Source is disabled while the scanner is working.");
            option_row(ui, "Width", |ui| {
                let mut width = 260.0;
                ui.add(DragValue::new(&mut width).suffix(" mm"))
            });
            invalid(ui, "Width exceeds the 216.0 mm bed.");
        });

        section(ui, "Status", |ui| {
            let elapsed = self.started.elapsed();
            job_status(ui, "Preparing scanner", elapsed, Progress::Indeterminate);
            let fraction = (elapsed.as_secs_f32() / 10.0).fract();
            job_status(ui, "Scanning", elapsed, Progress::Fraction(fraction));
            job_status(ui, "Cancelling…", elapsed, Progress::Indeterminate);
            job_status(ui, "Saving files", elapsed, Progress::Indeterminate);
            ui.label(
                RichText::new("The scan failed: scanner error: Error during device I/O.")
                    .color(tokens().error),
            );
            ui.label(
                RichText::new("Could not save preferences: permission denied")
                    .color(tokens().warning),
            );
        });
    }
}
