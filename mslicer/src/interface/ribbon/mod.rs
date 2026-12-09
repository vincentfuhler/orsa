//! mslicer-ai: Werkzeugleiste mit Reitern entlang des Druckablaufs
//! (Modell → Ausrichten → Stützen → Slicen → Drucken, dazu Werkzeuge und Ansicht).
//!
//! Enthält nur Funktionen, die mslicer bereits kann. Assistent-Befehle (mslicer-ai / Claude)
//! sind sichtbar, aber deaktiviert, bis der Rückkanal zur KI existiert.

use egui::{
    Align, Align2, Button, Color32, ComboBox, Context, CornerRadius, FontId, Frame, Id, Image,
    ImageSource, Margin, Rect, Response, RichText, Sense, Stroke, TopBottomPanel, Ui, Vec2, Widget,
    load::Bytes, pos2, text::LayoutJob, vec2,
};
use slicer::geometry::bounds::Bounds3D;

use crate::{
    core::{App, state::Tool},
    interface::{
        flyouts::{self, Flyout},
        panels::{Tab, supports::generate_support},
        popup::{Popup, PopupApp},
        shortcuts::{self, Shortcut},
        theme::ACCENT,
        tools,
    },
    task::{FileDialog, FlipWinding, MeshRepair, MeshSave, SplitBodies},
    interface::{elements::top_bar::collect_instances, panels::sliced::save_file},
};

macro_rules! icon {
    ($name:literal) => {
        ImageSource::Bytes {
            uri: concat!("bytes://ribbon/", $name, ".svg").into(),
            bytes: Bytes::Static(include_bytes!(concat!("icons/", $name, ".svg"))),
        }
    };
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RibbonTab {
    Model,
    Orient,
    #[default]
    Supports,
    Slice,
    Print,
    Tools,
    View,
}

impl RibbonTab {
    const WORKFLOW: [Self; 5] = [Self::Model, Self::Orient, Self::Supports, Self::Slice, Self::Print];
    const AUX: [Self; 2] = [Self::Tools, Self::View];

    fn name(self) -> &'static str {
        match self {
            Self::Model => tr!("Model"),
            Self::Orient => tr!("Orient"),
            Self::Supports => tr!("Supports"),
            Self::Slice => tr!("Slice"),
            Self::Print => tr!("Print"),
            Self::Tools => tr!("Tools"),
            Self::View => tr!("View"),
        }
    }
}

const ASSISTANT_HINT: &str =
    "Triggered in the chat with Claude, e.g. “check the supports”. The result appears in the card on the right.";
const SELECT_ONE_HINT: &str = "Select exactly one model first.";

const TAB_ID: &str = "mslicer_ai_ribbon_tab";

/// Aktiver Reiter (für die Karten über der 3D-Ansicht).
pub fn active_tab(ctx: &Context) -> RibbonTab {
    ctx.data_mut(|d| *d.get_temp_mut_or_default(Id::new(TAB_ID)))
}

/// Reiter wechseln (z. B. „Weiter zu Drucken“ in der Ergebnis-Karte).
pub fn set_active_tab(ctx: &Context, tab: RibbonTab) {
    ctx.data_mut(|d| d.insert_temp(Id::new(TAB_ID), tab));
}

fn flyout_button(ui: &mut Ui, icon: ImageSource<'static>, label: &str, flyout: Flyout) {
    let open = flyouts::is_open(ui.ctx(), flyout);
    toggle_small(ui, icon, label, open).then(|| flyouts::toggle(ui.ctx(), flyout));
}

pub fn ui(app: &mut App, ctx: &Context) {
    crate::interface::panels::slice_config::sync_platform(app);
    (app.state.shared_webhook).sync(&app.config.remote_print.webhook, app.config.remote_print.alert_completion);
    let id = Id::new(TAB_ID);
    let mut tab: RibbonTab = ctx.data_mut(|d| *d.get_temp_mut_or_default(id));

    let visuals = ctx.style().visuals.clone();
    let strip_bg = visuals.extreme_bg_color;
    let body_bg = visuals.panel_fill;
    let line = visuals.widgets.noninteractive.bg_stroke.color;

    TopBottomPanel::top("mslicer_ai_ribbon")
        .frame(Frame::NONE.fill(strip_bg))
        .show_separator_line(true)
        .show(ctx, |ui| {
            // Reiterleiste
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(10.0);
                for t in RibbonTab::WORKFLOW {
                    tab_button(ui, &mut tab, t, ACCENT, body_bg);
                }
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
                ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0_f32, line));
                ui.add_space(8.0);
                for t in RibbonTab::AUX {
                    tab_button(ui, &mut tab, t, visuals.weak_text_color(), body_bg);
                }
            });

            // Werkzeugleiste
            Frame::NONE
                .fill(body_bg)
                .inner_margin(Margin { left: 8, right: 8, top: 8, bottom: 2 })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
                        match tab {
                            RibbonTab::Model => model_tab(app, ui, ctx),
                            RibbonTab::Orient => orient_tab(app, ui),
                            RibbonTab::Supports => supports_tab(app, ui),
                            RibbonTab::Slice => slice_tab(app, ui),
                            RibbonTab::Print => print_tab(app, ui),
                            RibbonTab::Tools => tools_tab(app, ui),
                            RibbonTab::View => view_tab(app, ui),
                        }
                    });
                });
        });

    ctx.data_mut(|d| d.insert_temp(id, tab));
}

// ---------------------------------------------------------------- Reiter

