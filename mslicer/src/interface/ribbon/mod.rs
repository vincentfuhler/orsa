//! mslicer-ai: Werkzeugleiste mit Reitern entlang des Druckablaufs
//! (Modell → Ausrichten → Stützen → Slicen → Drucken, dazu Werkzeuge und Ansicht).
//!
//! Enthält nur Funktionen, die mslicer bereits kann. Assistent-Befehle (mslicer-ai / Claude)
//! stehen je Reiter in der Gruppe „Assistent“: Ein Klick kopiert einen Beispielsatz für den Chat.
//! Die Reiter des Ablaufs tragen ein Zustandszeichen (erledigt / offen / Problem).

use egui::{
    Align, Align2, Button, Color32, ComboBox, Context, CornerRadius, FontId, Frame, Id, Image,
    ImageSource, Layout, Margin, Rect, Response, RichText, Sense, Stroke, Theme, TopBottomPanel, Ui, UiBuilder, Vec2,
    Widget, load::Bytes, pos2, text::LayoutJob, vec2,
};
use slicer::geometry::bounds::Bounds3D;

use crate::{
    core::{App, state::Tool},
    interface::{
        flyouts::{self, Flyout},
        keybinds::Keybind,
        panels::supports::generate_support,
        popup::{Popup, PopupApp},
        shortcuts::{self, Shortcut},
        theme::ACCENT,
        tools,
    },
    task::{FileDialog, FlipWinding, MeshRepair, MeshSave, SplitBodies},
    interface::{elements::top_bar::collect_instances, panels::sliced::save_file},
};

/// Menüband-Symbol; die Bildquelle wird erst beim Zeichnen passend zum Theme gewählt
/// (`Icon::source`), deshalb nehmen die Helfer `Icon` statt `ImageSource`.
macro_rules! icon {
    ($name:literal) => {
        Icon {
            uri: concat!("bytes://ribbon/", $name, ".svg"),
            light_uri: concat!("bytes://ribbon/light/", $name, ".svg"),
            svg: include_bytes!(concat!("icons/", $name, ".svg")),
        }
    };
}

/// Ein SVG aus `icons/`. Die Dateien sind für dunklen Grund gezeichnet; im hellen Modus wird
/// beim ersten Gebrauch eine umgefärbte Variante erzeugt und unter eigener URI gecacht.
#[derive(Clone, Copy)]
pub struct Icon {
    uri: &'static str,
    light_uri: &'static str,
    svg: &'static [u8],
}

impl Icon {
    pub fn source(self, theme: Theme) -> ImageSource<'static> {
        match theme {
            Theme::Dark => ImageSource::Bytes { uri: self.uri.into(), bytes: Bytes::Static(self.svg) },
            Theme::Light => ImageSource::Bytes { uri: self.light_uri.into(), bytes: Bytes::Static(light_svg(self)) },
        }
    }

    /// Bildquelle passend zum Theme von `ui`.
    pub fn for_ui(self, ui: &Ui) -> ImageSource<'static> {
        self.source(if ui.visuals().dark_mode { Theme::Dark } else { Theme::Light })
    }
}

/// Helle Grautöne (Linien, Flächen für dunklen Grund) → dunkle für hellen Grund. Die dunkle
/// Plattform-Fläche wird dafür hell, damit sie sich wie im dunklen Modus vom Umriss abhebt.
/// Akzentfarben (Blau, Gelb, Rot, Grün, Orange) bleiben unverändert.
const LIGHT_RECOLOR: [(&str, &str); 6] = [
    ("e8ecf2", "2a3138"),
    ("dfe6ef", "2a3138"),
    ("d0d0d0", "2a3138"),
    ("9aa4b2", "4a525e"),
    ("8b95a3", "4a525e"),
    ("4a525e", "c3cad4"),
];

/// Ersetzt `#rrggbb` gemäß `LIGHT_RECOLOR` in einem Durchgang (keine Ketten-Ersetzung).
fn recolor_light(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(i) = rest.find('#') {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let hex = rest.get(..6).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        let mapped = hex.and_then(|h| LIGHT_RECOLOR.iter().find(|(from, _)| from.eq_ignore_ascii_case(h)));
        if let Some((_, to)) = mapped {
            out.push_str(to);
            rest = &rest[6..];
        }
    }
    out.push_str(rest);
    out
}

fn light_svg(icon: Icon) -> &'static [u8] {
    use std::{collections::HashMap, sync::{Mutex, OnceLock}};
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static [u8]>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(icon.light_uri).or_insert_with(|| {
        let svg = String::from_utf8_lossy(icon.svg);
        Box::leak(recolor_light(&svg).into_bytes().into_boxed_slice())
    })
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

fn flyout_button(ui: &mut Ui, icon: Icon, label: &str, flyout: Flyout) {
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
    let facts = StepFacts::collect(app);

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
                    tab_button(ui, &mut tab, t, ACCENT, body_bg, Some(facts.state(t)));
                }
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
                ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0_f32, line));
                ui.add_space(8.0);
                for t in RibbonTab::AUX {
                    tab_button(ui, &mut tab, t, visuals.weak_text_color(), body_bg, None);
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
    // ORSA: Kürzel aus der Konfiguration (änderbar unter Einstellungen › Tastenkürzel)
    let key = |app: &App, k: Keybind| app.config.keybinds.text(ctx, k);

    group(ui, tr!("File"), |ui| {
        if large(ui, icon!("imp"), tr!("Import Model"), true, false).on_hover_text(crate::interface::keybinds::command_label("I")).clicked() {
            run(app, ctx, shortcuts::IMPORT_MODEL_SHORTCUT);
        }
        ui.vertical(|ui| {
            small(ui, icon!("open"), tr!("Open Project"), &crate::interface::keybinds::command_label("O"), true)
                .clicked()
                .then(|| run(app, ctx, shortcuts::LOAD_PROJECT_SHORTCUT));
            small(ui, icon!("save"), tr!("Save Project"), &crate::interface::keybinds::command_label("S"), true)
                .clicked()
                .then(|| run(app, ctx, shortcuts::SAVE_PROJECT_SHORTCUT));
            let holes = single.map_or(0, |i| app.project.models[i].holes.count());
            let resp = small(ui, icon!("stl"), tr!("Export Mesh"), "", single.is_some()).on_disabled_hover_text(tr(SELECT_ONE_HINT));
            let resp = match holes {
                0 => resp,
                n => resp.on_hover_text(format!("{} ({})", tr!("Saves the drilled mesh as STL"), export_note(n))),
            };
            resp.clicked().then(|| export_mesh(app, single.unwrap()));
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
            small(ui, icon!("split"), tr!("Split Bodies"), &key(app, Keybind::Split), single.is_some())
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
            .on_hover_text(key(app, Keybind::Align))
            .on_disabled_hover_text(tr!("Select a model first."))
            .clicked()
            .then(|| align_selected_to_bed(app));
        ui.vertical(|ui| {
            small(ui, icon!("arrange"), tr!("Quick Layout"), "", !app.project.models.is_empty())
                .clicked()
                .then(|| run(app, ctx, shortcuts::LAYOUT_SHORTCUT));
            small(ui, icon!("dup"), tr!("Duplicate"), &key(app, Keybind::Duplicate), any)
                .on_disabled_hover_text(tr!("Select a model first."))
                .clicked()
                .then(|| duplicate_selected(app));
            small(ui, icon!("split"), tr!("Collect Instances"), "", app.project.models.len() > 1)
                .clicked()
                .then(|| collect_instances(app));
        });
    });

    assistant(app, ui, RibbonTab::Model);
}

/// Graue Platzhalter-Felder, solange kein einzelnes Modell gewählt ist.
fn placeholder_vec3(ui: &mut Ui) {
    let mut v = [0.0_f32; 3];
    ui.add_enabled_ui(false, |ui| {
        crate::interface::components::dragger::vec3(ui, &mut v, |x| x);
    });
}

fn orient_tab(app: &mut App, ui: &mut Ui) {
    use crate::interface::{cards, panels::{models::model, sliced}};
    let any = app.state.selected.has_models();
    let single = single_model(app);
    group(ui, tr!("Orient"), |ui| {
        let active = app.state.tool == Tool::Orient;
        let key = app.config.keybinds.text(ui.ctx(), Keybind::Orient);
        large(ui, icon!("face"), tr!("Face to Plate"), true, active)
            .on_hover_text(format!("{} ({key})", tr!("Click a face of the model to place it on the build plate.")))
            .clicked()
            .then(|| app.state.tool = if active { Tool::Select } else { Tool::Orient });
        ui.vertical(|ui| {
            let key = app.config.keybinds.text(ui.ctx(), Keybind::Align);
            small(ui, icon!("plate"), tr!("Drop to Plate"), &key, any)
                .clicked()
                .then(|| align_selected_to_bed(app));
        });
    });

    group(ui, tr!("Rotation"), |ui| {
        // mslicer-ai: Drehung des Assistenten. Am eigenen (verknüpften) Modell ist sie die Drehung des
        // Modells selbst – das Feld zeigt sie, mit Herkunft. Nur bei einer Kopie des Assistenten
        // (Drehung ins Netz eingerechnet) dreht das Feld zusätzlich.
        let info = single.and_then(|i| cards::assistant_model(app, i));
        let from_assistant = info.as_ref().is_some_and(|x| x.linked && x.rotation_deg.is_some());
        let assisted = info.filter(|x| !x.linked).and_then(|x| x.rotation_deg);
        ui.vertical(|ui| {
            let label = if assisted.is_some() { tr!("Additional X / Y / Z") } else { tr!("X / Y / Z in degrees") };
            ui.label(RichText::new(label).size(12.0).weak());
            ui.add_enabled_ui(single.is_some(), |ui| match single {
                Some(i) => model::rotation_field(app, ui, i),
                None => placeholder_vec3(ui),
            })
            .response
            .on_disabled_hover_text(tr(SELECT_ONE_HINT));
            if let Some(r) = assisted {
                let text = format!("{} {} ({})", tr!("Assistant:"), cards::deg3(r), tr!("applied"));
                ui.label(RichText::new(text).size(11.0).weak());
            } else if from_assistant {
                ui.label(RichText::new(tr!("from the assistant")).size(11.0).weak());
            }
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
                // mslicer-ai: Ergebnis in der Schichtansicht (Reiter Slicen)
                sliced::detect_islands(app);
                app.panels.show_layers();
            });
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                overhang_toggle(app, ui);
                ui.add(crate::interface::components::drag_value(&mut app.config.render.overhangs.1).range(0.0..=90.0).suffix("°"))
                    .on_hover_text(tr!("Max. angle"));
            });
        });
    });

    assistant(app, ui, RibbonTab::Orient);
    holes_group(app, ui);
}

