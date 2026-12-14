//! mslicer-ai: Sichtflächen („hier keine Stützennarben“) per Klick in der 3D-Ansicht.
//!
//! Ein Klick markiert eine ganze Fläche ([`Topology::region`]): bei einer Ebene alle Dreiecke
//! derselben Ebene bis zu ihren Kanten – auch über T-Stöße, nicht verschweißte STL-Ecken und
//! Inseln zwischen Gravuren hinweg –, bei einer gekrümmten Fläche alle Dreiecke, die über Kanten
//! mit weniger als [`SMOOTH_DEG`] Knick zusammenhängen, ohne in angrenzende Ebenen zu laufen. Ein
//! Würfel-Seitenquadrat ergibt so genau seine zwei Dreiecke, ein Zylindermantel eine Fläche, der
//! Boden einer Schale den Boden ohne Rundung und Wände.
//!
//! Gespeichert werden je Modell die Regionen als Dreiecks-Indizes ([`Model::visible_faces`],
//! Projektdatei-Abschnitt `MSAI-VISFC`). Die Indizes entsprechen der Reihenfolge der Dreiecke in
//! der STL von `export_model`, also direkt dem Netz, das der MCP-Server lädt.
//!
//! [`Model::visible_faces`]: crate::core::project::model::Model::visible_faces

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

use common::color::{LinearRgb, OkLab, SRgb};
use nalgebra::{Vector2, Vector3};
use slicer::geometry::mesh::{Mesh, MeshId};

use crate::{
    core::project::model::ModelId,
    i18n::{Language, language},
};

/// Höchste Abweichung der Normalen benachbarter Dreiecke innerhalb einer gekrümmten Fläche (Grad).
pub const SMOOTH_DEG: f32 = 13.0;
/// Höchste Abweichung der Normalen innerhalb einer Ebene (Grad); lange, dünne Dreiecke dürfen
/// wegen der Rundung der Koordinaten bis [`SLIVER_DEG`] abweichen.
const PLANE_DEG: f64 = 2.0;
const SLIVER_DEG: f64 = 15.0;
/// Eine ebene Teilfläche gilt als eigene Fläche (ein Klick markiert nur die Ebene), wenn sie
/// mindestens `FACE_RATIO`-mal so groß ist wie jede glatt anschließende Teilfläche (Rundung,
/// Fase aus schmalen Streifen) und mindestens `FACE_SHARE` der glatt verbundenen Fläche ausmacht.
const FACE_RATIO: f64 = 4.0;
const FACE_SHARE: f64 = 0.005;
/// Ecken mit höchstens diesem Abstand (mm) gelten als dieselbe Ecke.
const WELD_EPS: f64 = 1e-4;
const NONE: u32 = u32::MAX;

/// Aufbereitetes Netz für die Flächenwahl (einmal je Netz, danach je Klick bzw. Hover billig).
///
/// Ecken werden über ihre Lage verschweißt (STL ohne geteilte Ecken), Dreiecke derselben Ebene
/// zu Teilflächen („Patches“) zusammengefasst. Ein Klick auf eine ebene Fläche markiert alle
/// Teilflächen derselben Ebene, die über Ecken zusammenhängen (überbrückt T-Stöße) oder in deren
/// Außenkontur liegen (Inseln zwischen Gravuren); ein Klick auf eine gekrümmte Fläche wächst über
/// Kanten mit weniger als [`SMOOTH_DEG`] Knick, ohne in angrenzende Ebenen zu laufen.
pub struct Topology {
    canon: Vec<u32>,
    areas: Vec<f64>,
    patch_of: Vec<u32>,
    /// Dreiecke je Teilfläche (CSR: `patch_faces[patch_start[p]..patch_start[p + 1]]`)
    patch_start: Vec<u32>,
    patch_faces: Vec<u32>,
    patches: Vec<Patch>,
    /// glatt angrenzende Teilflächen (CSR)
    adj_start: Vec<u32>,
    adj: Vec<u32>,
    is_face: Vec<bool>,
    /// Abstand zur Ebene (mm), bis zu dem eine Ecke noch in ihr liegt
    tol: f64,
}

#[derive(Clone, Copy)]
struct Patch {
    normal: Vector3<f64>,
    point: Vector3<f64>,
    area: f64,
}

