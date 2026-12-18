//! ORSA: Risiko-Overlay in der 3D-Ansicht (Konzept Stützen v2, Paket 9).
//!
//! - Färbung: Modell-Pipeline (`render/workspace/model/pass/base.rs`, Bereiche aus
//!   [`crate::core::project::risk_overlay::RiskOverlay`]). Grün nie, Gelb und Rot in eigenen
//!   Tönen mit Punktraster am Modell bzw. flächig an den Stützen; Überhänge dabei gedämpft.
//! - Legende: klein unten links im freien Teil der Ansicht, solange das Overlay etwas färbt.
//! - „Zeigen“ (Halt-Karte): Kamera gleitet zur Zone ([`crate::render::camera::CameraFit`]) und
//!   blickt aus ihrer Richtung (`RiskZone::view_dir`: bei Mulden in die Öffnung, bei Unterseiten
//!   von schräg unten, bei Stützen von der Seite); die Zone füllt etwa ⅓ des freien Bereichs und
//!   pulsiert 2 s, dazu ein Ring um ihren Ort. Sichtprüfung gegen Modelle, Stützen, Streben und
//!   Raft ([`Occluders`]): verdecken sie die Zone, sucht die Kamera im Kegel bis 50° um diese
//!   Richtung eine freiere ([`focus_camera`]); bleibt weniger als [`SEE_THROUGH_BELOW`] frei,
//!   werden die Verdecker im Blickweg so lange stark durchscheinend gezeichnet (die Zone samt
//!   ihren eigenen Stützen bleibt voll).
//! - Schalter „Risiken“: Stützen › Manuell und Ansicht › Darstellung (`state.risks_hidden`).

use std::{ops::Range, sync::Arc, time::Instant};

