use common::{
    progress::Progress,
    serde::{DynamicSerializer, SliceDeserializer},
    units::Milimeters,
};
use holes::HolePurpose;
use nalgebra::Vector3;
use slicer::geometry::mesh::Mesh;
use supportgen::SupportParams;

use super::*;
use crate::{
    core::{
        history::{History, StateChange},
        project::{
            Project,
            model::ModelId,
            supports::EngineInput,
        },
    },
    task::{adopt_result, run_generate},
};

/// Becher (Öffnung +Z, Boden 0–2 mm) auf der Platte, etwas verschoben und um Z gedreht.
fn cup_project() -> (Project, ModelId) {
    let mut project = Project::default();
    project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
    let platform = project.slice_config.platform_size;
    let tm = testmodels::cup();
    let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
    model.set_rotation(&platform, Vector3::new(0.0, 0.0, 0.5));
    model.set_position(&platform, Vector3::new(20.0, -5.0, 3.0));
    let id = model.id;
    project.models.push(model);
    (project, id)
}

/// Loch durch den Becherboden (Netzkoordinaten), Ø 3 mm.
fn floor_hole(id: u32) -> Hole {
    Hole { id, at_mm: [0.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Vent }
}

fn volume(m: &Mesh) -> f32 {
    (0..m.face_count()).map(|i| { let [a, b, c] = m.face_verts_raw(i); a.dot(&b.cross(&c)) / 6.0 }).sum()
}

/// Bohren ist EIN Schritt: Netz gebohrt (wasserdicht, weniger Volumen), Sichtflächen folgen;
/// ⌘Z stellt das Original (dasselbe Netz) her, ⇧⌘Z bohrt wieder; Entfernen ebenso.
#[test]
fn drill_undo_redo_and_remove() {
    let (mut project, id) = cup_project();
    let mut history = History::default();
    let model = project.model(id).unwrap();
    let (faces0, vol0, inner0) = (model.mesh.face_count(), volume(&model.mesh), model.mesh.inner().clone());
    // Sichtfläche: Außenwand (Normale waagrecht)
    let wall: Vec<u32> = (0..faces0 as u32).filter(|&f| model.mesh.normal(f as usize).z.abs() < 0.1 && model.mesh.face_verts_raw(f as usize)[0].xy().norm() > 11.0).collect();
    model.visible_faces = vec![wall.clone()];

    let done = drill_holes(&mut project, &mut history, id, vec![floor_hole(1)], true, Vec::new(), true).unwrap();
    assert_eq!(done.reply["holes"], 1);
    assert_eq!(done.reply["regenerating_supports"], false, "ohne Stützen nichts neu zu erzeugen");
    let model = project.model(id).unwrap();
    assert_eq!(model.holes.count(), 1);
    let drilled = model.mesh.face_count();
    assert!(drilled > faces0);
    let mk = meshkit::Mesh::new(model.mesh.vertices().to_vec(), model.mesh.faces().to_vec());
    assert!(mk.edge_report().watertight);
    let removed = vol0 - volume(&model.mesh);
    let expect = std::f32::consts::PI * 1.5 * 1.5 * 2.0;
    assert!((removed - expect).abs() / expect < 0.03, "{removed} vs {expect}");
    assert_eq!(model.visible_faces.len(), 1);
    assert!(model.visible_faces[0].iter().all(|&f| model.mesh.normal(f as usize).z.abs() < 0.1), "Sichtfläche bleibt die Wand");
    assert_eq!(history.history.len(), 1);

    assert!(history.undo_in(&mut project));
    let model = project.model(id).unwrap();
    assert_eq!((model.holes.count(), model.mesh.face_count()), (0, faces0));
    assert!(Arc::ptr_eq(model.mesh.inner(), &inner0), "Original zurück");
    assert_eq!(model.visible_faces, vec![wall.clone()]);
    assert!(history.redo_in(&mut project));
    let model = project.model(id).unwrap();
    assert_eq!((model.holes.count(), model.mesh.face_count()), (1, drilled));

    // Entfernen: Original wieder, Sichtflächen wie am Anfang
    drill_holes(&mut project, &mut history, id, Vec::new(), true, Vec::new(), false).unwrap();
    let model = project.model(id).unwrap();
    assert_eq!((model.holes.count(), model.mesh.face_count()), (0, faces0));
    assert_eq!(model.visible_faces, vec![wall]);
    assert_eq!(history.history.len(), 2);
}

/// Mit Stützen: Stützen mit Kontakt im Loch werden verworfen; neu erzeugte Stützen gehen im
/// Schritt der Löcher auf – ein ⌘Z nimmt Löcher und Stützen zurück.
#[test]
fn supports_in_hole_and_regenerated_one_step() {
    let (mut project, id) = cup_project();
    let platform = project.slice_config.platform_size;
    let mut history = History::default();
    let model = project.model(id).unwrap();
    let input = EngineInput::new(&model.mesh, &[], None);
    let (set, report) = run_generate(&input, None, &SupportParams::default(), true);
    adopt_result(model, &mut history, StateChange::GenerateSupports, (set, &report, input.frame), &platform);
    let n0 = model.supports.count();
    let faces0 = model.mesh.face_count();
    let in_hole = |m: &Model| {
        let world = to_world(&m.mesh, m.holes.list());
        let set = m.supports.active().unwrap();
        (set.supports.iter())
            .filter(|s| world.iter().any(|h| h.contains(m.supports.get(crate::core::project::supports::SupportId(s.id)).unwrap().points[0], 0.0)))
            .count()
    };
    let done = drill_holes(&mut project, &mut history, id, vec![floor_hole(1)], true, Vec::new(), false).unwrap();
    assert!(done.reply["removed_supports"].as_u64().unwrap() > 0, "{}", done.reply);
    assert_eq!(done.reply["regenerating_supports"], true);
    assert_eq!(done.tasks.len(), 2, "Netz-Analyse + Stützen generieren");
    let model = project.model(id).unwrap();
    assert_eq!(in_hole(model), 0, "keine Stütze im Loch");
    assert!(model.supports.risks().is_none(), "Risikokarte neu");
    // wie GenerateSupports nach dem Bohren: Ergebnis übernehmen
    let input = EngineInput::new(&model.mesh, &[], model.supports.active_frame().map(|(f, _)| f).as_ref());
    let (set, report) = run_generate(&input, model.supports.active(), &SupportParams::default(), true);
    adopt_result(model, &mut history, StateChange::GenerateSupports, (set, &report, input.frame), &platform);
    assert_eq!(in_hole(project.model(id).unwrap()), 0);
    assert_eq!(history.history.len(), 2, "Generieren + (Löcher und neue Stützen)");
    assert!(history.undo_in(&mut project));
    let model = project.model(id).unwrap();
    assert_eq!((model.holes.count(), model.mesh.face_count(), model.supports.count()), (0, faces0, n0));
}

/// Speichern/Laden: Löcher, Original und Herkunft überstehen; Entfernen nach dem Laden stellt
/// das Original her. Export (STL wie `export_model` und Netz für „Netz exportieren“) enthält das
/// Loch; Rahmen-Umrechnung Welt ↔ Netz stimmt.
#[test]
fn project_roundtrip_and_export() {
    let (mut project, id) = cup_project();
    let mut history = History::default();
    let faces0 = project.model(id).unwrap().mesh.face_count();
    drill_holes(&mut project, &mut history, id, vec![floor_hole(4)], false, Vec::new(), false).unwrap();
    let model = project.model(id).unwrap();
    let drilled = model.mesh.face_count();

    let mut ser = DynamicSerializer::new();
    project.serialize(&mut ser, Progress::new());
    let bytes = ser.into_inner();
    let mut back = Project::deserialize(&mut SliceDeserializer::new(&bytes), Progress::new()).unwrap();
    let m = &mut back.models[0];
    assert_eq!(m.mesh.face_count(), drilled, "Hauptnetz = gebohrt");
    assert_eq!(m.holes.list(), &[floor_hole(4)]);
    assert!(m.holes.original().is_some_and(|o| o.faces.len() == faces0));
    let platform = back.slice_config.platform_size;
    m.set_holes(Vec::new(), &platform).unwrap();
    assert_eq!(m.mesh.face_count(), faces0);

    // Export in Weltlage: wasserdicht, Loch drin
    let dir = std::env::temp_dir().join(format!("orsa-holes-export-{}", std::process::id()));
    let path = dir.join("Becher.stl");
    let model = project.model(id).unwrap();
    crate::system::live_query::write_stl(&path, &model.mesh).unwrap();
    let (read, _) = meshkit::stl::read_with_face_map(path.to_str().unwrap()).unwrap();
    assert_eq!(read.faces.len(), drilled);
    assert!(read.edge_report().watertight);
    let world = to_world(&model.mesh, model.holes.list());
    let at = Vector3::from(world[0].at_mm);
    let c = read.bounds().center();
    assert!((at.xy() - Vector3::new(c[0], c[1], 0.0).xy()).norm() < 0.05 && (at.z - read.bounds().min[2]).abs() < 0.05, "{at:?}");
    assert_eq!(model.mesh.inner().faces.len(), drilled, "„Netz exportieren“ nutzt das gebohrte Netz");
    let local = to_local(model.mesh.transformation_matrix(), model.mesh.scale(), &world).unwrap();
    assert!((Vector3::from(local[0].at_mm) - Vector3::from(floor_hole(4).at_mm)).norm() < 1e-3);
    assert!((local[0].diameter_mm - 3.0).abs() < 1e-4);
    let _ = std::fs::remove_dir_all(&dir);

    // ältere Dateien ohne Abschnitt laden wie bisher
    let plain = Project { models: vec![Model::from_mesh(Mesh::new(testmodels::cup().vertices, testmodels::cup().faces))], ..Default::default() };
    let mut ser = DynamicSerializer::new();
    plain.serialize(&mut ser, Progress::new());
    let bytes = ser.into_inner();
    let back = Project::deserialize(&mut SliceDeserializer::new(&bytes), Progress::new()).unwrap();
    assert_eq!(back.models[0].holes.count(), 0);
}

/// Vorschau ändert das Netz nicht; „Bohren“ übernimmt nur angehakte Löcher, Vorher/Nachher
/// passend dazu; Verwerfen schließt sie.
#[test]
fn preview_then_apply_selected() {
    let (mut project, id) = cup_project();
    let mut history = History::default();
    let model = project.model(id).unwrap();
    let faces0 = model.mesh.face_count();
    let side = Hole { id: 2, at_mm: [12.0, 0.0, 10.0], dir: [-1.0, 0.0, 0.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Drain };
    let effect = |holes: Vec<u32>| ZoneEffect {
        kind: analyze::PocketKind::SuctionCup,
        index: 0,
        before: 300.0,
        after: None,
        holes,
        diameter_mm: 3.0,
        preview_text: String::new(),
        result_text: String::new(),
    };
    set_preview(model, vec![floor_hole(1), side], vec![effect(vec![1]), effect(vec![2])], true);
    assert_eq!(model.mesh.face_count(), faces0, "Vorschau bohrt nicht");
    model.holes.preview.as_mut().unwrap().selected[1] = false;
    assert!(apply_preview(&mut project, &mut history, id, false).is_ok());
    let model = project.model(id).unwrap();
    assert_eq!(model.holes.list().iter().map(|h| h.id).collect::<Vec<_>>(), vec![1]);
    assert!(model.holes.preview.is_none());
    assert_eq!(model.holes.last_effects.len(), 1, "nur die Zone des angehakten Lochs");
    assert!(apply_preview(&mut project, &mut history, id, false).is_err(), "keine Vorschau mehr");
}
