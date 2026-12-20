use std::cmp::Ordering;

use asset_data::DEFAULT_PRINTERS;
use const_format::concatcp;
use egui::{Color32, ComboBox, Grid, RichText, Ui, Widget, emath::OrderedFloat};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular::{
    ARROW_LINE_DOWN, ARROW_LINE_UP, CHECK_CIRCLE, INFO, LINK_BREAK,
    LINK_SIMPLE, PLUS, TIMER, TRASH, WARNING,
};
use egui_plot::{Line, MarkerShape, Plot, Points};
use itertools::Itertools;
use nalgebra::Vector2;
use num_integer::Roots;
use slicer::post_process::{
    elephant_foot_fixer::ElephantFootFixer, variable_layer_height::VariableLayerHeight,
};

use crate::{
    core::{
        App,
        config::{Config, printers::Printer},
        history::SliceConfigAction,
        selected::SelectedPrinter,
        state::UiState,
    },
    interface::{
        components::{
            BeingEditedExt, being_edited, dragger, grid, history_tracked_value,
        },
        popup::PopupApp,
    },
    util::ext::FloatExt,
};
use common::{
    slice::{ExposureConfig, ExposureRemap, SliceMode, Supersample},
    units::{Micrometer, Milimeter, Minute},
};

const VALIDATED_TIP: &str = "This printer has been tested and verified to work with mslicer, the basis of ORSA.";
const ANTI_ALIAS_TIP: &str = "Uses supersample anti-aliasing (SSAA) to pick grayscale values that more accurately represent the actual model geometry. The value of this setting is the number of effective samples per voxel.";
const TRANSITION_LAYER_TIP: &str = "Transition layers interpolate between the bottom exposure settings and the normal exposure settings.";

/// mslicer-ai: Fenster „Eigener Drucker“ (Menüband › Slicen › Drucker).
pub fn custom_printer(app: &mut App, ui: &mut Ui) {
    if !matches!(app.state.selected_printer, SelectedPrinter::Project) {
        ui.label(RichText::new(tr!("Choose “Custom” in the printer list to set your own build volume and resolution.")).weak());
        return;
    }
    custom_platform(app, ui);
}

/// mslicer-ai: Fenster „Belichtung“ (Menüband › Slicen › Belichtung): Hub, Rückzug und
/// Leistung für normale und Bodenschichten.
pub fn exposure_tables(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    ui.collapsing(tr!("Layer Exposure"), |ui| {
        let editing = exposure_config(ui, &mut slice_config.exposure_config, false);
        history_tracked_value(
            (editing, ui, &mut app.history),
            ("normal_exposure", || {
                SliceConfigAction::NormalExposure(slice_config.exposure_config.clone()).into()
            }),
        );
    });

    ui.collapsing(tr!("Bottom Exposure"), |ui| {
        let editing = exposure_config(ui, &mut slice_config.first_exposure_config, false);
        history_tracked_value(
            (editing, ui, &mut app.history),
            ("first_exposure", || {
                SliceConfigAction::FirstExposure(slice_config.first_exposure_config.clone()).into()
            }),
        );
    });
}

/// mslicer-ai: Fenster „Nachbearbeitung“ (Menüband › Slicen › Nachbearbeitung): Parameter der
/// eingeschalteten Nachbearbeitungen.
pub fn post_processing(app: &mut App, ui: &mut Ui) {
    let post_processing = &mut app.project.post_processing;
    let enabled = [
        post_processing.variable_layer_height.enabled,
        post_processing.elephant_foot_fixer.enabled,
    ];

    if enabled[0] {
        let mut editing = false;
        ui.collapsing(tr!("Variable Layer Height"), |ui| {
            editing = variable_layer_height(&mut post_processing.variable_layer_height, ui)
        });
        history_tracked_value(
            (editing, ui, &mut app.history),
            ("variable_layer_height", || {
                SliceConfigAction::VariableLayerHeight(post_processing.variable_layer_height.clone())
                    .into()
            }),
        );
    }

    if enabled[1] {
        let mut editing = false;
        ui.collapsing(tr!("Elephant Foot Fixer (Deprecated)"), |ui| {
            editing = elephant_foot_fixer(&mut post_processing.elephant_foot_fixer, ui)
        });
        history_tracked_value(
            (editing, ui, &mut app.history),
            ("elephant_foot_fixer", || {
                SliceConfigAction::ElephantFootFixer(post_processing.elephant_foot_fixer.clone())
                    .into()
            }),
        );
    }

    if !enabled.iter().any(|x| *x) {
        ui.label(
            egui::RichText::new(tr!("Switch on a post processor above to set its parameters."))
                .weak(),
        );
    }
}

