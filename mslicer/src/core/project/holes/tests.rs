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

// ---------------------------------------------------------------- Oberfläche L2, L4, L5

/// Becher kopfüber (Öffnung zur Platte, Harzfalle) mit Stützen und Risikokarte.
fn trap_project() -> (Project, ModelId, History) {
    let (mut project, id) = cup_project();
    let platform = project.slice_config.platform_size;
    let mut history = History::default();
    let model = project.model(id).unwrap();
    model.set_rotation(&platform, Vector3::new(std::f32::consts::PI, 0.0, 0.0));
    model.align_to_bed();
    let input = EngineInput::new(&model.mesh, &[], None);
    let (set, report) = run_generate(&input, None, &SupportParams::default(), true);
    adopt_result(model, &mut history, StateChange::GenerateSupports, (set, &report, input.frame), &platform);
    let mut state = crate::core::state::UiState::default();
    crate::task::run_tasks(&mut project, &mut history, &mut state, Vec::new());
    assert!(project.model(id).unwrap().supports.risks().is_some(), "Risikokarte gerechnet");
    (project, id, history)
}

/// Aufgaben bis zum Ende abarbeiten.
fn run(project: &mut Project, history: &mut History, tasks: Vec<Box<dyn crate::task::Task>>) -> crate::core::state::UiState {
    let mut state = crate::core::state::UiState::default();
    crate::task::run_tasks(project, history, &mut state, tasks);
    state
}

/// L4 + L2 + L5: „Loch vorschlagen“ an der Harzfallen-Zone erzeugt im Hintergrund eine Vorschau
/// genau für diese Zone (Netz unverändert); „Bohren“ als Aufgabe ist EIN Schritt, danach steht
/// „Harzfalle behoben – 1 Loch Ø 3 mm“, keine Stütze im Loch, die Kamera fährt zum Loch, und ⌘Z
/// stellt alles her.
#[test]
fn suggest_at_trap_zone_then_drill_as_task() {
    let (mut project, id, mut history) = trap_project();
    let model = project.model(id).unwrap();
    let (inner0, faces0, steps0) = (model.mesh.inner().clone(), model.mesh.face_count(), history.history.len());
    let zone = (model.supports.risks().unwrap().zones.iter())
        .find(|z| z.kind == supportgen::RiskKind::ResinTrap)
        .expect("Harzfalle in der Risikokarte")
        .clone();
    let filter = ZoneFilter::of_zone(&zone).expect("Loch hilft bei Harzfallen");
    let mut span = zone.clone();
    span.kind = supportgen::RiskKind::Span;
    assert!(ZoneFilter::of_zone(&span).is_none(), "nur Saugnapf, Harzfalle, Hohlraum");

    // Klick 1: „Loch vorschlagen“ – im Hintergrund, danach Vorschau
    let task = crate::task::HolePreviewTask::new_preview(model, PreviewJob::Suggest(Some(filter), holes::DEFAULT_DIAMETER_MM));
    assert_eq!(model.holes.busy, Some(HoleBusy::Suggesting));
    run(&mut project, &mut history, vec![Box::new(task)]);
    let model = project.model(id).unwrap();
    assert_eq!(model.holes.busy, None);
    assert!(Arc::ptr_eq(model.mesh.inner(), &inner0) && model.mesh.face_count() == faces0, "Vorschau bohrt nicht");
    assert_eq!(history.history.len(), steps0, "Vorschau ist kein Verlaufsschritt");
    let preview = model.holes.preview.clone().expect("Vorschau offen");
    assert_eq!(preview.holes.len(), 1, "{preview:?}");
    assert_eq!(preview.holes[0].purpose, HolePurpose::Drain);
    assert!(preview.regenerate_supports, "Standard: Stützen neu erzeugen");
    let e = &preview.effects;
    assert!(e.iter().any(|e| e.kind == analyze::PocketKind::ResinTrap && e.fixed() && e.preview_text.ends_with("mm³ → keine")), "{e:#?}");

    // Klick 2: „Bohren“ – Aufgabe; der Aufruf selbst bohrt nicht (UI-Thread frei)
    let task = crate::task::DrillHoles::from_preview(model, false, None).unwrap();
    assert_eq!(model.holes.busy, Some(HoleBusy::Drilling));
    assert!(Arc::ptr_eq(model.mesh.inner(), &inner0) && model.holes.count() == 0, "Start bohrt nicht im UI-Thread");
    assert!(crate::task::DrillHoles::from_preview(model, false, None).is_err(), "nicht zweimal");
    let state = run(&mut project, &mut history, vec![Box::new(task)]);
    let model = project.model(id).unwrap();
    assert_eq!((model.holes.count(), model.holes.busy), (1, None));
    assert!(model.mesh.face_count() > faces0 && model.holes.preview.is_none());
    assert!(model.holes.wall_ranges().iter().map(|r| r[1] - r[0]).sum::<u32>() > 0, "Lochwand für den Cyan-Rand");
    let fixed: Vec<&str> = model.holes.last_effects.iter().filter(|e| e.fixed()).map(|e| e.result_text.as_str()).collect();
    assert!(fixed.contains(&"Harzfalle behoben – 1 Loch Ø 3 mm"), "{:?}", model.holes.last_effects);
    assert!(model.holes.drilled_at.is_some());
    assert!(model.supports.count() > 0, "Stützen neu erzeugt");
    let world = to_world(&model.mesh, model.holes.list());
    let set = model.supports.active().unwrap();
    assert!(set.supports.iter().all(|s| !world.iter().any(|h| h.contains(model.supports.get(crate::core::project::supports::SupportId(s.id)).unwrap().points[0], 0.0))), "keine Stütze im Loch");
    let focus = state.hole_focus.expect("Kamera fährt zum Loch (H4)");
    assert!((focus.at - Vector3::from(world[0].at_mm)).norm() < 1e-3);
    let step = history.last_step();
    assert_eq!(state.chat_notes, vec![(tr!("Drilled Hole").to_owned(), step)], "Chat wie der Verlauf (D)");
    assert!(step.is_some());
    assert_eq!(history.history.len(), steps0 + 1, "Löcher und neue Stützen: ein Schritt");
    assert_eq!(history.last_step(), step, "neue Stützen gehören zum Schritt der Löcher");
    assert!(history.undo_in(&mut project));
    assert!(history.is_undone(step.unwrap()), "„Löcher gebohrt“ ist zurückgenommen (U5)");
    let model = project.model(id).unwrap();
    assert!(Arc::ptr_eq(model.mesh.inner(), &inner0) && model.holes.count() == 0 && model.holes.last_effects.is_empty());
}

