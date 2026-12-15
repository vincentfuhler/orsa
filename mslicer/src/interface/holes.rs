//! ORSA: Ablauf- und Belüftungslöcher in der Oberfläche (Bedienkonzept L2, L4, L5).
//!
//! - Szene: Vorschau-Löcher als halbtransparente Zylinder in der Loch-Farbe ([`HOLE_CYAN`]) mit
//!   Pfeil nach außen, Nummer und Plakette „VORSCHAU“; „Zeigen“ eines Lochs (Kamera gleitet hin,
//!   Ring pulsiert). Gezeichnet über der 3D-Ansicht (wie Markierungen und Puls-Ring): so bleiben
//!   die Löcher auch in der Wand bzw. auf der Rückseite sichtbar – die Modell-Pipeline ist
//!   deckend (Tiefe, SSAO, Licht) und hat keinen Durchscheinen-Durchgang.
//! - Aktionen: vorschlagen (ganzes Modell oder eine Zone), Ø vergrößern, Auswahl ändern, bohren,
//!   verwerfen – alles Rechenintensive im Hintergrund (`task::HolePreviewTask`, `task::DrillHoles`).
//!
//! Karten (Vorschau-Karte, Rückmeldung, Liste in der Objekte-Karte): `interface/cards/holes.rs`.

use std::time::{Duration, Instant};

use egui::{Button, Color32, Context, FontId, Painter, Pos2, Rect, RichText, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use holes::{Hole, HolePurpose, ZoneEffect};
use nalgebra::{Matrix4, Vector2, Vector3};

use crate::{
    core::{
        App,
        project::{
            holes::{HoleBusy, PreviewJob, ZoneFilter},
            model::{Model, ModelId},
            supports::ZoneWorld,
        },
        state::UiState,
    },
    interface::{chat, theme::ACCENT},
    task::{DrillHoles, HolePreviewTask},
};

/// Loch-Farbe in der Szene (sRGB): Türkis-Cyan (Farbton ≈ 173°). Keine Signalfarbe (nicht Rot,
/// Gelb, Orange, Grün) und im OkLab-Abstand klar getrennt von Überhang (Oliv), Inseln (helles
/// Rot), Risiko-Overlay (Gelb/Karmin), Stützen (Grau-Grün), Auswahl (Blau) und den Farben der
/// Sichtflächen-Markierung (auch deren Türkis) – siehe Test `hole_color_is_distinct`.
pub const HOLE_CYAN: Color32 = Color32::from_rgb(0, 229, 204);

/// Loch-Farbe für Text und Rahmen in den Karten: im hellen Modus dunkler (Kontrast ≥ 3 : 1 gegen
/// den Kartengrund), im dunklen die Szenen-Farbe.
pub fn hole_color(dark: bool) -> Color32 {
    if dark { HOLE_CYAN } else { Color32::from_rgb(0, 122, 110) }
}

/// So lange steht „Harzfalle behoben – …“ nach dem Bohren (L5: kurz, einmal).
pub const FIXED_NOTE: Duration = Duration::from_secs(10);

/// Zuschlag für „Ø vergrößern“ (mm).
pub const ENLARGE_MM: f32 = 0.5;

// ---------------------------------------------------------------- Texte

/// Zweck in der Oberflächensprache.
pub fn purpose_text(p: HolePurpose) -> &'static str {
    match p {
        HolePurpose::Drain => tr!("Drain"),
        HolePurpose::Vent => tr!("Vent"),
    }
}

/// Seite der Öffnung in Alltagsbegriffen (Weltlage, Z oben, vorne = −Y) aus der Richtung nach
/// außen.
pub fn side_text(outward: Vector3<f32>) -> &'static str {
    let a = outward.abs();
    if a.z >= a.x && a.z >= a.y {
        if outward.z >= 0.0 { crate::i18n::tr_ctx("hole side", "top") } else { crate::i18n::tr_ctx("hole side", "bottom") }
    } else if a.y >= a.x {
        if outward.y <= 0.0 { crate::i18n::tr_ctx("hole side", "front") } else { crate::i18n::tr_ctx("hole side", "back") }
    } else if outward.x >= 0.0 {
        crate::i18n::tr_ctx("hole side", "right")
    } else {
        crate::i18n::tr_ctx("hole side", "left")
    }
}