use egui::{Align2, Area, Color32, Context, Frame, Id, Margin, Order, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use nalgebra::{Matrix4, Vector2, Vector3};
use slicer::geometry::{mesh::Mesh, partitioning::Bvh};
use supportgen::{FaceRanges, Level};

use crate::{
    core::{
        App,
        config::render::Projection,
        project::{
            Project,
            model::ModelId,
            supports::{SupportId, ZoneWorld},
        },
        state::{RiskFocus, SeeThrough, UiState},
    },
    render::{
        camera::{Camera, CameraFit, FAR},
        workspace::model::{RISK_RED, RISK_YELLOW},
    },
};

/// Kleinster Radius, auf den „Zeigen“ einpasst (mm) – sonst fährt die Kamera bei einer einzelnen
/// Stütze zu nah heran und der Zusammenhang geht verloren.
const MIN_FIT_RADIUS: f32 = 6.0;
/// Anteil des freien Bereichs (kürzere Seite), den die gezeigte Zone füllt.
pub const ZONE_SHARE: f32 = 1.0 / 3.0;
/// Sind aus der besten Blickrichtung weniger Stichpunkte der Zone frei zu sehen, werden die
/// Verdecker durchscheinend gezeichnet.
pub const SEE_THROUGH_BELOW: f32 = 0.6;
/// Größte Abweichung von der Blickrichtung der Zone bei der Suche nach einer freieren (Grad),
/// Ringe und Richtungen je Ring im Kegel.
pub const VIEW_CONE_DEG: f32 = 50.0;
const VIEW_RINGS: usize = 4;
const VIEW_AZIMUTHS: usize = 8;
/// Abzug vom Sichtanteil bei voller Abweichung ([`VIEW_CONE_DEG`]): eine andere Richtung muss
/// deutlich freier sein, um die der Zone zu ersetzen.
const DEVIATION_COST: f32 = 0.15;
/// Abstand der Stichpunkte für die Sichtprüfung vor der Fläche (mm).
const PROBE_OFFSET: f32 = 0.3;
/// Höchstzahl Stichpunkte für die Sichtprüfung bzw. Dreiecke für die Größe im Bild.
const MAX_PROBES: usize = 24;
const MAX_EXTENT_FACES: usize = 2000;
/// Höchstzahl Stichpunkte, mit denen die Verdecker fürs Durchscheinen gesucht werden.
const MAX_DENSE_PROBES: usize = 400;
/// Ein Modell wird erst durchscheinend, wenn es mindestens diesen Anteil der Stichpunkte verdeckt
/// (ein Rand, der die Zone streift, bleibt voll).
const MODEL_FADE_MIN: f32 = 0.1;
/// Höchstzahl Treffer je Strahl im Stützen-Netz (Abbruch bei entarteten Netzen).
const MAX_HITS: usize = 256;

pub(crate) fn color32(c: common::color::SRgb<f32>) -> Color32 {
    let f = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(f(c.r), f(c.g), f(c.b))
}

pub(crate) fn level_color(level: Level) -> Color32 {
    color32(if level == Level::Red { RISK_RED } else { RISK_YELLOW })
}

/// Färbt das Overlay etwas – gibt es an einem sichtbaren Modell mit passenden Stützen eine
/// gelbe oder rote Zone? (Grün wird nie gefärbt.)
pub fn colored_levels(project: &Project) -> [bool; 2] {
    let mut out = [false; 2];
    for m in project.models.iter().filter(|m| !m.hidden) {
        for z in m.supports.risks().map(|r| r.zones.as_slice()).unwrap_or_default() {
            match z.level {
                Level::Yellow => out[0] = true,
                Level::Red => out[1] = true,
                Level::Green => {}
            }
        }
    }
    out
}

/// Wie [`colored_levels`]: mindestens eine gelbe oder rote Zone.
pub fn any_colored(app: &App) -> bool {
    colored_levels(&app.project).iter().any(|&x| x)
}

/// Legende zeigen? Nur bei aktivem Overlay mit mindestens einer gelben oder roten Zone.
pub fn legend_visible(state: &UiState, project: &Project) -> bool {
    !state.risks_hidden && colored_levels(project).iter().any(|&x| x)
}

/// „Zeigen“ für Zone `zone` von Modell `model`: Overlay einschalten, Kamera fährt hin, die
/// Zone pulsiert.
pub fn show_zone(state: &mut UiState, model: ModelId, zone: u32) {
    state.risks_hidden = false;
    state.risk_focus = Some(RiskFocus::new(model, zone));
}

/// Zone eines „Zeigen“ in Weltlage.
pub fn focus_target(project: &Project, focus: &RiskFocus) -> Option<ZoneWorld> {
    let model = project.models.iter().find(|m| m.id == focus.model)?;
    model.supports.zone_world(focus.zone)
}

/// Punkte einer gezeigten Zone in Weltlage.
#[derive(Clone, Debug, Default)]
pub struct ZoneSamples {
    /// Ecken ihrer Dreiecke bzw. Kontakt und Landung ihrer Stützen – Größe im Bild
    pub extent: Vec<Vector3<f32>>,
    /// Punkte knapp vor ihren Flächen bzw. an ihren Stützen (in der Luft) – Sichtprüfung
    pub probes: Vec<Vector3<f32>>,
    /// wie `probes`, aber dichter – Suche der Verdecker fürs Durchscheinen
    pub dense: Vec<Vector3<f32>>,
}

/// Punkte der Zone eines „Zeigen“ ([`ZoneSamples`]); leer, wenn es Modell oder Zone nicht gibt.
pub fn zone_samples(project: &Project, focus: &RiskFocus) -> ZoneSamples {
    let mut out = ZoneSamples::default();
    let Some(model) = project.models.iter().find(|m| m.id == focus.model) else { return out };
    let Some(zone) = model.supports.risks().and_then(|r| r.zones.iter().find(|z| z.id == focus.zone)) else { return out };
    let mesh = &model.mesh;
    let faces: Vec<usize> = zone.faces.iter().map(|&f| f as usize).filter(|&f| f < mesh.face_count()).collect();
    let stride = |n: usize, max: usize| n.div_ceil(max).max(1);
    for &f in faces.iter().step_by(stride(faces.len(), MAX_EXTENT_FACES)) {
        out.extent.extend(mesh.face_verts(f));
    }
    let probe = |f: usize| {
        let v = mesh.face_verts(f);
        let n = mesh.transform_normal(&mesh.normal(f)).try_normalize(1e-9).unwrap_or_else(Vector3::zeros);
        (v[0] + v[1] + v[2]) / 3.0 + n * PROBE_OFFSET
    };
    out.probes.extend(faces.iter().step_by(stride(faces.len(), MAX_PROBES)).map(|&f| probe(f)));
    out.dense.extend(faces.iter().step_by(stride(faces.len(), MAX_DENSE_PROBES)).map(|&f| probe(f)));
    let supports: Vec<_> = zone.supports.iter().filter_map(|&id| model.supports.get(SupportId(id))).collect();
    for (i, s) in supports.iter().enumerate() {
        let [contact, tip, landing] = s.points;
        out.extent.extend([contact, landing]);
        if i % stride(supports.len(), MAX_PROBES) == 0 {
            out.probes.push((tip + landing) * 0.5);
        }
        out.dense.extend([0.1, 0.5, 0.9].map(|t| tip + (landing - tip) * t));
    }
    out
}

/// Mitte und Radius der Zone quer zur Blickrichtung `dir` (Einheitsvektor): so groß erscheint
/// sie im Bild. Ohne Punkte die Kugel um die Hülle.
pub fn extent_in_view(zone: &ZoneWorld, points: &[Vector3<f32>], dir: Vector3<f32>) -> (Vector3<f32>, f32) {
    if points.is_empty() {
        return (zone.center, zone.radius);
    }
    let (lo, hi) = points.iter().fold((points[0], points[0]), |(lo, hi), p| (lo.inf(p), hi.sup(p)));
    let center = (lo + hi) * 0.5;
    let r = points
        .iter()
        .map(|p| {
            let d = p - center;
            (d - dir * d.dot(&dir)).norm()
        })
        .fold(supportgen::risk::MIN_RADIUS_MM * 0.5, f32::max);
    (center, r)
}

/// Kamera für „Zeigen“: Blick aus der Richtung der Zone (`view_dir`; ältere Karten: aktuelle
/// Richtung), Zone mittig im freien Bereich `free` (normierte Koordinaten der Ansicht) und etwa
/// [`ZONE_SHARE`] seiner kürzeren Seite groß. `None`, wenn es (noch) nicht geht.
pub fn zone_camera(
    camera: &Camera,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    zone: &ZoneWorld,
    samples: &ZoneSamples,
) -> Option<Camera> {
    camera_from(camera, projection, aspect, free, zone.view, zone, samples)
}

/// Wie [`zone_camera`], aber aus Richtung `view` (von der Zone zur Kamera; `None`: aktuelle).
fn camera_from(
    camera: &Camera,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    view: Option<Vector3<f32>>,
    zone: &ZoneWorld,
    samples: &ZoneSamples,
) -> Option<Camera> {
    let mut target = camera.clone();
    if let Some(angle) = view.and_then(|v| camera.angle_for(v)) {
        target.angle = angle;
    }
    let dir = target.position(1.0).normalize();
    let (center, r) = extent_in_view(zone, &samples.extent, dir);
    // Kugel für `fit_sphere`, in deren Abstand die Zone [`ZONE_SHARE`] des Bereichs einnimmt:
    // parallel linear; perspektivisch füllt die Kugel den Bereich mit ihrem Umriss (Abstand
    // R·√(1+tan²)/tan), die Zone erscheint in diesem Abstand also um √(1+tan²) kleiner
    let fit = match projection {
        Projection::Orthographic => r / ZONE_SHARE,
        Projection::Perspective => {
            let half = (free[1] - free[0]) / 2.0;
            let t = (camera.fov / 2.0).tan();
            let tan = (half.y * t).min(half.x * aspect * t);
            r / ZONE_SHARE / (1.0 + tan * tan).sqrt()
        }
    };
    let fit = if fit.is_finite() { fit.max(MIN_FIT_RADIUS) } else { MIN_FIT_RADIUS };
    target.fit_sphere(projection, aspect, center, fit, free).then_some(target)
}

/// Kamera gleitet zur Zone ([`focus_camera`]); liefert die Zielkamera und was dabei
/// durchscheinend gezeichnet wird.
#[allow(clippy::too_many_arguments)]
pub fn glide_to_zone(
    camera: &Camera,
    fit: &mut CameraFit,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    zone: &ZoneWorld,
    samples: &ZoneSamples,
    occluders: &Occluders,
    now: Instant,
) -> Option<(Camera, SeeThrough)> {
    let (target, fade) = focus_camera(camera, projection, aspect, free, zone, samples, occluders)?;
    fit.glide_view(camera, target.target, target.distance, target.angle, now);
    Some((target, fade))
}

/// Kamera für „Zeigen“ mit Sichtprüfung: aus der Richtung der Zone ([`zone_camera`]) oder – sind
/// Modell, Stützen, Streben oder Raft im Weg – aus der freiesten Richtung im Kegel bis
/// [`VIEW_CONE_DEG`] darum (kleine Abweichungen bevorzugt). Bleibt weniger als
/// [`SEE_THROUGH_BELOW`] der Zone frei, kommen die Verdecker im Blickweg dazu: sie werden
/// durchscheinend gezeichnet, solange die Zone pulsiert.
pub fn focus_camera(
    camera: &Camera,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    zone: &ZoneWorld,
    samples: &ZoneSamples,
    occluders: &Occluders,
) -> Option<(Camera, SeeThrough)> {
    let base = zone_camera(camera, projection, aspect, free, zone, samples)?;
    let none = SeeThrough::default();
    // nur die Modelle als Verdecker: Stützen, Streben und Raft gelten als durchscheinend
    let models_only = occluders.all_supports();
    let share = |cam: &Camera, faded: &SeeThrough| visible_share(occluders, cam, projection, &samples.probes, faded);
    let Some(base_share) = share(&base, &none) else { return Some((base, none)) };
    let d0 = base.position(1.0).normalize();
    let (u, v) = basis(d0);
    // Kandidaten: (Abweichung in Grad, Kamera, Sichtanteil)
    let mut candidates = vec![(0.0, base, base_share)];
    for ring in (1..=VIEW_RINGS).take_while(|_| base_share < 1.0) {
        let ang = (VIEW_CONE_DEG * ring as f32 / VIEW_RINGS as f32).to_radians();
        for k in 0..VIEW_AZIMUTHS {
            let az = k as f32 / VIEW_AZIMUTHS as f32 * std::f32::consts::TAU;
            let dir = d0 * ang.cos() + (u * az.cos() + v * az.sin()) * ang.sin();
            let Some(cam) = camera_from(camera, projection, aspect, free, Some(dir), zone, samples) else { continue };
            let Some(s) = share(&cam, &none) else { continue };
            // tatsächliche Abweichung (die Höhe des Blickwinkels ist begrenzt)
            let dev = cam.position(1.0).normalize().dot(&d0).clamp(-1.0, 1.0).acos().to_degrees();
            candidates.push((dev, cam, s));
        }
    }
    // beste Wertung: Sichtanteil abzüglich der Abweichung (bei Gleichstand die kleinere)
    let best = |list: &mut dyn Iterator<Item = (f32, usize)>| {
        list.fold((f32::MIN, 0), |b, (score, i)| if score > b.0 + 1e-4 { (score, i) } else { b }).1
    };
    let cost = |dev: f32| DEVIATION_COST * dev / VIEW_CONE_DEG;
    let i = best(&mut candidates.iter().enumerate().map(|(i, (dev, _, s))| (s - cost(*dev), i)));
    if candidates[i].2 >= SEE_THROUGH_BELOW {
        return Some((candidates.swap_remove(i).1, none));
    }
    // aus keiner Richtung frei genug: Stützen, Streben und Raft werden ohnehin durchscheinend –
    // die Richtung wählen, aus der das Modell am wenigsten verdeckt
    let i = best(&mut candidates.iter().enumerate().map(|(i, (dev, cam, _))| (share(cam, &models_only).unwrap_or(0.0) - cost(*dev), i)));
    let cam = candidates.swap_remove(i).1;
    // Abstand der dichten Stichpunkte quer zur Blickrichtung: Stützen, die zwischen zwei Strahlen
    // hindurchführen, gelten ebenfalls als Verdecker
    let (_, r) = extent_in_view(zone, &samples.extent, cam.position(1.0).normalize());
    let n = samples.dense.len().max(1) as f32;
    let margin = (r * (std::f32::consts::PI / n).sqrt() * 0.5).clamp(0.2, 2.0);
    let fade = occluding(occluders, &cam, projection, &samples.dense, margin);
    Some((cam, fade))
}

/// Zwei Einheitsvektoren senkrecht zu `d` (und zueinander).
fn basis(d: Vector3<f32>) -> (Vector3<f32>, Vector3<f32>) {
    let a = if d.z.abs() < 0.9 { Vector3::z() } else { Vector3::x() };
    let u = d.cross(&a).normalize();
    (u, d.cross(&u))
}

/// Ein Verdecker: ein ganzes Modell oder ein Bereich `[start, end)` im Stützen-Netz eines Modells
/// (eine Stütze, eine Strebe, der Raft).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Model(ModelId),
    Supports(ModelId, [u32; 2]),
}