/// L5: Ein zu kleines Loch (Ø 0,5) lässt einen Rest mit „Loch zu klein?“; „Ø vergrößern“ ersetzt
/// dasselbe Loch (gleiche ID und Achse) statt ein zweites anzulegen.
#[test]
fn too_small_hole_leaves_rest_and_enlarge_replaces() {
    let (mut project, id, mut history) = trap_project();
    let model = project.model(id).unwrap();
    let PreviewOutcome { holes: suggested, .. } = compute_preview(&model.mesh, &[], &[], &PreviewJob::Suggest(None, holes::DEFAULT_DIAMETER_MM)).unwrap();
    let small = Hole { diameter_mm: 0.5, ..suggested.into_iter().find(|h| h.purpose == HolePurpose::Drain).expect("Ablauf") };
    let out = compute_preview(&model.mesh, &[], &[], &PreviewJob::Holes(vec![small.clone()])).unwrap();
    let rest = out.effects.iter().find(|e| e.kind == analyze::PocketKind::ResinTrap).expect("Harzfalle betroffen");
    assert!(!rest.fixed() && rest.result_text.contains("Loch zu klein?"), "{rest:?}");
    let task = crate::task::DrillHoles::start(model, vec![small.clone()], false, out.effects.clone(), false, None);
    run(&mut project, &mut history, vec![Box::new(task)]);
    let model = project.model(id).unwrap();
    assert!(model.holes.last_effects.iter().any(|e| !e.fixed() && e.result_text.ends_with("– Loch zu klein?")));

    // „Ø vergrößern“: Vorschau mit demselben Loch, größer; Bohren ersetzt es
    let bigger = Hole { diameter_mm: 3.0, ..small.clone() };
    set_preview(model, vec![bigger], Vec::new(), false);
    let (list, _, _) = preview_list(model).unwrap();
    assert_eq!(list.len(), 1, "ersetzt, nicht zusätzlich");
    assert_eq!((list[0].id, list[0].diameter_mm), (small.id, 3.0));
}

