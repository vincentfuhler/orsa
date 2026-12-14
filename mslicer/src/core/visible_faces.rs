//! mslicer-ai: Sichtflächen („hier keine Stützennarben“) per Klick in der 3D-Ansicht.
//!
//! Ein Klick markiert eine zusammenhängende ebene bzw. glatte Fläche: ausgehend vom angeklickten
//! Dreieck wächst die Region über Nachbardreiecke (gemeinsame Kante), solange deren Normalen um
//! weniger als [`SMOOTH_DEG`] voneinander abweichen. Ein Würfel-Seitenquadrat ergibt so genau
//! seine zwei Dreiecke, ein Zylindermantel (Segmentwinkel < [`SMOOTH_DEG`]) eine Fläche.
//!
//! Gespeichert werden je Modell die Regionen als Dreiecks-Indizes ([`Model::visible_faces`],
//! Projektdatei-Abschnitt `MSAI-VISFC`). Die Indizes entsprechen der Reihenfolge der Dreiecke in
//! der STL von `export_model`, also direkt dem Netz, das der MCP-Server lädt.
//!
//! [`Model::visible_faces`]: crate::core::project::model::Model::visible_faces

use std::{collections::HashMap, sync::Arc};

use nalgebra::Vector3;
use slicer::geometry::mesh::{Mesh, MeshId};

use crate::{
    core::project::model::ModelId,
    i18n::{Language, language},
};

/// Höchste Abweichung der Normalen benachbarter Dreiecke innerhalb einer Fläche (Grad).
pub const SMOOTH_DEG: f32 = 13.0;

/// Nachbardreiecke je Dreieck über die drei Kanten (`u32::MAX` = keiner, z. B. offene Kante).
/// Ecken werden über ihre Lage (auf 0,1 µm gerundet) verbunden, damit auch nicht verschweißte
/// STL-Netze zusammenhängen.
pub struct Adjacency {
    neighbors: Vec<[u32; 3]>,
}

impl Adjacency {
    pub fn build(verts: &[Vector3<f32>], faces: &[[u32; 3]]) -> Self {
        let mut ids: HashMap<[i64; 3], u32> = HashMap::with_capacity(verts.len());
        let canon: Vec<u32> = verts
            .iter()
            .map(|v| {
                let key = [v.x, v.y, v.z].map(|x| (x as f64 * 1e4).round() as i64);
                let next = ids.len() as u32;
                *ids.entry(key).or_insert(next)
            })
            .collect();
        let mut neighbors = vec![[u32::MAX; 3]; faces.len()];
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
        Self { neighbors }
    }

    pub fn neighbors(&self, face: usize) -> impl Iterator<Item = usize> + '_ {
        self.neighbors[face]
            .iter()
            .filter(|&&n| n != u32::MAX)
            .map(|&n| n as usize)
    }
}

fn face_normal(verts: &[Vector3<f32>], face: &[u32; 3]) -> Option<Vector3<f32>> {
    let [a, b, c] = face.map(|i| verts[i as usize]);
    (b - a).cross(&(c - a)).try_normalize(1e-12)
}

/// Fläche um `seed`: Nachbarn, deren Normale um weniger als `max_deg` von der des Nachbarn
/// abweicht, über den sie erreicht wurden. Sortierte Dreiecks-Indizes.
pub fn grow_region(
    verts: &[Vector3<f32>],
    faces: &[[u32; 3]],
    adjacency: &Adjacency,
    seed: usize,
    max_deg: f32,
) -> Vec<u32> {
    if seed >= faces.len() {
        return Vec::new();
    }
    let cos = max_deg.to_radians().cos();
    let mut normals: HashMap<usize, Option<Vector3<f32>>> = HashMap::new();
    let mut normal = |f: usize| *normals.entry(f).or_insert_with(|| face_normal(verts, &faces[f]));
    let mut seen = vec![false; faces.len()];
    seen[seed] = true;
    let mut stack = vec![seed];
    let mut out = Vec::new();
    while let Some(f) = stack.pop() {
        out.push(f as u32);
        let Some(nf) = normal(f) else { continue };
        for g in adjacency.neighbors(f) {
            if seen[g] {
                continue;
            }
            if normal(g).is_some_and(|ng| ng.dot(&nf) >= cos) {
                seen[g] = true;
                stack.push(g);
            }
        }
    }
    out.sort_unstable();
    out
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
    let mut out: Vec<[u32; 2]> = Vec::new();
    for f in faces {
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
    adjacency: Option<(MeshId, Arc<Adjacency>)>,
}

impl FacePick {
    pub fn new(model: ModelId, regions: Vec<Vec<u32>>, tip: Option<usize>) -> Self {
        Self { model, regions, tip, adjacency: None }
    }

    /// Klick auf Dreieck `face`: hebt die Region auf, die es enthält, sonst markiert es die
    /// Fläche darum.
    pub fn toggle(&mut self, mesh: &Mesh, face: u32) {
        if let Some(i) = self.regions.iter().position(|r| r.binary_search(&face).is_ok()) {
            self.regions.remove(i);
            return;
        }
        let adjacency = match &self.adjacency {
            Some((id, adj)) if *id == mesh.mesh_id() => adj.clone(),
            _ => {
                let adj = Arc::new(Adjacency::build(mesh.vertices(), mesh.faces()));
                self.adjacency = Some((mesh.mesh_id(), adj.clone()));
                adj
            }
        };
        let region = grow_region(mesh.vertices(), mesh.faces(), &adjacency, face as usize, SMOOTH_DEG);
        if !region.is_empty() {
            self.regions.push(region);
        }
    }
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

    #[test]
    fn cube_side_is_two_triangles() {
        let (v, f) = cube();
        let adj = Adjacency::build(&v, &f);
        for seed in 0..12 {
            let r = grow_region(&v, &f, &adj, seed, SMOOTH_DEG);
            let pair = (seed / 2 * 2) as u32;
            assert_eq!(r, vec![pair, pair + 1], "Klick auf Dreieck {seed}");
        }
    }

    #[test]
    fn cylinder_mantle_is_one_smooth_face() {
        let (v, f) = cylinder(32); // 11,25° je Segment
        let adj = Adjacency::build(&v, &f);
        let r = grow_region(&v, &f, &adj, 0, SMOOTH_DEG);
        assert_eq!(r.len(), 64, "ganzer Mantel, ohne Deckel");
        assert!(r.iter().all(|&i| i % 4 < 2));
        // Deckel oben: eine ebene Fläche aus 32 Dreiecken
        let top = grow_region(&v, &f, &adj, 3, SMOOTH_DEG);
        assert_eq!(top.len(), 32);
        // grob facettiert (8 Segmente = 45°): nur das angeklickte Segment
        let (v, f) = cylinder(8);
        let adj = Adjacency::build(&v, &f);
        assert_eq!(grow_region(&v, &f, &adj, 0, SMOOTH_DEG), vec![0, 1]);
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
