//! ORSA: Nach dem Slicen prüfen, ob jedes gebohrte Loch in den Schichten offen geblieben ist
//! (Bedienkonzept L5). Ein Loch ist ein ausgeschnittener Zylinder – im Slice muss sein Inneres
//! leer sein. Steht dort etwas (z. B. eine Stütze im Loch oder ein anderes Modell), meldet die
//! Slice-Karte „Loch Nr. 2 ist im Slice verschlossen“.
//!
//! Geprüft werden Punkte im Inneren des Bohrkörpers (Achse und halber Radius, Abstand 0,2 mm
//! entlang der Achse) direkt in den lauflängen-codierten Schichten – ohne Bild zu dekodieren,
//! daher schnell genug für den Slice-Thread.

use std::collections::HashMap;

use common::{slice::Layer, units::Milimeter};
use holes::Hole;
use nalgebra::{Vector2, Vector3};

/// Ein Loch zum Prüfen: Modellname, Nummer in der Karte (ab 1), Loch in Weltlage.
#[derive(Clone, Debug)]
pub struct HoleRef {
    pub model: String,
    pub number: usize,
    pub hole: Hole,
}

/// Verschlossenes Loch.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedHole {
    pub model: String,
    pub number: usize,
}

/// Ergebnis der Prüfung.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HoleCheck {
    /// geprüfte Löcher
    pub holes: usize,
    pub closed: Vec<ClosedHole>,
}

/// Belichtet (Graustufe über der Hälfte: Kantenglättung zählt nicht)?
const FILLED: u8 = 128;
/// Abstand der Prüfstellen entlang der Achse (mm)
const STEP_MM: f32 = 0.2;
/// Prüfpunkte je Stelle: Achse und vier Punkte auf dem halben Radius
const RING: f32 = 0.5;

/// Belegte Pixel einer Schicht per binärer Suche in den Läufen.
struct Lookup<'a> {
    layer: &'a Layer,
    /// Startindex (Pixel) jedes Laufs
    starts: Vec<u64>,
}

impl<'a> Lookup<'a> {
    fn new(layer: &'a Layer) -> Self {
        let mut at = 0;
        let starts = layer
            .data
            .iter()
            .map(|r| {
                let s = at;
                at += r.length;
                s
            })
            .collect();
        Self { layer, starts }
    }

    fn value(&self, pixel: u64) -> u8 {
        let i = self.starts.partition_point(|&s| s <= pixel).saturating_sub(1);
        match self.layer.data.get(i) {
            Some(r) if pixel < self.starts[i] + r.length => r.value,
            _ => 0,
        }
    }
}

/// Prüft `holes` (Weltlage, mm) in den Schichten `layers` (Raster `resolution` über die
/// Plattenfläche `platform_mm`, Mitte der Platte = Weltursprung).
pub fn check_holes(holes: &[HoleRef], layers: &[Layer], resolution: Vector2<u32>, platform_mm: Vector2<f32>) -> HoleCheck {
    let mut cache: HashMap<usize, Lookup> = HashMap::new();
    let px_per_mm = resolution.cast::<f32>().component_div(&platform_mm);
    let heights: Vec<f32> = layers.iter().map(|l| l.height.get::<Milimeter>()).collect();
    // Schicht einer Höhe: die erste, deren Oberkante darüber liegt
    let layer_at = |z: f32| -> Option<usize> {
        let i = heights.partition_point(|&h| h < z);
        (z >= 0.0 && i < heights.len()).then_some(i)
    };
    let mut filled = |p: Vector3<f32>| -> Option<bool> {
        let layer = layer_at(p.z)?;
        let x = (p.x * px_per_mm.x + resolution.x as f32 / 2.0).floor();
        let y = (p.y * px_per_mm.y + resolution.y as f32 / 2.0).floor();
        if x < 0.0 || y < 0.0 || x >= resolution.x as f32 || y >= resolution.y as f32 {
            return None;
        }
        let lookup = cache.entry(layer).or_insert_with(|| Lookup::new(&layers[layer]));
        Some(lookup.value(y as u64 * resolution.x as u64 + x as u64) >= FILLED)
    };
    let mut closed = Vec::new();
    for h in holes {
        let Some(dir) = Vector3::from(h.hole.dir).try_normalize(1e-6) else { continue };
        let at = Vector3::from(h.hole.at_mm);
        let r = h.hole.diameter_mm * 0.5 * RING;
        let helper = if dir.z.abs() < 0.9 { Vector3::z() } else { Vector3::x() };
        let u = dir.cross(&helper).normalize();
        let v = dir.cross(&u);
        let offsets = [Vector3::zeros(), u * r, -u * r, v * r, -v * r];
        let (mut hits, mut total, mut blocked) = (0, 0, false);
        let steps = ((h.hole.depth_mm - 2.0 * STEP_MM) / STEP_MM).floor().max(0.0) as usize;
        for k in 0..=steps {
            let c = at + dir * (STEP_MM + k as f32 * STEP_MM);
            let station: Vec<bool> = offsets.iter().filter_map(|o| filled(c + o)).collect();
            let n = station.iter().filter(|&&f| f).count();
            total += station.len();
            hits += n;
            // Querschnitt an dieser Stelle überwiegend zu
            blocked |= station.len() >= 3 && n * 2 > station.len();
        }
        // oder insgesamt ein Viertel des Inneren belegt
        if blocked || (total > 0 && hits * 4 >= total) {
            closed.push(ClosedHole { model: h.model.clone(), number: h.number });
        }
    }
    HoleCheck { holes: holes.len(), closed }
}