/// Druckerliste (Menü). ORSA: liefert die angeklickte Wahl; übernommen wird sie vom Aufrufer
/// ([`crate::interface::printer_select::switch_printer`], ein ⌘Z-Schritt).
pub(crate) fn printer_presets(ui: &mut Ui, config: &Config, state: &UiState) -> Option<SelectedPrinter> {
    let mut chosen = None;
    let this_selected = matches!(state.selected_printer, SelectedPrinter::Project);
    if ui.selectable_label(this_selected, tr!("Custom")).clicked() {
        chosen = Some(SelectedPrinter::Project);
    }

    ui.add_enabled_ui(!config.printers.is_empty(), |ui| {
        ui.menu_button(tr!("Your Presets"), |ui| {
            for (i, printer) in config.printers.iter().enumerate() {
                let this_selected =
                    matches!(state.selected_printer, SelectedPrinter::Custom(x) if x == i);
                if ui
                    .selectable_label(this_selected, &*printer.name)
                    .on_hover_ui(|ui| preset_hover(ui, printer))
                    .clicked()
                {
                    chosen = Some(SelectedPrinter::Custom(i));
                }
            }
        });
    });

    ui.separator();
    for (i, (brand, printers)) in DEFAULT_PRINTERS.iter().enumerate() {
        ui.menu_button(*brand, |ui| {
            for (j, printer) in printers.iter().enumerate() {
                let this_selected = matches!(state.selected_printer,
                    SelectedPrinter::Preset(brand, model) if brand == i && model == j);

                let icon = ["     ", concatcp!(CHECK_CIRCLE, " ")][printer.validated as usize];
                let name = format!("{icon}{}", printer.name);
                if ui
                    .selectable_label(this_selected, name)
                    .on_hover_ui(|ui| preset_hover(ui, &printer.into()))
                    .clicked()
                {
                    chosen = Some(SelectedPrinter::Preset(i, j));
                }
            }
        });
    }
    chosen
}

fn preset_hover(ui: &mut Ui, preset: &Printer) {
    let res = preset.resolution;
    let size = preset.volume.map(|x| x.get::<Milimeter>());

    grid("preset_hover").show(ui, |ui| {
        ui.label(tr!("Build Volume (mm)"));
        ui.label(format!("{}×{}×{}", size.x, size.y, size.z));
        ui.end_row();

        ui.label(tr!("Resolution"));
        ui.label(format!("{}×{}", res.x, res.y));
        ui.end_row();

        ui.label(tr!("Pixel Size (μm)"));
        let px = (preset.volume.xy())
            .map(|x| x.get::<Micrometer>())
            .component_div(&res.cast::<f32>());
        ui.label(format!("{}×{}", px.x, px.y));
        ui.end_row();

        // ORSA: Ausgabeformat des Druckers
        ui.label(tr!("File Format"));
        ui.label(match preset.format {
            Some(format) => crate::core::config::printers::format_label(format),
            None => tr!("unknown (.goo)").to_owned(),
        });
        ui.end_row();
    });

    if preset.validated {
        ui.shrink_width_to_current();
        ui.add_space(8.0);
        ui.label(crate::i18n::tr(VALIDATED_TIP));
    }
}