/// Stützen-Netz eines Modells (Stützen, Streben, Raft) als Verdecker.
struct SupportOccluder {
    model: ModelId,
    mesh: Mesh,
    bvh: Bvh,
    ranges: FaceRanges,
    /// Bereiche, die nicht verdecken: Stützen der gezeigten Zone (sie sind das Ziel) und
    /// ausgeblendete Streben
    skip: Vec<Range<u32>>,
    /// je Stütze Bereich, Kontakt/Spitze/Fuß und Radius – für die Prüfung „knapp am Blickstrahl“
    shafts: Vec<(Range<u32>, [Vector3<f32>; 3], f32)>,
}

impl SupportOccluder {
    /// Bereich (Stütze, Strebe, Raft) des Dreiecks `face`.
    fn part_of(&self, face: u32) -> [u32; 2] {
        let r = (self.ranges.support_at(face).and_then(|id| self.ranges.of(id)))
            .or_else(|| self.ranges.braces.iter().find(|b| b.contains(&face)).cloned())
            .or_else(|| self.ranges.raft.clone().filter(|r| r.contains(&face)))
            .unwrap_or(face..face + 1);
        [r.start, r.end]
    }
}

/// Was die Sicht auf eine gezeigte Zone verdecken kann: die sichtbaren Modelle (mit fertigem BVH)
/// und ihre Stützen-Netze samt Streben und Raft (BVH beim „Zeigen“ gebaut).
#[derive(Default)]
pub struct Occluders {
    models: Vec<(ModelId, Mesh, Arc<Bvh>)>,
    supports: Vec<SupportOccluder>,
}

impl Occluders {
    /// Nur die Modelle.
    pub fn models(project: &Project) -> Self {
        let models = (project.models.iter().filter(|m| !m.hidden))
            .filter_map(|m| Some((m.id, m.mesh.clone(), m.bvh.clone()?)))
            .collect();
        Self { models, supports: Vec::new() }
    }

    /// Modelle und Stützen-Netze; die Stützen der Zone von `focus` verdecken nicht, ebenso wenig
    /// ausgeblendete Streben (`show_braces` aus).
    pub fn build(project: &mut Project, focus: &RiskFocus, show_braces: bool) -> Self {
        Self::build_with(project, Some((focus.model, focus.zone)), show_braces)
    }

    /// Modelle und alle Stützen-Netze (keine Zone ausgenommen) – „Zeigen“ eines Lochs.
    pub fn with_supports(project: &mut Project, show_braces: bool) -> Self {
        Self::build_with(project, None, show_braces)
    }