/// Durchmesser ohne überflüssige Nachkommastelle („3“, „2,5“).
pub fn diameter_text(d: f32) -> String {
    let s = if (d - d.round()).abs() < 0.05 { format!("{d:.0}") } else { format!("{d:.1}") };
    match crate::i18n::language() {
        crate::i18n::Language::German => s.replace('.', ","),
        crate::i18n::Language::English => s,
    }
}

/// Zeile eines Lochs: „1 · Ablauf · Ø 3 mm · unten“ (Weltlage für die Seite).
pub fn hole_line(model: &Model, h: &Hole, index: usize) -> String {
    let w = world(model, h);
    let side = side_text(-Vector3::from(w.dir));
    format!("{} · {} · Ø {} mm · {side}", index + 1, purpose_text(h.purpose), diameter_text(w.diameter_mm))
}

/// Loch in Weltlage.
pub fn world(model: &Model, h: &Hole) -> Hole {
    crate::core::project::holes::to_world(&model.mesh, std::slice::from_ref(h)).remove(0)
}

// ---------------------------------------------------------------- Aktionen

/// Modell mit offener Loch-Vorschau bzw. laufender Loch-Aufgabe (das erste).
pub fn active_model(app: &App) -> Option<usize> {
    app.project.models.iter().position(|m| m.holes.preview.is_some() || m.holes.busy.is_some())
}

/// Löcher vorschlagen (ganzes Modell bzw. die Mulde zu `filter`): im Hintergrund, danach liegt
/// die Vorschau am Modell. Nichts, solange schon etwas läuft.
pub fn suggest(app: &mut App, index: usize, filter: Option<ZoneFilter>) {
    let Some(model) = app.project.models.get_mut(index) else { return };
    if model.holes.busy.is_some() {
        return;
    }
    tracing::info!("Löcher vorschlagen für „{}“ ({filter:?})", model.name);
    let task = HolePreviewTask::new_preview(model, PreviewJob::Suggest(filter));
    app.tasks.add(task);
}

/// „Ø vergrößern“ für den Rest `effect` nach dem Bohren: Vorschau mit denselben Löchern, Ø um
/// [`ENLARGE_MM`] größer (höchstens 8 mm). Ohne zugeordnete Löcher: Vorschlag für die Mulde.
pub fn enlarge(app: &mut App, index: usize, effect: &ZoneEffect) {
    let Some(model) = app.project.models.get_mut(index) else { return };
    if model.holes.busy.is_some() {
        return;
    }
    let max = *holes::DIAMETER_RANGE.end();
    let bigger: Vec<Hole> = (model.holes.list().iter())
        .filter(|h| effect.holes.contains(&h.id))
        .map(|h| Hole { diameter_mm: (h.diameter_mm + ENLARGE_MM).min(max), ..h.clone() })
        .collect();
    if bigger.is_empty() {
        return suggest(app, index, Some(rest_filter(effect)));
    }
    tracing::info!("Ø vergrößern für „{}“: {} Loch/Löcher", model.name, bigger.len());
    let task = HolePreviewTask::new_preview(model, PreviewJob::Holes(bigger));
    app.tasks.add(task);
}

/// Kann „Ø vergrößern“ etwas bewirken (Loch der Zone noch unter 8 mm)?
pub fn can_enlarge(model: &Model, effect: &ZoneEffect) -> bool {
    let max = *holes::DIAMETER_RANGE.end();
    let own: Vec<&Hole> = model.holes.list().iter().filter(|h| effect.holes.contains(&h.id)).collect();
    own.is_empty() || own.iter().any(|h| h.diameter_mm < max - 1e-3)
}

