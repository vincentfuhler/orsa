use std::collections::HashMap;

use egui::{Button, Ui, Widget};
use egui_phosphor::regular::LINE_SEGMENT;
use nalgebra::Vector3;
use slicer::geometry::mesh::Mesh;
use supportgen::{EditOp, Source, Support, SupportParams, SupportSet};

use crate::{
    core::{
        App,
        project::{model::ModelId, supports::Frame, Project},
    },
    interface::{components::grid, popup::Popup},
    task::{BuildAccelerationStructures, GenerateSupports, TaskManager},
};

/// Ab so vielen gesperrten (eigenen) Stützen fragt „Stützen generieren“ nach, ob sie bleiben.
pub const ASK_LOCKED_ABOVE: usize = 10;

/// ORSA: Fenster „Stützen – Erweitert“ (Menüband › Stützen › Voreinstellung): Werte der Engine
/// in Alltagsnamen, Fachbegriff im Tooltip. Ändern erzeugt nichts neu (Hinweis in der Karte).
pub fn advanced(app: &mut App, ui: &mut Ui) {
    let config = &mut app.project.support_config;
    let p = &mut config.params;
    let mm = |ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, speed: f64| {
        crate::interface::components::drag_value(v).speed(speed).range(range).suffix(" mm").ui(ui)
    };

    ui.collapsing(tr!("Where to Support"), |ui| {
        grid("support_adv_where").show(ui, |ui| {
            ui.label(tr!("Support from slope"));
            crate::interface::components::drag_value(&mut p.soft_angle_deg)
                .range(10.0..=89.0)
                .suffix("°")
                .ui(ui)
                .on_hover_text(tr!("Downward faces flatter than this angle to the horizontal get supports. Larger = steeper faces are supported too. (soft overhang angle)"));
            ui.end_row();

            ui.label(tr!("Full density up to"));
            crate::interface::components::drag_value(&mut p.critical_angle_deg)
                .range(10.0..=89.0)
                .suffix("°")
                .ui(ui)
                .on_hover_text(tr!("Up to this slope supports stand at full density; between this and the angle above they become fewer. (critical overhang angle)"));
            ui.end_row();

            ui.label(tr!("Minimum hold"));
            crate::interface::components::drag_value(&mut p.min_hold_pct)
                .range(0.0..=10.0)
                .speed(0.05)
                .suffix(" %")
                .ui(ui)
                .on_hover_text(tr!("How much tip area must hold each layer, in percent of the area pulled off the film. More = more or thicker tips. 0 = no check. (minimum hold ratio q_min)"));
            ui.end_row();

            ui.label(tr!("Spacing"));
            mm(ui, &mut p.spacing_mm, 0.5..=20.0, 0.05)
                .on_hover_text(tr!("Distance between supports under downward faces. Smaller = more supports, firmer hold. (grid spacing)"));
            ui.end_row();

            ui.label(tr!("Allow on the model"));
            ui.checkbox(&mut p.allow_on_model, "")
                .on_hover_text(tr!("Supports may stand on lower parts of the model (leaves marks there too)."));
            ui.end_row();

            ui.label(tr!("Keep off visible faces"));
            ui.checkbox(&mut p.avoid_cosmetic, "")
                .on_hover_text(tr!("No regular supports on faces marked as visible. Islands still get one."));
            ui.end_row();

            ui.label(tr!("Skip closed cavities"));
            ui.checkbox(&mut p.skip_closed_cavities, "")
                .on_hover_text(tr!("No supports inside closed hollow spaces – they could not be removed."));
            ui.end_row();

            ui.label(tr!("Island repair rounds"));
            crate::interface::components::drag_value(&mut p.island_passes)
                .range(0..=10)
                .ui(ui)
                .on_hover_text(tr!("How often parts without hold are found and supported after generating. (island passes)"));
            ui.end_row();
        });
    });

    ui.collapsing(tr!("Support Shape"), |ui| {
        grid("support_adv_shape").show(ui, |ui| {
            ui.label(tr!("Tip Ø"));
            mm(ui, &mut p.tip_diameter_mm, 0.1..=2.0, 0.01)
                .on_hover_text(tr!("Thickness where the support touches the model. Larger holds better but leaves bigger marks. (tip diameter)"));
            ui.end_row();

            ui.label(tr!("Largest tip Ø"));
            mm(ui, &mut p.tip_diameter_max_mm, 0.1..=2.0, 0.01)
                .on_hover_text(tr!("Tips may grow up to this size where the hold check asks for more. (maximum tip diameter)"));
            ui.end_row();

            ui.label(tr!("Support Ø"));
            mm(ui, &mut p.shaft_diameter_mm, 0.2..=5.0, 0.01)
                .on_hover_text(tr!("Thickness of the support itself. (shaft diameter)"));
            ui.end_row();

            ui.label(tr!("Foot Ø"));
            mm(ui, &mut p.base_diameter_mm, 0.5..=10.0, 0.05)
                .on_hover_text(tr!("Width of the foot on the raft. (base diameter)"));
            ui.end_row();

            ui.label(tr!("Tip length"));
            mm(ui, &mut p.tip_length_mm, 0.2..=5.0, 0.05)
                .on_hover_text(tr!("Length of the tapered tip. (tip length)"));
            ui.end_row();

            ui.label(tr!("Tip depth"));
            mm(ui, &mut p.tip_penetration_mm, 0.0..=1.0, 0.01)
                .on_hover_text(tr!("How far the tip reaches into the model for a firm connection. (tip penetration)"));
            ui.end_row();

            ui.label(tr!("Roundness"));
            crate::interface::components::drag_value(&mut p.segments)
                .range(6..=64)
                .ui(ui)
                .on_hover_text(tr!("Number of sides of each support. More = rounder, larger files. (segments)"));
            ui.end_row();
        });
    });

    ui.collapsing(tr!("Raft"), |ui| {
        grid("support_adv_raft").show(ui, |ui| {
            ui.label(tr!("Lift off Plate"));
            mm(ui, &mut p.lift_mm, 0.0..=50.0, 0.1)
                .on_hover_text(tr!("Gap between raft and the lowest point of the model. (lift)"));
            ui.end_row();

            ui.label(tr!("Raft thickness"));
            mm(ui, &mut p.raft_thickness_mm, 0.0..=10.0, 0.05)
                .on_hover_text(tr!("Thickness of the base plate under the supports. (raft thickness)"));
            ui.end_row();

            ui.label(tr!("Raft margin"));
            mm(ui, &mut p.raft_margin_mm, 0.0..=10.0, 0.05)
                .on_hover_text(tr!("How far the raft reaches beyond the feet. (raft margin)"));
            ui.end_row();
        });
    });

    ui.add_space(6.0);
    let changed = config.customized();
    let label = format!("{} ({})", tr!("Reset to Preset"), preset_name(config.preset));
    if ui
        .add_enabled(changed, Button::new(label))
        .on_hover_text(tr!("Set all values back to the chosen preset. Existing supports stay until you generate again."))
        .clicked()
    {
        let preset = config.preset;
        config.select(preset);
    }
}

