//! ORSA: Ablauf- und Belüftungslöcher eines Modells (Engine `holes`, Mesh-Boolean über Manifold).
//!
//! Löcher sind Parameter am Modell (`holes::Hole` in **Netzkoordinaten**, also vor Lage, Drehung
//! und Skalierung – sie folgen dem Modell). Das Netz des Modells (`Model::mesh`) ist das
//! gebohrte: Anzeige, Picking, Slicen und STL-Export sehen die Löcher ohne Sonderweg. Das
//! Original bleibt erhalten ([`Holes::original`]), damit Löcher entfernbar sind; je gebohrtem
//! Dreieck ist sein Original-Dreieck bekannt ([`Holes::origin`]) – darüber wandern die
//! Sichtflächen (Dreiecks-Indizes) mit.
//!
//! Vor dem Bohren können Löcher als Vorschau liegen ([`HolePreview`], analog zur Lage-Vorschau):
//! vorgeschlagen, mit Auswahl und Vorher/Nachher je Mulde, aber noch nicht im Netz.
//!
//! Rahmen beim Live-Kanal: Claude rechnet im Rahmen von `export_model` (Weltlage beim Export);
//! [`to_local`] rechnet mit der Lage beim Export zurück, so stören zwischenzeitliches
//! Verschieben oder Drehen nicht.

use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use common::serde::{Deserializer, Serializer};
use holes::{Hole, NEW_FACE, ZoneEffect};
use nalgebra::{Matrix4, Vector3};
use slicer::geometry::mesh::{Mesh, MeshInner};

use crate::core::project::model::Model;

/// Vorgeschlagene, noch nicht gebohrte Löcher (Netzkoordinaten).
#[derive(Clone, Debug, PartialEq)]
pub struct HolePreview {
    pub holes: Vec<Hole>,
    /// je Loch: beim „Bohren“ übernehmen
    pub selected: Vec<bool>,
    /// Vorher/Nachher je Mulde für die Auswahl [`Self::effects_for`]
    pub effects: Vec<ZoneEffect>,
    /// Auswahl, zu der [`Self::effects`] gerechnet ist (weicht sie von `selected` ab, läuft die
    /// Neuberechnung im Hintergrund – [`Self::pending`])
    pub effects_for: Vec<bool>,
    /// Stützen danach neu erzeugen (Standard an, Vincent)
    pub regenerate_supports: bool,
    /// IDs gebohrter Löcher, die ein Vorschau-Loch gleicher ID beim „Bohren“ ersetzt (gebohrtes
    /// Loch verschoben bzw. Ø geändert, L3: entfernen und neu setzen)
    pub replaces: Vec<u32>,
}

impl HolePreview {
    pub fn new(holes: Vec<Hole>, effects: Vec<ZoneEffect>, regenerate_supports: bool) -> Self {
        let selected = vec![true; holes.len()];
        Self { holes, effects_for: selected.clone(), selected, effects, regenerate_supports, replaces: Vec::new() }
    }

    /// Angehakte Löcher.
    pub fn chosen(&self) -> Vec<Hole> {
        (self.holes.iter().zip(&self.selected)).filter(|(_, s)| **s).map(|(h, _)| h.clone()).collect()
    }

    /// Vorher/Nachher passt noch nicht zur Auswahl (Neuberechnung läuft).
    pub fn pending(&self) -> bool {
        self.effects_for != self.selected
    }

    /// Vorher/Nachher, das zu den angehakten Löchern passt: das gerechnete, solange es zur
    /// Auswahl gehört, sonst die Zonen, deren Löcher alle gewählt sind.
    pub fn chosen_effects(&self) -> Vec<ZoneEffect> {
        if !self.pending() {
            return self.effects.clone();
        }
        let ids: Vec<u32> = self.chosen().iter().map(|h| h.id).collect();
        (self.effects.iter()).filter(|e| e.holes.iter().all(|h| ids.contains(h))).cloned().collect()
    }
}

/// Was für die Löcher eines Modells gerade im Hintergrund läuft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoleBusy {
    /// Vorschläge bzw. Vorschau (Vorher/Nachher) werden gerechnet
    Suggesting,
    /// Löcher werden gebohrt
    Drilling,
}

