//! ORSA: Löcher selbst setzen, verschieben, Ø ändern und löschen (Bedienkonzept L3).
//!
//! - Setzen: Strahl (Weltlage) trifft die Oberfläche ([`surface_hit`]); das Loch öffnet sich
//!   dort und geht gegen die Flächennormale durch die Wand – geprüft von der Engine
//!   (`holes::HoleProbe`, [`spot_at`]; je Modell vorbereitet, [`build_probes`]). Es landet in der
//!   Vorschau ([`preview_add`]) – gebohrt wird erst mit „Bohren“ (ein Verlaufsschritt).
//! - Verschieben/Ø ändern: Vorschau-Löcher direkt; ein gebohrtes Loch wird als Kopie gleicher ID
//!   in die Vorschau gelegt, die es beim „Bohren“ ersetzt ([`super::HolePreview::replaces`]).
//! - Löschen: Vorschau-Loch aus der Vorschau ([`preview_remove`]); gebohrtes Loch als
//!   Verlaufsschritt „Loch entfernt“ ([`remove_hole`]).

use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use holes::{Hole, HoleProbe, HoleReject};
use nalgebra::Vector3;
use slicer::geometry::mesh::MeshInner;

use super::{HolePreview, clamp_diameter, to_world};
#[cfg(test)]
use super::{Drilled, drill_holes};
use crate::core::project::model::{Model, ModelId};

/// Ausgewähltes Loch (L3): gebohrt (`preview` aus) oder in der Vorschau, über seine ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoleSel {
    pub model: ModelId,
    pub id: u32,
    pub preview: bool,
}

impl HoleSel {
    /// Das Loch (Netzkoordinaten), falls es noch da ist.
    pub fn hole<'a>(&self, model: &'a Model) -> Option<&'a Hole> {
        if model.id != self.model {
            return None;
        }
        match self.preview {
            true => model.holes.preview.as_ref()?.holes.iter().find(|h| h.id == self.id),
            false => model.holes.list().iter().find(|h| h.id == self.id),
        }
    }
}

/// Treffer eines Strahls auf der Oberfläche eines Modells (Weltlage).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceHit {
    pub model: ModelId,
    pub world: Vector3<f32>,
    /// Flächennormale nach außen (Einheitsvektor)
    pub normal: Vector3<f32>,
    pub face: usize,
    /// Abstand vom Strahlursprung (für den nächsten Treffer mehrerer Modelle)
    pub distance: f32,
}

/// Erster Treffer des Strahls `origin` + t·`dir` (Weltlage) auf `model` von außen; braucht die
/// BVH des Modells. Rückseiten (Blick ins Innere) zählen nicht.
pub fn surface_hit(model: &Model, origin: Vector3<f32>, dir: Vector3<f32>) -> Option<SurfaceHit> {
    let bvh = model.bvh.as_ref()?;
    let hit = bvh.intersect_ray(&model.mesh, origin, dir)?;
    let world = model.mesh.transform(&hit.position);
    let normal = model.mesh.transform_normal(&model.mesh.normal(hit.face)).try_normalize(1e-9)?;
    if normal.dot(&dir) >= 0.0 {
        return None;
    }
    Some(SurfaceHit { model: model.id, world, normal, face: hit.face, distance: (world - origin).norm() })
}

// ---------------------------------------------------------------- Prüfung der Engine (A)

/// Wofür eine [`Probes`] gebaut ist: ungebohrtes Netz, Drucklage, Skalierung, Sichtflächen,
/// Druck direkt auf der Platte. Ändert sich etwas davon, ist sie neu zu bauen.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeKey {
    base: usize,
    rotation: [u32; 3],
    scale: [u32; 3],
    cosmetic: Vec<u32>,
    on_plate: bool,
}

/// Alles, um die [`Probes`] eines Modells im Hintergrund zu bauen.
pub struct ProbeInput {
    pub key: ProbeKey,
    base: Arc<MeshInner>,
    rotation_deg: [f32; 3],
    scale: Vector3<f32>,
}

/// Prüfungen der Engine (`holes::HoleProbe`) für ein Modell, im Rahmen des ungebohrten Netzes
/// mit der Skalierung der Lage (mm wie in der Welt): `strict` mit Sichtflächen, `free` ohne – nur
/// wenn es Sichtflächen gibt (für „Sichtfläche – trotzdem setzen?“).
pub struct Probes {
    strict: HoleProbe,
    free: Option<HoleProbe>,
}

impl std::fmt::Debug for Probes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Probes").field("free", &self.free.is_some()).finish_non_exhaustive()
    }
}

/// Druck direkt auf der Platte: keine Stützen und das Modell liegt auf (unterste Öffnung
/// zugedeckt, `HoleProbe::on_plate`).
pub fn prints_on_plate(model: &Model) -> bool {
    model.supports.active().is_none() && model.bounds.min.z <= 0.05
}

