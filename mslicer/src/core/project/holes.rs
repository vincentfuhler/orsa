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
    /// Vorher/Nachher je Mulde, wenn alle Löcher gebohrt würden
    pub effects: Vec<ZoneEffect>,
    /// Stützen danach neu erzeugen (Standard an, Vincent)
    pub regenerate_supports: bool,
}

impl HolePreview {
    pub fn new(holes: Vec<Hole>, effects: Vec<ZoneEffect>, regenerate_supports: bool) -> Self {
        let selected = vec![true; holes.len()];
        Self { holes, selected, effects, regenerate_supports }
    }

    /// Angehakte Löcher.
    pub fn chosen(&self) -> Vec<Hole> {
        (self.holes.iter().zip(&self.selected)).filter(|(_, s)| **s).map(|(h, _)| h.clone()).collect()
    }

    /// Vorher/Nachher, das zu den angehakten Löchern passt (Zonen, deren Löcher alle gewählt sind).
    pub fn chosen_effects(&self) -> Vec<ZoneEffect> {
        let ids: Vec<u32> = self.chosen().iter().map(|h| h.id).collect();
        (self.effects.iter()).filter(|e| e.holes.iter().all(|h| ids.contains(h))).cloned().collect()
    }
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
        model.holes.origin = self.origin;
        model.holes.preview = None;
        model.holes.last_effects.clear();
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

    /// Ungebohrtes Netz (ohne Löcher: `None`).
    pub fn original(&self) -> Option<&Arc<MeshInner>> {
        self.original.as_ref()
    }
}

fn to_meshkit(inner: &MeshInner) -> meshkit::Mesh {
    meshkit::Mesh::new(inner.vertices.to_vec(), inner.faces.to_vec())
}

impl Model {
    /// Bohrt `list` (Netzkoordinaten) aus dem Original neu: Netz, Sichtflächen und Herkunft
    /// folgen; Stützen bleiben (Kontakte im Loch: [`remove_supports_in_holes`]). Leere Liste:
    /// Original zurück. Fehler (z. B. Netz nicht wasserdicht): Modell unverändert.
    pub fn set_holes(&mut self, list: Vec<Hole>, platform: &Vector3<common::units::Milimeters>) -> Result<()> {
        let original = self.holes.original.clone().unwrap_or_else(|| self.mesh.inner().clone());
        let (inner, origin) = if list.is_empty() {
            (original.clone(), None)
        } else {
            let (drilled, origin) = holes::drill_mapped(&to_meshkit(&original), &list)?;
            let inner = Arc::new(MeshInner {
                vertices: drilled.vertices.into_boxed_slice(),
                faces: drilled.faces.into_boxed_slice(),
            });
            (inner, Some(Arc::<[u32]>::from(origin)))
        };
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
        self.holes.origin = origin;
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

/// Gleichmäßige Skalierung einer Lage (Betrag), sonst Fehler.
fn uniform(scale: Vector3<f32>) -> Result<f32> {
    let s = scale.abs();
    ensure!(
        (s.x - s.y).abs() <= 1e-4 * s.x.max(1e-6) && (s.x - s.z).abs() <= 1e-4 * s.x.max(1e-6) && s.x > 0.0,
        "Löcher nur bei gleichmäßiger Skalierung"
    );
    Ok(s.x)
}

/// Löcher aus dem Rahmen `world` (Transformation Netz → Rahmen, Skalierung `scale`) in
/// Netzkoordinaten.
pub fn to_local(world: &Matrix4<f32>, scale: Vector3<f32>, holes: &[Hole]) -> Result<Vec<Hole>> {
    let s = uniform(scale)?;
    let inv = world.try_inverse().ok_or_else(|| anyhow!("Lage nicht umkehrbar"))?;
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
}

/// Neue Lochliste `list` (Netzkoordinaten) an Modell `id` bohren – EIN Verlaufsschritt.
/// Stützen mit Kontakt im Loch werden verworfen; mit `regenerate` (und vorhandenen Stützen)
/// startet „Stützen generieren“ mit den bisherigen Einstellungen und geht im selben Schritt auf.
/// `effects`: Vorher/Nachher für die Rückmeldung (L5). Offene Vorschau wird geschlossen.
pub fn drill_holes(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: crate::core::project::model::ModelId,
    list: Vec<Hole>,
    regenerate: bool,
    effects: Vec<ZoneEffect>,
    assistant: bool,
) -> Result<Drilled> {
    use crate::core::history::{HoleChange, ModelState, StateChange};
    let platform = project.slice_config.platform_size;
    let model = project.model(id).ok_or_else(|| anyhow!("Modell nicht mehr vorhanden"))?;
    ensure!(list.len() <= 64, "zu viele Löcher ({})", list.len());
    let before = ModelState::of(model);
    let n_before = model.holes.count();
    let params = model.supports.active().map(|s| s.params.clone());
    model.set_holes(list, &platform)?;
    let removed = remove_supports_in_holes(model);
    model.holes.preview = None;
    model.holes.last_effects = effects;
    let kind = HoleChange::between(n_before, model.holes.count());
    // mit Stützen offen für die neu erzeugten (ORSA oder Assistent): ein ⌘Z für beides
    history.track_state(id, StateChange::Holes { kind, assistant }, before, params.is_some());
    let mut tasks: Vec<Box<dyn crate::task::Task>> = vec![Box::new(crate::task::MeshAnalysis::new(model))];
    let regenerating = match (regenerate, params) {
        (true, Some(params)) => {
            tasks.push(Box::new(crate::task::GenerateSupports::generate(model, params, true)));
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
    Ok(Drilled { reply, tasks })
}

/// Vorschau ablegen (ersetzt eine offene); Netz unverändert.
pub fn set_preview(model: &mut Model, holes: Vec<Hole>, effects: Vec<ZoneEffect>, regenerate: bool) {
    model.holes.preview = Some(HolePreview::new(holes, effects, regenerate));
}

/// „Bohren“ einer Vorschau: angehakte Löcher zu den vorhandenen (neue IDs, falls belegt).
pub fn apply_preview(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: crate::core::project::model::ModelId,
    assistant: bool,
) -> Result<Drilled> {
    let model = project.model(id).ok_or_else(|| anyhow!("Modell nicht mehr vorhanden"))?;
    let preview = model.holes.preview.clone().ok_or_else(|| anyhow!("Keine Loch-Vorschau offen"))?;
    let mut list = model.holes.list().to_vec();
    let mut next = holes::next_id(&list);
    for mut h in preview.chosen() {
        if list.iter().any(|x| x.id == h.id) {
            h.id = next;
        }
        next = next.max(h.id + 1);
        list.push(h);
    }
    ensure!(list.len() > model.holes.count(), "Kein Loch angehakt");
    drill_holes(project, history, id, list, preview.regenerate_supports, preview.chosen_effects(), assistant)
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
        model.holes.origin = (origin.len() == model.mesh.face_count()).then(|| Arc::from(origin));
    }
}

#[cfg(test)]
mod tests;