// todo: visually merge lift/retract settings (ARROW_LINE_UP / DOWN)
/// `with_time`: Belichtungszeit mit anzeigen (Slice-Ergebnis, Einzelschichten). Im Projekt steht
/// sie im Menüband (Slicen › Belichtung).
pub fn exposure_config(ui: &mut Ui, config: &mut ExposureConfig, with_time: bool) -> bool {
    let mut editing = false;
    TableBuilder::new(ui)
        .striped(true)
        .column(Column::exact(80.0))
        .column(Column::auto())
        .column(Column::auto())
        .column(Column::remainder())
        .header(16.0, |mut row| {
            row.col(|ui| {
                ui.label(if with_time { tr!("Exposure") } else { tr!("Power") });
            });

            row.col(|ui| {
                if with_time {
                    crate::interface::components::drag_value(config.exposure_time.raw_mut())
                        .suffix(" s")
                        .speed(0.1)
                        .range(0.0..=f32::MAX)
                        .ui(ui)
                        .being_edited(&mut editing);
                }
            });

            row.col(|ui| {
                ui.label("@");
            });

            row.col(|ui| {
                ui.horizontal(|ui| {
                    let mut pwm = config.pwm as f32 / 2.55;
                    crate::interface::components::drag_value(&mut pwm)
                        .max_decimals(0)
                        .suffix('%')
                        .ui(ui)
                        .being_edited(&mut editing);
                    config.pwm = (pwm * 2.55).round() as u8;

                    ui.label(crate::i18n::tr(TIMER)).on_hover_text(tr!("Exposure delay"));
                    crate::interface::components::drag_value(config.exposure_delay.raw_mut())
                        .suffix(" s")
                        .speed(0.1)
                        .range(0.0..=f32::MAX)
                        .ui(ui)
                        .being_edited(&mut editing);
                });
            });
        })
        .body(|mut body| {
            body.row(16.0, |mut row| {
                row.col(|ui| {
                    ui.label(tr!("Lift"));
                });

                row.col(|ui| {
                    crate::interface::components::drag_value(config.lift_distance.raw_mut())
                        .suffix(tr!(" mm"))
                        .speed(0.1)
                        .range(0.0..=f32::MAX)
                        .ui(ui)
                        .being_edited(&mut editing);
                });

                row.col(|ui| {
                    ui.label("@");
                });

                // todo: needs refinement
                row.col(|ui| {
                    ui.horizontal(|ui| {
                        config.lift_speed.with::<Milimeter, Minute>(|val| {
                            crate::interface::components::drag_value(val)
                                .suffix(tr!(" mm/min"))
                                .speed(0.1)
                                .range(0.0..=f32::MAX)
                                .ui(ui)
                                .being_edited(&mut editing);
                        });
                        ui.label(crate::i18n::tr(ARROW_LINE_UP)).on_hover_text(tr!("Lift speed"));
                        ui.add_space(4.0);
                    });

                    ui.horizontal(|ui| {
                        config.retract_speed.with::<Milimeter, Minute>(|val| {
                            crate::interface::components::drag_value(val)
                                .suffix(tr!(" mm/min"))
                                .speed(0.1)
                                .range(0.0..=f32::MAX)
                                .ui(ui)
                                .being_edited(&mut editing);
                        });
                        ui.label(crate::i18n::tr(ARROW_LINE_DOWN)).on_hover_text(tr!("Retract speed"));
                    });
                });
            });
        });

    editing
}