/// Filter für die Rest-Mulde eines Effekts (Art und Wert danach).
pub fn rest_filter(effect: &ZoneEffect) -> ZoneFilter {
    let (kind, value) = effect.after.unwrap_or((effect.kind, effect.before));
    ZoneFilter { kind, value, at_mm: None, z_mm: None }
}

/// Häkchen eines Vorschau-Lochs umschalten; Vorher/Nachher rechnet im Hintergrund neu.
pub fn toggle(app: &mut App, index: usize, hole: usize) {
    let Some(model) = app.project.models.get_mut(index) else { return };
    let Some(preview) = model.holes.preview.as_mut() else { return };
    let Some(s) = preview.selected.get_mut(hole) else { return };
    *s = !*s;
    if let Some(task) = HolePreviewTask::reselect(model) {
        app.tasks.add(task);
    }
}

/// „Bohren“ (Klick des Nutzers): angehakte Löcher im Hintergrund bohren.
pub fn drill(app: &mut App, index: usize) {
    let Some(model) = app.project.models.get_mut(index) else { return };
    match DrillHoles::from_preview(model, false, None) {
        Ok(task) => app.tasks.add(task),
        Err(e) => model.holes.note = Some(e),
    }
}

/// „Verwerfen“: Vorschau schließen (nicht während des Bohrens).
pub fn discard(app: &mut App, index: usize) {
    let Some(model) = app.project.models.get_mut(index) else { return };
    if model.holes.busy == Some(HoleBusy::Drilling) {
        return;
    }
    model.holes.preview = None;
    if app.state.hole_focus.as_ref().is_some_and(|f| f.preview) {
        app.state.hole_focus = None;
    }
}

/// P1: „Bohren“ und „Verwerfen“ wie „Übernehmen“/„Verwerfen“ der Lage – feste Ids, Klick erst,
/// wenn die Knöpfe schon [`chat::ARM_DELAY`] lang zu sehen und bedienbar sind; jeder Klick steht
/// mit Herkunft im Log. `Some(true)`: bohren, `Some(false)`: verwerfen.
pub(crate) fn decision_buttons(ui: &mut Ui, width: Option<f32>, can_drill: bool, can_discard: bool) -> Option<bool> {
    let gap = ui.spacing().item_spacing.x;
    let size = width.map(|w| vec2((w - gap) / 2.0, 28.0)).unwrap_or(vec2(0.0, 0.0));
    let mut clicked = None;
    chat::keyed(ui, "orsa_hole_preview_buttons", |ui| {
        ui.horizontal(|ui| {
            let drill = Button::new(RichText::new(tr!("Drill")).color(Color32::WHITE)).fill(ACCENT).min_size(size);
            let resp = ui
                .add_enabled(can_drill, drill)
                .on_hover_text(tr!("Drill the ticked holes into the model (undo with ⌘Z)"))
                .on_disabled_hover_text(tr!("Tick at least one hole"));
            if let Some(origin) = chat::armed_click(ui, &resp, "Löcher bohren") {
                tracing::info!("Löcher bohren über Knopf ({origin})");
                clicked = Some(true);
            }
            let resp = ui.add_enabled(can_discard, Button::new(tr!("Discard")).min_size(size)).on_hover_text(tr!("Keep the model without these holes"));
            if let Some(origin) = chat::armed_click(ui, &resp, "Loch-Vorschau verwerfen") {
                tracing::info!("Loch-Vorschau verwerfen über Knopf ({origin})");
                clicked = Some(false);
            }
        });
    });
    clicked
}