    /// Wie [`Self::build`]; die Stützen der Zone `own` (Modell, Zone) verdecken nicht.
    fn build_with(project: &mut Project, own: Option<(ModelId, u32)>, show_braces: bool) -> Self {
        let mut out = Self::models(project);
        for m in project.models.iter_mut().filter(|m| !m.hidden) {
            let own: Vec<u32> = (own.filter(|(model, _)| *model == m.id))
                .and_then(|(_, zone)| m.supports.risks().and_then(|r| r.zones.iter().find(|z| z.id == zone)))
                .map(|z| z.supports.clone())
                .unwrap_or_default();
            let hidden = m.supports.hidden_faces(show_braces);
            let Some((mesh, ranges)) = m.supports.mesh().clone() else { continue };
            let shafts = (ranges.supports.iter())
                .filter_map(|s| {
                    let info = m.supports.get(SupportId(s.id))?;
                    Some((s.faces.clone(), info.points, info.radius))
                })
                .collect();
            let skip = own.iter().filter_map(|&id| ranges.of(id)).chain(hidden).collect();
            let bvh = Bvh::build(mesh.inner(), common::progress::Progress::new());
            out.supports.push(SupportOccluder { model: m.id, mesh, bvh, ranges, skip, shafts });
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.supports.is_empty()
    }

    /// Alle Stützen-Netze (samt Streben und Raft) durchscheinend, die Modelle nicht.
    fn all_supports(&self) -> SeeThrough {
        let supports = self.supports.iter().map(|s| (s.model, vec![[0, u32::MAX]])).collect();
        SeeThrough { models: Vec::new(), supports }
    }

    /// Verdecker auf der Strecke `a` → `b`; `visit` liefert `true`, um abzubrechen. Was in `faded`
    /// steht, verdeckt nicht (durchscheinend).
    fn walk(&self, a: Vector3<f32>, b: Vector3<f32>, faded: &SeeThrough, mut visit: impl FnMut(Part) -> bool) {
        for (id, mesh, bvh) in &self.models {
            if !faded.model(*id) && bvh.intersect_segment(mesh, a, b).is_some() && visit(Part::Model(*id)) {
                return;
            }
        }
        for s in &self.supports {
            let fade = faded.support_ranges(s.model);
            let mut from = a;
            // alle Treffer der Reihe nach (übersprungene Teile verdecken nicht)
            for _ in 0..MAX_HITS {
                let d = b - from;
                let len = d.norm();
                if len < 1e-4 {
                    break;
                }
                let Some(hit) = s.bvh.intersect_segment(&s.mesh, from, b) else { break };
                let face = hit.face as u32;
                let skipped = s.skip.iter().any(|r| r.contains(&face)) || in_ranges(fade, face);
                if !skipped && visit(Part::Supports(s.model, s.part_of(face))) {
                    return;
                }
                from += d * hit.t.clamp(0.0, 1.0) + d / len * 1e-3;
            }
        }
    }

    /// Stützen, deren Schaft näher als `margin` (plus Radius) an der Strecke `a` → `b`
    /// vorbeiführt.
    fn near_shafts(&self, a: Vector3<f32>, b: Vector3<f32>, margin: f32, mut visit: impl FnMut(Part)) {
        for s in &self.supports {
            for (faces, [contact, tip, landing], radius) in &s.shafts {
                if s.skip.iter().any(|r| r.contains(&faces.start)) {
                    continue;
                }
                let d = segment_distance(a, b, *contact, *tip).min(segment_distance(a, b, *tip, *landing));
                if d < radius + margin {
                    visit(Part::Supports(s.model, [faces.start, faces.end]));
                }
            }
        }
    }
}

/// Liegt `face` in einem der sortierten Bereiche `ranges`?
fn in_ranges(ranges: &[[u32; 2]], face: u32) -> bool {
    let i = ranges.partition_point(|r| r[1] <= face);
    ranges.get(i).is_some_and(|r| r[0] <= face)
}

/// Kürzester Abstand der Strecken `p1`–`q1` und `p2`–`q2` (Ericson, „Real-Time Collision
/// Detection“, 5.1.9).
fn segment_distance(p1: Vector3<f32>, q1: Vector3<f32>, p2: Vector3<f32>, q2: Vector3<f32>) -> f32 {
    const EPS: f32 = 1e-9;
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(&d1), d2.dot(&d2), d2.dot(&r));
    let (s, t) = if a <= EPS && e <= EPS {
        (0.0, 0.0)
    } else if a <= EPS {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(&r);
        if e <= EPS {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(&d2);
            let denom = a * e - b * b;
            let s = if denom > EPS { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
            let t = (b * s + f) / e;
            if t < 0.0 {
                ((-c / a).clamp(0.0, 1.0), 0.0)
            } else if t > 1.0 {
                (((b - c) / a).clamp(0.0, 1.0), 1.0)
            } else {
                (s, t)
            }
        }
    };
    ((p1 + d1 * s) - (p2 + d2 * t)).norm()
}

/// Ende des Blickstrahls von `p` zur Kamera (parallel: weit in Richtung Kamera).
fn ray_end(camera: &Camera, projection: Projection, p: Vector3<f32>) -> Vector3<f32> {
    match projection {
        Projection::Perspective => camera.target + camera.position(camera.distance),
        Projection::Orthographic => p + camera.position(1.0).normalize() * (FAR / 2.0),
    }
}

/// Anteil der Stichpunkte `probes`, die von `camera` aus frei zu sehen sind (Strahl zur Kamera
/// trifft weder Modell noch Stütze, Strebe oder Raft; durchscheinende Teile `faded` zählen nicht).
/// `None` ohne Stichpunkte oder ohne Verdecker (BVH) – dann ist nichts bekannt.
pub fn visible_share(
    occluders: &Occluders,
    camera: &Camera,
    projection: Projection,
    probes: &[Vector3<f32>],
    faded: &SeeThrough,
) -> Option<f32> {
    if probes.is_empty() || occluders.is_empty() {
        return None;
    }
    let free = probes
        .iter()
        .filter(|&&p| {
            let mut blocked = false;
            occluders.walk(p, ray_end(camera, projection, p), faded, |_| {
                blocked = true;
                true
            });
            !blocked
        })
        .count();
    Some(free as f32 / probes.len() as f32)
}

/// Verdecker zwischen den Stichpunkten `probes` und der Kamera: jeder Treffer im Blickweg, dazu
/// Stützen, die näher als `margin` an einem Blickstrahl vorbeiführen. Modelle erst ab
/// [`MODEL_FADE_MIN`] der Stichpunkte.
pub fn occluding(occluders: &Occluders, camera: &Camera, projection: Projection, probes: &[Vector3<f32>], margin: f32) -> SeeThrough {
    let mut parts = Vec::new();
    let none = SeeThrough::default();
    for &p in probes {
        let b = ray_end(camera, projection, p);
        occluders.walk(p, b, &none, |part| {
            parts.push(part);
            false
        });
        occluders.near_shafts(p, b, margin, |part| parts.push(part));
    }
    let mut out = SeeThrough::default();
    let mut blocked: Vec<(ModelId, usize)> = Vec::new();
    for part in parts {
        match part {
            Part::Model(id) => match blocked.iter_mut().find(|(m, _)| *m == id) {
                Some((_, n)) => *n += 1,
                None => blocked.push((id, 1)),
            },
            Part::Supports(id, r) => match out.supports.iter_mut().find(|(m, _)| *m == id) {
                Some((_, list)) => list.push(r),
                None => out.supports.push((id, vec![r])),
            },
        }
    }
    let min = (MODEL_FADE_MIN * probes.len() as f32).ceil().max(1.0) as usize;
    out.models = blocked.into_iter().filter(|&(_, n)| n >= min).map(|(m, _)| m).collect();
    // sortiert, ohne Überlappung (für die binäre Suche im Shader)
    for (_, list) in &mut out.supports {
        list.sort_unstable();
        let mut merged: Vec<[u32; 2]> = Vec::with_capacity(list.len());
        for r in list.drain(..) {
            match merged.last_mut() {
                Some(last) if r[0] <= last[1] => last[1] = last[1].max(r[1]),
                _ => merged.push(r),
            }
        }
        *list = merged;
    }
    out
}

/// Je Frame in der 3D-Ansicht (vor `camera_fit.step`): Gleiten für ein neues „Zeigen“ starten,
/// den Puls am Leben halten und nach 2 s beenden.
pub fn update(app: &mut App, ctx: &Context, viewport: Rect, now: Instant) {
    let Some(mut focus) = app.state.risk_focus.clone() else { return };
    if focus.pulse(now).is_none() {
        app.state.risk_focus = None;
        return;
    }
    if focus.glide {
        if let Some(zone) = focus_target(&app.project, &focus) {
            let free = crate::interface::cards::free_area(app, viewport).shrink(24.0);
            let free = if free.width() > 40.0 && free.height() > 40.0 { free } else { viewport };
            let ndc = |p: Pos2| {
                Vector2::new(
                    (p.x - viewport.left()) / viewport.width() * 2.0 - 1.0,
                    1.0 - (p.y - viewport.top()) / viewport.height() * 2.0,
                )
            };
            let aspect = viewport.width() / viewport.height();
            let free = [ndc(free.left_bottom()), ndc(free.right_top())];
            let projection = app.config.render.projection;
            let samples = zone_samples(&app.project, &focus);
            let occluders = Occluders::build(&mut app.project, &focus, app.config.ui.show_braces);
            let fit = &mut app.state.camera_fit;
            if let Some((_, fade)) = glide_to_zone(&app.camera, fit, projection, aspect, free, &zone, &samples, &occluders, now) {
                focus.see_through = fade;
                focus.glide = false;
            }
        } else {
            // Zone gibt es nicht (mehr): nichts zeigen
            app.state.risk_focus = None;
            return;
        }
        app.state.risk_focus = Some(focus);
    }
    ctx.request_repaint();
}

/// Bildschirmpunkt eines Raumpunkts (`None` hinter der Kamera).
fn project(vp: &Matrix4<f32>, rect: Rect, p: Vector3<f32>) -> Option<Pos2> {
    let c = vp * p.push(1.0);
    if c.w <= 1e-4 || !c.iter().all(|x| x.is_finite()) {
        return None;
    }
    let ndc = c.xy() / c.w;
    Some(pos2(rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(), rect.min.y + (0.5 - ndc.y * 0.5) * rect.height()))
}

/// Ring um den Ort der gezeigten Zone, solange sie pulsiert (auch sichtbar, wenn die Zone hinter
/// dem Modell liegt).
pub fn pulse_ring(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>) {
    let now = Instant::now();
    let Some((focus, level)) = app.state.risk_focus.as_ref().and_then(|f| f.pulse(now).map(|p| (f, p))) else { return };
    let Some(zone) = focus_target(&app.project, focus) else { return };
    let Some(center) = project(vp, rect, zone.anchor) else { return };
    // Bildschirmradius: Abstand zu einem Punkt im Abstand des Radius (quer zur Ansicht reicht hier)
    let edge = project(vp, rect, zone.anchor + Vector3::x() * zone.anchor_radius);
    let r = edge.map_or(12.0, |e| e.distance(center)).clamp(10.0, 80.0);
    let tone = app
        .project
        .models
        .iter()
        .find(|m| m.id == focus.model)
        .and_then(|m| m.supports.risks())
        .and_then(|map| map.zones.iter().find(|z| z.id == focus.zone))
        .map_or(Color32::WHITE, |z| level_color(z.level));
    let painter = painter.with_clip_rect(rect);
    let alpha = (110.0 + 145.0 * level) as u8;
    painter.circle_stroke(center, r + 4.0 * level, Stroke::new(3.0_f32, Color32::from_white_alpha(alpha)));
    painter.circle_stroke(center, r + 4.0 * level, Stroke::new(1.5_f32, tone));
}

/// Einträge der Legende: Risiko-Stufen, die gerade gefärbt sind, dazu die anderen Färbungen, die
/// zu sehen sind (damit jede Farbe eindeutig zuzuordnen ist).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendEntry {
    Yellow,
    Red,
    Overhang,
    Island,
    VisibleFace,
}