pub(crate) fn edit_presets(app: &mut PopupApp, ui: &mut Ui) -> bool {
    if app.config.printers.is_empty() {
        ui.vertical_centered(|ui| ui.label(tr!("No custom printers added yet.")));
    } else {
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::auto())
            .column(Column::exact(150.0))
            .column(Column::auto())
            .column(Column::auto())
            .header(16.0, |mut row| {
                row.col(|_ui| {});
                for label in [tr!("Name"), tr!("Resolution"), tr!("Size")] {
                    row.col(|ui| {
                        ui.label(label);
                    });
                }
            })
            .body(|mut body| {
                let mut delete = None;
                for (i, preset) in app.config.printers.iter_mut().enumerate() {
                    body.row(16.0, |mut row| {
                        row.col(|ui| {
                            ui.visuals_mut().button_frame = false;
                            if ui.button(crate::i18n::tr(TRASH)).clicked() {
                                delete = Some(i);
                            }
                        });

                        row.col(|ui| {
                            ui.text_edit_singleline(&mut preset.name);
                        });

                        row.col(|ui| {
                            dragger::vec2(ui, preset.resolution.as_mut(), |x| x);
                        });

                        row.col(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(crate::interface::components::drag_value(preset.volume.x.raw_mut()).fixed_decimals(2));
                                ui.label("×");
                                ui.add(crate::interface::components::drag_value(preset.volume.y.raw_mut()).fixed_decimals(2));
                                ui.label("×");
                                ui.add(crate::interface::components::drag_value(preset.volume.z.raw_mut()).fixed_decimals(2));
                            });
                        });
                    });
                }

                if let Some(delete) = delete {
                    app.config.printers.remove(delete);

                    if let SelectedPrinter::Custom(i) = app.state.selected_printer {
                        app.state.selected_printer = match i.cmp(&delete) {
                            Ordering::Equal => SelectedPrinter::Project,
                            Ordering::Greater => SelectedPrinter::Custom(i - 1),
                            Ordering::Less => SelectedPrinter::Custom(i),
                        };
                    }
                }
            });
    }

    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        if ui.button(cat!(PLUS, tr!(" New"))).clicked() {
            app.config.printers.push(Default::default());
        }
    });

    false
}

fn exposure_remapping(
    remap: &mut ExposureRemap,
    selected_remap_point: &mut Option<u8>,
    ui: &mut Ui,
) {
    const EXPOSURE_REMAPPING_DESCRIPTION: &str = "Fractional exposure values don't necessarily correspond linearly to voxel growth, so you may need to adjust the mapping with the curve below to get ideal results with antialiasing.";
    ui.label(crate::i18n::tr(EXPOSURE_REMAPPING_DESCRIPTION));
    ui.add_space(8.0);

    let [p1, p2, p3, p4] = remap.points();

    let mut pointer = None;
    let plot = Plot::new("exposure_remap")
        .width(ui.available_width() / 2.0)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .view_aspect(1.0)
        .show_axes([false; 2])
        .default_x_bounds(-0.1, 1.1)
        .default_y_bounds(-0.1, 1.1)
        .auto_bounds([false; 2])
        .show(ui, |plot| {
            let mut points = Vec::new();
            for i in 0..100 {
                let p = remap.bezier(i as f32 / 99.0).map(|x| x as f64);
                points.push([p.x, p.y]);
            }

            pointer =
                (plot.pointer_coordinate()).map(|x| Vector2::new(x.x, x.y).map(|x| x.saturate()));
            if let Some(selected_remap_point) = selected_remap_point
                && let Some(pointer) = pointer
            {
                let pointer = Vector2::new(pointer.x, pointer.y).map(|x| x as f32);
                match *selected_remap_point {
                    0 => remap.start = pointer.y,
                    1 => remap.control[0] = pointer - Vector2::new(0.0, remap.start),
                    2 => remap.control[1] = pointer - Vector2::new(1.0, remap.end),
                    3 => remap.end = pointer.y,
                    _ => unreachable!(),
                }
            }

            let [p1, p2, p3, p4] = [p1, p2, p3, p4].map(|x| [x.x, x.y].map(|x| x as f64));
            plot.line(Line::new("", points));
            plot.line(Line::new("", vec![p1, p2]).color(Color32::GRAY));
            plot.line(Line::new("", vec![p3, p4]).color(Color32::GRAY));
            plot.points(
                Points::new("", vec![p1, p2, p3, p4])
                    .shape(MarkerShape::Circle)
                    .radius(5.0_f32)
                    .color(Color32::GRAY),
            );
        });

    if let Some(pointer) = pointer
        && ui.input(|x| x.pointer.button_pressed(egui::PointerButton::Primary))
        && plot.response.contains_pointer()
    {
        let pointer = Vector2::new(pointer.x, pointer.y).cast::<f32>();
        *selected_remap_point = ([p1, p2, p3, p4].iter())
            .position_min_by_key(|x| OrderedFloat((*x - pointer).magnitude()))
            .map(|x| x as u8);
    }

    if ui.input(|x| x.pointer.button_released(egui::PointerButton::Primary)) {
        *selected_remap_point = None;
    }
}

