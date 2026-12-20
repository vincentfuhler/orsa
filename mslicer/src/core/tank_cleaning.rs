//! ORSA: Griff für die Tankreinigung (Konzept Tankreinigung T2/T3).
//!
//! Die Tankreinigung des Druckers belichtet bei ausgebauter Druckplatte den ganzen Bildschirm;
//! auf der Folie bleibt eine dünne ausgehärtete Schicht, die sich schlecht abziehen lässt. Der
//! Griff wird vorher gedruckt und vor der Reinigung an die Vorderkante in den Tank gelegt: die
//! Schicht härtet in sein Gitter ein, danach zieht man sie am Griff ab.
//!
//! Form (eigener Entwurf), flach und ohne Stützen druckbar:
//!
//! - **Fuß**: Gitter [`FOOT`] mm dick, [`DEPTH`] mm tief, Breite nach Wahl, quadratische
//!   Öffnungen [`OPENING`] mm, Stege etwa [`BAR`] mm. Hinten ein voller Streifen ([`ROOT`] mm)
//!   als Fuß der Lasche.
//! - **Noppen** [`NUB`] mm hoch unter jeder Stegkreuzung und unter der Lasche: Im Tank liegt der
//!   Fuß so knapp über der Folie, das Harz läuft darunter und härtet um den Fuß herum.
//! - **Lasche**: über die ganze Breite an der Hinterkante, [`WALL`] mm dick, mit Sockelleiste
//!   ([`ROOT_HEIGHT`]) und oben einem gerundeten Wulst (Ø [`BEAD`] mm, unten 45° angeschrägt,
//!   also selbsttragend); Gesamthöhe [`HEIGHT`] mm.
//!
//! Netz: Zellgitter aus Quadern ([`crate::core::cell_mesh`]) für Noppen, Fuß, Sockelleiste und
//! Lasche; der Wulst ist das Profil, entlang X durch jede Gitterlinie extrudiert, und ersetzt die
//! Oberseite der Lasche. Ergebnis: geschlossen, mannigfaltig, Normalen nach außen.
//!
//! Koordinaten (wie der Kalibrier-Testkörper): mm, Ursprung = Mitte der Grundfläche auf
//! Plattenhöhe, +X Breite, +Y hinten (Lasche), +Z oben.

use nalgebra::{Vector2, Vector3};

use crate::{
    core::{
        calibration::body::Body,
        cell_mesh::{Builder, Cuboid, Grid, Op, um},
        history::{Action, History},
        project::{
            Project,
            model::{Model, ModelId, ToolPart},
            placement::{Rect2, free_spot},
        },
        state::UiState,
    },
    task::{MeshAnalysis, Task},
};

/// Tiefe des Fußes (mm, Y).
pub const DEPTH: f32 = 12.0;
/// Dicke des Gitterfußes (mm).
pub const FOOT: f32 = 0.8;
/// Höhe der Noppen unter dem Fuß (mm).
pub const NUB: f32 = 0.3;
/// Seitenlänge der quadratischen Öffnungen im Gitter (mm).
pub const OPENING: f32 = 2.0;
/// Mindestbreite der Stege (mm); die Öffnungen werden gleichmäßig verteilt.
pub const BAR: f32 = 1.2;
/// Voller Streifen hinten im Fuß unter der Lasche (mm, Y).
pub const ROOT: f32 = 4.0;
/// Höhe der Sockelleiste vor der Lasche über dem Fuß (mm).
pub const ROOT_HEIGHT: f32 = 1.2;
/// Dicke der Lasche (mm).
pub const WALL: f32 = 2.0;
/// Durchmesser des Wulsts oben an der Lasche (mm).
pub const BEAD: f32 = 4.0;
/// Gesamthöhe des Griffs (Platte bis Wulst-Oberkante, mm).
pub const HEIGHT: f32 = 25.0;
/// Kleinste Breite (mm).
pub const MIN_WIDTH: f32 = 40.0;
/// Rand je Seite zwischen Griff und Bildschirmkante (mm): höchste Breite = Bildschirm − 2 × Rand.
pub const EDGE_MARGIN: f32 = 10.0;
/// Breite ohne gewählten Drucker (mm).
pub const DEFAULT_WIDTH: f32 = 80.0;
/// Höchstzahl Griffe auf einmal.
pub const MAX_COUNT: u8 = 4;
/// Abschnitte des Viertelkreises am Wulst.
const QUARTER: usize = 8;

