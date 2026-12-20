use std::{mem, path::PathBuf};

use egui::{
    Align, Area, Button, Color32, Context, Event, Grid, Id, Key, Label, LayerId, Layout, Modifiers,
    Order, RichText, Sense, Ui, UiBuilder, Widget, WidgetInfo, WidgetText, WidgetType, Window, vec2,
};
use egui_phosphor::regular::X;
use remote_print::manager::RemotePrintManager;

use crate::{
    app_ref_type,
    core::{
        App, config::Config, history::History, is_slicing, project::Project, slice::SliceOperation,
        state::UiState,
    },
    interface::panels::Panels,
    render::camera::Camera,
    task::{Task, TaskApp, TaskManager},
};

type UiFunction = dyn FnMut(&mut PopupApp, &mut Ui) -> bool;

#[derive(Default)]
pub struct PopupManager {
    popups: Vec<Popup>,
}

app_ref_type!(PopupManager, popup);

pub struct Popup {
    title: String,
    id: Id,
    ui: Box<UiFunction>,

    close_button: bool,
    height: Option<f32>,
    /// ORSA: rechts in der Kartenspalte statt in der Mitte (Szene bleibt sichtbar), verschiebbar
    right: bool,
}

/// ORSA: Merkt die 3D-Ansicht des Frames (für Dialoge in der Kartenspalte, [`Popup::at_right`]).
pub fn set_viewport_rect(ctx: &Context, rect: egui::Rect) {
    ctx.data_mut(|d| d.insert_temp(viewport_id(), rect));
}

fn viewport_id() -> Id {
    Id::new("orsa_popup_viewport_rect")
}

pub struct PopupApp<'a> {
    pub config_dir: &'a mut PathBuf,
    pub panels: &'a mut Panels,
    pub tasks: &'a mut TaskManager,
    pub remote_print: &'a mut RemotePrintManager,
    pub slice_operation: &'a mut Option<SliceOperation>,
    pub camera: &'a mut Camera,
    pub state: &'a mut UiState,
    pub config: &'a mut Config,
    pub project: &'a mut Project,
    pub history: &'a mut History,
}

#[allow(dead_code)]
pub enum PopupIcon {
    Info,
    Warning,
    Error,
    Success,
}

impl PopupManager {
    pub fn open(&mut self, popup: Popup) {
        if self.popups.iter().any(|x| x.id == popup.id) {
            return;
        }

        self.popups.push(popup);
    }
}

impl<'a> PopupManagerRef<'a> {
    pub fn render(&mut self, ctx: &Context) {
        // ORSA: beim Belegen eines Kürzels gehören Esc/Return dem Kürzel-Editor
        let keys = !self.app.config.keybinds.is_editing();
        let this = &mut self.app.popup;
        let mut app = PopupApp {
            config_dir: &mut self.app.config_dir,
            panels: &mut self.app.panels,
            tasks: &mut self.app.tasks,
            remote_print: &mut self.app.remote_print,
            slice_operation: &mut self.app.slice_operation,
            camera: &mut self.app.camera,
            state: &mut self.app.state,
            config: &mut self.app.config,
            project: &mut self.app.project,
            history: &mut self.app.history,
        };
        this.show(ctx, &mut app, keys);
    }
}

/// ORSA: Return im obersten Dialog – [`dialog_button`] mit `primary` löst damit aus (gilt nur
/// während der Inhalt dieses Dialogs gezeichnet wird).
fn confirm_id() -> Id {
    Id::new("orsa_popup_confirm")
}

impl PopupManager {
    /// Zeichnet alle Dialoge. ORSA: Tastatur für den obersten (zuletzt geöffneten) Dialog, wenn
    /// `keys`: Esc schließt ihn ohne Aktion (= Abbrechen), Return löst die primäre Aktion aus.
    /// Nicht, solange ein Menü oder Aufklapper offen ist (Esc schließt erst den) bzw. – für Return
    /// – ein Widget den Fokus hat (Textfeld; ein fokussierter Knopf reagiert selbst auf Return).
    fn show(&mut self, ctx: &Context, app: &mut PopupApp, keys: bool) {
        let top = self.popups.len().checked_sub(1);
        let keys = keys && top.is_some() && !egui::Popup::is_any_open(ctx);
        let escape = keys && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let confirm = keys
            && !escape
            && !ctx.wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none());

        // ORSA: oberster Dialog modal (Werkzeugfenster mit Schließen-Knopf nicht): darunter
        // nimmt nichts mehr Klicks an, auch nicht über Bedienungshilfen
        let modal = top.filter(|&t| !self.popups[t].close_button);
        if modal.is_some() {
            drop_blocked_accesskit_actions(ctx);
        }
        // AccessKit-Baum in Zeichenreihenfolge (Trefferprüfung der Bedienungshilfen)
        if ctx.plugin_opt::<AccessKitPaintOrder>().is_none() {
            ctx.add_plugin(AccessKitPaintOrder);
        }