/// Anzeigename eines Presets.
pub fn preset_name(preset: supportgen::Preset) -> &'static str {
    match preset {
        supportgen::Preset::Fine => crate::i18n::tr_ctx("support preset", "Fine"),
        supportgen::Preset::Normal => crate::i18n::tr_ctx("support preset", "Normal"),
        supportgen::Preset::Heavy => crate::i18n::tr_ctx("support preset", "Heavy"),
    }
}

/// Einstellungen weichen von den vorhandenen Stützen des Modells ab („neu generieren“). Stützen,
/// die der Assistent angepasst hat, laden nicht zum Neu-Generieren ein (es würde die Anpassungen
/// verwerfen) – dort zeigt die Halt-Karte „Vom Assistenten angepasst“.
pub fn settings_changed(project: &Project, model: usize) -> bool {
    let model = &project.models[model];
    if model.supports.from_assistant() {
        return false;
    }
    (model.supports.active()).is_some_and(|set| {
        !crate::core::project::same_params(&set.params, &project.support_config.params)
    })
}

/// mslicer-ai: gewählte Stützen löschen (Menüband › Stützen › Manuell).
/// ORSA: je Modell EIN Verlaufsschritt (⌘Z bringt die Stützen zurück).
pub fn delete_selected(app: &mut App) {
    use crate::core::history::{ModelState, StateChange};
    let selected = &mut app.state.selected_supports;
    let mut before: Vec<(_, ModelState)> = Vec::new();
    for support in selected.iter() {
        if let Some(model) = app.project.model(support.model) {
            if !before.iter().any(|(id, _)| *id == model.id) {
                before.push((model.id, ModelState::of(model)));
            }
            model.supports.remove(support.support);
        }
    }
    selected.clear();
    for (id, state) in before {
        if app.project.models.iter().any(|m| m.id == id && ModelState::of(m) != state) {
            app.history.track_state(id, StateChange::DeleteSupports, state, false);
        }
    }
}