/// Löcher eines Modells.
#[derive(Clone, Default)]
pub struct Holes {
    list: Vec<Hole>,
    /// ungebohrtes Netz (nur mit Löchern)
    original: Option<Arc<MeshInner>>,
    /// je Dreieck des gebohrten Netzes sein Dreieck im Original (`holes::NEW_FACE`: Lochwand)
    origin: Option<Arc<[u32]>>,
    /// offene Vorschau (nicht gespeichert, nicht im Verlauf)
    pub preview: Option<HolePreview>,
    /// Vorher/Nachher des letzten Bohrens (für „Harzfalle behoben – …“, nicht gespeichert)
    pub last_effects: Vec<ZoneEffect>,
    /// Zeitpunkt des letzten Bohrens (Rückmeldung „behoben“ steht kurz, L5)
    pub drilled_at: Option<std::time::Instant>,
    /// Hintergrund-Aufgabe zu den Löchern (Karte zeigt Fortschritt; Knöpfe gesperrt)
    pub busy: Option<HoleBusy>,
    /// seit wann sie läuft
    pub busy_at: Option<std::time::Instant>,
    /// Hinweis zur letzten Aktion (z. B. „kein geeigneter Ort“), bis zur nächsten
    pub note: Option<String>,
    /// Dreiecke der Lochwände im gebohrten Netz (`[start, end)`, sortiert) – dezenter Cyan-Rand
    walls: Arc<Vec<[u32; 2]>>,
}

/// Stand der Löcher für den Verlauf (⌘Z): Liste, Netz und Sichtflächen teilen sich die Daten.
#[derive(Clone)]
pub struct HolesState {
    pub list: Vec<Hole>,
    mesh: Arc<MeshInner>,
    original: Option<Arc<MeshInner>>,
    origin: Option<Arc<[u32]>>,
    visible_faces: Vec<Vec<u32>>,
}

impl PartialEq for HolesState {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list && Arc::ptr_eq(&self.mesh, &other.mesh) && self.visible_faces == other.visible_faces
    }
}

impl HolesState {
    pub fn of(model: &Model) -> Self {
        Self {
            list: model.holes.list.clone(),
            mesh: model.mesh.inner().clone(),
            original: model.holes.original.clone(),
            origin: model.holes.origin.clone(),
            visible_faces: model.visible_faces.clone(),
        }
    }

    /// Stellt Löcher, Netz und Sichtflächen am Modell her (nur, wenn sich das Netz unterscheidet).
    pub fn apply(self, model: &mut Model, platform: &Vector3<common::units::Milimeters>) {
        if Arc::ptr_eq(&self.mesh, model.mesh.inner()) && self.list == model.holes.list {
            return;
        }
        model.holes.list = self.list;
        model.holes.original = self.original;
        model.holes.set_origin(self.origin);
        model.holes.preview = None;
        model.holes.last_effects.clear();
        model.holes.drilled_at = None;
        model.holes.note = None;
        model.set_inner(self.mesh, platform);
        model.visible_faces = self.visible_faces;
    }
}

impl Holes {
    pub fn list(&self) -> &[Hole] {
        &self.list
    }

    pub fn count(&self) -> usize {
        self.list.len()
    }

    /// Kennung des Stands (gleich, solange niemand bohrt oder entfernt).
    pub fn hash(&self) -> String {
        holes::holes_hash(&self.list)
    }

    /// Alles vergessen (anderes Netz geladen, z. B. Reparatur oder Neu-Laden).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Dreiecke der Lochwände (`[start, end)`, sortiert; leer ohne Löcher).
    pub fn wall_ranges(&self) -> &[[u32; 2]] {
        &self.walls
    }

    /// Herkunft je Dreieck setzen (und die Bereiche der Lochwände daraus).
    fn set_origin(&mut self, origin: Option<Arc<[u32]>>) {
        let mut walls: Vec<[u32; 2]> = Vec::new();
        for (i, &o) in origin.iter().flat_map(|o| o.iter()).enumerate() {
            if o != NEW_FACE {
                continue;
            }
            let i = i as u32;
            match walls.last_mut() {
                Some(last) if last[1] == i => last[1] = i + 1,
                _ => walls.push([i, i + 1]),
            }
        }
        self.walls = Arc::new(walls);
        self.origin = origin;
    }

    /// Hintergrund-Aufgabe setzen bzw. beenden (`None`).
    pub fn set_busy(&mut self, busy: Option<HoleBusy>) {
        self.busy = busy;
        self.busy_at = busy.map(|_| std::time::Instant::now());
    }

    /// Ungebohrtes Netz (ohne Löcher: `None`).
    pub fn original(&self) -> Option<&Arc<MeshInner>> {
        self.original.as_ref()
    }

    /// Dreieck des ungebohrten Netzes zu Dreieck `f` des aktuellen (`None`: Lochwand).
    pub fn original_face(&self, f: u32) -> Option<u32> {
        match &self.origin {
            Some(o) => o.get(f as usize).copied().filter(|&x| x != NEW_FACE),
            None => Some(f),
        }
    }
}

fn to_meshkit(inner: &MeshInner) -> meshkit::Mesh {
    meshkit::Mesh::new(inner.vertices.to_vec(), inner.faces.to_vec())
}

/// Ergebnis eines Bohrens (im Hintergrund gerechnet, [`drill_mesh`]): neues Netz, Herkunft je
/// Dreieck und das Original, aus dem gebohrt wurde.
pub struct DrillResult {
    inner: Arc<MeshInner>,
    origin: Option<Arc<[u32]>>,
    original: Arc<MeshInner>,
}