/// Ohne Ergebnis-Karte (ausgeblendet): Leiste unten mit „Bohren“/„Verwerfen“ (wie die Lage-Vorschau).
pub fn fallback_bar(app: &mut App, ctx: &Context, rect: Rect) {
    if app.config.ui.result_card {
        return;
    }
    let Some(i) = active_model(app) else { return };
    let h = &app.project.models[i].holes;
    let Some(preview) = h.preview.as_ref() else { return };
    let n = preview.chosen().len();
    let can_drill = n > 0 && !preview.pending() && h.busy.is_none();
    let can_discard = h.busy != Some(HoleBusy::Drilling);
    let free = crate::interface::cards::free_area(app, rect);
    let pos = pos2(free.center().x, rect.bottom() - 16.0);
    let mut clicked = None;
    egui::Area::new(egui::Id::new("orsa_hole_preview_bar"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .constrain_to(free)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .stroke(Stroke::new(1.0_f32, hole_color(ui.visuals().dark_mode)))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} – {}", tr!("Holes"), tr!("Preview"))).strong());
                        ui.label(RichText::new(crate::i18n::count(n, tr!("hole"), tr!("holes"))).weak());
                        ui.add_space(8.0);
                        clicked = decision_buttons(ui, None, can_drill, can_discard);
                    });
                });
        });
    match clicked {
        Some(true) => drill(app, i),
        Some(false) => discard(app, i),
        None => {}
    }
}

// ---------------------------------------------------------------- „Zeigen“

/// ORSA: „Zeigen“ eines Lochs: Kamera gleitet hin, ein Ring pulsiert [`HoleFocus::PULSE`] lang.
#[derive(Clone, Debug)]
pub struct HoleFocus {
    pub model: ModelId,
    /// Öffnung (Weltlage) und Richtung nach außen
    pub at: Vector3<f32>,
    pub outward: Vector3<f32>,
    pub radius: f32,
    pub start: Instant,
    /// Gleiten noch nicht gestartet (braucht die Größe der 3D-Ansicht)
    pub glide: bool,
    /// Loch der Vorschau (Verwerfen beendet das Zeigen)
    pub preview: bool,
}

impl HoleFocus {
    pub const PULSE: Duration = Duration::from_secs(2);

    /// Helligkeit des Pulses (0–1) zum Zeitpunkt `now`; `None` danach.
    pub fn pulse(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        (t < Self::PULSE.as_secs_f32()).then(|| 0.5 - 0.5 * (t * 1.5 * std::f32::consts::TAU).cos())
    }
}

/// „Zeigen“ für Loch `h` (Netzkoordinaten) von `model`.
pub fn show(state: &mut UiState, model: &Model, h: &Hole, preview: bool) {
    let w = world(model, h);
    state.hole_focus = Some(HoleFocus {
        model: model.id,
        at: Vector3::from(w.at_mm),
        outward: -Vector3::from(w.dir).normalize(),
        radius: w.diameter_mm * 0.5,
        start: Instant::now(),
        glide: true,
        preview,
    });
}

/// Je Frame in der 3D-Ansicht (vor `camera_fit.step`): Gleiten starten, Puls am Leben halten.
pub fn update(app: &mut App, ctx: &Context, viewport: Rect, now: Instant) {
    use crate::interface::ribbon::{self, RibbonTab};
    app.state.show_hole_walls = matches!(ribbon::active_tab(ctx), RibbonTab::Orient | RibbonTab::Supports);
    let Some(mut focus) = app.state.hole_focus.clone() else { return };
    if focus.pulse(now).is_none() || !app.project.models.iter().any(|m| m.id == focus.model) {
        app.state.hole_focus = None;
        return;
    }
    if focus.glide {
        let free = crate::interface::cards::free_area(app, viewport).shrink(24.0);
        let free = if free.width() > 40.0 && free.height() > 40.0 { free } else { viewport };
        let ndc = |p: Pos2| {
            Vector2::new((p.x - viewport.left()) / viewport.width() * 2.0 - 1.0, 1.0 - (p.y - viewport.top()) / viewport.height() * 2.0)
        };
        let aspect = viewport.width() / viewport.height();
        let free = [ndc(free.left_bottom()), ndc(free.right_top())];
        // von außen schräg auf die Öffnung (leicht von oben, damit der Boden nicht verdeckt)
        let view = (focus.outward + Vector3::z() * 0.35).normalize();
        let r = (focus.radius * 4.0).max(4.0);
        let zone = ZoneWorld { anchor: focus.at, anchor_radius: focus.radius, center: focus.at, radius: r, view: Some(view) };
        let projection = app.config.render.projection;
        let samples = crate::interface::risk_overlay::ZoneSamples::default();
        if let Some(cam) = crate::interface::risk_overlay::zone_camera(&app.camera, projection, aspect, free, &zone, &samples) {
            app.state.camera_fit.glide_view(&app.camera, cam.target, cam.distance, cam.angle, now);
        }
        focus.glide = false;
        app.state.hole_focus = Some(focus);
    }
    ctx.request_repaint();
}

