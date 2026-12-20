use std::f32::consts::TAU;
use std::{collections::HashMap, path::PathBuf};

use chrono::Utc;
use common::{misc::human_duration, units::Seconds};
use egui::{
    Align, Align2, Button, Color32, Context, FontId, Frame, Grid, Id, Image, Layout, PopupAnchor,
    ProgressBar, RichText, Stroke, StrokeKind, TopBottomPanel, Ui, vec2,
};
use egui_phosphor::regular::{ARROW_SQUARE_IN, HOURGLASS, PUSH_PIN, X};

use crate::{
    core::{
        App,
        config::ui::RecentFile,
        history::{ActionDescription, History},
        project::Collection,
    },
    interface::{
        components::{labeled_separator, link_button},
        ribbon,
        shortcuts::{self, Shortcut},
        theme::ACCENT,
    },
    system::arguments::OpenInto,
};
#[cfg(windows)]
use crate::{interface::popup::confirm_unsaved, system::windows::launch_install};

const LINK_WEBSITE: &str = "https://mslicer.com";
const LINK_ZULIP: &str = "https://mslicer.zulipchat.com";
const LINK_ORSA_SOURCE: &str = "https://github.com/vincentfuhler/orsa";
const LINK_ORSA_ISSUES: &str = "https://github.com/vincentfuhler/orsa/issues";
const LINK_SOURCE_CODE: &str = "https://github.com/connorslade/mslicer";

/// mslicer-ai: Titelzeile (ersetzt die klassische Menüzeile). Enthält nur, was nicht ins
/// Menüband gehört: Datei-Menü (Projekt), Rückgängig/Wiederholen, Projektname,
/// Hintergrundaufgaben, Hilfe, Einstellungen sowie rechts „Slicen“ (aus
/// jedem Reiter erreichbar) mit dem Drucker-Chip links daneben. Alles andere steht im
/// Menüband. Den Assistent-Status zeigt allein der Kopf der Chat-Leiste.
pub fn ui(app: &mut App, ctx: &Context) {
    shortcuts::handle(app, ctx);

    TopBottomPanel::top("top_panel")
        .frame(Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(8, 4)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // ORSA: eigenes Logo, sobald assets/orsa/orsa-256.png vorliegt (build.rs)
                #[cfg(orsa_icon)]
                let logo = egui::include_image!("../../../assets/orsa/orsa-256.png");
                #[cfg(not(orsa_icon))]
                let logo = ribbon::logo(ui);
                ui.add(Image::new(logo).fit_to_exact_size(vec2(20.0, 20.0)));
                ui.label(RichText::new("ORSA").strong().size(14.0))
                    .on_hover_text("Open Resin Slicing Assistant");
                ui.separator();
                file_menu(app, ui, ctx);
                ui.separator();
                history_buttons(app, ui, ctx);
                ui.separator();
                let name = (app.project.path.as_ref())
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tr!("Untitled project").to_owned());
                ui.label(RichText::new(name).weak());

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    slice_button(app, ui, ctx);
                    // ORSA (D3): Drucker-Chip links neben „Slicen“, in jedem Reiter
                    crate::interface::printer_select::chip(app, ui);
                    ui.separator();
                    let tip = format!("{} ({})", tr!("Settings"), ctx.format_shortcut(&crate::interface::settings::SHORTCUT));
                    ui.button(egui_phosphor::regular::GEAR_SIX)
                        .on_hover_text(tip)
                        .clicked()
                        .then(|| crate::interface::settings::toggle(ctx));
                    help_menu(app, ui);
                    tasks_button(app, ctx, ui);
                    ui.take_available_width();
                });
            });
        });
}