/// Bohrt `list` (Netzkoordinaten) aus `original` – rechenintensiv (Mesh-Boolean), ohne Modell,
/// daher im Hintergrund. Leere Liste: Original.
pub fn drill_mesh(original: Arc<MeshInner>, list: &[Hole]) -> Result<DrillResult> {
    if list.is_empty() {
        return Ok(DrillResult { inner: original.clone(), origin: None, original });
    }
    let (drilled, origin) = holes::drill_mapped(&to_meshkit(&original), list)?;
    let inner = Arc::new(MeshInner { vertices: drilled.vertices.into_boxed_slice(), faces: drilled.faces.into_boxed_slice() });
    Ok(DrillResult { inner, origin: Some(Arc::<[u32]>::from(origin)), original })
}

impl Model {
    /// Netz, aus dem gebohrt wird: das Original (falls schon gebohrt), sonst das aktuelle.
    pub fn hole_base(&self) -> Arc<MeshInner> {
        self.holes.original.clone().unwrap_or_else(|| self.mesh.inner().clone())
    }

    /// Bohrt `list` (Netzkoordinaten) aus dem Original neu: Netz, Sichtflächen und Herkunft
    /// folgen; Stützen bleiben (Kontakte im Loch: [`remove_supports_in_holes`]). Leere Liste:
    /// Original zurück. Fehler (z. B. Netz nicht wasserdicht): Modell unverändert.
    #[cfg(test)]
    pub fn set_holes(&mut self, list: Vec<Hole>, platform: &Vector3<common::units::Milimeters>) -> Result<()> {
        let drilled = drill_mesh(self.hole_base(), &list)?;
        self.adopt_drilled(list, drilled, platform)
    }

    /// Übernimmt ein im Hintergrund gebohrtes Netz ([`drill_mesh`]). Fehler, wenn das Modell
    /// inzwischen ein anderes Original hat (⌘Z, Neu-Laden, Reparatur während des Bohrens).
    pub fn adopt_drilled(&mut self, list: Vec<Hole>, drilled: DrillResult, platform: &Vector3<common::units::Milimeters>) -> Result<()> {
        ensure!(Arc::ptr_eq(&drilled.original, &self.hole_base()), "{}", tr!("The model changed while drilling – nothing was drilled."));
        let DrillResult { inner, origin, original } = drilled;
        // Sichtflächen: aktuelles Netz → Original → neues Netz
        if !self.visible_faces.is_empty() {
            let to_orig = |f: u32| match &self.holes.origin {
                Some(o) => o.get(f as usize).copied().filter(|&x| x != NEW_FACE),
                None => Some(f),
            };
            let count = inner.faces.len() as u32;
            let regions: Vec<Vec<u32>> = (self.visible_faces.iter())
                .map(|r| {
                    let orig: std::collections::HashSet<u32> = r.iter().filter_map(|&f| to_orig(f)).collect();
                    match &origin {
                        Some(o) => (0..count).filter(|&i| orig.contains(&o[i as usize])).collect(),
                        None => {
                            let mut v: Vec<u32> = orig.into_iter().filter(|&f| f < count).collect();
                            v.sort_unstable();
                            v
                        }
                    }
                })
                .filter(|r: &Vec<u32>| !r.is_empty())
                .collect();
            self.visible_faces = regions;
        }
        self.holes.original = origin.is_some().then_some(original);
        self.holes.set_origin(origin);
        self.holes.list = list;
        self.set_inner(inner, platform);
        Ok(())
    }
}

/// Matrix einer Lage (wie `Mesh::update_transformation_matrix`).
pub fn placement_matrix(position: Vector3<f32>, rotation: Vector3<f32>, scale: Vector3<f32>) -> Matrix4<f32> {
    Matrix4::new_translation(&position)
        * Matrix4::new_nonuniform_scaling(&scale)
        * Matrix4::from_euler_angles(rotation.x, rotation.y, rotation.z)
}

/// Fehlertext „zu viele Löcher (n)“ (höchstens 64 je Modell).
pub(crate) fn too_many_holes(n: usize) -> String {
    tr!("too many holes ({count})").replace("{count}", &n.to_string())
}

/// Gleichmäßige Skalierung einer Lage (Betrag), sonst Fehler.
fn uniform(scale: Vector3<f32>) -> Result<f32> {
    let s = scale.abs();
    ensure!(
        (s.x - s.y).abs() <= 1e-4 * s.x.max(1e-6) && (s.x - s.z).abs() <= 1e-4 * s.x.max(1e-6) && s.x > 0.0,
        "{}",
        tr!("Holes only with uniform scaling")
    );
    Ok(s.x)
}

