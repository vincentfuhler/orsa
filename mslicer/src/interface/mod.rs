use std::mem;

use egui::{CentralPanel, Context, Frame};

use crate::core::App;

pub mod cards;
pub mod components;
pub mod elements;
pub mod flyouts;
pub mod keybinds;
pub mod panels;
pub mod popup;
pub mod ribbon;
pub mod settings;
pub mod shortcuts;
pub mod theme;
pub mod tools;

pub fn ui(app: &mut App, ctx: &Context) {
    elements::ui(app, ctx);

    if mem::take(&mut app.state.queue_reset_ui) {
        app.panels.reset_ui(&mut app.config.ui);
    }
    // mslicer-ai: keine Andock-Reiter mehr – eine Szene (3D oder Schichten)
    CentralPanel::default()
        .frame(Frame::NONE)
        .show(ctx, |ui| panels::scene(app, ui, ctx));
}