/// L2: Vorschau ändert das Netz nicht (Dreiecke, Netz-Daten), „Bohren“ nur mit Häkchen,
/// „Verwerfen“ stellt den Stand davor her; geänderte Auswahl rechnet Vorher/Nachher im
/// Hintergrund neu.
#[test]
fn preview_discard_and_reselect() {
    let (mut project, id, mut history) = trap_project();
    let model = project.model(id).unwrap();
    let (inner0, steps0) = (model.mesh.inner().clone(), history.history.len());
    let hole = compute_preview(&model.mesh, &[], &[], &PreviewJob::Suggest(None, holes::DEFAULT_DIAMETER_MM)).unwrap();
    assert!(!hole.holes.is_empty());
    set_preview(model, hole.holes.clone(), hole.effects.clone(), true);
    assert!(Arc::ptr_eq(model.mesh.inner(), &inner0));
    // Häkchen weg: nichts zu bohren, Vorher/Nachher wird im Hintergrund neu gerechnet
    model.holes.preview.as_mut().unwrap().selected.iter_mut().for_each(|s| *s = false);
    assert!(model.holes.preview.as_ref().unwrap().pending());
    assert!(preview_list(model).is_err(), "Kein Loch angehakt");
    let task = crate::task::HolePreviewTask::reselect(model).expect("Auswahl geändert");
    run(&mut project, &mut history, vec![Box::new(task)]);
    let model = project.model(id).unwrap();
    let p = model.holes.preview.as_ref().unwrap();
    assert!(!p.pending() && p.effects.is_empty(), "ohne Loch keine Wirkung: {:?}", p.effects);
    // wieder angehakt: Wirkung wieder da
    model.holes.preview.as_mut().unwrap().selected[0] = true;
    let task = crate::task::HolePreviewTask::reselect(model).expect("Auswahl geändert");
    assert!(crate::task::HolePreviewTask::reselect(model).is_some());
    run(&mut project, &mut history, vec![Box::new(task)]);
    let model = project.model(id).unwrap();
    let p = model.holes.preview.as_ref().unwrap();
    assert!(!p.pending() && p.effects.iter().any(|e| e.fixed()), "{:?}", p.effects);
    // Verwerfen: Vorschau weg, Netz und Verlauf wie vorher
    model.holes.preview = None;
    assert!(Arc::ptr_eq(model.mesh.inner(), &inner0) && model.holes.count() == 0);
    assert_eq!(history.history.len(), steps0);
}

/// H5: Bohrt der Assistent (Live-Kanal), heißt der Schritt „Löcher gebohrt (Assistent)“ und die
/// neu erzeugten Stützen bleiben seine – auch nach ⌘Z und ⇧⌘Z (Halt-Karte: „Vom Assistenten
/// angepasst“). Bohrt der Nutzer, gehören sie dem Menüband.
#[test]
fn drill_origin_assistant_and_user() {
    use crate::core::project::supports::Origin;
    for assistant in [true, false] {
        let (mut project, id, mut history) = trap_project();
        let model = project.model(id).unwrap();
        let hole = compute_preview(&model.mesh, &[], &[], &PreviewJob::Suggest(None, holes::DEFAULT_DIAMETER_MM)).unwrap();
        let one = hole.holes.len() == 1;
        set_preview(model, hole.holes, hole.effects, true);
        let task = crate::task::DrillHoles::from_preview(model, assistant, None).unwrap();
        run(&mut project, &mut history, vec![Box::new(task)]);
        let expect = if assistant { Origin::Assistant } else { Origin::Ribbon };
        // L3: ein Loch heißt „Loch gebohrt“; der Assistent bleibt bei „Löcher gebohrt (Assistent)“
        let label = match (assistant, one) {
            (true, _) => tr!("Drilled Holes (Assistant)"),
            (false, true) => tr!("Drilled Hole"),
            (false, false) => tr!("Drilled Holes"),
        };
        let check = |project: &mut Project, history: &History| {
            let model = project.model(id).unwrap();
            assert_eq!(model.supports.origin(), expect, "Herkunft (Assistent: {assistant})");
            assert_eq!(model.supports.from_assistant(), assistant);
            assert_eq!(history.history.back().unwrap().description().name, label);
        };
        check(&mut project, &history);
        assert!(history.undo_in(&mut project));
        assert_eq!(project.model(id).unwrap().supports.origin(), Origin::Ribbon, "vorher: eigene Stützen");
        assert!(history.redo_in(&mut project));
        check(&mut project, &history);
    }
}

