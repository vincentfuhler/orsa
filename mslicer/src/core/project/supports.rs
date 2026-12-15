//! ORSA: Stützen eines Modells = `supportgen::SupportSet` der Engine (Konzept Stützen v2, A2).
//!
//! Eine Geometrie für alles: Anzeige, Picking und Slicen nutzen `supportgen::print_meshes` –
//! dieselbe Funktion, mit der die Engine (Claude) verifiziert und slict. Der alte
//! mslicer-Generator (`tools::supports`) wird hier nicht mehr benutzt.
//!
//! Rahmen: Die Engine rechnet im Analyse-Rahmen (Modell in Drucklage, XY-Mitte der Hülle = 0,
//! tiefster Punkt z = 0). ORSA übergibt das Netz in Weltlage (wie `export_model` an Claude) mit
//! Drehung [0, 0, 0]; [`Frame`] merkt sich Drehung und Skalierung des Modells dabei und den
//! Ursprung des Analyse-Rahmens relativ zur Modellposition. XY-/Z-Verschieben und Drehen um Z
//! nehmen die Stützen mit; nach anderer Drehung oder Skalierung passen sie nicht mehr und werden
//! ausgeblendet (nicht gelöscht: ⌘Z der Drehung bringt sie zurück).

use std::time::Instant;

use analyze::Cosmetic;
use common::color::SRgb;
use nalgebra::{Matrix4, Rotation3, Vector3};
use serde::{Deserialize, Serialize};
use slicer::geometry::mesh::Mesh;
use supportgen::{FaceRanges, RiskMap, RiskThresholds, SupportReport, SupportSet};
use tracing::info;
use wgpu::Device;

use crate::{
    core::{project::risk_overlay::RiskOverlay, state::PreviewModel},
    render::util::MeshBuffers,
};

/// Stützen-ID (= `supportgen::Support::id`, stabil über Bearbeiten und Neu-Generieren).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SupportId(pub u32);

impl SupportId {
    pub fn raw(&self) -> u32 {
        self.0
    }
}

/// Maße einer Stütze für die Anzeige (Info unter dem Mauszeiger).
pub struct SupportInfo {
    pub radius: f32,
    pub tip_radius: f32,
    /// Weltlage: Kontakt, Ende der Spitze, Landung
    pub points: [Vector3<f32>; 3],
}

/// Bezug des Analyse-Rahmens der Engine zum Modell.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// Drehung des Modells (Euler, Bogenmaß) beim Erzeugen
    pub rotation: [f32; 3],
    /// Skalierung des Modells beim Erzeugen
    pub scale: [f32; 3],
    /// Ursprung des Analyse-Rahmens relativ zur Modellposition (ohne Drehung um Z seither)
    pub anchor: [f32; 3],
}

/// Netz für die Engine: Weltlage wie `export_model` (je Dreieck drei Punkte, dann verschweißt –
/// genau wie Claude es aus der STL liest), Sichtflächen und Rahmen.
pub struct EngineInput {
    pub mesh: meshkit::Mesh,
    pub cosmetic: Cosmetic,
    pub frame: Frame,
    /// Je Dreieck von `mesh` sein Dreieck im ORSA-Netz (Verschweißen entfernt entartete)
    pub face_origin: Vec<u32>,
}