fn model_tab(app: &mut App, ui: &mut Ui, ctx: &Context) {
    use crate::interface::panels::models::{duplicate_selected, model};
    let single = single_model(app);
    let any = app.state.selected.has_models();

    group(ui, tr!("File"), |ui| {
        if large(ui, icon!("imp"), tr!("Import Model"), true, false).on_hover_text("⌘I").clicked() {
            run(app, ctx, shortcuts::IMPORT_MODEL_SHORTCUT);
        }
        ui.vertical(|ui| {
            small(ui, icon!("open"), tr!("Open Project"), "⌘O", true)
                .clicked()
                .then(|| run(app, ctx, shortcuts::LOAD_PROJECT_SHORTCUT));
            small(ui, icon!("save"), tr!("Save Project"), "⌘S", true)
                .clicked()
                .then(|| run(app, ctx, shortcuts::SAVE_PROJECT_SHORTCUT));
            small(ui, icon!("stl"), tr!("Export Mesh"), "", single.is_some())
                .on_disabled_hover_text(tr(SELECT_ONE_HINT))
                .clicked()
                .then(|| export_mesh(app, single.unwrap()));
        });
        ui.vertical(|ui| {
            flyout_button(ui, icon!("note"), tr!("Notes…"), Flyout::Notes);
        });
    });

    group(ui, tr!("Mesh"), |ui| {
        let r = large(ui, icon!("repair"), tr!("Repair"), single.is_some(), false)
            .on_disabled_hover_text(tr(SELECT_ONE_HINT));
        if r.clicked() {
            app.tasks.add(MeshRepair::new(&app.project.models[single.unwrap()]));
        }
        ui.vertical(|ui| {
            small(ui, icon!("split"), tr!("Split Bodies"), "", single.is_some())
                .on_disabled_hover_text(tr(SELECT_ONE_HINT))
                .clicked()
                .then(|| app.tasks.add(SplitBodies::new(&mut app.project.models[single.unwrap()])));
            small(ui, icon!("shade"), tr!("Flip Normals"), "", single.is_some())
                .on_disabled_hover_text(tr(SELECT_ONE_HINT))
                .clicked()
                .then(|| app.tasks.add(FlipWinding::new(&app.project.models[single.unwrap()])));
        });
    });

    group(ui, tr!("Transform"), |ui| {
        ui.add_enabled_ui(single.is_some(), |ui| {
            egui::Grid::new("ribbon_transform").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
                ui.label(RichText::new(tr!("Position")).size(12.0).weak());
                match single {
                    Some(i) => model::position_field(app, ui, i),
                    None => placeholder_vec3(ui),
                }
                ui.end_row();
                ui.label(RichText::new(tr!("Scale")).size(12.0).weak());
                ui.horizontal(|ui| match single {
                    Some(i) => model::scale_field(app, ui, i),
                    None => placeholder_vec3(ui),
                });
                ui.end_row();
                ui.label(RichText::new(tr!("Mesh Units")).size(12.0).weak());
                ui.horizontal(|ui| match single {
                    Some(i) => model::unit_field(app, ui, i),
                    None => {
                        ui.label(RichText::new("–").weak());
                    }
                });
                ui.end_row();
            });
        })
        .response
        .on_disabled_hover_text(tr(SELECT_ONE_HINT));
    });

    group(ui, tr!("Arrange"), |ui| {
        large(ui, icon!("plate"), tr!("Drop to Plate"), any, false)
            .on_disabled_hover_text(tr!("Select a model first."))
            .clicked()
            .then(|| align_selected_to_bed(app));
        ui.vertical(|ui| {
            small(ui, icon!("arrange"), tr!("Quick Layout"), "", !app.project.models.is_empty())
                .clicked()
                .then(|| run(app, ctx, shortcuts::LAYOUT_SHORTCUT));
            small(ui, icon!("dup"), tr!("Duplicate"), "⌘D", any)
                .on_disabled_hover_text(tr!("Select a model first."))
                .clicked()
                .then(|| duplicate_selected(app));
            small(ui, icon!("split"), tr!("Collect Instances"), "", app.project.models.len() > 1)
                .clicked()
                .then(|| collect_instances(app));
        });
    });

    assistant(ui, icon!("claude"), tr!("Assess Mesh"));
}

/// Graue Platzhalter-Felder, solange kein einzelnes Modell gewählt ist.
fn placeholder_vec3(ui: &mut Ui) {
    let mut v = [0.0_f32; 3];
    ui.add_enabled_ui(false, |ui| {
        crate::interface::components::dragger::vec3(ui, &mut v, |x| x);
    });
}

