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
            holes::{HoleBusy, PreviewJob, ZoneFilter},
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