impl Topology {
    pub fn build(verts: &[Vector3<f32>], faces: &[[u32; 3]]) -> Self {
        let p = |i: u32| verts[i as usize].cast::<f64>();
        let (lo, hi) = verts.iter().fold(
            (Vector3::repeat(f64::MAX), Vector3::repeat(f64::MIN)),
            |(lo, hi), v| (lo.inf(&v.cast()), hi.sup(&v.cast())),
        );
        let diag = if verts.is_empty() { 0.0 } else { (hi - lo).norm() };
        let tol = (1e-4 * diag).max(0.005);

        let canon = weld(verts, WELD_EPS);
        let neighbors = pair_edges(&canon, faces);

        let mut normals = Vec::with_capacity(faces.len());
        let mut areas = Vec::with_capacity(faces.len());
        let mut slivers = Vec::with_capacity(faces.len());
        for face in faces {
            let [a, b, c] = face.map(p);
            let n = (b - a).cross(&(c - a));
            let len = n.norm();
            let edge = (b - a).norm_squared().max((c - b).norm_squared()).max((a - c).norm_squared());
            areas.push(len / 2.0);
            normals.push((len > 1e-9 * edge && len > 0.0).then(|| n / len));
            slivers.push(len < 0.05 * edge);
        }

        // Teilflächen: Flut über Kanten, solange die Ecken in der Ebene des Startdreiecks liegen
        let (cos_plane, cos_sliver) = (PLANE_DEG.to_radians().cos(), SLIVER_DEG.to_radians().cos());
        let mut patch_of = vec![NONE; faces.len()];
        let mut patches = Vec::new();
        let mut order = Vec::with_capacity(faces.len());
        let mut patch_start = vec![0u32];
        let mut stack = Vec::new();
        // große Dreiecke zuerst als Keim (genaueste Normale), entartete schließen sich an oder
        // bleiben allein
        let mut seeds: Vec<usize> = (0..faces.len()).collect();
        seeds.sort_by(|&a, &b| {
            (normals[b].is_some().cmp(&normals[a].is_some())).then(areas[b].total_cmp(&areas[a]))
        });
        for s in seeds {
            if patch_of[s] != NONE {
                continue;
            }
            let id = patches.len() as u32;
            let point = p(faces[s][0]);
            patch_of[s] = id;
            stack.push(s);
            let (mut sum, mut area) = (Vector3::zeros(), 0.0);
            while let Some(f) = stack.pop() {
                order.push(f as u32);
                if let Some(n) = normals[f] {
                    sum += n * areas[f];
                    area += areas[f];
                }
                let Some(ns) = normals[s] else { continue };
                for &g in &neighbors[f] {
                    let g = g as usize;
                    if g == NONE as usize || patch_of[g] != NONE {
                        continue;
                    }
                    let flat = faces[g].iter().all(|&i| ns.dot(&(p(i) - point)).abs() <= tol);
                    let aligned = match normals[g] {
                        None => true,
                        Some(ng) => {
                            let d = ng.dot(&ns);
                            d >= cos_plane || (slivers[g] && d >= cos_sliver)
                        }
                    };
                    if flat && aligned {
                        patch_of[g] = id;
                        stack.push(g);
                    }
                }
            }
            let normal = sum.try_normalize(1e-12).or(normals[s]).unwrap_or_else(Vector3::zeros);
            patches.push(Patch { normal, point, area });
            patch_start.push(order.len() as u32);
        }

        // glatte Nachbarschaft der Teilflächen (Knick < SMOOTH_DEG)
        let cos_smooth = (SMOOTH_DEG as f64).to_radians().cos();
        let mut pairs = Vec::new();
        for (f, ns) in neighbors.iter().enumerate() {
            for &g in ns {
                if g == NONE || g as usize <= f {
                    continue;
                }
                let (pf, pg) = (patch_of[f], patch_of[g as usize]);
                if pf != pg
                    && let (Some(a), Some(b)) = (normals[f], normals[g as usize])
                    && a.dot(&b) >= cos_smooth
                {
                    pairs.push((pf, pg));
                    pairs.push((pg, pf));
                }
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        let mut adj_start = vec![0u32; patches.len() + 1];
        for &(a, _) in &pairs {
            adj_start[a as usize + 1] += 1;
        }
        for i in 0..patches.len() {
            adj_start[i + 1] += adj_start[i];
        }
        let adj: Vec<u32> = pairs.iter().map(|&(_, b)| b).collect();

        // glatt zusammenhängende Bereiche und ihre Fläche
        let mut uf = UnionFind::new(patches.len());
        for &(a, b) in &pairs {
            uf.union(a as usize, b as usize);
        }
        let mut comp_area = vec![0.0; patches.len()];
        for (i, patch) in patches.iter().enumerate() {
            comp_area[uf.find(i)] += patch.area;
        }
        let is_face = (0..patches.len())
            .map(|i| {
                let near = &adj[adj_start[i] as usize..adj_start[i + 1] as usize];
                let area = patches[i].area;
                let biggest = near.iter().map(|&q| patches[q as usize].area).fold(0.0, f64::max);
                area > 0.0
                    && (near.is_empty()
                        || (area >= FACE_RATIO * biggest && area >= FACE_SHARE * comp_area[uf.find(i)]))
            })
            .collect();

        Self {
            canon,
            areas,
            patch_of,
            patch_start,
            patch_faces: order,
            patches,
            adj_start,
            adj,
            is_face,
            tol,
        }
    }

    fn faces_of(&self, patch: u32) -> &[u32] {
        let p = patch as usize;
        &self.patch_faces[self.patch_start[p] as usize..self.patch_start[p + 1] as usize]
    }

    /// Fläche, die ein Klick auf Dreieck `seed` markiert: sortierte Dreiecks-Indizes und die
    /// beteiligten Teilflächen (jede davon ergäbe als Keim dieselbe Fläche).
    pub fn region(&self, verts: &[Vector3<f32>], faces: &[[u32; 3]], seed: usize) -> (Vec<u32>, Vec<u32>) {
        if seed >= self.patch_of.len() {
            return (Vec::new(), Vec::new());
        }
        let p = self.patch_of[seed];
        let group = if self.is_face[p as usize] {
            self.plane_group(verts, faces, p)
        } else {
            self.smooth_group(p)
        };
        let mut out: Vec<u32> = group.iter().flat_map(|&q| self.faces_of(q)).copied().collect();
        out.sort_unstable();
        (out, group)
    }

    /// Gekrümmte Fläche: über glatte Kanten, ohne angrenzende Ebenen.
    fn smooth_group(&self, p: u32) -> Vec<u32> {
        let mut seen = vec![false; self.patches.len()];
        seen[p as usize] = true;
        let mut stack = vec![p];
        let mut out = Vec::new();
        while let Some(q) = stack.pop() {
            out.push(q);
            let q = q as usize;
            for &r in &self.adj[self.adj_start[q] as usize..self.adj_start[q + 1] as usize] {
                if !seen[r as usize] && !self.is_face[r as usize] {
                    seen[r as usize] = true;
                    stack.push(r);
                }
            }
        }
        out
    }

    /// Ebene Fläche: alle Teilflächen derselben Ebene, die über Ecken zusammenhängen oder in der
    /// Außenkontur der umgebenden Teilfläche liegen.
    fn plane_group(&self, verts: &[Vector3<f32>], faces: &[[u32; 3]], p: u32) -> Vec<u32> {
        let base = self.patches[p as usize];
        let cos = PLANE_DEG.to_radians().cos();
        let cands: Vec<u32> = (0..self.patches.len() as u32)
            .filter(|&q| {
                let other = &self.patches[q as usize];
                q == p
                    || (self.is_face[q as usize]
                        && other.area > 0.0
                        && other.normal.dot(&base.normal) >= cos
                        && base.normal.dot(&(other.point - base.point)).abs() <= self.tol)
            })
            .collect();
        if cands.len() == 1 {
            return cands;
        }

        // über gemeinsame Ecken verbundene Gruppen
        let mut uf = UnionFind::new(cands.len());
        let mut owner: HashMap<u32, usize> = HashMap::new();
        for (i, &q) in cands.iter().enumerate() {
            for &f in self.faces_of(q) {
                for &v in &faces[f as usize] {
                    match owner.entry(self.canon[v as usize]) {
                        Entry::Occupied(e) => uf.union(i, *e.get()),
                        Entry::Vacant(e) => {
                            e.insert(i);
                        }
                    }
                }
            }
        }
        let mut groups: HashMap<usize, Vec<u32>> = HashMap::new();
        for (i, &q) in cands.iter().enumerate() {
            groups.entry(uf.find(i)).or_default().push(q);
        }
        let seed_root = uf.find(cands.iter().position(|&q| q == p).unwrap());
        if groups.len() == 1 {
            return groups.remove(&seed_root).unwrap();
        }

        // Inseln: Gruppen innerhalb der Außenkontur einer anderen Gruppe gehören dazu
        let axis = Vector3::ith_axis(base.normal.map(f64::abs).imin()).into_inner();
        let u = base.normal.cross(&axis).normalize();
        let v = base.normal.cross(&u);
        let flat = |x: Vector3<f64>| Vector2::new(x.dot(&u), x.dot(&v));
        let groups: Vec<(usize, Vec<u32>)> = groups.into_iter().collect();
        let shapes: Vec<Shape> = groups
            .iter()
            .map(|(_, qs)| Shape::new(self, verts, faces, qs, &flat))
            .collect();
        let seed = groups.iter().position(|(root, _)| *root == seed_root).unwrap();
        let outer = (0..shapes.len())
            .filter(|&i| i == seed || shapes[i].contains(shapes[seed].sample))
            .max_by(|&a, &b| shapes[a].area.total_cmp(&shapes[b].area))
            .unwrap_or(seed);
        (0..shapes.len())
            .filter(|&i| i == outer || i == seed || shapes[outer].contains(shapes[i].sample))
            .flat_map(|i| groups[i].1.iter().copied())
            .collect()
    }

}

/// Außenkonturen (positiv umlaufende Randschleifen) einer Gruppe in der Ebene.
struct Shape {
    loops: Vec<Vec<Vector2<f64>>>,
    area: f64,
    /// Punkt im Innern (Schwerpunkt des größten Dreiecks)
    sample: Vector2<f64>,
}

impl Shape {
    fn new(
        topo: &Topology,
        verts: &[Vector3<f32>],
        faces: &[[u32; 3]],
        patches: &[u32],
        flat: &impl Fn(Vector3<f64>) -> Vector2<f64>,
    ) -> Self {
        let pos = |i: u32| flat(verts[i as usize].cast::<f64>());
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        let mut at: HashMap<u32, u32> = HashMap::new();
        let mut best = (f64::MIN, Vector2::zeros());
        for &q in patches {
            for &f in topo.faces_of(q) {
                let face = faces[f as usize];
                if topo.areas[f as usize] > best.0 {
                    best = (topo.areas[f as usize], (pos(face[0]) + pos(face[1]) + pos(face[2])) / 3.0);
                }
                for e in 0..3 {
                    let (a, b) = (face[e], face[(e + 1) % 3]);
                    let (ca, cb) = (topo.canon[a as usize], topo.canon[b as usize]);
                    if ca == cb {
                        continue;
                    }
                    at.insert(ca, a);
                    at.insert(cb, b);
                    // gegenläufige Kante hebt sich auf: übrig bleibt der Rand
                    match edges.get_mut(&(cb, ca)) {
                        Some(n) if *n > 0 => *n -= 1,
                        _ => *edges.entry((ca, cb)).or_insert(0) += 1,
                    }
                }
            }
        }
        let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&(a, b), &n) in &edges {
            for _ in 0..n {
                next.entry(a).or_default().push(b);
            }
        }
        let mut loops = Vec::new();
        let mut area = 0.0;
        let starts: Vec<u32> = next.keys().copied().collect();
        for start in starts {
            while let Some(first) = next.get_mut(&start).and_then(Vec::pop) {
                let mut ring = vec![start];
                let mut cur = first;
                while cur != start {
                    ring.push(cur);
                    match next.get_mut(&cur).and_then(Vec::pop) {
                        Some(n) => cur = n,
                        None => break,
                    }
                }
                if cur != start {
                    continue; // offene Kette (kaputtes Netz)
                }
                let pts: Vec<Vector2<f64>> = ring.iter().map(|c| pos(at[c])).collect();
                let a = signed_area(&pts);
                if a > 0.0 {
                    area += a;
                    loops.push(pts);
                }
            }
        }
        Self { loops, area, sample: best.1 }
    }

    /// Liegt `x` innerhalb einer Außenkontur (Löcher zählen als innen)?
    fn contains(&self, x: Vector2<f64>) -> bool {
        self.loops.iter().any(|ring| winding(ring, x) != 0)
    }
}

fn signed_area(pts: &[Vector2<f64>]) -> f64 {
    let n = pts.len();
    (0..n).map(|i| pts[i].perp(&pts[(i + 1) % n])).sum::<f64>() / 2.0
}

fn winding(pts: &[Vector2<f64>], x: Vector2<f64>) -> i32 {
    let n = pts.len();
    let mut w = 0;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let side = (b - a).perp(&(x - a));
        if a.y <= x.y {
            if b.y > x.y && side > 0.0 {
                w += 1;
            }
        } else if b.y <= x.y && side < 0.0 {
            w -= 1;
        }
    }
    w
}