fn orient_tab(app: &mut App, ui: &mut Ui) {
    use crate::interface::panels::{models::model, sliced};
    let any = app.state.selected.has_models();
    let single = single_model(app);
    group(ui, tr!("Orient"), |ui| {
        let active = app.state.tool == Tool::Orient;
        large(ui, icon!("face"), tr!("Face to Plate"), true, active)
            .on_hover_text(tr!("Click a face of the model to place it on the build plate."))
            .clicked()
            .then(|| app.state.tool = if active { Tool::Select } else { Tool::Orient });
        ui.vertical(|ui| {
            small(ui, icon!("plate"), tr!("Drop to Plate"), "", any)
                .clicked()
                .then(|| align_selected_to_bed(app));
        });
    });

    group(ui, tr!("Rotation"), |ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(tr!("X / Y / Z in degrees")).size(12.0).weak());
            ui.add_enabled_ui(single.is_some(), |ui| match single {
                Some(i) => model::rotation_field(app, ui, i),
                None => placeholder_vec3(ui),
            })
            .response
            .on_disabled_hover_text(tr(SELECT_ONE_HINT));
        });
    });

    group(ui, tr!("Visible Faces"), |ui| {
        ui.vertical(|ui| {
            small(ui, icon!("face"), tr!("Set"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
            small(ui, icon!("reset"), tr!("Reset"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
        });
    });

    group(ui, tr!("Analysis"), |ui| {
        let state = sliced::islands_state(app);
        let label = if state == Some(true) { tr!("Islands Detected") } else { tr!("Detect Islands") };
        large(ui, icon!("island"), label, state == Some(false), state == Some(true))
            .on_hover_text(tr(sliced::DETECT_ISLANDS_TIP))
            .on_disabled_hover_text(tr!("Island detection runs on the sliced result. Slice first."))
            .clicked()
            .then(|| {
                sliced::detect_islands(app);
                app.panels.focus_tab(Tab::Sliced);
            });
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                overhang_toggle(app, ui);
                ui.add(egui::DragValue::new(&mut app.config.render.overhangs.1).range(0.0..=90.0).suffix("°"))
                    .on_hover_text(tr!("Max. angle"));
            });
            small(ui, icon!("suction"), tr!("Suction Cups"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
            small(ui, icon!("trap"), tr!("Resin Traps"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
        });
    });

    assistant(ui, icon!("suggest"), tr!("Suggest Orientation"));
}

fn supports_tab(app: &mut App, ui: &mut Ui) {
    let single = single_model(app);
    let pending_id = Id::new("mslicer_ai_pending_generate");
    let pending: Option<crate::core::project::model::ModelId> = ui.ctx().data(|d| d.get_temp(pending_id));

    // Vorbereitung fertig? Dann jetzt generieren.
    if let Some(id) = pending
        && let Some(idx) = app.project.models.iter().position(|m| m.id == id)
        && app.project.models[idx].has_acceleration_structures()
    {
        generate_support(app, idx);
        ui.ctx().data_mut(|d| d.remove::<crate::core::project::model::ModelId>(pending_id));
    }
    let busy = pending.is_some();

    group(ui, tr!("Automatic"), |ui| {
        let label = if busy { tr!("Preparing…") } else { tr!("Generate Supports") };
        large(ui, icon!("gen"), label, single.is_some() && !busy, false)
            .on_disabled_hover_text(tr(SELECT_ONE_HINT))
            .clicked()
            .then(|| {
                let idx = single.unwrap();
                let model = &app.project.models[idx];
                if model.has_acceleration_structures() {
                    generate_support(app, idx);
                } else {
                    let id = model.id;
                    app.tasks.add(crate::task::BuildAccelerationStructures::new(model));
                    ui.ctx().data_mut(|d| d.insert_temp(pending_id, id));
                }
            });
        large(ui, icon!("islands"), tr!("Support Islands"), false, false).on_disabled_hover_text(tr(ASSISTANT_HINT));
    });

    group(ui, tr!("Manual"), |ui| {
        let active = app.state.tool == Tool::Support;
        large(ui, icon!("place"), tr!("Place Supports"), true, active)
            .clicked()
            .then(|| app.state.tool = if active { Tool::Select } else { Tool::Support });
        let any = app.state.selected_supports.count() > 0;
        ui.vertical(|ui| {
            small(ui, icon!("move"), tr!("Move"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
            small(ui, icon!("del"), tr!("Delete Selected"), "", any)
                .on_disabled_hover_text(tr!("Select supports in the 3D view first."))
                .clicked()
                .then(|| crate::interface::panels::supports::delete_selected(app));
            small(ui, icon!("mark"), tr!("Deselect"), "", any)
                .clicked()
                .then(|| app.state.selected_supports.clear());
        });
    });

    group(ui, tr!("Preset"), |ui| {
        use ::tools::supports::mesh::SupportPreset;
        ui.vertical(|ui| {
            let preset = &mut app.project.support_config.preset;
            let name = |p: &SupportPreset| {
                if *p == SupportPreset::LIGHT {
                    crate::i18n::tr_ctx("support preset", "Light")
                } else if *p == SupportPreset::HEAVY {
                    crate::i18n::tr_ctx("support preset", "Heavy")
                } else if *p == SupportPreset::MDEIUM {
                    crate::i18n::tr_ctx("support preset", "Medium")
                } else {
                    tr!("Custom")
                }
            };
            egui::Grid::new("ribbon_support_preset_grid").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
                ui.label(RichText::new(tr!("Strength")).size(12.0).weak());
                ComboBox::from_id_salt("ribbon_support_preset")
                    .width(96.0)
                    .selected_text(name(preset))
                    .show_ui(ui, |ui| {
                        for p in [SupportPreset::LIGHT, SupportPreset::MDEIUM, SupportPreset::HEAVY] {
                            let label = name(&p);
                            ui.selectable_value(preset, p, label);
                        }
                    });
                ui.end_row();

                ui.label(RichText::new(tr!("Tip Ø")).size(12.0).weak());
                preset.tip_radius.with::<common::units::Milimeter, _>(|r| {
                    let mut d = *r * 2.0;
                    if egui::DragValue::new(&mut d).speed(0.01).range(0.05..=5.0).fixed_decimals(2).suffix(" mm").ui(ui).changed() {
                        *r = d / 2.0;
                    }
                });
                ui.end_row();

                ui.label(RichText::new(tr!("Spacing")).size(12.0).weak());
                let placement = &mut app.project.support_config.auto_placement;
                egui::DragValue::new(&mut placement.face_support_spacing)
                    .speed(0.01)
                    .range(0.1..=50.0)
                    .suffix(" mm")
                    .ui(ui)
                    .on_hover_text(tr!("Distance between supports under flat downward faces."));
                ui.end_row();
            });
        });
        ui.vertical(|ui| {
            flyout_button(ui, icon!("fix"), tr!("Advanced…"), Flyout::SupportAdvanced);
        });
    });

    group(ui, tr!("Foundation"), |ui| {
        egui::Grid::new("ribbon_support_base").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
            let config = &mut app.project.support_config;
            ui.label(RichText::new(tr!("Raft")).size(12.0).weak());
            config.raft_height.with::<common::units::Milimeter, _>(|x| {
                egui::DragValue::new(x).suffix(" mm").speed(0.1).range(0.0..=20.0).ui(ui)
            }).on_hover_text(tr!("Height of the raft under the supports. The raft offset is under Preset › Advanced…"));
            ui.end_row();
            ui.label(RichText::new(tr!("Lift off Plate")).size(12.0).weak());
            config.default_lift.with::<common::units::Milimeter, _>(|x| {
                egui::DragValue::new(x).suffix(" mm").speed(0.1).range(0.0..=50.0).ui(ui)
            }).on_hover_text(tr!("How far the model is lifted off the plate when supports are generated."));
            ui.end_row();
        });
    });

    group(ui, tr!("Check"), |ui| {
        large(ui, icon!("check"), tr!("Check Islands"), false, false)
            .on_disabled_hover_text(tr(ASSISTANT_HINT));
        ui.vertical(|ui| {
            overhang_toggle(app, ui);
            small(ui, icon!("suction"), tr!("Suction Cups"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
            small(ui, icon!("cavity"), tr!("Cavities"), "", false).on_disabled_hover_text(tr(ASSISTANT_HINT));
        });
    });

    assistant(ui, icon!("claude"), tr!("Review Supports"));
}

fn slice_tab(app: &mut App, ui: &mut Ui) {
    use crate::interface::panels::{resin, slice_config};

    group(ui, tr!("Printer"), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            slice_config::printer_combo(app, ui);
            let cfg = &app.project.slice_config;
            ui.label(
                RichText::new(format!(
                    "{} × {} px · {:.0} × {:.0} × {:.0} mm",
                    cfg.platform_resolution.x,
                    cfg.platform_resolution.y,
                    cfg.platform_size.x.raw(),
                    cfg.platform_size.y.raw(),
                    cfg.platform_size.z.raw()
                ))
                .weak()
                .size(12.0),
            );
            ui.horizontal(|ui| {
                if ui
                    .add(Button::new(RichText::new(tr!("Edit Printer Presets")).size(12.5)).min_size(vec2(0.0, 22.0)))
                    .clicked()
                {
                    Popup::new(tr!("Edit Printer Presets"), slice_config::edit_presets)
                        .close_button(true)
                        .open(&mut app.popup);
                }
                let custom = matches!(app.state.selected_printer, crate::core::selected::SelectedPrinter::Project);
                if custom {
                    flyout_button(ui, icon!("printer"), tr!("Custom Printer…"), Flyout::CustomPrinter);
                }
            });
        });
    });

    group(ui, tr!("Resin"), |ui| resin::ribbon(app, ui));

    group(ui, tr!("Layers"), |ui| {
        egui::Grid::new("ribbon_layers").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
            ui.label(RichText::new(tr!("Layer Height")).size(12.0).weak());
            slice_config::layer_height_field(app, ui);
            ui.end_row();
            ui.label(RichText::new(tr!("Bottom Layers")).size(12.0).weak());
            slice_config::bottom_layers_field(app, ui);
            ui.end_row();
            ui.label(RichText::new(tr!("Transition Layers")).size(12.0).weak())
                .on_hover_text(slice_config::transition_tip());
            slice_config::transition_layers_field(app, ui);
            ui.end_row();
        });
    });

    group(ui, tr!("Exposure"), |ui| {
        egui::Grid::new("ribbon_exposure").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
            ui.label(RichText::new(tr!("Layer")).size(12.0).weak());
            slice_config::exposure_time_field(app, ui, false);
            ui.end_row();
            ui.label(RichText::new(tr!("Bottom")).size(12.0).weak());
            slice_config::exposure_time_field(app, ui, true);
            ui.end_row();
        });
        ui.vertical(|ui| {
            small(ui, icon!("remap"), tr!("Exposure Curve"), "", true)
                .on_hover_text(tr!("Maps grayscale values of anti-aliased edges to the exposure."))
                .clicked()
                .then(|| {
                    Popup::new(tr!("Exposure Curve"), slice_config::exposure_curve)
                        .close_button(true)
                        .open(&mut app.popup)
                });
            flyout_button(ui, icon!("lift"), tr!("Lift & Power…"), Flyout::ExposureTables);
        });
    });

    group(ui, tr!("Quality"), |ui| {
        egui::Grid::new("ribbon_quality").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
            ui.label(RichText::new(tr!("Slice Mode")).size(12.0).weak());
            slice_config::mode_combo(app, ui);
            ui.end_row();
            ui.label(RichText::new(tr!("Anti Aliasing")).size(12.0).weak());
            ui.horizontal(|ui| slice_config::anti_alias_field(app, ui));
            ui.end_row();
        });
    });

    group(ui, tr!("Post-Processing"), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            slice_config::post_toggles(app, ui);
            flyout_button(ui, icon!("fix"), tr!("Parameters…"), Flyout::PostProcessing);
        });
    });

    group(ui, tr!("Slice"), |ui| {
        let can = !app.is_slicing() && !app.project.models.is_empty();
        primary(ui, icon!("slice"), tr!("Slice"), can)
            .on_hover_text("⌘R")
            .clicked()
            .then(|| app.slice());
        large(ui, icon!("layers"), tr!("Layer Preview"), app.slice_operation.is_some(), false)
            .on_disabled_hover_text(tr!("Slice first."))
            .clicked()
            .then(|| app.panels.focus_tab(Tab::Sliced));
    });

    assistant(ui, icon!("claude"), tr!("Review Profile"));
}