/// Was „Stützen generieren“ vorher fragt.
#[derive(Debug, PartialEq)]
pub enum GenerateAsk {
    /// gleich erzeugen (gesperrte bleiben)
    No,
    /// mehr als [`ASK_LOCKED_ABOVE`] gesperrte: behalten oder alle neu?
    Locked(usize),
    /// vom Assistenten angepasst: Neu-Generieren verwirft das (mit Anzahl gesperrter, falls
    /// zusätzlich zu fragen)
    Assistant(Option<usize>),
}

/// Rückfrage vor „Stützen generieren“ für Modell `model`.
pub fn generate_ask(project: &Project, model: usize) -> GenerateAsk {
    let supports = &project.models[model].supports;
    let locked = supports.active().map_or(0, |s| s.locked().count());
    let locked = (locked > ASK_LOCKED_ABOVE).then_some(locked);
    match (supports.from_assistant(), locked) {
        (true, locked) => GenerateAsk::Assistant(locked),
        (false, Some(n)) => GenerateAsk::Locked(n),
        (false, None) => GenerateAsk::No,
    }
}

/// ORSA: „Stützen generieren“ mit der Engine (gleiches Netz und gleiche Werte wie bei Claude).
/// Mehr als [`ASK_LOCKED_ABOVE`] gesperrte Stützen: erst fragen, ob sie bleiben. Stützen vom
/// Assistenten: erst fragen, ob seine Anpassungen verworfen werden sollen (⌘Z holt sie zurück).
pub fn generate_support(app: &mut App, model: usize) {
    if app.project.models[model].is_tool_part() {
        return;
    }
    let id = app.project.models[model].id;
    let (assistant, locked) = match generate_ask(&app.project, model) {
        GenerateAsk::No => {
            start_generate(&mut app.project, &mut app.tasks, id, true);
            return;
        }
        GenerateAsk::Locked(n) => (false, Some(n)),
        GenerateAsk::Assistant(n) => (true, n),
    };
    let mut lines = Vec::new();
    if assistant {
        lines.push(tr!("The assistant adjusted these supports. Generating again discards that.").to_owned());
    }
    if let Some(n) = locked {
        lines.push(format!("{} {}", n, tr!("own supports – keep them?")));
    }
    Popup::new(tr!("Generate Supports"), move |app, ui| {
        ui.add_space(6.0);
        for line in &lines {
            ui.label(line);
        }
        ui.add_space(8.0);
        let (mut keep, mut renew, mut cancel) = (false, false, false);
        // Esc = Abbrechen, Return = hervorgehobene Aktion (Popup-System)
        if locked.is_some() {
            crate::interface::popup::dialog_buttons(
                ui,
                [
                    (tr!("Cancel"), &mut || cancel = true),
                    (tr!("Generate All New"), &mut || renew = true),
                    (tr!("Keep"), &mut || keep = true),
                ],
                2,
            );
        } else {
            crate::interface::popup::dialog_buttons(
                ui,
                [(tr!("Cancel"), &mut || cancel = true), (tr!("Generate Again"), &mut || keep = true)],
                1,
            );
        }
        if keep || renew {
            start_generate(app.project, app.tasks, id, keep);
        }
        keep || renew || cancel
    })
    .open(&mut app.popup);
}

/// Startet die Erzeugung im Hintergrund (Ergebnis ersetzt die Stützen des Modells).
pub fn start_generate(project: &mut Project, tasks: &mut TaskManager, model: ModelId, keep_locked: bool) {
    let params = project.support_config.params.clone();
    if let Some(model) = project.model(model) {
        // ORSA: Werkzeugteile (Griff, Kalibrier-Testkörper) bleiben ohne Stützen
        if model.is_tool_part() {
            return;
        }
        model.supports.error = None;
        tasks.add(GenerateSupports::generate(model, params, keep_locked));
    }
}

/// Stütze unter dem Mauszeiger (Weltlage): Vorschau-Netz und die Änderung für die Engine.
struct Placement {
    model: ModelId,
    preview: Mesh,
    op: EditOp,
}

/// Rahmen für ein Modell: der seiner Stützen oder – ohne Stützen – der, den „Generieren“ jetzt
/// anlegen würde (Hülle in Weltlage).
fn frame_for(model: &crate::core::project::model::Model) -> (Frame, f32) {
    if let Some(frame) = model.supports.active_frame() {
        return frame;
    }
    let b = &model.bounds;
    let corner = Vector3::new((b.min.x + b.max.x) * 0.5, (b.min.y + b.max.y) * 0.5, b.min.z);
    let frame = Frame {
        rotation: model.mesh.rotation().into(),
        scale: model.mesh.scale().into(),
        anchor: (corner - model.mesh.position()).into(),
    };
    (frame, 0.0)
}