        let mut i = 0;
        let mut close = false;
        while i < self.popups.len() {
            let popup = &mut self.popups[i];
            let is_top = Some(i) == top;
            if is_top && confirm {
                ctx.data_mut(|d| d.insert_temp(confirm_id(), true));
            }
            if Some(i) == modal {
                modal_backdrop(ctx, popup.id);
            }
            let size = vec2(400.0, 0.0);
            // Titel als Fenstername: Bedienungshilfen nennen den Dialog (die Titelzeile bleibt aus)
            let window = Window::new(popup.title.clone())
                .id(popup.id)
                .title_bar(false)
                .resizable(false)
                .default_size(size);
            // ORSA (K1-1): rechts oben in der Kartenspalte der 3D-Ansicht, die Platte bleibt frei
            let window = if popup.right {
                let area = ctx.data(|d| d.get_temp::<egui::Rect>(viewport_id())).unwrap_or(ctx.content_rect());
                let margin = crate::interface::cards::MARGIN;
                window.pivot(egui::Align2::RIGHT_TOP).default_pos(area.right_top() + vec2(-margin, margin))
            } else {
                window.default_pos((ctx.content_rect().size() - size).to_pos2() / 2.0)
            };
            window
                .show(ctx, |ui| {
                    if let Some(height) = popup.height {
                        ui.set_height(height);
                    }

                    let title = ui.vertical_centered(|ui| {
                        ui.heading(popup.title.clone());
                    });

                    if popup.close_button {
                        ui.scope_builder(
                            UiBuilder::new()
                                .max_rect(title.response.rect)
                                .layout(Layout::right_to_left(Align::Center)),
                            |ui| {
                                ui.add_space(4.0);
                                let response = Button::new(X).frame(false).ui(ui);
                                let enabled = response.enabled();
                                response.widget_info(|| {
                                    WidgetInfo::labeled(WidgetType::Button, enabled, tr!("Close"))
                                });
                                close |= response.clicked();
                            },
                        );
                    }

                    ui.separator();
                    close |= (popup.ui)(app, ui);
                });
            ctx.data_mut(|d| d.remove::<bool>(confirm_id()));
            close |= is_top && escape;

            if mem::take(&mut close) {
                self.popups.remove(i);
            } else {
                i += 1;
            }
        }
    }
}

/// ORSA: Ebene des Dialogfensters `id` (Fenster liegen in [`Order::Middle`]).
fn window_layer(id: Id) -> LayerId {
    LayerId::new(Order::Middle, id)
}

/// ORSA: Sperrfläche unter dem modalen Dialog `id`: abgedunkelt über dem ganzen Fenster,
/// fängt Zeiger-Eingaben ab (auch Klicks ohne vorherige Zeigerbewegung, wie sie Automationen
/// schicken – egui nimmt dann die letzte Zeigerlage, oft über einem Element hinter dem Dialog).
/// Der Dialog liegt als Unterebene direkt darüber; egui beschränkt Fokus und Tab-Reihenfolge auf
/// ihn ([`egui::Memory::set_modal_layer`]).
fn modal_backdrop(ctx: &Context, id: Id) {
    let backdrop = Id::new(("orsa_popup_backdrop", id));
    let rect = ctx.content_rect();
    Area::new(backdrop)
        .order(Order::Middle)
        .fixed_pos(rect.min)
        .movable(false)
        .constrain(false)
        .interactable(true)
        .sense(Sense::hover())
        .show(ctx, |ui| {
            // nur Hover: blockiert die Trefferprüfung darunter, ohne fokussierbar zu sein; für
            // Bedienungshilfen verborgen (kein Knoten über bzw. um die Dialogknöpfe)
            ui.allocate_rect(rect, Sense::hover());
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| node.set_hidden());
            // im dunklen Design deutlich stärker, sonst ist die Abdunklung auf Anthrazit kaum
            // zu sehen (Fensterschatten gehen dort ebenso unter)
            let alpha = if ui.visuals().dark_mode { 140 } else { 70 };
            ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(alpha));
        });
    let layer = LayerId::new(Order::Middle, backdrop);
    ctx.move_to_top(layer);
    ctx.set_sublayer(layer, window_layer(id));
    ctx.memory_mut(|m| m.set_modal_layer(window_layer(id)));
}

/// ORSA (T14a): Ordnet die Kinder der AccessKit-Wurzel nach der Zeichenreihenfolge der Ebenen.
/// egui hängt sie in der Reihenfolge an, in der sie im Frame entstehen – die Dialoge zeichnen
/// zuerst, Leisten und Szene danach. Die Trefferprüfung der Bedienungshilfen (macOS: Element an
/// einer Stelle, dann AXPress) geht die Kinder von hinten durch und landete so auf der Szene bzw.
/// einer Leiste hinter dem Dialog statt auf dessen Knopf.
struct AccessKitPaintOrder;

impl egui::Plugin for AccessKitPaintOrder {
    fn debug_name(&self) -> &'static str {
        "orsa_accesskit_paint_order"
    }

    fn on_end_pass(&mut self, ctx: &Context) {
        uncover_drag_backgrounds(ctx);
        sort_accesskit_root(ctx);
    }
}

