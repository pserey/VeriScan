//! The inspector: Input, Crop, Color, and Output panes.

use std::path::PathBuf;

use eframe::egui::{self, ComboBox, DragValue, RichText, ScrollArea, TextEdit, Ui};

use super::components::{hint, invalid, option_row, section};
use super::theme::{GAP, tokens};
use crate::crop::{Field, Preset};
use crate::crop_set::Selected;
use crate::export;
use crate::scanner::{PreviewDpi, Resolutions, auto_preview_dpi};
use crate::workspace::{CropTool, Workspace};

/// Stable pane identifiers, in inspector order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaneId {
    #[default]
    Input,
    Crop,
    Color,
    Output,
}

impl PaneId {
    pub const ALL: [PaneId; 4] = [PaneId::Input, PaneId::Crop, PaneId::Color, PaneId::Output];

    pub fn id(self) -> &'static str {
        match self {
            PaneId::Input => "input",
            PaneId::Crop => "crop",
            PaneId::Color => "color",
            PaneId::Output => "output",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PaneId::Input => "Input",
            PaneId::Crop => "Crop",
            PaneId::Color => "Color",
            PaneId::Output => "Output",
        }
    }
}

/// Inspector state that lives outside the workspace.
#[derive(Debug, Default)]
pub struct InspectorState {
    pub active: PaneId,
    folder_text: Option<String>,
}

pub fn show(ui: &mut Ui, ws: &mut Workspace, state: &mut InspectorState) {
    ui.horizontal(|ui| {
        for pane in PaneId::ALL {
            let selected = state.active == pane;
            let button = egui::Button::selectable(selected, pane.label());
            if ui.add(button).clicked() {
                state.active = pane;
            }
        }
    });
    ui.separator();
    ScrollArea::vertical()
        .id_salt("inspector-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match state.active {
                PaneId::Input => input_pane(ui, ws),
                PaneId::Crop => crop_pane(ui, ws),
                PaneId::Color => color_pane(ui),
                PaneId::Output => output_pane(ui, ws, state),
            }
        });
}

fn dpi_label(dpi: f64) -> String {
    format!("{dpi:.0} dpi")
}

fn depth_label(mode: Option<&str>, depth: u32) -> String {
    match mode {
        Some("Color") => format!("{}-bit RGB", depth * 3),
        _ => format!("{depth}-bit grayscale"),
    }
}

/// Discrete values to offer for a resolution range.
fn resolution_choices(resolutions: &Resolutions) -> Vec<f64> {
    match resolutions {
        Resolutions::List(values) => values.clone(),
        Resolutions::Range { .. } => {
            let mut values: Vec<f64> = [
                75.0, 100.0, 150.0, 200.0, 300.0, 400.0, 600.0, 1200.0, 2400.0, 4800.0,
            ]
            .into_iter()
            .filter(|v| resolutions.supports(*v))
            .collect();
            if values.is_empty() {
                values.push(resolutions.lowest());
            }
            values
        }
    }
}