/// Sichtflächen als Dreiecke des ungebohrten Netzes (sortiert).
pub fn cosmetic_faces(model: &Model) -> Vec<u32> {
    let mut v: Vec<u32> = model.visible_faces.iter().flatten().filter_map(|&f| model.holes.original_face(f)).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Eingabe für [`build_probes`] zum jetzigen Stand von `model`.
pub fn probe_input(model: &Model) -> ProbeInput {
    let base = model.hole_base();
    let rotation = model.mesh.rotation();
    let scale = model.mesh.scale();
    let bits = |v: Vector3<f32>| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
    let key = ProbeKey {
        base: Arc::as_ptr(&base) as usize,
        rotation: bits(rotation),
        scale: bits(scale),
        cosmetic: cosmetic_faces(model),
        on_plate: prints_on_plate(model),
    };
    ProbeInput { key, base, rotation_deg: rotation.map(f32::to_degrees).into(), scale }
}

/// Baut die Prüfungen (rechenintensiv: Index über das Netz, ~30 ms bei 130 000 Dreiecken).
pub fn build_probes(input: &ProbeInput) -> Probes {
    let s = input.scale;
    let vertices = input.base.vertices.iter().map(|v| v.component_mul(&s)).collect();
    let mesh = meshkit::Mesh::new(vertices, input.base.faces.to_vec());
    let probe = |faces: Vec<u32>| HoleProbe::new(&mesh, input.rotation_deg, &analyze::Cosmetic { cones: Vec::new(), faces }).on_plate(input.key.on_plate);
    let free = (!input.key.cosmetic.is_empty()).then(|| probe(Vec::new()));
    Probes { strict: probe(input.key.cosmetic.clone()), free }
}

/// H: Trifft die Öffnung des Lochs `h` (Netzkoordinaten, gesetzt, vorgeschlagen oder gebohrt)
/// eine festgelegte Sichtfläche – an der Öffnung oder im Ring um sie (Radius + 1 mm)? Dieselbe
/// Prüfung der Engine wie beim Setzen, am Ort und gegen die Richtung des Lochs.
pub fn on_visible_face(model: &Model, probes: &Probes, h: &Hole) -> bool {
    if probes.free.is_none() {
        return false; // keine Sichtflächen
    }
    let sc = model.mesh.scale();
    let s = (sc.x * sc.y * sc.z).abs().cbrt();
    let at = Vector3::from(h.at_mm).component_mul(&sc);
    let Some(out) = (-Vector3::from(h.dir)).component_div(&sc).try_normalize(1e-9) else { return false };
    let d = (h.diameter_mm * s).max(holes::MIN_DRAIN_DIAMETER_MM);
    matches!(probes.strict.hole_at_model(at, out, d), Err(HoleReject::Cosmetic))
}

/// Warum an einer Stelle kein Loch gesetzt wird.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoHole {
    Reject(HoleReject),
    /// Lage nicht gleichmäßig skaliert
    Scale,
}

impl NoHole {
    /// Hinweis am Cursor (wie `HoleReject::text` der Engine, übersetzt).
    pub fn text(&self) -> &'static str {
        match self {
            NoHole::Reject(HoleReject::NotOnSurface) => tr!("No hole fits here – no point on the surface"),
            NoHole::Reject(HoleReject::NoCavity) => tr!("No hole fits here – there is no cavity behind it"),
            NoHole::Reject(HoleReject::RimTooNarrow) => tr!("No hole fits here – too little wall around the opening"),
            NoHole::Reject(HoleReject::TooLong) => tr!("No hole fits here – the wall is too thick"),
            NoHole::Reject(HoleReject::Cosmetic) => tr!("No hole fits here – visible face"),
            NoHole::Reject(HoleReject::TooSmall) => tr!("Hole too small – below Ø 1.5 mm it clogs with resin"),
            NoHole::Reject(HoleReject::Blocked) => tr!("No hole fits here – the opening would be covered"),
            NoHole::Scale => tr!("Holes need a uniformly scaled model"),
        }
    }
}

/// Ergebnis der Prüfung an einer Stelle.
#[derive(Clone, Debug, PartialEq)]
pub enum Spot {
    /// Loch passt (Netzkoordinaten)
    Fits(Hole),
    /// Loch passt, aber auf einer Sichtfläche: nur nach Bestätigung
    Visible(Hole),
    /// kein Loch hier
    No(NoHole),
}