/// Blauer Knopf „Slicen ⌘R“; ohne Modell oder während des Slicens grau und gesperrt.
fn slice_button(app: &mut App, ui: &mut Ui, ctx: &Context) {
    let enabled = !app.is_slicing() && !app.project.models.is_empty();
    let key = short_shortcut(ctx, &app.config.keybinds.get(shortcuts::SLICE_SHORTCUT.keybind));
    let (text, weak) = if enabled {
        (Color32::WHITE, Color32::from_white_alpha(200))
    } else {
        let c = ui.visuals().weak_text_color();
        (c, c)
    };
    let mut button = Button::new(RichText::new(tr!("Slice")).strong().size(13.0).color(text))
        .shortcut_text(RichText::new(key).size(12.0).color(weak))
        .min_size(vec2(0.0, 24.0));
    if enabled {
        button = button.fill(ACCENT).stroke(Stroke::NONE);
    }
    let mut response = ui.add_enabled(enabled, button);
    // ORSA (D2): ohne bewusst gewählten Drucker
    if let Some(hint) = crate::interface::printer_select::slice_hint(app) {
        response = response.on_hover_text(hint);
    }
    let response = if app.is_slicing() {
        response.on_disabled_hover_text(tr!("Slicing…"))
    } else {
        response.on_disabled_hover_text(tr!("Add a model first."))
    };
    if response.clicked() {
        app.slice();
    }
}

/// Kürzel wie im Menüband: auf macOS „⌘R“ statt „Cmd+R“, sonst „Ctrl+R“.
/// egui nimmt die Symbole nur, wenn die Schrift ⌘ ⌥ ⇧ ⌃ alle enthält; vorhanden ist nur ⌘.
fn short_shortcut(ctx: &Context, shortcut: &egui::KeyboardShortcut) -> String {
    let m = shortcut.modifiers;
    if ctx.os().is_mac() && (m.command || m.mac_cmd) && !(m.ctrl || m.shift || m.alt) {
        format!("⌘{}", shortcut.logical_key.symbol_or_name())
    } else {
        ctx.format_shortcut(shortcut)
    }
}

fn file_menu(app: &mut App, ui: &mut Ui, ctx: &Context) {
    ui.menu_button(tr!("File"), |ui| {
        ui.set_width(190.0);

        labeled_separator(ui, tr!("Project"));
        menu_button((ui, app, ctx), &shortcuts::NEW_PROJECT_SHORTCUT, tr!("New"));
        // mslicer-ai: Öffnen und Speichern stehen im Menüband (Modell › Datei).
        ui.add_enabled_ui(!app.config.ui.recents.is_empty(), |ui| {
            let mut action = None;
            ui.menu_button(tr!("Recent"), |ui| {
                ui.set_width(250.0);
                let recents = &app.config.ui.recents;

                if !recents.pinned.is_empty() {
                    labeled_separator(ui, tr!("Pinned"));
                    (recents.pinned.iter()).for_each(|r| recent_button(ui, &mut action, r));
                }

                if !recents.projects.is_empty() {
                    labeled_separator(ui, tr!("Projects"));
                    (recents.projects.iter()).for_each(|r| recent_button(ui, &mut action, r));
                }

                if !recents.other.is_empty() {
                    labeled_separator(ui, tr!("Other"));
                    (recents.other.iter()).for_each(|r| recent_button(ui, &mut action, r));
                }
            });

            if let Some((action, path)) = action {
                match action {
                    RecentAction::Open => {
                        let mut open = OpenInto::default();
                        open.insert(path.to_path_buf());
                        open.start(app);
                    }
                    RecentAction::Remove => app.config.ui.recents.remove(&path),
                    RecentAction::Pin => app.config.ui.recents.toggle_pin(path),
                }
            }
        });
        ui.add_enabled_ui(app.project.path.is_some(), |ui| {
            menu_button((ui, app, ctx), &shortcuts::SAVE_AS_PROJECT_SHORTCUT, tr!("Save As"))
        });

        labeled_separator(ui, tr!("Open"));
        menu_button((ui, app, ctx), &shortcuts::IMPORT_SLICED_SHORTCUT, tr!("Load Sliced"));
        menu_button((ui, app, ctx), &shortcuts::LOAD_TEAPOT_SHORTCUT, tr!("Utah Teapot"));

        ui.separator();
        #[cfg(windows)]
        if crate::system::windows::INSTALLER && app.config.portable && ui.button(tr!("Install")).clicked() {
            confirm_unsaved(app, |app| {
                if launch_install().is_ok() {
                    app.config.portable = false;
                    let _ = app.config.save(&app.config_dir);
                    app.state.close_requested = true;
                }
                Vec::new()
            });
        }
        menu_button((ui, app, ctx), &shortcuts::QUIT_SHORTCUT, tr!("Quit"));
    });
}