impl EngineInput {
    /// `placement`: Drehung und Skalierung, in der gerechnet wird (Standard: aktuelle Lage des
    /// Modells). Bestehende Stützen verlangen die Lage ihres Rahmens.
    pub fn new(mesh: &Mesh, visible_faces: &[Vec<u32>], placement: Option<&Frame>) -> Self {
        let position = mesh.position();
        let (rotation, scale, transform) = match placement {
            None => (mesh.rotation(), mesh.scale(), *mesh.transformation_matrix()),
            Some(f) => {
                let (r, s) = (Vector3::from(f.rotation), Vector3::from(f.scale));
                let m = Matrix4::new_translation(&position)
                    * Matrix4::new_nonuniform_scaling(&s)
                    * Matrix4::from_euler_angles(r.x, r.y, r.z);
                (r, s, m)
            }
        };
        // wie `live_query::write_stl`: Spiegelung kehrt den Umlaufsinn um
        let flip = transform.fixed_view::<3, 3>(0, 0).determinant() < 0.0;
        let tf = |v: &Vector3<f32>| (transform * v.push(1.0)).xyz();
        let mut out = meshkit::Mesh::default();
        for (i, f) in mesh.faces().iter().enumerate() {
            let v = mesh.vertices();
            let (a, mut b, mut c) = (tf(&v[f[0] as usize]), tf(&v[f[1] as usize]), tf(&v[f[2] as usize]));
            if flip {
                std::mem::swap(&mut b, &mut c);
            }
            let base = (i * 3) as u32;
            out.vertices.extend([a, b, c]);
            out.faces.push([base, base + 1, base + 2]);
        }
        let face_map = out.weld_map();
        let mut face_origin = vec![0; out.faces.len()];
        for (i, f) in face_map.iter().enumerate() {
            if let Some(f) = f {
                face_origin[*f as usize] = i as u32;
            }
        }
        let faces = visible_faces
            .iter()
            .flatten()
            .filter_map(|&f| face_map.get(f as usize).copied().flatten())
            .collect();
        let (_, offset) = out.oriented([0.0; 3]);
        let anchor = -offset - position;
        Self {
            mesh: out,
            cosmetic: Cosmetic { cones: Vec::new(), faces },
            frame: Frame { rotation: rotation.into(), scale: scale.into(), anchor: anchor.into() },
            face_origin,
        }
    }

    /// Dreiecke der Zonen (`RiskZone::faces`, Indizes in `mesh`) → Dreiecke des ORSA-Netzes
    /// (für das Overlay; die Karte bleibt sonst die der Engine).
    pub fn model_faces(&self, map: &mut RiskMap) {
        for z in &mut map.zones {
            for f in &mut z.faces {
                *f = self.face_origin.get(*f as usize).copied().unwrap_or(*f);
            }
        }
    }
}

impl Frame {
    /// Drehung um Z seit dem Erzeugen, falls die Stützen zur Lage `rotation`/`scale` passen.
    pub fn turn(&self, rotation: Vector3<f32>, scale: Vector3<f32>) -> Option<f32> {
        let s0 = Vector3::from(self.scale);
        if (scale - s0).abs().max() > 1e-5 * s0.abs().max().max(1.0) {
            return None;
        }
        let r0 = Rotation3::from_euler_angles(self.rotation[0], self.rotation[1], self.rotation[2]);
        let r1 = Rotation3::from_euler_angles(rotation.x, rotation.y, rotation.z);
        let d = r1 * r0.inverse();
        if (d * Vector3::z() - Vector3::z()).norm() > 1e-4 {
            return None;
        }
        let dz = d[(1, 0)].atan2(d[(0, 0)]);
        // Drehung um Z vertauscht X und Y: nur bei gleicher Skalierung in X und Y
        if dz.abs() > 1e-6 && (scale.x - scale.y).abs() > 1e-5 * scale.x.abs().max(1.0) {
            return None;
        }
        Some(dz)
    }

    /// Lage des Druck-Rahmens (`print_meshes`) in der Welt: Position und Drehung um Z.
    pub fn placement(&self, set: &SupportSet, position: Vector3<f32>, dz: f32) -> (Vector3<f32>, f32) {
        let rz = Rotation3::from_euler_angles(0.0, 0.0, dz);
        let origin = Vector3::from(self.anchor) - Vector3::z() * set.model_z_offset();
        (position + rz * origin, dz)
    }

    /// Punkt der Welt → Analyse-Rahmen (für Werkzeuge wie „Stütze setzen“).
    pub fn to_analysis(&self, world: Vector3<f32>, position: Vector3<f32>, dz: f32) -> Vector3<f32> {
        let rz = Rotation3::from_euler_angles(0.0, 0.0, -dz);
        rz * (world - position) - Vector3::from(self.anchor)
    }

    /// Punkt des Druck-Rahmens → Welt.
    pub fn to_world(&self, set: &SupportSet, p: Vector3<f32>, position: Vector3<f32>, dz: f32) -> Vector3<f32> {
        let (origin, dz) = self.placement(set, position, dz);
        origin + Rotation3::from_euler_angles(0.0, 0.0, dz) * p
    }
}

/// ORSA: Herkunft des aktuellen Stützen-Satzes. Bestimmt, ob ORSA zum Neu-Generieren einlädt:
/// Stützen, die der Assistent angepasst hat, sollen nicht stillschweigend überschrieben werden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Menüband „Stützen generieren“ (bzw. selbst gesetzt; ältere Projektdateien)
    #[default]
    Ribbon,
    /// vom Assistenten übernommen (Live-Kanal)
    Assistant,
}

