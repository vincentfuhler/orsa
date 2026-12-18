//! ORSA: Karten-Teile für Ablauf- und Belüftungslöcher (Bedienkonzept L2, L4, L5).
//!
//! - Vorschau-Karte „Löcher“ im Fuß der Ergebnis-Karte (wie die Lage-Vorschau): Liste mit
//!   Häkchen und „Zeigen“, Vorher/Nachher, „Stützen danach neu erzeugen“, „Bohren“/„Verwerfen“;
//!   während des Rechnens bzw. Bohrens ein Fortschritt.
//! - Rückmeldung nach dem Bohren oben in der Ergebnis-Karte: „Harzfalle behoben – …“ kurz mit
//!   grünem Haken; ein Rest bleibt mit „Loch zu klein?“, „Ø vergrößern“ und „Loch vorschlagen“.
//! - Objekte-Karte: „Löcher n“ aufklappbar (Ø, Zweck, „Zeigen“), darunter „Original
//!   wiederherstellen“ (L6); das Etikett „bearbeitet“ an der Modellzeile ([`edited_tag`]).
//! - Slice-Ergebnis: Ist jedes Loch in den Schichten offen geblieben?

use egui::{Align, Button, Checkbox, CornerRadius, CursorIcon, Frame, Id, Label, Layout, Margin, RichText, Sense, Spinner, Stroke, Ui, WidgetInfo, WidgetType, vec2};

use super::{App, DOT_RADIUS, LEFT_WIDTH, RIGHT_WIDTH, SHOW_WIDTH, Style, Tone, note, row, row_signal};
use crate::{
    core::project::holes::{HoleBusy, ZoneFilter, manual::HoleSel},
    interface::{
        glyphs,
        holes::{self, FIXED_NOTE, hole_color},
        signal::{Signal, signal_color},
    },
};
use supportgen::risk::Level;

/// Gibt es etwas für den Fuß der Ergebnis-Karte (offene Vorschau oder laufender Vorschlag)?
pub(super) fn footer_needed(app: &App) -> bool {
    holes::active_model(app).is_some_and(|i| {
        let h = &app.project.models[i].holes;
        h.preview.is_some() || h.busy == Some(HoleBusy::Suggesting)
    })
}

/// Laufzeit einer Hintergrund-Aufgabe in Sekunden („1,2 s“).
fn elapsed(at: Option<std::time::Instant>) -> String {
    let s = at.map_or(0.0, |t| t.elapsed().as_secs_f64());
    format!("{} s", crate::i18n::fixed(s, 1))
}

