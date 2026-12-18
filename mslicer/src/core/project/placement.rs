//! ORSA: neu geöffnete Modelle an einen freien Platz der Druckplatte legen (nicht in die
//! Mitte, mitten in vorhandene Modelle). Mehrere Teile einer Datei werden als Gruppe gelegt,
//! ihre Anordnung bleibt.
//!
//! Reine Logik: Platte und belegte Flächen als Rechtecke in XY (Plattenmitte = Ursprung).

use nalgebra::Vector2;

/// Abstand (mm) zu vorhandenen Modellen.
pub const GAP: f32 = 5.0;
/// Raster (mm), auf dem nach einem freien Platz gesucht wird.
const STEP: f32 = 2.0;

/// Achsparalleles Rechteck in XY (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect2 {
    pub min: Vector2<f32>,
    pub max: Vector2<f32>,
}

impl Rect2 {
    pub fn new(min: Vector2<f32>, max: Vector2<f32>) -> Self {
        Self { min, max }
    }

    pub fn size(&self) -> Vector2<f32> {
        self.max - self.min
    }

    pub fn center(&self) -> Vector2<f32> {
        (self.min + self.max) / 2.0
    }

    pub fn union(&self, other: &Self) -> Self {
        Self::new(self.min.inf(&other.min), self.max.sup(&other.max))
    }

    fn overlaps(&self, other: &Self, gap: f32) -> bool {
        self.min.x < other.max.x + gap
            && other.min.x < self.max.x + gap
            && self.min.y < other.max.y + gap
            && other.min.y < self.max.y + gap
    }
}

/// Mitte für ein Rechteck der Größe `size` auf der Platte (`half` = halbe Plattengröße), das
/// keine belegte Fläche (mit [`GAP`] Abstand) berührt – möglichst nah an der Plattenmitte, also
/// neben den vorhandenen Modellen. Ohne belegte Flächen die Mitte. `None`: kein Platz frei.
pub fn free_spot(half: Vector2<f32>, size: Vector2<f32>, occupied: &[Rect2]) -> Option<Vector2<f32>> {
    if occupied.is_empty() {
        return Some(Vector2::zeros());
    }
    let room = half - size / 2.0;
    if room.x < 0.0 || room.y < 0.0 {
        return None;
    }
    let steps = |r: f32| (r / STEP).floor() as i32;
    let (nx, ny) = (steps(room.x), steps(room.y));
    let mut best: Option<(f32, Vector2<f32>)> = None;
    for ix in -nx..=nx {
        for iy in -ny..=ny {
            let c = Vector2::new(ix as f32 * STEP, iy as f32 * STEP);
            let d = c.norm_squared();
            if best.is_some_and(|(b, _)| b <= d) {
                continue;
            }
            let rect = Rect2::new(c - size / 2.0, c + size / 2.0);
            if occupied.iter().all(|o| !rect.overlaps(o, GAP)) {
                best = Some((d, c));
            }
        }
    }
    best.map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect2 {
        Rect2::new(Vector2::new(x0, y0), Vector2::new(x1, y1))
    }

    #[test]
    fn empty_platform_uses_center() {
        assert_eq!(free_spot(Vector2::new(100.0, 60.0), Vector2::new(20.0, 20.0), &[]), Some(Vector2::zeros()));
    }

    #[test]
    fn next_to_existing_model_without_overlap() {
        let cup = rect(-20.0, -20.0, 20.0, 20.0);
        let size = Vector2::new(16.0, 16.0);
        let c = free_spot(Vector2::new(100.0, 60.0), size, &[cup]).unwrap();
        let placed = Rect2::new(c - size / 2.0, c + size / 2.0);
        assert!(!placed.overlaps(&cup, GAP - 0.01), "{placed:?}");
        // gleich daneben, nicht am Plattenrand
        assert!(c.norm() < 40.0, "{c:?}");
        assert!(placed.min.x >= -100.0 && placed.max.x <= 100.0 && placed.min.y >= -60.0 && placed.max.y <= 60.0);
    }

    #[test]
    fn full_platform_has_no_spot() {
        let all = rect(-95.0, -55.0, 95.0, 55.0);
        assert_eq!(free_spot(Vector2::new(100.0, 60.0), Vector2::new(20.0, 20.0), &[all]), None);
        assert_eq!(free_spot(Vector2::new(10.0, 10.0), Vector2::new(30.0, 5.0), &[rect(0.0, 0.0, 1.0, 1.0)]), None);
    }
}