struct UnionFind(Vec<usize>);

impl UnionFind {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// Gemeinsame Nummer je Ecke für alle Ecken, die höchstens `eps` voneinander entfernt liegen.
fn weld(verts: &[Vector3<f32>], eps: f64) -> Vec<u32> {
    let mut exact: HashMap<[u32; 3], u32> = HashMap::with_capacity(verts.len());
    let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    let mut reps: Vec<Vector3<f64>> = Vec::new();
    let cell = |x: &Vector3<f64>| [x.x, x.y, x.z].map(|c| (c / eps).floor() as i64);
    verts
        .iter()
        .map(|v| {
            let bits = [v.x, v.y, v.z].map(|c| (c + 0.0).to_bits());
            if let Some(&id) = exact.get(&bits) {
                return id;
            }
            let x = v.cast::<f64>();
            let [cx, cy, cz] = cell(&x);
            let mut found = None;
            'search: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        for &id in grid.get(&[cx + dx, cy + dy, cz + dz]).into_iter().flatten() {
                            if (reps[id as usize] - x).norm() <= eps {
                                found = Some(id);
                                break 'search;
                            }
                        }
                    }
                }
            }
            let id = found.unwrap_or_else(|| {
                let id = reps.len() as u32;
                reps.push(x);
                grid.entry([cx, cy, cz]).or_default().push(id);
                id
            });
            exact.insert(bits, id);
            id
        })
        .collect()
}