fn input_pane(ui: &mut Ui, ws: &mut Workspace) {
    let Some(device) = ws.device.clone() else {
        hint(ui, "Open a scanner to choose its settings.");
        return;
    };
    let caps = &device.capabilities;
    let settings = &device.settings;
    let enabled = ws.can_change_input();

    section(ui, "Source and mode", |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            option_row(ui, "Source", |ui| {
                if caps.sources.len() > 1 {
                    let current = settings.source.clone().unwrap_or_default();
                    ComboBox::from_id_salt("input.source")
                        .selected_text(&current)
                        .show_ui(ui, |ui| {
                            for source in &caps.sources {
                                if ui.selectable_label(*source == current, source).clicked() {
                                    ws.set_source(source);
                                }
                            }
                        })
                        .response
                } else {
                    let effective = settings
                        .source
                        .clone()
                        .or_else(|| caps.sources.first().cloned())
                        .unwrap_or_else(|| "Flatbed".into());
                    ui.label(effective)
                }
            });
            option_row(ui, "Mode", |ui| {
                let current = settings.mode.clone().unwrap_or_default();
                ComboBox::from_id_salt("input.mode")
                    .selected_text(&current)
                    .show_ui(ui, |ui| {
                        for mode in caps.modes.iter().filter(|m| *m != "Lineart") {
                            if ui.selectable_label(*mode == current, mode).clicked() {
                                ws.set_mode(mode);
                            }
                        }
                    })
                    .response
            });
        });
    });

    section(ui, "Resolution and depth", |ui| {
        let Some(resolutions) = &caps.resolutions else {
            invalid(ui, "This scanner does not report its resolutions.");
            return;
        };
        let choices = resolution_choices(resolutions);
        option_row(ui, "Preview", |ui| {
            let auto = auto_preview_dpi(resolutions, caps.geometry);
            let text = match ws.preview_dpi {
                PreviewDpi::Auto => format!("Auto ({})", dpi_label(auto)),
                PreviewDpi::Dpi(dpi) => dpi_label(dpi),
            };
            ComboBox::from_id_salt("input.preview-dpi")
                .selected_text(text)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            ws.preview_dpi == PreviewDpi::Auto,
                            format!("Auto ({})", dpi_label(auto)),
                        )
                        .clicked()
                    {
                        ws.preview_dpi = PreviewDpi::Auto;
                    }
                    for dpi in &choices {
                        let selected = ws.preview_dpi == PreviewDpi::Dpi(*dpi);
                        if ui.selectable_label(selected, dpi_label(*dpi)).clicked() {
                            ws.preview_dpi = PreviewDpi::Dpi(*dpi);
                        }
                    }
                })
                .response
        });
        ui.add_enabled_ui(enabled, |ui| {
            option_row(ui, "Capture", |ui| match resolutions {
                Resolutions::List(values) => {
                    let current = settings.resolution;
                    ComboBox::from_id_salt("input.capture-dpi")
                        .selected_text(current.map_or("—".into(), dpi_label))
                        .show_ui(ui, |ui| {
                            for dpi in values {
                                if ui
                                    .selectable_label(current == Some(*dpi), dpi_label(*dpi))
                                    .clicked()
                                {
                                    ws.set_resolution(*dpi);
                                }
                            }
                        })
                        .response
                }
                Resolutions::Range { min, max, step } => {
                    let mut value = settings.resolution.unwrap_or(*min);
                    let response = ui.add(
                        DragValue::new(&mut value)
                            .range(*min..=*max)
                            .speed(step.max(1.0))
                            .suffix(" dpi")
                            .max_decimals(0),
                    );
                    if response.changed() {
                        ws.set_resolution(resolutions.nearest(value));
                    }
                    response
                }
            });
            option_row(ui, "Bit depth", |ui| {
                let current = settings.depth;
                let mode = settings.mode.as_deref();
                ComboBox::from_id_salt("input.depth")
                    .selected_text(current.map_or("—".into(), |d| depth_label(mode, d)))
                    .show_ui(ui, |ui| {
                        for depth in caps.depths.iter().filter(|d| matches!(d, 8 | 16)) {
                            if ui
                                .selectable_label(
                                    current == Some(*depth),
                                    depth_label(mode, *depth),
                                )
                                .clicked()
                            {
                                ws.set_depth(*depth);
                            }
                        }
                    })
                    .response
            });
        });
        if !enabled && ws.is_busy() {
            hint(
                ui,
                "Scanner settings are locked while the scanner is working.",
            );
        }
    });
}

fn crop_pane(ui: &mut Ui, ws: &mut Workspace) {
    let Some(bounds) = ws.bounds() else {
        hint(
            ui,
            "This scanner does not report a scan area, so the crop is unavailable.",
        );
        return;
    };
    if ws.sub_crops_enabled() {
        sub_crop_tools(ui, ws);
    } else {
        section(ui, "Flatbed", |ui| {
            option_row(ui, "Preset", |ui| {
                ComboBox::from_id_salt("crop.preset")
                    .selected_text(ws.crop_preset.label())
                    .show_ui(ui, |ui| {
                        for preset in Preset::ALL.into_iter().filter(|p| p.fits(bounds)) {
                            if ui
                                .selectable_label(ws.crop_preset == preset, preset.label())
                                .clicked()
                            {
                                ws.apply_preset(preset);
                            }
                        }
                    })
                    .response
            });
        });
    }

    let selected = ws.crop.as_ref().map_or(Selected::Main, |c| c.selected);
    let heading = match (selected, &ws.crop) {
        (Selected::Sub(id), Some(crops)) => {
            format!("Sub-crop {}", crops.number(id).unwrap_or(0))
        }
        _ if ws.sub_crops_enabled() => "Main crop".to_owned(),
        _ => "Position and size".to_owned(),
    };
    section(ui, &heading, |ui| {
        let area = match (&ws.crop, selected) {
            (Some(crops), Selected::Sub(_)) => crops.selected_local(),
            (Some(crops), Selected::Main) => crops.main,
            (None, _) => ws.scan_area().unwrap_or(bounds),
        };
        if matches!(selected, Selected::Sub(_)) {
            hint(ui, "Measured from the main crop's top-left corner.");
        }
        for (label, field, value) in [
            ("X", Field::X, area.x),
            ("Y", Field::Y, area.y),
            ("Width", Field::Width, area.width),
            ("Height", Field::Height, area.height),
        ] {
            option_row(ui, label, |ui| {
                let mut edited = value;
                let response = ui.add(
                    DragValue::new(&mut edited)
                        .range(0.0..=bounds.width.max(bounds.height) * 2.0)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix(" mm"),
                );
                if response.changed() {
                    ws.crop_field(field, edited);
                }
                response
            });
        }
        if ws.sub_crops_enabled() && selected == Selected::Main {
            option_row(ui, "Angle", |ui| {
                let mut angle = ws.crop.as_ref().map_or(0.0, |c| c.angle);
                let response = ui.add(
                    DragValue::new(&mut angle)
                        .range(-45.0..=45.0)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix("°"),
                );
                if response.changed() {
                    ws.edit_crop(|crops, bounds| crops.rotate_to(angle, bounds));
                }
                response
            });
        }
        if let Selected::Sub(_) = selected {
            ui.horizontal(|ui| {
                if ui.button("Remove sub-crop").clicked() {
                    ws.remove_selected_sub_crop();
                }
                if ui.button("Select main crop").clicked() {
                    ws.select_crop(Selected::Main);
                }
            });
        }
        if let Some(reason) = ws.capture_blocker() {
            invalid(ui, &reason);
        }
        ui.add_space(GAP / 2.0);
        hint(
            ui,
            "Drag on the preview to move or resize the selected crop. With the canvas focused, arrow keys move it 0.1 mm, or 1 mm with Shift.",
        );
    });
}

