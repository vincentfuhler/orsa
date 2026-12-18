//! mslicer-ai: Hinweise des Assistenten in der 3D-Ansicht.
//!
//! - Markierungen (Live-Rolle `marker`, z. B. Inseln ohne Halt): kleine Punkte statt Objekten,
//!   ausblendbar unter Ansicht › Darstellung › Markierungen; Name beim Überfahren.
//! - Lage-Vorschau: Schild „Vorschau“ über dem Modell; „Übernehmen“ und „Verwerfen“ im Fuß der
//!   Ergebnis-Karte (ohne Karte als Leiste unten), die Vorschau selbst zeichnet die
//!   Modell-Pipeline gelb getönt.

use egui::{
    Align2, Area, Button, Color32, Context, FontId, Frame, Id, Margin, Order, Painter, Pos2, Rect,
    RichText, Stroke, StrokeKind, Ui, pos2, vec2,
};
use nalgebra::{Matrix4, Vector3};

use crate::{
    core::{App, state::Tool},
    interface::{cards::ASSIST_YELLOW, chat, theme::ACCENT},
    system::live::{self, CHAT_CLIENT_PREFIX},
};

/// Bildschirmpunkt eines Raumpunkts (`None` hinter der Kamera).
fn project(vp: &Matrix4<f32>, rect: Rect, p: Vector3<f32>) -> Option<Pos2> {
    let c = vp * p.push(1.0);
    if c.w <= 1e-4 || !c.iter().all(|x| x.is_finite()) {
        return None;
    }
    let ndc = c.xy() / c.w;
    Some(pos2(
        rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(),
        rect.min.y + (0.5 - ndc.y * 0.5) * rect.height(),
    ))
}

/// Farbe der Markierungen (Inseln ohne Halt): helles Rot mit weißem Ring. Das Risiko-Rot des
/// Overlays ist bewusst ein anderes (tiefes Karmin, `render::workspace::model::RISK_RED`).
pub(crate) const ISLAND_MARKER: Color32 = Color32::from_rgb(222, 60, 60);

/// Markierungen als kleine Punkte; `pointer`: Zeigerposition (Name beim Überfahren).
pub fn markers(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>, pointer: Option<Pos2>) {
    let Some(live) = app.live.as_ref() else { return };
    if !app.config.render.markers || !app.config.ui.assistant || live.markers().is_empty() {
        return;
    }
    let painter = painter.with_clip_rect(rect);
    let fill = ISLAND_MARKER;
    let ring = Stroke::new(1.5_f32, Color32::from_white_alpha(230));
    let mut hovered = None;
    for group in live.markers() {
        for &p in &group.points {
            let Some(pos) = project(vp, rect, p) else { continue };
            painter.circle(pos, 4.0, fill, ring);
            if pointer.is_some_and(|ptr| ptr.distance(pos) <= 7.0) {
                hovered = Some((pos, group.name.as_str()));
            }
        }
    }
    if let Some((pos, name)) = hovered {
        label(&painter, pos + vec2(0.0, -10.0), name, Color32::from_rgba_unmultiplied(22, 27, 33, 230), fill);
    }
}

/// Kleines Schild mit Text, unten mittig an `anchor`.
fn label(painter: &Painter, anchor: Pos2, text: &str, bg: Color32, edge: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(11.5), Color32::WHITE);
    let pad = vec2(7.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let rect = Rect::from_min_size(pos2(anchor.x - size.x / 2.0, anchor.y - size.y), size);
    painter.rect_filled(rect, 3.0, bg);
    painter.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
    painter.galley(rect.min + pad, galley, Color32::WHITE);
}

/// Lage-Vorschau: Schild über dem Modell; ohne Ergebnis-Karte dazu die Leiste mit „Übernehmen“/„Verwerfen“.
pub fn orient_preview(app: &mut App, ctx: &Context, ui: &Ui, rect: Rect, vp: &Matrix4<f32>) {
    let Some(preview) = app.live.as_ref().and_then(|l| l.preview()).cloned() else { return };
    if !app.config.ui.assistant {
        return;
    }

    // Schild „Vorschau“ über der höchsten Stelle der Vorschau
    let (min, max) = (preview.bounds.min, preview.bounds.max);
    let corners = (0..8).map(|i| {
        Vector3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        )
    });
    let points: Vec<Pos2> = corners.filter_map(|c| project(vp, rect, c)).collect();
    if points.len() == 8 {
        let top = points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let x = points.iter().map(|p| p.x).sum::<f32>() / 8.0;
        let anchor = pos2(x, (top - 6.0).max(rect.top() + 22.0));
        let painter = ui.painter_at(rect);
        let bg = Color32::from_rgba_unmultiplied(60, 46, 6, 235);
        label(&painter, anchor, &tr!("Preview").to_uppercase(), bg, ASSIST_YELLOW);
    }

    // Übernehmen/Verwerfen stehen im Fuß der Ergebnis-Karte (überdecken so nie eine Karte); nur
    // ohne Ergebnis-Karte als Leiste unten mittig im freien Bereich (über dem Modus-Hinweis)
    if app.config.ui.result_card {
        return;
    }
    let free = crate::interface::cards::free_area(app, rect);
    let lift = if app.state.tool != Tool::Select { 52.0 } else { 0.0 };
    let pos = pos2(free.center().x, rect.bottom() - 16.0 - lift);
    let mut clicked = None;
    Area::new(Id::new("mslicer_ai_orient_preview"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .pivot(Align2::CENTER_BOTTOM)
        .constrain_to(free)
        .show(ctx, |ui| {
            Frame::popup(ui.style())
                .stroke(Stroke::new(1.0_f32, ASSIST_YELLOW))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr!("Suggested placement – preview")).strong());
                        if let Some(r) = preview.rotation_deg {
                            ui.label(RichText::new(crate::interface::cards::deg3(r)).weak());
                        }
                        ui.add_space(8.0);
                        clicked = preview_buttons(ui, None);
                    });
                });
        });
    if let Some(apply) = clicked {
        resolve(app, apply);
    }
}

