//! ORSA × Engine (Konzept Stützen v2, Pakete 4 und 7):
//! - Menüband-Pfad mit Preset X = Engine-Aufruf mit Preset X (wie Claude: STL-Export, Einlesen,
//!   `generate`) → identisches `SupportSet`.
//! - Projektdatei behält die Stützen.
//! - ORSA-Slice (Modell + Stützen in Weltlage) = Slice der Engine-Szene (`print_scene`).

use std::sync::Arc;

use analyze::Cosmetic;
use common::{
    progress::Progress,
    serde::{DynamicSerializer, SliceDeserializer},
    slice::SliceConfig,
    units::Milimeter,
};
use nalgebra::{Vector2, Vector3};
use slicer::{
    geometry::{bounds::Bounds3D, mesh::Mesh},
    slicer::{Slicer, SlicerModel},
};
use supportgen::{Preset, SupportSet};

use super::supports::{EngineInput, Origin};
use crate::{
    core::project::{Project, SupportConfig, model::Model},
    task::run_generate,
};

fn orsa_model(m: &meshkit::Mesh, position: Vector3<f32>, rotation: Vector3<f32>) -> Model {
    let mut model = Model::from_mesh(Mesh::new(m.vertices.clone(), m.faces.clone()));
    model.mesh.set_rotation(rotation);
    model.mesh.set_position(position);
    model.update_oob(&Vector3::repeat(common::units::Milimeters::new(500.0)));
    model
}

fn json(set: &SupportSet) -> serde_json::Value {
    serde_json::to_value(set).unwrap()
}

