//! ORSA: Risiko-Overlay (Konzept Stützen v2, C2 / Paket 9) – Dreiecksbereiche der Risikokarte
//! für die Modell-Pipeline.
//!
//! Die Engine nennt je Zone die betroffenen Stützen (`RiskZone::supports`) und Dreiecke des
//! Modells (`RiskZone::faces`, von [`super::supports::EngineInput::model_faces`] schon in
//! Dreiecke des ORSA-Netzes umgerechnet). Hier entstehen daraus sortierte, überlappungsfreie
//! Bereiche `[start, end)` wie für Sichtflächen und Auswahl – einmal je Stand der Risikokarte
//! ([`super::supports::Supports::overlay`]), nicht je Frame. Grün wird nie gefärbt; ein Dreieck
//! in einer gelben und einer roten Zone ist rot.

use supportgen::{FaceRanges, Level, RiskMap};

/// Bereiche einer Zone (für den Puls bei „Zeigen“).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZoneRanges {
    pub id: u32,
    pub level: Option<Level>,
    /// Dreiecke des Modells
    pub model: Vec<[u32; 2]>,
    /// Dreiecke des Stützen-Netzes
    pub supports: Vec<[u32; 2]>,
}

/// Färbung für einen Stand der Risikokarte.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RiskOverlay {
    /// Modell: [gelb, rot]
    pub model: [Vec<[u32; 2]>; 2],
    /// Stützen-Netz: [gelb, rot]
    pub supports: [Vec<[u32; 2]>; 2],
    pub zones: Vec<ZoneRanges>,
}

impl RiskOverlay {
    /// Overlay aus der Karte `map`; `ranges`: Dreiecksbereiche des Stützen-Netzes (`print_meshes`).
    pub fn build(map: &RiskMap, ranges: Option<&FaceRanges>) -> Self {
        let mut model: [Vec<u32>; 2] = Default::default();
        let mut supports: [Vec<u32>; 2] = Default::default();
        let mut zones = Vec::new();
        for z in map.zones.iter().filter(|z| z.level != Level::Green) {
            let k = (z.level == Level::Red) as usize;
            let support_faces: Vec<u32> = z
                .supports
                .iter()
                .filter_map(|&id| ranges.and_then(|r| r.of(id)))
                .flatten()
                .collect();
            model[k].extend_from_slice(&z.faces);
            supports[k].extend_from_slice(&support_faces);
            zones.push(ZoneRanges {
                id: z.id,
                level: Some(z.level),
                model: spans(z.faces.clone()),
                supports: spans(support_faces),
            });
        }
        let split = |[yellow, red]: [Vec<u32>; 2]| {
            let red = sorted(red);
            let yellow: Vec<u32> = sorted(yellow).into_iter().filter(|f| red.binary_search(f).is_err()).collect();
            [spans(yellow), spans(red)]
        };
        Self { model: split(model), supports: split(supports), zones }
    }

    pub fn zone(&self, id: u32) -> Option<&ZoneRanges> {
        self.zones.iter().find(|z| z.id == id)
    }
}

fn sorted(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v.dedup();
    v
}

/// Bereiche `[start, end)` aus Dreiecks-Indizes (beliebige Reihenfolge, Duplikate erlaubt).
pub fn spans(faces: Vec<u32>) -> Vec<[u32; 2]> {
    let mut out: Vec<[u32; 2]> = Vec::new();
    for f in sorted(faces) {
        match out.last_mut() {
            Some(r) if r[1] == f => r[1] += 1,
            _ => out.push([f, f + 1]),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_merge_and_red_wins() {
        assert_eq!(spans(vec![5, 3, 4, 9, 4]), vec![[3, 6], [9, 10]]);
        let cup = testmodels::cup();
        let (set, report) = supportgen::generate(&cup, [0.0; 3], &Default::default(), &Default::default());
        let mut map = supportgen::risks_full(&cup, &set, &report, &Default::default());
        map.zones.truncate(1);
        let mut yellow = map.zones[0].clone();
        yellow.id = 99;
        yellow.level = Level::Yellow;
        yellow.faces.push(u32::MAX - 1);
        map.zones[0].level = Level::Red;
        map.zones.push(yellow);
        let o = RiskOverlay::build(&map, None);
        // gemeinsame Dreiecke nur rot, gelb bleibt nur das eigene
        assert_eq!(o.model[0], vec![[u32::MAX - 1, u32::MAX]]);
        assert_eq!(o.model[1], spans(map.zones[0].faces.clone()));
        assert_eq!(o.zones.len(), 2);
    }
}