/// Zeile mit Drehkreisel und Text (Fortschritt ohne Prozentangabe: das Mesh-Boolean meldet keinen).
fn progress(ui: &mut Ui, st: &Style, text: &str) {
    ui.horizontal(|ui| {
        ui.add(Spinner::new().size(14.0).color(hole_color(st.dark)));
        ui.add(Label::new(RichText::new(text).size(12.0).color(st.value)).wrap());
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}

/// Fuß-Abschnitt „Löcher – Vorschau“ der Ergebnis-Karte.
pub(super) fn preview_footer(app: &mut App, ui: &mut Ui, st: &Style) {
    let Some(i) = holes::active_model(app) else { return };
    // H: Löcher, deren Öffnung eine Sichtfläche trifft
    let on_visible = holes::visible_face_flags(app, i, true);
    let color = hole_color(st.dark);
    #[derive(Default)]
    struct Clicks {
        toggle: Option<usize>,
        show: Option<usize>,
        remove: Option<u32>,
        regenerate: Option<bool>,
        decision: Option<bool>,
    }
    let mut c = Clicks::default();
    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 }).show(ui, |ui| {
        ui.set_width(RIGHT_WIDTH - 24.0);
        Frame::new()
            .stroke(Stroke::new(1.0_f32, color))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                let inner = RIGHT_WIDTH - 24.0 - 22.0;
                ui.set_width(inner);
                ui.spacing_mut().item_spacing = vec2(8.0, 5.0);
                let model = &app.project.models[i];
                let h = &model.holes;
                ui.horizontal(|ui| {
                    ui.add(Label::new(RichText::new(tr!("Holes")).size(12.0).strong().color(st.value)).wrap());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(tr!("Preview")).size(11.0).color(color));
                    });
                });
                let Some(preview) = h.preview.as_ref() else {
                    // Vorschläge werden gerechnet (noch keine Vorschau)
                    progress(ui, st, &format!("{} {}", tr!("Suggesting holes …"), elapsed(h.busy_at)));
                    return;
                };
                let drilling = h.busy == Some(HoleBusy::Drilling);
                let suggesting = h.busy == Some(HoleBusy::Suggesting);
                // Liste: Häkchen, „1 · Ablauf · Ø 3 mm · unten“, „Zeigen“, „×“ (L3)
                let sel = app.state.hole_selection.filter(|s| s.model == model.id && s.preview);
                for (k, hole) in preview.holes.iter().enumerate() {
                    let mut on = preview.selected.get(k).copied().unwrap_or(true);
                    let flagged = on_visible.get(k).copied().unwrap_or(false);
                    // einzeilig: mit Etikett „Sichtfläche“ statt der Seite
                    let text = if flagged { holes::hole_line_no_side(model, hole, k) } else { holes::hole_line(model, hole, k) };
                    let picked = sel.is_some_and(|s| s.id == hole.id);
                    let blocked = drilling.then_some(tr!("Wait until the hole calculation has finished"));
                    let (resp, show, remove) = hole_row(ui, st, inner, ("preview", model.id.raw(), hole.id), k, flagged, blocked, |ui| {
                        let check = Checkbox::new(&mut on, RichText::new(text.clone()).size(12.0).color(st.value));
                        ui.add_enabled(!drilling, check).on_hover_text(&text)
                    });
                    if picked {
                        ui.painter().vline(resp.rect.left() - 4.0, resp.rect.y_range(), Stroke::new(2.0_f32, crate::interface::theme::ACCENT));
                    }
                    if resp.changed() {
                        c.toggle = Some(k);
                    }
                    if show {
                        c.show = Some(k);
                    }
                    if remove {
                        c.remove = Some(hole.id);
                    }
                }
                // Vorher/Nachher (auf einer gebohrten Kopie gerechnet)
                ui.add_space(2.0);
                let pending = preview.pending();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(glyphs::symbols(tr!("Before {arrow} after"))).size(11.0).color(st.weak));
                    if pending {
                        ui.add(Spinner::new().size(11.0).color(st.weak));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                    }
                });
                // C: Zonen, auf die die Löcher nicht wirken, zählen nicht („Keine Änderung … erwartet“)
                let effects: Vec<_> = preview.chosen_effects().into_iter().filter(|e| !holes::outside_zone(e)).collect();
                ui.scope(|ui| {
                    if pending {
                        ui.multiply_opacity(0.5);
                    }
                    if preview.chosen().is_empty() {
                        note(ui, st, tr!("No hole ticked."));
                    } else if effects.is_empty() && !pending {
                        note(ui, st, tr!("No change to suction cups, resin traps or cavities expected."));
                    }
                    for e in &effects {
                        effect_row(ui, st, e, None);
                    }
                });
                // Stützen danach neu erzeugen (nur mit Stützen; Standard an)
                if model.supports.active().is_some() {
                    let mut regen = preview.regenerate_supports;
                    let text = RichText::new(tr!("Generate supports again afterwards")).size(12.0).color(st.value);
                    let resp = ui.add_enabled(!drilling, Checkbox::new(&mut regen, text)).on_hover_text(tr!(
                        "Supports in a hole are always removed. With this, all supports are generated again with the current settings – ⌘Z undoes holes and supports in one step."
                    ));
                    if resp.changed() {
                        c.regenerate = Some(regen);
                    }
                }
                if drilling {
                    progress(ui, st, &format!("{} {}", tr!("Drilling holes …"), elapsed(h.busy_at)));
                } else if suggesting {
                    progress(ui, st, &format!("{} {}", tr!("Suggesting holes …"), elapsed(h.busy_at)));
                }
                let can_drill = !preview.chosen().is_empty() && !pending && h.busy.is_none();
                ui.horizontal(|ui| c.decision = holes::decision_buttons(ui, Some(ui.available_width()), can_drill, !drilling));
            });
    });
    if let Some(k) = c.toggle {
        holes::toggle(app, i, k);
    }
    if let Some(id) = c.remove {
        let model = app.project.models[i].id;
        holes::delete(app, HoleSel { model, id, preview: true });
    }
    if let Some(regen) = c.regenerate
        && let Some(p) = app.project.models[i].holes.preview.as_mut()
    {
        p.regenerate_supports = regen;
    }
    if let Some(k) = c.show {
        let model = &app.project.models[i];
        if let Some(h) = model.holes.preview.as_ref().and_then(|p| p.holes.get(k)).cloned() {
            holes::show(&mut app.state, &app.project.models[i], &h, true);
        }
    }
    match c.decision {
        Some(true) => holes::drill(app, i),
        Some(false) => holes::discard(app, i),
        None => {}
    }
}

