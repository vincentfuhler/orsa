use std::mem;

use egui::{CentralPanel, Context, Frame};

use crate::core::App;

pub mod calibration;
pub mod cards;
pub mod chat;
pub mod components;
pub mod elements;
pub mod face_pick;
pub mod flyouts;
pub mod glyphs;
pub mod holes;
pub mod integrations;
pub mod keybinds;
pub mod panels;
pub mod popup;
pub mod printer_select;
pub mod ribbon;
pub mod risk_overlay;
pub mod scene_hints;
pub mod settings;
pub mod shortcuts;
pub mod signal;
pub mod tank_cleaning;
pub mod theme;
pub mod tools;
pub mod update_prompt;

pub fn ui(app: &mut App, ctx: &Context) {
    elements::ui(app, ctx);

    // mslicer-ai: „Alles anzeigen“ (nach Import, Projekt laden, neuer Live-Szene) führt die
    // 3D-Ansicht aus, sobald ihre Größe feststeht (`panels::viewport`)
    if mem::take(&mut app.state.queue_reset_ui) {
        app.panels.reset_ui(&mut app.config.ui);
    }
    // mslicer-ai: Chat-Leiste rechts (vor der Szene, damit diese schmaler wird)
    chat::ui(app, ctx);
    // mslicer-ai: keine Andock-Reiter mehr – eine Szene (3D oder Schichten)
    CentralPanel::default()
        .frame(Frame::NONE)
        .show(ctx, |ui| panels::scene(app, ui, ctx));
    // mslicer-ai: Ziehrand der Chat-Leiste nach der Szene, damit er über der 3D-Ansicht liegt
    chat::resize_edge(ctx);
}