/// Löcher aus dem Rahmen `world` (Transformation Netz → Rahmen, Skalierung `scale`) in
/// Netzkoordinaten.
pub fn to_local(world: &Matrix4<f32>, scale: Vector3<f32>, holes: &[Hole]) -> Result<Vec<Hole>> {
    let s = uniform(scale)?;
    let inv = world.try_inverse().ok_or_else(|| anyhow!(tr!("Orientation cannot be inverted")))?;
    let out: Vec<Hole> = holes.iter().map(|h| h.mapped(|p| (inv * p.push(1.0)).xyz(), 1.0 / s)).collect();
    for h in &out {
        h.validate()?;
    }
    Ok(out)
}

/// Löcher (Netzkoordinaten) in der aktuellen Weltlage des Netzes (Rahmen von `export_model`).
pub fn to_world(mesh: &Mesh, holes: &[Hole]) -> Vec<Hole> {
    let s = mesh.scale().abs();
    let s = (s.x * s.y * s.z).cbrt();
    holes.iter().map(|h| h.mapped(|p| mesh.transform(&p), s)).collect()
}

/// Verwirft Stützen, deren Kontakt in einem Loch liegt (Weltlage). Liefert ihre Anzahl.
pub fn remove_supports_in_holes(model: &mut Model) -> usize {
    let Some(set) = model.supports.active() else { return 0 };
    let ids: Vec<(u32, f32)> = set.supports.iter().map(|s| (s.id, s.tip_diameter_mm)).collect();
    let world = to_world(&model.mesh, model.holes.list());
    let mut gone = 0;
    for (id, tip) in ids {
        let id = crate::core::project::supports::SupportId(id);
        let Some(info) = model.supports.get(id) else { continue };
        let contact = info.points[0];
        if world.iter().any(|h| h.contains(contact, tip * 0.5 + 0.2)) {
            model.supports.remove(id);
            gone += 1;
        }
    }
    gone
}

/// Ergebnis von [`drill_holes`]: Antwort (JSON) und Aufgaben, die die App starten soll
/// (Netz-Analyse, ggf. Stützen neu erzeugen).
pub struct Drilled {
    pub reply: serde_json::Value,
    pub tasks: Vec<Box<dyn crate::task::Task>>,
    /// Zeile für den Chat-Verlauf wie im Verlauf: „Loch geändert“, „Löcher gebohrt: 2“ …
    pub note: String,
}

/// Neue Lochliste `list` (Netzkoordinaten) an Modell `id` bohren – EIN Verlaufsschritt.
/// Stützen mit Kontakt im Loch werden verworfen; mit `regenerate` (und vorhandenen Stützen)
/// startet „Stützen generieren“ mit den bisherigen Einstellungen und geht im selben Schritt auf.
/// `effects`: Vorher/Nachher für die Rückmeldung (L5). Offene Vorschau wird geschlossen.
/// Rechnet im aufrufenden Thread; die App bohrt im Hintergrund ([`crate::task::DrillHoles`]).
pub fn drill_holes(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: crate::core::project::model::ModelId,
    list: Vec<Hole>,
    regenerate: bool,
    effects: Vec<ZoneEffect>,
    assistant: bool,
) -> Result<Drilled> {
    let model = project.model(id).ok_or_else(|| anyhow!(tr!("Model no longer exists")))?;
    ensure!(list.len() <= 64, "{}", too_many_holes(list.len()));
    let drilled = drill_mesh(model.hole_base(), &list)?;
    finish_drill(project, history, id, list, drilled, regenerate, effects, assistant)
}

/// Zweiter Teil von [`drill_holes`] im UI-Thread: gebohrtes Netz übernehmen, Stützen im Loch
/// verwerfen, Verlaufsschritt, Folgeaufgaben.
#[allow(clippy::too_many_arguments)]
pub fn finish_drill(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: crate::core::project::model::ModelId,
    list: Vec<Hole>,
    drilled: DrillResult,
    regenerate: bool,
    effects: Vec<ZoneEffect>,
    assistant: bool,
) -> Result<Drilled> {
    use crate::core::history::{HoleChange, ModelState, StateChange};
    let platform = project.slice_config.platform_size;
    let model = project.model(id).ok_or_else(|| anyhow!(tr!("Model no longer exists")))?;
    let before = ModelState::of(model);
    let n_before = model.holes.count();
    let list_before = model.holes.list().to_vec();
    let params = model.supports.active().map(|s| s.params.clone());
    model.adopt_drilled(list, drilled, &platform)?;
    let removed = remove_supports_in_holes(model);
    model.holes.preview = None;
    model.holes.last_effects = effects;
    model.holes.drilled_at = Some(std::time::Instant::now());
    model.holes.note = None;
    let kind = HoleChange::between(n_before, model.holes.count());
    let one = changed_holes(&list_before, model.holes.list()) == 1;
    let note = change_note(kind, one, model.holes.count());
    // mit Stützen offen für die neu erzeugten (ORSA oder Assistent): ein ⌘Z für beides
    history.track_state(id, StateChange::Holes { kind, assistant, one }, before, params.is_some());
    let mut tasks: Vec<Box<dyn crate::task::Task>> = vec![Box::new(crate::task::MeshAnalysis::new(model))];
    let regenerating = match (regenerate, params) {
        (true, Some(params)) => {
            // Herkunft wie das Bohren: durch den Assistenten → seine Stützen (H5)
            let origin = if assistant { crate::core::project::supports::Origin::Assistant } else { crate::core::project::supports::Origin::Ribbon };
            tasks.push(Box::new(crate::task::GenerateSupports::generate(model, params, true).with_origin(origin)));
            true
        }
        _ => false,
    };
    let reply = serde_json::json!({
        "holes": model.holes.count(),
        "triangles": model.mesh.face_count(),
        "removed_supports": removed,
        "regenerating_supports": regenerating,
        "holes_hash": model.holes.hash(),
    });
    Ok(Drilled { reply, tasks, note })
}