fn variable_layer_height(this: &mut VariableLayerHeight, ui: &mut Ui) -> bool {
    const VARIABLE_LAYER_HEIGHT_THRESHOLD_TOOLTIP: &str =
        "Maximum allowed average value deviation between layers (in value/mm²).";

    ui.label(tr!("Merges identical layers into thicker layers to reduce printing time while retaining resolution where needed."));
    ui.label(tr!("Note that with this post processor enabled you won't be able to save as NanoDLP."));
    ui.add_space(8.0);

    let mut editing = false;
    grid("variable_layer_height").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(tr!("Threshold"));
            ui.label(crate::i18n::tr(INFO))
                .on_hover_text(crate::i18n::tr(VARIABLE_LAYER_HEIGHT_THRESHOLD_TOOLTIP));
        });
        crate::interface::components::drag_value(&mut this.threshold)
            .ui(ui)
            .being_edited(&mut editing);
        ui.end_row();

        ui.label(tr!("Max Layers"));
        crate::interface::components::drag_value(&mut this.max_layers)
            .ui(ui)
            .being_edited(&mut editing);
        ui.end_row();

        ui.label(tr!("Exposure"));
        crate::interface::components::drag_value(this.exposure.raw_mut())
            .suffix(" s")
            .ui(ui)
            .being_edited(&mut editing);
        ui.end_row();
    });

    editing
}

fn elephant_foot_fixer(this: &mut ElephantFootFixer, ui: &mut Ui) -> bool {
    ui.label(tr!("Fixes the 'Elephant Foot' effect by exposing the edges of the bottom layers at a lower intensity. You may have to make a few test prints to find the right settings for your printer and resin."));
    ui.add_space(8.0);

    const INSET_TIP: &str = "The distance in from the edges that will have a reduced intensity.";
    const INSET_WARNING: &str = "Larger values will drastically increase post-processing time.";
    const INTENSITY_TIP: &str =
        "This percent will be multiplied by the pixel values of the edge pixels.";

    let mut editing = false;
    Grid::new("elephant_foot_fixer")
        .num_columns(2)
        .spacing([40.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr!("Inset Distance"));
                ui.label(crate::i18n::tr(INFO)).on_hover_text(crate::i18n::tr(INSET_TIP));
                ui.label(crate::i18n::tr(WARNING)).on_hover_text(crate::i18n::tr(INSET_WARNING));
            });
            ui.horizontal(|ui| {
                crate::interface::components::drag_value(&mut this.inset_distance)
                    .speed(0.1)
                    .range(0.1..=f32::MAX)
                    .ui(ui)
                    .being_edited(&mut editing);
                ui.take_available_width();
            });
            ui.end_row();

            ui.horizontal(|ui| {
                ui.label(tr!("Intensity"));
                ui.label(crate::i18n::tr(INFO)).on_hover_text(crate::i18n::tr(INTENSITY_TIP));
            });
            ui.horizontal(|ui| {
                crate::interface::components::drag_value(&mut this.intensity_multiplier)
                    .range(0.0..=100.0)
                    .speed(1)
                    .suffix("%")
                    .ui(ui)
                    .being_edited(&mut editing);
            });
        });

    editing
}


