mod logs;
pub mod models;
pub mod notes;
pub mod resin;
pub mod remote_print;
pub mod slice_config;
pub mod sliced;
pub mod supports;
mod viewport;
pub mod workspace;

use egui::{Align2, Area, Context, Frame, Id, Order, Rect, Ui, Window, vec2};

use crate::{
    core::{App, config::ui::UiConfig},
    interface::ribbon::{self, RibbonTab},
};

/// mslicer-ai: Inhalt der einzigen Szene unter dem Menüband.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Scene {
    /// 3D-Ansicht
    #[default]
    Model,
    /// Schichtansicht (nur in Slicen/Drucken und mit Slice-Ergebnis)
    Layers,
}

/// mslicer-ai: früher die Andock-Bereiche (egui_dock). Jetzt nur noch eine Szene, deren Inhalt
/// in den Reitern Slicen/Drucken zwischen 3D und Schichten umgeschaltet wird.
#[derive(Default)]
pub struct Panels {
    /// gewählte Szene in Slicen/Drucken (sonst immer 3D)
    pub scene: Scene,
    /// im nächsten Frame auf den Reiter Slicen wechseln
    goto_slice_tab: bool,
}

impl Panels {
    pub fn new() -> Self {
        Self::default()
    }

    /// Schichtansicht zeigen: Reiter Slicen (falls nicht schon Slicen/Drucken) und Schichten,
    /// sobald ein Slice-Ergebnis vorliegt (vorher 3D).
    pub fn show_layers(&mut self) {
        self.scene = Scene::Layers;
        self.goto_slice_tab = true;
    }

    pub fn reset_ui(&mut self, ui: &mut UiConfig) {
        *self = Self::default();
        let default = UiConfig::default();
        ui.objects_card = default.objects_card;
        ui.result_card = default.result_card;
        ui.assistant_card = default.assistant_card;
        ui.logs = default.logs;
    }
}

fn has_result(app: &App) -> bool {
    app.slice_operation
        .as_ref()
        .is_some_and(|op| op.result().is_some())
}

/// Szene im CentralPanel: 3D oder Schichten, dazu das Protokoll-Fenster.
pub fn scene(app: &mut App, ui: &mut Ui, ctx: &Context) {
    if std::mem::take(&mut app.panels.goto_slice_tab)
        && !matches!(ribbon::active_tab(ctx), RibbonTab::Slice | RibbonTab::Print)
    {
        ribbon::set_active_tab(ctx, RibbonTab::Slice);
    }

    let switchable = matches!(ribbon::active_tab(ctx), RibbonTab::Slice | RibbonTab::Print);
    let result = has_result(app);
    let layers = switchable && result && app.panels.scene == Scene::Layers;
    let rect = ui.max_rect();

    if layers {
        sliced::ui(app, ui, ctx);
    } else {
        viewport::ui(app, ui, ctx);
    }

    if switchable {
        scene_switch(app, ctx, rect, result);
    }

    logs_window(app, ctx);
}

/// Segment-Umschalter „3D | Schichten“ oben mittig über der Szene.
fn scene_switch(app: &mut App, ctx: &Context, rect: Rect, result: bool) {
    let current = if result { app.panels.scene } else { Scene::Model };
    Area::new(Id::new("mslicer_ai_scene_switch"))
        .order(Order::Foreground)
        .fixed_pos(rect.center_top() + vec2(0.0, 8.0))
        .pivot(Align2::CENTER_TOP)
        .show(ctx, |ui| {
            Frame::popup(ui.style()).inner_margin(2.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // gewähltes Segment: weiße, kräftige Schrift auf blauem Grund
                    let text = |on: bool, s: &str| {
                        let t = egui::RichText::new(s);
                        if on { t.strong().color(egui::Color32::WHITE) } else { t }
                    };
                    let model = current == Scene::Model;
                    ui.selectable_label(model, text(model, "3D"))
                        .clicked()
                        .then(|| app.panels.scene = Scene::Model);
                    ui.add_enabled_ui(result, |ui| {
                        let layers = current == Scene::Layers;
                        ui.selectable_label(layers, text(layers, tr!("Layers")))
                            .on_disabled_hover_text(tr!("Slice first to see the layers."))
                            .clicked()
                            .then(|| app.panels.scene = Scene::Layers);
                    });
                });
            });
        });
}

/// Protokoll als Fenster (Ansicht › Fenster › Bereiche).
fn logs_window(app: &mut App, ctx: &Context) {
    if !app.config.ui.logs {
        return;
    }
    let mut open = true;
    Window::new(tr!("Log"))
        .open(&mut open)
        .collapsible(true)
        .resizable(true)
        .default_size(vec2(560.0, 320.0))
        .show(ctx, |ui| logs::ui(app, ui, ctx));
    (!open).then(|| app.config.ui.logs = false);
}
