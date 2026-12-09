use egui::Response;

use crate::{
    core::{App, history::Action},
    interface::keybinds::{Keybind, Keybinds},
};

mod collection;
pub mod model;

pub use collection::collection_properties;

fn shortcut(keybinds: &Keybinds, response: Response, keybind: Keybind) -> bool {
    let ctx = response.ctx.clone();

    let response = response.on_hover_ui(|ui| {
        let shortcut = &keybinds.get(keybind);
        ui.label(format!("Shortcut: {}", ctx.format_shortcut(shortcut)));
    });

    response.clicked() || keybinds.consume(&ctx, keybind)
}

/// mslicer-ai: alle gewählten Modelle duplizieren (Menüband und Tastenkürzel).
pub fn duplicate_selected(app: &mut App) {
    let ids = app.state.selected.selected_models().collect::<Vec<_>>();
    for id in ids {
        if let Some(model) = app.project.models.iter().find(|x| x.id == id) {
            let new = model.clone();
            app.history.track(Action::ModelAdded { id: new.id });
            app.project.models.push(new);
        }
    }
}