/// Zulässige Breite (mm) für einen Bildschirm der Breite `screen_x` (mm).
pub fn width_range(screen_x: f32) -> (f32, f32) {
    (MIN_WIDTH, (screen_x - 2.0 * EDGE_MARGIN).max(MIN_WIDTH))
}

/// Vorbelegte Breite: mit Drucker die größte zulässige, auf 5 mm abgerundet (die Schicht reicht
/// über den ganzen Bildschirm – ein breiter Griff zieht sie gleichmäßig ab); ohne Drucker
/// [`DEFAULT_WIDTH`].
pub fn default_width(screen_x: Option<f32>) -> f32 {
    match screen_x {
        Some(x) => ((width_range(x).1 / 5.0).floor() * 5.0).max(MIN_WIDTH),
        None => DEFAULT_WIDTH,
    }
}

/// Breite im zulässigen Bereich?
pub fn width_ok(width: f32, screen_x: f32) -> bool {
    let (lo, hi) = width_range(screen_x);
    width.is_finite() && width >= lo - 1e-3 && width <= hi + 1e-3
}

/// Öffnungen gleichmäßig über `span` mm: Anzahl und Stegbreite (auch an den Rändern).
fn openings(span: f32) -> (usize, f32) {
    let n = ((span - BAR) / (OPENING + BAR)).floor().max(0.0) as usize;
    let bar = (span - n as f32 * OPENING) / (n as f32 + 1.0);
    (n, bar)
}

/// Höhe, bei der die Lasche in den Wulst übergeht (Beginn der Schräge).
fn bead_start() -> f32 {
    HEIGHT - BEAD / 2.0 - (BEAD - WALL) / 2.0
}

/// Profil des Wulsts (Y-Halbbreite, Z) von unten nach oben, ohne Spitze; erste Stufe = Lasche.
fn bead_levels() -> Vec<(f32, f32)> {
    let z0 = bead_start();
    let r = BEAD / 2.0;
    let zc = z0 + (BEAD - WALL) / 2.0; // 45°: Höhe = Breitenzuwachs je Seite
    let mut levels = vec![(WALL / 2.0, z0), (r, zc)];
    for k in 1..QUARTER {
        let t = k as f32 / QUARTER as f32 * std::f32::consts::FRAC_PI_2;
        levels.push((r * t.cos(), zc + r * t.sin()));
    }
    levels
}

/// Quader des Griffs der Breite `width` (Rahmen 0..width × 0..DEPTH).
fn design(width: f32) -> Vec<(Op, Cuboid)> {
    let mut ops = Vec::new();
    let mut add = |op: Op, min: [f32; 3], max: [f32; 3]| ops.push((op, Cuboid::mm(min, max)));
    let top = NUB + FOOT;
    let lattice = DEPTH - ROOT;
    let (nx, bar_x) = openings(width);
    let (ny, bar_y) = openings(lattice);
    // Lage der Stege (Anfang) je Achse
    let bars_x: Vec<f32> = (0..=nx).map(|i| i as f32 * (bar_x + OPENING)).collect();
    let bars_y: Vec<f32> = (0..=ny).map(|j| j as f32 * (bar_y + OPENING)).collect();

    add(Op::Add, [0.0, 0.0, NUB], [width, DEPTH, top]);
    for &x in &bars_x[..nx] {
        for &y in &bars_y[..ny] {
            let (x0, y0) = (x + bar_x, y + bar_y);
            add(Op::Sub, [x0, y0, NUB], [x0 + OPENING, y0 + OPENING, top]);
        }
    }
    // Noppen unter jeder Stegkreuzung und unter der Lasche
    for &x in &bars_x {
        for &y in &bars_y {
            add(Op::Add, [x, y, 0.0], [x + bar_x, y + bar_y, NUB]);
        }
        add(Op::Add, [x, DEPTH - WALL, 0.0], [x + bar_x, DEPTH, NUB]);
    }
    add(
        Op::Add,
        [0.0, DEPTH - ROOT, top],
        [width, DEPTH, top + ROOT_HEIGHT],
    );
    add(
        Op::Add,
        [0.0, DEPTH - WALL, top],
        [width, DEPTH, bead_start()],
    );
    ops
}