// ---------------------------------------------------------------- Szene

/// Bildschirmpunkt eines Raumpunkts (`None` hinter der Kamera).
fn project(vp: &Matrix4<f32>, rect: Rect, p: Vector3<f32>) -> Option<Pos2> {
    let c = vp * p.push(1.0);
    if c.w <= 1e-4 || !c.iter().all(|x| x.is_finite()) {
        return None;
    }
    let ndc = c.xy() / c.w;
    Some(pos2(rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(), rect.min.y + (0.5 - ndc.y * 0.5) * rect.height()))
}

/// Konvexe Hülle (Monotone Chain) von Bildschirmpunkten, gegen den Uhrzeigersinn.
fn hull(mut pts: Vec<Pos2>) -> Vec<Pos2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01);
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: Pos2, a: Pos2, b: Pos2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut lower: Vec<Pos2> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Pos2> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Kreis (Weltlage) um `center` senkrecht zu `axis`, `n` Punkte.
fn circle(center: Vector3<f32>, axis: Vector3<f32>, r: f32, n: usize) -> Vec<Vector3<f32>> {
    let a = axis.normalize();
    let helper = if a.z.abs() < 0.9 { Vector3::z() } else { Vector3::x() };
    let u = a.cross(&helper).normalize();
    let v = a.cross(&u);
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * std::f32::consts::TAU;
            center + (u * t.cos() + v * t.sin()) * r
        })
        .collect()
}

/// Kleines Schild mit Text, unten mittig an `anchor`.
fn label(painter: &Painter, anchor: Pos2, text: &str, bg: Color32, edge: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(11.5), Color32::WHITE);
    let pad = vec2(7.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let rect = Rect::from_min_size(pos2(anchor.x - size.x / 2.0, anchor.y - size.y), size);
    painter.rect_filled(rect, 3.0, bg);
    painter.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
    painter.galley(rect.min + pad, galley, Color32::WHITE);
    rect
}

