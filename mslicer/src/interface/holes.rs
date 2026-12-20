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
use analyze::PocketKind;
use holes::{Hole, HolePurpose, ZoneEffect};
use supportgen::{RiskThresholds, risk::Level};
use nalgebra::{Matrix4, Vector2, Vector3};
use slicer::geometry::mesh::MeshId;

use crate::{
    core::{
        App,
        project::{
            Project,
            holes::{
                HoleBusy, PreviewJob, ZoneFilter,
                manual::{self, HoleSel, ProbeKey, Probes, SurfaceHit},
            },
            model::{Model, ModelId},
        },
        config::render::Projection,
        state::{SeeThrough, UiState},
    },
    interface::{
        chat,
        risk_overlay::{Occluders, occluding},
        theme::ACCENT,
    },
    render::camera::Camera,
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

/// Kurze Zeile eines Lochs für die Objekte-Karte (E, einzeilig): „1 · Ø 3 · vorne“.
pub fn hole_short(model: &Model, h: &Hole, index: usize) -> String {
    let w = world(model, h);
    let side = side_text(-Vector3::from(w.dir));
    format!("{} · Ø {} · {side}", index + 1, diameter_text(w.diameter_mm))
}

/// Zeile ohne Seite (H: das Etikett „Sichtfläche“ steht an ihrer Stelle): „1 · Ablauf · Ø 3 mm“.
pub fn hole_line_no_side(model: &Model, h: &Hole, index: usize) -> String {
    let w = world(model, h);
    format!("{} · {} · Ø {} mm", index + 1, purpose_text(h.purpose), diameter_text(w.diameter_mm))
}

/// Kurze Zeile ohne Seite: „1 · Ø 3“.
pub fn hole_short_no_side(model: &Model, h: &Hole, index: usize) -> String {
    format!("{} · Ø {}", index + 1, diameter_text(world(model, h).diameter_mm))
}

/// Art einer Mulde in der Oberflächensprache.
pub fn pocket_name(kind: PocketKind) -> &'static str {
    match kind {
        PocketKind::SuctionCup => tr!("Suction cup"),
        PocketKind::ResinTrap => tr!("Resin trap"),
        PocketKind::ClosedCavity => tr!("Cavity"),
    }
}

/// Einheit der Kennzahl einer Mulde (Saugnapf: Fläche, sonst Volumen).
fn pocket_unit(kind: PocketKind) -> &'static str {
    if kind == PocketKind::SuctionCup { "mm²" } else { "mm³" }
}

/// Kennzahl wie in der Engine: unter 10 eine Nachkommastelle, sonst ganz mit Tausendertrennung.
fn pocket_number(v: f32) -> String {
    if v.abs() < 10.0 {
        crate::i18n::fixed(v as f64, 1)
    } else {
        // gerundet wie die Engine (`{:.0}`)
        crate::i18n::thousands(format!("{:.0}", v.abs()).parse::<u64>().unwrap_or(0))
    }
}

/// Ampelstufe einer Mulde mit Kennzahl `v` – dieselben Schwellen wie die Risikokarte.
pub fn pocket_level(kind: PocketKind, v: f32) -> Level {
    let th = RiskThresholds::default();
    match kind {
        PocketKind::SuctionCup => th.suction_level(v),
        PocketKind::ResinTrap => th.resin_trap_level(v),
        PocketKind::ClosedCavity => th.closed_void_level(v),
    }
}

/// Vorher und Nachher einer Mulde als Text mit Stufe, z. B. („Saugnapf 313 mm²“, Rot) und
/// („keine“, Grün) bzw. („Harzfalle 2.510“, Rot) und („640 mm³“, Gelb). Mit „→“ dazwischen
/// ergibt das auf Deutsch genau den Vorschau-Text der Engine.
pub fn effect_parts(e: &ZoneEffect) -> [(String, Level); 2] {
    let (kind, v) = (e.kind, e.before);
    let before_level = pocket_level(kind, v);
    match e.after {
        None => [(format!("{} {} {}", pocket_name(kind), pocket_number(v), pocket_unit(kind)), before_level), (tr!("none").to_owned(), Level::Green)],
        Some((k, w)) if k == kind => {
            [(format!("{} {}", pocket_name(kind), pocket_number(v)), before_level), (format!("{} {}", pocket_number(w), pocket_unit(k)), pocket_level(k, w))]
        }
        Some((k, w)) => [
            (format!("{} {} {}", pocket_name(kind), pocket_number(v), pocket_unit(kind)), before_level),
            (format!("{} {} {}", pocket_name(k), pocket_number(w), pocket_unit(k)), pocket_level(k, w)),
        ],
    }
}

/// Wirkt das Loch gar nicht auf die Mulde (C)? Danach dieselbe Art mit (fast, ≤ 5 %) demselben
/// Wert – und nicht, weil alle Löcher darin zu dünn sind (das ist „Loch zu klein?“, die Engine
/// setzt dann den Wert von vorher). Dann liegt das Loch nicht in der Zone: kein „Ø vergrößern“,
/// in der Vorschau „Keine Änderung … erwartet“.
pub fn outside_zone(e: &ZoneEffect) -> bool {
    let thin = !e.holes.is_empty() && e.diameter_mm < holes::MIN_DRAIN_DIAMETER_MM;
    matches!(e.after, Some((k, w)) if k == e.kind && (w - e.before).abs() <= 0.05 * e.before.abs()) && !thin
}

/// „Loch liegt nicht in der Saugnapf-Zone“ (C).
pub fn outside_text(e: &ZoneEffect) -> String {
    let name = pocket_name(e.kind);
    let name = match crate::i18n::language() {
        crate::i18n::Language::English => name.to_lowercase(),
        crate::i18n::Language::German => name.to_owned(),
    };
    tr!("Hole is not in the {zone} zone").replace("{zone}", &name)
}

/// Rückmeldung zu einer behobenen Mulde: „Harzfalle behoben – 1 Loch Ø 3 mm“.
pub fn fixed_text(e: &ZoneEffect) -> String {
    let name = pocket_name(e.kind);
    match e.holes.len() {
        0 => tr!("{what} fixed").replace("{what}", name),
        n => tr!("{what} fixed – {holes} Ø {d} mm")
            .replace("{what}", name)
            .replace("{holes}", &crate::i18n::count(n, tr!("hole"), tr!("holes")))
            .replace("{d}", &diameter_text(e.diameter_mm)),
    }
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
    // ORSA (T3): keine Löcher in Werkzeugteilen
    if model.holes.busy.is_some() || model.is_tool_part() {
        return;
    }
    let diameter = app.state.hole_diameter.get();
    tracing::info!("Suggest holes for \"{}\" ({filter:?}, Ø {diameter} mm)", model.name);
    let task = HolePreviewTask::new_preview(model, PreviewJob::Suggest(filter, diameter));
    app.tasks.add(task);
}

/// Ø-Feld im Menüband (L1, L3): gewünschter Ø neuer Löcher (Weltlage, mm), Standard 3 mm,
/// begrenzt auf 1,5–8 mm ([`crate::core::project::holes::RIBBON_DIAMETER`]). Mit ausgewähltem
/// Loch zeigt und ändert das Feld dessen Ø ([`Self::bind`]). Ein geänderter Ø wirkt, sobald
/// nichts mehr rechnet ([`apply_diameter`]): auf das ausgewählte Loch, sonst auf eine offene
/// Vorschau.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoleDiameter {
    /// Ø neuer Löcher (Vorschläge, „Loch setzen“)
    value: f32,
    /// Ø im Feld (der des ausgewählten Lochs bzw. `value`)
    shown: f32,
    /// Loch, an das das Feld gebunden ist
    bound: Option<HoleSel>,
    /// geändert, noch nicht angewandt
    resize: bool,
}

impl Default for HoleDiameter {
    fn default() -> Self {
        Self { value: holes::DEFAULT_DIAMETER_MM, shown: holes::DEFAULT_DIAMETER_MM, bound: None, resize: false }
    }
}

impl HoleDiameter {
    /// Ø neuer Löcher.
    pub fn get(self) -> f32 {
        self.value
    }

    /// Ø im Feld.
    pub fn shown(self) -> f32 {
        self.shown
    }

    /// Loch, dessen Ø das Feld zeigt.
    pub fn bound(self) -> Option<HoleSel> {
        self.bound
    }

    /// Feld an das ausgewählte Loch (`sel` mit Ø `d`, Weltlage) binden bzw. lösen – bei einer
    /// anderen Auswahl zeigt es deren Ø, ohne Auswahl wieder den für neue Löcher.
    pub fn bind(&mut self, sel: Option<HoleSel>, d: Option<f32>) {
        if self.bound == sel {
            return;
        }
        self.bound = sel;
        self.shown = d.filter(|_| sel.is_some()).unwrap_or(self.value);
        self.resize = false;
    }

    /// Setzt den Ø im Feld (begrenzt); `true`, wenn er sich geändert hat – dann wird er
    /// angewandt. Ohne Auswahl ist es zugleich der Ø neuer Löcher.
    pub fn set(&mut self, d: f32) -> bool {
        let d = crate::core::project::holes::clamp_diameter(d);
        let changed = (d - self.shown).abs() > 1e-4;
        self.shown = d;
        if self.bound.is_none() {
            self.value = d;
        }
        self.resize |= changed;
        changed
    }
}

/// Vorher/Nachher der Vorschau von Modell `index` im Hintergrund neu rechnen (nach einer
/// Änderung der Löcher), falls nötig.
pub fn refresh_effects(app: &mut App, index: usize) {
    if let Some(model) = app.project.models.get(index)
        && let Some(task) = HolePreviewTask::reselect(model)
    {
        app.tasks.add(task);
    }
}

