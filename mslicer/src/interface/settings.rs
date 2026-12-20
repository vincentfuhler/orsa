//! mslicer-ai: Fenster „Einstellungen“ für App-weite Einstellungen (Design, Sprache,
//! Darstellung, Kamera, Tastenkürzel, Updates …). Ersetzt den Dock-Bereich „Arbeitsbereich“.
//! Öffnen über das Zahnrad in der Titelzeile oder ⌘, (Strg+, unter Windows/Linux).

use egui::{Context, Id, Key, KeyboardShortcut, Modifiers, ScrollArea, TextEdit, Ui, Window};

use crate::{
    core::App,
    interface::panels::{remote_print, workspace},
};

const OPEN_ID: &str = "mslicer_ai_settings_open";
pub const SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma);

pub fn toggle(ctx: &Context) {
    ctx.data_mut(|d| {
        let open = d.get_temp_mut_or_default::<bool>(Id::new(OPEN_ID));
        *open = !*open;
    });
}

pub fn ui(app: &mut App, ctx: &Context) {
    if ctx.input_mut(|i| i.consume_shortcut(&SHORTCUT)) {
        toggle(ctx);
    }
    let mut open = ctx.data_mut(|d| *d.get_temp_mut_or_default::<bool>(Id::new(OPEN_ID)));
    if !open {
        return;
    }
    Window::new(tr!("Settings"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([420.0, 560.0])
        .show(ctx, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                workspace::ui(app, ui, ctx);
                ui.add_space(8.0);
                ui.heading(tr!("Assistant"));
                assistant_settings(app, ui);
                // ORSA: Fusion/SolidCraft gibt es bisher nur auf macOS (siehe `integrations::SUPPORTED`)
                if integrations::SUPPORTED {
                    ui.add_space(8.0);
                    ui.heading(tr!("Integrations"));
                    crate::interface::integrations::ui(app, ui);
                }
                ui.add_space(8.0);
                ui.heading(tr!("Remote Print"));
                remote_print::network_settings(app, ui, ctx);
            });
        });
    ctx.data_mut(|d| d.insert_temp(Id::new(OPEN_ID), open));
}

/// mslicer-ai: Modell des Chats überschreiben (leer = Standard der Claude-Code-CLI).
fn assistant_settings(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(tr!("Model"));
        let mut text = app.config.ui.assistant_model.clone().unwrap_or_default();
        let resp = ui
            .add(TextEdit::singleline(&mut text).hint_text(tr!("Default")))
            .on_hover_text(tr!(
                "Claude model for the chat, e.g. opus, sonnet or a full model name. Empty = Claude Code default. Takes effect with the next message."
            ));
        if resp.changed() {
            let text = text.trim();
            app.config.ui.assistant_model = (!text.is_empty()).then(|| text.to_string());
        }
    });
}