/// Netz eines Griffs der Breite `width` mm (auf [`MIN_WIDTH`]..=1000 mm begrenzt). `Err`:
/// Programmfehler (von den Tests abgedeckt).
pub fn build(width: f32) -> Result<Body, String> {
    let width = if width.is_finite() {
        width.clamp(MIN_WIDTH, 1000.0)
    } else {
        DEFAULT_WIDTH
    };
    let ops = design(width);
    let grid = Grid::build(&ops, Default::default())?;

    // Oberseite der Lasche: ersetzt durch den Wulst. Zwischen Vorder- und Hinterseite der Lasche
    // darf keine Y-Linie liegen (sonst passten die Stirnseiten des Wulsts nicht ans Gitter).
    let (j0, j1) = (grid.line(1, um(DEPTH - WALL))?, grid.line(1, um(DEPTH))?);
    if j1 != j0 + 1 {
        return Err("grid line inside the tab".into());
    }
    let l = grid.line(2, um(bead_start()))?;
    if l + 1 != grid.lines[2].len() {
        return Err("geometry above the tab".into());
    }
    let mut b = Builder::default();
    b.box_faces(&grid, |n| n[1] == j0 && n[2] == l);

    // Wulst: Profil an jeder X-Linie (Unterkante = Gitterpunkte der Lasche), Mantel dazwischen,
    // Stirnseiten als Leiter aus Dreiecken
    let levels = bead_levels();
    let y_mid = DEPTH - WALL / 2.0;
    let apex_z = HEIGHT;
    let xs: Vec<(usize, f32)> = (0..grid.lines[0].len())
        .map(|i| (i, grid.lines[0][i] as f32 / 1000.0))
        .collect();
    // je X-Linie: rechte Kette (hinten, +Y) unten→oben, Spitze, linke Kette oben→unten
    let mut rings: Vec<Vec<u32>> = Vec::new();
    for &(i, x) in &xs {
        let mut right = vec![b.node(&grid, [i, j1, l])];
        for &(h, z) in &levels[1..] {
            right.push(b.vertex(Vector3::new(x, y_mid + h, z)));
        }
        let apex = b.vertex(Vector3::new(x, y_mid, apex_z));
        let mut left = vec![b.node(&grid, [i, j0, l])];
        for &(h, z) in &levels[1..] {
            left.push(b.vertex(Vector3::new(x, y_mid - h, z)));
        }
        let mut ring = right;
        ring.push(apex);
        ring.extend(left.into_iter().rev());
        rings.push(ring);
    }
    for pair in rings.windows(2) {
        let (p, q) = (&pair[0], &pair[1]);
        for j in 0..p.len() - 1 {
            let (a, bb, c, d) = (p[j], p[j + 1], q[j + 1], q[j]);
            b.faces.push([a, bb, c]);
            b.faces.push([a, c, d]);
        }
    }
    // Stirnseiten: Normale +X bei x = Breite, −X bei x = 0
    let n = levels.len();
    for (ring, outward_plus_x) in [(&rings[0], false), (&rings[rings.len() - 1], true)] {
        let right = |k: usize| ring[k];
        let left = |k: usize| ring[ring.len() - 1 - k];
        let apex = ring[n];
        let mut tris = Vec::new();
        for k in 0..n - 1 {
            tris.push([right(k), right(k + 1), left(k + 1)]);
            tris.push([right(k), left(k + 1), left(k)]);
        }
        tris.push([right(n - 1), apex, left(n - 1)]);
        for t in tris {
            b.faces.push(if outward_plus_x {
                t
            } else {
                [t[0], t[2], t[1]]
            });
        }
    }

    // Grundfläche mittig (Hülle inkl. Wulst), Unterkante z = 0
    let (min_y, max_y) = (0.0, y_mid + BEAD / 2.0);
    let shift = Vector3::new(width / 2.0, (min_y + max_y) / 2.0, 0.0);
    Ok(Body {
        vertices: b.vertices.iter().map(|p| p - shift).collect(),
        faces: b.faces,
    })
}