/// Ein Vorschau-Loch: Zylinder (Hülle der beiden Endkreise) halbtransparent, Öffnung kräftig,
/// Pfeil nach außen, Nummer. Nicht angehakte nur als dünner Umriss.
fn paint_hole(painter: &Painter, rect: Rect, vp: &Matrix4<f32>, h: &Hole, number: usize, chosen: bool) -> Option<Pos2> {
    let at = Vector3::from(h.at_mm);
    let dir = Vector3::from(h.dir).try_normalize(1e-6)?;
    let r = h.diameter_mm * 0.5;
    let outer = circle(at - dir * holes::OVERSHOOT_MM, dir, r, 24);
    let inner = circle(at + dir * h.depth_mm, dir, r, 24);
    let outer_px: Vec<Pos2> = outer.iter().filter_map(|p| project(vp, rect, *p)).collect();
    let inner_px: Vec<Pos2> = inner.iter().filter_map(|p| project(vp, rect, *p)).collect();
    if outer_px.len() < 24 || inner_px.len() < 24 {
        return None;
    }
    let (fill_a, line_w) = if chosen { (90, 1.5_f32) } else { (0, 1.0_f32) };
    let line = if chosen { HOLE_CYAN } else { HOLE_CYAN.gamma_multiply(0.6) };
    let body = hull(outer_px.iter().chain(&inner_px).copied().collect());
    let fill = Color32::from_rgba_unmultiplied(HOLE_CYAN.r(), HOLE_CYAN.g(), HOLE_CYAN.b(), fill_a);
    painter.add(Shape::convex_polygon(body, fill, Stroke::new(line_w, line)));
    // Öffnung an der Außenfläche kräftig (dunkler Rand für hellen Grund)
    let opening: Vec<Pos2> = circle(at, dir, r, 24).iter().filter_map(|p| project(vp, rect, *p)).collect();
    if opening.len() == 24 {
        painter.add(Shape::closed_line(opening.clone(), Stroke::new(line_w + 1.5, Color32::from_black_alpha(140))));
        painter.add(Shape::closed_line(opening, Stroke::new(line_w + 0.5, line)));
    }
    // Pfeil nach außen (Richtung, in die das Harz abläuft bzw. Luft nachströmt)
    let len = (h.diameter_mm * 1.5).max(3.0);
    let (a, b) = (project(vp, rect, at)?, project(vp, rect, at - dir * (holes::OVERSHOOT_MM + len))?);
    let stroke = Stroke::new(2.0_f32, line);
    painter.line_segment([a, b], Stroke::new(4.0_f32, Color32::from_black_alpha(120)));
    painter.line_segment([a, b], stroke);
    let d = (b - a).normalized();
    if d.length() > 0.5 {
        let n = vec2(-d.y, d.x);
        let head = vec![b, b - d * 8.0 + n * 4.5, b - d * 8.0 - n * 4.5];
        painter.add(Shape::convex_polygon(head, line, Stroke::new(1.0_f32, Color32::from_black_alpha(140))));
    }
    // Nummer am Pfeilende
    let tag = format!("{}", number + 1);
    let bg = if chosen { Color32::from_rgba_unmultiplied(0, 64, 58, 235) } else { Color32::from_rgba_unmultiplied(40, 44, 48, 200) };
    label(painter, b + d * 4.0 + vec2(0.0, 8.0), &tag, bg, line);
    Some(b)
}