/// Chat-Zeile zu einer Loch-Änderung, gleich lautend wie der Verlaufsschritt (D): ein Loch
/// „Loch gebohrt/entfernt/geändert“, mehrere „Löcher gebohrt: n“ (n = Löcher danach) bzw.
/// „Löcher entfernt/geändert“.
pub fn change_note(kind: crate::core::history::HoleChange, one: bool, count: usize) -> String {
    use crate::core::history::HoleChange as C;
    match (kind, one) {
        (C::Drilled, true) => tr!("Drilled Hole").to_owned(),
        (C::Removed, true) => tr!("Removed Hole").to_owned(),
        (C::Changed, true) => tr!("Changed Hole").to_owned(),
        (C::Drilled, false) => format!("{} {count}", tr!("Holes drilled:")),
        (C::Removed, false) => tr!("Removed Holes").to_owned(),
        (C::Changed, false) => tr!("Changed Holes").to_owned(),
    }
}

/// Anzahl der Löcher (nach ID), die neu, weg oder anders sind – für „Loch“ bzw. „Löcher“ im
/// Verlauf.
pub fn changed_holes(before: &[Hole], after: &[Hole]) -> usize {
    let mut ids: Vec<u32> = (before.iter().filter(|h| !after.contains(h)))
        .chain(after.iter().filter(|h| !before.contains(h)))
        .map(|h| h.id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.len()
}

/// Vorschau ablegen (ersetzt eine offene); Netz unverändert.
pub fn set_preview(model: &mut Model, holes: Vec<Hole>, effects: Vec<ZoneEffect>, regenerate: bool) {
    model.holes.preview = Some(HolePreview::new(holes, effects, regenerate));
    model.holes.note = None;
}

/// Gleiches Loch an anderer Stelle der Liste (gleiche ID und Achse) – z. B. „Ø vergrößern“.
fn same_axis(a: &Hole, b: &Hole) -> bool {
    let d = |x: [f32; 3], y: [f32; 3]| (Vector3::from(x) - Vector3::from(y)).norm();
    a.id == b.id && d(a.at_mm, b.at_mm) < 1e-3 && d(a.dir, b.dir) < 1e-3
}

/// Lochliste nach dem „Bohren“ der Vorschau von `model`: angehakte Löcher zu den vorhandenen
/// (neue IDs, falls belegt); ein Loch mit ID und Achse eines vorhandenen ersetzt dieses (anderer
/// Ø). Dazu „Stützen neu erzeugen“ und Vorher/Nachher der Auswahl.
pub fn preview_list(model: &Model) -> Result<(Vec<Hole>, bool, Vec<ZoneEffect>)> {
    let preview = model.holes.preview.as_ref().ok_or_else(|| anyhow!("{}", tr!("No hole preview open")))?;
    let mut list = model.holes.list().to_vec();
    let mut next = holes::next_id(&list);
    let mut changed = 0;
    for mut h in preview.chosen() {
        // gebohrtes Loch verschoben bzw. Ø geändert (L3): ersetzt das mit derselben ID
        if preview.replaces.contains(&h.id)
            && let Some(old) = list.iter_mut().find(|x| x.id == h.id)
        {
            *old = h;
            changed += 1;
            continue;
        }
        if let Some(old) = list.iter_mut().find(|x| same_axis(x, &h)) {
            *old = h;
            changed += 1;
            continue;
        }
        if list.iter().any(|x| x.id == h.id) {
            h.id = next;
        }
        next = next.max(h.id + 1);
        list.push(h);
        changed += 1;
    }
    ensure!(changed > 0, "{}", tr!("No hole ticked"));
    ensure!(list.len() <= 64, "{}", too_many_holes(list.len()));
    Ok((list, preview.regenerate_supports, preview.chosen_effects()))
}

/// „Bohren“ einer Vorschau (im aufrufenden Thread; die App nutzt [`crate::task::DrillHoles`]).
pub fn apply_preview(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: crate::core::project::model::ModelId,
    assistant: bool,
) -> Result<Drilled> {
    let model = project.model(id).ok_or_else(|| anyhow!(tr!("Model no longer exists")))?;
    let (list, regenerate, effects) = preview_list(model)?;
    drill_holes(project, history, id, list, regenerate, effects, assistant)
}

/// „Alle entfernen“ (Menüband, L1) bzw. „Original wiederherstellen“ (Objekte-Karte, L6): alle
/// Löcher von Modell `id` entfernen, das ungebohrte Netz zurück (ursprüngliche Dreiecksanzahl) –
/// EIN Verlaufsschritt („Löcher entfernt“). Vorhandene Stützen werden wie beim Bohren mit ihren
/// bisherigen Einstellungen neu erzeugt (sonst fehlt dort, wo das Loch war, eine Stütze) und gehen
/// im selben Schritt auf – ⌘Z bringt Löcher und vorige Stützen zusammen zurück. Eine offene
/// Vorschau wird geschlossen. Ohne Löcher bzw. während des Bohrens: Fehler.
pub fn remove_all(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: crate::core::project::model::ModelId,
) -> Result<Drilled> {
    let model = project.model(id).ok_or_else(|| anyhow!(tr!("Model no longer exists")))?;
    ensure!(model.holes.count() > 0, "{}", tr!("The model has no holes"));
    ensure!(model.holes.busy != Some(HoleBusy::Drilling), "{}", tr!("Holes are already being drilled"));
    let done = drill_holes(project, history, id, Vec::new(), true, Vec::new(), false)?;
    if let Some(model) = project.model(id) {
        // keine Rückmeldung „behoben“ (L5) für ein Entfernen
        model.holes.drilled_at = None;
    }
    Ok(done)
}

// ---------------------------------------------------------------- Ø-Feld (Menüband, L1)

/// Bereich des Ø-Felds im Menüband (mm): ab dem kleinsten Ø, durch den Harz noch abläuft
/// (`holes::MIN_DRAIN_DIAMETER_MM`), bis zum größten, den die Engine bohrt.
pub const RIBBON_DIAMETER: std::ops::RangeInclusive<f32> = holes::MIN_DRAIN_DIAMETER_MM..=*holes::DIAMETER_RANGE.end();

/// Wert für das Ø-Feld: auf [`RIBBON_DIAMETER`] begrenzt; Unsinn (NaN, ∞) ergibt den Standard.
pub fn clamp_diameter(d: f32) -> f32 {
    if d.is_finite() { d.clamp(*RIBBON_DIAMETER.start(), *RIBBON_DIAMETER.end()) } else { holes::DEFAULT_DIAMETER_MM }
}

/// Ø eines Vorschlags beim gewünschten Ø `desired` (Ø-Feld): der gewünschte – außer die Engine
/// musste kleiner werden, weil der Standard-Ø dort nicht passt; dann höchstens ihr Ø. Mit dem
/// Standard im Feld bleibt also alles wie von der Engine vorgeschlagen.
pub fn suggested_diameter(engine: f32, desired: f32) -> f32 {
    let desired = clamp_diameter(desired);
    if engine < holes::DEFAULT_DIAMETER_MM - 1e-3 { engine.min(desired) } else { desired }
}

/// `list` (Netzkoordinaten) mit Ø `diameter` in Weltlage (wie [`to_world`] skaliert).
pub fn resized(mesh: &Mesh, list: &[Hole], diameter: f32) -> Vec<Hole> {
    let s = mesh.scale().abs();
    let s = (s.x * s.y * s.z).cbrt().max(1e-6);
    let d = clamp_diameter(diameter) / s;
    list.iter().map(|h| Hole { diameter_mm: d, ..h.clone() }).collect()
}

// ---------------------------------------------------------------- Vorschläge (Hintergrund)

/// Mulde, auf die sich ein Vorschlag beschränkt (aus einer Zone der Risikokarte bzw. einem Rest
/// nach dem Bohren). Zugeordnet wird die Mulde gleicher Art mit dem nächsten Wert und Ort.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneFilter {
    pub kind: analyze::PocketKind,
    /// Kennzahl (Saugnapf mm², sonst mm³)
    pub value: f32,
    /// Ort (Analyse-Rahmen der aktuellen Lage, mm), falls bekannt
    pub at_mm: Option<[f32; 3]>,
    /// Höhenbereich, falls bekannt
    pub z_mm: Option<[f32; 2]>,
}