/// Stützen eines Modells.
#[derive(Default)]
pub struct Supports {
    set: Option<SupportSet>,
    frame: Option<Frame>,
    /// Herkunft des Satzes; manuelles Setzen/Löschen ändert sie nicht
    origin: Origin,
    /// Drehung um Z seit dem Erzeugen; `None`: passt nicht zur Lage des Modells (ausgeblendet)
    turn: Option<f32>,
    /// Lage des Modells (Position, Drehung, Skalierung), zu der `turn` berechnet wurde
    placement: Option<(Vector3<f32>, Vector3<f32>, Vector3<f32>)>,
    /// Kurzbericht der letzten Erzeugung/Änderung (nicht gespeichert)
    pub report: Option<SupportSummary>,
    /// Fehler der letzten Änderung (z. B. Stütze an dieser Stelle nicht möglich)
    pub error: Option<String>,
    /// Stand des Satzes: steigt bei jeder Änderung (Risikokarte gehört zu genau einem Stand)
    epoch: u64,
    /// Risikokarte zum Stand `epoch` (nicht gespeichert; nach dem Laden neu berechnet)
    risks: Option<RiskMap>,
    /// Stand, für den gerade im Hintergrund gerechnet wird
    risks_pending: Option<u64>,
    /// Stand, für den die Berechnung fehlschlug (kein neuer Versuch)
    risks_failed: Option<u64>,

    mesh: Option<(Mesh, FaceRanges)>,
    buffers: Option<MeshBuffers>,
    /// Risiko-Overlay zur aktuellen Karte und zum Stützen-Netz (nur bei Änderung neu gebaut)
    overlay: Option<RiskOverlay>,
}

/// Zone der Risikokarte in Weltlage (siehe [`Supports::zone_world`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoneWorld {
    /// Ort der Zone (`at_mm`) und Radius um ihn (`radius_mm`)
    pub anchor: Vector3<f32>,
    pub anchor_radius: f32,
    /// Kugel um die ganze Zone (Hülle)
    pub center: Vector3<f32>,
    pub radius: f32,
    /// Blickrichtung (`view_dir`, Einheitsvektor von der Zone zur Kamera); `None` in älteren
    /// Karten – dann bleibt die Blickrichtung der Kamera
    pub view: Option<Vector3<f32>>,
}

/// Was die Halt-Karte nach Generieren/Ändern zeigt.
#[derive(Clone, Debug, PartialEq)]
pub struct SupportSummary {
    pub islands: usize,
    pub on_cosmetic: usize,
}

/// ORSA: gespeicherter Stand der Stützen für den Verlauf (⌘Z): Satz samt Rahmen, Kurzbericht
/// und Fehler. Die Risikokarte gehört nicht dazu – nach dem Wiederherstellen wird sie neu
/// berechnet ([`crate::task::stale_risk_checks`]).
#[derive(Clone, Default)]
pub struct SupportsSnapshot {
    stored: Option<(Frame, SupportSet)>,
    origin: Origin,
    report: Option<SupportSummary>,
    error: Option<String>,
}

impl SupportsSnapshot {
    /// Anzahl Stützen des gespeicherten Satzes (auch wenn er gerade nicht zur Lage passt).
    pub fn count(&self) -> usize {
        self.stored.as_ref().map_or(0, |(_, s)| s.supports.len())
    }

    /// Gleicher Satz (ohne Bericht, Fehler und Herkunft).
    pub fn same_set(&self, other: &Self) -> bool {
        match (&self.stored, &other.stored) {
            (None, None) => true,
            (Some((fa, a)), Some((fb, b))) => {
                fa == fb
                    && a.rotation_deg == b.rotation_deg
                    && a.supports == b.supports
                    && a.braces == b.braces
                    && a.raft == b.raft
                    && a.next_id == b.next_id
            }
            _ => false,
        }
    }
}

/// Gleicher Inhalt (der Änderungszähler `rev` zählt nicht: ein erneut übernommener, gleicher
/// Satz ist keine Änderung).
impl PartialEq for SupportsSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.same_set(other) && self.origin == other.origin && self.report == other.report && self.error == other.error
    }
}

impl From<&supportgen::SupportReport> for SupportSummary {
    fn from(r: &supportgen::SupportReport) -> Self {
        Self { islands: r.unsupported_islands.len(), on_cosmetic: r.contacts_on_cosmetic }
    }
}