fn print_tab(app: &mut App, ui: &mut Ui) {
    use crate::{core::state::RemotePrintConnectStatus, interface::panels::{remote_print, sliced}};
    use ::remote_print::client::{PrintState, TransferState};
    use common::slice::{SliceMode, format::{Format, RasterFormat, VectorFormat}};

    // Slice-Ergebnis für den Export einsammeln (falls vorhanden)
    let export = app.slice_operation.as_ref().and_then(|op| {
        let guard = op.result();
        guard.as_ref().map(|r| {
            (r.config.clone(), op.preview(), r.slice_data(), r.variable_layer_thickness.is_some())
        })
    });
    let raster = export.as_ref().is_some_and(|e| e.0.mode == SliceMode::Raster);

    group(ui, tr!("File"), |ui| {
        let (label, format) = match export.as_ref().map(|e| e.0.mode) {
            Some(SliceMode::Vector) => (tr!("Save as .svg"), Format::Vector(VectorFormat::Svg)),
            _ => (tr!("Save as .goo"), Format::Raster(RasterFormat::Goo)),
        };
        let save = primary(ui, icon!("goo"), label, export.is_some()).on_disabled_hover_text(tr!("Slice first."));
        if save.clicked()
            && let Some((config, preview, data, _)) = export.clone()
        {
            app.tasks.add(save_file(config, preview, format, data));
        }
        ui.vertical(|ui| {
            let other = small(ui, icon!("goo"), tr!("Other Formats"), "", raster)
                .on_disabled_hover_text(tr!("Slice first."));
            if let Some((config, preview, data, variable)) = export.clone().filter(|_| raster) {
                egui::Popup::menu(&other).show(|ui| {
                    ui.set_width(170.0);
                    for format in RasterFormat::ALL {
                        let disabled = variable && matches!(format, RasterFormat::NanoDLP);
                        let mut r = ui.add_enabled(!disabled, Button::new(format.name()));
                        if let Some(tip) = format.tip() {
                            r = r.on_hover_text(tip);
                        }
                        if r.clicked() {
                            app.tasks.add(save_file(config.clone(), preview.clone(), Format::Raster(format), data.clone()));
                        }
                    }
                });
            }
        });
    });

    // Drucker im Netzwerk
    let initialized = app.remote_print.is_initialized();
    let clients = if initialized { app.remote_print.clients() } else { Vec::new() };
    let target_id = Id::new("mslicer_ai_print_target");
    let wanted: Option<String> = ui.ctx().data(|d| d.get_temp(target_id));
    let target = clients
        .iter()
        .find(|c| Some(&c.mainboard) == wanted.as_ref())
        .or(clients.first());
    let busy = app.state.remote_print_connecting != RemotePrintConnectStatus::None;

    group(ui, tr!("Printers on the Network"), |ui| {
        if !initialized {
            large(ui, icon!("printerNet"), tr!("Enable Remote Print"), true, false)
                .on_hover_text(tr!("Remote print services are disabled by default for security reasons. Only Chitu mainboard printers are supported."))
                .clicked()
                .then(|| remote_print::initialize(app));
            return;
        }
        large(ui, icon!("scan"), tr!("Scan"), !busy, false)
            .on_hover_text(tr!("Searches the local network for printers."))
            .clicked()
            .then(|| remote_print::scan(app));
        let can_transfer = target.as_ref().is_some_and(|c| c.can_transfer());
        let upload = large(ui, icon!("upload"), tr!("Upload"), can_transfer, false)
            .on_hover_text(tr!("Sends a file to the selected printer. Start the print afterwards under Print Job."))
            .on_disabled_hover_text(tr!("Connect a printer first."));
        if let Some(mb) = target.map(|c| c.mainboard.clone()) {
            egui::Popup::menu(&upload).show(|ui| {
                ui.set_width(200.0);
                if ui.add_enabled(raster, Button::new(tr!("Current Slice Result"))).on_disabled_hover_text(tr!("Slice first.")).clicked() {
                    sliced::remote_send(app, mb.clone());
                }
                if ui.button(tr!("File from Disk (.goo / .ctb)…")).clicked() {
                    remote_print::upload_file(app, mb.clone());
                }
            });
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            match &target {
                Some(t) => {
                    ComboBox::from_id_salt("mslicer_ai_print_target")
                        .width(190.0)
                        .selected_text(&t.name)
                        .show_ui(ui, |ui| {
                            for c in &clients {
                                if ui.selectable_label(c.mainboard == t.mainboard, &c.name).clicked() {
                                    ui.ctx().data_mut(|d| d.insert_temp(target_id, c.mainboard.clone()));
                                }
                            }
                        });
                }
                None => {
                    let text = match app.state.remote_print_connecting {
                        RemotePrintConnectStatus::Scanning => tr!("Scanning for printers…"),
                        RemotePrintConnectStatus::Connecting => tr!("Connecting to printer…"),
                        _ => tr!("No printer connected"),
                    };
                    ui.label(RichText::new(text).size(12.0).weak());
                }
            }
            let add = small(ui, icon!("printer"), tr!("Add Printer…"), "", !busy)
                .on_hover_text(tr!("Connect to a printer by its IP address."));
            egui::Popup::menu(&add)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.label(tr!("IP address of the printer:"));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut app.state.working_address).hint_text("192.168.1.233").desired_width(140.0));
                        if ui.button(tr!("Connect")).clicked() && remote_print::connect(app) {
                            ui.close();
                        }
                    });
                });
            small(ui, icon!("stop"), tr!("Disable Remote Print"), "", true)
                .clicked()
                .then(|| app.remote_print.shutdown());
        });
    });

    group(ui, tr!("Print Job"), |ui| {
        let (mb, print, transfer) = match &target {
            Some(t) => (t.mainboard.as_str(), Some(&t.print), Some(&t.transfer)),
            None => ("", None, None),
        };
        let uploaded = match (print, transfer) {
            (Some(PrintState::None), Some(TransferState::Complete { file })) => Some(file.clone()),
            _ => None,
        };
        let printing = matches!(print, Some(PrintState::Printing { .. }));
        let paused = matches!(print, Some(PrintState::Stopped { pause: true, .. }));

        let start = large(ui, icon!("play"), tr!("Start Print"), uploaded.is_some(), false)
            .on_disabled_hover_text(tr!("Upload a sliced file first."));
        if start.clicked()
            && let Some(file) = &uploaded
            && let Err(e) = app.remote_print.print(mb, file)
        {
            tracing::warn!("Failed to start print: {e:?}");
        }
        ui.vertical(|ui| {
            let mut result = Ok(());
            if small(ui, icon!("pause"), tr!("Pause"), "", printing).clicked() {
                result = app.remote_print.pause_print(mb);
            }
            if small(ui, icon!("play"), tr!("Resume"), "", paused).clicked() {
                result = app.remote_print.resume_print(mb);
            }
            if small(ui, icon!("stop"), tr!("Cancel"), "", printing || paused).clicked() {
                result = app.remote_print.stop_print(mb);
            }
            if let Err(e) = result {
                tracing::warn!("Failed to execute print action: {e:?}");
            }
        });
        if let Some(PrintState::Printing { base }) = print {
            ui.label(RichText::new(format!("{} / {}", base.layer, base.total_layers)).size(12.0).weak());
        }
    });

    group(ui, tr!("Notification"), |ui| {
        ui.vertical(|ui| {
            let cfg = &mut app.config.remote_print;
            if toggle_small(ui, icon!("note"), tr!("Notify on print completion"), cfg.alert_completion) {
                cfg.alert_completion = !cfg.alert_completion;
            }
            if toggle_small(ui, icon!("hook"), tr!("Webhook on print completion"), cfg.webhook.enabled) {
                cfg.webhook.enabled = !cfg.webhook.enabled;
            }
        });
    });

    assistant(ui, icon!("claude"), tr!("Release Check"));
}