/// ORSA: Gruppe „Löcher“ rechts neben dem Assistenten (Bedienkonzept L1, L3): „Loch setzen“
/// (Werkzeugmodus), „Löcher vorschlagen“ (ORSA schlägt vor, ohne Chat, und zeigt die
/// Vorschau-Karte), Ø-Feld (neue Löcher bzw. das ausgewählte) und „Alle entfernen“.
fn holes_group(app: &mut App, ui: &mut Ui) {
    use crate::core::project::holes::manual;
    let target = crate::interface::cards::focus_model(app);
    // Ø-Feld zeigt das ausgewählte Loch (L3)
    let sel = app.state.hole_selection;
    let sel_d = sel.and_then(|s| {
        let m = app.project.models.iter().find(|m| m.id == s.model)?;
        Some(manual::world_diameter(m, s.hole(m)?))
    });
    app.state.hole_diameter.bind(sel.filter(|_| sel_d.is_some()), sel_d);
    let state = match target {
        Some(i) if app.project.models[i].is_tool_part() => HolesState { tool_part: true, ..Default::default() },
        Some(i) => {
            let h = &app.project.models[i].holes;
            HolesState {
                model: true,
                busy: h.busy.is_some(),
                preview: h.preview.is_some(),
                placement: app.live.as_ref().and_then(|l| l.preview()).is_some(),
                holes: h.count(),
                tool: app.state.tool == Tool::Hole,
                selected: app.state.hole_diameter.bound().and_then(|b| {
                    let m = app.project.models.iter().find(|m| m.id == b.model)?;
                    let ids: Vec<u32> = match b.preview {
                        true => m.holes.preview.as_ref()?.holes.iter().map(|h| h.id).collect(),
                        false => m.holes.list().iter().map(|h| h.id).collect(),
                    };
                    Some(ids.iter().position(|&id| id == b.id)? + 1)
                }),
                tool_part: false,
            }
        }
        None => HolesState::default(),
    };
    let mut diameter = app.state.hole_diameter;
    let mut clicks = HolesClicks::default();
    group(ui, tr!("Holes"), |ui| clicks = holes_controls(ui, state, &mut diameter));
    app.state.hole_diameter = diameter;
    if clicks.tool {
        app.state.tool = if state.tool { Tool::Select } else { Tool::Hole };
    }
    let Some(i) = target.filter(|_| !state.tool_part) else { return };
    if clicks.suggest {
        crate::interface::holes::suggest(app, i, None);
    }
    if clicks.remove_all {
        crate::interface::holes::remove_all(app, i);
    }
    if !clicks.editing {
        crate::interface::holes::apply_diameter(app, i);
    }
}

/// Was die Gruppe „Löcher“ vom gewählten Modell wissen muss (ohne App, für die Tests).
#[derive(Clone, Copy, Debug, Default)]
struct HolesState {
    /// es gibt ein Modell
    model: bool,
    /// Loch-Aufgabe läuft (Vorschläge oder Bohren)
    busy: bool,
    /// Loch-Vorschau offen
    preview: bool,
    /// Lage-Vorschau offen
    placement: bool,
    /// gebohrte Löcher
    holes: usize,
    /// Modus „Loch setzen“ an
    tool: bool,
    /// Nummer des ausgewählten Lochs (Ø-Feld wirkt darauf, F: „Ø Loch 1“)
    selected: Option<usize>,
    /// ORSA (T3): das Modell ist ein Werkzeugteil (dann `model == false`, alles gesperrt)
    tool_part: bool,
}

/// Ausgelöste Aktionen der Gruppe „Löcher“.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HolesClicks {
    /// „Loch setzen“ an/aus
    tool: bool,
    suggest: bool,
    remove_all: bool,
    /// Ø-Feld wird gerade gezogen bzw. bearbeitet (Vorschau erst danach anpassen)
    editing: bool,
}

/// Inhalt der Gruppe „Löcher“: drei Zeilen. Knöpfe mit fester Id und Klick erst nach
/// [`chat::ARM_DELAY`] (P1), Namen für Bedienungshilfen ohne Symbol; jeder mit Tooltip, ohne
/// Modell alles gesperrt.
fn holes_controls(ui: &mut Ui, s: HolesState, diameter: &mut crate::interface::holes::HoleDiameter) -> HolesClicks {
    use crate::interface::chat;
    use egui::{WidgetInfo, WidgetType};
    let mut clicks = HolesClicks::default();
    // ORSA (T3): Werkzeugteil gewählt – alles gesperrt, mit eigenem Hinweis
    let no_model = if s.tool_part { tr!("Tool parts get no holes – they are printed without supports.") } else { tr!("Load a model first.") };
    let blocked = |resp: Response| -> Response {
        if !s.model {
            resp.on_disabled_hover_text(no_model)
        } else if s.busy {
            resp.on_disabled_hover_text(tr!("Wait until the hole calculation has finished"))
        } else if s.preview {
            resp.on_disabled_hover_text(tr!("Apply or discard the hole preview first"))
        } else if s.placement {
            resp.on_disabled_hover_text(tr!("Apply or discard the placement first"))
        } else {
            resp
        }
    };
    chat::keyed(ui, "orsa_ribbon_holes", |ui| {
        // Werkzeugmodus wie „Stützen setzen“; mehrere Klicks sammeln sich in der Vorschau
        let can_place = s.model && !s.placement;
        let label = tr!("Place Hole");
        let resp = large(ui, icon!("drillplace"), label, can_place, s.tool);
        resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, can_place, s.tool, label));
        let resp = if !s.model {
            resp.on_disabled_hover_text(no_model)
        } else {
            resp.on_disabled_hover_text(tr!("Apply or discard the placement first"))
        };
        let resp = resp.on_hover_text(crate::interface::glyphs::symbols(tr!(
            "Click the model to place a hole with the current Ø along the surface normal (⌘4). Drag a hole to move it, ⌘{backspace} deletes the selected one; Esc ends."
        )));
        clicks.tool = chat::armed_click(ui, &resp, "Place hole (ribbon)").is_some();
        ui.vertical(|ui| {
            let free = s.model && !s.busy && !s.preview && !s.placement;

            let label = tr!("Suggest Holes");
            // Aktion (Bohrer mit Funken), kein Kreis – nichts in der Gruppe soll wie ein Auswahlknopf aussehen
            let resp = small(ui, icon!("drill"), label, "", free);
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, free, label));
            let resp = blocked(resp).on_hover_text(tr!(
                "Suggests drain and vent holes for suction cups, resin traps and cavities as a preview – nothing is drilled yet."
            ));
            clicks.suggest = chat::armed_click(ui, &resp, "Suggest holes (ribbon)").is_some();

            ui.horizontal(|ui| {
                // ohne Symbol (ein Kreis sähe wie ein Auswahlknopf aus); „Ø“ steht in der Spalte der
                // Beschriftungen darüber
                ui.add_space(ui.spacing().button_padding.x + 16.0 + ui.spacing().icon_spacing);
                let name = tr!("Hole diameter");
                // F: mit Auswahl sichtbar „Ø Loch 1“ (der Zylinder-Cursor zeigt den Ø neuer Löcher)
                let text = match s.selected {
                    Some(n) => tr!("Ø hole {n}").replace("{n}", &n.to_string()),
                    None => "Ø".to_owned(),
                };
                ui.add_enabled(s.model, egui::Label::new(RichText::new(text).size(12.5)))
                    .on_hover_text(name)
                    .on_disabled_hover_text(no_model);
                let range = crate::core::project::holes::RIBBON_DIAMETER;
                let mut value = diameter.shown();
                let field = crate::interface::components::drag_value(&mut value)
                    .range(*range.start()..=*range.end())
                    .speed(0.05)
                    .fixed_decimals(1)
                    .suffix(" mm")
                    // erst beim Bestätigen übernehmen (sonst rechnet „2“ von „2,5“ schon eine Vorschau)
                    .update_while_editing(false);
                let resp = ui.add_enabled(s.model, field);
                clicks.editing = resp.dragged() || resp.has_focus();
                resp.widget_info(|| {
                    let mut info = WidgetInfo::drag_value(s.model, value as f64);
                    info.label = Some(name.to_owned());
                    info
                });
                let tip = match s.selected {
                    Some(_) => tr!("Diameter of the selected hole (1.5–8 mm)."),
                    None => tr!("Diameter of new holes (1.5–8 mm). Changes an open hole preview."),
                };
                resp.on_hover_text(tip).on_disabled_hover_text(no_model);
                diameter.set(value);
            });

            let can_remove = free && s.holes > 0;
            let label = tr!("Remove All");
            let resp = small(ui, icon!("del"), label, "", can_remove);
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, can_remove, label));
            let resp = if s.model && s.holes == 0 {
                resp.on_disabled_hover_text(tr!("The model has no holes"))
            } else {
                blocked(resp)
            };
            let resp = resp.on_hover_text(tr!("Removes all drilled holes – the model is the original again (undo with ⌘Z)"));
            clicks.remove_all = chat::armed_click(ui, &resp, "Remove all holes (ribbon)").is_some();
        });
    });
    clicks
}

