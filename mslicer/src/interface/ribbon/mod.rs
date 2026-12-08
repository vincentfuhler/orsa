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
enum RibbonTab {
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

pub fn ui(app: &mut App, ctx: &Context) {
    let id = Id::new("mslicer_ai_ribbon_tab");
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
    let any = app.state.selected.has_models();

    group(ui, tr!("File"), |ui| {
        if large(ui, icon!("imp"), tr!("Import Model"), true, false).clicked() {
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
        large(ui, icon!("plate"), tr!("Drop to Plate"), any, false)
            .on_disabled_hover_text(tr!("Select one or more models first."))
            .clicked()
            .then(|| align_selected_to_bed(app));
        ui.vertical(|ui| {
            small(ui, icon!("arrange"), tr!("Quick Layout"), "", !app.project.models.is_empty())
                .clicked()
                .then(|| run(app, ctx, shortcuts::LAYOUT_SHORTCUT));
            small(ui, icon!("dup"), tr!("Duplicate"), "", single.is_some())
                .on_disabled_hover_text(tr(SELECT_ONE_HINT))
                .clicked()
                .then(|| duplicate(app, single.unwrap()));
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
            small(ui, icon!("rotate"), tr!("Rotation…"), "", true)
                .on_hover_text(tr!("Rotation, position and scale are in the Models panel."))
                .clicked()
                .then(|| app.panels.focus_tab(Tab::Models));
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
    group(ui, tr!("Automatic"), |ui| {
        large(ui, icon!("gen"), tr!("Generate Supports"), single.is_some(), false)
            .on_disabled_hover_text(tr(SELECT_ONE_HINT))
            .clicked()
            .then(|| generate_support(app, single.unwrap()));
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
            small(ui, icon!("raft"), tr!("Raft & Lift…"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::Supports));
        });
    });

    group(ui, tr!("Check"), |ui| {
        large(ui, icon!("check"), tr!("Check Islands"), false, false)
            .on_disabled_hover_text(tr(ASSISTANT_HINT));
    });

    assistant(ui, icon!("claude"), tr!("Review Supports"));
}

fn slice_tab(app: &mut App, ui: &mut Ui) {
    group(ui, tr!("Printer"), |ui| {
        large(ui, icon!("printer"), tr!("Printer Profile"), true, false)
            .clicked()
            .then(|| app.panels.focus_tab(Tab::SliceConfig));
        ui.vertical(|ui| {
            small(ui, icon!("resin"), tr!("Resin & Exposure…"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::SliceConfig));
            small(ui, icon!("aa"), tr!("Anti-Aliasing…"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::SliceConfig));
            small(ui, icon!("remap"), tr!("Exposure Curve…"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::SliceConfig));
        });
    });

    group(ui, tr!("Slice"), |ui| {
        let can = !app.is_slicing() && !app.project.models.is_empty();
        large(ui, icon!("slice"), tr!("Slice"), can, false)
            .clicked()
            .then(|| app.slice());
        large(ui, icon!("layers"), tr!("Layer Preview"), true, false)
            .clicked()
            .then(|| app.panels.focus_tab(Tab::Sliced));
    });

    assistant(ui, icon!("claude"), tr!("Review Profile"));
}

fn print_tab(app: &mut App, ui: &mut Ui) {
    group(ui, tr!("File"), |ui| {
        large(ui, icon!("goo"), tr!("Save Sliced File"), true, false)
            .on_hover_text(tr!("Export .goo, .ctb or .nanodlp from the sliced result."))
            .clicked()
            .then(|| app.panels.focus_tab(Tab::Sliced));
    });
    group(ui, tr!("Network Printer"), |ui| {
        large(ui, icon!("scan"), tr!("Find Printers"), true, false)
            .clicked()
            .then(|| app.panels.focus_tab(Tab::RemotePrint));
        large(ui, icon!("printerNet"), tr!("Upload & Print"), true, false)
            .clicked()
            .then(|| app.panels.focus_tab(Tab::RemotePrint));
        ui.vertical(|ui| {
            small(ui, icon!("pause"), tr!("Pause"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::RemotePrint));
            small(ui, icon!("play"), tr!("Resume"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::RemotePrint));
            small(ui, icon!("stop"), tr!("Stop"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::RemotePrint));
        });
    });
    group(ui, tr!("Notification"), |ui| {
        ui.vertical(|ui| {
            small(ui, icon!("note"), tr!("Notify When Done"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::RemotePrint));
            small(ui, icon!("hook"), tr!("Webhook"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::RemotePrint));
        });
    });
    assistant(ui, icon!("claude"), tr!("Release Check"));
}

fn tools_tab(app: &mut App, ui: &mut Ui) {
    group(ui, tr!("Calibrate"), |ui| {
        large(ui, icon!("test"), tr(tools::exposure_test::NAME), true, false)
            .on_hover_text(tr(tools::exposure_test::DESCRIPTION))
            .clicked()
            .then(|| open_tool(app, tools::exposure_test::NAME, tools::exposure_test::interface));
        ui.vertical(|ui| {
            small(ui, icon!("test"), tr(tools::internal_exposure_test::NAME), "", true)
                .on_hover_text(tr(tools::internal_exposure_test::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::internal_exposure_test::NAME, tools::internal_exposure_test::interface));
            small(ui, icon!("pattern"), tr(tools::test_pattern::NAME), "", true)
                .on_hover_text(tr(tools::test_pattern::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::test_pattern::NAME, tools::test_pattern::interface));
        });
    });
    group(ui, tr!("Compare"), |ui| {
        large(ui, icon!("diff"), tr(tools::sliced_diff::NAME), true, false)
            .on_hover_text(tr(tools::sliced_diff::DESCRIPTION))
            .clicked()
            .then(|| open_tool(app, tools::sliced_diff::NAME, tools::sliced_diff::interface));
    });
    group(ui, tr!("Create"), |ui| {
        large(ui, icon!("image"), tr(tools::image::NAME), true, false)
            .on_hover_text(tr(tools::image::DESCRIPTION))
            .clicked()
            .then(|| open_tool(app, tools::image::NAME, tools::image::interface));
        ui.vertical(|ui| {
            small(ui, icon!("image"), tr(tools::height_map::NAME), "", true)
                .on_hover_text(tr(tools::height_map::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::height_map::NAME, tools::height_map::interface));
            small(ui, icon!("pcb"), tr(tools::printed_circuit_board::NAME), "", true)
                .on_hover_text(tr(tools::printed_circuit_board::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::printed_circuit_board::NAME, tools::printed_circuit_board::interface));
            small(ui, icon!("cavity"), tr(tools::phonograph_record::NAME), "", true)
                .on_hover_text(tr(tools::phonograph_record::DESCRIPTION))
                .clicked()
                .then(|| open_tool(app, tools::phonograph_record::NAME, tools::phonograph_record::interface));
        });
    });
    group(ui, tr!("Layout"), |ui| {
        large(ui, icon!("arrange"), tr(tools::auto_layout::NAME), true, false)
            .on_hover_text(tr(tools::auto_layout::DESCRIPTION))
            .clicked()
            .then(|| open_tool(app, tools::auto_layout::NAME, tools::auto_layout::interface));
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
            let on = app.config.render.bounding_box.enabled;
            toggle_small(ui, icon!("fit"), tr!("Bounding Boxes"), on)
                .then(|| app.config.render.bounding_box.enabled = !on);
        });
    });
    group(ui, tr!("Window"), |ui| {
        ui.vertical(|ui| {
            small(ui, icon!("panels"), tr!("Reset Interface"), "", true)
                .clicked()
                .then(|| app.state.queue_reset_ui = true);
            let dark = app.config.ui.theme == egui::Theme::Dark;
            small(ui, icon!("theme"), if dark { tr!("Light Theme") } else { tr!("Dark Theme") }, "", true)
                .clicked()
                .then(|| app.config.ui.theme = if dark { egui::Theme::Light } else { egui::Theme::Dark });
            small(ui, icon!("lang"), tr!("Language…"), "", true)
                .clicked()
                .then(|| app.panels.focus_tab(Tab::Workspace));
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
    group(ui, tr!("Assistant"), |ui| {
        large(ui, icon, label, false, false).on_disabled_hover_text(tr(ASSISTANT_HINT));
    });
}

/// Große Schaltfläche: Symbol 30 px, Beschriftung darunter (bis zwei Zeilen).
fn large(ui: &mut Ui, icon: ImageSource<'static>, label: &str, enabled: bool, selected: bool) -> Response {
    let size = vec2(80.0, 72.0);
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