/// Rückmeldung nach dem Bohren (L5) bzw. Hinweis zur letzten Loch-Aktion – oben in der
/// Ergebnis-Karte (Ausrichten, Stützen). `true`, wenn etwas gezeigt wurde.
pub(super) fn feedback(app: &mut App, ui: &mut Ui, st: &Style) -> bool {
    let Some(i) = super::focus_model(app) else { return false };
    let model = &app.project.models[i];
    let h = &model.holes;
    let recent = h.drilled_at.is_some_and(|t| t.elapsed() < FIXED_NOTE);
    let fixed: Vec<String> = h.last_effects.iter().filter(|e| e.fixed() && recent).map(holes::fixed_text).collect();
    let rest: Vec<Rest> = (h.last_effects.iter())
        .filter(|e| !e.fixed())
        .map(|e| Rest { effect: e.clone(), enlarge: holes::can_enlarge(model, e) && !holes::outside_zone(e), outside: holes::outside_zone(e) })
        .collect();
    let note_text = h.note.clone();
    if fixed.is_empty() && rest.is_empty() && note_text.is_none() {
        return false;
    }
    if let Some(t) = h.drilled_at.filter(|_| recent) {
        ui.ctx().request_repaint_after(FIXED_NOTE.saturating_sub(t.elapsed()) + std::time::Duration::from_millis(50));
    }
    let busy = h.busy.is_some() || h.preview.is_some();
    let mut enlarge = None;
    let mut suggest = None;
    super::block(ui, st, tr!("Holes"), "", Tone::Weak, |ui| {
        for text in &fixed {
            let line = format!("{} {text}", egui_phosphor::regular::CHECK);
            ui.add(Label::new(RichText::new(line).size(12.0).color(st.ok)).wrap());
        }
        for (k, r) in rest.iter().enumerate() {
            // C: Loch außerhalb der Zone – kein „zu klein?“, kein „Ø vergrößern“
            if r.outside {
                ui.add(Label::new(RichText::new(holes::outside_text(&r.effect)).size(12.0).color(st.warn)).wrap());
            } else {
                effect_row(ui, st, &r.effect, Some(tr!("Hole too small?")));
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let small = |t: &str| Button::new(RichText::new(t).size(11.5).color(st.value)).corner_radius(CornerRadius::same(2));
                let tip = |resp: egui::Response| resp.on_disabled_hover_text(tr!("Apply or discard the hole preview first"));
                let more = format!("Ø +{} mm", holes::diameter_text(holes::ENLARGE_MM));
                if !r.outside {
                    let resp = ui.add_enabled(!busy && r.enlarge, small(tr!("Enlarge Ø"))).on_hover_text(format!("{} ({more})", tr!("Preview with larger holes")));
                    if tip(resp).clicked() {
                        enlarge = Some(k);
                    }
                }
                let resp = ui.add_enabled(!busy, small(tr!("Suggest hole"))).on_hover_text(tr!("Suggest another hole for what is left"));
                if tip(resp).clicked() {
                    suggest = Some(k);
                }
            });
        }
        if let Some(n) = &note_text {
            note(ui, st, n);
        }
    });
    if let Some(k) = enlarge {
        holes::enlarge(app, i, &rest[k].effect);
    }
    if let Some(k) = suggest {
        holes::suggest(app, i, Some(holes::rest_filter(&rest[k].effect)));
    }
    true
}

/// Vorher/Nachher einer Mulde (U1, U2): je Seite Ampelpunkt und Text in der Farbe ihrer Stufe
/// („Saugnapf 313 mm²“ rot, „keine“ grün), dazwischen ein Pfeil, den die Schrift kann;
/// `suffix` danach („– Loch zu klein?“).
fn effect_row(ui: &mut Ui, st: &Style, e: &::holes::ZoneEffect, suffix: Option<&str>) {
    let [(before, b_level), (after, a_level)] = holes::effect_parts(e);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        effect_side(ui, st, &before, b_level);
        ui.label(RichText::new(glyphs::ARROW_RIGHT).size(12.0).color(st.weak));
        effect_side(ui, st, &after, a_level);
        if let Some(s) = suffix {
            ui.label(RichText::new(format!("– {s}")).size(12.0).color(st.warn));
        }
    });
}

/// Eine Seite von [`effect_row`]: Ampelpunkt und Text in der Farbe der Stufe.
fn effect_side(ui: &mut Ui, st: &Style, text: &str, level: Level) {
    let height = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(12.0)));
    let (rect, _) = ui.allocate_exact_size(vec2(2.0 * DOT_RADIUS + 1.0, height), Sense::hover());
    ui.painter().circle_filled(rect.center(), DOT_RADIUS, signal_color(st.dark, Signal::of_level(level)));
    ui.add(Label::new(RichText::new(text).size(12.0).color(Tone::of_level(level).color(st))));
}

/// Rest nach dem Bohren (Zone nicht ganz behoben).
struct Rest {
    effect: ::holes::ZoneEffect,
    /// „Ø vergrößern“ möglich
    enlarge: bool,
    /// Loch liegt nicht in der Zone (C)
    outside: bool,
}

/// Text des Knopfs „Loch vorschlagen“ an einer Risiko-Zeile (Hohlraum braucht meist zwei).
pub(super) fn suggest_label(filter: &ZoneFilter) -> &'static str {
    match filter.kind {
        analyze::PocketKind::ClosedCavity => tr!("Suggest drain holes"),
        _ => tr!("Suggest hole"),
    }
}

