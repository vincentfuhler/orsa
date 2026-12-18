//! ORSA: eigener Kalibrier-Testkörper für die Belichtung (Konzept Kalibrierung K2).
//!
//! Eigener Entwurf (keine Vorlage eines anderen Testmodells): 20 × 20 mm Grundfläche, 2,5 mm
//! Sockel, höchstens 6 mm hoch, flach auf der Platte und ohne Stützen druckbar. Ja/Nein-Merkmale
//! in Stufen, von oben und schräg im Foto ablesbar:
//!
//! - freistehende Stifte Ø 0,2/0,3/0,4/0,5/0,7/1,0 mm (zwei Reihen hinten rechts, 3,5 mm hoch),
//! - Sacklöcher gleicher Größen, 2 mm tief in einer Lochplatte (Boden auf dem Sockel, weit über
//!   den Bodenschichten – durchgehende Löcher an der Platte würden die Bodenschichten zumachen),
//! - ein Kamm mit Spalten 0,1–0,5 mm (Spaltbreite in X),
//! - eine Brückenreihe (Spannweiten 1/2/3 mm, 2 mm lichte Höhe) mit 1 mm Überhangzunge,
//! - erhabene und vertiefte Schrift „TOP“ in drei Größen (Strich 0,30/0,20/0,15 mm),
//! - eine große Ziffer 1–8 (Siebensegment) hinten links,
//! - eine Orientierungskerbe hinten rechts.
//!
//! Das Netz entsteht aus einem Zellgitter mit ungleichen Abständen (Linien an jeder Kante):
//! Flächen nur zwischen vollen und leeren Zellen, dazu runde Stifte und Löcher, deren Ring an die
//! Gitterpunkte des umgebenden Quadrats anschließt. Ergebnis: geschlossen, jede Kante an genau
//! zwei Dreiecken, gleich orientiert.
//!
//! Koordinaten des Körpers (auch in der Merkmal-Tabelle): mm, Ursprung = Mitte der Grundfläche
//! auf Plattenhöhe, +X rechts, +Y hinten (vom Drucker-Bediener weg), +Z oben.

use std::collections::HashMap;

use nalgebra::Vector3;
use serde::Serialize;

/// Kantenlänge der Grundfläche (mm).
pub const FOOTPRINT: f32 = 20.0;
/// Höhe des Sockels (mm).
pub const BASE: f32 = 2.5;
/// Gesamthöhe (Stiftspitzen, mm).
pub const HEIGHT: f32 = 6.0;
/// Größen der Stifte und Löcher (mm).
pub const PIN_SIZES: [f32; 6] = [0.2, 0.3, 0.4, 0.5, 0.7, 1.0];
/// Spaltbreiten des Kamms (mm).
pub const SLOT_SIZES: [f32; 5] = [0.1, 0.2, 0.3, 0.4, 0.5];
/// Spannweiten der Brücken (mm).
pub const BRIDGE_SPANS: [f32; 3] = [1.0, 2.0, 3.0];
/// Länge der Überhangzunge (mm).
pub const OVERHANG: f32 = 1.0;
/// Strichstärken (Pixelgröße) der Schrift (mm).
pub const TEXT_SIZES: [f32; 3] = [0.30, 0.20, 0.15];
/// Schrift auf dem Körper (nur Zeichen aus [`GLYPHS`]).
pub const TEXT: &str = "TOP";

/// Ecken je Kreis (Stifte, Löcher).
const SEGMENTS: usize = 32;
/// Rand um Stift bzw. Loch bis zum Quadrat, an das der Ring anschließt (mm).
const RING: f32 = 0.5;

const PIN_TOP: f32 = HEIGHT;
const HOLE_PAD: (f32, f32) = (3.6, 6.2); // y
const HOLE_TOP: f32 = 4.5;
const HOLE_Y: f32 = 4.9;
const HOLE_X: [f32; 6] = [2.3, 5.3, 8.3, 11.3, 14.3, 17.3];
const PIN_X: [f32; 3] = [11.2, 14.2, 17.2];
const PIN_Y: [f32; 2] = [17.4, 13.6]; // kleine Stifte hinten
const SLOT_Y: (f32, f32) = (7.0, 10.2);
const SLOT_TOP: f32 = 5.5;
const SLOT_X0: f32 = 0.8;
const SLOT_BLOCK: f32 = 1.2;
const BRIDGE_Y: (f32, f32) = (7.0, 8.6);
const BRIDGE_X0: f32 = 10.2;
const PILLAR: f32 = 0.6;
const DECK: (f32, f32) = (4.5, 5.0); // z
const TEXT_RAISED: (f32, f32) = (0.8, 0.8); // x, y unten links der ersten Größe
const TEXT_RAISED_TOP: f32 = BASE + 0.5;
const TEXT_PAD: [f32; 4] = [10.0, 0.6, 19.4, 3.0]; // x0, y0, x1, y1
const TEXT_PAD_TOP: f32 = BASE + 1.0;
const TEXT_DEPTH: f32 = 0.5;
const TEXT_SUNK: (f32, f32) = (10.5, 0.95);
const TEXT_GAP: f32 = 0.5;
const DIGIT: [f32; 4] = [1.2, 10.8, 7.8, 19.2]; // x0, y0, x1, y1
const DIGIT_STROKE: f32 = 1.3;
const DIGIT_TOP: f32 = BASE + 1.0;
const NOTCH: f32 = 1.2;