fn sub_crop_tools(ui: &mut Ui, ws: &mut Workspace) {
    section(ui, "Crops", |ui| {
        let ready = ws.preview.is_some();
        ui.horizontal(|ui| {
            let draw = ui.add_enabled(
                ready,
                egui::Button::selectable(ws.crop_tool == CropTool::DrawCrop, "Draw crop"),
            );
            if draw.clicked() {
                ws.crop_tool = toggle(ws.crop_tool, CropTool::DrawCrop);
            }
            let add = ui.add_enabled(
                ready && ws.crop.is_some(),
                egui::Button::selectable(ws.crop_tool == CropTool::AddSubCrop, "Add sub-crop"),
            );
            if add.clicked() {
                ws.crop_tool = toggle(ws.crop_tool, CropTool::AddSubCrop);
            }
        });
        if !ready {
            hint(ui, "Preview the film to draw crops.");
            return;
        }
        let count = ws.crop.as_ref().map_or(0, |c| c.subs.len());
        let text = match (ws.crop_tool, count) {
            (CropTool::DrawCrop, _) => "Drag on the preview to draw the main crop.".to_owned(),
            (CropTool::AddSubCrop, _) => "Drag inside the main crop to add a sub-crop.".to_owned(),
            (_, 0) => "No sub-crops: Scan captures the main crop as one image.".to_owned(),
            (_, 1) => "1 sub-crop: Scan produces one image.".to_owned(),
            (_, n) => format!("{n} sub-crops: one Scan produces {n} images, in order."),
        };
        ui.label(RichText::new(text).color(tokens().text));
    });
}

fn toggle(current: CropTool, tool: CropTool) -> CropTool {
    if current == tool {
        CropTool::Select
    } else {
        tool
    }
}

fn color_pane(ui: &mut Ui) {
    section(ui, "Adjustments", |ui| {
        hint(
            ui,
            "Colour adjustments arrive with session review in a later phase.",
        );
    });
}

fn output_pane(ui: &mut Ui, ws: &mut Workspace, state: &mut InspectorState) {
    section(ui, "Format", |ui| {
        option_row(ui, "Format", |ui| ui.label("TIFF"));
        option_row(ui, "Items", |ui| ui.label("Selected item"));
        if let Some(capture) = ws.selected_capture() {
            hint(
                ui,
                &format!(
                    "Keeps the acquired {}-bit samples.",
                    capture.image.bits_per_channel() * u32::from(capture.image.channels)
                ),
            );
        }
    });
    section(ui, "Destination", |ui| {
        let text = state
            .folder_text
            .get_or_insert_with(|| ws.base_folder.display().to_string());
        let response = ui.add(
            TextEdit::singleline(text)
                .id_salt("output.base-folder")
                .desired_width(f32::INFINITY)
                .hint_text("Base folder"),
        );
        let trimmed = text.trim().to_owned();
        let valid = PathBuf::from(&trimmed).is_absolute();
        if response.lost_focus() && valid {
            ws.set_base_folder(PathBuf::from(&trimmed));
        }
        if !valid {
            invalid(ui, "Enter an absolute folder path.");
        }
    });
    section(ui, "Naming", |ui| {
        option_row(ui, "Names", |ui| ui.label("Automatic"));
        let next =
            export::automatic_name(&ws.base_folder, chrono::Local::now().date_naive(), "tif");
        if let Some(name) = next.file_name() {
            ui.label(
                RichText::new(format!("Next: {}", name.to_string_lossy()))
                    .small()
                    .color(tokens().muted_text),
            );
        }
    });
    if ws.session.is_empty() {
        hint(ui, "Scan to add an item, then choose Export.");
    }
}