/// Jeden Frame (Menüband): Nach einer Änderung des Ø-Felds den Ø anwenden – erst, wenn keine
/// Rechnung mehr läuft. Mit ausgewähltem Loch nur auf dieses (L3; ein gebohrtes kommt als Kopie
/// in die Vorschau), sonst auf alle Löcher einer offenen Vorschau von Modell `index` (L1); ohne
/// Vorschau ist nichts anzupassen (neue Löcher nehmen den Ø ohnehin).
pub fn apply_diameter(app: &mut App, index: usize) {
    if !app.state.hole_diameter.resize {
        return;
    }
    let diameter = app.state.hole_diameter.shown();
    if let Some(sel) = app.state.hole_diameter.bound {
        let Some(i) = app.project.models.iter().position(|m| m.id == sel.model) else {
            app.state.hole_diameter.resize = false;
            return;
        };
        if app.project.models[i].holes.busy.is_some() {
            return;
        }
        app.state.hole_diameter.resize = false;
        if let Some(new) = manual::resize_selected(&mut app.project.models[i], sel, diameter) {
            tracing::info!("Ø {diameter} mm for hole {} of \"{}\"", sel.id, app.project.models[i].name);
            app.state.hole_selection = Some(new);
            app.state.hole_diameter.bound = Some(new);
            refresh_effects(app, i);
        }
        return;
    }
    let Some(model) = app.project.models.get_mut(index) else { return };
    if model.holes.busy.is_some() {
        return; // eine Vorschau kann noch kommen
    }
    let Some(preview) = model.holes.preview.as_mut() else {
        app.state.hole_diameter.resize = false;
        return;
    };
    if preview.pending() {
        return; // Vorher/Nachher der Auswahl rechnet noch
    }
    app.state.hole_diameter.resize = false;
    let resized = crate::core::project::holes::resized(&model.mesh, &preview.holes, diameter);
    if resized == preview.holes {
        return;
    }
    tracing::info!("Hole preview for \"{}\" with Ø {diameter} mm", model.name);
    // Löcher, Häkchen und „ersetzt gebohrtes Loch“ bleiben; nur Vorher/Nachher neu
    preview.holes = resized;
    manual::stale(preview);
    refresh_effects(app, index);
}