fn tools_tab(app: &mut App, ui: &mut Ui) {
    macro_rules! tool_small {
        ($ui:expr, $icon:expr, $m:ident) => {
            small($ui, $icon, tr(tools::$m::NAME), "", true)
                .on_hover_text(tr(tools::$m::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::$m::NAME, tools::$m::interface));
        };
    }
    macro_rules! tool_large {
        ($ui:expr, $icon:expr, $m:ident) => {
            large($ui, $icon, tr(tools::$m::NAME), true, false)
                .on_hover_text(tr(tools::$m::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::$m::NAME, tools::$m::interface));
        };
    }

    group(ui, tr!("Assistant"), |ui| {
        let on = app.config.ui.assistant;
        large(ui, icon!("claude"), if on { tr!("Assistant on") } else { tr!("Assistant off") }, true, on)
            .on_hover_text(tr!("Switches the AI assistant (Claude with mslicer-ai) on or off. When off, its buttons are hidden everywhere except here and it can no longer change the scene."))
            .clicked()
            .then(|| app.config.ui.assistant = !on);
        ui.vertical(|ui| {
            let weak = ui.visuals().weak_text_color();
            let (line1, line2) = match &app.live {
                None => (tr!("Live channel inactive").to_owned(), tr!("Start mslicer with --live").to_owned()),
                Some(live) if !on => (tr!("Commands are rejected").to_owned(), format!("{} {}", tr!("Port"), live.port())),
                Some(live) if live.connected() => (tr!("Connected").to_owned(), format!("{} {}", tr!("Port"), live.port())),
                Some(live) => (tr!("Waiting for connection").to_owned(), format!("{} {}", tr!("Port"), live.port())),
            };
            ui.label(RichText::new(line1).size(12.5));
            ui.label(RichText::new(line2).size(11.5).color(weak));
        });
    });

    group(ui, tr!("Calibrate"), |ui| {
        tool_large!(ui, icon!("test"), exposure_test);
        ui.vertical(|ui| {
            tool_small!(ui, icon!("test"), internal_exposure_test);
            tool_small!(ui, icon!("pattern"), test_pattern);
        });
    });
    group(ui, tr!("Compare"), |ui| {
        tool_large!(ui, icon!("diff"), sliced_diff);
    });
    group(ui, tr!("Layout"), |ui| {
        tool_large!(ui, icon!("arrange"), auto_layout);
    });
    group(ui, tr!("Create"), |ui| {
        tool_large!(ui, icon!("image"), image);
        ui.vertical(|ui| {
            tool_small!(ui, icon!("image"), height_map);
            tool_small!(ui, icon!("pcb"), printed_circuit_board);
        });
        ui.vertical(|ui| {
            tool_small!(ui, icon!("cavity"), phonograph_record);
            tool_small!(ui, icon!("iso"), graphics_3d);
        });
    });
    #[cfg(feature = "experimental")]
    group(ui, tr!("Experimental"), |ui| {
        ui.vertical(|ui| {
            tool_small!(ui, icon!("slice"), sdf_slicer);
            tool_small!(ui, icon!("slice"), brep_slicer);
        });
    });
}