/// Menüband: Preset wählen → `EngineInput` + `run_generate` (das, was der Hintergrund-Task
/// rechnet). Engine/Claude: `export_model`-STL lesen, Sichtflächen abbilden, `generate`.
fn ribbon_and_engine(model: &Model, preset: Preset) -> (SupportSet, SupportSet) {
    let mut config = SupportConfig::default();
    config.select(preset);
    assert!(!config.customized());
    let input = EngineInput::new(&model.mesh, &model.visible_faces, None);
    let (ribbon, _) = run_generate(&input, None, &config.params, true);

    let dir = std::env::temp_dir().join(format!("orsa-supports-test-{}", std::process::id()));
    let path = dir.join(format!("{preset:?}.stl"));
    crate::system::live_query::write_stl(&path, &model.mesh).unwrap();
    let (mesh, face_map) = meshkit::stl::read_with_face_map(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let faces = (model.visible_faces.iter().flatten())
        .filter_map(|&f| face_map[f as usize])
        .collect();
    let cosmetic = Cosmetic { cones: Vec::new(), faces };
    let (engine, _) = supportgen::generate(&mesh, [0.0; 3], &preset.params(), &cosmetic);
    (ribbon, engine)
}

#[test]
fn ribbon_preset_equals_engine_preset() {
    let mut model = orsa_model(&testmodels::island_hook(), Vector3::new(12.5, -7.25, 3.0), Vector3::new(0.0, 0.0, 0.5));
    // eine Sichtfläche, damit auch die Abbildung der Dreiecke mitgeprüft wird
    model.visible_faces = vec![vec![0, 1, 2]];
    for preset in Preset::ALL {
        let (ribbon, engine) = ribbon_and_engine(&model, preset);
        assert!(!ribbon.supports.is_empty(), "{preset:?}");
        assert_eq!(json(&ribbon), json(&engine), "{preset:?}: Menüband ≠ Engine");
    }
    // verschiedene Presets → verschiedene Stützen
    let (fine, _) = ribbon_and_engine(&model, Preset::Fine);
    let (heavy, _) = ribbon_and_engine(&model, Preset::Heavy);
    assert_ne!(json(&fine), json(&heavy));
}

/// Stützen eines Modells über die Engine erzeugen und das Modell anheben (wie der Task).
fn with_supports(mut model: Model, preset: Preset) -> Model {
    let input = EngineInput::new(&model.mesh, &model.visible_faces, None);
    let (set, _) = run_generate(&input, None, &preset.params(), true);
    let lift = set.model_z_offset() - input.frame.anchor[2];
    model.supports.replace(set, input.frame, Origin::Ribbon, &model.mesh);
    let pos = model.mesh.position();
    model.set_position(&Vector3::repeat(common::units::Milimeters::new(500.0)), pos.xy().push(lift));
    model
}

#[test]
fn project_file_keeps_supports() {
    let a = with_supports(orsa_model(&testmodels::cube(), Vector3::new(10.0, 5.0, 0.0), Vector3::new(0.0, 0.0, 0.25)), Preset::Normal);
    let b = orsa_model(&testmodels::cylinder_part(), Vector3::new(-30.0, 0.0, 0.0), Vector3::zeros());
    let before = json(a.supports.active().unwrap());
    let frame = *a.supports.stored().unwrap().0;
    let count = a.supports.count();
    assert!(count > 10);
    let project = Project { models: vec![b, a], ..Default::default() };
    let mut ser = DynamicSerializer::new();
    project.serialize(&mut ser, Progress::new());
    let bytes = ser.into_inner();
    let mut back = Project::deserialize(&mut SliceDeserializer::new(&bytes), Progress::new()).unwrap();
    assert_eq!(back.models[0].supports.count(), 0);
    assert_eq!(back.models[1].supports.count(), count);
    assert_eq!(json(back.models[1].supports.active().unwrap()), before);
    assert_eq!(*back.models[1].supports.stored().unwrap().0, frame);
    // Netz steht nach dem Laden wieder an derselben Stelle
    let original = with_supports(orsa_model(&testmodels::cube(), Vector3::new(10.0, 5.0, 0.0), Vector3::new(0.0, 0.0, 0.25)), Preset::Normal);
    let mut original = original;
    let (m1, _) = original.supports.mesh().clone().unwrap();
    let (m2, _) = back.models[1].supports.mesh().clone().unwrap();
    assert!((m1.transformation_matrix() - m2.transformation_matrix()).abs().max() < 1e-5);

    // Datei ohne Stützen-Abschnitt (älterer Stand) lädt wie bisher
    let plain = Project { models: vec![orsa_model(&testmodels::cube(), Vector3::zeros(), Vector3::zeros())], ..Default::default() };
    let mut ser = DynamicSerializer::new();
    plain.serialize(&mut ser, Progress::new());
    let back = Project::deserialize(&mut SliceDeserializer::new(&ser.into_inner()), Progress::new()).unwrap();
    assert_eq!(back.models[0].supports.count(), 0);
}

fn slice(meshes: Vec<Mesh>) -> Vec<(u64, Vec<common::container::Run>)> {
    let mut config = SliceConfig::default();
    config.platform_resolution = Vector2::new(800, 500);
    config.platform_size = Vector3::new(80.0, 50.0, 100.0).map(common::units::Milimeters::new);
    config.slice_height = common::units::Milimeters::new(0.1);
    let platform = config.platform_resolution.cast::<f32>();
    let size = config.platform_size.xy().map(|x| x.get::<Milimeter>());
    let mm_to_px = platform.component_div(&size).push(1.0);
    let offset = (platform / 2.0).push(-config.slice_height.get::<Milimeter>() / 2.0);
    let models = (meshes.into_iter())
        .map(|mut mesh| {
            crate::core::slice::runner::transform_mesh(&mut mesh, mm_to_px, offset);
            let bounds = Bounds3D::from_mesh(&mesh);
            SlicerModel { mesh, bounds, exposure: 255 }
        })
        .collect();
    let layers = Slicer::new(config, models).slice_raster();
    layers.into_iter().map(|l| (l.area, Arc::unwrap_or_clone(l.data))).collect()
}

/// ORSA slict Modell + `print_meshes` in Weltlage – dasselbe wie die Szene der Engine
/// (`print_scene`), an dieselbe Stelle gelegt: gleiche Schichten bis auf einzelne Randpixel
/// schräger Querstreben (Rundung).
#[test]
fn orsa_slice_equals_engine_scene() {
    let position = Vector3::new(6.5, -4.25, 0.0);
    let mut model = with_supports(orsa_model(&testmodels::overhang(), position, Vector3::zeros()), Preset::Normal);
    let set = model.supports.active().unwrap().clone();
    assert!(set.supports.len() > 5);
    let (support_mesh, _) = model.supports.mesh().clone().unwrap();
    let orsa = slice(vec![model.mesh.clone(), support_mesh]);

    let input = EngineInput::new(&model.mesh, &[], None);
    let (oriented, offset) = input.mesh.oriented([0.0; 3]);
    let (m, s) = supportgen::print_scene(&oriented, &set);
    // Analyse-Rahmen → Welt: XY-Mitte der Hülle zurück (z ist schon Druck-Rahmen)
    let shift = Vector3::new(-offset.x, -offset.y, 0.0);
    let place = |x: meshkit::Mesh| Mesh::new(x.vertices.iter().map(|v| v + shift).collect(), x.faces);
    let engine = slice(vec![place(m), place(s)]);

    assert_eq!(orsa.len(), engine.len());
    // Querstreben (GEOMETRY_VERSION 2) sind schräg: Weltlage per Transformationsmatrix (ORSA) und
    // direkte Verschiebung (Engine) runden an schrägen Kanten im ulp-Bereich verschieden – liegt
    // ein Pixelmittelpunkt genau auf einer Kante, kippt dieses eine Randpixel. Erlaubt: höchstens
    // 2 Pixel je Schicht in höchstens 1 % der Schichten (vorher, nur senkrechte Stützen: 0).
    let px = |runs: &[common::container::Run]| runs.iter().flat_map(|r| std::iter::repeat_n(r.value, r.length as usize)).collect::<Vec<u8>>();
    let diffs: Vec<usize> = (orsa.iter().zip(&engine))
        .filter(|(a, b)| a != b)
        .map(|(a, b)| px(&a.1).iter().zip(px(&b.1)).filter(|(x, y)| *x != y).count())
        .collect();
    assert!(diffs.iter().all(|&d| d <= 2) && diffs.len() * 100 <= orsa.len(), "Pixel-Differenzen je Schicht: {diffs:?}");
    assert!(orsa.iter().any(|(area, _)| *area > 0));
}

/// Verschieben und Drehen um Z nehmen die Stützen mit; Kippen blendet sie aus, Zurückdrehen
/// bringt sie wieder.
#[test]
fn supports_follow_model() {
    let mut model = with_supports(
        orsa_model(&testmodels::overhang(), Vector3::new(3.0, 2.0, 0.0), Vector3::new(0.2, 0.1, 0.3)),
        Preset::Normal,
    );
    let n = model.supports.count();
    assert!(n > 0);
    let platform = Vector3::repeat(common::units::Milimeters::new(500.0));
    let contact = |model: &mut Model| {
        let set = model.supports.active().unwrap().clone();
        let s = &set.supports[0];
        let (frame, dz) = model.supports.active_frame().unwrap();
        let c = Vector3::from(s.contact) + Vector3::z() * set.model_z_offset();
        frame.to_world(&set, c, model.mesh.position(), dz)
    };
    // Kontakt liegt auf dem Modell: Abstand zur Modellhülle unten ≈ 0 entlang z
    let before = contact(&mut model);
    let rot = model.mesh.rotation();
    model.set_rotation(&platform, rot + Vector3::new(0.0, 0.0, 0.7));
    assert_eq!(model.supports.count(), n);
    let pos = model.mesh.position();
    model.set_position(&platform, pos + Vector3::new(5.0, -3.0, 0.0));
    let after = contact(&mut model);
    // Kontakt = gleicher Modellpunkt: in Modellkoordinaten zurückrechnen
    let local_before = {
        let mut m = model.mesh.clone();
        m.set_rotation(rot);
        m.set_position(pos);
        m.inv_transform(&before)
    };
    let local_after = model.mesh.inv_transform(&after);
    assert!((local_before - local_after).norm() < 1e-3, "{local_before} vs {local_after}");

    model.set_rotation(&platform, rot + Vector3::new(0.5, 0.0, 0.7));
    assert_eq!(model.supports.count(), 0, "gekippt: ausgeblendet");
    assert!(model.supports.mesh().is_none());
    model.set_rotation(&platform, rot + Vector3::new(0.0, 0.0, 0.7));
    assert_eq!(model.supports.count(), n, "zurückgedreht: wieder da");
}

/// Halt-Karte „Risiken“ (S2): Nach dem Generieren über das Menüband liegt eine Risikokarte am
/// Modell – berechnet wie im Task (`replace`, dann `CheckRisks` im Hintergrund mit dem Bericht
/// der Erzeugung). Ohne Karte stößt `stale_risk_checks` die Prüfung an (übernommene oder
/// geladene Stützen); jede Änderung macht die Karte ungültig.
#[test]
fn risk_map_after_ribbon_generate() {
    use super::supports::compute_risks;
    use crate::task::stale_risk_checks;

    // flache Platte 40 × 30 mm: Hinweis „große flache Unterseite“
    let plate = meshkit::primitives::cuboid(meshkit::V3::zeros(), meshkit::V3::new(40.0, 30.0, 3.0));
    let mut model = orsa_model(&plate, Vector3::new(5.0, -3.0, 0.0), Vector3::new(0.0, 0.0, 0.3));
    let input = EngineInput::new(&model.mesh, &model.visible_faces, None);
    let (set, report) = run_generate(&input, None, &Preset::Normal.params(), true);
    let lift = set.model_z_offset() - input.frame.anchor[2];
    model.supports.replace(set, input.frame, Origin::Ribbon, &model.mesh);
    let pos = model.mesh.position();
    model.set_position(&Vector3::repeat(common::units::Milimeters::new(500.0)), pos.xy().push(lift));
    assert!(model.supports.risks().is_none() && !model.supports.risks_pending());

    // Task-Pfad: Stand vormerken, im Rahmen des Satzes rechnen, Ergebnis übernehmen
    let epoch = model.supports.start_risks().expect("Prüfung nötig");
    assert!(model.supports.risks_pending());
    assert!(model.supports.start_risks().is_none(), "läuft schon");
    let (frame, _) = model.supports.active_frame().unwrap();
    let set = model.supports.active().unwrap().clone();
    let input = EngineInput::new(&model.mesh, &model.visible_faces, Some(&frame));
    model.supports.finish_risks(epoch, Some(compute_risks(&input, &set, Some(&report))));
    let risks = model.supports.risks().expect("Risikokarte nach dem Generieren").clone();
    assert_eq!(risks.rev, set.rev);
    assert_eq!(risks.tag(), "Prüfen · unkalibriert");
    let flat = risks.flat_underside().expect("große flache Unterseite");
    assert_eq!(risks.summary_de(3)[0][0], supportgen::risk::FLAT_UNDERSIDE_DE);
    assert!(flat.value > 1100.0, "{}", flat.value);
    assert!(!model.supports.risks_pending() && model.supports.start_risks().is_none());

    // ohne Bericht (übernommen/geladen): erst verifizieren – gleiches Ergebnis
    let again = compute_risks(&input, &set, None);
    let kinds = |m: &supportgen::RiskMap| m.zones.iter().map(|z| (z.kind, z.level)).collect::<Vec<_>>();
    assert_eq!(kinds(&again), kinds(&risks));

    // veraltetes Ergebnis nach einer Änderung wird verworfen; neue Prüfung wird angestoßen
    let first = set.supports[0].id;
    model.supports.remove(super::supports::SupportId(first));
    assert!(model.supports.risks().is_none());
    model.supports.finish_risks(epoch, Some(again));
    assert!(model.supports.risks().is_none(), "Karte eines alten Stands");
    let mut project = Project { models: vec![model], ..Default::default() };
    assert_eq!(stale_risk_checks(&mut project).len(), 1);
    assert!(project.models[0].supports.risks_pending());
    assert!(stale_risk_checks(&mut project).is_empty(), "keine doppelte Prüfung");
}

/// T11 / Abnahme (1) und (2): Becher mit Öffnung zur Folie (cup.stl-artig, Weltlage verschoben
/// und um Z gedreht) – die Risikokarte von ORSA (`compute_risks`, wie im Task `CheckRisks`) nennt
/// den Saugnapf als Rot, ist identisch mit der Karte des Assistenten (`supportgen::risks_full`,
/// auch mit wiederverwendeter Analyse wie in der MCP-Sitzung) und der flache Würfel bleibt grün.
#[test]
fn risk_map_names_suction_cup_like_assistant() {
    use super::supports::compute_risks;
    use supportgen::{Level, RiskKind, RiskThresholds};

    let cup = testmodels::cup();
    let model = orsa_model(&cup, Vector3::new(10.0, -4.0, 0.0), Vector3::new(0.0, 0.0, 0.4));
    let input = EngineInput::new(&model.mesh, &model.visible_faces, None);
    let (set, report) = run_generate(&input, None, &Preset::Normal.params(), true);
    let orsa = compute_risks(&input, &set, Some(&report));
    assert_eq!(orsa.level, Level::Red, "{:#?}", orsa.zones);
    assert_eq!(orsa.tag(), "Kritisch · unkalibriert");
    let z = &orsa.zones[0];
    assert_eq!((z.kind, z.level), (RiskKind::SuctionCup, Level::Red), "{:#?}", orsa.zones);
    assert_eq!(orsa.summary_de(3)[0][0], supportgen::risk::SUCTION_CUP_DE);
    assert!(z.value >= 50.0, "{}", z.value);

    let json = |m: &supportgen::RiskMap| serde_json::to_value(m).unwrap();
    let th = RiskThresholds::default();
    let assistant = supportgen::risks_full(&input.mesh, &set, &report, &th);
    assert_eq!(json(&orsa), json(&assistant));
    let a = analyze::analyze(&input.mesh, set.rotation_deg, &analyze::AnalysisParams::default(), &Cosmetic::default());
    assert!(supportgen::analysis_fits(&a, &set));
    assert_eq!(json(&orsa), json(&supportgen::risks_with_analysis(&input.mesh, &set, &report, &a, &th)));
    // ohne Bericht (übernommene Stützen): dieselben Risiken
    let again = compute_risks(&input, &set, None);
    let kinds = |m: &supportgen::RiskMap| m.zones.iter().map(|z| (z.kind, z.level, z.text.clone())).collect::<Vec<_>>();
    assert_eq!(kinds(&again), kinds(&orsa));

    let cube = orsa_model(&testmodels::cube(), Vector3::new(0.0, 0.0, 0.0), Vector3::zeros());
    let input = EngineInput::new(&cube.mesh, &cube.visible_faces, None);
    let (set, report) = run_generate(&input, None, &Preset::Normal.params(), true);
    let green = compute_risks(&input, &set, Some(&report));
    assert_eq!(green.level, Level::Green, "{:#?}", green.zones);
    assert_eq!(green.tag(), "Keine Risiken erkannt · unkalibriert");
}

/// Risikokarte wie im Task `CheckRisks`: im Rahmen des Satzes rechnen, Dreiecke der Zonen in
/// Dreiecke des ORSA-Netzes umrechnen, übernehmen.
fn with_risks(mut model: Model) -> Model {
    let input = EngineInput::new(&model.mesh, &model.visible_faces, None);
    let (set, report) = run_generate(&input, None, &Preset::Normal.params(), true);
    model.supports.replace(set.clone(), input.frame, Origin::Ribbon, &model.mesh);
    let epoch = model.supports.start_risks().unwrap();
    let (frame, _) = model.supports.active_frame().unwrap();
    let input = EngineInput::new(&model.mesh, &model.visible_faces, Some(&frame));
    let mut map = super::supports::compute_risks(&input, &set, Some(&report));
    input.model_faces(&mut map);
    model.supports.finish_risks(epoch, Some(map));
    model
}

/// Paket 9: Der Anker einer Zone liegt in Weltlage an den Dreiecken der Zone – auch nachdem das
/// Modell verschoben und um Z gedreht wurde. Die Dreiecke kommen über die Umrechnung
/// Engine-Netz → ORSA-Netz (ein entartetes Dreieck vorn verschiebt alle Indizes um eins).
#[test]
fn risk_zone_anchor_follows_model() {
    let mut cup = testmodels::cup();
    let v = cup.vertices[0];
    let base = cup.vertices.len() as u32;
    cup.vertices.extend([v, v, v]);
    cup.faces.insert(0, [base, base + 1, base + 2]);
    let mut model = with_risks(orsa_model(&cup, Vector3::new(12.0, -7.0, 0.0), Vector3::new(0.0, 0.0, 0.4)));
    let zone = model.supports.risks().unwrap().zones.iter().find(|z| z.kind == supportgen::RiskKind::SuctionCup).expect("Saugnapf").clone();
    assert!(!zone.faces.is_empty() && !zone.faces.contains(&0), "entartetes Dreieck 0 gehört nie dazu");
    let platform = Vector3::repeat(common::units::Milimeters::new(500.0));
    let check = |model: &Model, what: &str| {
        let world = model.supports.zone_world(zone.id).expect("Zone in Weltlage");
        // Dreiecke der Zone im ORSA-Netz, mit der Lage des Modells in die Welt
        let tf = model.mesh.transformation_matrix();
        let (mut lo, mut hi, mut sum, mut n) = (Vector3::repeat(f32::INFINITY), Vector3::repeat(f32::NEG_INFINITY), Vector3::zeros(), 0.0);
        for &f in &zone.faces {
            for &i in &model.mesh.faces()[f as usize] {
                let p = (tf * model.mesh.vertices()[i as usize].push(1.0)).xyz();
                lo = lo.inf(&p);
                hi = hi.sup(&p);
                sum += p;
                n += 1.0;
            }
        }
        let mid = sum / n;
        // Becher: Napf rotationssymmetrisch – Anker auf der Achse, in der Höhe der Mulde
        assert!((world.anchor.xy() - mid.xy()).norm() < 0.5, "{what}: Anker {} vs. Napf {}", world.anchor, mid);
        assert!(world.anchor.z > lo.z - 0.5 && world.anchor.z < hi.z + 0.5, "{what}: Höhe {}", world.anchor.z);
        // die Kugel der Zone umschließt die Napf-Fläche
        for p in [lo, hi] {
            assert!((p - world.center).norm() <= world.radius + 0.5, "{what}: Napf außerhalb der Zone");
        }
    };
    check(&model, "Start");
    let pos = model.mesh.position();
    model.set_position(&platform, pos + Vector3::new(-20.0, 9.0, 0.0));
    check(&model, "verschoben");
    let rot = model.mesh.rotation();
    model.set_rotation(&platform, rot + Vector3::new(0.0, 0.0, 1.1));
    assert!(model.supports.risks().is_some(), "Drehen um Z behält die Karte");
    check(&model, "um Z gedreht");
}

/// Paket 9: „Lange Stützen“ – in Weltlage liegt der Anker am Kontakt der längsten Stütze, und
/// das Overlay färbt genau die Dreiecke dieser Stützen im Stützen-Netz.
#[test]
fn risk_overlay_colors_listed_supports() {
    let mut model = with_supports(orsa_model(&testmodels::cube(), Vector3::new(4.0, 1.0, 0.0), Vector3::zeros()), Preset::Normal);
    let mut set = model.supports.active().unwrap().clone();
    let (frame, _) = model.supports.active_frame().unwrap();
    let long: Vec<u32> = set.supports.iter().step_by(9).map(|s| s.id).collect();
    for s in set.supports.iter_mut().filter(|s| long.contains(&s.id)) {
        s.landing[2] = s.contact[2] - 45.0;
    }
    model.supports.replace(set.clone(), frame, Origin::Ribbon, &model.mesh);
    let epoch = model.supports.start_risks().unwrap();
    let input = EngineInput::new(&model.mesh, &model.visible_faces, Some(&frame));
    let mut map = super::supports::compute_risks(&input, &set, None);
    input.model_faces(&mut map);
    model.supports.finish_risks(epoch, Some(map));
    let zone = model.supports.risks().unwrap().zones.iter().find(|z| z.kind == supportgen::RiskKind::LongSupport).expect("lange Stützen").clone();
    let mut ids = zone.supports.clone();
    ids.sort_unstable();
    assert_eq!(ids, long);
    let (_, ranges) = model.supports.mesh().clone().unwrap();
    let overlay = model.supports.overlay().expect("Overlay").clone();
    let z = overlay.zone(zone.id).unwrap();
    let expected = super::risk_overlay::spans(long.iter().flat_map(|&id| ranges.of(id).unwrap()).collect());
    assert_eq!(z.supports, expected);
    assert!(z.model.is_empty());
    // Anker = Kontakt der längsten Stütze, in Weltlage wie die Stütze selbst
    let top = set.supports.iter().filter(|s| long.contains(&s.id)).max_by(|a, b| a.length_mm().total_cmp(&b.length_mm()).then(b.id.cmp(&a.id))).unwrap();
    let info = model.supports.get(super::supports::SupportId(top.id)).unwrap();
    let world = model.supports.zone_world(zone.id).unwrap();
    assert!((world.anchor - info.points[0]).norm() < 1e-3, "{} vs {}", world.anchor, info.points[0]);
    // Overlay wird nur bei neuer Karte neu gebaut
    let again = model.supports.overlay().unwrap().clone();
    assert_eq!(again, overlay);
}

/// Schalter „Streben“: ausgeblendet sind genau die Dreiecke der Querstreben (Anzeige-Netz);
/// das Netz selbst – dasselbe, das ORSA slict – bleibt `print_meshes`. Ausgeblendet zeigt die
/// Halt-Karte den Hinweis „Streben ausgeblendet“. Standard: Streben an; ältere Konfigurationen
/// ohne den Eintrag ebenso.
#[test]
fn braces_toggle_changes_display_only() {
    let mut model = with_supports(orsa_model(&testmodels::island_hook(), Vector3::zeros(), Vector3::zeros()), Preset::Normal);
    let set = model.supports.active().unwrap().clone();
    assert!(!set.braces.is_empty(), "Haken hat Querstreben");
    let (raw, ranges) = supportgen::print_meshes(&set);
    let print = model.supports.mesh().clone().unwrap().0;
    assert!(model.supports.hidden_faces(true).is_none());
    let hidden = model.supports.hidden_faces(false).expect("Streben ausblendbar");
    assert_eq!(hidden.start, ranges.braces.first().unwrap().start);
    assert_eq!(hidden.end, ranges.braces.last().unwrap().end);
    assert!(hidden.end > hidden.start);
    // keine Stütze und kein Raft liegt im ausgeblendeten Bereich
    assert!(ranges.supports.iter().all(|r| r.faces.end <= hidden.start));
    assert!(ranges.raft.as_ref().is_none_or(|r| r.start >= hidden.end));
    // Netz (Slicen, Export) unverändert und vollständig
    let after = model.supports.mesh().clone().unwrap().0;
    assert_eq!(after.faces(), print.faces());
    assert_eq!(after.faces().len(), raw.faces.len());
    assert_eq!(after.vertices().len(), raw.vertices.len());

    use crate::interface::cards::braces_hint;
    assert!(braces_hint(false, &model.supports), "Hinweis bei ausgeblendeten Streben");
    assert!(!braces_hint(true, &model.supports));
    let plain = with_supports(orsa_model(&testmodels::cube(), Vector3::zeros(), Vector3::zeros()), Preset::Normal);
    assert!(plain.supports.active().unwrap().braces.is_empty());
    assert!(!braces_hint(false, &plain.supports), "ohne Streben nichts auszublenden");

    let ui = crate::core::config::ui::UiConfig::default();
    assert!(ui.show_braces);
    let old: crate::core::config::ui::UiConfig = toml::from_str("theme = \"Dark\"").unwrap();
    assert!(old.show_braces);
    let off = crate::core::config::ui::UiConfig { show_braces: false, ..Default::default() };
    let back: crate::core::config::ui::UiConfig = toml::from_str(&toml::to_string(&off).unwrap()).unwrap();
    assert!(!back.show_braces, "Einstellung wird gespeichert");
}