/// Prüfung der Engine an `hit` mit Ø `diameter` (Weltlage, auf 1,5–8 mm begrenzt): Öffnung auf
/// der Außenfläche, Bohrung gegen die Normale durch die Wand (Tiefe Wand + Überstand), rundum
/// genug Wand, dahinter ein Hohlraum, nicht verdeckt (auch nicht von der Platte). Das Loch kommt
/// in Netzkoordinaten mit ID `id`, Zweck von der Engine.
pub fn spot_at(model: &Model, probes: &Probes, hit: &SurfaceHit, diameter: f32, id: u32) -> Spot {
    let sc = model.mesh.scale();
    let a = sc.abs();
    let s = a.x;
    if (a.x - a.y).abs() > 1e-4 * s.max(1e-6) || (a.x - a.z).abs() > 1e-4 * s.max(1e-6) || s <= 0.0 {
        return Spot::No(NoHole::Scale);
    }
    // Rahmen der Prüfung: ungebohrtes Netz mit der Skalierung der Lage
    let point = model.mesh.inv_transform(&hit.world).component_mul(&sc);
    let Some(normal) = model.mesh.inv_transform_normal(&hit.normal).component_div(&sc).try_normalize(1e-9) else {
        return Spot::No(NoHole::Reject(HoleReject::NotOnSurface));
    };
    let d = clamp_diameter(diameter);
    let local = |spot: holes::HoleSpot| Hole { id, ..spot.hole.mapped(|p| p.component_div(&sc), 1.0 / s) };
    match probes.strict.hole_at_model(point, normal, d) {
        Ok(spot) => Spot::Fits(local(spot)),
        Err(HoleReject::Cosmetic) => match probes.free.as_ref().map(|f| f.hole_at_model(point, normal, d)) {
            Some(Ok(spot)) => Spot::Visible(local(spot)),
            Some(Err(e)) => Spot::No(NoHole::Reject(e)),
            None => Spot::No(NoHole::Reject(HoleReject::Cosmetic)),
        },
        Err(e) => Spot::No(NoHole::Reject(e)),
    }
}

/// Ø eines Lochs (Netzkoordinaten) in Weltlage.
pub fn world_diameter(model: &Model, h: &Hole) -> f32 {
    to_world(&model.mesh, std::slice::from_ref(h))[0].diameter_mm
}

/// Nächste freie ID über gebohrte und Vorschau-Löcher.
pub fn next_free_id(model: &Model) -> u32 {
    let preview = model.holes.preview.as_ref().map(|p| p.holes.as_slice()).unwrap_or(&[]);
    holes::next_id(model.holes.list()).max(holes::next_id(preview))
}

/// Vorher/Nachher der Vorschau gilt nicht mehr (Löcher geändert) – im Hintergrund neu rechnen
/// (`task::HolePreviewTask::reselect`).
pub fn stale(p: &mut HolePreview) {
    p.effects_for.clear();
}

/// Loch in die Vorschau von `model` (ohne Vorschau: neue, „Stützen neu erzeugen“ an): gleiche ID
/// ersetzt das Vorschau-Loch, sonst kommt es dazu; angehakt. `replaces`: es ersetzt beim
/// „Bohren“ das gebohrte Loch gleicher ID. Vorher/Nachher ist danach neu zu rechnen.
pub fn preview_add(model: &mut Model, hole: Hole, replaces: bool) {
    let id = hole.id;
    let p = model.holes.preview.get_or_insert_with(|| HolePreview::new(Vec::new(), Vec::new(), true));
    match p.holes.iter().position(|h| h.id == id) {
        Some(k) => {
            p.holes[k] = hole;
            p.selected[k] = true;
        }
        None => {
            p.holes.push(hole);
            p.selected.push(true);
        }
    }
    if replaces && !p.replaces.contains(&id) {
        p.replaces.push(id);
    }
    stale(p);
    model.holes.note = None;
    model.holes.last_effects.clear();
}

/// Vorschau-Loch `id` entfernen; die leere Vorschau schließt sich. `true`, wenn es da war.
pub fn preview_remove(model: &mut Model, id: u32) -> bool {
    let Some(p) = model.holes.preview.as_mut() else { return false };
    let Some(k) = p.holes.iter().position(|h| h.id == id) else { return false };
    p.holes.remove(k);
    p.selected.remove(k);
    p.replaces.retain(|&r| r != id);
    if p.holes.is_empty() {
        model.holes.preview = None;
    } else {
        stale(p);
    }
    true
}

/// Ø (Weltlage) des ausgewählten Lochs ändern: Vorschau-Loch direkt, gebohrtes als Kopie gleicher
/// ID in die Vorschau (ersetzt es beim „Bohren“). Liefert die neue Auswahl (die Kopie) bzw.
/// `None`, wenn das Loch fehlt oder schon diesen Ø hat.
pub fn resize_selected(model: &mut Model, sel: HoleSel, diameter: f32) -> Option<HoleSel> {
    let h = sel.hole(model)?.clone();
    let d = clamp_diameter(diameter);
    if (world_diameter(model, &h) - d).abs() < 1e-3 {
        return None;
    }
    let resized = super::resized(&model.mesh, std::slice::from_ref(&h), d).remove(0);
    preview_add(model, resized, !sel.preview);
    Some(HoleSel { preview: true, ..sel })
}

/// Ausgewähltes Loch an `hit` verschieben (folgt der Oberfläche, Ø bleibt): Vorschau-Loch
/// direkt, gebohrtes als Kopie gleicher ID in die Vorschau. Nur, wo die Engine ein Loch zulässt,
/// nicht auf Sichtflächen (geschützt); sonst Fehler, das Loch bleibt. Liefert die neue Auswahl.
pub fn move_selected(model: &mut Model, probes: &Probes, sel: HoleSel, hit: &SurfaceHit) -> Result<HoleSel> {
    ensure!(hit.model == model.id, "{}", tr!("different model"));
    let h = sel.hole(model).ok_or_else(|| anyhow!(tr!("Hole no longer exists")))?.clone();
    let moved = match spot_at(model, probes, hit, world_diameter(model, &h), h.id) {
        Spot::Fits(moved) => moved,
        Spot::Visible(_) => anyhow::bail!("{}", tr!("Holes are not moved onto visible faces")),
        Spot::No(e) => anyhow::bail!("{}", e.text()),
    };
    preview_add(model, moved, !sel.preview);
    Ok(HoleSel { preview: true, ..sel })
}