/// „Alle entfernen“ (Menüband, L1) bzw. „Original wiederherstellen“ (Objekte-Karte, L6): alle
/// Löcher weg, ursprüngliches Netz zurück – ein Verlaufsschritt. Ohne Rechnung im Hintergrund
/// (das Original liegt vor).
pub fn remove_all(app: &mut App, index: usize) {
    let Some(id) = app.project.models.get(index).map(|m| m.id) else { return };
    match crate::core::project::holes::remove_all(&mut app.project, &mut app.history, id) {
        Ok(done) => {
            tracing::info!("All holes removed: {}", done.reply);
            if app.state.hole_focus.as_ref().is_some_and(|f| f.model == id) {
                app.state.hole_focus = None;
            }
            app.state.chat_notes.push((tr!("All holes removed – the model is the original again").to_owned(), app.history.last_step()));
            for task in done.tasks {
                app.tasks.add_boxed(task);
            }
        }
        Err(e) => {
            if let Some(model) = app.project.models.get_mut(index) {
                model.holes.note = Some(format!("{e:#}"));
            }
        }
    }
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
    tracing::info!("Enlarge Ø for \"{}\": {} hole(s)", model.name, bigger.len());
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
            if let Some(origin) = chat::armed_click(ui, &resp, "Drill holes") {
                tracing::info!("Drill holes via button ({origin})");
                clicked = Some(true);
            }
            let resp = ui.add_enabled(can_discard, Button::new(tr!("Discard")).min_size(size)).on_hover_text(tr!("Keep the model without these holes"));
            if let Some(origin) = chat::armed_click(ui, &resp, "Discard hole preview") {
                tracing::info!("Discard hole preview via button ({origin})");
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

// ---------------------------------------------------------------- Selbst setzen (L3)

/// Zustand von „Loch setzen“ und vom Ziehen eines Lochs.
#[derive(Clone, Debug, Default)]
pub struct HoleToolState {
    /// Loch wird gerade gezogen
    pub drag: Option<HoleDrag>,
    /// erster Klick auf eine Sichtfläche: ein zweiter in der Nähe setzt
    pub confirm: Option<HoleConfirm>,
    /// Treffer unter dem Mauszeiger im Modus „Loch setzen“ (Zylinder-Cursor) und was dort geht
    pub cursor: Option<Cursor>,
    /// Prüfungen der Engine je Modell (A), mit dem Stand, für den sie gebaut sind
    probes: Vec<(ModelId, ProbeKey, std::sync::Arc<Probes>)>,
    /// Prüfungen, die gerade gebaut werden
    building: Vec<(ModelId, ProbeKey)>,
    /// Netze, deren BVH schon angefordert ist (Treffer brauchen sie)
    bvh_requested: Vec<MeshId>,
    /// kurzer Hinweis unten in der 3D-Ansicht (Text, seit)
    pub hint: Option<(String, Instant)>,
}

/// Zylinder-Cursor: Treffer und Urteil der Engine dort.
#[derive(Clone, Debug)]
pub struct Cursor {
    pub hit: SurfaceHit,
    pub state: CursorState,
}

/// Was an der Stelle unter dem Cursor geht.
#[derive(Clone, Debug, PartialEq)]
pub enum CursorState {
    /// Loch passt
    Fits,
    /// Sichtfläche – nur nach Bestätigung
    Visible,
    /// kein Loch hier (Grund)
    No(&'static str),
    /// Prüfung wird noch vorbereitet (grau, Klick setzt nichts)
    Preparing,
}

impl HoleToolState {
    /// Fertige Prüfungen ablegen (ersetzt die alten des Modells).
    /// Eine Prüfung zu einem älteren Stand, die erst nach einer neueren fertig wird, ersetzt diese
    /// nicht (sonst würde die neuere gleich wieder gebaut – Klicks in der Zwischenzeit setzen nichts).
    pub fn store_probes(&mut self, model: ModelId, key: ProbeKey, probes: Probes) {
        let pos = self.building.iter().position(|(m, k)| *m == model && *k == key);
        let newer = pos.is_some_and(|p| self.building[p + 1..].iter().any(|(m, _)| *m == model));
        if let Some(p) = pos {
            self.building.remove(p);
        }
        if newer {
            return;
        }
        self.probes.retain(|(m, _, _)| *m != model);
        self.probes.push((model, key, std::sync::Arc::new(probes)));
    }

    /// Bau gescheitert: beim nächsten Bedarf neu versuchen.
    pub fn probe_failed(&mut self, model: ModelId, key: &ProbeKey) {
        self.building.retain(|(m, k)| !(*m == model && k == key));
    }
}

/// Prüfungen für `model` zum jetzigen Stand (ungebohrtes Netz, Lage, Sichtflächen, Platte) –
/// fehlen sie, werden sie im Hintergrund gebaut (`None` bis dahin).
fn probes_for(app: &mut App, model: ModelId) -> Option<std::sync::Arc<Probes>> {
    let m = app.project.models.iter().find(|m| m.id == model)?;
    let key = manual::probe_input(m).key;
    let ids: Vec<ModelId> = app.project.models.iter().map(|m| m.id).collect();
    let tool = &mut app.state.hole_tool;
    tool.probes.retain(|(id, _, _)| ids.contains(id)); // gelöschte Modelle
    if let Some((_, _, p)) = tool.probes.iter().find(|(id, k, _)| *id == model && *k == key) {
        return Some(p.clone());
    }
    if !tool.building.iter().any(|(id, k)| *id == model && *k == key) {
        tool.building.push((model, key));
        app.tasks.add(crate::task::BuildHoleProbes::new(m));
    }
    None
}

/// Urteil der Engine an `hit` mit Ø `diameter` (A); `None`, solange die Prüfung vorbereitet wird.
fn spot(app: &mut App, hit: &SurfaceHit, diameter: f32, id: u32) -> Option<manual::Spot> {
    let probes = probes_for(app, hit.model)?;
    let m = app.project.models.iter().find(|m| m.id == hit.model)?;
    Some(manual::spot_at(m, &probes, hit, diameter, id))
}

/// H: Je Loch von Modell `index` (Vorschau bzw. gebohrt): trifft seine Öffnung eine
/// festgelegte Sichtfläche? Geprüft mit der Engine (wie beim Setzen); ohne Sichtflächen nichts
/// zu prüfen, solange die Prüfung vorbereitet wird alles `false`. Folgt geänderten Sichtflächen
/// (anderer Schlüssel der Prüfung).
pub fn visible_face_flags(app: &mut App, index: usize, preview: bool) -> Vec<bool> {
    let Some(m) = app.project.models.get(index) else { return Vec::new() };
    let n = match preview {
        true => m.holes.preview.as_ref().map_or(0, |p| p.holes.len()),
        false => m.holes.count(),
    };
    if n == 0 || m.visible_faces.is_empty() {
        return vec![false; n];
    }
    let Some(probes) = probes_for(app, m.id) else { return vec![false; n] };
    let m = &app.project.models[index];
    let list = match preview {
        true => m.holes.preview.as_ref().map(|p| p.holes.as_slice()).unwrap_or(&[]),
        false => m.holes.list(),
    };
    list.iter().map(|h| manual::on_visible_face(m, &probes, h)).collect()
}

/// Zug an einem Loch: es folgt der Oberfläche unter dem Mauszeiger.
#[derive(Clone, Copy, Debug)]
pub struct HoleDrag {
    pub sel: HoleSel,
    /// schon bewegt (danach Vorher/Nachher neu)
    pub moved: bool,
}

/// Erster Klick auf eine Sichtfläche (Weltlage und Bildschirmpunkt).
#[derive(Clone, Copy, Debug)]
pub struct HoleConfirm {
    pub model: ModelId,
    pub at: Vector3<f32>,
    pub screen: Pos2,
}

/// So nah (mm) muss der zweite Klick auf einer Sichtfläche am ersten liegen …
pub const CONFIRM_RADIUS_MM: f32 = 5.0;
/// … oder so nah (px) auf dem Bildschirm (bei kleiner Ansicht sind 5 mm nur wenige Pixel; eine
/// leichte Handbewegung zwischen den Klicks hob die Bestätigung sonst auf).
pub const CONFIRM_PX: f32 = 24.0;

impl HoleConfirm {
    /// Gilt die Bestätigung noch für den Zeiger bei `pos` mit Treffer `hit`? Ohne Zeit-Grenze:
    /// nur der Abstand zählt (Weltlage oder Bildschirm); ohne Zeigerposition (über einer Karte)
    /// bleibt sie.
    pub fn holds(&self, hit: Option<&SurfaceHit>, pos: Option<Pos2>) -> bool {
        let Some(pos) = pos else { return true };
        let near_screen = pos.distance(self.screen) <= CONFIRM_PX;
        match hit {
            Some(h) if h.model == self.model => near_screen || (h.world - self.at).norm() <= CONFIRM_RADIUS_MM,
            _ => near_screen,
        }
    }
}

/// Zielradius (px) um die Öffnung eines Lochs für Klick und Zug, mindestens.
const PICK_PX: f32 = 8.0;

/// Darf an den Löchern von `model` gerade etwas geändert werden (keine Rechnung)?
fn editable(model: &Model) -> bool {
    model.holes.busy.is_none()
}

/// Strahl (Weltlage) durch den Bildschirmpunkt `pos` der 3D-Ansicht `rect`.
fn ray_at(app: &App, rect: Rect, pos: Pos2) -> Option<(Vector3<f32>, Vector3<f32>)> {
    if !rect.contains(pos) || rect.width() < 1.0 || rect.height() < 1.0 {
        return None;
    }
    let uv = Vector2::new((pos.x - rect.left()) / rect.width(), (pos.y - rect.top()) / rect.height());
    Some(app.camera.hovered_ray(app.config.render.projection, rect.width() / rect.height(), uv))
}

/// BVH der sichtbaren Modelle anfordern, die keine haben (je Netz einmal).
fn ensure_bvh(app: &mut App) {
    let have: Vec<MeshId> = app.project.models.iter().filter(|m| m.bvh.is_some()).map(|m| m.mesh.mesh_id()).collect();
    app.state.hole_tool.bvh_requested.retain(|id| !have.contains(id));
    for m in app.project.models.iter().filter(|m| !m.hidden && m.bvh.is_none()) {
        let id = m.mesh.mesh_id();
        if !app.state.hole_tool.bvh_requested.contains(&id) {
            app.state.hole_tool.bvh_requested.push(id);
            app.tasks.add(crate::task::BuildAccelerationStructures::new(m));
        }
    }
}

/// Nächster Oberflächen-Treffer unter `pos` über alle sichtbaren Modelle.
fn hit_at(app: &App, rect: Rect, pos: Pos2) -> Option<SurfaceHit> {
    let (o, d) = ray_at(app, rect, pos)?;
    (app.project.models.iter())
        .filter(|m| !m.hidden)
        .filter_map(|m| manual::surface_hit(m, o, d))
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
}

/// Loch unter dem Bildschirmpunkt `pos`: Öffnung (Weltlage) im Zielradius, nicht vom Modell
/// verdeckt (die Oberfläche unter dem Punkt liegt nicht deutlich vor der Öffnung). Vorschau-Löcher
/// vor gebohrten; ein gebohrtes mit Kopie in der Vorschau zählt nur als Kopie.
pub fn pick_hole(app: &App, vp: &Matrix4<f32>, rect: Rect, pos: Pos2) -> Option<HoleSel> {
    let ray = ray_at(app, rect, pos)?;
    let surface = hit_at(app, rect, pos).map(|h| h.distance);
    let mut best: Option<((bool, f32), HoleSel)> = None;
    for m in app.project.models.iter().filter(|m| !m.hidden) {
        let preview = m.holes.preview.as_ref();
        let shadowed = |id: u32| preview.is_some_and(|p| p.holes.iter().any(|h| h.id == id));
        let candidates = (preview.into_iter().flat_map(|p| p.holes.iter()).map(|h| (h, true)))
            .chain(m.holes.list().iter().filter(|h| !shadowed(h.id)).map(|h| (h, false)));
        for (h, is_preview) in candidates {
            let w = world(m, h);
            let at = Vector3::from(w.at_mm);
            let Some(center) = project(vp, rect, at) else { continue };
            let dir = Vector3::from(w.dir);
            let r = w.diameter_mm * 0.5;
            let edge = circle(at, dir, r, 8).iter().filter_map(|p| project(vp, rect, *p)).map(|p| p.distance(center)).fold(0.0, f32::max);
            let dist = pos.distance(center);
            if dist > edge.max(PICK_PX) + 3.0 {
                continue;
            }
            let t_open = (at - ray.0).dot(&ray.1);
            if surface.is_some_and(|t| t < t_open - (r + 1.0)) {
                continue; // hinter dem Modell
            }
            let key = (!is_preview, dist);
            if best.as_ref().is_none_or(|(k, _)| key < *k) {
                best = Some((key, HoleSel { model: m.id, id: h.id, preview: is_preview }));
            }
        }
    }
    best.map(|(_, s)| s)
}

/// Loch auswählen (und sein Modell).
pub fn select(app: &mut App, sel: Option<HoleSel>) {
    app.state.hole_selection = sel;
    if let Some(sel) = sel
        && !app.state.selected.contains_model(sel.model)
    {
        app.state.selected.clear();
        app.state.selected.model_clicked(sel.model, false);
    }
}

/// Auswahl prüfen: ein Loch, das es nicht mehr gibt (⌘Z, Verwerfen, Bohren), ist nicht mehr
/// ausgewählt; eine gebohrte Auswahl, deren Kopie in der Vorschau liegt, geht auf die Kopie.
fn validate_selection(app: &mut App) {
    let Some(mut sel) = app.state.hole_selection else { return };
    let Some(m) = app.project.models.iter().find(|m| m.id == sel.model) else {
        app.state.hole_selection = None;
        return;
    };
    if !sel.preview && (HoleSel { preview: true, ..sel }).hole(m).is_some() {
        sel.preview = true;
    }
    if sel.preview && sel.hole(m).is_none() && (HoleSel { preview: false, ..sel }).hole(m).is_some() {
        sel.preview = false; // Vorschau gebohrt bzw. verworfen
    }
    app.state.hole_selection = sel.hole(m).is_some().then_some(sel);
}

/// 3D-Ansicht, vor der Kamera: Zug an einem Loch (Auswahl- und Loch-Modus). `true`, solange
/// gezogen wird – dann bewegt sich die Kamera nicht.
pub fn viewport_drag(app: &mut App, response: &egui::Response, ui: &Ui, rect: Rect, vp: &Matrix4<f32>) -> bool {
    use crate::core::state::Tool;
    if app.state.face_pick.is_some() || !matches!(app.state.tool, Tool::Select | Tool::Hole) {
        app.state.hole_tool.drag = None;
        return false;
    }
    if response.drag_started_by(egui::PointerButton::Primary)
        && !ui.input(|i| i.modifiers.shift)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        && let Some(sel) = pick_hole(app, vp, rect, origin)
        && app.project.models.iter().find(|m| m.id == sel.model).is_some_and(editable)
    {
        select(app, Some(sel));
        app.state.hole_tool.drag = Some(HoleDrag { sel, moved: false });
        ensure_bvh(app);
    }
    let Some(mut drag) = app.state.hole_tool.drag else { return false };
    if response.dragged_by(egui::PointerButton::Primary) {
        let hit = response.interact_pointer_pos().and_then(|p| hit_at(app, rect, p)).filter(|h| h.model == drag.sel.model);
        let probes = probes_for(app, drag.sel.model);
        let mut state = CursorState::Preparing;
        if let (Some(hit), Some(probes)) = (hit, probes)
            && let Some(model) = app.project.models.iter_mut().find(|m| m.id == hit.model)
            && editable(model)
        {
            // nur, wo die Engine ein Loch zulässt; sonst bleibt es an der letzten gültigen Stelle
            state = match manual::move_selected(model, &probes, drag.sel, &hit) {
                Ok(sel) => {
                    drag = HoleDrag { sel, moved: true };
                    app.state.hole_selection = Some(sel);
                    CursorState::Fits
                }
                Err(e) => {
                    tracing::debug!("Drag hole: {e:#}");
                    let d = drag.sel.hole(model).map_or(app.state.hole_diameter.get(), |h| manual::world_diameter(model, h));
                    match manual::spot_at(model, &probes, &hit, d, drag.sel.id) {
                        manual::Spot::No(e) => CursorState::No(e.text()),
                        _ => CursorState::Visible,
                    }
                }
            };
        }
        app.state.hole_tool.cursor = hit.map(|hit| Cursor { hit, state });
        app.state.hole_tool.drag = Some(drag);
        return true;
    }
    // losgelassen
    app.state.hole_tool.drag = None;
    if drag.moved
        && let Some(i) = app.project.models.iter().position(|m| m.id == drag.sel.model)
    {
        tracing::info!("Hole {} of \"{}\" moved", drag.sel.id, app.project.models[i].name);
        refresh_effects(app, i);
    }
    true
}

/// 3D-Ansicht: Mauszeiger im Modus „Loch setzen“ – Zylinder-Cursor an der Oberfläche (rot auf
/// Sichtflächen); BVH bei Bedarf anfordern.
pub fn viewport_hover(app: &mut App, response: &egui::Response, rect: Rect) {
    use crate::core::state::Tool;
    if app.state.tool != Tool::Hole || app.state.face_pick.is_some() {
        app.state.hole_tool.cursor = None;
        app.state.hole_tool.confirm = None;
        return;
    }
    ensure_bvh(app);
    if app.state.hole_tool.drag.is_some() {
        return;
    }
    let pos = response.hover_pos();
    let hit = pos.and_then(|p| hit_at(app, rect, p));
    app.state.hole_tool.cursor = hit.map(|hit| {
        let state = match spot(app, &hit, app.state.hole_diameter.get(), 0) {
            None => CursorState::Preparing,
            Some(manual::Spot::Fits(_)) => CursorState::Fits,
            Some(manual::Spot::Visible(_)) => CursorState::Visible,
            Some(manual::Spot::No(e)) => CursorState::No(e.text()),
        };
        Cursor { hit, state }
    });
    // Bestätigung gilt, solange der Zeiger in der Nähe bleibt (ohne Zeit-Grenze)
    if let Some(c) = app.state.hole_tool.confirm
        && !c.holds(hit.as_ref(), pos)
    {
        tracing::debug!("Confirmation for hole on visible face cancelled (pointer left)");
        app.state.hole_tool.confirm = None;
    }
}

/// 3D-Ansicht: Klick. Auf ein Loch: auswählen. Im Modus „Loch setzen“ sonst: Loch an die Stelle
/// (Sichtfläche erst mit zweitem Klick). Im Auswahl-Modus hebt ein Klick daneben die
/// Loch-Auswahl auf. `true`, wenn der Klick damit erledigt ist.
pub fn viewport_click(app: &mut App, pos: Pos2, rect: Rect, vp: &Matrix4<f32>) -> bool {
    use crate::core::state::Tool;
    if app.state.face_pick.is_some() || !matches!(app.state.tool, Tool::Select | Tool::Hole) {
        return false;
    }
    if let Some(sel) = pick_hole(app, vp, rect, pos) {
        select(app, Some(sel));
        return true;
    }
    if app.state.tool == Tool::Select {
        app.state.hole_selection = None;
        return false;
    }
    place(app, rect, pos);
    true
}

/// Loch an den Bildschirmpunkt `pos` in die Vorschau setzen (L3) und auswählen.
fn place(app: &mut App, rect: Rect, pos: Pos2) {
    ensure_bvh(app);
    let Some(hit) = hit_at(app, rect, pos) else { return };
    if app.live.as_ref().and_then(|l| l.preview()).is_some() {
        return; // erst die Lage übernehmen oder verwerfen
    }
    let diameter = app.state.hole_diameter.get();
    let Some(i) = app.project.models.iter().position(|m| m.id == hit.model) else { return };
    if !editable(&app.project.models[i]) {
        return;
    }
    // ORSA (T3): keine Löcher in Werkzeugteilen (Griff, Kalibrier-Testkörper)
    if app.project.models[i].is_tool_part() {
        tracing::info!("Place hole: \"{}\" is a tool part", app.project.models[i].name);
        hint(app, tr!("Tool parts get no holes – they are printed without supports."));
        return;
    }
    let id = manual::next_free_id(&app.project.models[i]);
    // A: die Engine prüft die Stelle; solange sie vorbereitet wird, setzt ein Klick nichts
    let hole = match spot(app, &hit, diameter, id) {
        None => {
            tracing::info!("Place hole: check is still being prepared");
            return;
        }
        Some(manual::Spot::No(e)) => {
            tracing::info!("No hole at this spot: {}", e.text());
            return;
        }
        Some(manual::Spot::Fits(h)) => h,
        Some(manual::Spot::Visible(h)) => {
            let confirmed = app.state.hole_tool.confirm.is_some_and(|c| c.holds(Some(&hit), Some(pos)));
            if !confirmed {
                tracing::info!("Hole on visible face: waiting for confirmation");
                app.state.hole_tool.confirm = Some(HoleConfirm { model: hit.model, at: hit.world, screen: pos });
                return;
            }
            tracing::info!("Hole on visible face confirmed");
            h
        }
    };
    app.state.hole_tool.confirm = None;
    let model = &mut app.project.models[i];
    tracing::info!("Hole {id} placed on \"{}\" (Ø {diameter} mm)", model.name);
    manual::preview_add(model, hole, false);
    select(app, Some(HoleSel { model: hit.model, id, preview: true }));
    refresh_effects(app, i);
}

/// Gehören ⌘⌫ und Entf gerade den Löchern (B)? Im Modus „Loch setzen“, mit offener
/// Loch-Vorschau oder gewähltem Loch – dann löschen sie nie ein Modell.
pub fn delete_keys_for_holes(app: &App) -> bool {
    holes_own_delete(&app.state.tool, app.state.hole_selection.is_some(), app.project.models.iter().any(|m| m.holes.preview.is_some()))
}

/// Regel zu [`delete_keys_for_holes`]: Modus „Loch setzen“, gewähltes Loch oder offene Vorschau.
pub fn holes_own_delete(tool: &crate::core::state::Tool, selected: bool, preview: bool) -> bool {
    *tool == crate::core::state::Tool::Hole || selected || preview
}

/// So lange steht ein Hinweis in der 3D-Ansicht (z. B. „Kein Loch gewählt“).
pub const HINT_TIME: Duration = Duration::from_millis(2500);

/// Kurzer Hinweis unten in der 3D-Ansicht.
pub fn hint(app: &mut App, text: &str) {
    app.state.hole_tool.hint = Some((text.to_owned(), Instant::now()));
}

/// Ausgewähltes Loch löschen (⌘⌫, Entf): Vorschau-Loch aus der Vorschau, gebohrtes als
/// Verlaufsschritt „Loch entfernt“. Ohne Auswahl nur der Hinweis „Kein Loch gewählt“.
pub fn delete_selected(app: &mut App) {
    match app.state.hole_selection {
        Some(sel) => delete(app, sel),
        None => hint(app, tr!("No hole selected")),
    }
}

/// Loch `sel` löschen (siehe [`delete_selected`], auch „×“). War es ausgewählt, ist danach das
/// nächste Loch derselben Liste gewählt, beim letzten das vorige, sonst keines.
pub fn delete(app: &mut App, sel: HoleSel) {
    let Some(i) = app.project.models.iter().position(|m| m.id == sel.model) else { return };
    let model = &mut app.project.models[i];
    let ids: Vec<u32> = match sel.preview {
        true => model.holes.preview.as_ref().map(|p| p.holes.iter().map(|h| h.id).collect()).unwrap_or_default(),
        false => model.holes.list().iter().map(|h| h.id).collect(),
    };
    let next = manual::neighbor(&ids, sel.id).map(|id| HoleSel { id, ..sel });
    if sel.preview {
        if model.holes.busy == Some(HoleBusy::Drilling) || !manual::preview_remove(model, sel.id) {
            return;
        }
        tracing::info!("Preview hole {} removed", sel.id);
        refresh_effects(app, i);
    } else {
        // im Hintergrund wie das Bohren: ein Verlaufsschritt „Loch entfernt“, Stützen neu
        let list = match manual::without_hole(model, sel.id) {
            Ok(list) => list,
            Err(e) => {
                hint(app, &format!("{e:#}"));
                return;
            }
        };
        tracing::info!("Remove hole {} of \"{}\"", sel.id, model.name);
        let task = DrillHoles::start(model, list, true, Vec::new(), false, None);
        app.tasks.add(task);
        app.state.hole_focus = None;
    }
    if app.state.hole_selection.is_none_or(|s| s == sel) {
        app.state.hole_selection = next;
    }
}

/// Kann `sel` gerade gelöscht werden? Sonst der Grund.
pub fn delete_blocked(model: &Model, sel: HoleSel) -> Option<&'static str> {
    match (sel.preview, model.holes.busy) {
        (_, Some(HoleBusy::Drilling)) | (false, Some(_)) => Some(tr!("Wait until the hole calculation has finished")),
        (false, None) if model.holes.preview.is_some() => Some(tr!("Apply or discard the hole preview first")),
        _ => None,
    }
}

// ---------------------------------------------------------------- „Zeigen“

/// ORSA: „Zeigen“ eines Lochs (auch nach dem Bohren): Kamera gleitet hin ([`hole_camera`]), ein
/// Ring pulsiert [`HoleFocus::PULSE`] lang. Stützen und Raft im Blickweg bleiben durchscheinend,
/// solange die Kamera dort steht.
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
    /// Stützen, Streben und Raft im Blickweg der Zielkamera (durchscheinend gezeichnet)
    pub see_through: SeeThrough,
    /// Zielkamera (gesetzt beim Start des Gleitens): nach dem Puls bleibt das Durchscheinen, bis
    /// die Kamera woanders steht
    pub target: Option<Camera>,
    /// Verdecker, zu denen [`Self::see_through`] bestimmt ist ([`occluder_key`])
    occluders: Option<OccluderKey>,
}

impl HoleFocus {
    pub const PULSE: Duration = Duration::from_secs(2);

    /// Helligkeit des Pulses (0–1) zum Zeitpunkt `now`; `None` danach.
    pub fn pulse(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        (t < Self::PULSE.as_secs_f32()).then(|| 0.5 - 0.5 * (t * 1.5 * std::f32::consts::TAU).cos())
    }

    /// Durchscheinen (Stützen, Streben und Raft im Blickweg der Zielkamera) neu bestimmen, wenn
    /// sich die Verdecker geändert haben – nach dem Bohren werden die Stützen erst danach im
    /// Hintergrund neu erzeugt, zum Start des Gleitens gibt es sie noch nicht (U6). Modelle
    /// bleiben voll (das Loch gehört dazu). `true`, wenn neu bestimmt.
    pub fn refresh_see_through(&mut self, project: &mut Project, projection: Projection, show_braces: bool) -> bool {
        let Some(cam) = self.target.as_ref() else { return false };
        let key = occluder_key(project, show_braces);
        if self.occluders.as_ref() == Some(&key) {
            return false;
        }
        let occluders = Occluders::with_supports(project, show_braces);
        let probes = opening_probes(self.at, -self.outward, self.radius);
        let mut fade = occluding(&occluders, cam, projection, &probes, self.radius.clamp(0.5, 2.0));
        fade.models.clear();
        self.see_through = fade;
        self.occluders = Some(key);
        true
    }
}

/// Stand der Verdecker (sichtbare Modelle: Netz, BVH vorhanden, Stützen-Netz; Streben gezeigt):
/// ändert er sich, sind Sichtprüfung bzw. Durchscheinen neu zu bestimmen.
type OccluderKey = (bool, Vec<(ModelId, MeshId, bool, Option<MeshId>)>);

fn occluder_key(project: &mut Project, show_braces: bool) -> OccluderKey {
    let models = (project.models.iter_mut().filter(|m| !m.hidden))
        .map(|m| (m.id, m.mesh.mesh_id(), m.bvh.is_some(), m.supports.mesh().as_ref().map(|(mesh, _)| mesh.mesh_id())))
        .collect();
    (show_braces, models)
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
        see_through: SeeThrough::default(),
        target: None,
        occluders: None,
    });
}