pub fn legend_entries(app: &App) -> Vec<LegendEntry> {
    // gefärbt wird nur in der Darstellung „Gerendert“
    let rendered = app.config.render.style == crate::core::config::render::RenderStyle::Rendered;
    if !rendered || app.state.face_pick.is_some() || !legend_visible(&app.state, &app.project) {
        return Vec::new();
    }
    let [yellow, red] = colored_levels(&app.project);
    let mut out = Vec::new();
    if yellow {
        out.push(LegendEntry::Yellow);
    }
    if red {
        out.push(LegendEntry::Red);
    }
    if app.config.render.overhangs.0 {
        out.push(LegendEntry::Overhang);
    }
    let markers = app.live.as_ref().is_some_and(|l| !l.markers().is_empty());
    if markers && app.config.render.markers && app.config.ui.assistant {
        out.push(LegendEntry::Island);
    }
    if app.config.render.visible_faces && app.project.models.iter().any(|m| !m.hidden && !m.visible_faces.is_empty()) {
        out.push(LegendEntry::VisibleFace);
    }
    out
}

/// Kleine Legende unten links im freien Teil der Ansicht.
pub fn legend(app: &App, ctx: &Context, viewport: Rect) {
    let entries = legend_entries(app);
    if entries.is_empty() {
        return;
    }
    let free = crate::interface::cards::free_area(app, viewport);
    let mark = app
        .project
        .models
        .iter()
        .find(|m| !m.hidden && !m.visible_faces.is_empty())
        .map(|m| crate::core::visible_faces::mark_colors(m.color).0);
    Area::new(Id::new("orsa_risk_legend"))
        .order(Order::Middle)
        .fixed_pos(pos2(free.left() + 16.0, viewport.bottom() - 16.0))
        .pivot(Align2::LEFT_BOTTOM)
        .constrain_to(viewport)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(22, 27, 33, 215))
                .corner_radius(4.0)
                .inner_margin(Margin::symmetric(9, 6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                    for e in entries {
                        ui.horizontal(|ui| {
                            swatch(ui, e, mark);
                            let text = match e {
                                LegendEntry::Yellow => tr!("Risk: check"),
                                LegendEntry::Red => tr!("Risk: critical"),
                                LegendEntry::Overhang => tr!("Overhang (dimmed)"),
                                LegendEntry::Island => tr!("Island without hold"),
                                LegendEntry::VisibleFace => tr!("Visible face"),
                            };
                            ui.label(egui::RichText::new(text).size(11.5).color(Color32::from_gray(235)));
                        });
                    }
                });
        });
}

