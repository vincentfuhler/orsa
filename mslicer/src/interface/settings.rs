//! mslicer-ai: Fenster „Einstellungen“ für App-weite Einstellungen (Design, Sprache,
//! Darstellung, Kamera, Tastenkürzel, Updates …). Ersetzt den Dock-Bereich „Arbeitsbereich“.
//! Öffnen über das Zahnrad in der Titelzeile oder ⌘, (Strg+, unter Windows/Linux).

use egui::{Context, Id, Key, KeyboardShortcut, Modifiers, ScrollArea, Window};

use crate::{core::App, interface::panels::{remote_print, workspace}};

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
                ui.heading(tr!("Remote Print"));
                remote_print::network_settings(app, ui, ctx);
            });
        });
    ctx.data_mut(|d| d.insert_temp(Id::new(OPEN_ID), open));
}