/// Knopf „Loch vorschlagen“ unter einer Risiko-Zeile (rechtsbündig unter „Zeigen“); `true` bei
/// Klick. Gesperrt, solange für das Modell schon etwas zu Löchern läuft oder offen ist.
pub(super) fn suggest_button(ui: &mut Ui, st: &Style, filter: &ZoneFilter, enabled: bool) -> bool {
    let mut clicked = false;
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let text = RichText::new(format!("{} {}", egui_phosphor::regular::DROP, suggest_label(filter))).size(11.0).color(hole_color(st.dark));
        let resp = ui.add_enabled(enabled, Button::new(text).corner_radius(CornerRadius::same(2)));
        // Name für Bedienungshilfen ohne das Symbol davor (U4)
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, suggest_label(filter)));
        let resp = resp
            .on_hover_text(tr!("Shows suggested drain or vent holes for this spot as a preview – nothing is drilled yet."))
            .on_disabled_hover_text(tr!("Apply or discard the hole preview first"));
        clicked = resp.clicked();
    });
    clicked
}

/// Objekte-Karte: Zeile „Löcher n“ (nur mit Löchern), aufklappbar mit Ø, Zweck und „Zeigen“;
/// darunter „Original wiederherstellen“ (L6: alle Löcher weg, ein Verlaufsschritt).
pub(super) fn objects_rows(app: &mut App, ui: &mut Ui, st: &Style, i: usize) {
    let model = &app.project.models[i];
    let n = model.holes.count();
    if n == 0 {
        return;
    }
    let id = Id::new(("orsa_objects_holes", model.id.raw()));
    let width = LEFT_WIDTH - 38.0;
    let blocked = if model.holes.busy.is_some() {
        Some(tr!("Wait until the hole calculation has finished"))
    } else if model.holes.preview.is_some() {
        Some(tr!("Apply or discard the hole preview first"))
    } else {
        None
    };
    let key = model.id.raw();
    // ausgewähltes gebohrtes Loch: Liste aufklappen (Ø, Ort, „×“, L3)
    if app.state.hole_selection.is_some_and(|s| s.model == model.id && !s.preview) {
        ui.ctx().data_mut(|d| d.insert_temp(id, true));
    }
    let open = holes_header(ui, st, id, n, width);
    if open {
        hole_rows(app, ui, st, i, width);
    }
    // „Original wiederherstellen“ unter der Liste (E)
    if restore_button(ui, st, key, blocked) {
        holes::remove_all(app, i);
    }
}

/// Zeilen der aufgeklappten Liste „Löcher“: einzeilig „1 · Ø 3 · vorne“ (Zweck im Tooltip),
/// Klick wählt, „Zeigen“, „×“.
fn hole_rows(app: &mut App, ui: &mut Ui, st: &Style, i: usize, width: f32) {
    let on_visible = holes::visible_face_flags(app, i, false);
    let model = &app.project.models[i];
    let sel = app.state.hole_selection.filter(|s| s.model == model.id && !s.preview);
    let mut show = None;
    let mut pick = None;
    let mut remove = None;
    for (k, h) in model.holes.list().iter().enumerate() {
        let flagged = on_visible.get(k).copied().unwrap_or(false);
        // einzeilig: mit Etikett „Sichtfläche“ statt der Seite (H)
        let text = if flagged { holes::hole_short_no_side(model, h, k) } else { holes::hole_short(model, h, k) };
        let full = holes::hole_line(model, h, k);
        let this = HoleSel { model: model.id, id: h.id, preview: false };
        let picked = sel == Some(this);
        let color = if picked { st.value } else { st.label };
        let (resp, shown, removed) = hole_row(ui, st, width, ("drilled", model.id.raw(), h.id), k, flagged, holes::delete_blocked(model, this), |ui| {
            // Klick auf die Zeile wählt das Loch (Ø-Feld, ⌘⌫ wirken darauf)
            ui.add(Label::new(RichText::new(format!("   {text}")).size(11.5).color(color)).truncate().sense(Sense::click()))
        });
        if picked {
            ui.painter().vline(resp.rect.left() + 4.0, resp.rect.y_range(), Stroke::new(2.0_f32, crate::interface::theme::ACCENT));
        }
        let tip = format!("{full}\n{}", tr!("Select this hole"));
        if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
            pick = Some(this);
        }
        if shown {
            show = Some(h.clone());
        }
        if removed {
            remove = Some(this);
        }
    }
    if let Some(h) = show {
        holes::show(&mut app.state, &app.project.models[i], &h, false);
    }
    if let Some(p) = pick {
        holes::select(app, Some(p));
    }
    if let Some(r) = remove {
        holes::delete(app, r);
    }
}