/// Farbfeld eines Legenden-Eintrags, wie es in 3D aussieht (Punktraster, Punkt, Schraffur).
fn swatch(ui: &mut Ui, e: LegendEntry, mark: Option<Vector3<f32>>) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 12.0), Sense::hover());
    let p = ui.painter();
    let dots = |p: &Painter, tone: Color32| {
        let fill = Color32::from_rgb(
            (tone.r() as f32 * 0.7 + 150.0 * 0.3) as u8,
            (tone.g() as f32 * 0.7 + 150.0 * 0.3) as u8,
            (tone.b() as f32 * 0.7 + 150.0 * 0.3) as u8,
        );
        p.rect_filled(rect, 2.0, fill);
        let dark = Color32::from_rgb((tone.r() as f32 * 0.45) as u8, (tone.g() as f32 * 0.45) as u8, (tone.b() as f32 * 0.45) as u8);
        for (x, y) in [(4.5, 3.5), (11.5, 3.5), (8.0, 8.5), (15.0, 8.5), (1.0, 8.5)] {
            p.circle_filled(rect.min + vec2(x, y), 1.4, dark);
        }
    };
    match e {
        LegendEntry::Yellow => dots(p, color32(RISK_YELLOW)),
        LegendEntry::Red => dots(p, color32(RISK_RED)),
        LegendEntry::Overhang => {
            // blasses Oliv (OVERHANG_COLOR im Shader), gedämpft auf Grau
            p.rect_filled(rect, 2.0, Color32::from_rgb(160, 160, 140));
        }
        LegendEntry::Island => {
            p.circle(rect.center(), 4.0, crate::interface::scene_hints::ISLAND_MARKER, Stroke::new(1.5_f32, Color32::from_white_alpha(230)));
        }
        LegendEntry::VisibleFace => {
            let c = mark.unwrap_or(Vector3::new(0.95, 0.15, 0.65));
            let tone = color32(common::color::SRgb { r: c.x, g: c.y, b: c.z });
            p.rect_filled(rect, 2.0, Color32::from_gray(200));
            let clip = p.with_clip_rect(rect);
            for i in -2..5 {
                let x = rect.left() + i as f32 * 6.0;
                clip.line_segment([pos2(x, rect.bottom()), pos2(x + 12.0, rect.top())], Stroke::new(2.5_f32, tone));
            }
        }
    }
}

