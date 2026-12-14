//! mslicer-ai: Hinweise des Assistenten in der 3D-Ansicht.
//!
//! - Markierungen (Live-Rolle `marker`, z. B. Inseln ohne Halt): kleine Punkte statt Objekten,
//!   ausblendbar unter Ansicht › Darstellung › Markierungen; Name beim Überfahren.
//! - Lage-Vorschau: Schild „Vorschau“ über dem Modell und eine Leiste mit „Übernehmen“ und
//!   „Verwerfen“ (die Vorschau selbst zeichnet die Modell-Pipeline gelb getönt).

use egui::{
    Align2, Area, Button, Color32, Context, FontId, Frame, Id, Margin, Order, Painter, Pos2, Rect,
    RichText, Stroke, StrokeKind, Ui, pos2, vec2,
};
use nalgebra::{Matrix4, Vector3};

use crate::{
    core::{App, state::Tool},
    interface::{cards::ASSIST_YELLOW, theme::ACCENT},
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

/// Markierungen als kleine Punkte; `pointer`: Zeigerposition (Name beim Überfahren).
pub fn markers(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>, pointer: Option<Pos2>) {
    let Some(live) = app.live.as_ref() else { return };
    if !app.config.render.markers || !app.config.ui.assistant || live.markers().is_empty() {
        return;
    }
    let painter = painter.with_clip_rect(rect);
    let fill = Color32::from_rgb(222, 60, 60);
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

/// Lage-Vorschau: Schild über dem Modell und Leiste mit „Übernehmen“/„Verwerfen“.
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

    // Leiste unten mittig im freien Bereich (über dem Modus-Hinweis)
    let free = crate::interface::cards::free_area(app, rect);
    let lift = if app.state.tool != Tool::Select { 52.0 } else { 0.0 };
    let pos = pos2(free.center().x, rect.bottom() - 16.0 - lift);
    let mut clicked = None;
    Area::new(Id::new("mslicer_ai_orient_preview"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .pivot(Align2::CENTER_BOTTOM)
        .constrain_to(rect)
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
                        let apply = Button::new(RichText::new(tr!("Apply")).color(Color32::WHITE)).fill(ACCENT);
                        if ui.add(apply).on_hover_text(tr!("Rotate the model into this placement and lay it on the build plate (undo with ⌘Z)")).clicked() {
                            clicked = Some(true);
                        }
                        if ui.button(tr!("Discard")).on_hover_text(tr!("Keep the model as it was")).clicked() {
                            clicked = Some(false);
                        }
                    });
                });
        });

    let Some(apply) = clicked else { return };
    let choice = if apply { tr!("Apply") } else { tr!("Discard") };
    let message = format!("{choice} ({}: {})", tr!("Suggestion"), tr!("Suggested placement – preview"));
    let result = if apply { live::apply_preview(app) } else { live::discard_preview(app) };
    if let Err(err) = result {
        tracing::warn!("Lage-Vorschau: {err}");
        return;
    }
    // Rückmeldung an Claude im eingebauten Chat (wie ein Klick auf die Antwort im Chat)
    let own_chat = app.live.as_ref().and_then(|l| l.owner()).is_some_and(|o| o.starts_with(CHAT_CLIENT_PREFIX));
    if own_chat && live::blocked(app).is_none() && app.assistant_chat.can_send() && !app.assistant_chat.is_busy() {
        let _ = app.assistant_chat.send_with(&message, true);
    }
}