/// 3 × 5-Pixelschrift ohne Pixel, die sich nur über Eck berühren (sonst wäre das Netz an der
/// Stelle nicht mannigfaltig). Zeile 0 = oben.
const GLYPHS: &[(char, [&str; 5])] = &[
    ('T', ["###", ".#.", ".#.", ".#.", ".#."]),
    ('O', ["###", "#.#", "#.#", "#.#", "###"]),
    ('P', ["###", "#.#", "###", "#..", "#.."]),
];

/// Art eines Merkmals in der Tabelle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureKind {
    /// freistehender runder Stift (Nennmaß = Ø)
    Pin,
    /// rundes Sackloch von oben (Nennmaß = Ø)
    Hole,
    /// Spalt zwischen zwei Wänden (Nennmaß = Breite in X)
    Slot,
    /// Brücke zwischen zwei Pfeilern (Nennmaß = Spannweite in X)
    Bridge,
    /// frei auskragende Zunge (Nennmaß = Länge in X)
    Overhang,
    /// erhabene Schrift (Nennmaß = Strichstärke)
    TextRaised,
    /// vertiefte Schrift (Nennmaß = Strichstärke)
    TextSunk,
    /// große Nummer der Kopie (Nennmaß = Ziffernhöhe)
    Number,
    /// Orientierungskerbe (Nennmaß = Kantenlänge)
    OrientationMark,
}

/// Ein Merkmal mit Sollmaß und Lage – Grundlage für die spätere Foto-Auswertung.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Feature {
    /// feste Kennung, z. B. `pin_0.20`
    pub id: String,
    pub kind: FeatureKind,
    /// Sollmaß in mm (Bedeutung je Art, siehe [`FeatureKind`])
    pub nominal_mm: f32,
    /// Mitte der Hüllbox im Körper-Rahmen (mm)
    pub center_mm: [f32; 3],
    /// Ausdehnung der Hüllbox (mm)
    pub size_mm: [f32; 3],
}

impl Feature {
    fn new(id: String, kind: FeatureKind, nominal: f32, min: [f32; 3], max: [f32; 3]) -> Self {
        let half = FOOTPRINT / 2.0;
        let r = |x: f32| (x * 1000.0).round() / 1000.0;
        Self {
            id,
            kind,
            nominal_mm: nominal,
            center_mm: [
                r((min[0] + max[0]) / 2.0 - half),
                r((min[1] + max[1]) / 2.0 - half),
                r((min[2] + max[2]) / 2.0),
            ],
            size_mm: [r(max[0] - min[0]), r(max[1] - min[1]), r(max[2] - min[2])],
        }
    }
}

/// Merkmal-Tabelle des Testkörpers (gleich für alle Nummern).
pub fn features() -> Vec<Feature> {
    design(1).features
}

/// Fertiges Netz eines Testkörpers (Körper-Rahmen, siehe Modul).
pub struct Body {
    pub vertices: Vec<Vector3<f32>>,
    pub faces: Vec<[u32; 3]>,
}

/// Testkörper mit der Nummer `number` (1–8; sonst begrenzt) erzeugen. `Err`: der Entwurf passt
/// nicht zum Gitter (Programmfehler, von den Tests abgedeckt).
pub fn build(number: u8) -> Result<Body, String> {
    let design = design(number.clamp(1, 8));
    mesh(&design)
}

// ------------------------------------------------------------------ Entwurf

/// Mikrometer (Gitterlinien exakt vergleichbar).
type Um = i64;

fn um(mm: f32) -> Um {
    (mm as f64 * 1000.0).round() as Um
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Add,
    Sub,
}

#[derive(Clone, Copy, Debug)]
struct Cuboid {
    min: [Um; 3],
    max: [Um; 3],
}