/// Rauminhalt eines geschlossenen Netzes (mm³).
pub fn volume_mm3(body: &Body) -> f32 {
    let v = &body.vertices;
    body.faces
        .iter()
        .map(|f| {
            let (a, b, c) = (v[f[0] as usize], v[f[1] as usize], v[f[2] as usize]);
            a.dot(&b.cross(&c)) as f64 / 6.0
        })
        .sum::<f64>() as f32
}

/// Harzbedarf eines Griffs der Breite `width` (ml).
pub fn resin_ml(width: f32) -> f32 {
    build(width).map(|b| volume_mm3(&b) / 1000.0).unwrap_or(0.0)
}

/// Grundfläche eines Griffs (mm, X × Y inkl. Wulst).
pub fn footprint(width: f32) -> Vector2<f32> {
    Vector2::new(width, DEPTH - WALL / 2.0 + BEAD / 2.0)
}

/// Liegt ein Tankreinigungs-Griff auf der Platte?
pub fn grip_in(project: &Project) -> bool {
    project
        .models
        .iter()
        .any(|m| m.tool_part == Some(ToolPart::TankGrip))
}

/// Ergebnis von [`insert`].
pub struct Inserted {
    pub ids: Vec<ModelId>,
    pub names: Vec<String>,
    pub tasks: Vec<Box<dyn Task>>,
}

/// `count` Griffe der Breite `width` als Werkzeugteile an freie Plätze neben den vorhandenen
/// Modellen legen – EIN Verlaufsschritt; die neuen Griffe sind danach ausgewählt, die Kamera
/// rahmt sie ein. `Err`: Breite außerhalb des Bereichs bzw. kein Platz frei (dann nichts
/// eingefügt).
pub fn insert(
    (project, history, state): (&mut Project, &mut History, &mut UiState),
    width: f32,
    count: u8,
) -> Result<Inserted, String> {
    let platform = project.slice_config.platform_size;
    let plate = Vector2::new(platform.x.raw(), platform.y.raw());
    if !width_ok(width, plate.x) {
        let (lo, hi) = width_range(plate.x);
        return Err(
            tr!("The width must be between {min} and {max} mm for this printer.")
                .replace("{min}", &crate::i18n::format_number(lo as f64, 0..=0))
                .replace("{max}", &crate::i18n::format_number(hi as f64, 0..=0)),
        );
    }
    let count = count.clamp(1, MAX_COUNT);
    let body = build(width)?;
    let size = footprint(width);

    let xy = |v: Vector3<f32>| Vector2::new(v.x, v.y);
    let mut occupied: Vec<Rect2> = project
        .models
        .iter()
        .map(|m| Rect2::new(xy(m.bounds.min), xy(m.bounds.max)))
        .collect();
    let mut centers = Vec::new();
    for _ in 0..count {
        let Some(c) = free_spot(plate / 2.0, size, &occupied) else {
            return Err(tr!("There is no free space on the build plate for the grip.").to_owned());
        };
        occupied.push(Rect2::new(c - size / 2.0, c + size / 2.0));
        centers.push(c);
    }

    let base = tr!("Tank Cleaning Grip");
    let mut models = Vec::new();
    let mut names = Vec::new();
    for c in centers {
        let taken = project
            .models
            .iter()
            .map(|m| m.name.as_str())
            .chain(names.iter().map(String::as_str));
        let name = crate::task::unique_name(base, taken);
        let mesh = slicer::geometry::mesh::Mesh::new(body.vertices.clone(), body.faces.clone());
        let mut model = Model::from_mesh(mesh)
            .with_name(name.clone())
            .with_random_color()
            .with_tool_part(ToolPart::TankGrip);
        model.set_position(&platform, Vector3::new(c.x, c.y, 0.0));
        names.push(name);
        models.push(model);
    }

    let ids: Vec<ModelId> = models.iter().map(|m| m.id).collect();
    let tasks: Vec<Box<dyn Task>> = models
        .iter()
        .map(|m| Box::new(MeshAnalysis::new(m)) as Box<dyn Task>)
        .collect();
    project.models.extend(models);
    history.track(Action::ModelsAdded {
        ids: ids.clone(),
        collection: None,
    });

    state.selected.clear();
    for (i, id) in ids.iter().enumerate() {
        state.selected.model_clicked(*id, i > 0);
    }
    state.fit_focus = ids.clone();
    state.pending_view_all = true;
    Ok(Inserted { ids, names, tasks })
}