/// Blick auf ein Loch: höchstens so weit unter bzw. über der Waagrechten (Grad). Ein Loch im
/// Boden wird schräg von unten gezeigt (45° neben der Senkrechten), nicht senkrecht – so ist die
/// Öffnung mit ihrer Wand als Loch zu lesen.
const HOLE_VIEW_BELOW_DEG: f32 = 45.0;
const HOLE_VIEW_ABOVE_DEG: f32 = 50.0;
/// Bildmitte: so weit vom Mittelpunkt des Modells zum Loch hin (Anteil).
const HOLE_VIEW_BIAS: f32 = 0.25;
/// Das Loch füllt höchstens diesen Anteil des freien Bereichs (Durchmesser zur kürzeren Seite).
const HOLE_VIEW_SHARE: f32 = 0.25;
/// Kleinster Radius, auf den eingepasst wird (mm).
const HOLE_VIEW_MIN_FIT: f32 = 6.0;

/// Blickrichtung (Einheitsvektor vom Loch zur Kamera) auf die Öffnung `at` mit Richtung nach
/// außen `outward`: von außen, leicht von oben, die Höhe begrenzt ([`HOLE_VIEW_BELOW_DEG`],
/// [`HOLE_VIEW_ABOVE_DEG`]). Zeigt die Öffnung (fast) senkrecht, kommt die Seite vom
/// Modell-Mittelpunkt `center` zum Loch, sonst die der aktuellen Kamera.
fn hole_view_dir(camera: &Camera, at: Vector3<f32>, outward: Vector3<f32>, center: Vector3<f32>) -> Vector3<f32> {
    let o = outward.try_normalize(1e-6).unwrap_or_else(Vector3::z);
    let lifted = (o + Vector3::z() * 0.35).try_normalize(1e-6).unwrap_or(o);
    let elevation = (lifted.z.clamp(-1.0, 1.0).asin())
        .clamp(-HOLE_VIEW_BELOW_DEG.to_radians(), HOLE_VIEW_ABOVE_DEG.to_radians());
    let side = [o.xy(), (at - center).xy(), camera.position(1.0).xy()]
        .into_iter()
        .zip([0.15, 1.0, 1e-4])
        .find_map(|(v, min)| (v.norm() > min).then(|| v.normalize()))
        .unwrap_or_else(|| Vector2::x());
    Vector3::new(side.x, side.y, 0.0) * elevation.cos() + Vector3::z() * elevation.sin()
}