// ---------------------------------------------------------------- Menüband L1, Export L6

/// L1 „Alle entfernen“ / L6 „Original wiederherstellen“: EIN Verlaufsschritt („Löcher
/// entfernt“); danach ist das Modell das Original (dasselbe Netz, ursprüngliche Dreiecksanzahl,
/// kein gemerktes Original → kein „bearbeitet“), eine offene Vorschau ist zu. ⌘Z bringt alle
/// Löcher zurück, ⇧⌘Z entfernt sie wieder. Ohne Löcher: Fehler, kein Schritt.
#[test]
fn remove_all_is_one_step_and_restores_original() {
    use crate::core::history::{Action, HoleChange};
    let (mut project, id) = cup_project();
    let mut history = History::default();
    let model = project.model(id).unwrap();
    let (faces0, inner0) = (model.mesh.face_count(), model.mesh.inner().clone());
    assert!(remove_all(&mut project, &mut history, id).is_err(), "ohne Löcher nichts zu entfernen");
    assert_eq!(history.history.len(), 0);

    let side = Hole { id: 2, at_mm: [12.0, 0.0, 10.0], dir: [-1.0, 0.0, 0.0], diameter_mm: 3.0, depth_mm: 3.0, purpose: HolePurpose::Drain };
    drill_holes(&mut project, &mut history, id, vec![floor_hole(1), side], false, Vec::new(), false).unwrap();
    let model = project.model(id).unwrap();
    let (drilled, list) = (model.mesh.face_count(), model.holes.list().to_vec());
    assert!(drilled > faces0 && list.len() == 2 && model.holes.original().is_some());
    set_preview(model, vec![floor_hole(3)], Vec::new(), false);

    let done = remove_all(&mut project, &mut history, id).unwrap();
    assert_eq!((done.reply["holes"].as_u64(), done.reply["triangles"].as_u64()), (Some(0), Some(faces0 as u64)));
    assert_eq!(history.history.len(), 2, "Bohren + Entfernen");
    assert!(
        matches!(history.history.back(), Some(Action::ModelState { change: StateChange::Holes { kind: HoleChange::Removed, assistant: false, .. }, .. })),
        "ein Schritt „Löcher entfernt“"
    );
    let original = |m: &Model| {
        assert_eq!((m.holes.count(), m.mesh.face_count()), (0, faces0), "ursprüngliche Dreiecksanzahl");
        assert!(Arc::ptr_eq(m.mesh.inner(), &inner0), "dasselbe Netz wie vor dem Bohren");
        assert!(m.holes.original().is_none() && m.holes.wall_ranges().is_empty(), "nicht mehr bearbeitet");
    };
    let model = project.model(id).unwrap();
    original(model);
    assert!(model.holes.preview.is_none() && model.holes.drilled_at.is_none(), "Vorschau zu, keine Rückmeldung „behoben“");
    assert!(remove_all(&mut project, &mut history, id).is_err(), "zweimal geht nicht");
    assert_eq!(history.history.len(), 2);

    // ⌘Z: beide Löcher wieder da; ⇧⌘Z: wieder das Original
    assert!(history.undo_in(&mut project));
    let model = project.model(id).unwrap();
    assert_eq!((model.holes.list(), model.mesh.face_count()), (&list[..], drilled));
    assert!(model.holes.original().is_some_and(|o| Arc::ptr_eq(o, &inner0)));
    assert!(history.redo_in(&mut project));
    original(project.model(id).unwrap());
    // ganz zurück: vor dem Bohren
    assert!(history.undo_in(&mut project) && history.undo_in(&mut project));
    original(project.model(id).unwrap());
}