fn view_tab(app: &mut App, ui: &mut Ui) {
    use crate::core::config::render::{Projection, RenderStyle};
    group(ui, tr!("Camera"), |ui| {
        large(ui, icon!("fit"), tr!("View All"), true, false)
            .clicked()
            .then(|| view_all(app));
        large(ui, icon!("reset"), tr!("Reset View"), true, false)
            .clicked()
            .then(|| app.camera = Default::default());
        ui.vertical(|ui| {
            let ortho = app.config.render.projection == Projection::Orthographic;
            small(ui, icon!("iso"), if ortho { tr!("Perspective") } else { tr!("Orthographic") }, "", true)
                .clicked()
                .then(|| {
                    app.config.render.projection = if ortho { Projection::Perspective } else { Projection::Orthographic }
                });
        });
    });
    group(ui, tr!("Display"), |ui| {
        let style = &mut app.config.render.style;
        for (s, icon, label) in [
            (RenderStyle::Rendered, icon!("shade"), tr!("Rendered")),
            (RenderStyle::Normals, icon!("lang"), tr!("Normals")),
            (RenderStyle::RandomTriangle, icon!("pattern"), tr!("Triangles")),
        ] {
            let on = *style == s;
            large(ui, icon, label, true, on).clicked().then(|| *style = s);
        }
        ui.vertical(|ui| {
            let on = app.config.render.overhangs.0;
            toggle_small(ui, icon!("overhang"), tr!("Color Overhangs"), on)
                .then(|| app.config.render.overhangs.0 = !on);
        });
    });
    group(ui, tr!("Guides"), |ui| {
        ui.vertical(|ui| {
            let on = app.config.render.bounding_box.enabled;
            toggle_small(ui, icon!("fit"), tr!("Bounding Boxes"), on)
                .then(|| app.config.render.bounding_box.enabled = !on);
            let on = app.config.render.ambient_occlusion.enabled;
            toggle_small(ui, icon!("shade"), tr!("Ambient Occlusion"), on)
                .then(|| app.config.render.ambient_occlusion.enabled = !on);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Grid Size")).size(12.0).weak());
                ui.add(egui::DragValue::new(&mut app.config.render.grid_size).speed(0.1).range(1.0..=f32::MAX).suffix(" mm"));
            });
        });
    });
    group(ui, tr!("Window"), |ui| {
        ui.vertical(|ui| {
            let resp = small(ui, icon!("panels"), tr!("Panels"), egui_phosphor::regular::CARET_DOWN, true);
            egui::Popup::menu(&resp).show(|ui| {
                ui.checkbox(&mut app.config.ui.objects_card, tr!("Objects"));
                ui.checkbox(&mut app.config.ui.result_card, tr!("Result Card"));
                ui.separator();
                for tab in [Tab::Sliced, Tab::Logs] {
                    app.panels.checkbox(tab, |open| {
                        ui.checkbox(open, tab.name());
                    });
                }
            });
            small(ui, icon!("reset"), tr!("Reset Interface"), "", true)
                .clicked()
                .then(|| app.state.queue_reset_ui = true);
            let on = app.config.ui.hover_overlay;
            toggle_small(ui, icon!("why"), tr!("Hover Info"), on)
                .then(|| app.config.ui.hover_overlay = !on);
        });
        ui.vertical(|ui| {
            let dark = app.config.ui.theme == egui::Theme::Dark;
            small(ui, icon!("theme"), if dark { tr!("Light Design") } else { tr!("Dark Design") }, "", true)
                .clicked()
                .then(|| app.config.ui.theme = if dark { egui::Theme::Light } else { egui::Theme::Dark });
            ui.horizontal(|ui| {
                ui.add(Image::new(icon!("lang")).fit_to_exact_size(Vec2::splat(16.0)));
                ComboBox::from_id_salt("ribbon_language")
                    .width(100.0)
                    .selected_text(app.config.ui.language.native_name())
                    .show_ui(ui, |ui| {
                        for lang in crate::i18n::Language::ALL {
                            ui.selectable_value(&mut app.config.ui.language, lang, lang.native_name());
                        }
                    });
            });
        });
    });
}