fn supports_tab(app: &mut App, ui: &mut Ui) {
    let single = single_model(app);
    // ORSA: Stützen kommen von der Engine – dieselbe wie bei Claude (Konzept Stützen v2, A5)
    let changed = single.is_some_and(|i| crate::interface::panels::supports::settings_changed(&app.project, i));

    // ORSA (T3): Werkzeugteile (Griff, Kalibrier-Testkörper) bekommen keine Stützen
    let tool_part = single.is_some_and(|i| app.project.models[i].is_tool_part());
    group(ui, tr!("Automatic"), |ui| {
        let resp = large(ui, icon!("gen"), tr!("Generate Supports"), single.is_some() && !tool_part, changed && !tool_part);
        let resp = if tool_part {
            resp.on_disabled_hover_text(tr!("Tool part – printed without supports"))
        } else {
            resp.on_disabled_hover_text(tr(SELECT_ONE_HINT))
        };
        let assisted = single.is_some_and(|i| app.project.models[i].supports.from_assistant());
        let resp = if changed {
            resp.on_hover_text(tr!("Settings changed – generate again to apply them."))
        } else if assisted {
            resp.on_hover_text(tr!("The assistant adjusted these supports. Generating again discards that."))
        } else {
            resp
        };
        if resp.clicked() {
            generate_support(app, single.unwrap());
        }
    });

    group(ui, tr!("Manual"), |ui| {
        let active = app.state.tool == Tool::Support;
        let key = app.config.keybinds.text(ui.ctx(), Keybind::Support);
        large(ui, icon!("place"), tr!("Place Supports"), true, active)
            .on_hover_text(key)
            .clicked()
            .then(|| app.state.tool = if active { Tool::Select } else { Tool::Support });
        let any = app.state.selected_supports.count() > 0;
        ui.vertical(|ui| {
            small(ui, icon!("del"), tr!("Delete Selected"), "", any)
                .on_disabled_hover_text(tr!("Select supports in the 3D view first."))
                .clicked()
                .then(|| crate::interface::panels::supports::delete_selected(app));
            small(ui, icon!("mark"), tr!("Deselect"), "", any)
                .clicked()
                .then(|| app.state.selected_supports.clear());
            // „Überhänge“ und „Risiken“ in einer Zeile: drei Zeilen wie in den anderen Gruppen
            ui.horizontal(|ui| {
                overhang_toggle(app, ui);
                risks_toggle(app, ui);
            });
        });
    });

    group(ui, tr!("Preset"), |ui| {
        use crate::interface::panels::supports::preset_name;
        ui.vertical(|ui| {
            let config = &mut app.project.support_config;
            let custom = config.customized();
            // Segment Fein / Normal / Schwer; „Normal*“ = Werte angepasst. Ein Wechsel erzeugt
            // nichts neu – „Stützen generieren“ wird hervorgehoben.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for preset in supportgen::Preset::ALL {
                    let on = config.preset == preset;
                    let mut label = preset_name(preset).to_owned();
                    if on && custom {
                        label.push('*');
                    }
                    let hover = if on && custom { tr!("Values changed from the preset.") } else { tr!("Choose how strong the supports are. Generate again to apply.") };
                    if ui.add(Button::new(RichText::new(label).size(12.5)).selected(on)).on_hover_text(hover).clicked() {
                        config.select(preset);
                    }
                }
            });
            egui::Grid::new("ribbon_support_preset_grid").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
                let p = &mut config.params;
                ui.label(RichText::new(tr!("Tip Ø")).size(12.0).weak());
                crate::interface::components::drag_value(&mut p.tip_diameter_mm)
                    .speed(0.01)
                    .range(0.1..=2.0)
                    .fixed_decimals(2)
                    .suffix(" mm")
                    .ui(ui)
                    .on_hover_text(tr!("Thickness where the support touches the model. Larger holds better but leaves bigger marks. (tip diameter)"));
                ui.end_row();

                ui.label(RichText::new(tr!("Spacing")).size(12.0).weak());
                crate::interface::components::drag_value(&mut p.spacing_mm)
                    .speed(0.05)
                    .range(0.5..=20.0)
                    .suffix(" mm")
                    .ui(ui)
                    .on_hover_text(tr!("Distance between supports under downward faces. Smaller = more supports, firmer hold. (grid spacing)"));
                ui.end_row();
            });
        });
        ui.vertical(|ui| {
            flyout_button(ui, icon!("fix"), tr!("Advanced…"), Flyout::SupportAdvanced);
        });
    });

    group(ui, tr!("Foundation"), |ui| {
        egui::Grid::new("ribbon_support_base").num_columns(2).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
            let p = &mut app.project.support_config.params;
            ui.label(RichText::new(tr!("Raft")).size(12.0).weak());
            crate::interface::components::drag_value(&mut p.raft_thickness_mm)
                .suffix(" mm")
                .speed(0.05)
                .range(0.0..=10.0)
                .ui(ui)
                .on_hover_text(tr!("Thickness of the base plate under the supports. (raft thickness)"));
            ui.end_row();
            ui.label(RichText::new(tr!("Lift off Plate")).size(12.0).weak());
            crate::interface::components::drag_value(&mut p.lift_mm)
                .suffix(" mm")
                .speed(0.1)
                .range(0.0..=50.0)
                .ui(ui)
                .on_hover_text(tr!("Gap between raft and the lowest point of the model. (lift)"));
            ui.end_row();
        });
    });

    assistant(app, ui, RibbonTab::Supports);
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

    group(ui, tr!("Exposure"), |ui| {
        // ORSA: bei einem Profil der Elegoo-Tabelle steht deren Spanne neben dem Wert
        let ranges = [resin::official_range(app, false), resin::official_range(app, true)];
        let range_label = |ui: &mut Ui, range: &Option<String>| {
            if let Some(range) = range {
                ui.label(RichText::new(range).size(12.0).weak()).on_hover_text(tr!("Range from the Elegoo table"));
            }
        };
        egui::Grid::new("ribbon_exposure").num_columns(3).spacing(vec2(8.0, 3.0)).show(ui, |ui| {
            ui.label(RichText::new(tr!("Layer")).size(12.0).weak());
            slice_config::exposure_time_field(app, ui, false);
            range_label(ui, &ranges[0]);
            ui.end_row();
            ui.label(RichText::new(tr!("Bottom")).size(12.0).weak());
            slice_config::exposure_time_field(app, ui, true);
            range_label(ui, &ranges[1]);
            ui.end_row();
            ui.label(RichText::new(tr!("Layer Height")).size(12.0).weak());
            slice_config::layer_height_field(app, ui);
            ui.end_row();
        });
    });

    group(ui, tr!("Slice"), |ui| {
        let can = !app.is_slicing() && !app.project.models.is_empty();
        primary(ui, icon!("slice"), tr!("Slice"), can)
            .on_hover_text(crate::interface::keybinds::command_label("R"))
            .on_disabled_hover_text(tr!("Add a model first."))
            .clicked()
            .then(|| app.slice());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.horizontal(|ui| {
                ui.add(Image::new(icon!("aa").for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0)));
                ui.label(RichText::new(tr!("Anti Aliasing")).size(12.5));
                slice_config::anti_alias_field(app, ui);
            });
            variable_layer_height_toggle(app, ui);
            flyout_button(ui, icon!("fix"), tr!("Advanced…"), Flyout::SliceAdvanced);
        });
    });

    assistant(app, ui, RibbonTab::Slice);
}

/// Schalter „Variable Schichthöhe“ (mit Verlauf, wie in `slice_config::post_toggles`).
fn variable_layer_height_toggle(app: &mut App, ui: &mut Ui) {
    use crate::core::history::SliceConfigAction;
    let post = &mut app.project.post_processing;
    let old = post.variable_layer_height.clone();
    let clicked = toggle_small(ui, icon!("layers"), tr!("Variable Layer Height"), old.enabled);
    if clicked {
        post.variable_layer_height.enabled = !old.enabled;
        app.history.track(SliceConfigAction::VariableLayerHeight(old).into());
    }
}