impl ZoneFilter {
    /// Filter zu einer Zone der Risikokarte (nur Saugnapf, Harzfalle, Hohlraum).
    pub fn of_zone(z: &supportgen::RiskZone) -> Option<Self> {
        let kind = pocket_kind(z.kind)?;
        Some(Self { kind, value: z.value, at_mm: Some(z.at_mm), z_mm: Some(z.z_mm) })
    }
}

/// Art der Mulde zu einer Risiko-Art (Löcher helfen nur bei diesen).
pub fn pocket_kind(kind: supportgen::RiskKind) -> Option<analyze::PocketKind> {
    use analyze::PocketKind as P;
    use supportgen::RiskKind as R;
    match kind {
        R::SuctionCup => Some(P::SuctionCup),
        R::ResinTrap => Some(P::ResinTrap),
        R::ClosedVoid => Some(P::ClosedCavity),
        _ => None,
    }
}

/// Was die Vorschau rechnen soll.
#[derive(Clone, Debug)]
pub enum PreviewJob {
    /// Vorschläge der Engine (alle Mulden bzw. nur die zum Filter) mit gewünschtem Ø (Weltlage,
    /// mm; Ø-Feld im Menüband, [`suggested_diameter`])
    Suggest(Option<ZoneFilter>, f32),
    /// gegebene Löcher (Netzkoordinaten), z. B. „Ø vergrößern“ oder geänderte Auswahl
    Holes(Vec<Hole>),
}