// ---------------------------------------------------------------- Aktionen

fn tr(s: &'static str) -> &'static str {
    crate::i18n::tr(s)
}

fn run(app: &mut App, ctx: &Context, s: Shortcut) {
    (s.callback)(app, ctx);
}

/// Überhänge in der 3D-Ansicht einfärben (Ausrichten › Analyse und Stützen › Prüfen).
fn overhang_toggle(app: &mut App, ui: &mut Ui) {
    let on = app.config.render.overhangs.0;
    if toggle_small(ui, icon!("overhang"), tr!("Overhangs"), on) {
        app.config.render.overhangs.0 = !on;
    }
}

fn single_model(app: &App) -> Option<usize> {
    let id = app.state.selected.single_model()?;
    app.project.models.iter().position(|m| m.id == id)
}

fn align_selected_to_bed(app: &mut App) {
    let platform = app.project.slice_config.platform_size;
    let ids: Vec<_> = app.state.selected.selected_models().collect();
    for model in app.project.models.iter_mut().filter(|m| ids.contains(&m.id)) {
        let old_pos = model.mesh.position();
        app.history.track_model(model.id, crate::core::history::ModelAction::Position(old_pos));
        model.align_to_bed();
        model.update_oob(&platform);
    }
}

fn export_mesh(app: &mut App, index: usize) {
    let mesh = app.project.models[index].mesh.inner().clone();
    let format = mesh_format::Format::Stl;
    app.tasks.add(FileDialog::save_file(
        (tr!("Mesh"), &["stl"]),
        move |_app, path, tasks| {
            tasks.push(Box::new(MeshSave::new(path.with_extension("stl"), format, mesh)));
        },
    ));
}

fn view_all(app: &mut App) {
    let mut bounds = Bounds3D::empty();
    for model in app.project.models.iter().filter(|x| !x.hidden) {
        bounds.extend(&model.bounds);
    }
    if !bounds.is_empty() {
        let (center, r) = bounds.bounding_sphere();
        app.camera.target = center;
        app.camera.visible_sphere(app.state.workspace.aspect, r);
    }
}

pub(crate) fn open_tool(app: &mut App, name: &'static str, interface: fn(&mut PopupApp, &mut Ui) -> bool) {
    Popup::new_seeded(tr(name), interface)
        .close_button(true)
        .open(&mut app.popup);
}

// ---------------------------------------------------------------- Bausteine

pub fn logo() -> ImageSource<'static> {
    icon!("logo")
}
pub fn undo() -> ImageSource<'static> {
    icon!("undo")
}
pub fn redo() -> ImageSource<'static> {
    icon!("redo")
}
pub fn assistant_icon() -> ImageSource<'static> {
    icon!("claude")
}

/// Hauptaktion (blau gefüllt), z. B. Slicen.
fn primary(ui: &mut Ui, icon: ImageSource<'static>, label: &str, enabled: bool) -> Response {
    let size = vec2(button_width(ui, label), 72.0);
    let (rect, resp) = allocate_button(ui, size, enabled);
    let visuals = ui.visuals().clone();
    let radius = CornerRadius::same(4);
    if enabled {
        let fill = if resp.hovered() { ACCENT.gamma_multiply(1.15) } else { ACCENT };
        ui.painter().rect_filled(rect, radius, fill);
    } else {
        // deaktiviert: grau statt blassblau, damit es nicht aktiv wirkt
        ui.painter().rect_filled(rect, radius, visuals.widgets.inactive.weak_bg_fill);
        ui.painter().rect_stroke(rect, radius, visuals.widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
    }
    let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + 22.0), Vec2::splat(30.0));
    let mut img = Image::new(icon).fit_to_exact_size(Vec2::splat(30.0));
    if !enabled {
        img = img.tint(Color32::from_white_alpha(90));
    }
    img.paint_at(ui, icon_rect);
    let color = if enabled { Color32::WHITE } else { visuals.weak_text_color() };
    let mut job = LayoutJob::simple(label.to_owned(), FontId::proportional(12.0), color, size.x - 6.0);
    job.halign = Align::Center;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.center().x, rect.top() + 41.0), galley, color);
    resp
}