fn print_tab(app: &mut App, ui: &mut Ui) {
    use crate::{core::state::RemotePrintConnectStatus, interface::panels::{remote_print, sliced}};
    use ::remote_print::client::{PrintState, TransferState};
    use common::slice::{SliceMode, format::{Format, RasterFormat, VectorFormat}};
    use crate::core::config::printers::goo_target;

    // Slice-Ergebnis für den Export einsammeln (falls vorhanden)
    let export = app.slice_operation.as_ref().and_then(|op| {
        let guard = op.result();
        guard.as_ref().map(|r| {
            (r.config.clone(), op.preview(), r.slice_data(), r.variable_layer_thickness.is_some())
        })
    });
    let raster = export.as_ref().is_some_and(|e| e.0.mode == SliceMode::Raster);

    group(ui, tr!("File"), |ui| {
        // ORSA: Format des gewählten Druckers (unbekannt: .goo wie bisher)
        let printer_format = crate::interface::printer_select::output_format(app);
        let (label, format) = match export.as_ref().map(|e| e.0.mode) {
            Some(SliceMode::Vector) => (tr!("Save as .svg").to_owned(), Format::Vector(VectorFormat::Svg)),
            _ => (
                tr!("Save as {format}").replace("{format}", &crate::core::config::printers::format_label(printer_format)),
                Format::Raster(printer_format),
            ),
        };
        let save = primary(ui, icon!("goo"), &label, export.is_some())
            .on_hover_text(tr!("File format of the chosen printer. Other formats under “Other Formats”."))
            .on_disabled_hover_text(tr!("Slice first."));
        if save.clicked()
            && let Some((config, preview, data, _)) = export.clone()
        {
            app.tasks.add(save_file(config, preview, format, data, goo_target(app.state.selected_printer)));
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
                            let goo = goo_target(app.state.selected_printer);
                            app.tasks.add(save_file(config.clone(), preview.clone(), Format::Raster(format), data.clone(), goo));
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
                        ui.add(egui::TextEdit::singleline(&mut app.state.working_address).hint_text("192.168.x.x").desired_width(140.0));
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

    assistant(app, ui, RibbonTab::Print);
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
            .on_hover_text(tr!("Switches the AI assistant (Claude with the ORSA tools) on or off. When off, its buttons are hidden everywhere except here and it can no longer change the scene."))
            .clicked()
            .then(|| app.config.ui.assistant = !on);
        ui.vertical(|ui| {
            let weak = ui.visuals().weak_text_color();
            let (line1, line2) = match &app.live {
                None => match &app.live_error {
                    Some(err) => (
                        tr!("Live channel unavailable").to_owned(),
                        match err.in_use {
                            true => format!("{} {} {}", tr!("Port"), err.port, tr!("in use")),
                            false => format!("{} {}", tr!("Port"), err.port),
                        },
                    ),
                    None => (tr!("Live channel inactive").to_owned(), tr!("Start ORSA with --live").to_owned()),
                },
                Some(live) if !on => (tr!("Commands are rejected").to_owned(), format!("{} {}", tr!("Port"), live.port())),
                Some(live) if live.connected() => (tr!("Connected").to_owned(), format!("{} {}", tr!("Port"), live.port())),
                Some(live) => (tr!("Waiting for connection").to_owned(), format!("{} {}", tr!("Port"), live.port())),
            };
            ui.label(RichText::new(line1).size(12.5));
            ui.label(RichText::new(line2).size(11.5).color(weak));
        });
    });

    group(ui, tr!("Calibrate"), |ui| {
        // ORSA (K1-3): die drei Belichtungs-Knöpfe nennen ihren Zweck in einem Satz
        large(ui, icon!("test"), tr(tools::exposure_test::NAME), true, false)
            .on_hover_text(tr!("mslicer's test plate with a voxel gradient on top: measure it to map exposure values to feature sizes."))
            .clicked()
            .then(|| open_tool(app, tools::exposure_test::NAME, tools::exposure_test::interface));
        // ORSA: eigener Kalibrier-Testkörper (Konzept Kalibrierung K2)
        let label = tr!("Calibration Test Body …");
        let resp = large(ui, icon!("test"), label, true, false);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, plain_label(label)));
        resp.on_hover_text(tr!("Inserts ORSA's test bodies to find the right exposure time for each zone of the printer."))
            .clicked()
            .then(|| crate::interface::calibration::open(app));
        ui.vertical(|ui| {
            small(ui, icon!("test"), tr(tools::internal_exposure_test::NAME), "", true)
                .on_hover_text(tr!("Like the exposure test, but with the gradient inside the block – for translucent resins."))
                .clicked()
                .then(|| open_tool(app, tools::internal_exposure_test::NAME, tools::internal_exposure_test::interface));
            tool_small!(ui, icon!("pattern"), test_pattern);
        });
    });
    // ORSA (Tankreinigung T1): Wartung am Drucker, unabhängig vom Modell
    group(ui, tr!("Maintenance"), |ui| {
        let label = tr!("Tank Cleaning …");
        let resp = large(ui, icon!("tank"), label, true, false);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, plain_label(label)));
        resp.on_hover_text(tr!("Prints a grip for the printer's tank cleaning and guides you through the cleaning step by step."))
            .clicked()
            .then(|| crate::interface::tank_cleaning::open(app, None));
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
            let on = app.config.render.visible_faces;
            toggle_small(ui, icon!("face"), tr!("Visible Faces"), on)
                .then(|| app.config.render.visible_faces = !on);
            // mslicer-ai: Hinweise des Assistenten (z. B. Inseln ohne Halt) als Punkte
            if app.config.ui.assistant {
                let on = app.config.render.markers;
                toggle_small(ui, icon!("island"), tr!("Markers"), on)
                    .then(|| app.config.render.markers = !on);
            }
        });
        // ORSA: Risiko-Overlay und Querstreben (nur Anzeige; Slicen behält die Streben)
        ui.vertical(|ui| {
            risks_toggle(app, ui);
            braces_toggle(app, ui);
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
                ui.add(crate::interface::components::drag_value(&mut app.config.render.grid_size).speed(0.1).range(1.0..=f32::MAX).suffix(" mm"));
            });
        });
    });
    group(ui, tr!("Window"), |ui| {
        ui.vertical(|ui| {
            let resp = small(ui, icon!("panels"), tr!("Panels"), egui_phosphor::regular::CARET_DOWN, true);
            egui::Popup::menu(&resp).show(|ui| {
                ui.checkbox(&mut app.config.ui.objects_card, tr!("Objects"));
                ui.checkbox(&mut app.config.ui.result_card, tr!("Result Card"));
                if app.config.ui.assistant {
                    let mut chat = !app.config.ui.assistant_collapsed;
                    ui.checkbox(&mut chat, tr!("Chat Bar"))
                        .changed()
                        .then(|| app.config.ui.assistant_collapsed = !chat);
                }
                ui.separator();
                ui.checkbox(&mut app.config.ui.logs, tr!("Log"));
            });
            small(ui, icon!("reset"), tr!("Reset Interface"), "", true)
                .clicked()
                .then(|| app.state.queue_reset_ui = true);
            let on = app.config.ui.hover_overlay;
            toggle_small(ui, icon!("why"), tr!("Hover Info"), on)
                .then(|| app.config.ui.hover_overlay = !on);
        });
        ui.vertical(|ui| {
            // ORSA: Design Hell/Dunkel/System; die Wahl wird sofort gespeichert (siehe
            // `App::on_exit` – ⌘Q überspringt `Drop`).
            ui.horizontal(|ui| {
                use egui::ThemePreference as Pref;
                let name = |p: Pref| match p {
                    Pref::Light => tr!("Light"),
                    Pref::Dark => tr!("Dark"),
                    Pref::System => tr!("System"),
                };
                ui.add(Image::new(icon!("theme").for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0)))
                    .on_hover_text(tr!("Design"));
                let before = app.config.ui.theme;
                ComboBox::from_id_salt("ribbon_theme")
                    .width(100.0)
                    .selected_text(name(before))
                    .show_ui(ui, |ui| {
                        for pref in [Pref::Light, Pref::Dark, Pref::System] {
                            let r = ui.selectable_value(&mut app.config.ui.theme, pref, name(pref));
                            if pref == Pref::System {
                                r.on_hover_text(tr!("Light and dark follow the macOS setting."));
                            }
                        }
                    })
                    .response
                    .on_hover_text(tr!("Design"));
                if app.config.ui.theme != before {
                    app.save_config();
                }
            });
            ui.horizontal(|ui| {
                ui.add(Image::new(icon!("lang").for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0)));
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

/// Überhänge in der 3D-Ansicht einfärben (Ausrichten › Analyse und Stützen › Manuell).
fn overhang_toggle(app: &mut App, ui: &mut Ui) {
    let on = app.config.render.overhangs.0;
    if toggle_small(ui, icon!("overhang"), tr!("Overhangs"), on) {
        app.config.render.overhangs.0 = !on;
    }
}

/// Risiko-Overlay ein/aus (Stützen › Manuell und Ansicht › Darstellung); Zustand im Tooltip.
fn risks_toggle(app: &mut App, ui: &mut Ui) {
    let on = !app.state.risks_hidden;
    let image = Image::new(icon!("risk").for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0));
    let button = Button::image_and_text(image, RichText::new(tr!("Risks")).size(12.5)).selected(on).frame_when_inactive(on);
    if ui.add(button).on_hover_text(crate::interface::risk_overlay::toggle_hover(on)).clicked() {
        app.state.risks_hidden = on;
        if on {
            app.state.risk_focus = None;
        }
    }
}

/// Querstreben in der 3D-Ansicht ein/aus (gespeichert). Zustand im Tooltip und als Markierung
/// des Knopfs; ausgeblendet steht zusätzlich ein Hinweis in der Halt-Karte.
fn braces_toggle(app: &mut App, ui: &mut Ui) {
    let on = app.config.ui.show_braces;
    let image = Image::new(icon!("brace").for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0));
    let button = Button::image_and_text(image, RichText::new(tr!("Braces")).size(12.5)).selected(on).frame_when_inactive(on);
    let hover = if on { tr!("Braces shown – click to hide them in the view (slicing always keeps them)") } else { tr!("Braces hidden in the view – click to show them (slicing always keeps them)") };
    if ui.add(button).on_hover_text(hover).clicked() {
        app.config.ui.show_braces = !on;
        app.save_config();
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
    let model = &app.project.models[index];
    let mesh = model.mesh.inner().clone();
    let format = mesh_format::Format::Stl;
    // ORSA (L6): Löcher sind Teil des Netzes – der Dialog nennt sie („inkl. 2 Löcher“) und schlägt
    // „<Name> mit Löchern.stl“ im Ordner des Originals vor
    let options = crate::task::SaveOptions {
        title: export_title(model.holes.count()),
        file_name: Some(export_file_name(&model.name, model.holes.count())),
        directory: model.file.as_ref().and_then(|f| f.parent()).filter(|d| d.is_dir()).map(|d| d.to_path_buf()),
    };
    app.tasks.add(FileDialog::save_file_with(
        (tr!("Mesh"), &["stl"]),
        options,
        move |_app, path, tasks| {
            tasks.push(Box::new(MeshSave::new(path.with_extension("stl"), format, mesh)));
        },
    ));
}

/// Titel des Export-Dialogs (L6): mit Löchern „Netz exportieren – inkl. 2 Löcher“, sonst keiner.
fn export_title(holes: usize) -> Option<String> {
    (holes > 0).then(|| format!("{} – {}", tr!("Export Mesh"), export_note(holes)))
}

/// Vorgeschlagener Dateiname beim Export (L6): „<Name> mit Löchern.stl“ mit Löchern, sonst
/// „<Name>.stl“; eine Endung „.stl“ am Namen fällt weg. Ohne Namen „Model“.
fn export_file_name(name: &str, holes: usize) -> String {
    let name = name.trim();
    let stem = match name.len().checked_sub(4) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".stl") => &name[..cut],
        _ => name,
    };
    let stem = if stem.trim().is_empty() { tr!("Model") } else { stem.trim_end() };
    let suffix = if holes > 0 { tr!(" with holes") } else { "" };
    format!("{stem}{suffix}.stl")
}

/// „inkl. 2 Löcher“ (L6).
fn export_note(holes: usize) -> String {
    tr!("incl. {holes}").replace("{holes}", &crate::i18n::count(holes, tr!("hole"), tr!("holes")))
}

/// Kamera so setzen, dass alle sichtbaren Modelle zu sehen sind.
/// Ausgeführt wird es von der 3D-Ansicht ([`fit_view`]), sobald deren Größe bekannt ist.
pub(crate) fn view_all(app: &mut App) {
    app.state.fit_focus.clear();
    app.state.pending_view_all = true;
    app.state.view_all_manual = true;
}

/// Hülle aller sichtbaren Modelle für „Alles anzeigen“; eine offene Lage-Vorschau zählt in ihrer
/// Vorschau-Lage (nicht in der Lage des Originals).
pub(crate) fn fit_bounds(app: &App) -> Bounds3D {
    let mut bounds = Bounds3D::empty();
    // ORSA: eben geöffnete Modelle allein einrahmen (falls noch da)
    let focus = &app.state.fit_focus;
    let focused = app.project.models.iter().any(|m| focus.contains(&m.id));
    let shown = |m: &&crate::core::project::model::Model| !m.hidden && (!focused || focus.contains(&m.id));
    for model in app.project.models.iter().filter(shown) {
        match crate::system::live::preview_of(app, model.id) {
            Some(preview) => bounds.extend(&preview.bounds),
            None => bounds.extend(&model.bounds),
        }
    }
    bounds
}

/// „Alles anzeigen“ für die 3D-Ansicht `viewport`: alle sichtbaren Modelle (eine Lage-Vorschau
/// des Assistenten in ihrer Vorschau-Lage) passen mit Rand in den Teil, den keine Karte verdeckt.
/// `false`, wenn es (noch) nicht geht – etwa im ersten Frame ohne gültige Größe.
pub(crate) fn fit_view(app: &mut App, viewport: Rect) -> bool {
    if !(viewport.width() >= 8.0 && viewport.height() >= 8.0) {
        return false;
    }
    let bounds = fit_bounds(app);
    if bounds.is_empty() {
        return true;
    }
    // Kugel um die ganze Box (nicht nur XY), etwas Rand dazu
    let center = bounds.center();
    let r = (bounds.max - bounds.min).norm() / 2.0 * 1.04;
    // freier Bereich mit Abstand zu Karten und Rändern, in normierten Koordinaten
    let pad = 24.0;
    let free = crate::interface::cards::free_area(app, viewport).shrink(pad);
    let free = if free.width() > 40.0 && free.height() > 40.0 { free } else { viewport };
    let ndc = |p: egui::Pos2| {
        nalgebra::Vector2::new(
            (p.x - viewport.left()) / viewport.width() * 2.0 - 1.0,
            1.0 - (p.y - viewport.top()) / viewport.height() * 2.0,
        )
    };
    let lo = ndc(free.left_bottom());
    let hi = ndc(free.right_top());
    let aspect = viewport.width() / viewport.height();
    let projection = app.config.render.projection;
    app.camera.fit_sphere(projection, aspect, center, r, [lo, hi])
}

pub(crate) fn open_tool(app: &mut App, name: &'static str, interface: fn(&mut PopupApp, &mut Ui) -> bool) {
    Popup::new_seeded(tr(name), interface)
        .close_button(true)
        .open(&mut app.popup);
}

// ---------------------------------------------------------------- Bausteine

#[cfg_attr(orsa_icon, allow(dead_code))] // ORSA: Titelzeile nutzt dann assets/orsa
pub fn logo(ui: &Ui) -> ImageSource<'static> {
    icon!("logo").for_ui(ui)
}
pub fn undo(ui: &Ui) -> ImageSource<'static> {
    icon!("undo").for_ui(ui)
}
pub fn redo(ui: &Ui) -> ImageSource<'static> {
    icon!("redo").for_ui(ui)
}