/// Text des Schalters „Risiken“ (Menüband) – mit Zustand im Tooltip.
pub fn toggle_hover(on: bool) -> &'static str {
    if on { tr!("Risk overlay shown – click to hide") } else { tr!("Risk overlay hidden – click to show") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::project::{model::Model, supports::EngineInput},
        task::{adopt_result, run_generate},
    };
    use common::units::Milimeters;
    use slicer::geometry::mesh::Mesh;
    use supportgen::SupportParams;

    /// Becher (Saugnapf, rot) mit Stützen und Risikokarte wie nach „Stützen generieren“.
    pub(crate) fn cup_project() -> (Project, ModelId) {
        model_project(testmodels::cup(), [0.0; 3])
    }

    /// Modell `tm` in Lage `rot_deg` (Grad, wie die Lage-Anzeige) mit Stützen, Risikokarte und
    /// BVH (für die Sichtprüfung) wie nach „Stützen generieren“.
    pub(crate) fn model_project(tm: meshkit::Mesh, rot_deg: [f32; 3]) -> (Project, ModelId) {
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_rotation(&platform, Vector3::from(rot_deg.map(f32::to_radians)));
        model.set_position(&platform, Vector3::new(30.0, -20.0, 0.0));
        model.align_to_bed();
        let bvh = slicer::geometry::partitioning::Bvh::build(model.mesh.inner(), common::progress::Progress::new());
        model.bvh = Some(std::sync::Arc::new(bvh));
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, report) = run_generate(&input, None, &SupportParams::default(), true);
        let mut history = crate::core::history::History::default();
        adopt_result(&mut model, &mut history, crate::core::history::StateChange::GenerateSupports, (set.clone(), &report, input.frame), &platform);
        let epoch = model.supports.start_risks().unwrap();
        let (frame, _) = model.supports.active_frame().unwrap();
        let input = EngineInput::new(&model.mesh, &[], Some(&frame));
        let mut map = crate::core::project::supports::compute_risks(&input, &set, Some(&report));
        input.model_faces(&mut map);
        model.supports.finish_risks(epoch, Some(map));
        let id = model.id;
        project.models.push(model);
        (project, id)
    }

    /// Legende nur bei aktivem Overlay mit mindestens einer gelben oder roten Zone.
    #[test]
    fn legend_only_with_colored_zones() {
        let (mut project, _) = cup_project();
        let mut state = UiState::default();
        assert!(legend_visible(&state, &project), "Saugnapf rot → Legende");
        assert!(colored_levels(&project)[1], "Rot vorhanden");
        state.risks_hidden = true;
        assert!(!legend_visible(&state, &project), "Overlay aus → keine Legende");
        state.risks_hidden = false;
        // nur grüne Zonen (bzw. keine): keine Legende
        let mut green = project.models[0].supports.risks().unwrap().clone();
        green.zones.clear();
        green.level = Level::Green;
        let model = &mut project.models[0];
        let (set, (frame, _), mesh) = (model.supports.active().unwrap().clone(), model.supports.active_frame().unwrap(), model.mesh.clone());
        model.supports.replace(set, frame, Default::default(), &mesh);
        let epoch = model.supports.start_risks().unwrap();
        model.supports.finish_risks(epoch, Some(green));
        assert!(project.models[0].supports.risks().is_some());
        assert!(!legend_visible(&state, &project), "nur Grün → keine Legende");
        // ohne Karte: keine Legende
        assert!(!legend_visible(&state, &Project::default()));
    }

    /// Bildschirmrechteck (Pixel) der Punkte `pts` mit Kamera `cam` im Bild `rect`.
    fn screen_box(cam: &Camera, projection: Projection, rect: Rect, pts: &[Vector3<f32>]) -> Rect {
        let vp = cam.view_projection_matrix(projection, rect.aspect_ratio());
        let mut b = Rect::NOTHING;
        for p in pts {
            b.extend_with(super::project(&vp, rect, *p).expect("vor der Kamera"));
        }
        b
    }

    /// „Zeigen“ setzt ein Kamera-Ziel: Mitte der Zone in der Bildmitte des freien Bereichs, die
    /// Zone ganz im Bild und etwa ⅓ so groß wie seine kürzere Seite; Puls 2 s.
    #[test]
    fn show_zone_targets_the_zone() {
        let (project, id) = cup_project();
        let mut state = UiState::default();
        state.risks_hidden = true;
        let zone_id = project.models[0].supports.risks().unwrap().zones[0].id;
        show_zone(&mut state, id, zone_id);
        assert!(!state.risks_hidden, "Zeigen schaltet das Overlay ein");
        let focus = state.risk_focus.clone().unwrap();
        assert!(focus.glide && focus.pulse(focus.at).is_some() && focus.see_through.is_empty());
        assert!(focus.pulse(focus.at + RiskFocus::PULSE).is_none(), "Puls endet nach 2 s");
        let zone = focus_target(&project, &focus).expect("Zone in Weltlage");
        let samples = zone_samples(&project, &focus);
        assert!(!samples.extent.is_empty() && !samples.probes.is_empty());

        let now = Instant::now();
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 1000.0));
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let camera = Camera::default();
            let mut fit = CameraFit::default();
            let occluders = Occluders::models(&project);
            let (target, _) = glide_to_zone(&camera, &mut fit, projection, 1.5, free, &zone, &samples, &occluders, now).expect("Ziel");
            let mut cam = camera.clone();
            fit.step(&mut cam, now + std::time::Duration::from_secs(10));
            assert_eq!(cam.key(), target.key(), "Gleiten endet am Ziel (samt Blickwinkel)");
            let b = screen_box(&cam, projection, rect, &samples.extent);
            assert!(rect.contains_rect(b), "{}: Zone {b:?} nicht ganz im Bild", projection.name());
            assert!((b.center() - rect.center()).length() < 0.1 * rect.height(), "{}: Zone nicht mittig {b:?}", projection.name());
            let share = b.width().max(b.height()) / rect.height();
            assert!((0.25..=0.45).contains(&share), "{}: Zone füllt {share} statt ≈ ⅓", projection.name());
        }
        // Anker liegt in der Zone
        assert!((zone.anchor - zone.center).norm() <= zone.radius + 1e-3);
    }

    /// P9a (Befund cup.stl, Lage [180, −45, 180]): „Zeigen“ bei der Harzfalle blickt in die
    /// Öffnung des Bechers, die Zone füllt etwa ⅓ des Bildes und ist zu sehen – kein
    /// Durchscheinen. Auch aus einer Kamera, die anfangs von hinten unten schaut.
    #[test]
    fn show_resin_trap_looks_into_the_opening() {
        let rot = [180.0, -45.0, 180.0];
        let (project, id) = model_project(testmodels::cup(), rot);
        let map = project.models[0].supports.risks().unwrap();
        let trap = map.zones.iter().find(|z| z.kind == supportgen::RiskKind::ResinTrap).expect("Harzfalle");
        assert_eq!(trap.level, Level::Red);
        let focus = RiskFocus::new(id, trap.id);
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        // Öffnung des Bechers in der Welt: Achse +Z des Modells, gedreht wie das Modell
        let r = rot.map(f32::to_radians);
        let opening = nalgebra::Rotation3::from_euler_angles(r[0], r[1], r[2]) * Vector3::z();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 1000.0));
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let mut behind = Camera::default();
        behind.angle = Vector2::new(1.2, -0.6);
        for start in [Camera::default(), behind] {
            for projection in [Projection::Perspective, Projection::Orthographic] {
                let cam = zone_camera(&start, projection, 1.5, free, &zone, &samples).expect("Ziel");
                let forward = -cam.position(1.0).normalize();
                assert!(forward.dot(&opening) < -0.8, "{}: Blick {forward:?} nicht in die Öffnung {opening:?}", projection.name());
                let b = screen_box(&cam, projection, rect, &samples.extent);
                let share = b.width().max(b.height()) / rect.height();
                assert!((0.25..=0.45).contains(&share), "{}: Zone füllt {share} statt ≈ ⅓", projection.name());
                // (nur das Modell als Verdecker – Stützen und Raft: `resin_trap_behind_supports`)
                let models = Occluders::models(&project);
                let seen = visible_share(&models, &cam, projection, &samples.probes, &SeeThrough::default()).expect("Sichtprüfung");
                assert!(seen >= 0.5, "{}: nur {seen} der Harzfalle zu sehen", projection.name());
            }
        }
    }

    /// P9a: Ist die Zone von nirgends zu sehen (geschlossener Hohlraum der Hohlkugel), wird
    /// durchscheinend gezeichnet; ohne BVH ist nichts bekannt (kein Durchscheinen).
    #[test]
    fn hidden_zone_is_seen_through() {
        let (mut project, id) = model_project(testmodels::hollow_sphere(), [0.0; 3]);
        let map = project.models[0].supports.risks().unwrap();
        let void = map.zones.iter().find(|z| z.kind == supportgen::RiskKind::ClosedVoid).expect("Hohlraum");
        let focus = RiskFocus::new(id, void.id);
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let occluders = Occluders::models(&project);
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let cam = zone_camera(&Camera::default(), projection, 1.5, free, &zone, &samples).unwrap();
            assert_eq!(visible_share(&occluders, &cam, projection, &samples.probes, &SeeThrough::default()), Some(0.0));
            let (cam, fade) = focus_camera(&Camera::default(), projection, 1.5, free, &zone, &samples, &occluders).unwrap();
            assert_eq!(fade.models, vec![id], "{}: Modell durchscheinend", projection.name());
            let seen = visible_share(&occluders, &cam, projection, &samples.probes, &fade);
            assert_eq!(seen, Some(1.0), "{}: durchscheinend frei", projection.name());
        }
        project.models[0].bvh = None;
        let (_, fade) = focus_camera(&Camera::default(), Projection::Perspective, 1.5, free, &zone, &samples, &Occluders::models(&project)).unwrap();
        assert!(fade.is_empty());
    }

    /// Becher in Lage [180, −45, 180] mit Stützen, Streben und Raft, „Zeigen“ von Zone `kind`:
    /// Projekt, Fokus, Verdecker, Dreiecksbereiche des Stützen-Netzes.
    fn tilted_cup(kind: supportgen::RiskKind) -> (Project, RiskFocus, Occluders, FaceRanges) {
        let (mut project, id) = model_project(testmodels::cup(), [180.0, -45.0, 180.0]);
        let zone = project.models[0].supports.risks().unwrap().zones.iter().find(|z| z.kind == kind).expect("Zone").id;
        let focus = RiskFocus::new(id, zone);
        let occluders = Occluders::build(&mut project, &focus, true);
        let ranges = project.models[0].supports.mesh().clone().unwrap().1;
        assert!(ranges.raft.is_some() && !ranges.braces.is_empty(), "mit Raft und Streben");
        (project, focus, occluders, ranges)
    }

    /// Startkameras: Standard und von hinten unten.
    fn starts() -> [Camera; 2] {
        let mut behind = Camera::default();
        behind.angle = Vector2::new(1.2, -0.6);
        [Camera::default(), behind]
    }

    /// P9a (Rest, Befund cup.stl [180, −45, 180], 181 Stützen): Raft und Stützen im Becher
    /// verdecken die Harzfalle aus ihrer Richtung (und aus jeder im Kegel). Nach „Zeigen“ sind sie
    /// durchscheinend: mindestens 60 % der Zone frei zu sehen (Verdecker Modell + Stützen +
    /// Streben + Raft, abzüglich der durchscheinenden). Das Modell, das nicht im Weg ist, bleibt
    /// voll; durchscheinend werden nur Stützen und Raft im Blickweg, nicht alle Stützen.
    #[test]
    fn resin_trap_behind_supports() {
        let (project, focus, occluders, ranges) = tilted_cup(supportgen::RiskKind::ResinTrap);
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let none = SeeThrough::default();
        for start in starts() {
            for projection in [Projection::Perspective, Projection::Orthographic] {
                let name = projection.name();
                let plain = zone_camera(&start, projection, 1.5, free, &zone, &samples).unwrap();
                let before = visible_share(&occluders, &plain, projection, &samples.probes, &none).unwrap();
                assert!(before < SEE_THROUGH_BELOW, "{name}: Befund nicht nachgestellt ({before})");
                let (cam, fade) = focus_camera(&start, projection, 1.5, free, &zone, &samples, &occluders).unwrap();
                for probes in [&samples.probes, &samples.dense] {
                    let seen = visible_share(&occluders, &cam, projection, probes, &fade).unwrap();
                    assert!(seen >= SEE_THROUGH_BELOW, "{name}: nur {seen} der Harzfalle zu sehen");
                }
                assert!(fade.models.is_empty(), "{name}: Modell ist nicht im Weg");
                let faded = fade.support_ranges(focus.model);
                // Raft durchscheinend, wenn er im Blickweg liegt (parallel: Strahlen kreuzen ihn)
                let raft = ranges.raft.clone().unwrap();
                let on_path = samples.dense.iter().any(|&p| {
                    let mut hit = false;
                    occluders.walk(p, ray_end(&cam, projection, p), &none, |part| {
                        hit |= part == Part::Supports(focus.model, [raft.start, raft.end]);
                        hit
                    });
                    hit
                });
                assert_eq!(in_ranges(faded, raft.start), on_path, "{name}: Raft");
                if projection == Projection::Orthographic {
                    assert!(on_path, "{name}: Raft im Weg");
                }
                let supports = ranges.supports.iter().filter(|s| in_ranges(faded, s.faces.start)).count();
                // (hier liegt etwa die Hälfte im Blickweg: im Becher und unter seiner Wand)
                assert!(supports > 0 && supports < ranges.supports.len() * 3 / 4, "{name}: {supports} Stützen durchscheinend");
            }
        }
    }

    /// Eine Zone mit eigenen Stützen (Spitzenlast): ihre Stützen werden nie durchscheinend, und
    /// nach „Zeigen“ ist sie zu mindestens 60 % zu sehen.
    #[test]
    fn support_zone_stays_visible() {
        let (project, focus, occluders, ranges) = tilted_cup(supportgen::RiskKind::TipLoad);
        let own = project.models[0].supports.risks().unwrap().zones.iter().find(|z| z.id == focus.zone).unwrap().supports.clone();
        assert!(!own.is_empty(), "Zone mit Stützen");
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        for start in starts() {
            for projection in [Projection::Perspective, Projection::Orthographic] {
                let (cam, fade) = focus_camera(&start, projection, 1.5, free, &zone, &samples, &occluders).unwrap();
                let faded = fade.support_ranges(focus.model);
                assert!(!faded.is_empty(), "{}: Verdecker durchscheinend", projection.name());
                for id in &own {
                    let r = ranges.of(*id).unwrap();
                    assert!(r.clone().all(|f| !in_ranges(faded, f)), "{}: eigene Stütze {id} durchscheinend", projection.name());
                }
                let seen = visible_share(&occluders, &cam, projection, &samples.dense, &fade).unwrap();
                assert!(seen >= SEE_THROUGH_BELOW, "{}: nur {seen} zu sehen", projection.name());
            }
        }
    }

    /// Ohne Verdecker im Weg wird nichts durchscheinend (und die Richtung der Zone bleibt).
    #[test]
    fn nothing_faded_without_occluders() {
        let (mut project, focus, _, _) = tilted_cup(supportgen::RiskKind::ResinTrap);
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        // ohne Stützen: nur das Modell, das die Öffnung nicht verdeckt
        project.models[0].supports.clear();
        let occluders = Occluders::build(&mut project, &focus, true);
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let plain = zone_camera(&Camera::default(), projection, 1.5, free, &zone, &samples).unwrap();
            let (cam, fade) = focus_camera(&Camera::default(), projection, 1.5, free, &zone, &samples, &occluders).unwrap();
            assert!(fade.is_empty(), "{}: {fade:?}", projection.name());
            assert_eq!(cam.key(), plain.key(), "{}: Richtung der Zone", projection.name());
        }
        // gar keine Verdecker (kein BVH)
        let (_, fade) = focus_camera(&Camera::default(), Projection::Perspective, 1.5, free, &zone, &samples, &Occluders::default()).unwrap();
        assert!(fade.is_empty());
    }

    /// Risiko-Farben: Farbton passend zu den Signalfarben der Karten, aber klar verschieden von
    /// Insel-Rot (Markierungen), Überhang-Tönung und Stützenfarbe.
    #[test]
    fn risk_colors_are_distinct() {
        use crate::interface::signal::{Signal, hue_sat, signal_color};
        let lab = |c: Color32| {
            let s = common::color::SRgb::new(c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0);
            common::color::OkLab::from_linear_srgb(s.to_linear_rgb())
        };
        let dist = |a: Color32, b: Color32| {
            let (a, b) = (lab(a), lab(b));
            ((a.l - b.l).powi(2) + (a.a - b.a).powi(2) + (a.b - b.b).powi(2)).sqrt()
        };
        let (yellow, red) = (color32(RISK_YELLOW), color32(RISK_RED));
        let island = crate::interface::scene_hints::ISLAND_MARKER;
        let overhang = Color32::from_rgb(171, 166, 97); // OVERHANG_COLOR im Shader
        let support = color32(crate::render::workspace::model::SUPPORT_COLOR);
        assert!(dist(red, island) >= 0.08, "Risiko-Rot ≈ Insel-Rot: {}", dist(red, island));
        assert!(dist(yellow, overhang) >= 0.12, "Risiko-Gelb ≈ Überhang: {}", dist(yellow, overhang));
        assert!(dist(red, support) >= 0.15 && dist(yellow, support) >= 0.15);
        assert!(dist(red, yellow) >= 0.2);
        let hue_gap = |a: f32, b: f32| ((a - b).abs() % 360.0).min(360.0 - (a - b).abs() % 360.0);
        for dark in [true, false] {
            let (sr, _) = hue_sat(signal_color(dark, Signal::Red));
            let (sy, _) = hue_sat(signal_color(dark, Signal::Yellow));
            assert!(hue_gap(hue_sat(red).0, sr) <= 20.0, "Rot passt nicht zum Signal-Rot");
            assert!(hue_gap(hue_sat(yellow).0, sy) <= 15.0, "Gelb passt nicht zum Signal-Gelb");
        }
        let (_, sat) = hue_sat(red);
        assert!(sat >= 0.9, "Risiko-Rot kräftig");
    }
}