fn history_buttons(app: &mut App, ui: &mut Ui, ctx: &Context) {
    ui.spacing_mut().item_spacing.x = 0.0;
    let fmt = |app: &App, s: &Shortcut| ctx.format_shortcut(&app.config.keybinds.get(s.keybind));
    let undo_tip = format!("{} ({})", tr!("Undo"), fmt(app, &shortcuts::UNDO_SHORTCUT));
    let redo_tip = format!("{} ({})", tr!("Redo"), fmt(app, &shortcuts::REDO_SHORTCUT));

    let icon = |src| Button::image(Image::new(src).fit_to_exact_size(vec2(16.0, 16.0))).frame_when_inactive(false);
    let undo = ui.add_enabled(app.history.can_undo(), icon(ribbon::undo(ui)));
    if accessible_name(undo, tr!("Undo")).on_hover_text(undo_tip).clicked() {
        (shortcuts::UNDO_SHORTCUT.callback)(app, ctx);
    }
    let redo = ui.add_enabled(app.history.can_redo(), icon(ribbon::redo(ui)));
    if accessible_name(redo, tr!("Redo")).on_hover_text(redo_tip).clicked() {
        (shortcuts::REDO_SHORTCUT.callback)(app, ctx);
    }
    ui.add_enabled_ui(app.history.can_undo() || app.history.can_redo(), |ui| {
        let menu = ui.menu_button(egui_phosphor::regular::CARET_DOWN, |ui| {
            labeled_separator(ui, tr!("History"));
            actions_menu(app, ui);
            ui.separator();
            ui.button(tr!("Clear")).clicked().then(|| app.history.clear());
        });
        accessible_name(menu.response, tr!("History")).on_hover_text(tr!("History"));
    });
    ui.spacing_mut().item_spacing.x = 6.0;
}

/// ORSA: Name für die Bedienungshilfen bei Knöpfen ohne Text (Symbol, Bild): sonst hieße der
/// Knopf nach seinem Symbolzeichen bzw. gar nicht.
fn accessible_name(response: egui::Response, name: &str) -> egui::Response {
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    response
}

fn help_menu(app: &mut App, ui: &mut Ui) {
    ui.menu_button(tr!("Help"), |ui| {
        // ORSA: jeder Eintrag schließt das Menü (sonst bliebe es hinter dem Dialog offen)
        // ORSA-Einträge zuerst; Fehler in ORSA gehören in den ORSA-Tracker, nicht zu mslicer
        let mut chosen = link_button(
            ui,
            tr!("Getting started with ORSA"),
            super::welcome::getting_started_url(),
        );
        // ORSA (Tankreinigung T1): derselbe Dialog wie Werkzeuge › Wartung
        if ui.button(tr!("Clean the Tank with a Grip")).clicked() {
            crate::interface::tank_cleaning::open(app, None);
            chosen = true;
        }
        chosen |= link_button(ui, tr!("ORSA on GitHub"), LINK_ORSA_SOURCE);
        chosen |= link_button(ui, tr!("Report a Problem"), LINK_ORSA_ISSUES);

        ui.separator();
        // Herkunft: ORSA basiert auf mslicer
        ui.label(egui::RichText::new(tr!("Based on mslicer")).weak().small());
        chosen |= link_button(ui, tr!("mslicer Homepage"), LINK_WEBSITE);
        chosen |= link_button(ui, tr!("mslicer Zulip Chat"), LINK_ZULIP);
        chosen |= link_button(ui, tr!("mslicer Source Code"), LINK_SOURCE_CODE);

        ui.separator();
        if ui.button(tr!("About ORSA")).clicked() {
            app.config.ui.about = true;
            chosen = true;
        }
        if chosen {
            ui.close();
        }
    });
}