fn placement_under_cursor(app: &App) -> Option<Placement> {
    let (pos, dir) = app.hovered_ray()?;
    let mut best: Option<(f32, Placement)> = None;
    for model in app.project.models.iter().filter(|m| !m.hidden) {
        let Some(bvh) = model.bvh.as_ref() else { continue };
        let Some(hit) = bvh.intersect_ray(&model.mesh, pos, dir) else { continue };
        let normal = model.mesh.transform_normal(&model.mesh.normal(hit.face));
        if normal.z >= 0.0 {
            continue; // nur Unterseiten
        }
        let world = model.mesh.transform(&hit.position);
        let distance = (world - pos).norm();
        if best.as_ref().is_some_and(|(d, _)| *d <= distance) {
            continue;
        }

        let (frame, dz) = frame_for(model);
        let position = model.mesh.position();
        let params: SupportParams = match model.supports.active() {
            Some(set) => set.params.clone(),
            None => app.project.support_config.params.clone(),
        };
        let mut set = SupportSet::new([0.0; 3], params);
        if let Some(existing) = model.supports.active() {
            set.raft = existing.raft;
        }
        let contact = frame.to_analysis(world, position, dz);
        // Landung: Modell darunter (senkrecht), sonst Raft
        let below = bvh
            .intersect_ray(&model.mesh, world - Vector3::z() * 0.02, -Vector3::z())
            .map(|h| model.mesh.transform(&h.position).z - position.z - frame.anchor[2]);
        let landing = match below {
            Some(z) if !set.params.allow_on_model || contact.z - z < 1.0 => continue,
            Some(z) => Some(z),
            None => None,
        };
        let p = &set.params;
        let support = Support {
            id: 0,
            contact: contact.into(),
            normal: None,
            landing: [contact.x, contact.y, landing.unwrap_or(-set.raft.lift_mm)],
            on_model: landing.is_some(),
            tip_diameter_mm: p.tip_diameter_mm,
            shaft_diameter_mm: p.shaft_diameter_mm,
            base_diameter_mm: p.base_diameter_mm,
            source: Source::Manual,
            cosmetic: false,
            locked: true,
            group: None,
        };
        set.push(support);
        let (raw, ranges) = supportgen::print_meshes(&set);
        let end = ranges.supports.first().map_or(0, |r| r.faces.end as usize);
        let vertices = (raw.vertices.iter())
            .map(|v| frame.to_world(&set, *v, position, dz))
            .collect();
        let faces = raw.faces[..end].to_vec();
        let op = EditOp::Add { x: contact.x, y: contact.y, z: Some(contact.z), tip_diameter_mm: None, shaft_diameter_mm: None };
        best = Some((distance, Placement { model: model.id, preview: Mesh::new(vertices, faces), op }));
    }
    best.map(|(_, p)| p)
}

/// Werkzeug „Stützen setzen“: Vorschau unter dem Mauszeiger, Klick setzt eine Stütze mit der
/// Engine (`apply_edits`, gesperrt – bleibt beim Neu-Generieren).
pub fn manual_support_placement(app: &mut App, clicked: bool) {
    if app.state.workspace.is_moving {
        return;
    }
    let placement = placement_under_cursor(app);
    if clicked
        && let Some(Placement { model, op, .. }) = &placement
        && let Some(model) = app.project.models.iter().find(|m| m.id == *model)
    {
        let params = app.project.support_config.params.clone();
        app.tasks.add(GenerateSupports::edit(model, vec![op.clone()], params));
    }
    app.state.support_preview = placement.map(|p| p.preview);
}

#[allow(dead_code)]
fn prepare(app: &mut App, ui: &mut Ui) {
    let active = (app.project.models.iter()).any(|model| !model.has_acceleration_structures());
    let button = Button::new(cat!(LINE_SEGMENT, tr!(" Prepare All")));
    if ui.add_enabled(active, button).clicked() {
        let mut meshes = HashMap::new();
        for model in app.project.models.iter() {
            if !model.has_acceleration_structures() {
                meshes.entry(model.mesh.mesh_id()).or_insert(&model.mesh);
            }
        }

        for mesh in meshes.into_values() {
            app.tasks.add(BuildAccelerationStructures::new_mesh(
                mesh.mesh_id(),
                mesh.inner().clone(),
            ));
        }
    }
}