/// Ergebnis einer Vorschau-Rechnung: Löcher (Netzkoordinaten) und Vorher/Nachher.
#[derive(Clone, Debug, Default)]
pub struct PreviewOutcome {
    pub holes: Vec<Hole>,
    pub effects: Vec<ZoneEffect>,
    /// Hinweis, falls kein Loch vorgeschlagen werden konnte
    pub note: Option<String>,
}

/// Index der Mulde in `a`, die zu `f` passt (gleiche Art, nächster Wert und Ort).
fn matching_pocket(a: &analyze::Analysis, f: &ZoneFilter) -> Option<usize> {
    use analyze::PocketKind as P;
    let list = match f.kind {
        P::SuctionCup => &a.suction_cups,
        P::ResinTrap => &a.resin_traps,
        P::ClosedCavity => &a.closed_cavities,
    };
    let value = |p: &analyze::Pocket| if f.kind == P::SuctionCup { p.max_area_mm2 } else { p.volume_mm3 };
    let cost = |p: &analyze::Pocket| {
        let v = (value(p) - f.value).abs() / f.value.abs().max(1.0);
        let at = f.at_mm.map_or(0.0, |at| {
            let c = Vector3::new(p.centroid_mm[0], p.centroid_mm[1], 0.5 * (p.z_from_mm + p.z_to_mm));
            (c - Vector3::from(at)).norm() / 10.0
        });
        v + at
    };
    (0..list.len()).min_by(|&i, &j| cost(&list[i]).total_cmp(&cost(&list[j])))
}

/// Vorschau rechnen (Hintergrund): Netz in Weltlage wie `export_model` (Rahmen der Engine,
/// Drehung 0), Analyse wie die Risikokarte, Vorschläge bzw. gegebene Löcher, Vorher/Nachher auf
/// einer gebohrten Kopie. `existing`: schon gebohrte Löcher (für freie IDs).
pub fn compute_preview(mesh: &Mesh, visible_faces: &[Vec<u32>], existing: &[Hole], job: &PreviewJob) -> Result<PreviewOutcome> {
    let input = crate::core::project::supports::EngineInput::new(mesh, visible_faces, None);
    let rot = [0.0; 3];
    let analysis = analyze::analyze(&input.mesh, rot, &analyze::AnalysisParams::default(), &input.cosmetic);
    let world: Vec<Hole> = match job {
        PreviewJob::Holes(local) => to_world(mesh, local),
        PreviewJob::Suggest(filter, desired) => {
            let mut s = holes::suggest_holes(&input.mesh, rot, &analysis, &input.cosmetic);
            if let Some(f) = filter {
                let index = matching_pocket(&analysis, f);
                let own: Vec<_> = s.iter().filter(|h| h.zone.kind == f.kind && Some(h.zone.index) == index).cloned().collect();
                // Saugnapf, der später zum Hohlraum wird: dessen Löcher lösen ihn mit
                let overlap = |h: &holes::HoleSuggestion| f.z_mm.is_some_and(|z| h.zone.z_from_mm <= z[1] && z[0] <= h.zone.z_to_mm);
                s = match own.is_empty() && f.kind == analyze::PocketKind::SuctionCup {
                    true => s.into_iter().filter(|h| h.zone.kind == analyze::PocketKind::ClosedCavity && overlap(h)).collect(),
                    false => own,
                };
            }
            let frame = holes::Frame::of(&input.mesh, rot);
            let first = holes::next_id(existing);
            (s.iter().enumerate())
                .map(|(i, h)| {
                    let hole = h.to_hole(first + i as u32, &frame);
                    Hole { diameter_mm: suggested_diameter(hole.diameter_mm, *desired), ..hole }
                })
                .collect()
        }
    };
    if world.is_empty() {
        let note = tr!("No suitable spot for a hole found here (visible faces or walls too thick) – tilting the model may help.");
        return Ok(PreviewOutcome { note: Some(note.to_owned()), ..Default::default() });
    }
    let (effects, _) = holes::preview_effects_in(&input.mesh, rot, &world, &analysis, &input.cosmetic, crate::i18n::engine_lang())?;
    let holes = match job {
        PreviewJob::Holes(local) => local.clone(),
        PreviewJob::Suggest(..) => to_local(mesh.transformation_matrix(), mesh.scale(), &world)?,
    };
    Ok(PreviewOutcome { holes, effects, note: None })
}