impl Cuboid {
    fn mm(min: [f32; 3], max: [f32; 3]) -> Self {
        Self {
            min: min.map(um),
            max: max.map(um),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RoundKind {
    Pin,
    Hole,
}

/// Runder Stift bzw. rundes Sackloch mit dem Quadrat, an dessen Gitterpunkte der Ring anschließt.
#[derive(Clone, Copy, Debug)]
struct Round {
    kind: RoundKind,
    center: [f32; 2],
    diameter: f32,
    /// Quadrat (x0, y0, x1, y1)
    square: [Um; 4],
    /// Stift: Fuß (Sockeloberseite) und Spitze; Loch: Boden und Rand (Oberseite)
    z: [f32; 2],
}

impl Round {
    fn new(kind: RoundKind, center: [f32; 2], diameter: f32, z: [f32; 2]) -> Self {
        let h = diameter / 2.0 + RING;
        let square = [
            um(center[0] - h),
            um(center[1] - h),
            um(center[0] + h),
            um(center[1] + h),
        ];
        Self {
            kind,
            center,
            diameter,
            square,
            z,
        }
    }

    /// Höhe des Rings (Stift: Fuß, Loch: Rand).
    fn ring_z(&self) -> f32 {
        match self.kind {
            RoundKind::Pin => self.z[0],
            RoundKind::Hole => self.z[1],
        }
    }
}

struct Design {
    ops: Vec<(Op, Cuboid)>,
    rounds: Vec<Round>,
    features: Vec<Feature>,
}

fn design(number: u8) -> Design {
    let mut ops = Vec::new();
    let mut rounds = Vec::new();
    let mut features = Vec::new();
    let mut add = |op: Op, min: [f32; 3], max: [f32; 3]| ops.push((op, Cuboid::mm(min, max)));

    // Sockel und Orientierungskerbe hinten rechts
    add(Op::Add, [0.0, 0.0, 0.0], [FOOTPRINT, FOOTPRINT, BASE]);
    let notch = (
        [FOOTPRINT - NOTCH, FOOTPRINT - NOTCH, 0.0],
        [FOOTPRINT, FOOTPRINT, BASE],
    );
    add(Op::Sub, notch.0, notch.1);
    features.push(Feature::new(
        "orientation_notch".into(),
        FeatureKind::OrientationMark,
        NOTCH,
        notch.0,
        notch.1,
    ));

    // Stifte: zwei Reihen zu drei, die kleinen hinten
    for (i, &d) in PIN_SIZES.iter().enumerate() {
        let c = [PIN_X[i % 3], PIN_Y[i / 3]];
        rounds.push(Round::new(RoundKind::Pin, c, d, [BASE, PIN_TOP]));
        let r = d / 2.0;
        features.push(Feature::new(
            format!("pin_{d:.2}"),
            FeatureKind::Pin,
            d,
            [c[0] - r, c[1] - r, BASE],
            [c[0] + r, c[1] + r, PIN_TOP],
        ));
    }

    // Lochplatte mit Sacklöchern (Boden auf dem Sockel)
    add(
        Op::Add,
        [0.8, HOLE_PAD.0, BASE],
        [19.2, HOLE_PAD.1, HOLE_TOP],
    );
    for (&d, &x) in PIN_SIZES.iter().zip(&HOLE_X) {
        rounds.push(Round::new(
            RoundKind::Hole,
            [x, HOLE_Y],
            d,
            [BASE, HOLE_TOP],
        ));
        let r = d / 2.0;
        features.push(Feature::new(
            format!("hole_{d:.2}"),
            FeatureKind::Hole,
            d,
            [x - r, HOLE_Y - r, BASE],
            [x + r, HOLE_Y + r, HOLE_TOP],
        ));
    }

    // Kamm: Blöcke mit wachsenden Spalten
    let mut x = SLOT_X0;
    add(
        Op::Add,
        [x, SLOT_Y.0, BASE],
        [x + SLOT_BLOCK, SLOT_Y.1, SLOT_TOP],
    );
    x += SLOT_BLOCK;
    for &gap in &SLOT_SIZES {
        features.push(Feature::new(
            format!("slot_{gap:.2}"),
            FeatureKind::Slot,
            gap,
            [x, SLOT_Y.0, BASE],
            [x + gap, SLOT_Y.1, SLOT_TOP],
        ));
        x += gap;
        add(
            Op::Add,
            [x, SLOT_Y.0, BASE],
            [x + SLOT_BLOCK, SLOT_Y.1, SLOT_TOP],
        );
        x += SLOT_BLOCK;
    }

    // Brücken auf Pfeilern, am Ende eine Überhangzunge
    let mut x = BRIDGE_X0;
    add(
        Op::Add,
        [x, BRIDGE_Y.0, BASE],
        [x + PILLAR, BRIDGE_Y.1, DECK.0],
    );
    x += PILLAR;
    for &span in &BRIDGE_SPANS {
        features.push(Feature::new(
            format!("bridge_{span:.2}"),
            FeatureKind::Bridge,
            span,
            [x, BRIDGE_Y.0, DECK.0],
            [x + span, BRIDGE_Y.1, DECK.1],
        ));
        x += span;
        add(
            Op::Add,
            [x, BRIDGE_Y.0, BASE],
            [x + PILLAR, BRIDGE_Y.1, DECK.0],
        );
        x += PILLAR;
    }
    features.push(Feature::new(
        format!("overhang_{OVERHANG:.2}"),
        FeatureKind::Overhang,
        OVERHANG,
        [x, BRIDGE_Y.0, DECK.0],
        [x + OVERHANG, BRIDGE_Y.1, DECK.1],
    ));
    add(
        Op::Add,
        [BRIDGE_X0, BRIDGE_Y.0, DECK.0],
        [x + OVERHANG, BRIDGE_Y.1, DECK.1],
    );

    // Schrift: erhaben vorn links, vertieft in einem Polster vorn rechts
    let mut x = TEXT_RAISED.0;
    for &p in &TEXT_SIZES {
        let (min, max) = text(
            &mut add,
            Op::Add,
            [x, TEXT_RAISED.1],
            p,
            [BASE, TEXT_RAISED_TOP],
        );
        features.push(Feature::new(
            format!("text_raised_{p:.2}"),
            FeatureKind::TextRaised,
            p,
            min,
            max,
        ));
        x = max[0] + TEXT_GAP;
    }
    add(
        Op::Add,
        [TEXT_PAD[0], TEXT_PAD[1], BASE],
        [TEXT_PAD[2], TEXT_PAD[3], TEXT_PAD_TOP],
    );
    let mut x = TEXT_SUNK.0;
    for &p in &TEXT_SIZES {
        let (min, max) = text(
            &mut add,
            Op::Sub,
            [x, TEXT_SUNK.1],
            p,
            [TEXT_PAD_TOP - TEXT_DEPTH, TEXT_PAD_TOP],
        );
        features.push(Feature::new(
            format!("text_sunk_{p:.2}"),
            FeatureKind::TextSunk,
            p,
            min,
            max,
        ));
        x = max[0] + TEXT_GAP;
    }

    // große Nummer
    for (min, max) in digit_segments(number) {
        add(Op::Add, [min[0], min[1], BASE], [max[0], max[1], DIGIT_TOP]);
    }
    features.push(Feature::new(
        "number".into(),
        FeatureKind::Number,
        DIGIT[3] - DIGIT[1],
        [DIGIT[0], DIGIT[1], BASE],
        [DIGIT[2], DIGIT[3], DIGIT_TOP],
    ));

    Design {
        ops,
        rounds,
        features,
    }
}

/// [`TEXT`] mit Pixelgröße `p` ab `origin` (unten links) als Quader (`op`); liefert die Hüllbox.
fn text(
    add: &mut impl FnMut(Op, [f32; 3], [f32; 3]),
    op: Op,
    origin: [f32; 2],
    p: f32,
    z: [f32; 2],
) -> ([f32; 3], [f32; 3]) {
    let mut max_x = origin[0];
    for (k, ch) in TEXT.chars().enumerate() {
        let Some((_, rows)) = GLYPHS.iter().find(|(c, _)| *c == ch) else {
            continue;
        };
        for (r, row) in rows.iter().enumerate() {
            for (c, px) in row.chars().enumerate() {
                if px != '#' {
                    continue;
                }
                let col = (k * 4 + c) as f32;
                let line = (4 - r) as f32;
                let x0 = origin[0] + col * p;
                let x1 = origin[0] + (col + 1.0) * p;
                let y0 = origin[1] + line * p;
                let y1 = origin[1] + (line + 1.0) * p;
                add(op, [x0, y0, z[0]], [x1, y1, z[1]]);
                max_x = max_x.max(x1);
            }
        }
    }
    (
        [origin[0], origin[1], z[0]],
        [max_x, origin[1] + 5.0 * p, z[1]],
    )
}

/// Siebensegment-Ziffer `n` in [`DIGIT`]: Segmente als Rechtecke (min, max), die sich an den
/// Ecken voll überlappen (keine Berührung nur über Eck).
fn digit_segments(n: u8) -> Vec<([f32; 2], [f32; 2])> {
    let [x0, y0, x1, y1] = DIGIT;
    let t = DIGIT_STROKE;
    let ym = (y0 + y1) / 2.0;
    let seg = |s: char| match s {
        'a' => ([x0, y1 - t], [x1, y1]),
        'b' => ([x1 - t, ym - t / 2.0], [x1, y1]),
        'c' => ([x1 - t, y0], [x1, ym + t / 2.0]),
        'd' => ([x0, y0], [x1, y0 + t]),
        'e' => ([x0, y0], [x0 + t, ym + t / 2.0]),
        'f' => ([x0, ym - t / 2.0], [x0 + t, y1]),
        _ => ([x0, ym - t / 2.0], [x1, ym + t / 2.0]),
    };
    let on = match n {
        1 => "bc",
        2 => "abged",
        3 => "abgcd",
        4 => "fgbc",
        5 => "afgcd",
        6 => "afgecd",
        7 => "abc",
        _ => "abcdefg",
    };
    on.chars().map(seg).collect()
}

// ------------------------------------------------------------------ Netz

struct Grid {
    lines: [Vec<Um>; 3],
    solid: Vec<bool>,
}

impl Grid {
    fn cells(&self, axis: usize) -> usize {
        self.lines[axis].len() - 1
    }

    fn index(&self, c: [usize; 3]) -> usize {
        (c[2] * self.cells(1) + c[1]) * self.cells(0) + c[0]
    }

    fn solid(&self, c: [isize; 3]) -> bool {
        if (0..3).any(|a| c[a] < 0 || c[a] as usize >= self.cells(a)) {
            return false;
        }
        self.solid[self.index(c.map(|x| x as usize))]
    }

    fn line(&self, axis: usize, value: Um) -> Result<usize, String> {
        self.lines[axis]
            .binary_search(&value)
            .map_err(|_| format!("no grid line {value} µm on axis {axis}"))
    }
}

struct Builder {
    vertices: Vec<Vector3<f32>>,
    faces: Vec<[u32; 3]>,
    nodes: HashMap<[usize; 3], u32>,
}

impl Builder {
    fn node(&mut self, grid: &Grid, n: [usize; 3]) -> u32 {
        if let Some(&id) = self.nodes.get(&n) {
            return id;
        }
        let p = Vector3::new(
            grid.lines[0][n[0]],
            grid.lines[1][n[1]],
            grid.lines[2][n[2]],
        )
        .map(|v| v as f32 / 1000.0);
        let id = self.vertex(p);
        self.nodes.insert(n, id);
        id
    }

    fn vertex(&mut self, p: Vector3<f32>) -> u32 {
        self.vertices.push(p);
        (self.vertices.len() - 1) as u32
    }
}

fn mesh(design: &Design) -> Result<Body, String> {
    // Gitterlinien aus allen Quadern und den Quadraten der runden Merkmale
    let mut lines: [Vec<Um>; 3] = Default::default();
    for (_, c) in &design.ops {
        for a in 0..3 {
            lines[a].extend([c.min[a], c.max[a]]);
        }
    }
    for r in &design.rounds {
        lines[0].extend([r.square[0], r.square[2]]);
        lines[1].extend([r.square[1], r.square[3]]);
    }
    for l in &mut lines {
        l.sort_unstable();
        l.dedup();
    }
    let size: usize = (0..3).map(|a| lines[a].len() - 1).product();
    let mut grid = Grid {
        lines,
        solid: vec![false; size],
    };

    for (op, c) in &design.ops {
        let mut range = [(0, 0); 3];
        for (a, r) in range.iter_mut().enumerate() {
            *r = (grid.line(a, c.min[a])?, grid.line(a, c.max[a])?);
        }
        for k in range[2].0..range[2].1 {
            for j in range[1].0..range[1].1 {
                for i in range[0].0..range[0].1 {
                    let idx = grid.index([i, j, k]);
                    grid.solid[idx] = *op == Op::Add;
                }
            }
        }
    }

    // Oberseiten-Flächen, die ein Ring ersetzt: (Zelle x, Zelle y, Knoten z) → Merkmal
    let mut replaced: HashMap<[usize; 3], usize> = HashMap::new();
    let mut squares = Vec::new();
    for (n, r) in design.rounds.iter().enumerate() {
        let (i0, i1) = (grid.line(0, r.square[0])?, grid.line(0, r.square[2])?);
        let (j0, j1) = (grid.line(1, r.square[1])?, grid.line(1, r.square[3])?);
        let l = grid.line(2, um(r.ring_z()))?;
        let (z0, z1) = (um(r.z[0]), um(r.z[1]));
        for j in j0..j1 {
            for i in i0..i1 {
                // unter dem Ring voll, darüber leer; Loch: ganze Tiefe voll (der Hohlraum ist
                // rund und liegt im Quadrat), Stift: ganze Höhe leer
                let below = grid.solid([i as isize, j as isize, l as isize - 1]);
                let above = grid.solid([i as isize, j as isize, l as isize]);
                if !below || above {
                    return Err(format!("round feature {n}: square not on a top face"));
                }
                for k in 0..grid.cells(2) {
                    let (lo, hi) = (grid.lines[2][k], grid.lines[2][k + 1]);
                    let inside = lo < z1 && hi > z0;
                    let s = grid.solid([i as isize, j as isize, k as isize]);
                    let bad = match r.kind {
                        RoundKind::Pin => inside && s,
                        RoundKind::Hole => inside && !s,
                    };
                    if bad {
                        return Err(format!("round feature {n}: square column not clear"));
                    }
                }
                if replaced.insert([i, j, l], n).is_some() {
                    return Err(format!("round feature {n}: squares overlap"));
                }
            }
        }
        squares.push((i0, i1, j0, j1, l));
    }

    let mut b = Builder {
        vertices: Vec::new(),
        faces: Vec::new(),
        nodes: HashMap::new(),
    };

    // Flächen zwischen vollen und leeren Zellen
    for a in 0..3 {
        let (u, v) = ((a + 1) % 3, (a + 2) % 3);
        for l in 0..=grid.cells(a) {
            for cv in 0..grid.cells(v) {
                for cu in 0..grid.cells(u) {
                    let mut lo = [0isize; 3];
                    lo[a] = l as isize - 1;
                    lo[u] = cu as isize;
                    lo[v] = cv as isize;
                    let mut hi = lo;
                    hi[a] = l as isize;
                    let (s_lo, s_hi) = (grid.solid(lo), grid.solid(hi));
                    if s_lo == s_hi {
                        continue;
                    }
                    if a == 2 && s_lo && replaced.contains_key(&[cu, cv, l]) {
                        // u = x, v = y für a = z
                        continue;
                    }
                    let corner = |du: usize, dv: usize| {
                        let mut n = [0usize; 3];
                        n[a] = l;
                        n[u] = cu + du;
                        n[v] = cv + dv;
                        n
                    };
                    let mut quad = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
                    if s_hi {
                        quad.reverse(); // Normale zeigt nach −a
                    }
                    let q = quad.map(|n| b.node(&grid, n));
                    b.faces.push([q[0], q[1], q[2]]);
                    b.faces.push([q[0], q[2], q[3]]);
                }
            }
        }
    }

    // runde Merkmale
    for (r, &(i0, i1, j0, j1, l)) in design.rounds.iter().zip(&squares) {
        round(&mut b, &grid, r, (i0, i1, j0, j1, l));
    }

    Ok(Body {
        vertices: b
            .vertices
            .iter()
            .map(|p| Vector3::new(p.x - FOOTPRINT / 2.0, p.y - FOOTPRINT / 2.0, p.z))
            .collect(),
        faces: b.faces,
    })
}

/// Stift bzw. Loch: Ring zwischen den Gitterpunkten am Quadratrand und dem Kreis, Mantel,
/// Deckel (Stift) bzw. Boden (Loch).
fn round(
    b: &mut Builder,
    grid: &Grid,
    r: &Round,
    (i0, i1, j0, j1, l): (usize, usize, usize, usize, usize),
) {
    let c = r.center;
    let radius = r.diameter / 2.0;
    let ring_z = grid.lines[2][l] as f32 / 1000.0;
    let other_z = match r.kind {
        RoundKind::Pin => r.z[1],
        RoundKind::Hole => r.z[0],
    };

    // Quadratrand gegen den Uhrzeigersinn (von oben), alle Gitterpunkte darauf
    let mut outer = Vec::new();
    outer.extend((i0..i1).map(|i| [i, j0, l]));
    outer.extend((j0..j1).map(|j| [i1, j, l]));
    outer.extend((i0 + 1..=i1).rev().map(|i| [i, j1, l]));
    outer.extend((j0 + 1..=j1).rev().map(|j| [i0, j, l]));
    let angle = |p: Vector3<f32>| {
        let a = (p.y - c[1]).atan2(p.x - c[0]);
        if a < 0.0 {
            a + std::f32::consts::TAU
        } else {
            a
        }
    };
    let mut outer: Vec<(u32, f32)> = outer
        .into_iter()
        .map(|n| {
            let id = b.node(grid, n);
            (id, angle(b.vertices[id as usize]))
        })
        .collect();
    let start = (0..outer.len())
        .min_by(|&x, &y| outer[x].1.total_cmp(&outer[y].1))
        .unwrap_or(0);
    outer.rotate_left(start);

    let circle = |b: &mut Builder, z: f32| -> Vec<u32> {
        (0..SEGMENTS)
            .map(|k| {
                let t = k as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                b.vertex(Vector3::new(
                    c[0] + radius * t.cos(),
                    c[1] + radius * t.sin(),
                    z,
                ))
            })
            .collect()
    };
    let ring = circle(b, ring_z);
    let end = circle(b, other_z);

    // Ring: Zusammenführen nach Winkel (beide Ränder konvex um die Mitte)
    let tau = std::f32::consts::TAU;
    let outer_angle =
        |i: usize| outer[i % outer.len()].1 + if i >= outer.len() { tau } else { 0.0 };
    let inner_angle = |j: usize| j as f32 / SEGMENTS as f32 * tau;
    let (no, ni) = (outer.len(), SEGMENTS);
    let (mut i, mut j) = (0, 0);
    while i < no || j < ni {
        let p = outer[i % no].0;
        let q = ring[j % ni];
        if i < no && (j == ni || outer_angle(i + 1) <= inner_angle(j + 1)) {
            b.faces.push([p, outer[(i + 1) % no].0, q]);
            i += 1;
        } else {
            b.faces.push([p, ring[(j + 1) % ni], q]);
            j += 1;
        }
    }

    // Mantel: Stift nach außen, Loch nach innen
    let (bottom, top) = match r.kind {
        RoundKind::Pin => (&ring, &end),
        RoundKind::Hole => (&end, &ring),
    };
    for k in 0..ni {
        let n = (k + 1) % ni;
        let (a0, a1, b0, b1) = (bottom[k], bottom[n], top[k], top[n]);
        match r.kind {
            RoundKind::Pin => {
                b.faces.push([a0, a1, b1]);
                b.faces.push([a0, b1, b0]);
            }
            RoundKind::Hole => {
                b.faces.push([a0, b1, a1]);
                b.faces.push([a0, b0, b1]);
            }
        }
    }

    // Deckel des Stifts bzw. Boden des Lochs: beide zeigen nach oben
    let center = b.vertex(Vector3::new(c[0], c[1], other_z));
    for k in 0..ni {
        b.faces.push([center, end[k], end[(k + 1) % ni]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meshkit_mesh(body: &Body) -> meshkit::Mesh {
        meshkit::Mesh::new(body.vertices.clone(), body.faces.clone())
    }

    /// Geschlossen und mannigfaltig für jede Nummer: jede Kante an genau zwei Dreiecken,
    /// gegenläufig; keine entarteten Dreiecke; mslicers eigene Prüfung findet nichts;
    /// Volumen positiv (Normalen nach außen).
    #[test]
    fn body_is_watertight_and_manifold() {
        for n in 1..=8 {
            let body = build(n).expect("Entwurf passt zum Gitter");
            let m = meshkit_mesh(&body);
            let report = m.edge_report();
            assert!(report.watertight, "Nr. {n}: {report:?}");
            assert_eq!(
                (
                    report.boundary_edges,
                    report.non_manifold_edges,
                    report.inconsistent_edges
                ),
                (0, 0, 0),
                "Nr. {n}"
            );
            for (f, face) in body.faces.iter().enumerate() {
                assert!(
                    face[0] != face[1] && face[1] != face[2] && face[0] != face[2],
                    "Nr. {n}: Dreieck {f} entartet"
                );
                assert!(m.face_area(f) > 1e-9, "Nr. {n}: Dreieck {f} ohne Fläche");
            }
            let slicer_mesh =
                slicer::geometry::mesh::Mesh::new(body.vertices.clone(), body.faces.clone());
            assert!(
                !slicer_mesh.is_defective(common::progress::Progress::new()),
                "Nr. {n}"
            );
            assert!(m.volume() > 0.0, "Nr. {n}: Volumen {}", m.volume());
            let bounds = m.bounds();
            assert!(
                (bounds.size()[0] - FOOTPRINT).abs() < 1e-3
                    && (bounds.size()[1] - FOOTPRINT).abs() < 1e-3,
                "{bounds:?}"
            );
            assert!(
                (bounds.min[2]).abs() < 1e-6 && (bounds.max[2] - HEIGHT).abs() < 1e-3,
                "{bounds:?}"
            );
            assert!(
                body.faces.len() < 120_000,
                "Nr. {n}: {} Dreiecke",
                body.faces.len()
            );
        }
    }

    /// Volumen gegen die Summe der Teile (Ring-Triangulierung ohne Überlappung oder Lücke).
    #[test]
    fn body_volume_matches_design() {
        let body = build(8).unwrap();
        let m = meshkit_mesh(&body);
        let d = design(8);
        // Volumen aus dem Zellgitter (ohne runde Merkmale) per Abtastung der Quader-Operationen
        let mut lines: [Vec<Um>; 3] = Default::default();
        for (_, c) in &d.ops {
            for a in 0..3 {
                lines[a].extend([c.min[a], c.max[a]]);
            }
        }
        for l in &mut lines {
            l.sort_unstable();
            l.dedup();
        }
        let mut cells = 0.0f64;
        for k in 0..lines[2].len() - 1 {
            for j in 0..lines[1].len() - 1 {
                for i in 0..lines[0].len() - 1 {
                    let p = [
                        (lines[0][i] + lines[0][i + 1]) / 2,
                        (lines[1][j] + lines[1][j + 1]) / 2,
                        (lines[2][k] + lines[2][k + 1]) / 2,
                    ];
                    let mut s = false;
                    for (op, c) in &d.ops {
                        if (0..3).all(|a| c.min[a] <= p[a] && p[a] < c.max[a]) {
                            s = *op == Op::Add;
                        }
                    }
                    if s {
                        let v: f64 = [i, j, k]
                            .iter()
                            .enumerate()
                            .map(|(a, &x)| (lines[a][x + 1] - lines[a][x]) as f64 / 1000.0)
                            .product();
                        cells += v;
                    }
                }
            }
        }
        let polygon = |d: f32| {
            let r = d as f64 / 2.0;
            0.5 * SEGMENTS as f64 * r * r * (std::f64::consts::TAU / SEGMENTS as f64).sin()
        };
        let pins: f64 = d
            .rounds
            .iter()
            .filter(|r| r.kind == RoundKind::Pin)
            .map(|r| polygon(r.diameter) * (r.z[1] - r.z[0]) as f64)
            .sum();
        let holes: f64 = d
            .rounds
            .iter()
            .filter(|r| r.kind == RoundKind::Hole)
            .map(|r| polygon(r.diameter) * (r.z[1] - r.z[0]) as f64)
            .sum();
        let want = cells + pins - holes;
        assert!(
            (m.volume() as f64 - want).abs() < 1e-3 * want,
            "Netz {} mm³, Entwurf {want} mm³",
            m.volume()
        );
    }

    /// Ohne Stützen druckbar: auf der Platte keine Inseln, keine geschlossenen Hohlräume.
    #[test]
    fn body_prints_without_supports() {
        let m = meshkit_mesh(&build(8).unwrap());
        let p = analyze::AnalysisParams {
            voxel_mm: Some(0.05),
            layer_mm: Some(0.05),
            on_plate: true,
            ..Default::default()
        };
        let a = analyze::analyze(&m, [0.0; 3], &p, &Default::default());
        assert_eq!(a.islands.count, 0, "{:?}", a.islands.items);
        assert!(a.closed_cavities.is_empty(), "{:?}", a.closed_cavities);
    }

    /// Merkmal-Tabelle passt zur Geometrie: alle Größen vorhanden, eindeutige Kennungen, alles
    /// innerhalb der Grundfläche und der Höhe; Stifte stehen dort im Netz (Kreis-Ecken im
    /// passenden Abstand zur Mitte), Löcher ebenso, Spalten liegen zwischen zwei Blöcken.
    #[test]
    fn feature_table_matches_geometry() {
        let table = features();
        let count = |k: FeatureKind| table.iter().filter(|f| f.kind == k).count();
        assert_eq!(count(FeatureKind::Pin), PIN_SIZES.len());
        assert_eq!(count(FeatureKind::Hole), PIN_SIZES.len());
        assert_eq!(count(FeatureKind::Slot), SLOT_SIZES.len());
        assert_eq!(count(FeatureKind::Bridge), BRIDGE_SPANS.len());
        assert_eq!(count(FeatureKind::Overhang), 1);
        assert_eq!(count(FeatureKind::TextRaised), TEXT_SIZES.len());
        assert_eq!(count(FeatureKind::TextSunk), TEXT_SIZES.len());
        assert_eq!(count(FeatureKind::Number), 1);
        assert_eq!(count(FeatureKind::OrientationMark), 1);
        let mut ids: Vec<&str> = table.iter().map(|f| f.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), table.len(), "Kennungen eindeutig");

        let half = FOOTPRINT / 2.0;
        for f in &table {
            for a in 0..2 {
                assert!(
                    f.center_mm[a] - f.size_mm[a] / 2.0 >= -half - 1e-4
                        && f.center_mm[a] + f.size_mm[a] / 2.0 <= half + 1e-4,
                    "{f:?}"
                );
            }
            assert!(
                f.center_mm[2] - f.size_mm[2] / 2.0 >= -1e-4
                    && f.center_mm[2] + f.size_mm[2] / 2.0 <= HEIGHT + 1e-4,
                "{f:?}"
            );
            assert!(f.nominal_mm > 0.0, "{f:?}");
        }
        // keine zwei Merkmale (außer Schrift im eigenen Polster und Brücke/Überhang am Deck)
        // überdecken sich in der Draufsicht
        let footprint = |f: &Feature| {
            [
                f.center_mm[0] - f.size_mm[0] / 2.0,
                f.center_mm[1] - f.size_mm[1] / 2.0,
                f.center_mm[0] + f.size_mm[0] / 2.0,
                f.center_mm[1] + f.size_mm[1] / 2.0,
            ]
        };
        for (i, a) in table.iter().enumerate() {
            for b in &table[i + 1..] {
                let (p, q) = (footprint(a), footprint(b));
                let overlap = p[0] < q[2] - 1e-4
                    && q[0] < p[2] - 1e-4
                    && p[1] < q[3] - 1e-4
                    && q[1] < p[3] - 1e-4;
                assert!(!overlap, "{} überdeckt {}", a.id, b.id);
            }
        }

        let body = build(1).unwrap();
        for f in table
            .iter()
            .filter(|f| matches!(f.kind, FeatureKind::Pin | FeatureKind::Hole))
        {
            let r = f.nominal_mm / 2.0;
            let z = match f.kind {
                FeatureKind::Pin => f.center_mm[2] + f.size_mm[2] / 2.0, // Deckel
                _ => f.center_mm[2] - f.size_mm[2] / 2.0,                // Boden
            };
            let on_circle = body.vertices.iter().filter(|v| {
                let d = ((v.x - f.center_mm[0]).powi(2) + (v.y - f.center_mm[1]).powi(2)).sqrt();
                (d - r).abs() < 1e-4 && (v.z - z).abs() < 1e-4
            });
            assert_eq!(on_circle.count(), SEGMENTS, "{}: Kreis nicht im Netz", f.id);
        }
        // Spalten: links und rechts davon Block, im Spalt selbst über dem Sockel nichts
        let d = design(1);
        let solid_at = |x: f32, y: f32, z: f32| {
            let p = [um(x), um(y), um(z)];
            let mut s = false;
            for (op, c) in &d.ops {
                if (0..3).all(|a| c.min[a] <= p[a] && p[a] < c.max[a]) {
                    s = *op == Op::Add;
                }
            }
            s
        };
        for f in table.iter().filter(|f| f.kind == FeatureKind::Slot) {
            let (x, y, z) = (f.center_mm[0] + half, f.center_mm[1] + half, f.center_mm[2]);
            let w = f.nominal_mm / 2.0;
            assert!(!solid_at(x, y, z), "{}: Spalt gefüllt", f.id);
            assert!(
                solid_at(x - w - 0.05, y, z) && solid_at(x + w + 0.05, y, z),
                "{}: Wände fehlen",
                f.id
            );
            assert!((f.size_mm[0] - f.nominal_mm).abs() < 1e-4);
        }
        // JSON enthält jede Kennung
        let json = serde_json::to_string(&table).unwrap();
        assert!(
            table
                .iter()
                .all(|f| json.contains(&format!("\"{}\"", f.id)))
        );
    }

    /// Die Ziffern unterscheiden sich, Nr. 8 hat alle Segmente; die Schrift kennt jedes Zeichen.
    #[test]
    fn digits_and_glyphs() {
        let counts: Vec<usize> = (1..=8).map(|n| digit_segments(n).len()).collect();
        assert_eq!(counts, vec![2, 5, 5, 4, 5, 6, 3, 7]);
        assert!(TEXT.chars().all(|c| GLYPHS.iter().any(|(g, _)| *g == c)));
        // keine Pixel, die sich nur über Eck berühren
        for (c, rows) in GLYPHS {
            let px = |x: usize, y: usize| rows[y].as_bytes()[x] == b'#';
            for y in 0..4 {
                for x in 0..2 {
                    let diag = px(x, y) == px(x + 1, y + 1)
                        && px(x + 1, y) == px(x, y + 1)
                        && px(x, y) != px(x + 1, y);
                    assert!(!diag, "{c}: Eckberührung bei {x},{y}");
                }
            }
        }
    }
}