/// Hauptaktion (blau gefüllt), z. B. Slicen.
fn primary(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> Response {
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
    let mut img = Image::new(icon.for_ui(ui)).fit_to_exact_size(Vec2::splat(30.0));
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

/// Reiter; `state` (nur Ablauf-Reiter) zeichnet rechts neben dem Namen das Zustandszeichen.
/// Der Platz dafür ist immer reserviert, damit die Reiter nicht springen.
fn tab_button(ui: &mut Ui, current: &mut RibbonTab, tab: RibbonTab, accent: Color32, active_bg: Color32, state: Option<StepState>) {
    let active = *current == tab;
    let font = FontId::proportional(13.5);
    let visuals = ui.visuals().clone();
    let color = if active { visuals.strong_text_color() } else { visuals.text_color() };
    let galley = ui.painter().layout_no_wrap(tab.name().to_owned(), font, color);
    let mark_w = if state.is_some() { MARK_WIDTH } else { 0.0 };
    let size = vec2(galley.size().x + 32.0 + mark_w, 30.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, active_bg);
        p.hline(rect.x_range(), rect.top() + 1.0, Stroke::new(2.0_f32, accent));
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, visuals.widgets.hovered.weak_bg_fill.gamma_multiply(0.6));
    }
    let pos = rect.center() - vec2(mark_w / 2.0, 0.0) - galley.size() / 2.0;
    let text_right = pos.x + galley.size().x;
    p.galley(pos, galley, color);
    if let Some(state) = state {
        let center = pos2(text_right + 4.0 + MARK_WIDTH / 2.0, rect.center().y);
        let font = FontId::proportional(if state.mark == StepMark::Open { 14.0 } else { 12.0 });
        p.text(center, Align2::CENTER_CENTER, state.mark.symbol(), font, state.mark.color(&visuals));
        resp = resp.on_hover_text(state.reason);
    }
    if resp.clicked() {
        *current = tab;
    }
}

/// Höhe des Inhalts einer Gruppe (große Schaltfläche 72 px bzw. drei kleine Zeilen) und ihrer
/// Beschriftung – fest, damit das Menüband in allen Reitern gleich hoch ist (P9c: sonst springt
/// die Szene beim Reiterwechsel).
const GROUP_CONTENT_HEIGHT: f32 = 74.0;
const GROUP_LABEL_HEIGHT: f32 = 18.0;

/// Gruppe mit Inhalt oben und Beschriftung unten, danach eine Trennlinie. Die Höhe ist fest
/// ([`GROUP_CONTENT_HEIGHT`]); höherer Inhalt wird abgeschnitten, statt das Menüband zu
/// vergrößern. Liefert das Rechteck der Gruppe (ohne Trennlinie).
fn group(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) -> Rect {
    let weak = ui.visuals().weak_text_color();
    let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let inner = ui.vertical(|ui| {
        let area = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), GROUP_CONTENT_HEIGHT));
        let mut content = ui.new_child(UiBuilder::new().id_salt(name).max_rect(area).layout(Layout::left_to_right(Align::Min)));
        content.set_clip_rect(area.intersect(ui.clip_rect()));
        add(&mut content);
        let width = content.min_rect().width();
        ui.allocate_exact_size(vec2(width, GROUP_CONTENT_HEIGHT), Sense::hover());
        let (r, _) = ui.allocate_exact_size(vec2(width.max(40.0), GROUP_LABEL_HEIGHT), Sense::hover());
        ui.painter().text(r.center(), Align2::CENTER_CENTER, name, FontId::proportional(11.0), weak);
    });
    ui.add_space(8.0);
    let rect = inner.response.rect;
    let (r, _) = ui.allocate_exact_size(vec2(1.0, rect.height()), Sense::hover());
    ui.painter().vline(r.center().x, rect.top()..=rect.bottom() - 2.0, Stroke::new(1.0_f32, line));
    ui.add_space(8.0);
    rect
}

/// Eintrag der Gruppe „Assistent“: Beschriftung und Beispielsatz für den Chat (`{model}` wird
/// durch den Namen des gewählten bzw. ersten Modells ersetzt).
struct Prompt {
    icon: Icon,
    label: &'static str,
    sentence: &'static str,
    /// startet direkt den Sichtflächen-Modus in der 3D-Ansicht (statt den Satz zu senden)
    pick: bool,
}

impl Prompt {
    fn new(icon: Icon, label: &'static str, sentence: &'static str) -> Self {
        Self { icon, label, sentence, pick: false }
    }

    fn picking(self) -> Self {
        Self { pick: true, ..self }
    }

    fn text(&self, model: &str) -> String {
        self.sentence.replace("{model}", model)
    }
}

/// Höchstens so viele kleine Zeilen untereinander; sonst die letzte als „Weitere …“.
const ASSIST_ROWS: usize = 3;
const COPIED_ID: &str = "mslicer_ai_prompt_copied";
const COPIED_SECS: f64 = 2.0;

/// Was ein Klick auf einen Assistenten-Knopf auslöst.
#[derive(Clone, Copy)]
enum PromptMode {
    /// sofort über den eingebauten Chat senden (⌥-Klick: nur ins Eingabefeld)
    Chat,
    /// Chat läuft gerade: Knöpfe gesperrt
    Busy,
    /// ohne Claude-CLI bzw. Anmeldung: Satz in die Zwischenablage kopieren (wie bisher)
    Copy,
}

/// Gruppe „Assistent“: großer Knopf plus kleine Zeilen (Rest unter „Weitere …“). Ein Klick
/// schickt den Beispielsatz über die Chat-Leiste an Claude (⌥-Klick setzt ihn nur ins
/// Eingabefeld); ohne Claude-CLI/Anmeldung wird er wie bisher in die Zwischenablage kopiert.
fn assistant(app: &mut App, ui: &mut Ui, tab: RibbonTab) {
    if let Some((main, more)) = prompts(tab) {
        assistant_group(app, ui, main, &more);
    }
}

/// Assistenten-Knöpfe eines Reiters: Haupteintrag und weitere (keine unter Werkzeuge/Ansicht).
fn prompts(tab: RibbonTab) -> Option<(Prompt, Vec<Prompt>)> {
    let p = Prompt::new;
    Some(match tab {
        RibbonTab::Model => (p(icon!("claude"), tr!("Assess Mesh"), tr!("Assess the mesh of {model}")), vec![]),
        RibbonTab::Orient => (
            p(icon!("suggest"), tr!("Suggest Orientation"), tr!("Suggest an orientation for {model}")),
            vec![
                p(icon!("face"), tr!("Set Visible Faces"), tr!("Set the visible faces of {model}")).picking(),
                p(icon!("suction"), tr!("Suction Cups & Resin Traps"), tr!("Check {model} for suction cups and resin traps")),
            ],
        ),
        RibbonTab::Supports => (
            p(icon!("claude"), tr!("Review Supports"), tr!("Review the support layout of {model}")),
            vec![
                p(icon!("islands"), tr!("Support Islands"), tr!("Support the islands of {model}")),
                p(icon!("check"), tr!("Check Hold"), tr!("Check the hold of the supports of {model}")),
                p(icon!("move"), tr!("Move Supports"), tr!("Move the supports of {model} to better positions")),
                p(icon!("cavity"), tr!("Suction Cups & Cavities"), tr!("Check {model} for suction cups and cavities")),
            ],
        ),
        RibbonTab::Slice => (p(icon!("claude"), tr!("Review Profile"), tr!("Review the slice profile for {model}")), vec![]),
        RibbonTab::Print => (p(icon!("claude"), tr!("Release Check"), tr!("Check whether {model} is ready to print")), vec![]),
        RibbonTab::Tools | RibbonTab::View => return None,
    })
}