/// Eine Loch-Zeile der Breite `width`: links der Text (`left`, gekürzt mit „…“), rechts bündig
/// ggf. das Etikett „Sichtfläche“, „Zeigen“ und „×“ (M2). Deren Breite wird vorab gemessen und
/// freigehalten, so bleiben sie immer ganz sichtbar; angelegt werden die Widgets aber in
/// Lesereihenfolge (Text → Zeigen → ×), damit Tab und Bedienungshilfen dieser Reihenfolge folgen
/// und nicht zuerst auf „×“ landen. Liefert die Antwort von `left`, „Zeigen“ geklickt, „×“
/// geklickt.
#[allow(clippy::too_many_arguments)]
fn hole_row<R>(
    ui: &mut Ui,
    st: &Style,
    width: f32,
    key: impl std::hash::Hash,
    index: usize,
    flagged: bool,
    remove_blocked: Option<&str>,
    left: impl FnOnce(&mut Ui) -> R,
) -> (R, bool, bool) {
    const GAP: f32 = 6.0;
    ui.allocate_ui_with_layout(vec2(width, 18.0), Layout::left_to_right(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.x = GAP;
        let tag = if flagged { visible_tag_width(ui) + GAP } else { 0.0 };
        let reserved = tag + SHOW_WIDTH + GAP + REMOVE_WIDTH + GAP;
        let rest = (width - reserved).max(0.0);
        let inner = ui.allocate_ui_with_layout(vec2(rest, 18.0), Layout::left_to_right(Align::Min), |ui| {
            ui.set_width(rest);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            left(ui)
        });
        if flagged {
            visible_tag(ui, st);
        }
        let label = RichText::new(crate::i18n::tr_ctx("risk zone", "Show")).size(11.0).color(st.value);
        let show = (ui.add_sized(vec2(SHOW_WIDTH, 18.0), Button::new(label).corner_radius(CornerRadius::same(2))))
            .on_hover_text(tr!("Move the view to this hole"))
            .clicked();
        let remove = remove_button(ui, key, index, remove_blocked);
        (inner.inner, show, remove)
    })
    .inner
}

/// Breite des Etiketts „Sichtfläche“ ([`visible_tag`]: Text, Innenabstand, Rahmen).
fn visible_tag_width(ui: &Ui) -> f32 {
    let galley = ui.painter().layout_no_wrap(tr!("Visible face").to_owned(), egui::FontId::proportional(10.5), egui::Color32::WHITE);
    galley.size().x + 2.0 * TAG_MARGIN as f32 + 2.0
}

/// Innenabstand links/rechts des Etiketts „Sichtfläche“.
const TAG_MARGIN: i8 = 4;

/// H: kleines gelbes Etikett „Sichtfläche“ an einer Loch-Zeile (Öffnung trifft eine
/// festgelegte Sichtfläche), mit Erklärung im Tooltip.
fn visible_tag(ui: &mut Ui, st: &Style) {
    let text = RichText::new(tr!("Visible face")).size(10.5).color(st.warn);
    Frame::new()
        .stroke(Stroke::new(1.0_f32, st.warn))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(TAG_MARGIN, 0))
        .show(ui, |ui| ui.add(Label::new(text).wrap_mode(egui::TextWrapMode::Extend)))
        .response
        .on_hover_text(tr!("The hole touches a defined visible face"));
}

/// Breite des Knopfs „×“ (Loch entfernen) in den Listen.
const REMOVE_WIDTH: f32 = 20.0;

/// „×“ einer Loch-Zeile (L3): feste Id je Loch, Klick erst nach
/// [`crate::interface::chat::ARM_DELAY`] (P1), Name „Loch n entfernen“ für Bedienungshilfen.
/// `blocked`: gesperrt mit diesem Grund. `true` bei Klick.
fn remove_button(ui: &mut Ui, key: impl std::hash::Hash, index: usize, blocked: Option<&str>) -> bool {
    use crate::interface::chat;
    let enabled = blocked.is_none();
    let name = tr!("Remove hole {n}").replace("{n}", &(index + 1).to_string());
    chat::keyed(ui, ("orsa_hole_remove", key), |ui| {
        let text = RichText::new(egui_phosphor::regular::X).size(11.0);
        let resp = ui.add_enabled(enabled, Button::new(text).min_size(vec2(REMOVE_WIDTH, 18.0)).corner_radius(CornerRadius::same(2)));
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, &name));
        let resp = resp.on_hover_text(format!("{name} (⌘{})", glyphs::BACKSPACE));
        let resp = match blocked {
            Some(why) => resp.on_disabled_hover_text(why),
            None => resp,
        };
        chat::armed_click(ui, &resp, "Loch entfernen (×)").is_some()
    })
}