fn actions_menu(app: &mut App, ui: &mut Ui) {
    ui.set_width(300.0);
    match history_entries(&app.history, ui) {
        Some(HistoryJump::Redo(index)) => {
            ui.close();
            app.history().redo_to(index);
        }
        Some(HistoryJump::Undo(index)) => {
            ui.close();
            app.history().undo_to(index);
        }
        None => {}
    }
}

/// Gewählter Eintrag der Verlaufsliste.
#[derive(Debug, PartialEq)]
enum HistoryJump {
    Redo(usize),
    Undo(usize),
}

/// Verlaufsliste: oben Wiederholbares, unten Rückgängig (neueste zuerst). Jeder Eintrag ist ein
/// gewöhnlicher Knopf (Bedienungshilfen: Rolle Button, Name, Klick-Aktion).
fn history_entries(history: &History, ui: &mut Ui) -> Option<HistoryJump> {
    let entry = |ui: &mut Ui, desc: ActionDescription| {
        let mut response = ui.add(Button::new(&*desc.name));
        if let Some(extra) = desc.extra {
            response = response.on_hover_text(extra);
        }
        response.clicked()
    };

    let mut jump = None;
    for (i, action) in history.future.iter().enumerate() {
        entry(ui, action.description()).then(|| jump = Some(HistoryJump::Redo(i)));
    }
    ui.separator();
    for (i, action) in history.history.iter().enumerate().rev() {
        entry(ui, action.description()).then(|| jump = Some(HistoryJump::Undo(i)));
    }
    jump
}

/// Knopf für Hintergrundaufgaben (Sanduhr bzw. Fortschrittskreis). mslicer-ai: nur sichtbar,
/// solange Aufgaben mit Fortschritt laufen oder gesliced wird; das Aufgabenfenster öffnet nur
/// dann (`config.ui.tasks` merkt sich, ob es aufgeklappt sein soll).
fn tasks_button(app: &mut App, ctx: &Context, ui: &mut Ui) {
    let slicing = (app.slice_operation.as_ref())
        .filter(|_| app.is_slicing())
        .map(|op| op.progress.progress());
    if slicing.is_none() && !app.tasks.any_with_status() {
        return;
    }

    let y = ui.spacing().interact_size.y;
    let (rect, mut response) = ui.allocate_exact_size(vec2(y, y), egui::Sense::click());
    response = response.on_hover_text(tr!("Monitor the progress of async background tasks."));
    app.config.ui.tasks ^= response.clicked();

    let visuals = ui
        .style()
        .interact_selectable(&response, app.config.ui.tasks);
    ui.painter().rect(
        rect,
        visuals.corner_radius,
        visuals.bg_fill,
        visuals.bg_stroke,
        StrokeKind::Outside,
    );

    let (mut sum, mut n) = (slicing.unwrap_or_default(), slicing.is_some() as u32);
    for status in app.tasks.iter().filter_map(|t| t.status()) {
        sum += status.progress;
        n += 1;
    }
    let f = sum / n as f32;
    let f_ease = ctx.animate_value_with_time(ui.id().with("progress"), f, 0.2);
    if f == 0.0 {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            HOURGLASS,
            FontId::default(),
            visuals.text_color(),
        );
    } else {
        let stroke = Stroke::new(2.0_f32, visuals.text_color());
        let points = (0..=10).map(|i| {
            let t = i as f32 / 10.0 * TAU * f_ease;
            rect.center() + vec2(t.cos(), t.sin()) * ((y * 0.75 - stroke.width) / 2.0)
        });
        ui.painter().line(points.collect(), stroke);
    }

    let anchor = PopupAnchor::Position(response.rect.max + vec2(0.0, 4.0));
    egui::Popup::new(Id::new("tasks"), ctx.clone(), anchor, ui.layer_id())
        .open(app.config.ui.tasks)
        .show(|ui| {
            ui.set_width(300.0);
            Grid::new("slice_config")
                .num_columns(2)
                .spacing([40.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    if let Some(progress) = slicing {
                        ui.label(tr!("Slicing…"));
                        ui.add(ProgressBar::new(progress).show_percentage());
                        ui.end_row();
                    }

                    for task in app.tasks.iter() {
                        let Some(status) = task.status() else {
                            continue;
                        };

                        let res1 = ui.label(status.name);
                        let res2 = ui.add(ProgressBar::new(status.progress).show_percentage());
                        if let Some(details) = status.details {
                            res1.on_hover_text(&details);
                            res2.on_hover_text(details);
                        }

                        ui.end_row();
                    }
                });
        });
}