/// Kamera für „Zeigen“ eines Lochs (Öffnung `at`, Richtung nach außen `outward`, Radius `radius`)
/// an einem Modell mit Hülle `bounds` (Weltlage) – nach dem Bohren und in der Objekte-Karte
/// dieselbe: schräg auf die Öffnung ([`hole_view_dir`]), eingepasst auf das ganze Modell (die
/// Bildmitte ein Stück zum Loch hin), das Loch höchstens [`HOLE_VIEW_SHARE`] groß. `free`: freier
/// Bereich der Ansicht (normierte Koordinaten). `None`, wenn es (noch) nicht geht.
#[allow(clippy::too_many_arguments)]
pub fn hole_camera(
    camera: &Camera,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    at: Vector3<f32>,
    outward: Vector3<f32>,
    radius: f32,
    bounds: &slicer::geometry::bounds::Bounds3D,
) -> Option<Camera> {
    // Kugel um die ganze Hülle (nicht nur XY); ohne Hülle nur das Loch
    let (center, r) = if bounds.is_empty() { (at, 0.0) } else { (bounds.center(), (bounds.max - bounds.min).norm() / 2.0) };
    let mut target = camera.clone();
    target.angle = camera.angle_for(hole_view_dir(camera, at, outward, center))?;
    // Mitte zum Loch hin verschoben, Radius um die Verschiebung größer: das Modell bleibt ganz im Bild
    let shift = (at - center) * HOLE_VIEW_BIAS;
    let fit = (r + shift.norm()).max(radius / HOLE_VIEW_SHARE).max(HOLE_VIEW_MIN_FIT);
    target.fit_sphere(projection, aspect, center + shift, fit, free).then_some(target)
}

/// Je Frame in der 3D-Ansicht (vor `camera_fit.step`): Gleiten starten, Puls am Leben halten.
pub fn update(app: &mut App, ctx: &Context, viewport: Rect, now: Instant) {
    use crate::interface::ribbon::{self, RibbonTab};
    app.state.show_hole_walls = matches!(ribbon::active_tab(ctx), RibbonTab::Orient | RibbonTab::Supports);
    validate_selection(app);
    // Löcher anklicken und ziehen braucht Treffer auf dem Netz (BVH; nach dem Bohren neu)
    if app.project.models.iter().any(|m| !m.hidden && m.bvh.is_none() && (m.holes.count() > 0 || m.holes.preview.is_some())) {
        ensure_bvh(app);
    }
    refresh_visibility(app, ctx, now);
    let Some(mut focus) = app.state.hole_focus.clone() else { return };
    let Some(bounds) = app.project.models.iter().find(|m| m.id == focus.model).map(|m| m.bounds.clone()) else {
        app.state.hole_focus = None;
        return;
    };
    let pulsing = focus.pulse(now).is_some();
    // nach dem Puls: Durchscheinen nur, solange die Kamera am Ziel steht
    if !pulsing && focus.target.as_ref().map(Camera::key) != Some(app.camera.key()) {
        app.state.hole_focus = None;
        return;
    }
    let projection = app.config.render.projection;
    if focus.glide {
        let free = crate::interface::cards::free_area(app, viewport).shrink(24.0);
        let free = if free.width() > 40.0 && free.height() > 40.0 { free } else { viewport };
        let ndc = |p: Pos2| {
            Vector2::new((p.x - viewport.left()) / viewport.width() * 2.0 - 1.0, 1.0 - (p.y - viewport.top()) / viewport.height() * 2.0)
        };
        let aspect = viewport.width() / viewport.height();
        let free = [ndc(free.left_bottom()), ndc(free.right_top())];
        if let Some(cam) = hole_camera(&app.camera, projection, aspect, free, focus.at, focus.outward, focus.radius, &bounds) {
            app.state.camera_fit.glide_view(&app.camera, cam.target, cam.distance, cam.angle, now);
            focus.target = Some(cam);
        }
        focus.glide = false;
    }
    // Stützen, Streben und Raft im Blickweg durchscheinend (ein Loch im Boden liegt von schräg
    // unten meist hinter dem Raft) – neu, sobald die Stützen nach dem Bohren neu erzeugt sind
    focus.refresh_see_through(&mut app.project, projection, app.config.ui.show_braces);
    app.state.hole_focus = Some(focus);
    if pulsing {
        ctx.request_repaint();
    }
}

// ---------------------------------------------------------------- Sichtbarkeit (U3)

/// So oft wird die Sichtbarkeit der Vorschau-Löcher höchstens neu bestimmt (Kamera in Bewegung).
pub const VISIBILITY_INTERVAL: Duration = Duration::from_millis(120);

/// Sind die Vorschau-Löcher von der Kamera aus zu sehen (Strahl von der Öffnung zur Kamera trifft
/// weder Modell noch Stütze, Strebe oder Raft)? Nur bei Kamerabewegung bzw. geänderter Vorschau
/// oder geänderten Verdeckern neu bestimmt, höchstens alle [`VISIBILITY_INTERVAL`] – nicht in
/// jedem Frame.
#[derive(Clone, Debug, Default)]
pub struct HoleVisibility {
    /// Stand der letzten Bestimmung: Kamera, Projektion, Öffnungen (Weltlage) je Modell
    key: Option<VisibilityKey>,
    at: Option<Instant>,
    /// je Modell und Vorschau-Loch (Reihenfolge der Vorschau): frei zu sehen
    visible: Vec<(ModelId, Vec<bool>)>,
    /// Verdecker samt BVH der Stützen-Netze (gebaut nur bei geänderten Netzen)
    occluders: Option<CachedOccluders>,
}

/// Verdecker zum Stand [`OccluderKey`].
#[derive(Clone)]
struct CachedOccluders(OccluderKey, std::sync::Arc<Occluders>);

impl std::fmt::Debug for CachedOccluders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CachedOccluders").field(&self.0).finish_non_exhaustive()
    }
}

impl HoleVisibility {
    /// Ist Loch `index` der Vorschau von `model` zu sehen? Unbekannt: ja.
    pub fn visible(&self, model: ModelId, index: usize) -> bool {
        (self.visible.iter().find(|(m, _)| *m == model)).and_then(|(_, v)| v.get(index).copied()).unwrap_or(true)
    }
}

/// Stichpunkte einer Öffnung (Weltlage): Mitte und vier Punkte am Rand, ein Stück vor der
/// Außenfläche (sonst träfe der Strahl die Fläche, auf der er beginnt).
fn probes(h: &Hole) -> Vec<Vector3<f32>> {
    opening_probes(Vector3::from(h.at_mm), Vector3::from(h.dir), h.diameter_mm * 0.5)
}

/// Wie [`probes`] für die Öffnung `at` mit Bohrrichtung `dir` (nach innen) und Radius `r`.
fn opening_probes(at: Vector3<f32>, dir: Vector3<f32>, r: f32) -> Vec<Vector3<f32>> {
    let Some(dir) = dir.try_normalize(1e-6) else { return vec![at] };
    let front = at - dir * (0.2 + 0.1 * r);
    std::iter::once(front).chain(circle(front, dir, r * 0.8, 4)).collect()
}

/// Stand, zu dem die Sichtbarkeit bestimmt wurde: Kamera, Projektion, Öffnungen je Modell.
type VisibilityKey = ([f32; 6], bool, Vec<(ModelId, Vec<[f32; 4]>)>);

impl HoleVisibility {
    /// Muss für `key` neu bestimmt werden? `None`: nein (gleicher Stand), `Some(Duration::ZERO)`:
    /// jetzt, `Some(t)`: in `t` (gedrosselt – die Kamera bewegt sich noch).
    fn due(&self, key: &VisibilityKey, now: Instant) -> Option<Duration> {
        if self.key.as_ref() == Some(key) {
            return None;
        }
        let since = self.at.map_or(VISIBILITY_INTERVAL, |at| now.saturating_duration_since(at));
        Some(VISIBILITY_INTERVAL.saturating_sub(since))
    }
}

/// Sichtbarkeit je Loch (Weltlage) von `camera` aus: frei, wenn von mindestens einem Stichpunkt
/// der Öffnung der Strahl zur Kamera keinen Verdecker (Modell, Stütze, Strebe, Raft) trifft; ohne
/// BVH unbekannt (sichtbar).
fn visibility_of(occluders: &Occluders, camera: &Camera, projection: Projection, worlds: &[(ModelId, Vec<Hole>)]) -> Vec<(ModelId, Vec<bool>)> {
    use crate::interface::risk_overlay::visible_share;
    let none = crate::core::state::SeeThrough::default();
    let free = |h: &Hole| visible_share(occluders, camera, projection, &probes(h), &none).is_none_or(|s| s > 0.0);
    worlds.iter().map(|(id, hs)| (*id, hs.iter().map(free).collect())).collect()
}