/// „Original wiederherstellen“ (L6) rechtsbündig unter „Löcher n“: feste Id je Modell, Klick
/// erst nach [`crate::interface::chat::ARM_DELAY`] (P1), Name für Bedienungshilfen. `blocked`:
/// gesperrt mit diesem Grund. `true` bei Klick.
fn restore_button(ui: &mut Ui, st: &Style, key: impl std::hash::Hash, blocked: Option<&str>) -> bool {
    use crate::interface::chat;
    let enabled = blocked.is_none();
    let label = tr!("Restore Original");
    chat::keyed(ui, ("orsa_restore_original", key), |ui| {
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            let text = RichText::new(format!("{} {label}", egui_phosphor::regular::ARROW_COUNTER_CLOCKWISE)).size(11.0).color(st.value);
            let resp = ui.add_enabled(enabled, Button::new(text).corner_radius(CornerRadius::same(2)));
            // Name für Bedienungshilfen ohne das Symbol davor (U4)
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
            let resp = resp.on_hover_text(tr!("Removes all holes in one step – the model matches the original file again (undo with ⌘Z)"));
            let resp = match blocked {
                Some(why) => resp.on_disabled_hover_text(why),
                None => resp,
            };
            chat::armed_click(ui, &resp, "Original wiederherstellen").is_some()
        })
        .inner
    })
}

/// Etikett „bearbeitet“ (L6) an der Modellzeile der Objekte-Karte, links von `right` (Rechteck
/// der Dreiecksanzahl): nur mit gebohrten Löchern. Liefert sein Rechteck.
pub(super) fn edited_tag(ui: &Ui, st: &Style, row: egui::Rect, right: egui::Rect) -> egui::Rect {
    let color = hole_color(st.dark);
    let galley = ui.painter().layout_no_wrap(tr!("edited").to_owned(), egui::FontId::proportional(10.5), color);
    let size = galley.size() + vec2(10.0, 2.0);
    let rect = egui::Rect::from_min_size(egui::pos2(right.left() - 6.0 - size.x, row.center().y - size.y / 2.0), size);
    let p = ui.painter();
    p.rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0_f32, color), egui::StrokeKind::Inside);
    p.galley(rect.center() - galley.size() / 2.0, galley, color);
    rect
}

/// Kopf „> Löcher n“ der Objekte-Karte: Klick (Maus oder Bedienungshilfe) klappt die Liste auf
/// bzw. zu; `true`, wenn sie offen ist. Für Bedienungshilfen ein Aufklapper „Löcher“ (U4).
fn holes_header(ui: &mut Ui, st: &Style, id: Id, n: usize, width: f32) -> bool {
    let open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let arrow = if open { egui_phosphor::regular::CARET_DOWN } else { egui_phosphor::regular::CARET_RIGHT };
    let label = format!("{arrow} {}", tr!("Holes"));
    let resp = ui
        .scope(|ui| {
            ui.set_width(width);
            row(ui, st, &label, &crate::i18n::thousands(n), Tone::Normal);
        })
        .response
        .interact(Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, true, tr!("Holes")));
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if open { tr!("Hide the list of holes") } else { tr!("Show the list of holes") });
    if resp.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(id, !open));
        return !open;
    }
    open
}

