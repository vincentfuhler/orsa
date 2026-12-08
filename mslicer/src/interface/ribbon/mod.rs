//! mslicer-ai: Werkzeugleiste mit Reitern entlang des Druckablaufs
//! (Modell → Ausrichten → Stützen → Slicen → Drucken, dazu Werkzeuge und Ansicht).
//!
//! Enthält nur Funktionen, die mslicer bereits kann. Assistent-Befehle (mslicer-ai / Claude)
//! sind sichtbar, aber deaktiviert, bis der Rückkanal zur KI existiert.

use egui::{
    Align, Align2, Button, Color32, ComboBox, Context, CornerRadius, FontId, Frame, Id, Image,
    ImageSource, Margin, Rect, Response, RichText, Sense, Stroke, TopBottomPanel, Ui, Vec2,
    load::Bytes, pos2, text::LayoutJob, vec2,
};
use slicer::geometry::bounds::Bounds3D;

use crate::{
    core::{App, history::Action, state::Tool},
    interface::{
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
    "Triggered by the assistant (Claude with mslicer-ai). Not yet available from this window.";
const SELECT_ONE_HINT: &str = "Select exactly one model first.";

const TAB_ID: &str = "mslicer_ai_ribbon_tab";

/// Aktiver Reiter (für die Seitenleiste „Eigenschaften“).
pub fn active_tab(ctx: &Context) -> RibbonTab {
    ctx.data_mut(|d| *d.get_temp_mut_or_default(Id::new(TAB_ID)))
}

pub fn ui(app: &mut App, ctx: &Context) {
    crate::interface::panels::slice_config::sync_platform(app);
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
    let single = single_model(app);

    group(ui, tr!("File"), |ui| {
        if large(ui, icon!("imp"), tr!("Import Model"), true, false).clicked() {
            run(app, ctx, shortcuts::IMPORT_MODEL_SHORTCUT);
        }
        ui.vertical(|ui| {
            small(ui, icon!("stl"), tr!("Export Mesh"), "", single.is_some())
                .on_disabled_hover_text(tr(SELECT_ONE_HINT))
                .clicked()
                .then(|| export_mesh(app, single.unwrap()));
        });
    });

    group(ui, tr!("Selection"), |ui| {
        ui.vertical(|ui| {
            small(ui, icon!("iso"), tr!("Select Models"), "", !app.project.models.is_empty())
                .clicked()
                .then(|| run(app, ctx, shortcuts::SELECT_ALL_SHORTCUT));
            small(ui, icon!("reset"), tr!("Deselect"), "", app.state.selected.has_any())
                .clicked()
                .then(|| run(app, ctx, shortcuts::SELECT_NONE_SHORTCUT));
        });
    });

    group(ui, tr!("Mesh"), |ui| {
        let r = large(ui, icon!("repair"), tr!("Repair"), single.is_some(), false);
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

    group(ui, tr!("Arrange"), |ui| {
        large(ui, icon!("arrange"), tr!("Quick Layout"), !app.project.models.is_empty(), false)
            .clicked()
            .then(|| run(app, ctx, shortcuts::LAYOUT_SHORTCUT));
        ui.vertical(|ui| {
            small(ui, icon!("dup"), tr!("Duplicate"), "", single.is_some())
                .on_disabled_hover_text(tr(SELECT_ONE_HINT))
                .clicked()
                .then(|| duplicate(app, single.unwrap()));
            small(ui, icon!("split"), tr!("Collect Instances"), "", app.project.models.len() > 1)
                .clicked()
                .then(|| collect_instances(app));
        });
    });

    assistant(ui, icon!("claude"), tr!("Assess Mesh"));
}

fn orient_tab(app: &mut App, ui: &mut Ui) {
    let any = app.state.selected.has_models();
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

    group(ui, tr!("Analysis"), |ui| {
        let on = app.config.render.overhangs.0;
        large(ui, icon!("overhang"), tr!("Show Overhangs"), true, on)
            .clicked()
            .then(|| app.config.render.overhangs.0 = !on);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Max. angle")).size(12.0).weak());
                ui.add(egui::DragValue::new(&mut app.config.render.overhangs.1).range(0.0..=90.0).suffix("°"));
            });
            small(ui, icon!("island"), tr!("Detect Islands"), "", true)
                .on_hover_text(tr!("Island detection runs on the sliced result."))
                .clicked()
                .then(|| app.panels.focus_tab(Tab::Sliced));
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
    });

    group(ui, tr!("Manual"), |ui| {
        let active = app.state.tool == Tool::Support;
        large(ui, icon!("place"), tr!("Place Supports"), true, active)
            .clicked()
            .then(|| app.state.tool = if active { Tool::Select } else { Tool::Support });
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
            ui.horizontal(|ui| {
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
            });
        });
    });

    group(ui, tr!("Check"), |ui| {
        large(ui, icon!("check"), tr!("Check Islands"), false, false)
            .on_disabled_hover_text(tr(ASSISTANT_HINT));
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
            if ui
                .add(Button::new(RichText::new(tr!("Edit Printer Presets")).size(12.5)).min_size(vec2(0.0, 22.0)))
                .clicked()
            {
                Popup::new(tr!("Edit Printer Presets"), slice_config::edit_presets)
                    .close_button(true)
                    .open(&mut app.popup);
            }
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
    use common::slice::{SliceMode, format::{Format, RasterFormat, VectorFormat}};

    // Slice-Ergebnis für den Export einsammeln (falls vorhanden)
    let export = app.slice_operation.as_ref().and_then(|op| {
        let guard = op.result();
        guard.as_ref().map(|r| {
            (r.config.clone(), op.preview(), r.slice_data(), r.variable_layer_thickness.is_some())
        })
    });

    group(ui, tr!("File"), |ui| {
        let resp = large(ui, icon!("goo"), tr!("Save Sliced File"), export.is_some(), false)
            .on_disabled_hover_text(tr!("Slice first."));
        if let Some((config, preview, data, variable)) = export {
            egui::Popup::menu(&resp).show(|ui| {
                ui.set_width(170.0);
                match config.mode {
                    SliceMode::Raster => {
                        for format in RasterFormat::ALL {
                            let disabled = variable && matches!(format, RasterFormat::NanoDLP);
                            if ui.add_enabled(!disabled, Button::new(format.name())).clicked() {
                                app.tasks.add(save_file(config.clone(), preview.clone(), Format::Raster(format), data.clone()));
                            }
                        }
                    }
                    SliceMode::Vector => {
                        if ui.button(Format::Vector(VectorFormat::Svg).name()).clicked() {
                            app.tasks.add(save_file(config.clone(), preview.clone(), Format::Vector(VectorFormat::Svg), data.clone()));
                        }
                    }
                }
            });
        }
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
            let on = app.config.render.bounding_box.enabled;
            toggle_small(ui, icon!("fit"), tr!("Bounding Boxes"), on)
                .then(|| app.config.render.bounding_box.enabled = !on);
        });
    });
    group(ui, tr!("Window"), |ui| {
        ui.vertical(|ui| {
            let resp = small(ui, icon!("panels"), tr!("Panels"), egui_phosphor::regular::CARET_DOWN, true);
            egui::Popup::menu(&resp).show(|ui| {
                for tab in [Tab::Models, Tab::Sliced, Tab::Logs] {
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
    });
}

// ---------------------------------------------------------------- Aktionen

fn tr(s: &'static str) -> &'static str {
    crate::i18n::tr(s)
}

fn run(app: &mut App, ctx: &Context, s: Shortcut) {
    (s.callback)(app, ctx);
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

fn duplicate(app: &mut App, index: usize) {
    let model = app.project.models[index].clone();
    app.history.track(Action::ModelAdded { id: model.id });
    app.project.models.push(model);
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

fn open_tool(app: &mut App, name: &'static str, interface: fn(&mut PopupApp, &mut Ui) -> bool) {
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
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let fill = if !enabled {
        ACCENT.gamma_multiply(0.25)
    } else if resp.hovered() {
        ACCENT.gamma_multiply(1.15)
    } else {
        ACCENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
    let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + 22.0), Vec2::splat(30.0));
    Image::new(icon).fit_to_exact_size(Vec2::splat(30.0)).paint_at(ui, icon_rect);
    let color = if enabled { Color32::WHITE } else { Color32::from_white_alpha(140) };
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
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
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
