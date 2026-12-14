//! mslicer-ai: Wahlmodus „Sichtflächen“ in der 3D-Ansicht.
//!
//! Gestartet über den Chat-Block „Sichtflächen wählen“ (Live-Befehl `pick_visible_faces`), den
//! Assistent-Eintrag „Sichtflächen festlegen“ (Reiter Ausrichten) oder das Kontextmenü der
//! Objekte-Karte. Oben in der Szene steht ein Hinweis mit „Fertig“ und „Abbrechen“; ein Klick auf
//! das Modell markiert bzw. hebt eine Fläche auf ([`FacePick::toggle`]), die Kamera bleibt. Unter
//! dem Zeiger zeigt eine dezente Tönung, welche Fläche ein Klick markieren würde; Objekt-Tooltips
//! entfallen in diesem Modus.
//! „Fertig“ speichert am Modell (mit Verlaufseintrag) und meldet „2 Sichtflächen gewählt (vorne,
//! oben)“ an Claude; „Abbrechen“/Esc lässt alles unverändert.

use egui::{
    Align2, Area, Button, Color32, Context, CornerRadius, Frame, Id, Key, Margin, Order, Rect,
    RichText, Stroke, pos2,
};

use crate::{
    core::{
        App,
        history::ModelAction,
        project::model::ModelId,
        state::Tool,
        visible_faces::{self, FacePick},
    },
    interface::{cards, chat, theme::ACCENT},
};

/// Startet den Modus für `model` (sonst das gewählte bzw. einzige Modell). `tip`: Chat-Block, der
/// ihn ausgelöst hat (zeigt dann den Stand und am Ende das Ergebnis). `false` ohne Modell.
pub fn start(app: &mut App, model: Option<ModelId>, tip: Option<usize>) -> bool {
    cancel(app);
    let index = match model {
        Some(id) => app.project.models.iter().position(|m| m.id == id),
        None => cards::focus_model(app),
    };
    let Some(index) = index else {
        let text = tr!("Add a model first.");
        if let Some(tip) = tip {
            app.assistant_chat.set_tip_answer(tip, None);
        }
        app.assistant_chat.push_system(text);
        return false;
    };
    let model = &app.project.models[index];
    let id = model.id;
    app.state.face_pick = Some(FacePick::new(id, model.visible_faces.clone(), tip));
    app.state.tool = Tool::Select;
    app.state.selected.clear();
    app.state.selected.model_clicked(id, false);
    if let Some(tip) = tip {
        app.assistant_chat.set_tip_answer(tip, Some(tr!("Choosing in the 3D view …").to_owned()));
    }
    true
}

/// Klick in die Szene: Fläche unter dem Zeiger am gewählten Modell markieren bzw. aufheben.
pub fn click(app: &mut App) {
    let (Some(hover), Some(pick)) = (app.state.hovered_geometry, app.state.face_pick.as_mut()) else {
        return;
    };
    if hover.support || hover.model != pick.model {
        return;
    }
    if let Some(model) = app.project.models.iter().find(|m| m.id == hover.model) {
        pick.toggle(&model.mesh, hover.face);
    }
}

/// Vorschau der Fläche unter dem Zeiger (je Frame; rechnet nur bei einer neuen Fläche).
pub fn hover(app: &mut App) {
    let Some(pick) = app.state.face_pick.as_mut() else {
        return;
    };
    let Some(model) = app.project.models.iter().find(|m| m.id == pick.model) else {
        return;
    };
    let face = app.state.hovered_geometry.filter(|h| !h.support && h.model == pick.model).map(|h| h.face);
    pick.set_hover(&model.mesh, face);
}

/// „Abbrechen“/Esc: nichts ändern; der Chat-Block ist wieder offen.
pub fn cancel(app: &mut App) {
    if let Some(pick) = app.state.face_pick.take()
        && let Some(tip) = pick.tip
    {
        app.assistant_chat.set_tip_answer(tip, None);
    }
}

/// „Fertig“: Auswahl am Modell speichern und an Claude melden.
pub fn finish(app: &mut App, ctx: &Context) {
    let Some(pick) = app.state.face_pick.take() else {
        return;
    };
    let Some(model) = app.project.models.iter_mut().find(|m| m.id == pick.model) else {
        if let Some(tip) = pick.tip {
            app.assistant_chat.set_tip_answer(tip, None);
        }
        return;
    };
    let old = std::mem::replace(&mut model.visible_faces, pick.regions);
    let text = visible_faces::summary(&visible_faces::sides(&model.mesh, &model.visible_faces));
    if old != model.visible_faces {
        app.history.track_model(pick.model, ModelAction::VisibleFaces(old));
    }
    app.config.render.visible_faces = true;
    if let Some(tip) = pick.tip {
        app.assistant_chat.set_tip_answer(tip, Some(text.clone()));
    }
    if let Some(live) = app.live.as_mut() {
        live.note(text.clone());
    }
    // als Nachricht an Claude; ohne nutzbaren Chat (oder während eines Laufs) als Systemzeile –
    // das Werkzeug mslicer_visible_faces liest die Auswahl dann direkt
    let sent = chat::usable(app) && !app.assistant_chat.is_busy() && chat::send(app, ctx, &text, true);
    if !sent {
        app.assistant_chat.push_system(text);
    }
}

/// Hinweis oben in der Szene mit „Fertig“ und „Abbrechen“; Esc bricht ab, Enter übernimmt.
pub fn overlay(app: &mut App, ctx: &Context, rect: Rect) {
    let Some(pick) = &app.state.face_pick else {
        return;
    };
    if !app.project.models.iter().any(|m| m.id == pick.model) {
        cancel(app); // Modell gelöscht
        return;
    }
    let count = pick.regions.len();
    let (escape, enter) = ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
    let mut done = enter && !ctx.wants_keyboard_input();
    let mut cancelled = escape;

    let white = Color32::WHITE;
    let grey = Color32::from_gray(170);
    Area::new(Id::new("mslicer_ai_face_pick"))
        .order(Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(pos2(rect.center().x, rect.top() + 12.0))
        .constrain_to(rect)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(22, 27, 33, 235))
                .stroke(Stroke::new(1.0_f32, ACCENT))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let hint = tr!("Click the faces that should look good · Esc cancels");
                        ui.label(RichText::new(hint).size(13.0).color(white));
                        ui.label(RichText::new(format!("{count} {}", tr!("selected"))).size(12.0).color(grey));
                        let fertig = Button::new(RichText::new(tr!("Done")).size(12.5).color(white)).fill(ACCENT);
                        if ui.add(fertig).on_hover_text(tr!("Saves the visible faces and tells Claude.")).clicked() {
                            done = true;
                        }
                        let abbrechen = Button::new(RichText::new(tr!("Cancel")).size(12.5).color(white))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0_f32, grey));
                        if ui.add(abbrechen).clicked() {
                            cancelled = true;
                        }
                    });
                });
        });
    if cancelled {
        cancel(app);
    } else if done {
        finish(app, ctx);
    }
}