/// Nachbardreiecke je Dreieck über die drei Kanten (`NONE` = keiner, z. B. offene Kante).
fn pair_edges(canon: &[u32], faces: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut neighbors = vec![[NONE; 3]; faces.len()];
    let mut open: HashMap<(u32, u32), (u32, usize)> = HashMap::with_capacity(faces.len() * 3 / 2);
    for (f, face) in faces.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (canon[face[e] as usize], canon[face[(e + 1) % 3] as usize]);
            if a == b {
                continue;
            }
            let key = (a.min(b), a.max(b));
            match open.remove(&key) {
                Some((g, ge)) => {
                    neighbors[f][e] = g;
                    neighbors[g as usize][ge] = f as u32;
                }
                None => {
                    open.insert(key, (f as u32, e));
                }
            }
        }
    }
    neighbors
}

/// Mittlere Normale (flächengewichtet, mit Transformation des Modells) und Fläche in mm².
pub fn mean_normal(mesh: &Mesh, faces: &[u32]) -> (Vector3<f32>, f32) {
    let mut sum = Vector3::zeros();
    for &f in faces {
        if (f as usize) < mesh.face_count() {
            let [a, b, c] = mesh.face_verts(f as usize);
            sum += (b - a).cross(&(c - a));
        }
    }
    let area: f32 = faces
        .iter()
        .filter(|&&f| (f as usize) < mesh.face_count())
        .map(|&f| {
            let [a, b, c] = mesh.face_verts(f as usize);
            (b - a).cross(&(c - a)).norm() / 2.0
        })
        .sum();
    (sum.try_normalize(1e-12).unwrap_or_else(Vector3::zeros), area)
}

/// Richtung einer Fläche in Alltagsbegriffen (Z oben, vorne = −Y wie die Frontansicht).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
}

impl Side {
    pub fn of(n: &Vector3<f32>) -> Self {
        let a = n.map(f32::abs);
        if a.z >= a.x && a.z >= a.y {
            if n.z >= 0.0 { Side::Top } else { Side::Bottom }
        } else if a.y >= a.x {
            if n.y <= 0.0 { Side::Front } else { Side::Back }
        } else if n.x >= 0.0 {
            Side::Right
        } else {
            Side::Left
        }
    }

    pub fn label(self) -> &'static str {
        let de = language() == Language::German;
        match (self, de) {
            (Side::Top, true) => "oben",
            (Side::Bottom, true) => "unten",
            (Side::Front, true) => "vorne",
            (Side::Back, true) => "hinten",
            (Side::Left, true) => "links",
            (Side::Right, true) => "rechts",
            (Side::Top, false) => "top",
            (Side::Bottom, false) => "bottom",
            (Side::Front, false) => "front",
            (Side::Back, false) => "back",
            (Side::Left, false) => "left",
            (Side::Right, false) => "right",
        }
    }
}

/// Richtungen der Regionen eines Modells (mit dessen aktueller Lage).
pub fn sides(mesh: &Mesh, regions: &[Vec<u32>]) -> Vec<Side> {
    regions.iter().map(|r| Side::of(&mean_normal(mesh, r).0)).collect()
}