impl Supports {
    /// Anzahl Stützen, die zur aktuellen Lage passen (Karten, Zustand des Reiters).
    pub fn count(&self) -> usize {
        self.active().map_or(0, |s| s.supports.len())
    }

    /// Stützen, die zur aktuellen Lage des Modells passen.
    pub fn active(&self) -> Option<&SupportSet> {
        self.set.as_ref().filter(|_| self.turn.is_some())
    }

    /// Rahmen samt Drehung um Z, falls die Stützen passen.
    pub fn active_frame(&self) -> Option<(Frame, f32)> {
        self.frame.zip(self.turn).filter(|_| self.set.is_some())
    }

    /// Herkunft des Satzes festlegen (der Satz bleibt).
    pub fn set_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }

    /// Herkunft des Satzes (Menüband oder Assistent).
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// Stammen die vorhandenen, zur Lage passenden Stützen vom Assistenten?
    pub fn from_assistant(&self) -> bool {
        self.origin == Origin::Assistant && self.active().is_some()
    }

    /// Gespeicherter Stand (auch wenn er gerade nicht passt) – für die Projektdatei.
    pub fn stored(&self) -> Option<(&Frame, &SupportSet)> {
        self.frame.as_ref().zip(self.set.as_ref())
    }

    pub fn invalidate_cache(&mut self) {
        self.mesh.take();
        self.buffers.take();
        self.overlay.take();
    }

    /// Stand für den Verlauf.
    pub fn snapshot(&self) -> SupportsSnapshot {
        SupportsSnapshot {
            stored: self.frame.zip(self.set.clone()),
            origin: self.origin,
            report: self.report.clone(),
            error: self.error.clone(),
        }
    }

    /// Stand aus dem Verlauf wiederherstellen (Modell mit Netz `mesh` steht schon in seiner
    /// Lage). Neuer Stand: Risikokarte ungültig, sie wird im Hintergrund neu berechnet.
    pub fn restore(&mut self, snapshot: SupportsSnapshot, mesh: &Mesh) {
        let (frame, set) = snapshot.stored.unzip();
        self.set = set;
        self.frame = frame;
        self.origin = snapshot.origin;
        self.turn = None;
        self.placement = None;
        self.report = snapshot.report;
        self.error = snapshot.error;
        self.changed();
        self.invalidate_cache();
        self.set_transform(mesh.position(), mesh.scale(), mesh.rotation());
    }

    pub fn clear(&mut self) {
        self.set = None;
        self.frame = None;
        self.origin = Origin::Ribbon;
        self.turn = None;
        self.report = None;
        self.error = None;
        self.changed();
        self.invalidate_cache();
    }

    /// Neuer Stand für das Modell mit Netz `mesh` (Lage wird sofort geprüft), Herkunft `origin`.
    pub fn replace(&mut self, set: SupportSet, frame: Frame, origin: Origin, mesh: &Mesh) {
        self.set = Some(set);
        self.frame = Some(frame);
        self.origin = origin;
        self.placement = None;
        self.changed();
        self.invalidate_cache();
        self.set_transform(mesh.position(), mesh.scale(), mesh.rotation());
    }

    /// ORSA: Netz des Modells geändert (Löcher): Bericht und Risikokarte gelten nicht mehr,
    /// der Satz bleibt.
    pub fn mesh_changed(&mut self) {
        self.report = None;
        self.changed();
        self.invalidate_cache();
    }

    /// Satz geändert: Risikokarte gilt nicht mehr.
    fn changed(&mut self) {
        self.epoch += 1;
        self.overlay = None;
        self.risks = None;
        self.risks_pending = None;
        self.risks_failed = None;
    }

    /// Risikokarte der Stützen, die zur aktuellen Lage passen (`None`: noch nicht berechnet).
    pub fn risks(&self) -> Option<&RiskMap> {
        self.risks.as_ref().filter(|_| self.active().is_some())
    }

    /// Wird die Risikokarte gerade berechnet?
    pub fn risks_pending(&self) -> bool {
        self.risks_pending == Some(self.epoch) && self.active().is_some()
    }

    /// Stand für eine neue Berechnung der Risikokarte, falls nötig (passende Stützen, keine
    /// Karte, keine laufende Berechnung); merkt ihn als laufend vor.
    pub fn start_risks(&mut self) -> Option<u64> {
        let busy = [self.risks_pending, self.risks_failed].contains(&Some(self.epoch));
        if self.active().is_none() || self.risks.is_some() || busy {
            return None;
        }
        self.risks_pending = Some(self.epoch);
        Some(self.epoch)
    }

    /// Ergebnis der Berechnung für Stand `epoch` (verworfen, wenn sich der Satz seither
    /// geändert hat; `None`: fehlgeschlagen, nicht erneut versuchen).
    pub fn finish_risks(&mut self, epoch: u64, risks: Option<RiskMap>) {
        if epoch != self.epoch {
            return;
        }
        self.risks_pending = None;
        self.overlay = None;
        match risks {
            Some(r) => self.risks = Some(r),
            None => self.risks_failed = Some(epoch),
        }
    }

    /// Risiko-Overlay (gelbe und rote Bereiche an Modell und Stützen) zur aktuellen Karte;
    /// gebaut beim ersten Abruf nach einer neuen Karte bzw. einem neuen Stützen-Netz.
    pub fn overlay(&mut self) -> Option<&RiskOverlay> {
        self.risks()?;
        if self.overlay.is_none() {
            self.mesh();
            let ranges = self.mesh.as_ref().map(|(_, r)| r);
            self.overlay = Some(RiskOverlay::build(self.risks.as_ref()?, ranges));
        }
        self.overlay.as_ref()
    }

    /// Zone `id` der aktuellen Karte in Weltlage: Anker (`at_mm`) und eine Kugel (Mitte,
    /// Radius), die die ganze Zone umschließt – Ziel der Kamera bei „Zeigen“.
    pub fn zone_world(&self, id: u32) -> Option<ZoneWorld> {
        let set = self.active()?;
        let zone = self.risks()?.zones.iter().find(|z| z.id == id)?;
        let (frame, dz, (position, ..)) = (self.frame?, self.turn?, self.placement?);
        let off = Vector3::z() * set.model_z_offset();
        let world = |p: Vector3<f32>| frame.to_world(set, p + off, position, dz);
        let at = Vector3::from(zone.at_mm);
        let (center, radius) = match zone.box_mm {
            Some([lo, hi]) => {
                let (lo, hi) = (Vector3::from(lo), Vector3::from(hi));
                ((lo + hi) * 0.5, ((hi - lo).norm() * 0.5).max(supportgen::risk::MIN_RADIUS_MM))
            }
            None => (at, zone.radius_mm.max(supportgen::risk::MIN_RADIUS_MM)),
        };
        // Analyse-Rahmen → Welt: nur die Drehung um Z seit dem Erzeugen
        let view = zone
            .view_dir
            .map(|v| Rotation3::from_euler_angles(0.0, 0.0, dz) * Vector3::from(v))
            .filter(|v| v.norm() > 1e-6 && v.iter().all(|x| x.is_finite()))
            .map(|v| v.normalize());
        Some(ZoneWorld { anchor: world(at), anchor_radius: zone.radius_mm.max(supportgen::risk::MIN_RADIUS_MM), center: world(center), radius, view })
    }

    /// Dreiecke der Querstreben im Stützen-Netz (`print_meshes` legt sie lückenlos hinter die
    /// Stützen) – zum Ausblenden in der Anzeige; Slicen und Export behalten sie.
    pub fn brace_faces(&self) -> Option<std::ops::Range<u32>> {
        let (_, ranges) = self.mesh.as_ref()?;
        let start = ranges.braces.first()?.start;
        let end = ranges.braces.last()?.end;
        (end > start).then_some(start..end)
    }

    /// In der Anzeige ausgeblendete Dreiecke des Stützen-Netzes: die Querstreben, wenn
    /// `show_braces` aus ist. Das Netz selbst ([`Self::mesh`], auch fürs Slicen) bleibt gleich.
    pub fn hidden_faces(&mut self, show_braces: bool) -> Option<std::ops::Range<u32>> {
        if show_braces {
            return None;
        }
        self.mesh();
        self.brace_faces()
    }

    /// Hat der Satz (passend zur Lage) Querstreben?
    pub fn has_braces(&self) -> bool {
        self.active().is_some_and(|s| !s.braces.is_empty())
    }

    pub fn get(&self, id: SupportId) -> Option<SupportInfo> {
        let set = self.active()?;
        let s = set.get(id.0)?;
        let (frame, dz, (position, ..)) = (self.frame?, self.turn?, self.placement?);
        let off = Vector3::z() * set.model_z_offset();
        let world = |p: [f32; 3]| frame.to_world(set, Vector3::from(p) + off, position, dz);
        let contact = Vector3::from(s.contact);
        let tip = contact - Vector3::z() * set.params.tip_length_mm;
        Some(SupportInfo {
            radius: s.shaft_diameter_mm * 0.5,
            tip_radius: s.tip_diameter_mm * 0.5,
            points: [world(s.contact), world(tip.into()), world(s.landing)],
        })
    }

    /// Entfernt eine Stütze (wie `EditOp::Remove`, ohne Neu-Verifikation).
    pub fn remove(&mut self, id: SupportId) {
        if let Some(set) = self.set.as_mut().filter(|_| self.turn.is_some())
            && set.remove(id.0).is_some()
        {
            set.rev += 1;
            self.report = None;
            self.changed();
            self.invalidate_cache();
        }
    }

    /// Druck-Netz (`print_meshes`) mit Weltlage als Transformation; Dreiecksbereiche je Stütze.
    pub fn mesh(&mut self) -> &Option<(Mesh, FaceRanges)> {
        if self.mesh.is_some() {
            return &self.mesh;
        }
        let (Some(set), Some(frame), Some(dz), Some((position, ..))) = (&self.set, &self.frame, self.turn, self.placement)
        else {
            return &self.mesh;
        };
        if set.supports.is_empty() {
            return &self.mesh;
        }
        let start = Instant::now();
        let (raw, ranges) = supportgen::print_meshes(set);
        let mut mesh = Mesh::new(raw.vertices, raw.faces);
        let (origin, dz) = frame.placement(set, position, dz);
        mesh.set_position_unchecked(origin);
        mesh.set_rotation_unchecked(Vector3::new(0.0, 0.0, dz));
        mesh.update_transformation_matrix();
        info!("Built support mesh ({} faces) in {:?}", mesh.face_count(), start.elapsed());
        self.mesh = Some((mesh, ranges));
        &self.mesh
    }

    pub fn support_for_face(&mut self, face: u32) -> Option<SupportId> {
        let (_, ranges) = self.mesh().as_ref()?;
        ranges.support_at(face).map(SupportId)
    }

    pub fn get_buffers(&mut self, device: &Device) -> &Option<MeshBuffers> {
        if self.buffers.is_none()
            && let Some((mesh, _)) = self.mesh()
        {
            self.buffers = Some(MeshBuffers::get_for(device, mesh));
        }

        &self.buffers
    }

    pub fn try_get_buffers(&self) -> Option<(&MeshBuffers, u32)> {
        let (mesh, _) = self.mesh.as_ref()?;
        self.buffers.as_ref().map(|x| (x, mesh.face_count() as u32 * 3))
    }

    /// Lage des Modells geändert: Stützen folgen (Verschieben, Drehen um Z) oder werden
    /// ausgeblendet (andere Drehung/Skalierung).
    pub fn set_transform(&mut self, position: Vector3<f32>, scale: Vector3<f32>, rotation: Vector3<f32>) {
        if self.placement == Some((position, rotation, scale)) {
            return;
        }
        self.placement = Some((position, rotation, scale));
        let turn = self.frame.and_then(|f| f.turn(rotation, scale));
        let shape_changed = turn.is_some() != self.turn.is_some();
        self.turn = turn;
        if shape_changed {
            self.invalidate_cache();
            return;
        }
        if let (Some((mesh, _)), Some(set), Some(frame), Some(dz)) = (&mut self.mesh, &self.set, &self.frame, turn) {
            let (origin, dz) = frame.placement(set, position, dz);
            mesh.set_position_unchecked(origin);
            mesh.set_rotation_unchecked(Vector3::new(0.0, 0.0, dz));
            mesh.update_transformation_matrix();
        }
    }

    pub fn preview(&mut self, device: &Device, color: SRgb<f32>) -> Option<PreviewModel> {
        if let Some((faces, transform)) = (self.mesh().as_ref())
            .map(|(mesh, _)| (mesh.face_count(), *mesh.transformation_matrix()))
            && let Some(buffers) = self.get_buffers(device)
        {
            return Some(PreviewModel {
                mesh: buffers.clone(),
                faces,
                transform,
                color,
            });
        }

        None
    }
}