/// Slice-Ergebnis: Löcher, die in den Schichten verschlossen sind („Loch Nr. 2 ist im Slice
/// verschlossen“), bzw. „alle offen“.
pub(super) fn slice_rows(app: &App, ui: &mut Ui, st: &Style) {
    let Some(op) = app.slice_operation.as_ref() else { return };
    let Some(check) = op.hole_check() else { return };
    if check.holes == 0 {
        return;
    }
    if check.closed.is_empty() {
        row(ui, st, tr!("Holes in the layers"), &format!("{} ({})", tr!("all open"), crate::i18n::thousands(check.holes)), Tone::Ok);
        return;
    }
    for c in &check.closed {
        let text = tr!("Hole no. {n} of {model} is closed in the slice").replace("{n}", &c.number.to_string()).replace("{model}", &c.model);
        row_signal(ui, st, Some(Signal::Red), &text, "", Tone::Bad);
    }
    note(ui, st, tr!("Something fills the hole in the layers (e.g. a support) – resin cannot drain there."));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{
        Context, Pos2, Rect, Theme,
        accesskit::{Action, ActionRequest, Node, NodeId, Role},
        pos2,
    };
    use std::collections::HashMap;

    /// Ein Frame ohne Fenster mit AccessKit; `add` zeichnet in die Mittelfläche.
    fn frame(ctx: &Context, events: Vec<egui::Event>, mut add: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let raw = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))), ..Default::default() };
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| add(ui));
        })
    }

    fn ax_click(target: NodeId) -> egui::Event {
        egui::Event::AccessKitActionRequest(ActionRequest { action: Action::Click, target, data: None })
    }

    /// Knoten mit Rolle `role` und Namen `label`: Id und Mitte; er muss per Klick-Aktion bedienbar sein.
    fn control(out: &egui::FullOutput, role: Role, label: &str) -> (NodeId, Pos2) {
        let nodes = &out.platform_output.accesskit_update.as_ref().expect("AccessKit an").nodes;
        let (id, node) = (nodes.iter())
            .find(|(_, n)| n.role() == role && n.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("kein {role:?} „{label}“: {:#?}", nodes.iter().map(|(_, n)| (n.role(), n.label())).collect::<Vec<_>>()));
        assert!(node.supports_action(Action::Click), "{label}: Klick-Aktion");
        let b = node.bounds().expect("Lage");
        (*id, pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
    }

    /// Oberster benannter Knoten an `p` (wie die Trefferprüfung der Bedienungshilfen).
    fn hit(out: &egui::FullOutput, p: Pos2) -> Option<NodeId> {
        let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit an");
        let map: HashMap<NodeId, Node> = update.nodes.iter().cloned().collect();
        fn walk(map: &HashMap<NodeId, Node>, id: NodeId, p: Pos2) -> Option<NodeId> {
            let node = &map[&id];
            if let Some(hit) = node.children().iter().rev().find_map(|c| walk(map, *c, p)) {
                return Some(hit);
            }
            let (x, y) = (p.x as f64, p.y as f64);
            let inside = node.bounds().is_some_and(|b| b.x0 <= x && x < b.x1 && b.y0 <= y && y < b.y1);
            (inside && node.role() != Role::GenericContainer).then_some(id)
        }
        walk(&map, update.tree.as_ref().unwrap().root, p)
    }

    /// U4: „Loch vorschlagen“ (Halt-Karte) ist ein Knopf mit Namen ohne Symbol davor, per
    /// Bedienungshilfe auslösbar und an seiner Stelle zu treffen.
    #[test]
    fn suggest_button_by_accessibility() {
        let st = super::super::style(Theme::Dark);
        let ctx = Context::default();
        ctx.enable_accesskit();
        for (kind, label) in [(analyze::PocketKind::SuctionCup, tr!("Suggest hole")), (analyze::PocketKind::ClosedCavity, tr!("Suggest drain holes"))] {
            let filter = ZoneFilter { kind, value: 313.0, at_mm: None, z_mm: None };
            let mut clicks = Vec::new();
            let out = frame(&ctx, vec![], |ui| clicks.push(suggest_button(ui, &st, &filter, true)));
            let (id, pos) = control(&out, Role::Button, label);
            assert_eq!(hit(&out, pos), Some(id), "{label}: Trefferprüfung");
            frame(&ctx, vec![ax_click(id)], |ui| clicks.push(suggest_button(ui, &st, &filter, true)));
            assert_eq!(clicks, [false, true], "{label}");
        }
    }

    /// L6: „Original wiederherstellen“ ist ein Knopf mit Namen ohne Symbol, per Bedienungshilfe
    /// auslösbar – aber erst, wenn er [`crate::interface::chat::ARM_DELAY`] lang zu sehen ist (P1);
    /// gesperrt (offene Vorschau, Rechnung) nimmt er nichts an.
    #[test]
    fn restore_button_needs_a_real_click() {
        let st = super::super::style(Theme::Dark);
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut draw = |dt: f64, events: Vec<egui::Event>, blocked: Option<&str>| {
            time += dt;
            let raw = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                ..Default::default()
            };
            let mut clicked = false;
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| clicked = restore_button(ui, &st, 7_u64, blocked));
            });
            (out, clicked)
        };
        let (out, clicked) = draw(0.0, vec![], None);
        let (id, pos) = control(&out, Role::Button, tr!("Restore Original"));
        assert_eq!(hit(&out, pos), Some(id), "Trefferprüfung");
        assert!(!clicked);
        let mut got = Vec::new();
        got.push(draw(0.1, vec![ax_click(id)], None).1);
        got.push(draw(0.5, vec![ax_click(id)], Some("busy")).1);
        got.push(draw(0.5, vec![ax_click(id)], None).1);
        assert_eq!(got, [false, false, false], "zu früh, gesperrt, eben erst freigegeben");
        assert!(draw(0.5, vec![ax_click(id)], None).1);
    }

    /// L3: „×“ einer Loch-Zeile heißt für Bedienungshilfen „Loch n entfernen“, nimmt einen Klick
    /// erst nach [`crate::interface::chat::ARM_DELAY`] an und gesperrt gar nicht.
    #[test]
    fn remove_button_by_accessibility() {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut draw = |dt: f64, events: Vec<egui::Event>, blocked: Option<&str>| {
            time += dt;
            let raw = egui::RawInput { events, time: Some(time), screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))), ..Default::default() };
            let mut clicked = false;
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| clicked = remove_button(ui, ("t", 1_u32), 1, blocked));
            });
            (out, clicked)
        };
        let (out, _) = draw(0.0, vec![], None);
        let label = tr!("Remove hole {n}").replace("{n}", "2");
        let (id, pos) = control(&out, Role::Button, &label);
        assert_eq!(hit(&out, pos), Some(id));
        let got = [draw(0.1, vec![ax_click(id)], None).1, draw(0.5, vec![ax_click(id)], Some("busy")).1, draw(0.5, vec![ax_click(id)], None).1];
        assert_eq!(got, [false, false, false]);
        assert!(draw(0.5, vec![ax_click(id)], None).1);
    }

    /// M2: In einer schmalen Loch-Zeile mit langem Text und Etikett „Sichtfläche“ bleiben
    /// „Sichtfläche“, „Zeigen“ und „×“ ganz innerhalb der Zeile; gekürzt wird der Text. Tab
    /// folgt der Lesereihenfolge (Text → Zeigen → ×), das Etikett ist nicht fokussierbar.
    #[test]
    fn hole_row_keeps_buttons_inside_in_reading_order() {
        let st = super::super::style(Theme::Dark);
        let ctx = Context::default();
        ctx.enable_accesskit();
        let width = 180.0;
        let long = "1 · Belüftung · Ø 3 mm · sehr langer Text, der nicht in die Zeile passt";
        let tab = || egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let mut on = true;
        let mut draw = |events: Vec<egui::Event>| {
            let (mut row_rect, mut text_rect) = (Rect::NOTHING, Rect::NOTHING);
            let out = frame(&ctx, events, |ui| {
                let left = ui.cursor().left();
                let (resp, _, _) = hole_row(ui, &st, width, ("t", 1_u32), 0, true, None, |ui| ui.add(Checkbox::new(&mut on, long)));
                row_rect = Rect::from_x_y_ranges(left..=left + width, resp.rect.y_range());
                text_rect = resp.rect;
            });
            (out, row_rect, text_rect)
        };
        let (out, row_rect, text_rect) = draw(vec![]);
        let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
        let node = |label: &str| {
            (nodes.iter())
                .find(|(_, n)| n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label))
                .unwrap_or_else(|| panic!("{label} fehlt"))
                .clone()
        };
        let remove_label = tr!("Remove hole {n}").replace("{n}", "1");
        let show_label = crate::i18n::tr_ctx("risk zone", "Show");
        let (remove, show) = (node(&remove_label).1.bounds().unwrap(), node(show_label).1.bounds().unwrap());
        let tag = node(tr!("Visible face")).1.bounds().unwrap();
        for (name, b) in [("×", remove), ("Zeigen", show), ("Sichtfläche", tag)] {
            assert!(b.x0 as f32 >= row_rect.left() - 0.5 && b.x1 as f32 <= row_rect.right() + 0.5, "{name} außerhalb: {b:?} / {row_rect:?}");
        }
        assert!(text_rect.right() <= tag.x0 as f32 && tag.x1 <= show.x0 && show.x1 <= remove.x0, "Reihenfolge links → rechts");

        // Tab: Häkchen → Zeigen → × (das Etikett wird übersprungen)
        let ids: std::collections::HashMap<u64, String> = (nodes.iter())
            .filter_map(|(id, n)| n.label().map(|l| (id.0, l.to_string())))
            .collect();
        let mut order = Vec::new();
        for _ in 0..3 {
            draw(vec![tab()]);
            draw(vec![]);
            let focused = ctx.memory(|m| m.focused()).expect("Fokus");
            order.push(ids.get(&focused.value()).cloned().unwrap_or_else(|| format!("{focused:?}")));
        }
        assert_eq!(order, [long.to_owned(), show_label.to_owned(), remove_label]);
    }

    /// U4: Die Zeile „> Löcher n“ der Objekte-Karte ist ein Aufklapper „Löcher“, den eine
    /// Bedienungshilfe auf- und wieder zuklappt.
    #[test]
    fn holes_row_opens_by_accessibility() {
        let st = super::super::style(Theme::Dark);
        let ctx = Context::default();
        ctx.enable_accesskit();
        let id = Id::new("test_objects_holes");
        let mut open = Vec::new();
        let out = frame(&ctx, vec![], |ui| open.push(holes_header(ui, &st, id, 2, 220.0)));
        let (node, pos) = control(&out, Role::Button, tr!("Holes"));
        assert_eq!(hit(&out, pos), Some(node), "Trefferprüfung");
        frame(&ctx, vec![ax_click(node)], |ui| open.push(holes_header(ui, &st, id, 2, 220.0)));
        frame(&ctx, vec![], |ui| open.push(holes_header(ui, &st, id, 2, 220.0)));
        frame(&ctx, vec![ax_click(node)], |ui| open.push(holes_header(ui, &st, id, 2, 220.0)));
        assert_eq!(open, [false, true, true, false]);
    }
}