/// mslicer-ai: Name des gewählten Druckers (Menüband und Ergebnis-Karte).
pub fn printer_name(app: &App) -> String {
    // ORSA: Standardplatte ohne Druckerwahl heißt „Standard“, nicht „Eigener Drucker“
    if app.state.selected_printer == SelectedPrinter::Project
        && crate::core::config::printers::is_default_platform(&app.project.slice_config)
    {
        return tr!("Default").to_owned();
    }
    selected_name(&app.config, app.state.selected_printer)
}

/// ORSA: Name einer Auswahl („Elegoo Saturn 4 Ultra 16K“, eigener Name, „Eigener Drucker“).
pub fn selected_name(config: &Config, selected: SelectedPrinter) -> String {
    match selected {
        SelectedPrinter::Project => tr!("Custom Printer").to_owned(),
        SelectedPrinter::Custom(i) => config.printers.get(i).map(|p| p.name.to_string()).unwrap_or_default(),
        SelectedPrinter::Preset(brand, model) => {
            let brand = DEFAULT_PRINTERS[brand];
            format!("{} {}", brand.0, brand.1[model].name)
        }
    }
}

/// mslicer-ai: Druckerauswahl für das Menüband (Reiter Slicen).
pub fn printer_combo(app: &mut App, ui: &mut Ui) {
    let mut chosen = None;
    ComboBox::from_id_salt("printer")
        .width(200.0)
        .selected_text(printer_name(app))
        .show_ui(ui, |ui| {
            chosen = printer_presets(ui, &app.config, &app.state);
        });
    if let Some(selected) = chosen {
        crate::interface::printer_select::switch_printer(app, selected);
    }
}

/// mslicer-ai: Schichthöhe für das Menüband (mit Verlauf wie zuvor).
pub fn layer_height_field(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    let old_slice_height = slice_config.slice_height;
    let mut editing = false;
    slice_config.slice_height.with::<Micrometer, _>(|value| {
        let response = crate::interface::components::drag_value(value).suffix(" μm").range(1.0..=f32::MAX).ui(ui);
        editing = being_edited(&response);
    });
    history_tracked_value(
        (editing, ui, &mut app.history),
        ("slice_height", || SliceConfigAction::SliceHeight(old_slice_height).into()),
    );
}

/// mslicer-ai: Druckermaße aus der Auswahl übernehmen (läuft jeden Frame, unabhängig vom
/// sichtbaren Bereich) und als Vorgabe für neue Projekte merken. ORSA: Ein Wechsel übernimmt
/// [`crate::interface::printer_select::switch_printer`] sofort; hier bleiben Änderungen an eigenen
/// Druckern (Vorlagen bearbeiten) – als ein Verlaufsschritt je Änderung.
pub fn sync_platform(app: &mut App) {
    let Some(printer) = crate::core::config::printers::resolve(&app.config, app.state.selected_printer) else {
        return;
    };
    if !crate::core::config::printers::apply_platform(&mut app.project, &mut app.history, &printer) {
        return;
    }

    // Vorgabe für neue Projekte und den nächsten Start
    let default = &mut app.config.default_slice_config;
    default.platform_resolution = printer.resolution;
    default.platform_size = printer.volume;
}