#[cfg(test)]
mod tests {
    use common::units::Milimeters;

    use super::*;
    use crate::core::cell_mesh::Um;

    fn meshkit_mesh(body: &Body) -> meshkit::Mesh {
        meshkit::Mesh::new(body.vertices.clone(), body.faces.clone())
    }

    fn saturn_project() -> Project {
        let mut project = Project::default();
        let (b, m) = crate::core::config::printers::find_preset("Elegoo", "Saturn 4 Ultra 16K")
            .expect("Vorlage");
        let preset = &asset_data::DEFAULT_PRINTERS[b].1[m];
        project.slice_config.platform_size = Vector3::from(preset.volume).map(Milimeters::new);
        project
    }

    /// Geschlossen und mannigfaltig für verschiedene Breiten: jede Kante an genau zwei Dreiecken,
    /// gegenläufig, keine entarteten Dreiecke, mslicers Prüfung findet nichts, Volumen positiv
    /// und gleich der Netz-Berechnung von meshkit; Maße wie entworfen.
    #[test]
    fn grip_is_watertight_and_manifold() {
        for width in [MIN_WIDTH, 57.3, DEFAULT_WIDTH, 190.0] {
            let body = build(width).expect("Entwurf passt zum Gitter");
            let m = meshkit_mesh(&body);
            let report = m.edge_report();
            assert!(report.watertight, "{width}: {report:?}");
            assert_eq!(
                (
                    report.boundary_edges,
                    report.non_manifold_edges,
                    report.inconsistent_edges
                ),
                (0, 0, 0),
                "{width}"
            );
            for (f, face) in body.faces.iter().enumerate() {
                assert!(
                    face[0] != face[1] && face[1] != face[2] && face[0] != face[2],
                    "{width}: Dreieck {f} entartet"
                );
                assert!(m.face_area(f) > 1e-9, "{width}: Dreieck {f} ohne Fläche");
            }
            let slicer_mesh =
                slicer::geometry::mesh::Mesh::new(body.vertices.clone(), body.faces.clone());
            assert!(
                !slicer_mesh.is_defective(common::progress::Progress::new()),
                "{width}"
            );
            assert!(m.volume() > 0.0);
            assert!((m.volume() - volume_mm3(&body)).abs() < 1e-2 * m.volume());
            let bounds = m.bounds();
            let size = bounds.size();
            assert!((size[0] - width).abs() < 1e-3, "{width}: {bounds:?}");
            assert!((size[1] - footprint(width).y).abs() < 1e-3, "{bounds:?}");
            assert!(
                bounds.min[2].abs() < 1e-6 && (bounds.max[2] - HEIGHT).abs() < 1e-3,
                "{bounds:?}"
            );
            // Grundfläche mittig
            assert!(
                (bounds.min[0] + bounds.max[0]).abs() < 1e-3
                    && (bounds.min[1] + bounds.max[1]).abs() < 1e-3
            );
        }
    }