/// „2 Sichtflächen gewählt (vorne, oben)“ – Richtungen ohne Wiederholung.
pub fn summary(sides: &[Side]) -> String {
    let mut labels: Vec<&str> = Vec::new();
    for s in sides {
        if !labels.contains(&s.label()) {
            labels.push(s.label());
        }
    }
    let list = labels.join(", ");
    match (language() == Language::German, sides.len()) {
        (true, 0) => "Keine Sichtflächen gewählt".into(),
        (true, 1) => format!("1 Sichtfläche gewählt ({list})"),
        (true, n) => format!("{n} Sichtflächen gewählt ({list})"),
        (false, 0) => "No visible faces selected".into(),
        (false, 1) => format!("1 visible face selected ({list})"),
        (false, n) => format!("{n} visible faces selected ({list})"),
    }
}

/// Sortierte, zusammengefasste Bereiche `[start, end)` für den Shader.
pub fn ranges(regions: &[Vec<u32>]) -> Vec<[u32; 2]> {
    let mut faces: Vec<u32> = regions.iter().flatten().copied().collect();
    faces.sort_unstable();
    faces.dedup();
    spans(&faces)
}

/// Bereiche `[start, end)` aus sortierten Dreiecks-Indizes ohne Duplikate.
fn spans(faces: &[u32]) -> Vec<[u32; 2]> {
    let mut out: Vec<[u32; 2]> = Vec::new();
    for &f in faces {
        match out.last_mut() {
            Some(r) if r[1] == f => r[1] += 1,
            _ => out.push([f, f + 1]),
        }
    }
    out
}

/// Laufender Wahlmodus („Klicke auf die Flächen …“) für ein Modell.
pub struct FacePick {
    pub model: ModelId,
    pub regions: Vec<Vec<u32>>,
    /// Chat-Block „Sichtflächen wählen“, aus dem der Modus gestartet wurde
    pub tip: Option<usize>,
    topology: Option<(MeshId, Arc<Topology>)>,
    /// berechnete Flächen je Teilfläche (jede Teilfläche einer Fläche ergibt dieselbe)
    cache: HashMap<u32, Arc<Vec<u32>>>,
    /// Bereiche der markierten Flächen für den Shader
    marked: Vec<[u32; 2]>,
    /// Fläche unter dem Zeiger: Dreieck, Fläche, Bereiche für den Shader
    hover: Option<(u32, Arc<Vec<u32>>, Vec<[u32; 2]>)>,
}

impl FacePick {
    pub fn new(model: ModelId, regions: Vec<Vec<u32>>, tip: Option<usize>) -> Self {
        let marked = ranges(&regions);
        Self { model, regions, tip, topology: None, cache: HashMap::new(), marked, hover: None }
    }

    /// Fläche, die ein Klick auf Dreieck `face` markieren würde (zwischengespeichert).
    pub fn region(&mut self, mesh: &Mesh, face: u32) -> Arc<Vec<u32>> {
        let topology = match &self.topology {
            Some((id, topo)) if *id == mesh.mesh_id() => topo.clone(),
            _ => {
                let topo = Arc::new(Topology::build(mesh.vertices(), mesh.faces()));
                self.topology = Some((mesh.mesh_id(), topo.clone()));
                self.cache.clear();
                topo
            }
        };
        let Some(&patch) = topology.patch_of.get(face as usize) else {
            return Arc::default();
        };
        if let Some(region) = self.cache.get(&patch) {
            return region.clone();
        }
        let (faces, patches) = topology.region(mesh.vertices(), mesh.faces(), face as usize);
        let region = Arc::new(faces);
        for q in patches {
            self.cache.insert(q, region.clone());
        }
        region
    }

    /// Klick auf Dreieck `face`: hebt die Region auf, die es enthält, sonst markiert es die
    /// Fläche darum.
    pub fn toggle(&mut self, mesh: &Mesh, face: u32) {
        if let Some(i) = self.regions.iter().position(|r| r.binary_search(&face).is_ok()) {
            self.regions.remove(i);
        } else {
            let region = self.region(mesh, face);
            if !region.is_empty() {
                self.regions.push(region.to_vec());
            }
        }
        self.marked = ranges(&self.regions);
    }

    /// Zeiger über Dreieck `face` (bzw. nicht über dem Modell): Vorschau der Fläche. Rechnet nur,
    /// wenn der Zeiger eine noch nicht berechnete Fläche erreicht.
    pub fn set_hover(&mut self, mesh: &Mesh, face: Option<u32>) {
        let Some(face) = face.filter(|&f| (f as usize) < mesh.face_count()) else {
            self.hover = None;
            return;
        };
        match &mut self.hover {
            Some((f, _, _)) if *f == face => {}
            Some((f, region, _)) if region.binary_search(&face).is_ok() => *f = face,
            _ => {
                let region = self.region(mesh, face);
                let spans = spans(&region);
                self.hover = Some((face, region, spans));
            }
        }
    }

    /// Bereiche der markierten Flächen für den Shader.
    pub fn marked_ranges(&self) -> &[[u32; 2]] {
        &self.marked
    }

    /// Bereiche der Fläche unter dem Zeiger für den Shader.
    pub fn hover_ranges(&self) -> &[[u32; 2]] {
        self.hover.as_ref().map_or(&[], |h| &h.2)
    }
}

