use egui::Ui;
use egui_phosphor::regular::{CURSOR_TEXT, EYE, EYE_SLASH, SELECTION, TRASH};

use crate::{
    core::{
        App,
        history::{Action, ModelAction},
        project::{CollectionId, RenameState},
    },
    interface::{keybinds::Keybind, panels::models::shortcut},
};

pub fn collection_properties(app: &mut App, ui: &mut Ui, id: CollectionId) {
    ui.horizontal_wrapped(|ui| {
        let kb = &app.config.keybinds;
        if shortcut(
            kb,
            ui.button(cat!(CURSOR_TEXT, tr!(" Rename"))),
            Keybind::Rename,
        ) && let Some(collection) = app.project.collection(id)
        {
            collection.rename = RenameState::Starting;
        }

        if shortcut(kb, ui.button(cat!(TRASH, tr!(" Delete"))), Keybind::Delete) {
            app.state.selected.clear();

            for model in app.project.models.iter_mut() {
                if model.collection == Some(id) {
                    app.history
                        .track_model(model.id, ModelAction::Collection(Some(id)));
                    model.collection = None;
                }
            }

            if let Some(index) = app.project.collections.iter().position(|x| x.id == id) {
                let collection = app.project.collections.remove(index);
                app.history
                    .track(Action::CollectionRemoved { index, collection });
            }
        }

        let hidden = (app.project.models.iter())
            .find(|x| x.collection == Some(id))
            .map(|x| x.hidden)
            .unwrap_or_default();
        let text = if hidden {
            cat!(EYE, tr!(" Show All"))
        } else {
            cat!(EYE_SLASH, tr!(" Hide All"))
        };
        if shortcut(kb, ui.button(text), Keybind::Hide) {
            (app.project.models.iter_mut())
                .filter(|x| x.collection == Some(id))
                .for_each(|m| m.hidden = !hidden);
        }

        if shortcut(
            kb,
            ui.button(cat!(SELECTION, tr!(" Select Models"))),
            Keybind::Select,
        ) {
            (app.project.models.iter())
                .filter(|x| x.collection == Some(id))
                .for_each(|x| app.state.selected.select_model(x.id));
        }
    });
}
