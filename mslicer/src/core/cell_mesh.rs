//! ORSA: geschlossene Netze aus achsparallelen Quadern (Zellgitter), gemeinsam genutzt vom
//! Kalibrier-Testkörper ([`crate::core::calibration::body`]) und vom Tankreinigungs-Griff
//! ([`crate::core::tank_cleaning`]).
//!
//! Quader werden nacheinander hinzugefügt bzw. abgezogen ([`Op`]). Das Gitter hat an jeder
//! Quaderkante eine Linie (ungleiche Abstände, Mikrometer), Flächen entstehen nur zwischen vollen
//! und leeren Zellen. Ecken teilen sich die Gitterpunkte ([`Builder::node`]) – das Ergebnis ist
//! geschlossen, jede Kante an genau zwei Dreiecken, gleich orientiert (Normalen nach außen).
//! Sonderformen (runde Stifte, gerundete Wülste) ersetzen einzelne Oberseiten-Flächen und
//! schließen an die Gitterpunkte am Rand an (`skip_top` in [`Builder::box_faces`]).

use std::collections::HashMap;

use nalgebra::Vector3;

/// Mikrometer (Gitterlinien exakt vergleichbar).
pub type Um = i64;

pub fn um(mm: f32) -> Um {
    (mm as f64 * 1000.0).round() as Um
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Add,
    Sub,
}

#[derive(Clone, Copy, Debug)]
pub struct Cuboid {
    pub min: [Um; 3],
    pub max: [Um; 3],
}

impl Cuboid {
    pub fn mm(min: [f32; 3], max: [f32; 3]) -> Self {
        Self {
            min: min.map(um),
            max: max.map(um),
        }
    }
}

pub struct Grid {
    pub lines: [Vec<Um>; 3],
    solid: Vec<bool>,
}

impl Grid {
    /// Gitter aus den Kanten aller Quader `ops` und den zusätzlichen Linien `extra` (je Achse),
    /// Zellen nach den Operationen in Reihenfolge gefüllt.
    pub fn build(ops: &[(Op, Cuboid)], extra: [Vec<Um>; 3]) -> Result<Self, String> {
        let mut lines = extra;
        for (_, c) in ops {
            for (a, l) in lines.iter_mut().enumerate() {
                l.extend([c.min[a], c.max[a]]);
            }
        }
        for l in &mut lines {
            l.sort_unstable();
            l.dedup();
            if l.len() < 2 {
                return Err("empty grid".into());
            }
        }
        let size: usize = (0..3).map(|a| lines[a].len() - 1).product();
        let mut grid = Grid {
            lines,
            solid: vec![false; size],
        };
        for (op, c) in ops {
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
        Ok(grid)
    }

    pub fn cells(&self, axis: usize) -> usize {
        self.lines[axis].len() - 1
    }

    fn index(&self, c: [usize; 3]) -> usize {
        (c[2] * self.cells(1) + c[1]) * self.cells(0) + c[0]
    }

    /// Zelle voll? Außerhalb des Gitters leer.
    pub fn solid(&self, c: [isize; 3]) -> bool {
        if (0..3).any(|a| c[a] < 0 || c[a] as usize >= self.cells(a)) {
            return false;
        }
        self.solid[self.index(c.map(|x| x as usize))]
    }

    /// Index der Gitterlinie `value` auf Achse `axis`.
    pub fn line(&self, axis: usize, value: Um) -> Result<usize, String> {
        self.lines[axis]
            .binary_search(&value)
            .map_err(|_| format!("no grid line {value} µm on axis {axis}"))
    }
}

/// Netz im Aufbau: Gitterpunkte werden geteilt, freie Ecken ([`Self::vertex`]) nicht.
#[derive(Default)]
pub struct Builder {
    pub vertices: Vec<Vector3<f32>>,
    pub faces: Vec<[u32; 3]>,
    nodes: HashMap<[usize; 3], u32>,
}

impl Builder {
    /// Ecke am Gitterpunkt `n` (Linien-Indizes), je Punkt einmal angelegt.
    pub fn node(&mut self, grid: &Grid, n: [usize; 3]) -> u32 {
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

    pub fn vertex(&mut self, p: Vector3<f32>) -> u32 {
        self.vertices.push(p);
        (self.vertices.len() - 1) as u32
    }

    /// Flächen zwischen vollen und leeren Zellen (je Zellseite zwei Dreiecke, Normale zur leeren
    /// Zelle). `skip_top(x, y, l)`: Oberseite der Zelle (x, y) auf der Z-Linie `l` weglassen –
    /// dort schließt eine Sonderform an.
    pub fn box_faces(&mut self, grid: &Grid, skip_top: impl Fn([usize; 3]) -> bool) {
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
                        // u = x, v = y für a = z
                        if a == 2 && s_lo && skip_top([cu, cv, l]) {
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
                        let q = quad.map(|n| self.node(grid, n));
                        self.faces.push([q[0], q[1], q[2]]);
                        self.faces.push([q[0], q[2], q[3]]);
                    }
                }
            }
        }
    }
}