/// Vorschau-Löcher und Puls-Ring eines gezeigten Lochs über der 3D-Ansicht.
pub fn paint(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>) {
    let painter = painter.with_clip_rect(rect);
    for m in app.project.models.iter().filter(|m| !m.hidden) {
        let Some(preview) = m.holes.preview.as_ref() else { continue };
        let mut top: Option<Pos2> = None;
        for (i, h) in preview.holes.iter().enumerate() {
            let w = world(m, h);
            let chosen = preview.selected.get(i).copied().unwrap_or(true);
            if let Some(p) = paint_hole(&painter, rect, vp, &w, i, chosen) {
                top = Some(match top {
                    Some(t) if t.y <= p.y => t,
                    _ => p,
                });
            }
        }
        // Plakette „VORSCHAU“ über dem obersten Loch (wie bei der Lage)
        if let Some(t) = top {
            let anchor = pos2(t.x, (t.y - 26.0).max(rect.top() + 22.0));
            label(&painter, anchor, &tr!("Preview").to_uppercase(), Color32::from_rgba_unmultiplied(0, 52, 47, 235), HOLE_CYAN);
        }
    }
    // „Zeigen“: Ring um die Öffnung
    let now = Instant::now();
    if let Some((focus, level)) = app.state.hole_focus.as_ref().and_then(|f| f.pulse(now).map(|p| (f, p)))
        && let Some(center) = project(vp, rect, focus.at)
    {
        let edge = project(vp, rect, focus.at + Vector3::x() * focus.radius);
        let r = edge.map_or(10.0, |e| e.distance(center)).clamp(8.0, 60.0) + 6.0;
        let alpha = (110.0 + 145.0 * level) as u8;
        painter.circle_stroke(center, r + 4.0 * level, Stroke::new(3.0_f32, Color32::from_white_alpha(alpha)));
        painter.circle_stroke(center, r + 4.0 * level, Stroke::new(1.5_f32, HOLE_CYAN));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loch-Farbe: keine Signalfarbe und klar getrennt von allen anderen Färbungen der Szene
    /// (OkLab-Abstand ≥ 0,12; auch vom Türkis der Sichtflächen-Markierung), im Farbton ≥ 40° von
    /// den Ampelfarben und ≥ 30° vom Signal-Blau entfernt; Kartentext im hellen Modus ≥ 3 : 1 gegen den Grund.
    #[test]
    fn hole_color_is_distinct() {
        use crate::interface::{
            risk_overlay::color32,
            signal::{Signal, hue_sat, signal_color},
        };
        use crate::render::workspace::model::{RISK_RED, RISK_YELLOW, SUPPORT_COLOR};
        let lab = |c: Color32| {
            let s = common::color::SRgb::new(c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0);
            common::color::OkLab::from_linear_srgb(s.to_linear_rgb())
        };
        let dist = |a: Color32, b: Color32| {
            let (a, b) = (lab(a), lab(b));
            ((a.l - b.l).powi(2) + (a.a - b.a).powi(2) + (a.b - b.b).powi(2)).sqrt()
        };
        let f = |c: [f32; 3]| Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
        let mut others = vec![
            ("Risiko-Gelb", color32(RISK_YELLOW)),
            ("Risiko-Rot", color32(RISK_RED)),
            ("Insel", crate::interface::scene_hints::ISLAND_MARKER),
            ("Überhang", Color32::from_rgb(171, 166, 97)),
            ("Stützen", color32(SUPPORT_COLOR)),
            ("Auswahl", Color32::from_rgb(51, 51, 255)),
            ("Akzent", ACCENT),
            ("Lage-Vorschau", crate::interface::cards::ASSIST_YELLOW),
        ];
        // Sichtflächen: alle Kontrastfarben, die `mark_colors` wählen kann
        for model in [[0.8, 0.8, 0.8], [0.1, 0.1, 0.1], [0.9, 0.2, 0.6], [0.0, 0.7, 0.9], [1.0, 0.5, 0.0], [0.5, 0.9, 0.1]] {
            let (mark, alt) = crate::core::visible_faces::mark_colors(common::color::LinearRgb::new(model[0], model[1], model[2]));
            others.push(("Sichtfläche", f(mark.into())));
            others.push(("Sichtfläche (Schraffur)", f(alt.into())));
        }
        others.push(("Sichtfläche Türkis", f([0.0, 0.75, 0.95])));
        for (name, c) in &others {
            assert!(dist(HOLE_CYAN, *c) >= 0.12, "Loch-Farbe ≈ {name}: {}", dist(HOLE_CYAN, *c));
        }
        let hue_gap = |a: f32, b: f32| ((a - b).abs() % 360.0).min(360.0 - (a - b).abs() % 360.0);
        let (hue, sat) = hue_sat(HOLE_CYAN);
        assert!((160.0..=190.0).contains(&hue) && sat > 0.8, "Cyan/Türkis: {hue}° {sat}");
        for dark in [true, false] {
            for (s, gap) in [(Signal::Green, 40.0), (Signal::Yellow, 40.0), (Signal::Orange, 40.0), (Signal::Red, 40.0), (Signal::Blue, 30.0)] {
                let (h, _) = hue_sat(signal_color(dark, s));
                assert!(hue_gap(hue, h) >= gap, "Loch-Farbe nah an Signal {s:?}: {h}°");
            }
        }
        // Kontrast der Kartenfarbe gegen den Kartengrund (hell und dunkel)
        let lum = |c: Color32| {
            let l = |x: u8| {
                let x = x as f32 / 255.0;
                if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * l(c.r()) + 0.7152 * l(c.g()) + 0.0722 * l(c.b())
        };
        for dark in [true, false] {
            let (fill, _) = crate::interface::cards::card_colors(dark);
            let (a, b) = (lum(hole_color(dark)), lum(fill));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 3.0, "Kontrast {ratio} (dunkel: {dark})");
        }
    }

    // ------------------------------------------------------------ P1: kein Bohren ohne Klick

    /// Knöpfe ohne Fenster, mit AccessKit und fester Zeit je Frame (wie die Tests im Chat).
    struct Ax {
        ctx: Context,
        time: f64,
    }

    impl Ax {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            Self { ctx, time: 0.0 }
        }

        fn frame(&mut self, dt: f64, events: Vec<egui::Event>, mut add: impl FnMut(&mut Ui)) -> egui::FullOutput {
            self.time += dt;
            let raw = egui::RawInput {
                events,
                time: Some(self.time),
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                ..Default::default()
            };
            self.ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| add(ui));
            })
        }
    }

    fn ax_click(target: egui::accesskit::NodeId) -> egui::Event {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest { action: egui::accesskit::Action::Click, target, data: None })
    }

    /// Id des Knopfs `label` im AccessKit-Baum.
    fn button(out: &egui::FullOutput, label: &str) -> egui::accesskit::NodeId {
        let nodes = &out.platform_output.accesskit_update.as_ref().expect("AccessKit an").nodes;
        (nodes.iter())
            .find(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label().as_deref() == Some(label))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("kein Knopf „{label}“"))
    }

    /// P1 wie bei der Lage-Vorschau: „Bohren“ nimmt im Erscheinungs-Frame und kurz danach nichts
    /// an – auch nicht, wenn es eben erst bedienbar wurde (Vorher/Nachher fertig gerechnet); erst
    /// ein Klick, wenn es [`chat::ARM_DELAY`] lang zu sehen ist. „Verwerfen“ ebenso.
    #[test]
    fn drill_and_discard_need_a_real_click() {
        let mut ids = Ax::new();
        let out = ids.frame(0.0, vec![], |ui| {
            decision_buttons(ui, Some(300.0), true, true);
        });
        let (drill, discard) = (button(&out, tr!("Drill")), button(&out, tr!("Discard")));

        let mut h = Ax::new();
        let draw = |h: &mut Ax, dt: f64, can_drill: bool, events: Vec<egui::Event>| {
            let mut got = Vec::new();
            h.frame(dt, events, |ui| got.extend(decision_buttons(ui, Some(300.0), can_drill, true)));
            got
        };
        let mut got = Vec::new();
        // Erscheinungs-Frame: AX-Klick auf beide verworfen
        got.extend(draw(&mut h, 0.0, true, vec![ax_click(drill), ax_click(discard)]));
        // gesperrt, solange Vorher/Nachher rechnet; im Frame der Freigabe und kurz danach nichts
        for _ in 0..5 {
            got.extend(draw(&mut h, 0.5, false, vec![ax_click(drill)]));
        }
        got.extend(draw(&mut h, 0.5, true, vec![ax_click(drill)]));
        got.extend(draw(&mut h, 0.1, true, vec![ax_click(drill)]));
        assert!(got.is_empty(), "kein Bohren ohne sichtbaren Knopf: {got:?}");
        got.extend(draw(&mut h, 0.4, true, vec![ax_click(drill)]));
        got.extend(draw(&mut h, 0.1, true, vec![ax_click(discard)]));
        assert_eq!(got, vec![true, false]);
    }

    #[test]
    fn texts() {
        // Sprache global (Deutsch ist Standard; kein Umschalten – Tests laufen parallel)
        if crate::i18n::language() != crate::i18n::Language::German {
            return;
        }
        assert_eq!(side_text(Vector3::new(0.0, 0.0, -1.0)), "unten");
        assert_eq!(side_text(Vector3::new(0.1, -0.9, 0.2)), "vorne");
        assert_eq!(diameter_text(3.0), "3");
        assert_eq!(diameter_text(3.5), "3,5");
        assert_eq!(side_text(Vector3::new(0.0, 0.0, 1.0)), "oben");
        assert_eq!(purpose_text(HolePurpose::Drain), "Ablauf");
    }
}