/// Projektdatei: Abschnitt mit den Löchern je Modell (Index in `Project::models`). Binär:
/// Anzahl, je Eintrag Modell-Index, Liste als JSON, Original (Ecken, Dreiecke) und Herkunft.
pub fn encode(models: &[Model]) -> Option<Vec<u8>> {
    let entries: Vec<(usize, &Model)> = models.iter().enumerate().filter(|(_, m)| m.holes.count() > 0).collect();
    if entries.is_empty() {
        return None;
    }
    let mut ser = common::serde::DynamicSerializer::new();
    ser.write_u32_be(1); // Version
    ser.write_u32_be(entries.len() as u32);
    for (i, m) in entries {
        ser.write_u32_be(i as u32);
        let json = serde_json::to_vec(m.holes.list()).unwrap_or_default();
        ser.write_u32_be(json.len() as u32);
        ser.write_bytes(&json);
        let original = m.holes.original().cloned().unwrap_or_else(|| m.mesh.inner().clone());
        ser.write_u32_be(original.vertices.len() as u32);
        for v in original.vertices.iter() {
            v.iter().for_each(|x| ser.write_f32_be(*x));
        }
        ser.write_u32_be(original.faces.len() as u32);
        for f in original.faces.iter() {
            f.iter().for_each(|x| ser.write_u32_be(*x));
        }
        let origin = m.holes.origin.clone().unwrap_or_else(|| Arc::from(Vec::new()));
        ser.write_u32_be(origin.len() as u32);
        origin.iter().for_each(|x| ser.write_u32_be(*x));
    }
    Some(ser.into_inner())
}

/// Liest den Abschnitt und setzt die Löcher an die Modelle (deren Netz ist schon das gebohrte).
/// Unlesbares wird übergangen; passt die Herkunft nicht zum Netz, fehlt sie nur.
pub fn decode(bytes: &[u8], models: &mut [Model]) {
    let mut des = common::serde::SliceDeserializer::new(bytes);
    let left = |des: &mut common::serde::SliceDeserializer, n: usize| des.size().saturating_sub(des.pos()) >= n;
    if !left(&mut des, 8) || des.read_u32_be() != 1 {
        return;
    }
    let count = des.read_u32_be();
    for _ in 0..count {
        if !left(&mut des, 8) {
            return;
        }
        let index = des.read_u32_be() as usize;
        let len = des.read_u32_be() as usize;
        if !left(&mut des, len) {
            return;
        }
        let list: Vec<Hole> = serde_json::from_slice(&des.read_bytes(len)).unwrap_or_default();
        let read_u32s = |des: &mut common::serde::SliceDeserializer, per: usize| -> Option<Vec<u32>> {
            if !left(des, 4) {
                return None;
            }
            let n = des.read_u32_be() as usize;
            if !left(des, n.checked_mul(per * 4)?) {
                return None;
            }
            Some((0..n * per).map(|_| des.read_u32_be()).collect())
        };
        let Some(verts) = read_u32s(&mut des, 3) else { return };
        let Some(faces) = read_u32s(&mut des, 3) else { return };
        let Some(origin) = read_u32s(&mut des, 1) else { return };
        let Some(model) = models.get_mut(index) else { continue };
        if list.is_empty() {
            continue;
        }
        let vertices: Vec<Vector3<f32>> = verts.chunks_exact(3).map(|v| Vector3::new(f32::from_bits(v[0]), f32::from_bits(v[1]), f32::from_bits(v[2]))).collect();
        let faces: Vec<[u32; 3]> = faces.chunks_exact(3).map(|f| [f[0], f[1], f[2]]).collect();
        if faces.iter().flatten().any(|&i| i as usize >= vertices.len()) {
            continue;
        }
        model.holes.list = list;
        model.holes.original = Some(Arc::new(MeshInner { vertices: vertices.into_boxed_slice(), faces: faces.into_boxed_slice() }));
        model.holes.set_origin((origin.len() == model.mesh.face_count()).then(|| Arc::from(origin)));
    }
}

pub mod manual;

#[cfg(test)]
mod tests;
