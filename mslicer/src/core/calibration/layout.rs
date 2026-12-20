//! ORSA: Anordnung der Kalibrier-Testkörper auf der Platte (Konzept Kalibrierung E3, K2a).
//!
//! - **Zonenreihe** (Weg 1): N = 4, 6 oder 8 Kopien, je eine mittig in einer Firmware-Zone
//!   („Resin Calibration“ am Drucker), Nummer = Zone.
//! - **Referenz**: dieselben Kopien an denselben Stellen, gedruckt mit EINER Belichtung (prüft,
//!   wie gleichmäßig die Platte belichtet).
//! - **Einzelkörper** (Weg 2, iterativ): eine Kopie mittig.
//!
//! Die Zonen des Saturn 4 Ultra sind nicht dokumentiert. Annahme (einstellbar): Raster aus
//! N/2 Spalten × 2 Reihen über die ganze Platte, Zone 1 hinten links (Berichte aus der
//! Community), zeilenweise nummeriert; „Spiegeln“ tauscht links/rechts, „Umkehren“ hinten/vorn.
//! Szene: +X rechts, +Y hinten (die Standard-Kamera blickt von vorn), Plattenmitte = Ursprung.

use nalgebra::{Vector2, Vector3};
use serde::Serialize;

use super::body;
use crate::{
    core::{
        history::{Action, History},
        project::{
            Collection, Project,
            model::{Model, ModelId},
        },
        state::UiState,
    },
    task::{MeshAnalysis, Task},
};

/// Mindestabstand eines Körpers zum Zonenrand (mm).
pub const ZONE_MARGIN: f32 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    /// eine Kopie je Firmware-Zone (Weg 1)
    #[default]
    Zones,
    /// gleiche Kopien und Lage, eine Belichtung (Gleichmäßigkeit der Platte)
    Reference,
    /// eine Kopie mittig (Weg 2)
    Single,
}

/// Zonenraster der Firmware-Kalibrierung (Annahme, siehe Modul).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneGrid {
    /// Anzahl Zonen: 4, 6 oder 8
    pub count: u8,
    /// Reihenfolge gespiegelt: Zone 1 rechts statt links
    pub mirror: bool,
    /// Reihenfolge umgekehrt: Zone 1 vorn statt hinten
    pub flip: bool,
}

impl Default for ZoneGrid {
    fn default() -> Self {
        Self {
            count: 8,
            mirror: false,
            flip: false,
        }
    }
}

/// Ecke der Platte (für den Hinweis „Zone 1 = hinten links“).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    BackLeft,
    BackRight,
    FrontLeft,
    FrontRight,
}

/// Eine Zone: Nummer und Rechteck in Szenen-Koordinaten (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub number: u8,
    pub min: Vector2<f32>,
    pub max: Vector2<f32>,
}

impl Zone {
    pub fn center(&self) -> Vector2<f32> {
        (self.min + self.max) / 2.0
    }

    pub fn size(&self) -> Vector2<f32> {
        self.max - self.min
    }
}

impl ZoneGrid {
    pub const COUNTS: [u8; 3] = [4, 6, 8];

    /// (Spalten, Reihen): 2 × 2, 3 × 2 oder 4 × 2.
    pub fn dims(&self) -> (u8, u8) {
        let n = if Self::COUNTS.contains(&self.count) {
            self.count
        } else {
            8
        };
        (n / 2, 2)
    }

    /// Nummer der Zone in Spalte `col` (von links) und Reihe `row` (von hinten).
    pub fn number(&self, col: u8, row: u8) -> u8 {
        let (cols, rows) = self.dims();
        let c = if self.mirror { cols - 1 - col } else { col };
        let r = if self.flip { rows - 1 - row } else { row };
        r * cols + c + 1
    }

    /// Ecke, in der Zone 1 liegt.
    pub fn first_corner(&self) -> Corner {
        match (self.flip, self.mirror) {
            (false, false) => Corner::BackLeft,
            (false, true) => Corner::BackRight,
            (true, false) => Corner::FrontLeft,
            (true, true) => Corner::FrontRight,
        }
    }