#[cfg(test)]
mod tests {
    use common::{container::rle::Run, slice::ExposureConfig, units::Milimeters};
    use holes::HolePurpose;

    use super::*;

    /// Schicht aus einer Pixel-Funktion (Zeile für Zeile lauflängen-codiert).
    fn layer(res: u32, height: f32, solid: impl Fn(u32, u32) -> bool) -> Layer {
        let mut runs: Vec<Run> = Vec::new();
        for y in 0..res {
            for x in 0..res {
                let v = if solid(x, y) { 255 } else { 0 };
                match runs.last_mut() {
                    Some(r) if r.value == v => r.length += 1,
                    _ => runs.push(Run::new(1, v)),
                }
            }
        }
        Layer::new(runs, Milimeters::new(height), ExposureConfig::default())
    }

    /// Platte 20 × 20 mm mit 0,1 mm je Pixel; Block 0–3 mm hoch mit senkrechtem Loch Ø 3 mm in
    /// der Mitte: offen. Steht in der Mitte eine Stütze (Ø 2 mm) in einigen Schichten: verschlossen.
    #[test]
    fn open_and_closed_hole() {
        let res = 200;
        let center = |x: u32, y: u32| ((x as f32 + 0.5 - 100.0) * 0.1, (y as f32 + 0.5 - 100.0) * 0.1);
        let block = |support: bool| -> Vec<Layer> {
            (0..30)
                .map(|i| {
                    let z = (i + 1) as f32 * 0.1;
                    layer(res, z, |x, y| {
                        let (a, b) = center(x, y);
                        let d = (a * a + b * b).sqrt();
                        d > 1.5 || (support && d < 1.0 && (10..20).contains(&i))
                    })
                })
                .collect()
        };
        let hole = HoleRef {
            model: "Becher".into(),
            number: 2,
            hole: Hole { id: 5, at_mm: [0.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Drain },
        };
        let size = Vector2::new(20.0, 20.0);
        let open = check_holes(std::slice::from_ref(&hole), &block(false), Vector2::new(res, res), size);
        assert_eq!(open, HoleCheck { holes: 1, closed: vec![] });
        let shut = check_holes(std::slice::from_ref(&hole), &block(true), Vector2::new(res, res), size);
        assert_eq!(shut.closed, vec![ClosedHole { model: "Becher".into(), number: 2 }]);
        // waagrechtes Loch durch die Wand (Achse x) im massiven Block: verschlossen
        let side = HoleRef { hole: Hole { at_mm: [-8.0, 3.0, 1.5], dir: [1.0, 0.0, 0.0], ..hole.hole.clone() }, ..hole };
        assert_eq!(check_holes(&[side], &block(false), Vector2::new(res, res), size).closed.len(), 1);
    }
}