enum RecentAction {
    Open,
    Remove,
    Pin,
}

fn recent_button(ui: &mut Ui, action: &mut Option<(RecentAction, PathBuf)>, file: &RecentFile) {
    let response = ui
        .menu_button(file.name(), |ui| {
            ui.horizontal(|ui| {
                ui.set_width(150.0);

                (ui.button(crate::i18n::tr(ARROW_SQUARE_IN)).on_hover_text(tr!("Open")).clicked())
                    .then(|| *action = Some((RecentAction::Open, file.path.clone())));
                (ui.button(X).on_hover_text(tr!("Remove recent")).clicked())
                    .then(|| *action = Some((RecentAction::Remove, file.path.clone())));
                (ui.button(crate::i18n::tr(PUSH_PIN)).on_hover_text(tr!("Toggle pin")).clicked())
                    .then(|| *action = Some((RecentAction::Pin, file.path.clone())));
            });

            let duration = Utc::now() - file.date;
            let duration = human_duration(Seconds::new(duration.as_seconds_f32()).convert());

            ui.label(format!("Last used {duration} ago"));
        })
        .response;

    (response.clicked()).then(|| *action = Some((RecentAction::Open, file.path.clone())));
}

fn menu_button((ui, app, ctx): (&mut Ui, &mut App, &Context), shortcut: &Shortcut, text: &str) {
    let button = Button::new(text)
        .shortcut_text(ctx.format_shortcut(&app.config.keybinds.get(shortcut.keybind)));
    if ui.add(button).clicked() {
        (shortcut.callback)(app, ctx);
        ui.close();
    }
}

pub fn collect_instances(app: &mut App) {
    let mut instances = HashMap::<_, Vec<_>>::new();
    for model in app.project.models.iter().filter(|x| x.collection.is_none()) {
        instances
            .entry(model.mesh.mesh_id())
            .or_default()
            .push(model.id);
    }

    for (_, v) in instances.iter().filter(|(_, v)| v.len() > 1) {
        let collection = Collection::new_unnamed();
        for model in v {
            if let Some(model) = app.project.model(*model) {
                model.collection = Some(collection.id);
            }
        }
        app.project.collections.push(collection);
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, RawInput, accesskit};
    use nalgebra::Vector2;

    use super::*;
    use crate::core::history::{Action, SliceConfigAction};

    /// Einträge der Verlaufsliste: Knöpfe mit Namen, per AccessKit-Klick auslösbar.
    #[test]
    fn history_entries_are_accessible_buttons() {
        let mut history = History::default();
        let size = |n| Action::SliceConfig(SliceConfigAction::PlatformResolution(Vector2::new(n, n)));
        history.history.push_back(size(1));
        history.history.push_back(Action::SliceConfig(SliceConfigAction::PlatformSize(Default::default())));
        history.future.push_back(size(2));

        let ctx = Context::default();
        ctx.enable_accesskit();
        let frame = |events: Vec<Event>| {
            let mut jump = None;
            let out = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| jump = history_entries(&history, ui));
            });
            (out, jump)
        };
        let (out, jump) = frame(vec![]);
        assert_eq!(jump, None);

        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let button = |label: &str| {
            let (id, node) = nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap_or_else(|| panic!("kein Eintrag „{label}“"));
            assert_eq!(node.role(), accesskit::Role::Button);
            assert!(node.supports_action(accesskit::Action::Click));
            *id
        };
        let undo_size = button(tr!("Changed Platform Size"));
        button(tr!("Changed Platform Resolution"));

        let click = |target| {
            Event::AccessKitActionRequest(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target,
                data: None,
            })
        };
        assert_eq!(frame(vec![click(undo_size)]).1, Some(HistoryJump::Undo(1)));
    }
}
