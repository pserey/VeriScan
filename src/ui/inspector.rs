//! The inspector: Input, Crop, Color, and Output panes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{
    self, Align, Align2, ComboBox, DragValue, FontId, Layout, RichText, Role, ScrollArea, Sense,
    Stroke, TextEdit, Ui, Vec2, WidgetInfo,
};

use super::components::{
    AdjustEvent, ButtonState, action_button, adjustment_slider, focus_ring, hint, invalid,
    option_row, section,
};
use super::icons::{Icon, IconButton, IconTextButton};
use super::theme::{self, GAP, tokens};
use crate::color::Setting;
use crate::crop::{Field, Preset};
use crate::crop_set::Selected;
use crate::export;
use crate::scanner::{PreviewDpi, Resolutions, auto_preview_dpi};
use crate::workspace::{Action, CropTool, ProfileState, View, Workspace};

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
    /// Text being typed into adjustment values, by setting label.
    adjust_text: HashMap<&'static str, Option<String>>,
    adjust_error: Option<String>,
    profile_name: String,
    profile_message: Option<Result<String, String>>,
    /// The open folder dialog's answer: a folder, or `None` when dismissed.
    folder_pick: Option<Receiver<Option<PathBuf>>>,
}

impl InspectorState {
    /// Whether a folder dialog is open.
    pub fn picking_folder(&self) -> bool {
        self.folder_pick.is_some()
    }

    /// Opens the system folder dialog off the UI thread.
    fn browse_folder(&mut self, ctx: &egui::Context, start: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Choose the export folder");
            if start.is_dir() {
                dialog = dialog.set_directory(&start);
            }
            let _ = tx.send(dialog.pick_folder());
            ctx.request_repaint();
        });
        self.folder_pick = Some(rx);
    }

    /// Applies a folder chosen in the dialog.
    fn poll_folder(&mut self, ws: &mut Workspace) {
        let Some(rx) = &self.folder_pick else { return };
        match rx.try_recv() {
            Ok(Some(folder)) => {
                self.folder_text = Some(folder.display().to_string());
                ws.set_base_folder(folder);
                self.folder_pick = None;
            }
            Ok(None) | Err(TryRecvError::Disconnected) => self.folder_pick = None,
            Err(TryRecvError::Empty) => {}
        }
    }
}

pub fn show(ui: &mut Ui, ws: &mut Workspace, state: &mut InspectorState) {
    state.poll_folder(ws);
    inspector_tabs(ui, &mut state.active);
    ScrollArea::vertical()
        .id_salt("inspector-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match state.active {
                PaneId::Input => input_pane(ui, ws),
                PaneId::Crop => crop_pane(ui, ws),
                PaneId::Color => color_pane(ui, ws, state),
                PaneId::Output => output_pane(ui, ws, state),
            }
        });
}

fn inspector_tabs(ui: &mut Ui, active: &mut PaneId) {
    let t = tokens();
    let row_response = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let mut active_rect = None;
        for pane in PaneId::ALL {
            let selected = *active == pane;
            let font = if selected {
                theme::section()
            } else {
                FontId::new(13.0, theme::font_medium())
            };
            let label = pane.label();
            let galley = ui
                .painter()
                .layout_no_wrap(label.to_owned(), font.clone(), t.text);
            let size = Vec2::new(galley.size().x + 20.0, 32.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
            if ui.is_rect_visible(rect) {
                let colour = if selected || response.hovered() {
                    t.text
                } else {
                    t.muted_text
                };
                ui.painter()
                    .text(rect.center(), Align2::CENTER_CENTER, label, font, colour);
                if response.has_focus() {
                    focus_ring(ui, rect.shrink(2.0));
                }
            }
            if response.clicked() {
                *active = pane;
            }
            if *active == pane {
                active_rect = Some(rect);
            }
        }
        active_rect
    });
    let y = row_response.response.rect.bottom();
    let left = ui.min_rect().left().min(row_response.response.rect.left());
    let right = left + ui.available_width();
    let painter = ui.painter();
    painter.line_segment(
        [egui::pos2(left, y), egui::pos2(right, y)],
        Stroke::new(1.0, t.divider),
    );
    if let Some(rect) = row_response.inner {
        painter.line_segment(
            [
                egui::pos2(rect.left(), y - 1.0),
                egui::pos2(rect.right(), y - 1.0),
            ],
            Stroke::new(2.0, t.accent),
        );
    }
    ui.add_space(4.0);
}