/// Beispielsätze für die Vorschlags-Chips der leeren Chat-Leiste (übersetzt, mit `{model}`):
/// dieselben wie die Assistenten-Knöpfe des Reiters, unter Werkzeuge/Ansicht die Hauptsätze aller
/// Ablauf-Reiter.
pub(crate) fn suggestions(tab: RibbonTab) -> Vec<&'static str> {
    match prompts(tab) {
        Some((main, more)) => std::iter::once(main).chain(more).map(|p| p.sentence).collect(),
        None => (RibbonTab::WORKFLOW.iter())
            .filter_map(|t| prompts(*t))
            .map(|(main, _)| main.sentence)
            .collect(),
    }
}

fn assistant_group(app: &mut App, ui: &mut Ui, main: Prompt, more: &[Prompt]) {
    if !crate::system::live::assistant_enabled() {
        return; // ausgeschaltet: nur unter Werkzeuge sichtbar
    }
    use crate::interface::{cards, chat};
    let model = cards::focus_model(app).map(|i| app.project.models[i].name.clone());
    let model = model.as_deref();
    let mode = if !chat::usable(app) {
        PromptMode::Copy
    } else if app.assistant_chat.is_busy() {
        PromptMode::Busy
    } else {
        PromptMode::Chat
    };
    let enabled = model.is_some() && !matches!(mode, PromptMode::Busy);
    let mut chosen: Option<(String, bool)> = None;
    let mut pick = false;
    group(ui, tr!("Assistant"), |ui| {
        let r = large(ui, main.icon, main.label, enabled, false);
        prompt_response(app, ui, r, &main, model, mode, &mut chosen);
        if more.is_empty() {
            return;
        }
        ui.vertical(|ui| {
            let shown = if more.len() > ASSIST_ROWS { ASSIST_ROWS - 1 } else { more.len() };
            for p in &more[..shown] {
                if p.pick {
                    // lokal, geht auch ohne Chat und während Claude arbeitet
                    let r = small(ui, p.icon, p.label, "", model.is_some());
                    pick |= pick_response(r).clicked();
                    continue;
                }
                let r = small(ui, p.icon, p.label, "", enabled);
                prompt_response(app, ui, r, p, model, mode, &mut chosen);
            }
            let rest = &more[shown..];
            if rest.is_empty() {
                return;
            }
            let resp = small(ui, icon!("claude"), tr!("More…"), egui_phosphor::regular::CARET_DOWN, enabled);
            let resp = match (model, mode) {
                (None, _) => resp.on_disabled_hover_text(tr!("Add a model first.")),
                (_, PromptMode::Busy) => resp.on_disabled_hover_text(busy_hint(app)),
                _ => resp,
            };
            let Some(model) = model else { return };
            let mut picked = None;
            egui::Popup::menu(&resp).show(|ui| {
                for p in rest {
                    let image = Image::new(p.icon.for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0));
                    let text = p.text(model);
                    if ui.add(Button::image_and_text(image, RichText::new(p.label).size(12.5))).on_hover_text(&text).clicked() {
                        if p.pick {
                            pick = true;
                        } else {
                            picked = Some((text, ui.input(|i| i.modifiers.alt)));
                        }
                    }
                }
            });
            if let Some((text, alt)) = picked {
                match mode {
                    PromptMode::Copy => copy_prompt(ui.ctx(), text, resp.id),
                    _ => chosen = Some((text, alt)),
                }
            }
            copied_feedback(ui.ctx(), &resp);
        });
    });
    if pick {
        crate::interface::face_pick::start(app, None, None);
    }
    if let Some((text, alt)) = chosen {
        if alt {
            chat::put_in_field(app, &text);
        } else {
            let ctx = ui.ctx().clone();
            chat::send(app, &ctx, &text, true);
        }
    }
}

/// Tooltip des Eintrags „Sichtflächen festlegen“.
fn pick_response(resp: Response) -> Response {
    resp.on_hover_text(tr!("Click the faces in the 3D view that should look good – Claude keeps supports off them."))
        .on_disabled_hover_text(tr!("Add a model first."))
}

/// Tooltip gesperrter Knöpfe während eines Laufs: „Claude arbeitet: <Auftrag>“.
fn busy_hint(app: &App) -> String {
    match app.assistant_chat.status() {
        crate::system::assistant_chat::ChatStatus::Working { task, .. } => format!("{} {task}", tr!("Claude is working:")),
        _ => tr!("Claude is working …").to_owned(),
    }
}

/// Klick sendet den Satz über den Chat (bzw. kopiert ihn ohne Claude-CLI); Tooltip zeigt ihn,
/// nach dem Kopieren kurz die Rückmeldung.
fn prompt_response(app: &App, ui: &Ui, resp: Response, prompt: &Prompt, model: Option<&str>, mode: PromptMode, chosen: &mut Option<(String, bool)>) {
    let Some(model) = model else {
        resp.on_disabled_hover_text(tr!("Add a model first."));
        return;
    };
    if let PromptMode::Busy = mode {
        resp.on_disabled_hover_text(busy_hint(app));
        return;
    }
    let text = prompt.text(model);
    if resp.clicked() {
        match mode {
            PromptMode::Copy => copy_prompt(ui.ctx(), text.clone(), resp.id),
            _ => *chosen = Some((text.clone(), ui.input(|i| i.modifiers.alt))),
        }
    }
    if !copied_feedback(ui.ctx(), &resp) {
        match mode {
            PromptMode::Chat => resp.on_hover_text(format!("{text}\n\n{}", crate::interface::glyphs::symbols(tr!("Click sends it to Claude, {option}-click puts it in the chat field.")))),
            _ => resp.on_hover_text(text),
        };
    }
}

fn copy_prompt(ctx: &Context, text: String, source: Id) {
    ctx.copy_text(text);
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| d.insert_temp(Id::new(COPIED_ID), (source, now)));
}

/// Zeigt ~2 s unter `resp` „Kopiert – im Chat mit Claude einfügen“, falls dort zuletzt kopiert
/// wurde. Liefert, ob die Rückmeldung gerade sichtbar ist.
fn copied_feedback(ctx: &Context, resp: &Response) -> bool {
    let Some((source, at)) = ctx.data(|d| d.get_temp::<(Id, f64)>(Id::new(COPIED_ID))) else {
        return false;
    };
    let left = COPIED_SECS - (ctx.input(|i| i.time) - at);
    if source != resp.id || left <= 0.0 {
        return false;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    egui::Area::new(Id::new(COPIED_ID).with("overlay"))
        .order(egui::Order::Tooltip)
        .fixed_pos(resp.rect.left_bottom() + vec2(0.0, 4.0))
        .interactable(false)
        .show(ctx, |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(tr!("Copied – paste it in the chat with Claude")).size(12.0));
            });
        });
    true
}

// ---------------------------------------------------------------- Ablauf-Zustand der Reiter

const MARK_WIDTH: f32 = 14.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepMark {
    /// ✓ grün
    Done,
    /// • grau
    Open,
    /// ⚠ amber
    Problem,
}

impl StepMark {
    fn symbol(self) -> &'static str {
        match self {
            Self::Done => egui_phosphor::regular::CHECK,
            Self::Open => "•",
            Self::Problem => egui_phosphor::regular::WARNING,
        }
    }

    fn color(self, visuals: &egui::Visuals) -> Color32 {
        match (self, visuals.dark_mode) {
            (Self::Done, true) => Color32::from_rgb(108, 186, 72),
            (Self::Done, false) => Color32::from_rgb(46, 125, 50),
            (Self::Problem, _) => crate::interface::theme::warn_text_for(visuals),
            (Self::Open, _) => visuals.weak_text_color(),
        }
    }
}

/// Zeichen und Grund (Tooltip) eines Ablauf-Reiters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StepState {
    mark: StepMark,
    reason: &'static str,
}

/// Was die App über den Stand des Ablaufs weiß: einmal pro Frame aus `App` gelesen, die
/// Zustandslogik selbst (`state`) ist davon getrennt und testbar.
#[derive(Clone, Copy, Default)]
struct StepFacts {
    models: usize,
    defective: bool,
    out_of_bounds: bool,
    /// eigene Drehung ≠ 0 oder Drehung vom Assistenten
    rotated: bool,
    /// eigene Stützen plus die des Assistenten
    supports: usize,
    sliced: bool,
    slice_errors: u64,
    exported: bool,
    /// ORSA (T3): nur Werkzeugteile auf der Platte (Griff, Kalibrier-Testkörper) – liegen flach
    /// und brauchen keine Stützen
    tool_parts_only: bool,
}

impl StepFacts {
    fn collect(app: &App) -> Self {
        use crate::{core::project::model::MeshWarnings, interface::{cards, panels::sliced}};
        let models = &app.project.models;
        let summary = sliced::summary(app);
        Self {
            models: models.len(),
            defective: models.iter().any(|m| m.warnings.contains(MeshWarnings::Defective)),
            out_of_bounds: models.iter().any(|m| m.warnings.contains(MeshWarnings::OutOfBounds)),
            rotated: (0..models.len()).any(|i| {
                models[i].mesh.rotation().iter().any(|x| x.abs() > 1e-4)
                    || cards::assistant_model(app, i).is_some_and(|x| x.rotation_deg.is_some())
            }),
            supports: models.iter().map(|m| m.supports.count()).sum::<usize>() + cards::assistant_supports(app).unwrap_or(0),
            sliced: summary.is_some(),
            slice_errors: summary.map_or(0, |s| s.defect_layers),
            exported: app.state.print_exported,
            tool_parts_only: !models.is_empty() && models.iter().all(|m| m.is_tool_part()),
        }
    }