/// Sichtbarkeit der Vorschau-Löcher bestimmen, falls sich Kamera oder Vorschau geändert haben
/// (gedrosselt auf [`VISIBILITY_INTERVAL`]; der letzte Stand einer Bewegung wird nachgeholt).
fn refresh_visibility(app: &mut App, ctx: &Context, now: Instant) {
    let worlds: Vec<(ModelId, Vec<Hole>)> = (app.project.models.iter())
        .filter(|m| !m.hidden)
        .filter_map(|m| Some((m.id, m.holes.preview.as_ref()?.holes.iter().map(|h| world(m, h)).collect())))
        .collect();
    if worlds.is_empty() {
        app.state.hole_visibility = HoleVisibility::default();
        return;
    }
    let projection = app.config.render.projection;
    let openings = (worlds.iter())
        .map(|(id, hs)| (*id, hs.iter().map(|h| [h.at_mm[0], h.at_mm[1], h.at_mm[2], h.diameter_mm]).collect()))
        .collect();
    let key = (app.camera.key(), projection == Projection::Orthographic, openings);
    // Verdecker geändert (Netz gebohrt, Stützen neu, Streben umgeschaltet): neu bestimmen
    let okey = occluder_key(&mut app.project, app.config.ui.show_braces);
    let vis = &mut app.state.hole_visibility;
    if vis.occluders.as_ref().is_none_or(|c| c.0 != okey) {
        vis.occluders = None;
        vis.key = None;
    }
    match app.state.hole_visibility.due(&key, now) {
        None => {}
        Some(wait) if !wait.is_zero() => ctx.request_repaint_after(wait),
        Some(_) => {
            let cached = match app.state.hole_visibility.occluders.take() {
                Some(c) => c,
                None => CachedOccluders(okey, std::sync::Arc::new(Occluders::with_supports(&mut app.project, app.config.ui.show_braces))),
            };
            let visible = visibility_of(&cached.1, &app.camera, projection, &worlds);
            app.state.hole_visibility = HoleVisibility { key: Some(key), at: Some(now), visible, occluders: Some(cached) };
        }
    }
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
/// Pfeil nach außen, Nummer. Nicht angehakte nur als dünner Umriss. Verdeckte (`visible` aus,
/// Öffnung von der Kamera aus hinter dem Modell) gedämpft und gestrichelt (U3).
fn paint_hole(painter: &Painter, rect: Rect, vp: &Matrix4<f32>, h: &Hole, number: usize, chosen: bool, visible: bool) -> Option<Pos2> {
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
    let (fill_a, line_w) = match (chosen, visible) {
        (true, true) => (90, 1.5_f32),
        (true, false) => (28, 1.25_f32),
        (false, _) => (0, 1.0_f32),
    };
    let line = match (chosen, visible) {
        (true, true) => HOLE_CYAN,
        (true, false) => HOLE_CYAN.gamma_multiply(0.7),
        (false, true) => HOLE_CYAN.gamma_multiply(0.6),
        (false, false) => HOLE_CYAN.gamma_multiply(0.45),
    };
    let body = hull(outer_px.iter().chain(&inner_px).copied().collect());
    let fill = Color32::from_rgba_unmultiplied(HOLE_CYAN.r(), HOLE_CYAN.g(), HOLE_CYAN.b(), fill_a);
    let opening: Vec<Pos2> = circle(at, dir, r, 24).iter().filter_map(|p| project(vp, rect, *p)).collect();
    if visible {
        painter.add(Shape::convex_polygon(body, fill, Stroke::new(line_w, line)));
        // Öffnung an der Außenfläche kräftig (dunkler Rand für hellen Grund)
        if opening.len() == 24 {
            painter.add(Shape::closed_line(opening.clone(), Stroke::new(line_w + 1.5, Color32::from_black_alpha(140))));
            painter.add(Shape::closed_line(opening, Stroke::new(line_w + 0.5, line)));
        }
    } else {
        // verdeckt: kaum Fläche, Umriss und Öffnung gestrichelt
        painter.add(Shape::convex_polygon(body.clone(), fill, Stroke::NONE));
        let closed = |mut v: Vec<Pos2>| {
            v.extend(v.first().copied());
            v
        };
        painter.extend(Shape::dashed_line(&closed(body), Stroke::new(line_w, line), 4.0, 3.0));
        if opening.len() == 24 {
            painter.extend(Shape::dashed_line(&closed(opening), Stroke::new(line_w, line), 3.0, 3.0));
        }
    }
    // Pfeil nach außen (Richtung, in die das Harz abläuft bzw. Luft nachströmt)
    let len = (h.diameter_mm * 1.5).max(3.0);
    let (a, b) = (project(vp, rect, at)?, project(vp, rect, at - dir * (holes::OVERSHOOT_MM + len))?);
    let stroke = Stroke::new(2.0_f32, line);
    if visible {
        painter.line_segment([a, b], Stroke::new(4.0_f32, Color32::from_black_alpha(120)));
        painter.line_segment([a, b], stroke);
    } else {
        painter.extend(Shape::dashed_line(&[a, b], Stroke::new(1.5_f32, line), 4.0, 3.0));
    }
    let d = (b - a).normalized();
    if d.length() > 0.5 {
        let n = vec2(-d.y, d.x);
        let head = vec![b, b - d * 8.0 + n * 4.5, b - d * 8.0 - n * 4.5];
        let edge = if visible { Color32::from_black_alpha(140) } else { Color32::from_black_alpha(60) };
        painter.add(Shape::convex_polygon(head, line, Stroke::new(1.0_f32, edge)));
    }
    // Nummer am Pfeilende
    let tag = format!("{}", number + 1);
    let bg = match (chosen, visible) {
        (true, true) => Color32::from_rgba_unmultiplied(0, 64, 58, 235),
        (true, false) => Color32::from_rgba_unmultiplied(0, 64, 58, 140),
        (false, true) => Color32::from_rgba_unmultiplied(40, 44, 48, 200),
        (false, false) => Color32::from_rgba_unmultiplied(40, 44, 48, 120),
    };
    label(painter, b + d * 4.0 + vec2(0.0, 8.0), &tag, bg, line);
    Some(b)
}

/// Rot für den Cursor über einer Sichtfläche (L3: geschützt, Bestätigung nötig).
const VISIBLE_RED: Color32 = Color32::from_rgb(232, 72, 72);

/// L3: Ring um das ausgewählte Loch (Akzentfarbe) und im Modus „Loch setzen“ der Zylinder-Cursor
/// an der Oberfläche mit Ø und Richtung – rot mit Hinweis auf einer Sichtfläche.
fn paint_selection_and_cursor(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>) {
    // Hinweis („Kein Loch gewählt“) unten mittig, über dem Modus-Hinweis
    if let Some((text, at)) = &app.state.hole_tool.hint
        && at.elapsed() < HINT_TIME
    {
        let anchor = pos2(rect.center().x, rect.bottom() - 70.0);
        label(painter, anchor, text, Color32::from_rgba_unmultiplied(22, 27, 33, 235), ACCENT);
        painter.ctx().request_repaint_after(HINT_TIME.saturating_sub(at.elapsed()));
    }
    if let Some(sel) = app.state.hole_selection
        && let Some(m) = app.project.models.iter().find(|m| m.id == sel.model && !m.hidden)
        && let Some(h) = sel.hole(m)
    {
        let w = world(m, h);
        let ring: Vec<Pos2> = circle(Vector3::from(w.at_mm), Vector3::from(w.dir), w.diameter_mm * 0.5 + 0.6, 32)
            .iter()
            .filter_map(|p| project(vp, rect, *p))
            .collect();
        if ring.len() == 32 {
            painter.add(Shape::closed_line(ring.clone(), Stroke::new(4.0_f32, Color32::from_black_alpha(150))));
            painter.add(Shape::closed_line(ring, Stroke::new(2.0_f32, ACCENT)));
        }
    }
    let tool = &app.state.hole_tool;
    let Some(Cursor { hit, state }) = tool.cursor.clone().filter(|_| app.state.tool == crate::core::state::Tool::Hole) else { return };
    let d = match tool.drag {
        Some(drag) => app.project.models.iter().find(|m| m.id == drag.sel.model).and_then(|m| Some(manual::world_diameter(m, drag.sel.hole(m)?))),
        None => None,
    }
    .unwrap_or(app.state.hole_diameter.get());
    // passt: Loch-Farbe; Sichtfläche oder kein Loch: rot; Prüfung noch in Vorbereitung: grau
    let color = match state {
        CursorState::Fits => HOLE_CYAN,
        CursorState::Visible | CursorState::No(_) => VISIBLE_RED,
        CursorState::Preparing => Color32::from_gray(150),
    };
    let (at, dir) = (hit.world, -hit.normal);
    let r = d * 0.5;
    let opening: Vec<Pos2> = circle(at, dir, r, 24).iter().filter_map(|p| project(vp, rect, *p)).collect();
    let bottom: Vec<Pos2> = circle(at + dir * 2.0, dir, r, 24).iter().filter_map(|p| project(vp, rect, *p)).collect();
    if opening.len() == 24 && bottom.len() == 24 {
        painter.add(Shape::closed_line(bottom, Stroke::new(1.0_f32, color.gamma_multiply(0.6))));
        painter.add(Shape::closed_line(opening.clone(), Stroke::new(3.5_f32, Color32::from_black_alpha(140))));
        painter.add(Shape::closed_line(opening, Stroke::new(2.0_f32, color)));
    }
    if let (Some(a), Some(b)) = (project(vp, rect, at), project(vp, rect, at + hit.normal * (d * 1.5).max(3.0))) {
        painter.line_segment([a, b], Stroke::new(3.5_f32, Color32::from_black_alpha(120)));
        painter.line_segment([a, b], Stroke::new(1.5_f32, color));
        let text = format!("Ø {} mm", diameter_text(d));
        let text = match (&state, tool.confirm.is_some()) {
            (CursorState::Visible, false) => format!("{text} · {}", tr!("Visible face – place anyway?")),
            (CursorState::Visible, true) => format!("{text} · {}", tr!("Visible face – click again to place")),
            (CursorState::No(why), _) => format!("{text} · {why}"),
            (CursorState::Preparing, _) => format!("{text} · {}", tr!("Preparing hole check …")),
            (CursorState::Fits, _) => text,
        };
        label(painter, b + vec2(0.0, -6.0), &text, Color32::from_rgba_unmultiplied(22, 27, 33, 230), color);
        if state == CursorState::Preparing {
            painter.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
}

/// Vorschau-Löcher und Puls-Ring eines gezeigten Lochs über der 3D-Ansicht.
pub fn paint(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>) {
    let painter = painter.with_clip_rect(rect);
    for m in app.project.models.iter().filter(|m| !m.hidden) {
        let Some(preview) = m.holes.preview.as_ref() else { continue };
        // oberstes Loch, sichtbare vor verdeckten
        let mut top: Option<(bool, Pos2)> = None;
        for (i, h) in preview.holes.iter().enumerate() {
            let w = world(m, h);
            let chosen = preview.selected.get(i).copied().unwrap_or(true);
            let visible = app.state.hole_visibility.visible(m.id, i);
            if let Some(p) = paint_hole(&painter, rect, vp, &w, i, chosen, visible) {
                top = Some(match top {
                    Some((v, t)) if (v, -t.y) >= (visible, -p.y) => (v, t),
                    _ => (visible, p),
                });
            }
        }
        let top = top.map(|(_, p)| p);
        // Plakette „VORSCHAU“ über dem obersten Loch (wie bei der Lage)
        if let Some(t) = top {
            let anchor = pos2(t.x, (t.y - 26.0).max(rect.top() + 22.0));
            label(&painter, anchor, &tr!("Preview").to_uppercase(), Color32::from_rgba_unmultiplied(0, 52, 47, 235), HOLE_CYAN);
        }
    }
    paint_selection_and_cursor(app, &painter, rect, vp);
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

/// Beispiele für Vorher/Nachher aus der Engine (`holes::zone_effects` mit gesetzten Mulden): jede
/// Art, behoben mit und ohne Loch, Rest gleicher und anderer Art, Tausendertrennung, kleine Werte.
#[cfg(test)]
pub(crate) fn sample_effects() -> Vec<ZoneEffect> {
    use analyze::Pocket;
    let cube = meshkit::primitives::cuboid(meshkit::V3::zeros(), meshkit::V3::new(10.0, 10.0, 10.0));
    let mut before = analyze::analyze(&cube, [0.0; 3], &analyze::AnalysisParams::default(), &analyze::Cosmetic::default());
    let mut after = before.clone();
    let at = |x: f32, area: f32, volume: f32| Pocket {
        z_from_mm: 2.0,
        z_to_mm: 8.0,
        max_area_mm2: area,
        volume_mm3: volume,
        centroid_mm: [x, 0.0],
        becomes_closed: false,
    };
    before.suction_cups = vec![at(0.0, 313.0, 2000.0), at(300.0, 25.0, 100.0), at(500.0, 60.0, 300.0)];
    before.resin_traps = vec![at(100.0, 100.0, 2510.0), at(400.0, 400.0, 1_234_567.0)];
    before.closed_cavities = vec![at(200.0, 100.0, 800.0)];
    after.suction_cups = vec![at(500.0, 9.4, 30.0)];
    after.resin_traps = vec![at(100.0, 100.0, 640.0), at(200.0, 100.0, 300.0), at(400.0, 400.0, 12_345.0)];
    after.closed_cavities = Vec::new();
    let hole = |id: u32, x: f32, d: f32| Hole { id, at_mm: [x, 0.0, -1.0], dir: [0.0, 0.0, 1.0], diameter_mm: d, depth_mm: 5.0, purpose: HolePurpose::Drain };
    let holes = [hole(1, 0.0, 3.0), hole(2, 100.0, 2.5), hole(3, 200.0, 3.0), hole(4, 200.0, 3.0), hole(5, 400.0, 2.0), hole(6, 500.0, 2.0)];
    let out = holes::zone_effects(&before, &after, &holes);
    assert_eq!(out.len(), 6, "{out:#?}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// U1/U2: Vorher/Nachher in ORSA aus den Feldern der Engine – auf Deutsch mit „→“ dazwischen
    /// genau der Text der Engine; Stufen wie in der Risikokarte (313 mm² Saugnapf rot, „keine“ grün).
    #[test]
    fn effect_texts_match_engine() {
        if crate::i18n::language() != crate::i18n::Language::German {
            return;
        }
        for e in sample_effects() {
            let [(a, _), (b, _)] = effect_parts(&e);
            assert_eq!(format!("{a} → {b}"), e.preview_text);
            let result = if e.fixed() { fixed_text(&e) } else { format!("{a} → {b} – {}", tr!("Hole too small?")) };
            assert_eq!(result, e.result_text);
        }
        let cup = ZoneEffect {
            kind: PocketKind::SuctionCup,
            index: 0,
            before: 313.0,
            after: None,
            holes: vec![1],
            diameter_mm: 3.0,
            preview_text: String::new(),
            result_text: String::new(),
        };
        let [(a, la), (b, lb)] = effect_parts(&cup);
        assert_eq!((a.as_str(), la, b.as_str(), lb), ("Saugnapf 313 mm²", Level::Red, "keine", Level::Green));
        let rest = ZoneEffect { kind: PocketKind::ResinTrap, before: 2510.0, after: Some((PocketKind::ResinTrap, 300.0)), ..cup };
        assert_eq!(effect_parts(&rest).map(|(_, l)| l), [Level::Red, Level::Yellow]);
    }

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

    /// L1: Ø-Feld – Standard 3 mm, begrenzt auf 1,5–8 mm; eine Änderung merkt die Anpassung einer
    /// offenen Vorschau vor.
    #[test]
    fn hole_diameter_clamps_and_marks_resize() {
        let mut d = HoleDiameter::default();
        assert_eq!((d.get(), d.resize), (3.0, false));
        assert!(!d.set(3.0) && !d.resize, "gleicher Wert: nichts");
        assert!(d.set(0.5));
        assert_eq!((d.get(), d.resize), (1.5, true));
        d.resize = false;
        assert!(!d.set(1.0), "unter 1,5 bleibt 1,5");
        assert!(d.set(100.0));
        assert_eq!(d.get(), 8.0);
        assert!(d.set(f32::NAN));
        assert_eq!(d.get(), 3.0);
    }

    /// L3: Mit ausgewähltem Loch zeigt das Ø-Feld dessen Ø; Änderungen wirken darauf (zum
    /// Anwenden vorgemerkt), nicht auf den Ø neuer Löcher. Ohne Auswahl wieder der Ø neuer Löcher.
    #[test]
    fn hole_diameter_binds_to_selection() {
        let sel = HoleSel { model: ModelId::from_raw(3), id: 2, preview: true };
        let mut d = HoleDiameter::default();
        assert!(d.set(4.0));
        d.resize = false;
        d.bind(Some(sel), Some(2.5));
        assert_eq!((d.shown(), d.get(), d.bound()), (2.5, 4.0, Some(sel)));
        assert!(d.set(6.0) && d.resize);
        assert_eq!((d.shown(), d.get()), (6.0, 4.0), "Ø neuer Löcher bleibt");
        d.bind(Some(sel), Some(2.5));
        assert_eq!(d.shown(), 6.0, "gleiche Auswahl: Feld bleibt");
        d.bind(None, None);
        assert_eq!((d.shown(), d.get(), d.resize), (4.0, 4.0, false));
        d.bind(Some(sel), None);
        assert_eq!(d.shown(), 4.0, "ohne Ø: der für neue Löcher");
    }

    /// E: Zeile der Objekte-Karte kurz und einzeilig – Nummer, Ø, Seite (Zweck im Tooltip).
    #[test]
    fn short_hole_line() {
        let tm = testmodels::cup();
        let model = Model::from_mesh(slicer::geometry::mesh::Mesh::new(tm.vertices, tm.faces));
        let h = Hole { id: 4, at_mm: [0.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Drain };
        let short = hole_short(&model, &h, 0);
        assert_eq!(short, format!("1 · Ø 3 · {}", side_text(-Vector3::z())));
        assert!(!short.contains(purpose_text(HolePurpose::Drain)));
        assert!(hole_line(&model, &h, 0).contains(purpose_text(HolePurpose::Drain)), "Tooltip mit Zweck");
    }

    /// Bestätigung auf einer Sichtfläche: gilt ohne Zeit-Grenze, solange der Zeiger nahe bleibt –
    /// in Weltlage (5 mm) oder auf dem Bildschirm (24 px, bei kleiner Ansicht sind 5 mm nur wenige
    /// Pixel); ohne Zeigerposition (über einer Karte) bleibt sie, anderes Modell oder weit weg hebt
    /// sie auf.
    #[test]
    fn confirm_holds_near_pointer() {
        let model = ModelId::from_raw(1);
        let c = HoleConfirm { model, at: Vector3::new(0.0, 0.0, 0.0), screen: pos2(100.0, 100.0) };
        let hit = |x: f32, m: ModelId| SurfaceHit { model: m, world: Vector3::new(x, 0.0, 0.0), normal: Vector3::z(), face: 0, distance: 10.0 };
        assert!(c.holds(Some(&hit(4.0, model)), Some(pos2(160.0, 100.0))), "in 5 mm");
        assert!(c.holds(Some(&hit(30.0, model)), Some(pos2(115.0, 110.0))), "in 24 px (kleine Ansicht)");
        assert!(!c.holds(Some(&hit(30.0, model)), Some(pos2(160.0, 100.0))), "weit weg");
        assert!(!c.holds(Some(&hit(1.0, ModelId::from_raw(2))), Some(pos2(160.0, 100.0))), "anderes Modell");
        assert!(c.holds(None, Some(pos2(110.0, 100.0))), "kurz neben dem Modell");
        assert!(!c.holds(None, Some(pos2(200.0, 100.0))));
        assert!(c.holds(None, None), "Zeiger über einer Karte");
    }

    /// B: ⌘⌫/Entf gehören den Löchern im Modus „Loch setzen“, mit gewähltem Loch oder offener
    /// Vorschau – nur ohne all das löschen sie Modelle.
    #[test]
    fn delete_keys_belong_to_holes() {
        use crate::core::state::Tool;
        assert!(!holes_own_delete(&Tool::Select, false, false), "sonst Modell löschen");
        for tool in [Tool::Select, Tool::Support, Tool::Orient, Tool::Hole] {
            assert!(holes_own_delete(&tool, true, false));
            assert!(holes_own_delete(&tool, false, true), "offene Vorschau ohne Auswahl");
        }
        assert!(holes_own_delete(&Tool::Hole, false, false), "Modus „Loch setzen“");
    }

    /// C: Ein Loch, das die Mulde nicht ändert, liegt nicht in der Zone (kein „zu klein?“) –
    /// außer alle Löcher darin sind zu dünn (dann „Loch zu klein?“); teilweise kleiner oder
    /// behoben ist es auch nicht.
    #[test]
    fn hole_outside_zone() {
        let e = |after: Option<(PocketKind, f32)>, holes: Vec<u32>, d: f32| ZoneEffect {
            kind: PocketKind::SuctionCup,
            index: 0,
            before: 313.0,
            after,
            holes,
            diameter_mm: d,
            preview_text: String::new(),
            result_text: String::new(),
        };
        assert!(outside_zone(&e(Some((PocketKind::SuctionCup, 313.0)), vec![1], 3.0)), "313 → 313");
        assert!(outside_zone(&e(Some((PocketKind::SuctionCup, 305.0)), vec![], 0.0)), "kaum geändert, ohne Loch");
        assert!(!outside_zone(&e(Some((PocketKind::SuctionCup, 313.0)), vec![1], 0.5)), "zu dünn → zu klein?");
        assert!(!outside_zone(&e(Some((PocketKind::SuctionCup, 120.0)), vec![1], 3.0)), "Rest → zu klein?");
        assert!(!outside_zone(&e(None, vec![1], 3.0)), "behoben");
        assert!(!outside_zone(&e(Some((PocketKind::ClosedCavity, 313.0)), vec![1], 3.0)), "andere Art");
        let text = outside_text(&e(Some((PocketKind::SuctionCup, 313.0)), vec![1], 3.0));
        if crate::i18n::language() == crate::i18n::Language::German {
            assert_eq!(text, "Loch liegt nicht in der Saugnapf-Zone");
        } else {
            assert_eq!(text, "Hole is not in the suction cup zone");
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

    /// U3: Loch durch den Boden des aufrechten Bechers – in der Standardansicht (schräg von oben)
    /// verdeckt, von unten frei zu sehen; ohne BVH unbekannt (voll gezeichnet). Neu bestimmt nur
    /// bei geänderter Kamera bzw. Vorschau, höchstens alle [`VISIBILITY_INTERVAL`].
    #[test]
    fn hidden_preview_hole_is_detected() {
        use crate::core::{config::render::Projection, project::Project};
        use crate::render::camera::Camera;
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(common::units::Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::cup();
        let mut model = Model::from_mesh(slicer::geometry::mesh::Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(30.0, -20.0, 0.0));
        model.align_to_bed();
        model.bvh = Some(std::sync::Arc::new(slicer::geometry::partitioning::Bvh::build(model.mesh.inner(), common::progress::Progress::new())));
        let floor = Hole { id: 1, at_mm: [0.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Vent };
        let worlds = vec![(model.id, vec![world(&model, &floor)])];
        let id = model.id;
        project.models.push(model);
        let target = Vector3::new(30.0, -20.0, 5.0);
        let standard = Camera { target, ..Camera::default() };
        let below = Camera { target, angle: Vector2::new(-std::f32::consts::FRAC_PI_2, -0.9), ..Camera::default() };
        for projection in [Projection::Perspective, Projection::Orthographic] {
            assert_eq!(visibility_of(&Occluders::models(&project), &standard, projection, &worlds), vec![(id, vec![false])], "Standardansicht: verdeckt");
            assert_eq!(visibility_of(&Occluders::models(&project), &below, projection, &worlds), vec![(id, vec![true])], "von unten: frei");
        }
        project.models[0].bvh = None;
        assert_eq!(visibility_of(&Occluders::models(&project), &standard, Projection::Perspective, &worlds), vec![(id, vec![true])], "ohne BVH: unbekannt");

        // gedrosselt: gleicher Stand nie, geänderter erst nach dem Intervall
        let t0 = Instant::now();
        let key = |cam: &Camera| (cam.key(), false, vec![(id, vec![[0.0, 0.0, 0.0, 3.0]])]);
        let mut vis = HoleVisibility::default();
        assert_eq!(vis.due(&key(&standard), t0), Some(Duration::ZERO), "erstes Mal sofort");
        vis = HoleVisibility { key: Some(key(&standard)), at: Some(t0), visible: vec![(id, vec![false])], occluders: None };
        assert_eq!(vis.due(&key(&standard), t0 + Duration::from_secs(5)), None, "Kamera steht: nichts zu tun");
        let wait = vis.due(&key(&below), t0 + Duration::from_millis(20)).expect("Kamera bewegt");
        assert!(wait > Duration::ZERO && wait <= VISIBILITY_INTERVAL, "{wait:?}");
        assert_eq!(vis.due(&key(&below), t0 + VISIBILITY_INTERVAL), Some(Duration::ZERO));
        assert!(!vis.visible(id, 0) && vis.visible(id, 1) && vis.visible(ModelId::from_raw(9999), 0));
    }

    /// U6: Kamera nach dem Bohren bzw. beim „Zeigen“ eines Lochs ([`hole_camera`]) – Loch im
    /// Boden schräg von unten (30–60° unter der Waagrechten, nicht senkrecht), das ganze Modell
    /// im Bild, das Loch höchstens ¼ der kürzeren Seite; Loch in der Seitenwand leicht von oben.
    #[test]
    fn hole_camera_frames_model_obliquely() {
        use crate::core::config::render::Projection;
        let platform = Vector3::repeat(common::units::Milimeters::new(500.0));
        let tm = testmodels::cup();
        let mut model = Model::from_mesh(slicer::geometry::mesh::Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(30.0, -20.0, 0.0));
        model.align_to_bed();
        let floor = Hole { id: 1, at_mm: [0.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Vent };
        let w = world(&model, &floor);
        let (at, outward) = (Vector3::from(w.at_mm), -Vector3::from(w.dir));
        assert!(outward.z < -0.99, "Loch im Boden: {outward:?}");
        let (lo, hi) = (model.bounds.min, model.bounds.max);
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let aspect = 1.5;
        for projection in [Projection::Perspective, Projection::Orthographic] {
            for radius in [w.diameter_mm * 0.5, 20.0] {
                let cam = hole_camera(&Camera::default(), projection, aspect, free, at, outward, radius, &model.bounds).expect("Kamera");
                let elevation = cam.angle.y.to_degrees();
                assert!((-60.0..=-30.0).contains(&elevation), "schräg von unten: {elevation}°");
                let vp = cam.view_projection_matrix(projection, aspect);
                let ndc = |p: Vector3<f32>| {
                    let c = vp * p.push(1.0);
                    assert!(c.w > 0.0, "vor der Kamera");
                    c.xy() / c.w
                };
                // ganze Hülle des Modells im Bild
                for k in 0..8 {
                    let corner = Vector3::new(
                        if k & 1 == 0 { lo.x } else { hi.x },
                        if k & 2 == 0 { lo.y } else { hi.y },
                        if k & 4 == 0 { lo.z } else { hi.z },
                    );
                    let p = ndc(corner);
                    assert!(p.x.abs() <= 1.0 && p.y.abs() <= 1.0, "{}: Ecke {corner:?} außerhalb ({p:?})", projection.name());
                }
                // Loch höchstens ¼ der kürzeren Seite (Höhe: 2 Einheiten; Breite × Seitenverhältnis)
                let right = (-cam.position(1.0)).cross(&cam.up()).normalize();
                let d = (ndc(at + right * radius) - ndc(at - right * radius)).norm() * aspect;
                assert!(d <= 0.5 + 1e-3, "{}, r = {radius}: Loch {d} von 2", projection.name());
                assert!(ndc(at).x.abs() < 1.0 && ndc(at).y.abs() < 1.0, "Loch im Bild");
            }
        }
        // Seitenwand (nach +x): von außen, leicht von oben
        let side = hole_camera(&Camera::default(), Projection::Perspective, aspect, free, at, Vector3::x(), 1.5, &model.bounds).unwrap();
        let dir = side.position(1.0).normalize();
        assert!(dir.x > 0.8 && (0.0..30.0).contains(&side.angle.y.to_degrees()), "{dir:?}");
    }

    /// U6 + U3: aufrechter Becher mit Stützen und Raft, Loch im Boden, Blick schräg von unten
    /// ([`hole_camera`]): der Raft verdeckt das Loch – die Vorschau-Marke gilt als verdeckt
    /// (gestrichelt), beim „Zeigen“ werden Stützen und Raft im Blickweg durchscheinend und das Loch
    /// ist frei. Das Durchscheinen folgt neuen Stützen (nach dem Bohren entstehen sie erst danach).
    #[test]
    fn raft_hides_floor_hole_until_see_through() {
        use crate::core::{config::render::Projection, history::{History, StateChange}, project::{Project, supports::EngineInput}};
        use crate::interface::risk_overlay::visible_share;
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(common::units::Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::cup();
        let mut model = Model::from_mesh(slicer::geometry::mesh::Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(30.0, -20.0, 0.0));
        model.align_to_bed();
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, report) = crate::task::run_generate(&input, None, &supportgen::SupportParams::default(), true);
        crate::task::adopt_result(&mut model, &mut History::default(), StateChange::GenerateSupports, (set, &report, input.frame), &platform);
        model.bvh = Some(std::sync::Arc::new(slicer::geometry::partitioning::Bvh::build(model.mesh.inner(), common::progress::Progress::new())));
        let raft = model.supports.mesh().as_ref().and_then(|(_, r)| r.raft.clone()).expect("Raft");
        let floor = Hole { id: 1, at_mm: [0.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Vent };
        let w = world(&model, &floor);
        let (at, outward) = (Vector3::from(w.at_mm), -Vector3::from(w.dir));
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let projection = Projection::Perspective;
        let cam = hole_camera(&Camera::default(), projection, 1.5, free, at, outward, 1.5, &model.bounds).expect("Kamera");
        let mut state = UiState::default();
        show(&mut state, &model, &floor, true);
        let id = model.id;
        project.models.push(model);
        let worlds = vec![(id, vec![w])];

        // Vorschau-Marke: nur Modelle – frei; mit Stützen und Raft – verdeckt
        assert_eq!(visibility_of(&Occluders::models(&project), &cam, projection, &worlds), vec![(id, vec![true])]);
        let all = Occluders::with_supports(&mut project, true);
        assert_eq!(visibility_of(&all, &cam, projection, &worlds), vec![(id, vec![false])], "Raft vor dem Loch");

        // „Zeigen“: Raft durchscheinend, Loch frei; gleiche Verdecker – nichts neu zu bestimmen
        let mut focus = state.hole_focus.expect("Zeigen");
        assert!(!focus.refresh_see_through(&mut project, projection, true), "ohne Zielkamera nichts");
        focus.target = Some(cam.clone());
        assert!(focus.refresh_see_through(&mut project, projection, true));
        let faded = focus.see_through.support_ranges(id);
        assert!(faded.iter().any(|r| r[0] <= raft.start && raft.end <= r[1]), "Raft durchscheinend: {faded:?}");
        assert!(focus.see_through.models.is_empty(), "Modell bleibt voll");
        let probes = opening_probes(at, -outward, 1.5);
        assert!(visible_share(&all, &cam, projection, &probes, &focus.see_through).unwrap() > 0.5, "Loch frei");
        assert!(!focus.refresh_see_through(&mut project, projection, true));

        // Stützen neu (hier: entfernt) – Durchscheinen neu bestimmt
        project.models[0].supports.clear();
        assert!(focus.refresh_see_through(&mut project, projection, true));
        assert!(focus.see_through.is_empty());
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