    /// Alle Zonen auf der Platte `plate` (Breite X, Tiefe Y in mm), nach Nummer sortiert.
    pub fn zones(&self, plate: Vector2<f32>) -> Vec<Zone> {
        let (cols, rows) = self.dims();
        let size = Vector2::new(plate.x / cols as f32, plate.y / rows as f32);
        let mut zones = Vec::new();
        for row in 0..rows {
            for col in 0..cols {
                let min = Vector2::new(
                    -plate.x / 2.0 + col as f32 * size.x,
                    plate.y / 2.0 - (row + 1) as f32 * size.y,
                );
                zones.push(Zone {
                    number: self.number(col, row),
                    min,
                    max: min + size,
                });
            }
        }
        zones.sort_by_key(|z| z.number);
        zones
    }
}

/// Gewählte Anordnung.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Layout {
    pub kind: LayoutKind,
    pub grid: ZoneGrid,
}

/// Eine Kopie: Nummer auf dem Körper, Zone (falls Zonen) und Mitte in der Szene (mm).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Placement {
    pub number: u8,
    pub zone: Option<u8>,
    pub center_mm: [f32; 2],
}

impl Layout {
    /// Zeigt die Anordnung das Zonenraster (Zonenreihe und Referenz)?
    pub fn uses_zones(&self) -> bool {
        self.kind != LayoutKind::Single
    }

    /// Kopien mit Nummer und Lage.
    pub fn placements(&self, plate: Vector2<f32>) -> Vec<Placement> {
        match self.kind {
            LayoutKind::Single => vec![Placement {
                number: 1,
                zone: None,
                center_mm: [0.0, 0.0],
            }],
            LayoutKind::Zones | LayoutKind::Reference => (self.grid.zones(plate).into_iter())
                .map(|z| Placement {
                    number: z.number,
                    zone: Some(z.number),
                    center_mm: z.center().into(),
                })
                .collect(),
        }
    }

    /// Passt jede Kopie mit [`ZONE_MARGIN`] Rand in ihre Zone bzw. auf die Platte?
    pub fn fits(&self, plate: Vector2<f32>) -> bool {
        let need = body::FOOTPRINT + 2.0 * ZONE_MARGIN;
        match self.kind {
            LayoutKind::Single => plate.x >= need && plate.y >= need,
            _ => self
                .grid
                .zones(plate)
                .iter()
                .all(|z| z.size().x >= need && z.size().y >= need),
        }
    }

    /// Zuordnung Nummer → Zone → Lage samt Merkmal-Tabelle (Grundlage für die Auswertung).
    pub fn manifest(&self, plate: Vector2<f32>) -> serde_json::Value {
        serde_json::json!({
            "layout": self,
            "plate_mm": [plate.x, plate.y],
            "frame": "scene mm: origin = plate centre, +x right, +y back; body frame: origin = body centre on the plate",
            "copies": self.placements(plate),
            "features": body::features(),
        })
    }
}

/// Zonenraster in der 3D-Ansicht, solange eines der eingefügten Modelle da ist.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationOverlay {
    pub grid: ZoneGrid,
    pub models: Vec<ModelId>,
}

impl CalibrationOverlay {
    /// Zu zeichnendes Raster: die Vorschau des offenen Dialogs (`preview`, im vorigen oder diesem
    /// Durchlauf `pass` gesetzt), sonst das der eingefügten Anordnung, solange eines ihrer Modelle
    /// im Projekt ist.
    pub fn active(state: &UiState, project: &Project, pass: u64) -> Option<ZoneGrid> {
        if let Some((grid, at)) = state.calibration_preview
            && at + 1 >= pass
        {
            return grid;
        }
        let overlay = state.calibration_overlay.as_ref()?;
        project
            .models
            .iter()
            .any(|m| overlay.models.contains(&m.id))
            .then_some(overlay.grid)
    }
}