/// ORSA (H2): Ziehflächen ohne Klick (z. B. „Ziehen zum Scrollen“ einer ScrollArea) aus der
/// Trefferprüfung der Bedienungshilfen nehmen, wenn sie klickbare Widgets überdecken. egui legt
/// die Ziehfläche einer ScrollArea im AccessKit-Baum hinter den Inhalt; die Trefferprüfung geht
/// die Kinder von hinten durch und fand so – sobald der Inhalt scrollte – die Fläche (ohne
/// AXPress) statt des Knopfs darunter. Die Fläche bleibt im Baum, nur ohne Lage.
fn uncover_drag_backgrounds(ctx: &Context) {
    let covering: Vec<Id> = ctx.viewport(|v| {
        (v.this_pass.widgets.layers())
            .flat_map(|(_, ws)| {
                let clickable: Vec<egui::Pos2> = (ws.iter())
                    .filter(|w| w.sense.senses_click() && w.interact_rect.is_positive())
                    .map(|w| w.interact_rect.center())
                    .collect();
                (ws.iter())
                    .filter(move |w| {
                        let drag_only = w.sense.senses_drag() && !w.sense.senses_click();
                        // nur Widgets mit eigenem AccessKit-Knoten (fokussierbar)
                        drag_only
                            && w.sense.is_focusable()
                            && clickable.iter().any(|&c| w.interact_rect.contains(c))
                    })
                    .map(|w| w.id)
            })
            .collect()
    });
    for id in covering {
        ctx.accesskit_node_builder(id, |node| node.clear_bounds());
    }
}

fn sort_accesskit_root(ctx: &Context) {
    let layers: std::collections::HashMap<u64, LayerId> = ctx.viewport(|v| {
        (v.this_pass.widgets.layers())
            .flat_map(|(layer, ws)| ws.iter().map(move |w| (w.id.value(), *layer)))
            .collect()
    });
    let order: std::collections::HashMap<LayerId, i64> =
        ctx.memory(|m| m.layer_ids().enumerate().map(|(i, l)| (l, i as i64)).collect());
    let key = |node: &egui::accesskit::NodeId| {
        (layers.get(&node.0))
            .map_or((Order::Background, -1), |l| (l.order, order.get(l).copied().unwrap_or(-1)))
    };
    ctx.accesskit_node_builder(egui::accesskit_root_id(), |root| {
        let mut children = root.children().to_vec();
        if !children.is_sorted_by_key(key) {
            children.sort_by_key(key); // stabil: gleiche Ebene behält ihre Reihenfolge
            root.set_children(children);
        }
    });
}

/// ORSA: AccessKit-Aktionen (AXPress usw.) an Elemente unterhalb des modalen Dialogs verwerfen.
/// egui stellt sie allein über die Widget-Id zu, ohne Ebenen zu prüfen; die Ebene eines Ziels
/// steht im vorigen Durchlauf. Muss vor allen übrigen Widgets laufen (Dialoge zeichnen zuerst).
fn drop_blocked_accesskit_actions(ctx: &Context) {
    let any = ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::AccessKitActionRequest(_))));
    if !any {
        return;
    }
    let widgets: Vec<(LayerId, u64)> = ctx.viewport(|v| {
        (v.prev_pass.widgets.layers())
            .flat_map(|(layer, ws)| ws.iter().map(|w| (*layer, w.id.value())))
            .collect()
    });
    let blocked: std::collections::HashSet<u64> = ctx.memory(|m| {
        (widgets.into_iter())
            .filter(|(layer, _)| !m.is_above_modal_layer(*layer))
            .map(|(_, id)| id)
            .collect()
    });
    ctx.input_mut(|i| {
        i.events.retain(|e| match e {
            Event::AccessKitActionRequest(request) => !blocked.contains(&request.target.0),
            _ => true,
        })
    });
}

/// ORSA: Mindesthöhe der Dialogknöpfe (Text senkrecht mittig) – gilt für alle Dialoge mit
/// [`dialog_button`], [`dialog_buttons`] und [`armed_dialog_buttons`].
pub const DIALOG_BUTTON_HEIGHT: f32 = 32.0;

/// ORSA: Knopf eines Dialogs. `primary` = hervorgehobene Aktion: Return im obersten Dialog löst
/// sie aus (siehe [`PopupManager::show`]). `true`, wenn geklickt bzw. ausgelöst.
pub fn dialog_button(ui: &mut Ui, label: &str, primary: bool, min_size: egui::Vec2) -> bool {
    let button = if primary {
        let visuals = &ui.visuals().selection;
        Button::new(RichText::new(label).color(visuals.stroke.color)).fill(visuals.bg_fill)
    } else {
        Button::new(label)
    };
    let min_size = vec2(min_size.x, min_size.y.max(DIALOG_BUTTON_HEIGHT));
    let clicked = ui.add(button.min_size(min_size)).clicked();
    let confirmed = primary
        && ui.ctx().data_mut(|d| d.remove_temp::<bool>(confirm_id())).unwrap_or(false)
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    clicked || confirmed
}