/// mslicer-ai: Auflösung und Bauraum für „Eigener Drucker“ (Seitenbereich).
fn custom_platform(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    grid("custom_platform").show(ui, |ui| {
        ui.label(tr!("Platform Resolution"));
        let old_resolution = slice_config.platform_resolution;
        let editing = dragger::vec2(ui, slice_config.platform_resolution.as_mut(), |x| x);
        history_tracked_value(
            (editing, ui, &mut app.history),
            ("platform_resolution", || {
                SliceConfigAction::PlatformResolution(old_resolution).into()
            }),
        );
        ui.end_row();

        let platform = &mut slice_config.platform_size;
        let prev = *platform;
        ui.label(tr!("Platform Size (mm)"));
        let mut editing = false;
        ui.horizontal(|ui| {
            (crate::interface::components::drag_value(platform.x.raw_mut()).ui(ui)).being_edited(&mut editing);
            ui.label("×");
            (crate::interface::components::drag_value(platform.y.raw_mut()).ui(ui)).being_edited(&mut editing);
            ui.label("×");
            (crate::interface::components::drag_value(platform.z.raw_mut()).ui(ui)).being_edited(&mut editing);
        });
        history_tracked_value(
            (editing, ui, &mut app.history),
            ("platform_size", || SliceConfigAction::PlatformSize(prev).into()),
        );
        ui.end_row();
        if *platform != prev {
            (app.project.models.iter_mut())
                .for_each(|model| model.update_oob(&slice_config.platform_size));
        }
    });
}

/// mslicer-ai: Slice-Modus (Raster/Vektor) für das Menüband.
pub fn mode_combo(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    let old_mode = slice_config.mode;
    ComboBox::from_id_salt("slice_mode")
        .width(110.0)
        .selected_text(old_mode.name())
        .show_ui(ui, |ui| {
            for format in SliceMode::ALL {
                ui.selectable_value(&mut slice_config.mode, format, format.name());
            }
        });
    if slice_config.mode != old_mode {
        app.history.track(SliceConfigAction::Mode(old_mode).into());
    }
}

/// mslicer-ai: Kantenglättung (Supersampling) für das Menüband.
pub fn anti_alias_field(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    let old_supersample = slice_config.supersample;
    let mut edit = false;
    let tip = crate::i18n::tr(ANTI_ALIAS_TIP);

    if app.state.anisotropic_aa {
        crate::interface::components::drag_value(&mut slice_config.supersample.xy)
            .custom_formatter(|val, _| (val as u32).pow(2).to_string())
            .custom_parser(|val| val.parse::<u32>().ok().map(|x| x.sqrt() as f64))
            .prefix("XY ")
            .suffix("×")
            .speed(0.1)
            .range(1..=16)
            .ui(ui)
            .on_hover_text(tip)
            .being_edited(&mut edit);
        crate::interface::components::drag_value(&mut slice_config.supersample.z)
            .prefix("Z ")
            .suffix("×")
            .speed(0.1)
            .range(1..=16)
            .ui(ui)
            .on_hover_text(tip)
            .being_edited(&mut edit);
    } else {
        let mut value = slice_config.supersample.xy;
        crate::interface::components::drag_value(&mut value)
            .custom_formatter(|val, _| (val as u32).pow(3).to_string())
            .custom_parser(|val| val.parse::<u32>().ok().map(|x| x.cbrt() as f64))
            .suffix("×")
            .speed(0.1)
            .range(1..=16)
            .ui(ui)
            .on_hover_text(tip)
            .being_edited(&mut edit);
        slice_config.supersample = Supersample::splat(value);
    }
    history_tracked_value(
        (edit, ui, &mut app.history),
        ("supersample", || SliceConfigAction::Supersample(old_supersample).into()),
    );

    let hint = if app.state.anisotropic_aa {
        tr!("Link XY and Z")
    } else {
        tr!("Set XY and Z separately")
    };
    app.state.anisotropic_aa ^= ui
        .button([LINK_SIMPLE, LINK_BREAK][app.state.anisotropic_aa as usize])
        .on_hover_text(hint)
        .clicked();
}

/// mslicer-ai: Bodenschichten für das Menüband.
pub fn bottom_layers_field(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    let old = slice_config.first_layers;
    let changed = dragger::height(ui, slice_config.slice_height, &mut slice_config.first_layers);
    history_tracked_value(
        (changed, ui, &mut app.history),
        ("first_layers", || SliceConfigAction::FirstLayers(old).into()),
    );
}