    /// Volumen gegen die Teile: Quader (Abtastung der Operationen) plus Wulst-Profil × Breite.
    #[test]
    fn grip_volume_matches_design() {
        let width = DEFAULT_WIDTH;
        let body = build(width).unwrap();
        let ops = design(width);
        let mut lines: [Vec<Um>; 3] = Default::default();
        for (_, c) in &ops {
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
                    for (op, c) in &ops {
                        if (0..3).all(|a| c.min[a] <= p[a] && p[a] < c.max[a]) {
                            s = *op == Op::Add;
                        }
                    }
                    if s {
                        cells += (0..3)
                            .map(|a| [i, j, k][a])
                            .enumerate()
                            .map(|(a, x)| (lines[a][x + 1] - lines[a][x]) as f64 / 1000.0)
                            .product::<f64>();
                    }
                }
            }
        }
        // Profilfläche (Trapez-Stufen bis zur Spitze)
        let mut levels = bead_levels();
        levels.push((0.0, HEIGHT));
        let area: f64 = levels
            .windows(2)
            .map(|w| ((w[0].0 + w[1].0) as f64) * (w[1].1 - w[0].1) as f64)
            .sum();
        let want = cells + area * width as f64;
        let got = volume_mm3(&body) as f64;
        assert!(
            (got - want).abs() < 1e-3 * want,
            "Netz {got} mm³, Entwurf {want} mm³"
        );
        // grobe Erwartung: 3–8 ml bei 80 mm
        assert!((3.0..8.0).contains(&(got / 1000.0)), "{got}");
    }

    /// Ohne Stützen druckbar: auf der Platte keine Inseln und keine geschlossenen Hohlräume.
    #[test]
    fn grip_prints_without_supports() {
        let m = meshkit_mesh(&build(MIN_WIDTH).unwrap());
        let p = analyze::AnalysisParams {
            voxel_mm: Some(0.1),
            layer_mm: Some(0.05),
            on_plate: true,
            ..Default::default()
        };
        let a = analyze::analyze(&m, [0.0; 3], &p, &Default::default());
        assert_eq!(a.islands.count, 0, "{:?}", a.islands.items);
        assert!(a.closed_cavities.is_empty(), "{:?}", a.closed_cavities);
    }

    /// Breite: Bereich 40 … Bildschirm − 2 × Rand; Saturn 4 Ultra 16K vorbelegt im Bereich.
    #[test]
    fn width_bounds() {
        let screen = saturn_project().slice_config.platform_size.x.raw();
        let (lo, hi) = width_range(screen);
        assert_eq!(lo, MIN_WIDTH);
        assert!((hi - (screen - 2.0 * EDGE_MARGIN)).abs() < 1e-4, "{hi}");
        let default = default_width(Some(screen));
        assert!(width_ok(default, screen) && default == 190.0, "{default}");
        assert_eq!(default_width(None), DEFAULT_WIDTH);
        assert!(
            !width_ok(39.0, screen) && !width_ok(hi + 1.0, screen) && !width_ok(f32::NAN, screen)
        );
        assert!(width_ok(MIN_WIDTH, screen) && width_ok(hi, screen));
        // winziger Bildschirm: höchstens die Mindestbreite
        assert_eq!(width_range(30.0), (MIN_WIDTH, MIN_WIDTH));
        // Stege nie dünner als BAR, Öffnungen genau OPENING
        for w in [40.0, 41.7, 80.0, 191.68] {
            let (n, bar) = openings(w);
            assert!(bar >= BAR - 1e-4 && n > 0, "{w}: {n} {bar}");
            assert!((n as f32 * OPENING + (n as f32 + 1.0) * bar - w).abs() < 1e-3);
        }
    }

    /// T3: Werkzeugteile (Griff und Kalibrier-Testkörper) – „Stützen generieren“ startet nichts,
    /// die Risikoprüfung läuft nicht (auch wenn sie Stützen hätten), Löcher über den Live-Kanal
    /// werden abgelehnt. Ein gewöhnliches Modell daneben bekommt alles.
    #[test]
    fn tool_parts_skip_supports_risks_holes() {
        use crate::core::project::supports::{EngineInput, Origin};
        let platform = Vector3::repeat(Milimeters::new(500.0));
        let plate =
            meshkit::primitives::cuboid(meshkit::V3::zeros(), meshkit::V3::new(30.0, 20.0, 3.0));
        let cuboid = || {
            let mut m = Model::from_mesh(slicer::geometry::mesh::Mesh::new(
                plate.vertices.clone(),
                plate.faces.clone(),
            ));
            m.update_oob(&platform);
            m
        };
        for kind in [ToolPart::TankGrip, ToolPart::CalibrationBody] {
            let mut project = Project {
                models: vec![cuboid(), cuboid().with_tool_part(kind)],
                ..Default::default()
            };
            let (normal, tool) = (project.models[0].id, project.models[1].id);

            // Stützen generieren
            let mut tasks = crate::task::TaskManager::new();
            crate::interface::panels::supports::start_generate(
                &mut project,
                &mut tasks,
                tool,
                true,
            );
            assert_eq!(tasks.iter().count(), 0, "{kind:?}: keine Stützen");
            crate::interface::panels::supports::start_generate(
                &mut project,
                &mut tasks,
                normal,
                true,
            );
            assert_eq!(tasks.iter().count(), 1);

            // Risikoprüfung: beide mit Stützen, geprüft wird nur das gewöhnliche Modell
            for m in &mut project.models {
                let input = EngineInput::new(&m.mesh, &m.visible_faces, None);
                let (set, _) = crate::task::run_generate(
                    &input,
                    None,
                    &supportgen::Preset::Normal.params(),
                    true,
                );
                m.supports
                    .replace(set, input.frame, Origin::Ribbon, &m.mesh);
            }
            assert_eq!(
                crate::task::stale_risk_checks(&mut project).len(),
                1,
                "{kind:?}"
            );
            assert!(
                project.models[0].supports.risks_pending()
                    && !project.models[1].supports.risks_pending()
            );

            // Löcher
            assert!(crate::system::live_query::tool_part_hole_error(&project.models[1]).is_some());
            assert!(crate::system::live_query::tool_part_hole_error(&project.models[0]).is_none());
        }
    }

    /// Einfügen: zwei Griffe auf freien Plätzen neben einem Modell, EIN Verlaufsschritt, als
    /// Werkzeugteil markiert, ausgewählt und eingerahmt; ⌘Z nimmt beide zurück. Zu breit: nichts.
    #[test]
    fn insert_two_grips_one_step() {
        let mut project = saturn_project();
        let mut history = History::default();
        let mut state = UiState::default();
        let platform = project.slice_config.platform_size;
        let cup = build(MIN_WIDTH).unwrap(); // irgendein Modell in der Mitte
        let mut other =
            Model::from_mesh(slicer::geometry::mesh::Mesh::new(cup.vertices, cup.faces));
        other.set_position(&platform, Vector3::zeros());
        project.models.push(other);

        let out = insert((&mut project, &mut history, &mut state), 120.0, 2).unwrap();
        assert_eq!(out.ids.len(), 2);
        assert_eq!(project.models.len(), 3);
        assert_eq!(history.history.len(), 1);
        assert!(
            project.models[1..]
                .iter()
                .all(|m| m.tool_part == Some(ToolPart::TankGrip))
        );
        assert_ne!(out.names[0], out.names[1], "eindeutige Namen");
        assert_eq!(state.selected.selected_models().count(), 2);
        assert_eq!(state.fit_focus, out.ids);
        // keine Überlappung untereinander und mit dem Modell, alles auf der Platte
        let rects: Vec<Rect2> = project
            .models
            .iter()
            .map(|m| Rect2::new(m.bounds.min.xy(), m.bounds.max.xy()))
            .collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let overlap = a.min.x < b.max.x
                    && b.min.x < a.max.x
                    && a.min.y < b.max.y
                    && b.min.y < a.max.y;
                assert!(!overlap, "{a:?} {b:?}");
            }
        }
        assert!(
            project.models.iter().all(|m| m.warnings.is_empty()),
            "auf der Platte"
        );
        assert!(grip_in(&project));

        assert!(history.undo_in(&mut project));
        assert_eq!(project.models.len(), 1);
        assert!(!grip_in(&project));

        let too_wide = width_range(platform.x.raw()).1 + 5.0;
        assert!(insert((&mut project, &mut history, &mut state), too_wide, 1).is_err());
        assert_eq!(project.models.len(), 1);
    }
}