/// Lochliste ohne das gebohrte Loch `hole_id` (zum Bohren als EIN Verlaufsschritt „Loch
/// entfernt“; die App bohrt im Hintergrund, `task::DrillHoles`, Stützen werden wie beim Bohren neu
/// erzeugt). Nicht während einer Rechnung oder mit offener Vorschau (sie gehört zu den jetzigen
/// Löchern).
pub fn without_hole(model: &Model, hole_id: u32) -> Result<Vec<Hole>> {
    ensure!(model.holes.busy.is_none(), "{}", tr!("Wait until the hole calculation has finished"));
    ensure!(model.holes.preview.is_none(), "{}", tr!("Apply or discard the hole preview first"));
    let list: Vec<Hole> = model.holes.list().iter().filter(|h| h.id != hole_id).cloned().collect();
    ensure!(list.len() < model.holes.count(), "{}", tr!("This hole no longer exists"));
    Ok(list)
}

/// Gebohrtes Loch `hole_id` entfernen ([`without_hole`]) im aufrufenden Thread.
#[cfg(test)]
pub fn remove_hole(
    project: &mut crate::core::project::Project,
    history: &mut crate::core::history::History,
    id: ModelId,
    hole_id: u32,
) -> Result<Drilled> {
    let model = project.model(id).ok_or_else(|| anyhow!("Modell nicht mehr vorhanden"))?;
    let list = without_hole(model, hole_id)?;
    drill_holes(project, history, id, list, true, Vec::new(), false)
}