/// mslicer-ai: Übergangsschichten für das Menüband.
pub fn transition_layers_field(app: &mut App, ui: &mut Ui) {
    let slice_config = &mut app.project.slice_config;
    let old = slice_config.transition_layers;
    let changed = dragger::height(ui, slice_config.slice_height, &mut slice_config.transition_layers);
    history_tracked_value(
        (changed, ui, &mut app.history),
        ("transition_layers", || SliceConfigAction::TransitionLayers(old).into()),
    );
}

pub fn transition_tip() -> &'static str {
    crate::i18n::tr(TRANSITION_LAYER_TIP)
}

/// mslicer-ai: Belichtungszeiten für das Menüband (Slicen › Belichtung).
/// ORSA: Belichtungszeit als Zahl wie im Feld des Menübands („2,55“, „2,5“, „30,0“) – dieselbe
/// Darstellung nutzt die Ergebnis-Karte, damit beide Stellen nie verschieden runden.
pub(crate) fn exposure_number(seconds: f64) -> String {
    crate::i18n::format_number(seconds, 1..=3)
}

pub fn exposure_time_field(app: &mut App, ui: &mut Ui, bottom: bool) {
    let cfg = &mut app.project.slice_config;
    let (config, key) = if bottom {
        (&mut cfg.first_exposure_config, "ribbon_first_exposure")
    } else {
        (&mut cfg.exposure_config, "ribbon_normal_exposure")
    };
    let old = config.clone();
    let response = crate::interface::components::drag_value(config.exposure_time.raw_mut())
        .custom_formatter(|v, _| exposure_number(v))
        .suffix(" s")
        .speed(0.1)
        .range(0.0..=f32::MAX)
        .ui(ui);
    let editing = being_edited(&response);
    history_tracked_value((editing, ui, &mut app.history), (key, || {
        if bottom {
            SliceConfigAction::FirstExposure(old.clone()).into()
        } else {
            SliceConfigAction::NormalExposure(old.clone()).into()
        }
    }));
}

/// mslicer-ai: Belichtungskurve als eigenes Fenster (Menüband › Slicen).
pub(crate) fn exposure_curve(app: &mut PopupApp, ui: &mut Ui) -> bool {
    let slice_config = &mut app.project.slice_config;
    exposure_remapping(&mut slice_config.exposure_remap, &mut app.state.selected_remap_point, ui);
    let editing = app.state.selected_remap_point.is_some();
    history_tracked_value(
        (editing, ui, &mut app.history),
        ("exposure_remap", || SliceConfigAction::ExposureRemap(slice_config.exposure_remap.clone()).into()),
    );
    false
}

/// mslicer-ai: Nachbearbeitungs-Schalter für das Menüband (Parameter im Seitenbereich).
pub fn post_toggles(app: &mut App, ui: &mut Ui) {
    let post = &mut app.project.post_processing;

    let old = post.variable_layer_height.clone();
    let mut on = old.enabled;
    if ui
        .checkbox(&mut on, egui::RichText::new(tr!("Variable Layer Height")).size(12.5))
        .on_hover_text(tr!("Merges identical layers into thicker layers to reduce printing time while retaining resolution where needed."))
        .changed()
    {
        post.variable_layer_height.enabled = on;
        app.history.track(SliceConfigAction::VariableLayerHeight(old).into());
    }

    let old = post.elephant_foot_fixer.clone();
    let mut on = old.enabled;
    if ui
        .checkbox(&mut on, egui::RichText::new(tr!("Elephant Foot Fixer (Deprecated)")).size(12.5))
        .on_hover_text(tr!("Fixes the 'Elephant Foot' effect by exposing the edges of the bottom layers at a lower intensity. You may have to make a few test prints to find the right settings for your printer and resin."))
        .changed()
    {
        post.elephant_foot_fixer.enabled = on;
        app.history.track(SliceConfigAction::ElephantFootFixer(old).into());
    }
}