/// ORSA: gleich breite Knopfreihe eines Dialogs; `primary` ist der
/// Index der hervorgehobenen Aktion (Return), Esc schließt den Dialog ohne Aktion.
pub fn dialog_buttons<const N: usize>(
    ui: &mut Ui,
    mut buttons: [(&str, &mut dyn FnMut()); N],
    primary: usize,
) {
    ui.horizontal(move |ui| {
        let spacing = ui.style().spacing.item_spacing.x;
        let count = buttons.len() as f32;
        let size = vec2((ui.available_width() - spacing * (count - 1.0)) / count, 0.0);
        for (i, (label, callback)) in buttons.iter_mut().enumerate() {
            if dialog_button(ui, label, i == primary, size) {
                callback();
            }
        }
    });
}

/// ORSA: Knopfreihe eines Entscheidungsdialogs (Ersetzen?, Zusammenführen?, Einrichten?):
/// Knopf-Ids fest aus `key` ([`crate::interface::chat::keyed`]), ein Klick zählt erst, wenn der
/// Knopf [`crate::interface::chat::ARM_DELAY`] lang zu sehen war
/// ([`crate::interface::chat::armed_click`], `what` benennt ihn im Log), Name für
/// Bedienungshilfen = Beschriftung. Return löst `primary` aus, Esc schließt ohne Aktion.
pub fn armed_dialog_buttons<const N: usize>(
    ui: &mut Ui,
    key: impl std::hash::Hash,
    buttons: [(&str, &str, &mut dyn FnMut()); N],
    primary: usize,
) {
    armed_dialog_buttons_enabled(ui, key, buttons, primary, [true; N]);
}

/// ORSA: wie [`armed_dialog_buttons`], einzelne Knöpfe gesperrt (`enabled[i] == false`: grau,
/// kein Klick, kein Return, für Bedienungshilfen als gesperrt gemeldet).
pub fn armed_dialog_buttons_enabled<const N: usize>(
    ui: &mut Ui,
    key: impl std::hash::Hash,
    mut buttons: [(&str, &str, &mut dyn FnMut()); N],
    primary: usize,
    enabled: [bool; N],
) {
    use crate::interface::chat;
    chat::keyed(ui, key, move |ui| {
        ui.horizontal(move |ui| {
            let spacing = ui.style().spacing.item_spacing.x;
            let count = buttons.len() as f32;
            let size = vec2((ui.available_width() - spacing * (count - 1.0)) / count, 0.0);
            for (i, (label, what, callback)) in buttons.iter_mut().enumerate() {
                let is_primary = i == primary;
                let on = enabled[i];
                let button = if is_primary && on {
                    let visuals = &ui.visuals().selection;
                    Button::new(RichText::new(*label).color(visuals.stroke.color)).fill(visuals.bg_fill)
                } else {
                    Button::new(*label)
                };
                let resp = ui.add_enabled(on, button.min_size(vec2(size.x, DIALOG_BUTTON_HEIGHT)));
                let name = label.to_string();
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, on, &name));
                let clicked = chat::armed_click(ui, &resp, what).is_some();
                let confirmed = is_primary
                    && on
                    && ui.ctx().data_mut(|d| d.remove_temp::<bool>(confirm_id())).unwrap_or(false)
                    && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                if clicked || confirmed {
                    callback();
                }
            }
        });
    });
}

impl Popup {
    fn new_with_id(
        id: Id,
        title: String,
        ui: impl FnMut(&mut PopupApp, &mut Ui) -> bool + 'static,
    ) -> Self {
        Self {
            title,
            id,
            ui: Box::new(ui),
            close_button: false,
            height: None,
            right: false,
        }
    }

    pub fn new(
        title: impl AsRef<str>,
        ui: impl FnMut(&mut PopupApp, &mut Ui) -> bool + 'static,
    ) -> Self {
        Self::new_with_id(
            Id::new(rand::random::<u64>()),
            title.as_ref().to_owned(),
            ui,
        )
    }

    pub fn new_seeded(
        title: impl AsRef<str>,
        ui: impl FnMut(&mut PopupApp, &mut Ui) -> bool + 'static,
    ) -> Self {
        Self::new_with_id(Id::new(title.as_ref()), title.as_ref().to_owned(), ui)
    }

    pub fn simple(title: impl AsRef<str>, icon: PopupIcon, body: impl Into<WidgetText>) -> Self {
        Self::simple_until(title, icon, body, || false)
    }

    /// ORSA: wie [`Self::simple`], schließt sich aber auch von selbst, sobald `done` gilt (z. B.
    /// Hinweis „Warte auf Zugriff …“, bis die Datei offen ist).
    pub fn simple_until(
        title: impl AsRef<str>,
        icon: PopupIcon,
        body: impl Into<WidgetText>,
        done: impl Fn() -> bool + 'static,
    ) -> Self {
        let body = body.into();
        Self::new(title, move |_app, ui| {
            let mut close = false;
            ui.centered_and_justified(|ui| {
                Grid::new(ui.id().with("grid"))
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label(RichText::new(icon.as_char()).size(30.0).color(icon.color()));
                        ui.add(Label::new(body.clone()).wrap());
                    });
                ui.add_space(5.0);
                close = dialog_button(ui, tr!("Close"), true, egui::Vec2::ZERO);
            });
            close || done()
        })
        .height(50.0)
    }

    pub fn close_button(mut self, close_button: bool) -> Self {
        self.close_button = close_button;
        self
    }

    /// ORSA (K1-1): Dialog rechts oben in der Kartenspalte der 3D-Ansicht statt in der Mitte
    /// (bleibt verschiebbar). Eigene Id, damit eine gemerkte Mitte-Lage nicht greift.
    pub fn at_right(mut self) -> Self {
        self.right = true;
        self.id = self.id.with("orsa_right");
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    pub fn open(self, manager: &mut PopupManager) {
        manager.open(self);
    }
}