fn mono_drag_value(ui: &mut Ui, drag: DragValue<'_>) -> egui::Response {
    ui.scope(|ui| {
        ui.style_mut().override_font_id = Some(theme::mono());
        ui.add(drag)
    })
    .inner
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

fn input_dropdown(
    ui: &mut Ui,
    id: &str,
    selected: impl AsRef<str>,
    choices: impl FnOnce(&mut Ui),
) -> egui::Response {
    let width = ui.available_width().min(180.0);
    ui.scope(|ui| {
        // egui treats the combo width as a minimum. Limit the available space too.
        ui.set_max_width(width);
        ComboBox::from_id_salt(id)
            .width(width)
            .truncate()
            .selected_text(selected.as_ref())
            .show_ui(ui, choices)
            .response
    })
    .inner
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
                    input_dropdown(ui, "input.source", &current, |ui| {
                        for source in &caps.sources {
                            if ui.selectable_label(*source == current, source).clicked() {
                                ws.set_source(source);
                            }
                        }
                    })
                    .on_hover_text(current)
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
                input_dropdown(ui, "input.mode", &current, |ui| {
                    for mode in caps.modes.iter().filter(|m| *m != "Lineart") {
                        if ui.selectable_label(*mode == current, mode).clicked() {
                            ws.set_mode(mode);
                        }
                    }
                })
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
            input_dropdown(ui, "input.preview-dpi", text, |ui| {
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
        });
        ui.add_enabled_ui(enabled, |ui| {
            option_row(ui, "Capture", |ui| match resolutions {
                Resolutions::List(values) => {
                    let current = settings.resolution;
                    input_dropdown(
                        ui,
                        "input.capture-dpi",
                        current.map_or("—".into(), dpi_label),
                        |ui| {
                            for dpi in values {
                                if ui
                                    .selectable_label(current == Some(*dpi), dpi_label(*dpi))
                                    .clicked()
                                {
                                    ws.set_resolution(*dpi);
                                }
                            }
                        },
                    )
                }
                Resolutions::Range { min, max, step } => {
                    let mut value = settings.resolution.unwrap_or(*min);
                    let response = mono_drag_value(
                        ui,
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
                input_dropdown(
                    ui,
                    "input.depth",
                    current.map_or("—".into(), |d| depth_label(mode, d)),
                    |ui| {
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
                    },
                )
            });
        });
        if !enabled && ws.is_busy() {
            hint(
                ui,
                "Scanner settings are locked while the scanner is working.",
            );
        }
    });

    // Only drivers with an active `calibrate` button can calibrate on request.
    if ws.calibration_supported() {
        section(ui, "Calibration", |ui| {
            let button = if ws.job.as_ref().map(|j| j.action) == Some(Action::Calibrate) {
                ButtonState::Busy
            } else if ws.can_calibrate() {
                ButtonState::Ready
            } else {
                ButtonState::Disabled
            };
            if action_button(ui, "Calibrate", false, button).clicked() {
                ws.request_calibrate();
            }
            hint(
                ui,
                "Runs the driver's calibration now, for the current source and resolution. \
                 Drivers that cache calibration can then skip it at the next scan.",
            );
        });
    }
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
                let response = mono_drag_value(
                    ui,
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
                let response = mono_drag_value(
                    ui,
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
        if ws.sub_crops_enabled() {
            hint(
                ui,
                "With the canvas focused, Alt+Left and Alt+Right select crops. Delete removes the selected sub-crop.",
            );
        }
    });
}

fn sub_crop_tools(ui: &mut Ui, ws: &mut Workspace) {
    section(ui, "Crops", |ui| {
        let ready = ws.preview.is_some();
        ui.horizontal(|ui| {
            let add = ui.add_enabled(
                ready && ws.crop.is_some(),
                egui::Button::new("Add sub-crop").selected(ws.crop_tool == CropTool::AddSubCrop),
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
            (CropTool::AddSubCrop, _) => "Drag inside the main crop to add a sub-crop.".to_owned(),
            (_, 0) => "No sub-crops: Scan captures the main crop as one image.".to_owned(),
            (_, 1) => "1 sub-crop: Scan produces one image.".to_owned(),
            (_, n) => format!("{n} sub-crops: one Scan produces {n} images, in order."),
        };
        ui.label(RichText::new(text).color(tokens().text));
        if ws.crop_tool == CropTool::Select {
            hint(
                ui,
                "Drag on the preview to draw the main crop. Drag inside a smaller main crop to move it.",
            );
        }
    });
}

fn toggle(current: CropTool, tool: CropTool) -> CropTool {
    if current == tool {
        CropTool::Select
    } else {
        tool
    }
}

fn color_pane(ui: &mut Ui, ws: &mut Workspace, state: &mut InspectorState) {
    let Some(channels) = ws.adjust_channels() else {
        hint(ui, "Preview or scan to adjust colour.");
        return;
    };
    let target = match ws.view {
        View::Captured => {
            let number = ws
                .selected
                .and_then(|id| ws.session.iter().position(|c| c.id == id))
                .map_or(0, |i| i + 1);
            format!("Adjusting item {number}. Other items keep their own settings.")
        }
        View::Preview => "Adjusting the preview. New scans start from these settings.".to_owned(),
    };
    ui.add_space(GAP / 2.0);
    hint(ui, &target);
    ui.add_space(GAP / 2.0);
    ui.horizontal(|ui| {
        if ui.button("Auto levels").clicked() {
            ws.auto_levels();
            state.adjust_error = None;
        }
        if ui
            .add(IconTextButton::new(Icon::Reset, "Reset").tooltip("Reset adjustments"))
            .clicked()
        {
            ws.reset_adjust();
            state.adjust_error = None;
        }
    });
    // Shown near the top so it stays visible while the pane is scrolled.
    if let Some(error) = &state.adjust_error {
        invalid(ui, error);
    }
    let adjust = ws.active_adjust();
    let groups: [(&str, &[Setting]); 3] = [
        ("Levels", &[Setting::Black, Setting::White]),
        ("Tone", &[Setting::Brightness, Setting::Gamma]),
        (
            "Colour",
            &[
                Setting::Red,
                Setting::Green,
                Setting::Blue,
                Setting::Saturation,
            ],
        ),
    ];
    for (heading, settings) in groups {
        if channels == 1 && settings.iter().all(|s| s.colour_only()) {
            continue;
        }
        section(ui, heading, |ui| {
            for setting in settings {
                let buffer = state.adjust_text.entry(setting.label()).or_default();
                match adjustment_slider(ui, *setting, adjust.get(*setting), buffer) {
                    Some(AdjustEvent::Drag(v)) => {
                        ws.drag_adjust(*setting, v);
                        state.adjust_error = None;
                    }
                    Some(AdjustEvent::Commit(v)) => {
                        state.adjust_error = ws.commit_adjust(*setting, v).err();
                    }
                    Some(AdjustEvent::Unreadable(message)) => state.adjust_error = Some(message),
                    None => {}
                }
                ui.add_space(GAP / 2.0);
            }
        });
    }
}

fn output_pane(ui: &mut Ui, ws: &mut Workspace, state: &mut InspectorState) {
    let t = tokens();
    let idle = !ws.is_busy();

    section(ui, "Profile", |ui| {
        let state_now = ws.profile_state();
        let current = match &state_now {
            ProfileState::None => "None".to_owned(),
            ProfileState::Applied { name, .. } => name.clone(),
            ProfileState::Custom { .. } => "Custom".to_owned(),
        };
        option_row(ui, "Profile", |ui| {
            let profiles: Vec<(String, String)> = ws
                .profiles()
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            ComboBox::from_id_salt("output.profile")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if profiles.is_empty() {
                        ui.label("No saved profiles");
                    }
                    for (id, name) in profiles {
                        let selected =
                            matches!(&state_now, ProfileState::Applied { id: a, .. } if *a == id);
                        if ui.selectable_label(selected, name).clicked() {
                            ws.apply_profile(&id);
                            state.profile_message = None;
                        }
                    }
                })
                .response
        });
        if let ProfileState::Custom { name, .. } = &state_now {
            hint(
                ui,
                &format!("Edited since applying \u{201c}{name}\u{201d}."),
            );
        }
        option_row(ui, "Name", |ui| {
            ui.add(
                TextEdit::singleline(&mut state.profile_name)
                    .id_salt("output.profile-name")
                    .desired_width(f32::INFINITY)
                    .hint_text("Profile name"),
            )
        });
        ui.horizontal(|ui| {
            if ui.button("Save profile").clicked() {
                let name = state.profile_name.clone();
                state.profile_message = Some(
                    ws.save_profile(&name)
                        .map(|()| format!("Saved \u{201c}{}\u{201d}.", name.trim())),
                );
            }
            let applied = match &state_now {
                ProfileState::Applied { id, name } | ProfileState::Custom { id, name } => {
                    Some((id.clone(), name.clone()))
                }
                ProfileState::None => None,
            };
            ui.add_enabled_ui(applied.is_some(), |ui| {
                ui.menu_button("Profile actions", |ui| {
                    let Some((id, name)) = applied.clone() else {
                        return;
                    };
                    if ui
                        .button(format!("Update \u{201c}{name}\u{201d}"))
                        .clicked()
                    {
                        state.profile_message = Some(
                            ws.update_profile()
                                .map(|()| format!("Updated \u{201c}{name}\u{201d}.")),
                        );
                        ui.close();
                    }
                    if ui.button("Rename to the name above").clicked() {
                        let new = state.profile_name.clone();
                        state.profile_message = Some(
                            ws.rename_profile(&id, &new)
                                .map(|()| format!("Renamed to \u{201c}{}\u{201d}.", new.trim())),
                        );
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(format!("Delete \u{201c}{name}\u{201d}"))
                        .clicked()
                    {
                        ws.delete_profile(&id);
                        state.profile_message =
                            Some(Ok(format!("Deleted \u{201c}{name}\u{201d}.")));
                        ui.close();
                    }
                });
            });
        });
        match &state.profile_message {
            Some(Ok(text)) => hint(ui, text),
            Some(Err(text)) => invalid(ui, text),
            None => hint(
                ui,
                "Profiles store format, items, subfolder, and naming. Saving a profile writes no files.",
            ),
        }
    });

    section(ui, "Format", |ui| {
        ui.add_enabled_ui(idle, |ui| {
            option_row(ui, "Format", |ui| {
                ComboBox::from_id_salt("output.format")
                    .selected_text(ws.export.format.label())
                    .show_ui(ui, |ui| {
                        for format in export::Format::ALL {
                            ui.selectable_value(&mut ws.export.format, format, format.label());
                        }
                    })
                    .response
            });
            let whole = ws.export.format.whole_session();
            option_row(ui, "Items", |ui| {
                if whole {
                    ui.label("All items, one document")
                } else {
                    ComboBox::from_id_salt("output.scope")
                        .selected_text(ws.export.scope.label())
                        .show_ui(ui, |ui| {
                            for scope in [export::Scope::Selected, export::Scope::All] {
                                ui.selectable_value(&mut ws.export.scope, scope, scope.label());
                            }
                        })
                        .response
                }
            });
        });
        let items = ws.export_items();
        let has_16 = items.iter().any(|c| c.image.bits_per_channel() == 16);
        if let Some(note) = ws.export.constraint(has_16) {
            hint(ui, &note);
        }
        let count = items.len();
        if ws.export.format == export::Format::Pdf && count > 0 {
            hint(
                ui,
                &format!(
                    "{count} page{} in session order, sized from each item's dpi.",
                    if count == 1 { "" } else { "s" }
                ),
            );
        } else if count > 1 {
            hint(
                ui,
                &format!("Export writes {count} files, one per item, in session order."),
            );
        }
    });

    section(ui, "Destination", |ui| {
        let picking = state.picking_folder();
        let mut browse = false;
        let text = state
            .folder_text
            .get_or_insert_with(|| ws.base_folder.display().to_string());
        let response = ui
            .horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    browse = ui
                        .add_enabled(!picking, IconButton::new(Icon::BrowseFolder))
                        .clicked();
                    ui.add(
                        TextEdit::singleline(text)
                            .id_salt("output.base-folder")
                            .desired_width(ui.available_width())
                            .hint_text("Base folder"),
                    )
                })
                .inner
            })
            .inner;
        let trimmed = text.trim().to_owned();
        let valid = PathBuf::from(&trimmed).is_absolute();
        if response.lost_focus() && valid {
            ws.set_base_folder(PathBuf::from(&trimmed));
        }
        if !valid {
            invalid(ui, "Enter an absolute folder path.");
        }
        if browse {
            let start = ws.base_folder.clone();
            state.browse_folder(ui.ctx(), start);
        }
        let mut create = ws.export.subfolder.is_some();
        if ui.checkbox(&mut create, "Create subfolder").changed() {
            ws.export.subfolder = create.then(|| "exports".to_owned());
        }
        if let Some(sub) = &mut ws.export.subfolder {
            option_row(ui, "Subfolder", |ui| {
                ui.add(
                    TextEdit::singleline(sub)
                        .id_salt("output.subfolder")
                        .desired_width(f32::INFINITY),
                )
            });
        }
    });

    section(ui, "Naming", |ui| {
        let custom = matches!(ws.export.naming, export::Naming::Custom(_));
        ui.horizontal_wrapped(|ui| {
            if ui.radio(!custom, "Automatic").clicked() {
                ws.export.naming = export::Naming::Automatic;
            }
            if ui.radio(custom, "Custom").clicked() && !custom {
                ws.export.naming = export::Naming::Custom("Scan".into());
            }
            ui.checkbox(&mut ws.export.numbering, "Numbering");
        });
        if let export::Naming::Custom(prefix) = &mut ws.export.naming {
            option_row(ui, "Name", |ui| {
                ui.add(
                    TextEdit::singleline(prefix)
                        .id_salt("output.custom-name")
                        .desired_width(f32::INFINITY),
                )
            });
        }
        match ws.export.validate() {
            Err(error) => invalid(ui, &error),
            Ok(()) => {
                let date = chrono::Local::now().date_naive();
                if let Some(next) = ws.export.preview_name(&ws.base_folder, date) {
                    let shown = next
                        .strip_prefix(&ws.base_folder)
                        .map_or_else(|_| next.display().to_string(), |p| p.display().to_string());
                    ui.label(
                        RichText::new(format!("Next: {shown}"))
                            .small()
                            .color(t.subtle_text),
                    );
                }
            }
        }
    });
    if ws.session.is_empty() {
        hint(ui, "Scan to add an item, then choose Export.");
    }
}