/// Risikokarte der Engine für `set` am Modell (`input` im Rahmen des Satzes): Stützen-Risiken
/// plus Saugnäpfe, geschlossene Hohlräume, Harzfallen und Abzugsfläche aus der Analyse –
/// `supportgen::risks_full`, dieselbe Funktion wie die Halt-Karte des Assistenten und
/// `support_risks`. Ohne `report` (übernommene oder geladene Stützen, Entfernen) wird erst
/// verifiziert. Rechenintensiv (Analyse + Prüfung): nur im Hintergrund aufrufen.
pub fn compute_risks(input: &EngineInput, set: &SupportSet, report: Option<&SupportReport>) -> RiskMap {
    let own;
    let report = match report {
        Some(r) => r,
        None => {
            own = supportgen::report(&input.mesh.oriented(set.rotation_deg).0, set, 0);
            &own
        }
    };
    supportgen::risks_full(&input.mesh, set, report, &RiskThresholds::default())
}

/// Projektdatei: ein Eintrag je Modell mit Stützen (Index in `Project::models`).
#[derive(Serialize, Deserialize)]
pub struct StoredSupports {
    pub model: u32,
    pub frame: Frame,
    pub set: SupportSet,
    /// fehlt in älteren Dateien: Menüband
    #[serde(default)]
    pub origin: Origin,
}