/// L1: Ø-Feld 1,5–8 mm (1,5 = kleinster Ø, durch den Harz noch abläuft); Unsinn ergibt den
/// Standard. Vorschläge bekommen den gewünschten Ø – außer die Engine musste kleiner werden.
#[test]
fn ribbon_diameter_clamp_and_suggestions() {
    assert_eq!(RIBBON_DIAMETER, holes::MIN_DRAIN_DIAMETER_MM..=8.0);
    assert_eq!(*RIBBON_DIAMETER.start(), 1.5);
    for (d, want) in [(3.0, 3.0), (1.5, 1.5), (1.49, 1.5), (0.5, 1.5), (-2.0, 1.5), (8.0, 8.0), (12.0, 8.0), (5.25, 5.25)] {
        assert_eq!(clamp_diameter(d), want, "{d}");
    }
    for d in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(clamp_diameter(d), holes::DEFAULT_DIAMETER_MM);
    }
    // Engine mit Standard-Ø: der gewünschte; Engine kleiner (passt nicht): höchstens ihr Ø
    assert_eq!(suggested_diameter(3.0, 3.0), 3.0);
    assert_eq!(suggested_diameter(3.0, 5.0), 5.0);
    assert_eq!(suggested_diameter(3.0, 0.2), 1.5);
    assert_eq!(suggested_diameter(2.5, 3.0), 2.5);
    assert_eq!(suggested_diameter(2.5, 2.0), 2.0);
    assert_eq!(suggested_diameter(2.0, 6.0), 2.0);

    // „Löcher vorschlagen“ mit Ø 4: gleiche Orte, Ø nach der Regel (Weltlage)
    let (project, id, _) = trap_project();
    let model = &project.models[project.models.iter().position(|m| m.id == id).unwrap()];
    let base = compute_preview(&model.mesh, &[], &[], &PreviewJob::Suggest(None, holes::DEFAULT_DIAMETER_MM)).unwrap();
    let big = compute_preview(&model.mesh, &[], &[], &PreviewJob::Suggest(None, 4.0)).unwrap();
    assert!(!base.holes.is_empty() && base.holes.len() == big.holes.len());
    for (a, b) in base.holes.iter().zip(&big.holes) {
        assert_eq!(a.at_mm, b.at_mm);
        let (wa, wb) = (to_world(&model.mesh, std::slice::from_ref(a)), to_world(&model.mesh, std::slice::from_ref(b)));
        assert!((wb[0].diameter_mm - suggested_diameter(wa[0].diameter_mm, 4.0)).abs() < 1e-3, "{} → {}", wa[0].diameter_mm, wb[0].diameter_mm);
    }
    assert!(!big.effects.is_empty(), "Vorher/Nachher mit dem neuen Ø");
}

/// L1: Ø-Feld bei offener Vorschau – Löcher mit dem Ø in Weltlage (bei skaliertem Modell im Netz
/// entsprechend kleiner), Ort und Richtung bleiben.
#[test]
fn resized_preview_holes_follow_scale() {
    let (mut project, id) = cup_project();
    let platform = project.slice_config.platform_size;
    let model = project.model(id).unwrap();
    model.set_scale(&platform, Vector3::repeat(2.0));
    let list = vec![floor_hole(1), Hole { id: 2, diameter_mm: 2.0, ..floor_hole(2) }];
    let out = resized(&model.mesh, &list, 5.0);
    assert_eq!(out.len(), 2);
    for (a, b) in list.iter().zip(&out) {
        assert_eq!((a.id, a.at_mm, a.dir, a.depth_mm), (b.id, b.at_mm, b.dir, b.depth_mm));
        assert!((b.diameter_mm - 2.5).abs() < 1e-4, "Netz: 5 mm / Skalierung 2");
        assert!((to_world(&model.mesh, std::slice::from_ref(b))[0].diameter_mm - 5.0).abs() < 1e-3);
    }
    assert!(resized(&model.mesh, &list, 20.0).iter().all(|h| (h.diameter_mm - 4.0).abs() < 1e-4), "begrenzt auf 8 mm");
}