fn tab_button(ui: &mut Ui, current: &mut RibbonTab, tab: RibbonTab, accent: Color32, active_bg: Color32) {
    let active = *current == tab;
    let font = FontId::proportional(13.5);
    let visuals = ui.visuals().clone();
    let color = if active { visuals.strong_text_color() } else { visuals.text_color() };
    let galley = ui.painter().layout_no_wrap(tab.name().to_owned(), font, color);
    let size = vec2(galley.size().x + 32.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, active_bg);
        p.hline(rect.x_range(), rect.top() + 1.0, Stroke::new(2.0_f32, accent));
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, visuals.widgets.hovered.weak_bg_fill.gamma_multiply(0.6));
    }
    let pos = rect.center() - galley.size() / 2.0;
    p.galley(pos, galley, color);
    if resp.clicked() {
        *current = tab;
    }
}

/// Gruppe mit Inhalt oben und Beschriftung unten, danach eine Trennlinie.
fn group(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    let weak = ui.visuals().weak_text_color();
    let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let inner = ui.vertical(|ui| {
        let content = ui.horizontal_top(|ui| add(ui)).response.rect;
        ui.add_space((74.0 - content.height()).max(0.0));
        let (r, _) = ui.allocate_exact_size(vec2(content.width().max(40.0), 18.0), Sense::hover());
        ui.painter().text(r.center(), Align2::CENTER_CENTER, name, FontId::proportional(11.0), weak);
    });
    ui.add_space(8.0);
    let rect = inner.response.rect;
    let (r, _) = ui.allocate_exact_size(vec2(1.0, rect.height()), Sense::hover());
    ui.painter().vline(r.center().x, rect.top()..=rect.bottom() - 2.0, Stroke::new(1.0_f32, line));
    ui.add_space(8.0);
}

fn assistant(ui: &mut Ui, icon: ImageSource<'static>, label: &str) {
    if !crate::system::live::assistant_enabled() {
        return; // ausgeschaltet: nur unter Werkzeuge sichtbar
    }
    group(ui, tr!("Assistant"), |ui| {
        large(ui, icon, label, false, false).on_disabled_hover_text(tr(ASSISTANT_HINT));
    });
}

/// Große Schaltfläche: Symbol 30 px, Beschriftung darunter (bis zwei Zeilen).
fn large(ui: &mut Ui, icon: ImageSource<'static>, label: &str, enabled: bool, selected: bool) -> Response {
    let size = vec2(button_width(ui, label), 72.0);
    let (rect, resp) = allocate_button(ui, size, enabled);
    let visuals = ui.visuals().clone();
    let p = ui.painter();
    let radius = CornerRadius::same(4);
    if selected {
        p.rect_filled(rect, radius, ACCENT.gamma_multiply(0.28));
        p.rect_stroke(rect, radius, Stroke::new(1.0_f32, ACCENT), egui::StrokeKind::Inside);
    } else if enabled && resp.hovered() {
        p.rect_filled(rect, radius, visuals.widgets.hovered.weak_bg_fill);
    }
    let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + 22.0), Vec2::splat(30.0));
    let mut img = Image::new(icon).fit_to_exact_size(Vec2::splat(30.0));
    if !enabled {
        img = img.tint(Color32::from_white_alpha(110));
    }
    img.paint_at(ui, icon_rect);
    let color = if enabled { visuals.text_color() } else { visuals.weak_text_color() };
    let mut job = LayoutJob::simple(label.to_owned(), FontId::proportional(12.0), color, size.x - 6.0);
    job.halign = Align::Center;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.center().x, rect.top() + 41.0), galley, color);
    resp
}

/// Platz für eine große Schaltfläche. Deaktiviert wird in einem gesperrten Bereich reserviert,
/// damit die Antwort als deaktiviert gilt und `on_disabled_hover_text` greift.
fn allocate_button(ui: &mut Ui, size: Vec2, enabled: bool) -> (Rect, Response) {
    if enabled {
        ui.allocate_exact_size(size, Sense::click())
    } else {
        ui.add_enabled_ui(false, |ui| ui.allocate_exact_size(size, Sense::hover())).inner
    }
}

/// Breite einer großen Schaltfläche: mindestens 80 px, sonst so breit, dass kein Wort bricht.
fn button_width(ui: &Ui, label: &str) -> f32 {
    let font = FontId::proportional(12.0);
    let widest = label
        .split_whitespace()
        .map(|w| ui.painter().layout_no_wrap(w.to_owned(), font.clone(), Color32::WHITE).size().x)
        .fold(0.0, f32::max);
    (widest + 14.0).max(80.0)
}

/// Kleine Zeile: Symbol 16 px, Text, optional Tastenkürzel.
fn small(ui: &mut Ui, icon: ImageSource<'static>, label: &str, key: &str, enabled: bool) -> Response {
    let image = Image::new(icon).fit_to_exact_size(Vec2::splat(16.0));
    let mut button = Button::image_and_text(image, RichText::new(label).size(12.5)).frame_when_inactive(false);
    if !key.is_empty() {
        button = button.shortcut_text(RichText::new(key).size(11.5));
    }
    ui.add_enabled(enabled, button)
}

fn toggle_small(ui: &mut Ui, icon: ImageSource<'static>, label: &str, on: bool) -> bool {
    let image = Image::new(icon).fit_to_exact_size(Vec2::splat(16.0));
    ui.add(Button::image_and_text(image, RichText::new(label).size(12.5)).selected(on).frame_when_inactive(on))
        .clicked()
}