/// Anordnung `layout` als neue Modelle in einer eigenen Sammlung einfügen – EIN Verlaufsschritt;
/// die neuen Modelle sind danach ausgewählt, die Kamera rahmt sie ein. Liefert die
/// Analyse-Aufgaben der Modelle.
pub fn insert(
    (project, history, state): (&mut Project, &mut History, &mut UiState),
    layout: &Layout,
) -> Result<Vec<Box<dyn Task>>, String> {
    let platform = project.slice_config.platform_size;
    let plate = Vector2::new(platform.x.raw(), platform.y.raw());
    if !layout.fits(plate) {
        return Err(tr!("The test bodies do not fit on this plate.").to_owned());
    }

    let name = match layout.kind {
        LayoutKind::Zones => tr!("Calibration – Zone Series"),
        LayoutKind::Reference => tr!("Calibration – Reference"),
        LayoutKind::Single => tr!("Calibration – Single Body"),
    };
    let collection = Collection::new(name.to_owned());
    let collection_id = collection.id;

    let mut models = Vec::new();
    for p in layout.placements(plate) {
        let body = body::build(p.number)?;
        let mesh = slicer::geometry::mesh::Mesh::new(body.vertices, body.faces);
        let mut model = Model::from_mesh(mesh)
            .with_name(format!("{} {}", tr!("Calibration Body"), p.number))
            .with_collection(Some(collection_id))
            .with_random_color()
            // Werkzeugteil: ohne Stützen, ohne Risikomeldungen (die kleine Mulde der Ziffer 8
            // ist gewollt), ohne Löcher-Werkzeuge
            .with_tool_part(crate::core::project::model::ToolPart::CalibrationBody);
        model.set_position(&platform, Vector3::new(p.center_mm[0], p.center_mm[1], 0.0));
        models.push(model);
    }

    let ids: Vec<ModelId> = models.iter().map(|m| m.id).collect();
    let tasks: Vec<Box<dyn Task>> = models
        .iter()
        .map(|m| Box::new(MeshAnalysis::new(m)) as Box<dyn Task>)
        .collect();
    project.collections.push(collection);
    project.models.extend(models);
    history.track(Action::ModelsAdded {
        ids: ids.clone(),
        collection: Some(collection_id),
    });

    state.selected.clear();
    for (i, id) in ids.iter().enumerate() {
        state.selected.model_clicked(*id, i > 0);
    }
    state.calibration_overlay = layout.uses_zones().then(|| CalibrationOverlay {
        grid: layout.grid,
        models: ids.clone(),
    });
    state.fit_focus = ids;
    state.pending_view_all = true;
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use common::units::Milimeter;

    use super::*;

    /// Platte des Saturn 4 Ultra 16K aus der Druckervorlage (211,68 × 118,37 mm).
    fn saturn_plate() -> Vector3<f32> {
        let (b, m) = crate::core::config::printers::find_preset("Elegoo", "Saturn 4 Ultra 16K")
            .expect("Vorlage");
        let preset = &asset_data::DEFAULT_PRINTERS[b].1[m];
        assert_eq!(preset.resolution, [15120, 6230]);
        Vector3::from(preset.volume)
    }

    fn saturn_project() -> Project {
        let mut project = Project::default();
        let v = saturn_plate();
        project.slice_config.platform_size = v.map(common::units::Milimeters::new);
        project
    }

    /// Zonenmitten für 4/6/8 auf der Saturn-Platte: in der Platte, Kopien mit Rand in ihrer Zone,
    /// keine Überlappung, Nummern 1..N je einmal.
    #[test]
    fn zone_centres_on_saturn_plate() {
        let v = saturn_plate();
        assert!(
            (v.x - 211.68).abs() < 0.01 && (v.y - 118.37).abs() < 0.01,
            "{v:?}"
        );
        let plate = v.xy();
        let half = body::FOOTPRINT / 2.0;
        for count in ZoneGrid::COUNTS {
            for (mirror, flip) in [(false, false), (true, false), (false, true), (true, true)] {
                for kind in [LayoutKind::Zones, LayoutKind::Reference] {
                    let layout = Layout {
                        kind,
                        grid: ZoneGrid {
                            count,
                            mirror,
                            flip,
                        },
                    };
                    assert!(layout.fits(plate), "{count}");
                    let places = layout.placements(plate);
                    assert_eq!(places.len(), count as usize);
                    let mut numbers: Vec<u8> = places.iter().map(|p| p.number).collect();
                    numbers.sort();
                    assert_eq!(numbers, (1..=count).collect::<Vec<_>>());
                    let zones = layout.grid.zones(plate);
                    for p in &places {
                        let [x, y] = p.center_mm;
                        assert!(
                            x.abs() + half <= plate.x / 2.0 && y.abs() + half <= plate.y / 2.0,
                            "{count}: {p:?} nicht auf der Platte"
                        );
                        let z = zones.iter().find(|z| Some(z.number) == p.zone).unwrap();
                        assert!(
                            x - half >= z.min.x + ZONE_MARGIN && x + half <= z.max.x - ZONE_MARGIN,
                            "{count}: {p:?} nicht in Zone {z:?}"
                        );
                        assert!(
                            y - half >= z.min.y + ZONE_MARGIN && y + half <= z.max.y - ZONE_MARGIN,
                            "{count}: {p:?} nicht in Zone {z:?}"
                        );
                        assert_eq!(p.number, z.number, "Nummer = Zone");
                    }
                    for (i, a) in places.iter().enumerate() {
                        for b in &places[i + 1..] {
                            let apart = (a.center_mm[0] - b.center_mm[0]).abs() >= body::FOOTPRINT
                                || (a.center_mm[1] - b.center_mm[1]).abs() >= body::FOOTPRINT;
                            assert!(apart, "{count}: {a:?} und {b:?} überlappen");
                        }
                    }
                }
            }
        }
        // Einzelkörper: mittig
        let single = Layout {
            kind: LayoutKind::Single,
            ..Default::default()
        }
        .placements(plate);
        assert_eq!(
            single,
            vec![Placement {
                number: 1,
                zone: None,
                center_mm: [0.0, 0.0]
            }]
        );
    }

    /// Nummerierung zeilenweise ab hinten links; Spiegeln tauscht links/rechts, Umkehren
    /// hinten/vorn.
    #[test]
    fn numbering_order_with_mirror_and_flip() {
        let plate = Vector2::new(211.68, 118.37);
        // Zahlen als Raster: Zeile 0 = hinten, Spalte 0 = links
        let table = |grid: ZoneGrid| -> Vec<Vec<u8>> {
            let (cols, rows) = grid.dims();
            (0..rows)
                .map(|r| (0..cols).map(|c| grid.number(c, r)).collect())
                .collect()
        };
        let g = |count, mirror, flip| ZoneGrid {
            count,
            mirror,
            flip,
        };
        assert_eq!(
            table(g(8, false, false)),
            vec![vec![1, 2, 3, 4], vec![5, 6, 7, 8]]
        );
        assert_eq!(
            table(g(8, true, false)),
            vec![vec![4, 3, 2, 1], vec![8, 7, 6, 5]]
        );
        assert_eq!(
            table(g(8, false, true)),
            vec![vec![5, 6, 7, 8], vec![1, 2, 3, 4]]
        );
        assert_eq!(
            table(g(8, true, true)),
            vec![vec![8, 7, 6, 5], vec![4, 3, 2, 1]]
        );
        assert_eq!(
            table(g(6, false, false)),
            vec![vec![1, 2, 3], vec![4, 5, 6]]
        );
        assert_eq!(table(g(4, true, false)), vec![vec![2, 1], vec![4, 3]]);

        // Zone 1 liegt in der genannten Ecke (Szene: +X rechts, +Y hinten)
        for (mirror, flip, corner, sx, sy) in [
            (false, false, Corner::BackLeft, -1.0, 1.0),
            (true, false, Corner::BackRight, 1.0, 1.0),
            (false, true, Corner::FrontLeft, -1.0, -1.0),
            (true, true, Corner::FrontRight, 1.0, -1.0),
        ] {
            let grid = g(6, mirror, flip);
            assert_eq!(grid.first_corner(), corner);
            let first = grid.zones(plate)[0];
            assert_eq!(first.number, 1);
            let c = first.center();
            assert!(c.x * sx > 0.0 && c.y * sy > 0.0, "{corner:?}: {c:?}");
            // Zone 2 liegt in derselben Reihe daneben (zeilenweise)
            let second = grid.zones(plate)[1];
            assert!((second.center().y - c.y).abs() < 1e-3);
        }
    }

    /// Einfügen ist EIN Verlaufsschritt: N Modelle in einer Sammlung, ausgewählt, Zonenraster
    /// aktiv; ⌘Z entfernt alles samt Sammlung (Raster aus), ⇧⌘Z bringt es zurück.
    #[test]
    fn insert_is_one_undo_step() {
        let mut project = saturn_project();
        let mut history = History::default();
        let mut state = UiState::default();
        let layout = Layout {
            kind: LayoutKind::Zones,
            grid: ZoneGrid {
                count: 6,
                ..Default::default()
            },
        };
        let tasks = insert((&mut project, &mut history, &mut state), &layout).expect("passt");
        assert_eq!(tasks.len(), 6);
        assert_eq!(history.history.len(), 1, "ein Schritt");
        assert_eq!(project.models.len(), 6);
        assert_eq!(project.collections.len(), 1);
        assert!(
            project
                .models
                .iter()
                .all(|m| m.collection == Some(project.collections[0].id))
        );
        assert_eq!(state.selected.selected_models().count(), 6);
        // Werkzeugteile: keine Stützen, keine Risikomeldungen, keine Löcher-Werkzeuge
        assert!(project.models.iter().all(|m| {
            m.tool_part == Some(crate::core::project::model::ToolPart::CalibrationBody)
        }));
        assert!(project.models.iter().all(|m| {
            !m.warnings
                .contains(crate::core::project::model::MeshWarnings::OutOfBounds)
        }));
        let platform = project.slice_config.platform_size;
        for m in &project.models {
            let c = m.bounds.center();
            assert!(
                m.bounds.min.z.abs() < 1e-4,
                "{}: steht auf der Platte",
                m.name
            );
            assert!(
                c.x.abs() < platform.x.get::<Milimeter>() / 2.0
                    && c.y.abs() < platform.y.get::<Milimeter>() / 2.0
            );
        }
        assert_eq!(
            CalibrationOverlay::active(&state, &project, 10),
            Some(layout.grid)
        );

        assert!(history.undo_in(&mut project));
        assert!(project.models.is_empty() && project.collections.is_empty());
        assert_eq!(
            CalibrationOverlay::active(&state, &project, 10),
            None,
            "Raster nur mit Modellen"
        );
        assert!(history.redo_in(&mut project));
        assert_eq!(project.models.len(), 6);
        assert_eq!(project.collections.len(), 1);
        assert_eq!(
            CalibrationOverlay::active(&state, &project, 10),
            Some(layout.grid)
        );

        // Einzelkörper: ein Modell, kein Raster
        let mut state = UiState::default();
        insert(
            (&mut project, &mut history, &mut state),
            &Layout {
                kind: LayoutKind::Single,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(project.models.len(), 7);
        assert_eq!(history.history.len(), 2);
        assert_eq!(CalibrationOverlay::active(&state, &project, 10), None);
    }

    /// Zu kleine Platte: nichts eingefügt, kein Verlaufsschritt.
    #[test]
    fn too_small_plate_inserts_nothing() {
        let mut project = Project::default();
        project.slice_config.platform_size =
            Vector3::new(60.0f32, 40.0, 100.0).map(common::units::Milimeters::new);
        let mut history = History::default();
        let mut state = UiState::default();
        let layout = Layout::default();
        assert!(insert((&mut project, &mut history, &mut state), &layout).is_err());
        assert!(project.models.is_empty() && history.history.is_empty());
    }

    /// Zuordnung als JSON: Kopien mit Zone und Lage, Merkmale.
    #[test]
    fn manifest_lists_copies_and_features() {
        let plate = Vector2::new(211.68, 118.37);
        let m = Layout::default().manifest(plate);
        assert_eq!(m["copies"].as_array().unwrap().len(), 8);
        assert_eq!(m["copies"][0]["zone"], 1);
        assert_eq!(
            m["features"].as_array().unwrap().len(),
            body::features().len()
        );
    }
}