/// Farben der Sichtflächen-Markierung für ein Modell (sRGB): eine Kontrastfarbe, die sich in
/// Helligkeit und Farbton deutlich von der Modellfarbe abhebt, und ein zweiter Ton für die
/// Schraffur (dunkler bei hellen, heller bei dunklen Kontrastfarben).
pub fn mark_colors(model: LinearRgb<f32>) -> (Vector3<f32>, Vector3<f32>) {
    const CANDIDATES: [[f32; 3]; 5] = [
        [0.95, 0.15, 0.65], // Magenta
        [0.00, 0.75, 0.95], // Türkis
        [1.00, 0.55, 0.05], // Orange
        [0.55, 0.90, 0.10], // Gelbgrün
        [0.45, 0.25, 0.95], // Violett
    ];
    let lab = |c: LinearRgb<f32>| OkLab::from_linear_srgb(c);
    let m = lab(LinearRgb::new(model.r.clamp(0.0, 1.0), model.g.clamp(0.0, 1.0), model.b.clamp(0.0, 1.0)));
    let distance = |c: &[f32; 3]| {
        let k = lab(SRgb::new(c[0], c[1], c[2]).to_linear_rgb());
        (1.5 * (k.l - m.l)).powi(2) + (k.a - m.a).powi(2) + (k.b - m.b).powi(2)
    };
    let best = CANDIDATES.iter().max_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap();
    let mark = Vector3::from(*best);
    let l = |c: Vector3<f32>| lab(SRgb::new(c.x, c.y, c.z).to_linear_rgb()).l;
    let (dark, light) = (mark * 0.3, mark + (Vector3::repeat(1.0) - mark) * 0.7);
    let alt = if l(mark) - l(dark) >= l(light) - l(mark) { dark } else { light };
    (mark, alt)
}

/// Bereinigt geladene bzw. empfangene Regionen: sortiert, ohne Duplikate, nur gültige Indizes.
pub fn sanitize(regions: Vec<Vec<u32>>, face_count: usize) -> Vec<Vec<u32>> {
    regions
        .into_iter()
        .map(|mut r| {
            r.retain(|&f| (f as usize) < face_count);
            r.sort_unstable();
            r.dedup();
            r
        })
        .filter(|r| !r.is_empty())
        .collect()
}