/// L1/L6 mit Stützen: „Alle entfernen“ erzeugt die Stützen mit denselben Einstellungen neu (wie
/// das Bohren) – ein Verlaufsschritt. Danach dieselben Stützen und Risiken wie vor dem Bohren
/// (keine Lücke, wo das Loch war); ⌘Z bringt Löcher und die Stützen des gebohrten Modells zurück.
#[test]
fn remove_all_regenerates_supports_in_one_step() {
    let (mut project, id, mut history) = trap_project();
    let zones = |m: &Model| {
        let mut z: Vec<String> = m.supports.risks().expect("Risikokarte").zones.iter().map(|z| format!("{:?} {:?}", z.kind, z.level)).collect();
        z.sort();
        z
    };
    let model = project.model(id).unwrap();
    let (supports0, zones0, params0) = (model.supports.snapshot(), zones(model), model.supports.active().unwrap().params.clone());
    let out = compute_preview(&model.mesh, &[], &[], &PreviewJob::Suggest(None, holes::DEFAULT_DIAMETER_MM)).unwrap();
    let task = crate::task::DrillHoles::start(model, out.holes, true, out.effects, false, None);
    run(&mut project, &mut history, vec![Box::new(task)]);
    let model = project.model(id).unwrap();
    assert!(model.holes.count() > 0 && model.supports.count() > 0);
    let (drilled_supports, drilled_faces, steps) = (model.supports.snapshot(), model.mesh.face_count(), history.history.len());
    assert!(!drilled_supports.same_set(&supports0), "Stützen zum gebohrten Netz");

    let done = remove_all(&mut project, &mut history, id).unwrap();
    assert_eq!(done.reply["regenerating_supports"], true, "{}", done.reply);
    assert_eq!(done.tasks.len(), 2, "Netz-Analyse + Stützen generieren");
    run(&mut project, &mut history, done.tasks);
    assert_eq!(history.history.len(), steps + 1, "Entfernen und neue Stützen: ein Schritt");
    let model = project.model(id).unwrap();
    assert_eq!(model.holes.count(), 0);
    assert_eq!(format!("{:?}", model.supports.active().unwrap().params), format!("{params0:?}"), "dieselben Einstellungen");
    assert!(model.supports.snapshot().same_set(&supports0), "Stützen wie vor dem Bohren");
    assert_eq!(zones(model), zones0, "nur die ursprünglichen Risiken (kein freier Überhang)");

    assert!(history.undo_in(&mut project));
    let model = project.model(id).unwrap();
    assert!(model.holes.count() > 0 && model.mesh.face_count() == drilled_faces);
    assert!(model.supports.snapshot().same_set(&drilled_supports), "Löcher und vorige Stützen zusammen zurück");
    assert!(history.redo_in(&mut project));
    let model = project.model(id).unwrap();
    assert!(model.holes.count() == 0 && model.supports.snapshot().same_set(&supports0));
}

/// D: Die Chat-Zeile lautet wie der Verlaufsschritt.
#[test]
fn change_note_matches_history() {
    use crate::core::history::HoleChange as C;
    assert_eq!(change_note(C::Drilled, true, 1), tr!("Drilled Hole"));
    assert_eq!(change_note(C::Changed, true, 3), tr!("Changed Hole"));
    assert_eq!(change_note(C::Removed, true, 2), tr!("Removed Hole"));
    assert_eq!(change_note(C::Drilled, false, 2), format!("{} 2", tr!("Holes drilled:")));
    assert_eq!(change_note(C::Removed, false, 0), tr!("Removed Holes"));
    assert_eq!(change_note(C::Changed, false, 2), tr!("Changed Holes"));
}