    /// Zustandszeichen eines Ablauf-Reiters (Werkzeuge und Ansicht haben keins).
    fn state(&self, tab: RibbonTab) -> StepState {
        use StepMark::*;
        let s = |mark, reason| StepState { mark, reason };
        match tab {
            RibbonTab::Model if self.models == 0 => s(Open, tr!("No model loaded yet")),
            RibbonTab::Model if self.defective => s(Problem, tr!("Mesh is defective – repair recommended")),
            RibbonTab::Model if self.out_of_bounds => s(Problem, tr!("Model is outside the build volume")),
            RibbonTab::Model => s(Done, tr!("Model loaded without mesh warnings")),
            RibbonTab::Orient if self.out_of_bounds => s(Problem, tr!("Model is outside the build volume")),
            RibbonTab::Orient if self.rotated => s(Done, tr!("Rotation set")),
            RibbonTab::Orient if self.supports > 0 => s(Done, tr!("Supports present – orientation fixed")),
            RibbonTab::Orient if self.tool_parts_only => s(Done, tr!("Tool parts lie flat on the plate")),
            RibbonTab::Orient => s(Open, tr!("Not oriented yet")),
            RibbonTab::Supports if self.supports > 0 => s(Done, tr!("Supports present")),
            RibbonTab::Supports if self.tool_parts_only => s(Done, tr!("Tool parts are printed without supports")),
            RibbonTab::Supports => s(Open, tr!("No supports yet")),
            RibbonTab::Slice if self.slice_errors > 0 => s(Problem, tr!("Slice result has slicing errors")),
            RibbonTab::Slice if self.sliced => s(Done, tr!("Slice result available")),
            RibbonTab::Slice => s(Open, tr!("Not sliced yet")),
            RibbonTab::Print if self.exported => s(Done, tr!("File saved or uploaded in this session")),
            RibbonTab::Print => s(Open, tr!("No file saved or uploaded yet")),
            RibbonTab::Tools | RibbonTab::View => s(Open, ""),
        }
    }
}

/// Große Schaltfläche: Symbol 30 px, Beschriftung darunter (bis zwei Zeilen).
fn large(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, selected: bool) -> Response {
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
    let mut img = Image::new(icon.for_ui(ui)).fit_to_exact_size(Vec2::splat(30.0));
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
/// ORSA (T1a): Ein geschütztes Leerzeichen (U+00A0, z. B. vor „…“) trennt keine Wörter – egui
/// bricht dort nicht um, also zählt „Tankreinigung …“ als ein Wort.
fn button_width(ui: &Ui, label: &str) -> f32 {
    let font = FontId::proportional(12.0);
    let widest = breakable_words(label)
        .map(|w| ui.painter().layout_no_wrap(w.to_owned(), font.clone(), Color32::WHITE).size().x)
        .fold(0.0, f32::max);
    (widest + 14.0).max(80.0)
}

/// Wörter, zwischen denen egui umbrechen darf (Leerraum außer U+00A0).
fn breakable_words(label: &str) -> impl Iterator<Item = &str> {
    label.split(|c: char| c.is_whitespace() && c != '\u{a0}').filter(|w| !w.is_empty())
}

/// Name für Bedienungshilfen: geschützte Leerzeichen als gewöhnliche (gleicher Name wie zuvor).
fn plain_label(label: &str) -> String {
    label.replace('\u{a0}', " ")
}

/// Kleine Zeile: Symbol 16 px, Text, optional Tastenkürzel.
fn small(ui: &mut Ui, icon: Icon, label: &str, key: &str, enabled: bool) -> Response {
    let image = Image::new(icon.for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0));
    let mut button = Button::image_and_text(image, RichText::new(label).size(12.5)).frame_when_inactive(false);
    if !key.is_empty() {
        button = button.shortcut_text(RichText::new(key).size(11.5));
    }
    ui.add_enabled(enabled, button)
}