/// Abschnitt „Stützen“ der Projektdatei (JSON, versioniert über `SupportSet::version`).
pub fn encode(models: &[crate::core::project::model::Model]) -> Option<Vec<u8>> {
    let entries: Vec<StoredSupports> = (models.iter().enumerate())
        .filter_map(|(i, m)| {
            let (frame, set) = m.supports.stored()?;
            Some(StoredSupports { model: i as u32, frame: *frame, set: set.clone(), origin: m.supports.origin() })
        })
        .collect();
    (!entries.is_empty()).then(|| serde_json::to_vec(&serde_json::json!({ "version": 1, "models": entries })).unwrap_or_default())
}

/// Liest den Abschnitt; Unlesbares (z. B. aus einer neueren Version) wird übergangen.
pub fn decode(bytes: &[u8]) -> Vec<StoredSupports> {
    #[derive(Deserialize)]
    struct Section {
        #[serde(default)]
        models: Vec<serde_json::Value>,
    }
    let Ok(section) = serde_json::from_slice::<Section>(bytes) else {
        return Vec::new();
    };
    (section.models.into_iter())
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_follows_z_rotation_only() {
        let f = Frame { rotation: [0.3, 0.2, 0.1], scale: [1.0; 3], anchor: [0.0; 3] };
        let dz = f.turn(Vector3::new(0.3, 0.2, 0.6), Vector3::repeat(1.0)).unwrap();
        assert!((dz - 0.5).abs() < 1e-5, "{dz}");
        assert!(f.turn(Vector3::new(0.4, 0.2, 0.1), Vector3::repeat(1.0)).is_none());
        assert!(f.turn(Vector3::new(0.3, 0.2, 0.1), Vector3::repeat(2.0)).is_none());
        let world = Vector3::new(3.0, -2.0, 7.0);
        let pos = Vector3::new(10.0, 5.0, 1.0);
        let set = SupportSet::new([0.0; 3], Default::default());
        let a = f.to_analysis(world, pos, 0.5);
        let back = f.to_world(&set, a + Vector3::z() * set.model_z_offset(), pos, 0.5);
        assert!((back - world).norm() < 1e-4);
    }

    /// Projektdatei-Abschnitt älterer Versionen ohne `origin`: Herkunft Menüband.
    #[test]
    fn stored_origin_defaults_to_ribbon() {
        let frame = Frame { rotation: [0.0; 3], scale: [1.0; 3], anchor: [0.0; 3] };
        let set = SupportSet::new([0.0; 3], Default::default());
        let mut entry = serde_json::to_value(StoredSupports { model: 0, frame, set, origin: Origin::Assistant }).unwrap();
        let assistant = serde_json::json!({ "version": 1, "models": [entry.clone()] });
        assert_eq!(decode(&serde_json::to_vec(&assistant).unwrap())[0].origin, Origin::Assistant);
        entry.as_object_mut().unwrap().remove("origin");
        let old = serde_json::json!({ "version": 1, "models": [entry] });
        let back = decode(&serde_json::to_vec(&old).unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].origin, Origin::Ribbon);
    }
}