impl PopupIcon {
    pub fn as_char(&self) -> char {
        match self {
            Self::Info => 'ℹ',
            Self::Warning => '⚠',
            Self::Error => '❌',
            Self::Success => '✔',
        }
    }

    pub fn color(&self) -> egui::Color32 {
        match self {
            Self::Info => Color32::from_rgb(150, 200, 210),
            Self::Warning => Color32::from_rgb(230, 220, 140),
            Self::Error => Color32::from_rgb(200, 90, 90),
            Self::Success => Color32::from_rgb(140, 230, 140),
        }
    }
}

impl<'a> PopupApp<'a> {
    // i know, i know…
    pub fn is_slicing(&self) -> bool {
        is_slicing(self.slice_operation)
    }
}

// what r we even doing at this point...
#[allow(unused)]
pub struct ConfirmUnsavedApp<'a> {
    pub config_dir: &'a mut PathBuf, // only used on windows
    pub config: &'a mut Config,
    pub project: &'a mut Project,
    pub history: &'a mut History,
    pub state: &'a mut UiState,
}

impl<'a> ConfirmUnsavedApp<'a> {
    pub fn from_app(app: &'a mut App) -> Self {
        Self {
            config_dir: &mut app.config_dir,
            config: &mut app.config,
            project: &mut app.project,
            history: &mut app.history,
            state: &mut app.state,
        }
    }

    pub fn from_popup_app(app: &'a mut PopupApp) -> Self {
        Self {
            config_dir: &mut app.config_dir,
            config: &mut app.config,
            project: &mut app.project,
            history: &mut app.history,
            state: &mut app.state,
        }
    }

    pub fn from_task_app(app: &'a mut TaskApp) -> Self {
        Self {
            config_dir: &mut app.config_dir,
            config: &mut app.config,
            project: &mut app.project,
            history: &mut app.history,
            state: &mut app.state,
        }
    }
}