/// Regionen als Bytes für die Projektdatei: je Modell `index, n_regionen, (n, dreiecke…)…`.
pub fn encode(models: &[(u32, &[Vec<u32>])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |x: u32| out.extend_from_slice(&x.to_be_bytes());
    for (index, regions) in models {
        put(*index);
        put(regions.len() as u32);
        for r in regions.iter() {
            put(r.len() as u32);
            r.iter().for_each(|&f| put(f));
        }
    }
    out
}

/// Gegenstück zu [`encode`]; unvollständige Daten werden verworfen.
pub fn decode(bytes: &[u8]) -> Vec<(u32, Vec<Vec<u32>>)> {
    let mut words = bytes.chunks_exact(4).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]));
    let mut out = Vec::new();
    'models: while let (Some(index), Some(count)) = (words.next(), words.next()) {
        let mut regions = Vec::new();
        for _ in 0..count {
            let Some(n) = words.next() else { break 'models };
            let region: Vec<u32> = words.by_ref().take(n as usize).collect();
            if region.len() != n as usize {
                break 'models;
            }
            regions.push(region);
        }
        out.push((index, regions));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// Würfel 10 mm wie aus einer STL: jedes Dreieck mit eigenen Ecken (nicht verschweißt).
    fn cube() -> (Vec<Vector3<f32>>, Vec<[u32; 3]>) {
        let c = |x: f32, y: f32, z: f32| Vector3::new(x, y, z) * 10.0;
        let p = [
            c(0., 0., 0.), c(1., 0., 0.), c(1., 1., 0.), c(0., 1., 0.),
            c(0., 0., 1.), c(1., 0., 1.), c(1., 1., 1.), c(0., 1., 1.),
        ];
        let tris = [
            [0, 2, 1], [0, 3, 2], // unten
            [4, 5, 6], [4, 6, 7], // oben
            [0, 1, 5], [0, 5, 4], // vorne (−Y)
            [1, 2, 6], [1, 6, 5], // rechts
            [2, 3, 7], [2, 7, 6], // hinten
            [3, 0, 4], [3, 4, 7], // links
        ];
        let verts = tris.iter().flat_map(|t| t.map(|i| p[i])).collect();
        let faces = (0..tris.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        (verts, faces)
    }

    /// Geschlossener Zylinder r = 10, h = 20 mit `seg` Segmenten (verschweißt).
    fn cylinder(seg: u32) -> (Vec<Vector3<f32>>, Vec<[u32; 3]>) {
        let mut v = Vec::new();
        for z in [0.0, 20.0] {
            for i in 0..seg {
                let a = i as f32 / seg as f32 * TAU;
                v.push(Vector3::new(10.0 * a.cos(), 10.0 * a.sin(), z));
            }
        }
        v.push(Vector3::new(0.0, 0.0, 0.0));
        v.push(Vector3::new(0.0, 0.0, 20.0));
        let (cb, ct) = (2 * seg, 2 * seg + 1);
        let mut f = Vec::new();
        for i in 0..seg {
            let j = (i + 1) % seg;
            f.push([i, j, seg + j]);
            f.push([i, seg + j, seg + i]);
            f.push([cb, j, i]);
            f.push([ct, seg + i, seg + j]);
        }
        (v, f)
    }

    fn region(v: &[Vector3<f32>], f: &[[u32; 3]], seed: usize) -> Vec<u32> {
        Topology::build(v, f).region(v, f, seed).0
    }

    #[test]
    fn cube_side_is_two_triangles() {
        let (v, f) = cube();
        let topo = Topology::build(&v, &f);
        for seed in 0..12 {
            let r = topo.region(&v, &f, seed).0;
            let pair = (seed / 2 * 2) as u32;
            assert_eq!(r, vec![pair, pair + 1], "Klick auf Dreieck {seed}");
        }
    }

    #[test]
    fn cylinder_mantle_is_one_smooth_face() {
        let (v, f) = cylinder(32); // 11,25° je Segment
        let r = region(&v, &f, 0);
        assert_eq!(r.len(), 64, "ganzer Mantel, ohne Deckel");
        assert!(r.iter().all(|&i| i % 4 < 2));
        // Deckel oben: eine ebene Fläche aus 32 Dreiecken
        assert_eq!(region(&v, &f, 3).len(), 32);
        // grob facettiert (8 Segmente = 45°): nur das angeklickte Segment
        let (v, f) = cylinder(8);
        assert_eq!(region(&v, &f, 0), vec![0, 1]);
    }

    /// Dreiecke aus Eckpunkten wie in einer STL: jedes mit eigenen Ecken.
    fn soup(tris: &[[[f32; 3]; 3]]) -> (Vec<Vector3<f32>>, Vec<[u32; 3]>) {
        let verts = tris.iter().flatten().map(|p| Vector3::from(*p)).collect();
        let faces = (0..tris.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        (verts, faces)
    }

    /// Viereck a-b-c-d als zwei Dreiecke, so gedreht, dass die Normale zu `up` zeigt.
    fn quad(out: &mut Vec<[[f32; 3]; 3]>, q: [[f32; 3]; 4], up: [f32; 3]) {
        let [a, b, c, d] = q.map(Vector3::from);
        let flip = (b - a).cross(&(c - a)).dot(&Vector3::from(up)) < 0.0;
        for t in [[a, b, c], [a, c, d]] {
            let t = if flip { [t[0], t[2], t[1]] } else { t };
            out.push(t.map(|p| [p.x, p.y, p.z]));
        }
    }

    #[test]
    fn stl_rectangle_with_t_junctions_is_one_face() {
        // 20 × 10 mm in z = 0: links zwei Dreiecke, rechts ein Fächer um (10, 5) – T-Stoß an der
        // Mittelkante; dazu ein langes, dünnes Dreieck und eine leicht verrauschte Ecke
        let e = 2e-5;
        let tris = [
            [[0., 0., 0.], [10., 0., 0.], [10., 10., 0.]],
            [[0., 0., 0.], [10., 10., 0.], [0., 10., 0.]],
            [[10., 0., 0.], [20., 0., 0.], [10., 5., 0.]],
            [[20., 0., 0.], [20., 9.9, 0.], [10., 5., 0.]],
            [[20., 9.9, 0.], [20., 10., 0.], [10., 5., 0.]],
            [[20., 10., 0.], [10. + e, 10., 0.], [10., 5., 0.]],
        ];
        let (v, f) = soup(&tris);
        for seed in 0..f.len() {
            assert_eq!(region(&v, &f, seed), (0..6).collect::<Vec<u32>>(), "Klick auf {seed}");
        }
    }

    /// Platte 30 × 30 (Oberseite z = 2) mit umlaufender Nut (1 mm tief) um eine Insel 12…18.
    fn engraved_plate() -> (Vec<Vector3<f32>>, Vec<[u32; 3]>, usize, usize) {
        let mut t = Vec::new();
        let up = [0., 0., 1.];
        // Rahmen um ein Loch [lo, hi]² in der Fläche [olo, ohi]² auf Höhe z
        let frame = |t: &mut Vec<_>, (olo, ohi): (f32, f32), (lo, hi): (f32, f32), z: f32| {
            quad(t, [[olo, olo, z], [ohi, olo, z], [hi, lo, z], [lo, lo, z]], up);
            quad(t, [[ohi, olo, z], [ohi, ohi, z], [hi, hi, z], [hi, lo, z]], up);
            quad(t, [[ohi, ohi, z], [olo, ohi, z], [lo, hi, z], [hi, hi, z]], up);
            quad(t, [[olo, ohi, z], [olo, olo, z], [lo, lo, z], [lo, hi, z]], up);
        };
        frame(&mut t, (0., 30.), (10., 20.), 2.);
        let outer = t.len();
        // Nut: Boden z = 1 und Wände
        frame(&mut t, (10., 20.), (12., 18.), 1.);
        for (lo, hi, inward) in [(10f32, 20f32, 1f32), (12., 18., -1.)] {
            let w = |x0: f32, y0: f32, x1: f32, y1: f32, n: [f32; 3]| {
                [[[x0, y0, 1.], [x1, y1, 1.], [x1, y1, 2.], [x0, y0, 2.]], [n; 4]]
            };
            for [q, n] in [
                w(lo, lo, hi, lo, [0., inward, 0.]),
                w(hi, lo, hi, hi, [-inward, 0., 0.]),
                w(hi, hi, lo, hi, [0., -inward, 0.]),
                w(lo, hi, lo, lo, [inward, 0., 0.]),
            ] {
                quad(&mut t, q, n[0]);
            }
        }
        let island = t.len();
        quad(&mut t, [[12., 12., 2.], [18., 12., 2.], [18., 18., 2.], [12., 18., 2.]], up);
        let (v, f) = soup(&t);
        (v, f, outer, island)
    }

    #[test]
    fn engraving_island_belongs_to_the_plane() {
        let (v, f, outer, island) = engraved_plate();
        let mut want: Vec<u32> = (0..outer as u32).collect();
        want.extend([island as u32, island as u32 + 1]);
        assert_eq!(region(&v, &f, 0), want, "Klick auf die Platte");
        assert_eq!(region(&v, &f, island), want, "Klick auf die Insel");
        // Nutboden: eigene Ebene
        assert_eq!(region(&v, &f, outer), (outer as u32..outer as u32 + 8).collect::<Vec<_>>());
    }

    #[test]
    fn plane_stops_at_fillet() {
        // Boden 10 × 20, Rundung r = 2 in 8 Schritten (11,25°), Wand 10 hoch – ausgezogen in y
        let mut profile = vec![[0f32, 0.], [10., 0.]];
        for i in 1..=8 {
            let a = (i as f32 * 11.25).to_radians();
            profile.push([10. + 2. * a.sin(), 2. - 2. * a.cos()]);
        }
        profile.push([12., 12.]);
        let mut t = Vec::new();
        for s in profile.windows(2) {
            let ([x0, z0], [x1, z1]) = (s[0], s[1]);
            let n = [-(z1 - z0), 0., x1 - x0];
            quad(&mut t, [[x0, 0., z0], [x1, 0., z1], [x1, 20., z1], [x0, 20., z0]], n);
        }
        let (v, f) = soup(&t);
        assert_eq!(region(&v, &f, 0), vec![0, 1], "Boden ohne Rundung");
        assert_eq!(region(&v, &f, 19), vec![18, 19], "Wand ohne Rundung");
        assert_eq!(region(&v, &f, 5), (2..18).collect::<Vec<u32>>(), "nur die Rundung");
    }

    #[test]
    fn hover_preview_is_cached() {
        let (v, f, outer, island) = engraved_plate();
        let mesh = Mesh::new(v, f);
        let mut pick = FacePick::new(ModelId::new(), Vec::new(), None);
        pick.set_hover(&mesh, Some(0));
        let first = pick.hover.as_ref().unwrap().1.clone();
        pick.set_hover(&mesh, Some(island as u32));
        assert!(Arc::ptr_eq(&first, &pick.hover.as_ref().unwrap().1), "gleiche Fläche: kein Neuberechnen");
        assert_eq!(pick.hover_ranges(), &[[0, outer as u32], [island as u32, island as u32 + 2]]);
        pick.set_hover(&mesh, None);
        assert!(pick.hover_ranges().is_empty());
        pick.toggle(&mesh, 3);
        assert_eq!(pick.marked_ranges(), &[[0, outer as u32], [island as u32, island as u32 + 2]]);
    }

    #[test]
    fn mark_color_contrasts_with_model() {
        for c in [[1., 1., 1.], [0., 0., 0.], [0.5, 0.5, 0.5], [0.0, 0.5, 0.8], [0.9, 0.05, 0.4], [1.0, 0.3, 0.0]] {
            let model = LinearRgb::new(c[0], c[1], c[2]);
            let (mark, alt) = mark_colors(model);
            let lab = |v: Vector3<f32>| OkLab::from_linear_srgb(SRgb::new(v.x, v.y, v.z).to_linear_rgb());
            let (m, k, a) = (OkLab::from_linear_srgb(model), lab(mark), lab(alt));
            let d = ((k.l - m.l).powi(2) + (k.a - m.a).powi(2) + (k.b - m.b).powi(2)).sqrt();
            assert!(d > 0.2, "Modell {c:?}: Abstand {d}");
            assert!((k.l - a.l).abs() > 0.2, "Schraffur sichtbar bei {c:?}");
        }
    }

    #[test]
    fn toggle_and_labels() {
        let (v, f) = cube();
        let mesh = Mesh::new(v, f);
        let mut pick = FacePick::new(ModelId::new(), Vec::new(), None);
        pick.toggle(&mesh, 5); // vorne
        pick.toggle(&mesh, 2); // oben
        assert_eq!(pick.regions, vec![vec![4, 5], vec![2, 3]]);
        let s = sides(&mesh, &pick.regions);
        assert_eq!(s, vec![Side::Front, Side::Top]);
        let (n, area) = mean_normal(&mesh, &pick.regions[0]);
        assert!((n - Vector3::new(0.0, -1.0, 0.0)).norm() < 1e-5 && (area - 100.0).abs() < 1e-3);
        pick.toggle(&mesh, 4); // erneuter Klick hebt auf
        assert_eq!(pick.regions, vec![vec![2, 3]]);
        assert_eq!(ranges(&[vec![4, 5], vec![2, 3], vec![9]]), vec![[2, 6], [9, 10]]);
    }

    #[test]
    fn side_names_and_summary() {
        let n = |x, y, z| Side::of(&Vector3::new(x, y, z));
        assert_eq!(n(0.1, -0.9, 0.2), Side::Front);
        assert_eq!(n(0.0, 0.8, -0.1), Side::Back);
        assert_eq!(n(-0.7, 0.1, 0.5), Side::Left);
        assert_eq!(n(0.7, 0.1, 0.5), Side::Right);
        assert_eq!(n(0.2, 0.2, 0.9), Side::Top);
        assert_eq!(n(0.0, 0.0, -1.0), Side::Bottom);
        let text = summary(&[Side::Front, Side::Top]);
        assert!(
            text == "2 Sichtflächen gewählt (vorne, oben)" || text == "2 visible faces selected (front, top)",
            "{text}"
        );
        assert!(summary(&[Side::Top, Side::Top]).ends_with("(oben)") || summary(&[Side::Top, Side::Top]).ends_with("(top)"));
    }

    #[test]
    fn encode_roundtrip() {
        let a = vec![vec![1, 2, 3], vec![7]];
        let b: Vec<Vec<u32>> = vec![vec![0]];
        let bytes = encode(&[(0, &a), (3, &b)]);
        assert_eq!(decode(&bytes), vec![(0, a), (3, b)]);
        assert!(decode(&bytes[..bytes.len() - 2]).len() == 1, "abgeschnitten: nur Vollständiges");
        assert_eq!(sanitize(vec![vec![5, 1, 1, 99], vec![100]], 10), vec![vec![1, 5]]);
    }
}