fn toggle_small(ui: &mut Ui, icon: Icon, label: &str, on: bool) -> bool {
    let image = Image::new(icon.for_ui(ui)).fit_to_exact_size(Vec2::splat(16.0));
    ui.add(Button::image_and_text(image, RichText::new(label).size(12.5)).selected(on).frame_when_inactive(on))
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(f: StepFacts, tab: RibbonTab) -> StepMark {
        f.state(tab).mark
    }

    /// T1a: große Knöpfe „Tankreinigung …“ und „Kalibrier-Testkörper …“ (Deutsch wie Englisch):
    /// geschütztes Leerzeichen vor „…“, der Knopf ist breit genug und keine Zeile besteht nur aus
    /// „…“. Bedienungshilfen hören den Namen mit gewöhnlichem Leerzeichen.
    #[test]
    fn ellipsis_stays_with_word_on_large_buttons() {
        let german: std::collections::HashMap<_, _> = crate::i18n::german_catalog().collect();
        let keys = ["Calibration Test Body\u{a0}…", "Tank Cleaning\u{a0}…"];
        let src = include_str!("mod.rs");
        let mut labels = Vec::new();
        for key in keys {
            assert!(src.contains(&format!("tr!(\"{key}\")")), "{key} im Menüband");
            let de = german.get(key).unwrap_or_else(|| panic!("{key} übersetzt"));
            labels.extend([key.to_owned(), de.to_string()]);
        }
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for label in &labels {
                    assert!(label.ends_with("\u{a0}…"), "{label}");
                    assert!(!plain_label(label).contains('\u{a0}'));
                    let width = button_width(ui, label);
                    let job = LayoutJob::simple(label.clone(), FontId::proportional(12.0), Color32::WHITE, width - 6.0);
                    let galley = ui.painter().layout_job(job);
                    let rows: Vec<String> = galley.rows.iter().map(|r| r.text()).collect();
                    assert!(rows.len() <= 2, "{label}: {rows:?}");
                    assert!(rows.iter().all(|r| r.trim() != "…"), "{label}: „…“ allein in {rows:?}");
                }
            });
        });
    }

    #[test]
    fn step_states() {
        use StepMark::*;
        let empty = StepFacts::default();
        for tab in RibbonTab::WORKFLOW {
            assert_eq!(mark(empty, tab), Open);
        }

        let model = StepFacts { models: 1, ..empty };
        assert_eq!(mark(model, RibbonTab::Model), Done);
        assert_eq!(mark(StepFacts { defective: true, ..model }, RibbonTab::Model), Problem);

        let oob = StepFacts { out_of_bounds: true, rotated: true, ..model };
        assert_eq!(mark(oob, RibbonTab::Model), Problem);
        assert_eq!(mark(oob, RibbonTab::Orient), Problem);
        assert_eq!(mark(StepFacts { rotated: true, ..model }, RibbonTab::Orient), Done);

        let supported = StepFacts { supports: 12, ..model };
        assert_eq!(mark(supported, RibbonTab::Orient), Done);
        assert_eq!(mark(supported, RibbonTab::Supports), Done);

        let sliced = StepFacts { sliced: true, ..supported };
        assert_eq!(mark(sliced, RibbonTab::Slice), Done);
        assert_eq!(mark(StepFacts { slice_errors: 3, ..sliced }, RibbonTab::Slice), Problem);
        assert_eq!(mark(sliced, RibbonTab::Print), Open);
        // neues Slice-Ergebnis setzt print_exported zurück → Drucken wieder offen
        assert_eq!(mark(StepFacts { exported: false, ..sliced }, RibbonTab::Print), Open);
        assert_eq!(mark(StepFacts { exported: true, ..sliced }, RibbonTab::Print), Done);

        // ORSA (T3): nur Werkzeugteile – Lage und Stützen erledigt
        let tools = StepFacts { tool_parts_only: true, ..model };
        assert_eq!(mark(tools, RibbonTab::Orient), Done);
        assert_eq!(mark(tools, RibbonTab::Supports), Done);
        assert_eq!(mark(tools, RibbonTab::Slice), Open);
    }

    #[test]
    fn prompt_fills_model_name() {
        let p = Prompt::new(icon!("claude"), "Check Hold", "Check the hold of the supports of {model}");
        assert_eq!(p.text("island_hook.stl"), "Check the hold of the supports of island_hook.stl");
    }

    /// P9c: Das Menüband ist in allen Reitern gleich hoch – jede Gruppe hat dieselbe Höhe, egal
    /// wie hoch ihr Inhalt ist (große Schaltfläche, drei oder vier kleine Zeilen, Raster). Die
    /// Gruppe „Manuell“ (Stützen) mit „Überhänge“ und „Risiken“ in einer Zeile passt in die Höhe.
    #[test]
    fn ribbon_groups_have_one_height() {
        let ctx = Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let row = |ui: &mut Ui, label: &str| {
                    small(ui, icon!("del"), label, "", true);
                };
                // Inhalte wie in den Reitern: Stützen › Manuell (alt: vier Zeilen), Ansicht ›
                // Darstellung, Stützen › Automatisch, Raster (Fundament)
                let manual_old = |ui: &mut Ui| {
                    large(ui, icon!("place"), "Place Supports", true, false);
                    ui.vertical(|ui| ["Delete Selected", "Deselect", "Overhangs", "Risks"].map(|l| row(ui, l)));
                };
                let manual = |ui: &mut Ui| {
                    large(ui, icon!("place"), "Place Supports", true, false);
                    ui.vertical(|ui| {
                        row(ui, "Delete Selected");
                        row(ui, "Deselect");
                        ui.horizontal(|ui| {
                            toggle_small(ui, icon!("overhang"), "Overhangs", true);
                            toggle_small(ui, icon!("risk"), "Risks", true);
                        });
                    });
                };
                let display = |ui: &mut Ui| {
                    ui.vertical(|ui| ["Color Overhangs", "Visible Faces", "Markers"].map(|l| row(ui, l)));
                };
                let automatic = |ui: &mut Ui| {
                    large(ui, icon!("gen"), "Generate Supports", true, false);
                };
                let grid = |ui: &mut Ui| {
                    egui::Grid::new("test_grid").show(ui, |ui| {
                        for _ in 0..2 {
                            ui.label("Raft");
                            ui.label("1 mm");
                            ui.end_row();
                        }
                    });
                };
                let mut heights = Vec::new();
                // Abstände wie in der Werkzeugleiste (`ui`)
                ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
                ui.horizontal_top(|ui| {
                    heights.push(group(ui, "a", manual_old).height());
                    heights.push(group(ui, "b", manual).height());
                    heights.push(group(ui, "c", display).height());
                    heights.push(group(ui, "d", automatic).height());
                    heights.push(group(ui, "e", grid).height());
                });
                assert!(heights.iter().all(|h| (h - heights[0]).abs() < 0.01), "Gruppenhöhen {heights:?}");
                // Inhalt, Abstand, Beschriftung – so hoch wie bisher die Gruppen ohne Überlauf
                assert!((heights[0] - (GROUP_CONTENT_HEIGHT + 1.0 + GROUP_LABEL_HEIGHT)).abs() < 0.01, "{heights:?}");
                // die neue Gruppe „Manuell“ passt ohne Abschneiden in die Höhe (die alte nicht)
                let content = |ui: &mut Ui, add: &dyn Fn(&mut Ui)| ui.horizontal_top(|ui| add(ui)).response.rect.height();
                assert!(content(ui, &manual) <= GROUP_CONTENT_HEIGHT, "Manuell: {}", content(ui, &manual));
                assert!(content(ui, &manual_old) > GROUP_CONTENT_HEIGHT, "alte Gruppe war höher");
            });
        });
    }

    /// Ein Frame ohne Fenster mit AccessKit und fester Zeit (Abstände wie in der Werkzeugleiste).
    fn ax_frame(ctx: &Context, time: f64, events: Vec<egui::Event>, mut add: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let raw = egui::RawInput { events, time: Some(time), screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 200.0))), ..Default::default() };
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
                ui.horizontal_top(|ui| add(ui));
            });
        })
    }

    /// AccessKit-Knoten mit Namen `label`: Id, gesperrt?
    fn ax_node(out: &egui::FullOutput, label: &str) -> (egui::accesskit::NodeId, egui::accesskit::Role, bool) {
        let nodes = &out.platform_output.accesskit_update.as_ref().expect("AccessKit an").nodes;
        (nodes.iter())
            .find(|(_, n)| n.label().as_deref() == Some(label))
            .map(|(id, n)| (*id, n.role(), n.is_disabled()))
            .unwrap_or_else(|| panic!("kein Knoten „{label}“: {:#?}", nodes.iter().map(|(_, n)| (n.role(), n.label())).collect::<Vec<_>>()))
    }

    fn ax_click(target: egui::accesskit::NodeId) -> egui::Event {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest { action: egui::accesskit::Action::Click, target, data: None })
    }

    /// L1: Gruppe „Löcher“ – ohne Modell alles gesperrt; „Alle entfernen“ nur mit Löchern und ohne
    /// offene Vorschau; Namen für Bedienungshilfen (Knöpfe, Ø-Feld); Klicks erst, wenn der Knopf
    /// [`chat::ARM_DELAY`] lang bedienbar zu sehen ist (P1); passt in die Höhe des Menübands (P9c).
    #[test]
    fn holes_group_states_and_clicks() {
        use crate::interface::holes::HoleDiameter;
        use egui::accesskit::Role;
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut diameter = HoleDiameter::default();
        let mut time = 0.0;
        let mut draw = |s: HolesState, dt: f64, events: Vec<egui::Event>, d: &mut HoleDiameter| {
            time += dt;
            let mut clicks = HolesClicks::default();
            let mut height = 0.0;
            let out = ax_frame(&ctx, time, events, |ui| {
                height = ui.horizontal_top(|ui| clicks = holes_controls(ui, s, d)).response.rect.height();
            });
            (out, clicks, height)
        };

        // ohne Modell: alles gesperrt
        let (out, _, height) = draw(HolesState::default(), 0.0, vec![], &mut diameter);
        assert!(height <= GROUP_CONTENT_HEIGHT, "Gruppe „Löcher“ zu hoch: {height}");
        let (place, role, off) = ax_node(&out, tr!("Place Hole"));
        assert!(role == Role::Button && off, "Loch setzen ohne Modell gesperrt");
        let (suggest, role, off) = ax_node(&out, tr!("Suggest Holes"));
        assert!(role == Role::Button && off);
        let (remove, role, off) = ax_node(&out, tr!("Remove All"));
        assert!(role == Role::Button && off);
        let (_, role, off) = ax_node(&out, tr!("Hole diameter"));
        assert!(role == Role::SpinButton && off, "Ø-Feld: {role:?}");

        // ORSA (T3): Werkzeugteil gewählt – alles gesperrt, kein Klick
        let tool = HolesState { tool_part: true, ..Default::default() };
        let (out, clicks, _) = draw(tool, 0.5, vec![], &mut diameter);
        for name in [tr!("Place Hole"), tr!("Suggest Holes"), tr!("Remove All")] {
            assert!(ax_node(&out, name).2, "{name} gesperrt");
        }
        assert!(ax_node(&out, tr!("Hole diameter")).2);
        assert_eq!(clicks, HolesClicks::default());

        // Modell ohne Löcher: vorschlagen ja, entfernen nein
        let model = HolesState { model: true, ..Default::default() };
        let (out, ..) = draw(model, 0.5, vec![], &mut diameter);
        assert!(!ax_node(&out, tr!("Suggest Holes")).2 && ax_node(&out, tr!("Remove All")).2 && !ax_node(&out, tr!("Hole diameter")).2);

        // mit Löchern: im Frame der Freigabe zählt kein Klick, danach schon
        let drilled = HolesState { holes: 2, ..model };
        let (out, clicks, _) = draw(drilled, 0.5, vec![ax_click(remove)], &mut diameter);
        assert!(!ax_node(&out, tr!("Remove All")).2);
        assert_eq!(clicks, HolesClicks::default(), "eben erst freigegeben");
        let (_, clicks, _) = draw(drilled, 0.5, vec![ax_click(remove)], &mut diameter);
        assert!(clicks.remove_all && !clicks.suggest);
        let (_, clicks, _) = draw(drilled, 0.1, vec![ax_click(suggest)], &mut diameter);
        assert!(clicks.suggest && !clicks.remove_all);
        // „Loch setzen“ schaltet den Modus (auch mit offener Vorschau; nicht mit Lage-Vorschau);
        // freigegeben hat der Knopf eine andere Id als gesperrt
        let _ = place;
        let (out, ..) = draw(HolesState { preview: true, ..drilled }, 0.1, vec![], &mut diameter);
        let (place, _, off) = ax_node(&out, tr!("Place Hole"));
        assert!(!off);
        let (_, clicks, _) = draw(HolesState { preview: true, ..drilled }, 0.5, vec![ax_click(place)], &mut diameter);
        assert!(clicks.tool && !clicks.suggest);
        let (out, clicks, _) = draw(HolesState { placement: true, ..drilled }, 0.5, vec![ax_click(place)], &mut diameter);
        assert!(ax_node(&out, tr!("Place Hole")).2 && !clicks.tool);

        // offene Vorschau bzw. laufende Rechnung: vorschlagen und entfernen gesperrt
        for s in [HolesState { preview: true, ..drilled }, HolesState { busy: true, ..drilled }, HolesState { placement: true, ..drilled }] {
            let (out, clicks, _) = draw(s, 0.5, vec![ax_click(remove), ax_click(suggest)], &mut diameter);
            assert!(ax_node(&out, tr!("Suggest Holes")).2 && ax_node(&out, tr!("Remove All")).2, "{s:?}");
            assert_eq!(clicks, HolesClicks::default());
        }
        assert_eq!(diameter, HoleDiameter::default(), "Ø unverändert");
    }

    /// L6: Vorgeschlagener Dateiname – „<Name> mit Löchern.stl“ bzw. „<Name>.stl“, ohne doppelte
    /// Endung.
    #[test]
    fn export_file_name_from_model() {
        let with = tr!(" with holes");
        assert_eq!(export_file_name("cup.stl", 2), format!("cup{with}.stl"));
        assert_eq!(export_file_name("Becher.STL", 1), format!("Becher{with}.stl"));
        assert_eq!(export_file_name("cup.stl", 0), "cup.stl");
        assert_eq!(export_file_name("cup", 0), "cup.stl");
        assert_eq!(export_file_name("part.obj", 0), "part.obj.stl");
        assert_eq!(export_file_name("Ä.stl", 3), format!("Ä{with}.stl"));
        assert_eq!(export_file_name(".stl", 0), format!("{}.stl", tr!("Model")));
        assert_eq!(export_file_name("", 1), format!("{}{with}.stl", tr!("Model")));
        if crate::i18n::language() == crate::i18n::Language::German {
            assert_eq!(export_file_name("cup.stl", 2), "cup mit Löchern.stl");
        }
    }

    /// L6: Der Export-Dialog nennt die Löcher („inkl. 2 Löcher“), ohne Löcher kein Zusatz.
    #[test]
    fn export_title_names_holes() {
        assert_eq!(export_title(0), None);
        let two = export_title(2).unwrap();
        assert!(two.starts_with(tr!("Export Mesh")) && two.contains(&crate::i18n::count(2_usize, tr!("hole"), tr!("holes"))), "{two}");
        assert!(export_note(1).contains(&crate::i18n::count(1_usize, tr!("hole"), tr!("holes"))));
        if crate::i18n::language() == crate::i18n::Language::German {
            assert_eq!(export_note(2), "inkl. 2 Löcher");
        }
    }

    #[test]
    fn light_icons_recolored() {
        let svg = r##"<path fill="#E8ECF2" stroke="#9aa4b2"/><path fill="#4a525e" stroke="#5b9bf0"/>"##;
        assert_eq!(
            recolor_light(svg),
            r##"<path fill="#2a3138" stroke="#4a525e"/><path fill="#c3cad4" stroke="#5b9bf0"/>"##
        );
        let icon = icon!("plate");
        let ImageSource::Bytes { uri, bytes } = icon.source(Theme::Light) else { panic!() };
        assert_eq!(uri, "bytes://ribbon/light/plate.svg");
        let light = std::str::from_utf8(bytes.as_ref()).unwrap();
        assert!(!light.contains("#9aa4b2") && light.contains("#9fb6d8"));
        assert!(std::ptr::eq(light_svg(icon), light_svg(icon)), "gecacht");
    }
}