/// Nach dem Löschen von `id` auszuwählen (B): das nächste Loch der Liste `ids`, beim letzten das
/// vorige, sonst keines.
pub fn neighbor(ids: &[u32], id: u32) -> Option<u32> {
    let k = ids.iter().position(|&x| x == id)?;
    ids.get(k + 1).or_else(|| k.checked_sub(1).and_then(|j| ids.get(j))).copied()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use common::units::Milimeters;
    use nalgebra::Vector3;
    use slicer::geometry::{mesh::Mesh, partitioning::Bvh};

    use super::*;
    use crate::core::{
        history::{Action, HoleChange, History, StateChange},
        project::{Project, holes::preview_list},
    };

    /// Becher (Boden 0–2 mm, Wand r = 10–12 mm, Höhe 20, Öffnung +Z) über der Platte (wie auf
    /// Stützen, nicht „direkt auf der Platte“), mit BVH.
    fn cup() -> (Project, ModelId) {
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::cup();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(20.0, -5.0, 3.0));
        model.bvh = Some(Arc::new(Bvh::build(model.mesh.inner(), common::progress::Progress::new())));
        assert!(!prints_on_plate(&model), "über der Platte: {:?}", model.bounds.min);
        let id = model.id;
        project.models.push(model);
        (project, id)
    }

    fn model(project: &mut Project, id: ModelId) -> &mut Model {
        project.model(id).unwrap()
    }

    /// Dreiecke mit Normale/Mitte (Weltlage) nach `keep`, sortiert.
    fn region(m: &Model, keep: impl Fn(Vector3<f32>, Vector3<f32>) -> bool) -> Vec<u32> {
        (0..m.mesh.face_count() as u32)
            .filter(|&f| {
                let n = m.mesh.transform_normal(&m.mesh.normal(f as usize)).normalize();
                let [a, b, c] = m.mesh.face_verts_raw(f as usize);
                keep(n, m.mesh.transform(&((a + b + c) / 3.0)))
            })
            .collect()
    }

    fn probes(m: &Model) -> Probes {
        build_probes(&probe_input(m))
    }

    /// Loch, das passen muss.
    fn fits(m: &Model, p: &Probes, hit: &SurfaceHit, d: f32, id: u32) -> Hole {
        match spot_at(m, p, hit, d, id) {
            Spot::Fits(h) => h,
            other => panic!("Loch erwartet: {other:?}"),
        }
    }

    /// Strahl von unten auf den Boden bzw. von der Seite auf die Außenwand bzw. von oben auf den
    /// Rand (Weltlage).
    fn floor_ray(m: &Model) -> (Vector3<f32>, Vector3<f32>) {
        let c = m.mesh.transform(&Vector3::zeros());
        (Vector3::new(c.x + 3.0, c.y, c.z - 50.0), Vector3::z())
    }

    fn wall_ray(m: &Model) -> (Vector3<f32>, Vector3<f32>) {
        let c = m.mesh.transform(&Vector3::new(0.0, 0.0, 10.0));
        (Vector3::new(c.x + 60.0, c.y, c.z), -Vector3::x())
    }

    fn rim_ray(m: &Model, angle: f32) -> (Vector3<f32>, Vector3<f32>) {
        let c = m.mesh.transform(&Vector3::new(11.0 * angle.cos(), 11.0 * angle.sin(), 20.0));
        (c + Vector3::z() * 50.0, -Vector3::z())
    }

    /// A + L3 Setzen: Strahl auf den Boden → die Engine setzt die Öffnung an den Treffer, Richtung
    /// gegen die Normale, Tiefe = Bodendicke 2 mm + Überstand, Ø wie gewünscht (Weltlage), Zweck
    /// von der Engine; an der Seitenwand ebenso (Ø unter 1,5 begrenzt). Ein Klick auf den 2 mm
    /// breiten Becherrand passt nicht (das Loch liefe längs in der Wand). Aus Rückseiten wird
    /// nichts.
    #[test]
    fn placement_from_ray_hit() {
        let (mut project, id) = cup();
        let m = model(&mut project, id);
        let p = probes(m);
        let (o, d) = floor_ray(m);
        let hit = surface_hit(m, o, d).expect("Boden getroffen");
        assert!((hit.normal - (-Vector3::z())).norm() < 1e-3, "{:?}", hit.normal);
        let h = fits(m, &p, &hit, 4.0, 7);
        let w = to_world(&m.mesh, std::slice::from_ref(&h)).remove(0);
        assert_eq!(w.id, 7);
        assert!((Vector3::from(w.at_mm) - hit.world).norm() < 0.05);
        assert!((Vector3::from(w.dir) - Vector3::z()).norm() < 1e-3, "ins Modell: {:?}", w.dir);
        assert!((w.diameter_mm - 4.0).abs() < 1e-3);
        assert!((w.depth_mm - (2.0 + holes::OVERSHOOT_MM)).abs() < 0.05, "Tiefe {}", w.depth_mm);
        h.validate().unwrap();

        let (o, d) = wall_ray(m);
        let hit = surface_hit(m, o, d).expect("Wand getroffen");
        let w = to_world(&m.mesh, &[fits(m, &p, &hit, 0.2, 8)]).remove(0);
        assert!((w.diameter_mm - 1.5).abs() < 1e-3, "Ø begrenzt");
        assert!((w.depth_mm - (2.0 + holes::OVERSHOOT_MM)).abs() < 0.1, "durch die Wand: {}", w.depth_mm);

        // Rand: kein Loch, mit Grund
        let (o, d) = rim_ray(m, 0.3);
        let rim = surface_hit(m, o, d).expect("Rand getroffen");
        assert!((rim.normal - Vector3::z()).norm() < 1e-3);
        let no = spot_at(m, &p, &rim, 3.0, 9);
        assert_eq!(no, Spot::No(NoHole::Reject(HoleReject::RimTooNarrow)), "{no:?}");
        assert!(!NoHole::Reject(HoleReject::RimTooNarrow).text().is_empty());

        // aus dem Material heraus (Strahl im Boden nach unten) zählt nicht: Rückseite
        let c = m.mesh.transform(&Vector3::new(3.0, 0.0, 1.0));
        assert!(surface_hit(m, c, -Vector3::z()).is_none(), "Rückseite");
    }

    /// A: Sichtflächen der Engine (Dreiecke des ungebohrten Netzes) – auf einer Sichtfläche passt
    /// das Loch nur nach Bestätigung; liegt das Modell ohne Stützen auf der Platte, ist die
    /// Öffnung unten zugedeckt. Ändert sich das, ist die Prüfung neu zu bauen (anderer Schlüssel).
    #[test]
    fn visible_faces_and_plate() {
        let (mut project, id) = cup();
        let platform = project.slice_config.platform_size;
        let m = model(&mut project, id);
        let (o, d) = floor_ray(m);
        let hit = surface_hit(m, o, d).unwrap();
        let key0 = probe_input(m).key;
        // Sichtfläche: der ganze Boden außen (Region wie aus „Sichtflächen festlegen“)
        m.visible_faces = vec![region(m, |n, _| n.z < -0.9)];
        let key1 = probe_input(m).key;
        assert_ne!(key0, key1, "Sichtflächen geändert");
        let p = probes(m);
        assert!(matches!(spot_at(m, &p, &hit, 3.0, 1), Spot::Visible(_)), "nur nach Bestätigung");
        let (o2, d2) = wall_ray(m);
        assert!(matches!(spot_at(m, &p, &surface_hit(m, o2, d2).unwrap(), 3.0, 1), Spot::Fits(_)), "Wand bleibt frei");

        m.visible_faces.clear();
        m.align_to_bed();
        m.update_oob(&platform);
        assert!(prints_on_plate(m));
        m.bvh = Some(Arc::new(Bvh::build(m.mesh.inner(), common::progress::Progress::new())));
        let hit = surface_hit(m, floor_ray(m).0, Vector3::z()).unwrap();
        let p = probes(m);
        assert_eq!(spot_at(m, &p, &hit, 3.0, 1), Spot::No(NoHole::Reject(HoleReject::Blocked)), "auf der Platte zugedeckt");
    }

    /// H: Das Etikett „Sichtfläche“ – ein Loch, dessen Öffnung eine festgelegte Sichtfläche
    /// trifft, ist markiert, andere nicht; ohne Sichtflächen keines. Auch ein gebohrtes Loch, um
    /// das später eine Sichtfläche festgelegt wird (Dreiecke des gebohrten Netzes), wird erkannt.
    #[test]
    fn visible_face_flag() {
        let (mut project, id) = cup();
        let platform = project.slice_config.platform_size;
        let m = model(&mut project, id);
        let p = probes(m);
        let floor = fits(m, &p, &surface_hit(m, floor_ray(m).0, Vector3::z()).unwrap(), 3.0, 1);
        let (o, d) = wall_ray(m);
        let wall = fits(m, &p, &surface_hit(m, o, d).unwrap(), 3.0, 2);
        assert!(!on_visible_face(m, &p, &floor) && !on_visible_face(m, &p, &wall), "ohne Sichtflächen");

        m.visible_faces = vec![region(m, |n, _| n.z < -0.9)];
        let p = probes(m);
        assert!(on_visible_face(m, &p, &floor), "Boden ist Sichtfläche");
        assert!(!on_visible_face(m, &p, &wall), "Wand nicht");

        // gebohrt, danach Sichtfläche auf dem gebohrten Netz festgelegt
        m.visible_faces.clear();
        m.set_holes(vec![floor.clone(), wall.clone()], &platform).unwrap();
        assert!(!on_visible_face(m, &probes(m), &floor));
        let wall_world = to_world(&m.mesh, std::slice::from_ref(&wall)).remove(0);
        let at = Vector3::from(wall_world.at_mm);
        m.visible_faces = vec![region(m, |n, c| n.z.abs() < 0.1 && (c - at).norm() < 8.0)];
        let p = probes(m);
        assert!(on_visible_face(m, &p, &wall), "Sichtfläche um das gebohrte Wandloch");
        assert!(!on_visible_face(m, &p, &floor));
    }

    /// L3 Setzen + Verschieben: Klicks sammeln sich in einer Vorschau (neue IDs); ein Vorschau-Loch
    /// folgt beim Ziehen der Oberfläche (gleiche ID, neuer Ort und neue Richtung, Ø bleibt) – nur,
    /// wo die Engine ein Loch zulässt: am Rand und auf Sichtflächen bleibt es stehen. Ein
    /// gebohrtes Loch wird als Kopie gleicher ID in die Vorschau gelegt, die es beim „Bohren“
    /// ersetzt – ein Verlaufsschritt „Loch geändert“, ⌘Z stellt es her.
    #[test]
    fn drag_along_surface() {
        let (mut project, id) = cup();
        let mut history = History::default();
        let m = model(&mut project, id);
        let p = probes(m);
        let (o, d) = floor_ray(m);
        let floor = surface_hit(m, o, d).unwrap();
        let first = fits(m, &p, &floor, 3.0, next_free_id(m));
        preview_add(m, first.clone(), false);
        let (o2, d2) = wall_ray(m);
        let wall = surface_hit(m, o2, d2).unwrap();
        let second = fits(m, &p, &wall, 3.0, next_free_id(m));
        assert_ne!(first.id, second.id);
        preview_add(m, second.clone(), false);
        let pv = m.holes.preview.as_ref().unwrap();
        assert_eq!((pv.holes.len(), pv.selected.clone()), (2, vec![true, true]));
        assert!(pv.pending(), "Vorher/Nachher neu zu rechnen");

        // Vorschau-Loch 1 an die Wand ziehen
        let sel = HoleSel { model: id, id: first.id, preview: true };
        let (o3, _) = wall_ray(m);
        let wall2 = surface_hit(m, o3 + Vector3::new(0.0, 4.0, 3.0), d2).unwrap();
        let sel = move_selected(m, &p, sel, &wall2).unwrap();
        let moved = sel.hole(m).unwrap().clone();
        assert_eq!(moved.id, first.id);
        let w = to_world(&m.mesh, std::slice::from_ref(&moved)).remove(0);
        assert!((Vector3::from(w.at_mm) - wall2.world).norm() < 0.05);
        assert!((Vector3::from(w.dir) + wall2.normal).norm() < 1e-3, "folgt der Fläche: {:?}", w.dir);
        assert!(wall2.normal.y.abs() > 0.2, "schräge Stelle der runden Wand");
        assert!((w.diameter_mm - 3.0).abs() < 1e-3);
        assert_eq!(m.holes.preview.as_ref().unwrap().holes.len(), 2, "verschoben, nicht dazu");
        // am Rand entlang: bleibt an der letzten gültigen Stelle
        for k in 0..6 {
            let rim = surface_hit(m, rim_ray(m, 0.2 * k as f32).0, -Vector3::z()).unwrap();
            assert!(move_selected(m, &p, sel, &rim).is_err(), "Rand {k}");
            assert_eq!(sel.hole(m).unwrap(), &moved);
        }
        // nicht auf Sichtflächen (Außenwand um den Treffer)
        m.visible_faces = vec![region(m, |n, c| n.z.abs() < 0.1 && (c - wall.world).norm() < 6.0)];
        let pv = probes(m);
        assert!(move_selected(m, &pv, sel, &wall).is_err());
        assert_eq!(sel.hole(m).unwrap(), &moved);
        m.visible_faces.clear();

        // bohren, dann das gebohrte Loch verschieben: Kopie ersetzt es
        let (list, _, _) = preview_list(m).unwrap();
        super::super::drill_holes(&mut project, &mut history, id, list, false, Vec::new(), false).unwrap();
        let m = model(&mut project, id);
        let drilled = m.holes.list().to_vec();
        let faces = m.mesh.face_count();
        let sel = HoleSel { model: id, id: second.id, preview: false };
        let sel = move_selected(m, &p, sel, &floor).unwrap();
        assert!(sel.preview && m.holes.preview.as_ref().unwrap().replaces == vec![second.id]);
        assert_eq!(m.holes.list(), &drilled[..], "gebohrt bleibt bis „Bohren“");
        let (list, _, _) = preview_list(m).unwrap();
        assert_eq!(list.len(), 2, "ersetzt, nicht zusätzlich");
        let done = super::super::drill_holes(&mut project, &mut history, id, list, false, Vec::new(), false).unwrap();
        assert_eq!(done.note, tr!("Changed Hole"), "Chat wie der Verlauf (D)");
        let m = model(&mut project, id);
        let w = to_world(&m.mesh, &[m.holes.list().iter().find(|h| h.id == second.id).unwrap().clone()]).remove(0);
        assert!((Vector3::from(w.at_mm) - floor.world).norm() < 0.05);
        assert!(matches!(history.history.back(), Some(Action::ModelState { change: StateChange::Holes { kind: HoleChange::Changed, one: true, .. }, .. })));
        assert!(history.undo_in(&mut project));
        let m = model(&mut project, id);
        assert_eq!((m.holes.list(), m.mesh.face_count()), (&drilled[..], faces));
    }

    /// L3: Gesetzte Löcher gehen durch „Vorschau → Bohren“: Vorher/Nachher rechnet im
    /// Hintergrund (die Auswahl bleibt), danach ist „Bohren“ frei und EIN Verlaufsschritt.
    #[test]
    fn placed_hole_preview_then_drill() {
        let (mut project, id) = cup();
        let mut history = History::default();
        let m = model(&mut project, id);
        let (o, d) = floor_ray(m);
        let p = probes(m);
        let h = fits(m, &p, &surface_hit(m, o, d).unwrap(), 3.0, next_free_id(m));
        preview_add(m, h.clone(), false);
        let task = crate::task::HolePreviewTask::reselect(m).expect("Vorher/Nachher neu");
        let mut state = crate::core::state::UiState::default();
        crate::task::run_tasks(&mut project, &mut history, &mut state, vec![Box::new(task)]);
        let m = model(&mut project, id);
        let p = m.holes.preview.as_ref().unwrap();
        assert!(!p.pending() && p.holes == vec![h.clone()], "gerechnet, Loch unverändert");
        assert_eq!(history.history.len(), 0);
        crate::core::project::holes::apply_preview(&mut project, &mut history, id, false).unwrap();
        let m = model(&mut project, id);
        assert_eq!((m.holes.list(), history.history.len()), (&[h][..], 1));
        assert!(matches!(history.history.back(), Some(Action::ModelState { change: StateChange::Holes { kind: HoleChange::Drilled, one: true, .. }, .. })));
    }

    /// L3 Ø am ausgewählten Loch: Vorschau-Loch direkt (nur dieses), gebohrtes als Kopie mit
    /// neuem Ø in der Vorschau (Ort bleibt), gleicher Ø ändert nichts.
    #[test]
    fn diameter_on_selection() {
        let (mut project, id) = cup();
        let platform = project.slice_config.platform_size;
        let m = model(&mut project, id);
        m.set_scale(&platform, Vector3::repeat(2.0));
        m.bvh = Some(Arc::new(Bvh::build(m.mesh.inner(), common::progress::Progress::new())));
        let p = probes(m);
        let (o, d) = floor_ray(m);
        let floor = surface_hit(m, o, d).unwrap();
        let a = fits(m, &p, &floor, 3.0, 1);
        assert!((world_diameter(m, &a) - 3.0).abs() < 1e-3, "Ø in Weltlage bei Skalierung 2");
        let (o2, d2) = wall_ray(m);
        let b = fits(m, &p, &surface_hit(m, o2, d2).unwrap(), 3.0, 2);
        preview_add(m, a.clone(), false);
        preview_add(m, b.clone(), false);
        let sel = HoleSel { model: id, id: 1, preview: true };
        assert!(resize_selected(m, sel, 3.0).is_none(), "gleicher Ø");
        assert_eq!(resize_selected(m, sel, 6.0), Some(sel));
        let p = m.holes.preview.as_ref().unwrap();
        assert!((world_diameter(m, &p.holes[0]) - 6.0).abs() < 1e-3);
        assert_eq!(p.holes[0].at_mm, a.at_mm);
        assert!((world_diameter(m, &p.holes[1]) - 3.0).abs() < 1e-3, "nur das ausgewählte");
        assert!((resize_selected(m, sel, 20.0).is_some() && (world_diameter(m, sel.hole(m).unwrap()) - 8.0).abs() < 1e-3), "begrenzt");

        // gebohrt: Kopie in der Vorschau
        m.holes.preview = None;
        m.set_holes(vec![a.clone()], &platform).unwrap();
        let drilled = HoleSel { model: id, id: 1, preview: false };
        let copy = resize_selected(m, drilled, 2.0).unwrap();
        assert!(copy.preview);
        let p = m.holes.preview.as_ref().unwrap();
        assert_eq!((p.holes.len(), p.replaces.clone()), (1, vec![1]));
        assert!((world_diameter(m, &p.holes[0]) - 2.0).abs() < 1e-3 && p.holes[0].at_mm == a.at_mm);
        assert!((world_diameter(m, &m.holes.list()[0]) - 3.0).abs() < 1e-3, "gebohrt unverändert bis „Bohren“");
    }

    /// B: ⌘Z auf „Modell gelöscht“ nennt das wiederhergestellte Modell (die App wählt es aus).
    #[test]
    fn undo_model_delete_names_model() {
        let (mut project, id) = cup();
        let mut history = History::default();
        let index = project.models.iter().position(|m| m.id == id).unwrap();
        let removed = Box::new(project.models.remove(index));
        history.track(Action::ModelRemoved { index, model: removed });
        assert_eq!(crate::core::history::restored_by_undo(history.history.back()), Some(id));
        assert!(history.undo_in(&mut project));
        assert!(project.models.iter().any(|m| m.id == id));
        assert_eq!(crate::core::history::restored_by_undo(history.history.back()), None);
    }

    /// B: Nach dem Löschen ist das nächste Loch gewählt, beim letzten das vorige, sonst keines.
    #[test]
    fn neighbor_after_delete() {
        assert_eq!(neighbor(&[1, 2, 3], 1), Some(2));
        assert_eq!(neighbor(&[1, 2, 3], 2), Some(3));
        assert_eq!(neighbor(&[1, 2, 3], 3), Some(2));
        assert_eq!(neighbor(&[5], 5), None);
        assert_eq!(neighbor(&[1, 2], 9), None);
        assert_eq!(neighbor(&[], 1), None);
    }

    /// L3 Löschen: Vorschau-Loch aus der Vorschau (die leere schließt sich); gebohrtes Loch als
    /// EIN Verlaufsschritt „Loch entfernt“, ⌘Z bringt genau dieses zurück, ⇧⌘Z nimmt es wieder.
    #[test]
    fn delete_and_undo() {
        let (mut project, id) = cup();
        let mut history = History::default();
        let m = model(&mut project, id);
        let p = probes(m);
        let (o, d) = floor_ray(m);
        let a = fits(m, &p, &surface_hit(m, o, d).unwrap(), 3.0, 1);
        let (o2, d2) = wall_ray(m);
        let b = fits(m, &p, &surface_hit(m, o2, d2).unwrap(), 3.0, 2);
        preview_add(m, a.clone(), false);
        preview_add(m, b.clone(), false);
        assert!(preview_remove(m, 1));
        assert!(!preview_remove(m, 1), "schon weg");
        assert_eq!(m.holes.preview.as_ref().unwrap().holes, vec![b.clone()]);
        assert!(preview_remove(m, 2));
        assert!(m.holes.preview.is_none(), "leere Vorschau schließt sich");
        assert_eq!(history.history.len(), 0, "Vorschau ist kein Verlaufsschritt");

        super::super::drill_holes(&mut project, &mut history, id, vec![a.clone(), b.clone()], false, Vec::new(), false).unwrap();
        let m = model(&mut project, id);
        let (faces2, list2) = (m.mesh.face_count(), m.holes.list().to_vec());
        m.holes.preview = Some(HolePreview::new(vec![a.clone()], Vec::new(), false));
        assert!(remove_hole(&mut project, &mut history, id, 1).is_err(), "nicht mit offener Vorschau");
        model(&mut project, id).holes.preview = None;
        assert!(remove_hole(&mut project, &mut history, id, 9).is_err(), "gibt es nicht");
        let done = remove_hole(&mut project, &mut history, id, 1).unwrap();
        assert_eq!(done.reply["holes"], 1);
        assert_eq!(done.note, tr!("Removed Hole"), "Chat wie der Verlauf (D)");
        assert_eq!(history.history.len(), 2);
        assert!(matches!(history.history.back(), Some(Action::ModelState { change: StateChange::Holes { kind: HoleChange::Removed, one: true, .. }, .. })));
        assert_eq!(history.history.back().unwrap().description().name, tr!("Removed Hole"));
        let m = model(&mut project, id);
        assert_eq!(m.holes.list(), &[b.clone()]);
        assert!(m.mesh.face_count() < faces2);

        assert!(history.undo_in(&mut project));
        let m = model(&mut project, id);
        assert_eq!((m.holes.list(), m.mesh.face_count()), (&list2[..], faces2));
        assert!(history.redo_in(&mut project));
        assert_eq!(model(&mut project, id).holes.list(), &[b]);
    }
}