/// P1: feste Ids (nicht aus der Lage in Karte bzw. Leiste), Klick erst, wenn die Knöpfe schon
/// [`chat::ARM_DELAY`] lang zu sehen sind; jeder Klick steht mit Herkunft im Log.
pub(crate) fn preview_buttons(ui: &mut Ui, width: Option<f32>) -> Option<bool> {
    let gap = ui.spacing().item_spacing.x;
    let size = width.map(|w| vec2((w - gap) / 2.0, 28.0)).unwrap_or(vec2(0.0, 0.0));
    let mut clicked = None;
    chat::keyed(ui, "orsa_preview_buttons", |ui| {
        ui.horizontal(|ui| {
            let apply = Button::new(RichText::new(tr!("Apply")).color(Color32::WHITE)).fill(ACCENT).min_size(size);
            let resp = ui.add(apply).on_hover_text(tr!("Rotate the model into this placement and lay it on the build plate (undo with ⌘Z)"));
            if let Some(origin) = chat::armed_click(ui, &resp, "Apply orientation preview") {
                tracing::info!("Apply orientation preview via button ({origin})");
                clicked = Some(true);
            }
            let resp = ui.add(Button::new(tr!("Discard")).min_size(size)).on_hover_text(tr!("Keep the model as it was"));
            if let Some(origin) = chat::armed_click(ui, &resp, "Discard orientation preview") {
                tracing::info!("Discard orientation preview via button ({origin})");
                clicked = Some(false);
            }
        });
    });
    clicked
}

/// Bezeichnung der Lage in der Vorschau aus der Karte des Assistenten („Lage A · 43° / …“ →
/// „Lage A“), falls vorhanden.
pub(crate) fn preview_label(app: &App) -> Option<String> {
    let card = app.live.as_ref()?.card("orient", app)?;
    let block = card.blocks.iter().find(|b| b.active)?;
    let name = block.head.split(" · ").next()?.trim();
    (!name.is_empty() && name.chars().count() <= 24).then(|| name.to_owned())
}

/// Nachricht an Claude zur Entscheidung über die Vorschau: „Lage A übernommen“ bzw.
/// „Lage A verworfen“ (ohne Bezeichnung „Lage übernommen“ bzw. „Vorschlag verworfen“).
/// Vor dem Übernehmen/Verwerfen bilden (Verwerfen stellt die Karten davor wieder her).
pub(crate) fn preview_message(app: &App, apply: bool) -> String {
    match (preview_label(app), apply) {
        (Some(name), true) => tr!("{} applied").replace("{}", &name),
        (Some(name), false) => tr!("{} discarded").replace("{}", &name),
        (None, true) => tr!("Placement applied").to_owned(),
        (None, false) => tr!("Suggestion discarded").to_owned(),
    }
}

/// Vorschau übernehmen bzw. verwerfen und im eingebauten Chat an Claude melden.
pub(crate) fn resolve(app: &mut App, apply: bool) {
    let message = preview_message(app, apply);
    let result = if apply { live::apply_preview(app) } else { live::discard_preview(app) };
    if let Err(err) = result {
        tracing::warn!("Orientation preview: {err}");
        return;
    }
    app.assistant_chat.set_preview_outcome(Some(apply));
    // Rückmeldung an Claude im eingebauten Chat (wie ein Klick auf die Antwort im Chat) – auch
    // während Claude noch arbeitet: dann als wartende Nachricht, die Claude beim nächsten
    // Werkzeugaufruf sieht (sonst bot seine Schlussantwort an, was längst geschehen war)
    let own_chat = app.live.as_ref().and_then(|l| l.owner()).is_some_and(|o| o.starts_with(CHAT_CLIENT_PREFIX));
    if own_chat && live::blocked(app).is_none() && app.assistant_chat.can_send() {
        let _ = app.assistant_chat.notify(&message);
    }
}