// todo: add dirty flag to history
pub fn confirm_unsaved(
    app: &mut App,
    mut callback: impl FnMut(&mut ConfirmUnsavedApp) -> Vec<Box<dyn Task>> + 'static,
) {
    if app.project.models.is_empty() {
        let tasks = callback(&mut ConfirmUnsavedApp::from_app(app));
        app.tasks.extend_boxed(tasks);
        return;
    }

    let mut callback = Some(callback);
    app.popup
        .open(Popup::new_seeded(tr!("Unsaved Changes"), move |app, ui| {
            ui.add_space(8.0);
            ui.label(if app.project.path.is_some() {
                tr!("Do you want to save the changes made to this project?")
            } else {
                tr!("Do you want to save this project?")
            });
            ui.add_space(8.0);

            let (mut cancel, mut dont_save, mut save) = (false, false, false);
            dialog_buttons(
                ui,
                [
                    (tr!("Cancel"), &mut || cancel = true),
                    (tr!("Don't Save"), &mut || dont_save = true),
                    (tr!("Save"), &mut || save = true),
                ],
                2,
            );

            if save && let Some(mut callback) = callback.take() {
                app.tasks.add_boxed(
                    app.project
                        .save(move |app| callback(&mut ConfirmUnsavedApp::from_task_app(app))),
                );
            } else if dont_save && let Some(mut callback) = callback.take() {
                let tasks = callback(&mut ConfirmUnsavedApp::from_popup_app(app));
                app.tasks.extend_boxed(tasks);
            }

            cancel || dont_save || save
        }));
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use egui::{Event, RawInput, Rect, accesskit};
    use remote_print::manager::RemotePrintManager;

    use super::*;

    /// Teile für [`PopupApp`] (ohne Fenster und GPU).
    #[derive(Default)]
    struct Parts {
        config_dir: PathBuf,
        panels: Panels,
        tasks: Option<TaskManager>,
        remote_print: RemotePrintManager,
        slice_operation: Option<SliceOperation>,
        camera: Camera,
        state: UiState,
        config: Config,
        project: Project,
        history: History,
    }

    struct Harness {
        ctx: Context,
        parts: Parts,
        popups: PopupManager,
        /// Klicks auf den Aufklapper „Details“ einer Karte hinter den Dialogen
        details: u32,
        /// Klicks auf die Szene (ganze Mittelfläche, ohne Namen – wie die 3D-Ansicht)
        scene: u32,
    }

    /// Antworten eines Testdialogs: welche Knöpfe ausgelöst wurden.
    #[derive(Clone, Default)]
    struct Log(Rc<Cell<(u32, u32)>>);

    impl Harness {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let parts = Parts { tasks: Some(TaskManager::new()), ..Default::default() };
            Self { ctx, parts, popups: PopupManager::default(), details: 0, scene: 0 }
        }

        /// Dialog „Cancel | Save“ (Save primär); zählt (Abbrechen, Sichern).
        fn open_dialog(&mut self, title: &str) -> Log {
            let log = Log::default();
            let seen = log.clone();
            self.popups.open(Popup::new(title, move |_app, ui| {
                let (mut cancel, mut save) = (false, false);
                dialog_buttons(
                    ui,
                    [(tr!("Cancel"), &mut || cancel = true), (tr!("Save"), &mut || save = true)],
                    1,
                );
                let (c, s) = seen.0.get();
                seen.0.set((c + cancel as u32, s + save as u32));
                cancel || save
            }));
            log
        }

        fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
            let raw = RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let Self { ctx, parts, popups, details, scene } = self;
            ctx.run(raw, |ctx| {
                let p = &mut *parts;
                let mut app = PopupApp {
                    config_dir: &mut p.config_dir,
                    panels: &mut p.panels,
                    tasks: p.tasks.as_mut().unwrap(),
                    remote_print: &mut p.remote_print,
                    slice_operation: &mut p.slice_operation,
                    camera: &mut p.camera,
                    state: &mut p.state,
                    config: &mut p.config,
                    project: &mut p.project,
                    history: &mut p.history,
                };
                popups.show(ctx, &mut app, true);
                // wie in der App: Dialoge zuerst, dann die Leisten – hier eine Karte mit einem
                // Aufklapper wie `cards::fold` (Fläche mit Auto-Id, Name nur über `widget_info`)
                egui::SidePanel::right("card").exact_width(300.0).show(ctx, |ui| {
                    let (_, resp) = ui.allocate_exact_size(vec2(280.0, 30.0), Sense::click());
                    resp.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, true, "Details"));
                    *details += resp.clicked() as u32;
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    let resp = ui.allocate_rect(ui.max_rect(), Sense::click());
                    *scene += resp.clicked() as u32;
                });
            })
        }

        fn ax_click(&mut self, target: accesskit::NodeId) {
            let click = accesskit::ActionRequest { action: accesskit::Action::Click, target, data: None };
            self.frame(vec![Event::AccessKitActionRequest(click)]);
        }

        /// Klick an `pos` ohne vorherige Zeigerbewegung (wie über Automationen)
        fn click_at(&mut self, pos: egui::Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![button(true), button(false)]);
            self.frame(vec![]);
        }
    }

    fn key(key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    fn nodes(out: &egui::FullOutput) -> Vec<(accesskit::NodeId, accesskit::Node)> {
        out.platform_output.accesskit_update.as_ref().expect("AccessKit an").nodes.clone()
    }

    fn node_by_label(out: &egui::FullOutput, label: &str) -> (accesskit::NodeId, accesskit::Node) {
        nodes(out)
            .into_iter()
            .find(|(_, n)| n.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("kein Knoten „{label}“"))
    }

    #[test]
    fn escape_cancels_the_top_dialog() {
        let mut h = Harness::new();
        let below = h.open_dialog("Below");
        let top = h.open_dialog("Top");
        h.frame(vec![]);
        h.frame(vec![key(Key::Escape)]);
        assert_eq!(h.popups.popups.len(), 1, "nur der oberste Dialog schließt");
        assert_eq!(top.0.get(), (0, 0), "Esc löst keine Aktion aus");
        h.frame(vec![key(Key::Escape)]);
        assert!(h.popups.popups.is_empty());
        assert_eq!(below.0.get(), (0, 0));
    }

    #[test]
    fn return_triggers_the_primary_action_of_the_top_dialog() {
        let mut h = Harness::new();
        let below = h.open_dialog("Below");
        let top = h.open_dialog("Top");
        h.frame(vec![]);
        h.frame(vec![key(Key::Enter)]);
        assert_eq!(top.0.get(), (0, 1), "Return = Sichern");
        assert_eq!(below.0.get(), (0, 0), "untere Dialoge bleiben unberührt");
        assert_eq!(h.popups.popups.len(), 1);
        // ohne Taste passiert nichts
        h.frame(vec![]);
        assert_eq!(below.0.get(), (0, 0));
    }

    #[test]
    fn keys_wait_while_capturing_a_shortcut() {
        let mut h = Harness::new();
        let log = h.open_dialog("Dialog");
        h.frame(vec![]);
        let raw = RawInput { events: vec![key(Key::Escape), key(Key::Enter)], ..Default::default() };
        let Harness { ctx, parts, popups, .. } = &mut h;
        let _ = ctx.run(raw, |ctx| {
            let p = &mut *parts;
            let mut app = PopupApp {
                config_dir: &mut p.config_dir,
                panels: &mut p.panels,
                tasks: p.tasks.as_mut().unwrap(),
                remote_print: &mut p.remote_print,
                slice_operation: &mut p.slice_operation,
                camera: &mut p.camera,
                state: &mut p.state,
                config: &mut p.config,
                project: &mut p.project,
                history: &mut p.history,
            };
            popups.show(ctx, &mut app, false);
        });
        assert_eq!((h.popups.popups.len(), log.0.get()), (1, (0, 0)));
    }

    /// Dialogknöpfe sind für Bedienungshilfen gewöhnliche Knöpfe (Rolle, Name, Klick) und lösen
    /// per AccessKit-Klick aus; der Dialog trägt seinen Titel als Namen.
    #[test]
    fn dialog_buttons_are_accessible() {
        let mut h = Harness::new();
        let log = h.open_dialog("Generate Supports");
        h.frame(vec![]);
        let out = h.frame(vec![]);

        let (_, window) = node_by_label(&out, "Generate Supports");
        assert_eq!(window.role(), accesskit::Role::Window);
        let (cancel, node) = node_by_label(&out, tr!("Cancel"));
        assert_eq!(node.role(), accesskit::Role::Button);
        assert!(node.supports_action(accesskit::Action::Click));
        let (_, save) = node_by_label(&out, tr!("Save"));
        assert_eq!(save.role(), accesskit::Role::Button);

        let click = accesskit::ActionRequest { action: accesskit::Action::Click, target: cancel, data: None };
        h.frame(vec![Event::AccessKitActionRequest(click)]);
        assert_eq!(log.0.get(), (1, 0));
        assert!(h.popups.popups.is_empty());
    }

    /// Meldungen (`Popup::simple`): Return schließt, „Schließen“ ist ein benannter Knopf;
    /// `simple_until` schließt sich selbst.
    #[test]
    fn simple_popups() {
        let mut h = Harness::new();
        h.popups.open(Popup::simple("Info", PopupIcon::Info, "Text"));
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let (_, close) = node_by_label(&out, tr!("Close"));
        assert_eq!(close.role(), accesskit::Role::Button);
        h.frame(vec![key(Key::Enter)]);
        assert!(h.popups.popups.is_empty());

        let done = Rc::new(Cell::new(false));
        let flag = done.clone();
        h.popups.open(Popup::simple_until("Wait", PopupIcon::Info, "…", move || flag.get()));
        h.frame(vec![]);
        assert_eq!(h.popups.popups.len(), 1);
        done.set(true);
        h.frame(vec![]);
        assert!(h.popups.popups.is_empty());
    }

    /// Dialogknöpfe haben eigene Ids (keine Kollision mit Widgets dahinter, etwa „Details“ einer
    /// Karte); AXPress auf einen Dialogknopf ändert nur den Dialog.
    #[test]
    fn dialog_button_ids_are_unique_and_ax_click_only_hits_the_dialog() {
        let mut h = Harness::new();
        let log = h.open_dialog("Generate Supports");
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let ids: Vec<_> = nodes(&out).into_iter().map(|(id, _)| id).collect();
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "jede Id nur einmal im Baum");
        let (details, _) = node_by_label(&out, "Details");
        let (cancel, _) = node_by_label(&out, tr!("Cancel"));
        let (save, _) = node_by_label(&out, tr!("Save"));
        assert!(details != cancel && details != save);

        h.ax_click(save);
        assert_eq!((log.0.get(), h.details), ((0, 1), 0));
        assert!(h.popups.popups.is_empty());
    }

    /// Solange ein Dialog offen ist, lösen weder AXPress noch Mausklicks Elemente dahinter aus;
    /// danach wieder.
    #[test]
    fn open_dialog_blocks_everything_behind_it() {
        let mut h = Harness::new();
        let log = h.open_dialog("Generate Supports");
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let (details, _) = node_by_label(&out, "Details");
        let details_pos = egui::pos2(1280.0 - 150.0, 20.0);

        h.ax_click(details);
        assert_eq!(h.details, 0, "AXPress hinter den Dialog wird verworfen");
        h.click_at(details_pos);
        assert_eq!(h.details, 0, "Mausklick hinter den Dialog trifft die Sperrfläche");
        assert_eq!((h.popups.popups.len(), log.0.get()), (1, (0, 0)));

        // Dialogknopf per Maus geht weiterhin
        let out = h.frame(vec![]);
        let (cancel, _) = node_by_label(&out, tr!("Cancel"));
        let cancel_rect = (h.ctx)
            .viewport(|v| {
                (v.prev_pass.widgets.layers())
                    .flat_map(|(_, ws)| ws.iter())
                    .find(|w| w.id.value() == cancel.0)
                    .map(|w| w.rect)
            })
            .expect("Abbrechen-Knopf");
        h.click_at(cancel_rect.center());
        assert_eq!(log.0.get(), (1, 0));
        assert!(h.popups.popups.is_empty());

        // ohne Dialog wieder bedienbar
        h.ax_click(details);
        h.click_at(details_pos);
        assert_eq!(h.details, 2);
    }

    /// Werkzeugfenster (mit Schließen-Knopf) sperren nichts.
    #[test]
    fn tool_windows_are_not_modal() {
        let mut h = Harness::new();
        h.popups.open(Popup::new("Tool", |_app, ui| {
            ui.label("…");
            false
        }).close_button(true));
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let (details, _) = node_by_label(&out, "Details");
        h.ax_click(details);
        assert_eq!(h.details, 1);
    }

    /// Trefferprüfung wie bei AccessKit (macOS: Element an einer Stelle): Kinder von hinten,
    /// verborgene Teilbäume und namenlose Behälter übersprungen.
    fn hit(out: &egui::FullOutput, p: (f64, f64)) -> Option<accesskit::NodeId> {
        let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit an");
        let map: std::collections::HashMap<_, _> = update.nodes.iter().cloned().collect();
        fn walk(
            map: &std::collections::HashMap<accesskit::NodeId, accesskit::Node>,
            id: accesskit::NodeId,
            p: (f64, f64),
        ) -> Option<accesskit::NodeId> {
            let node = &map[&id];
            if node.is_hidden() {
                return None;
            }
            if let Some(hit) = node.children().iter().rev().find_map(|c| walk(map, *c, p)) {
                return Some(hit);
            }
            let inside = node.bounds().is_some_and(|b| b.x0 <= p.0 && p.0 < b.x1 && b.y0 <= p.1 && p.1 < b.y1);
            (inside && node.role() != accesskit::Role::GenericContainer).then_some(id)
        }
        walk(&map, update.tree.as_ref().unwrap().root, p)
    }

    fn center(node: &accesskit::Node) -> (f64, f64) {
        let b = node.bounds().expect("Lage");
        ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)
    }

    /// T14a: Bedienungshilfen finden an der Stelle eines Dialogknopfs den Knopf (nicht die
    /// Sperrfläche, eine Leiste oder die Szene dahinter); AXPress darauf löst ihn aus, die Szene
    /// bleibt unberührt. Die Sperrfläche ist im Baum verborgen.
    #[test]
    fn dialog_buttons_are_found_by_hit_testing() {
        let mut h = Harness::new();
        let log = h.open_dialog("Generate Supports");
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let (cancel, cancel_node) = node_by_label(&out, tr!("Cancel"));
        let (save, save_node) = node_by_label(&out, tr!("Save"));
        assert_eq!(hit(&out, center(&cancel_node)), Some(cancel));
        assert_eq!(hit(&out, center(&save_node)), Some(save));
        // die Sperrfläche ist für Bedienungshilfen verborgen
        let backdrop = accesskit::NodeId(Id::new(("orsa_popup_backdrop", h.popups.popups[0].id)).value());
        let (_, node) = nodes(&out).into_iter().find(|(id, _)| *id == backdrop).expect("Sperrfläche");
        assert!(node.is_hidden());

        let click = accesskit::ActionRequest { action: accesskit::Action::Click, target: cancel, data: None };
        h.frame(vec![Event::AccessKitActionRequest(click)]);
        assert_eq!((log.0.get(), h.scene, h.details), ((1, 0), 0, 0));
        assert!(h.popups.popups.is_empty());

        // ohne Dialog trifft dieselbe Stelle wieder die Szene
        let out = h.frame(vec![]);
        let scene = hit(&out, center(&cancel_node)).expect("Szene");
        h.ax_click(scene);
        assert_eq!(h.scene, 1);
    }

    /// H2: In einer ScrollArea, deren Inhalt scrollt, findet die Trefferprüfung an der Stelle
    /// eines Knopfs den Knopf – nicht die Ziehfläche („Ziehen zum Scrollen“), die egui im Baum
    /// hinter den Inhalt hängt. Ohne das Plugin landete sie auf der Fläche (ohne AXPress).
    #[test]
    fn buttons_in_scrolling_areas_are_found_by_hit_testing() {
        fn run(ctx: &Context) -> egui::FullOutput {
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                ..Default::default()
            };
            ctx.run(raw, |ctx| {
                egui::SidePanel::right("chat").exact_width(300.0).show(ctx, |ui| {
                    egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                        for i in 0..40 {
                            ui.label(format!("Zeile {i}"));
                        }
                        ui.horizontal(|ui| {
                            let _ = ui.button("Bohren");
                            let _ = ui.button("So lassen");
                        });
                    });
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_rect(ui.max_rect(), Sense::click());
                });
            })
        }
        let ctx = Context::default();
        ctx.enable_accesskit();
        run(&ctx);
        let out = run(&ctx);
        let (bohren, node) = node_by_label(&out, "Bohren");
        let covered = hit(&out, center(&node));
        assert!(covered.is_some_and(|id| id != bohren), "Ausgangslage: Ziehfläche überdeckt den Knopf");

        ctx.add_plugin(AccessKitPaintOrder);
        run(&ctx);
        let out = run(&ctx);
        for label in ["Bohren", "So lassen"] {
            let (id, node) = node_by_label(&out, label);
            assert_eq!(hit(&out, center(&node)), Some(id), "{label}");
            assert!(node.supports_action(accesskit::Action::Click));
        }
        // die Ziehfläche bleibt im Baum, nur ohne Lage
        let area = covered.unwrap();
        let (_, node) = nodes(&out).into_iter().find(|(id, _)| *id == area).expect("Ziehfläche");
        assert!(node.bounds().is_none());
    }
}
