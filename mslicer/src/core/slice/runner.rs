use std::{sync::Arc, thread};

use clone_macro::clone;
use const_format::concatcp;
use egui_phosphor::regular::CARET_RIGHT;
use nalgebra::Vector3;
use parking_lot::Mutex;
use tracing::info;

use crate::{
    core::{
        App,
        project::model::Model,
        slice::{InteractivePreviews, SliceOperation},
        state::PreviewModel,
    },
    interface::{
        popup::{Popup, PopupIcon},
    },
    render::camera::Camera,
};
use common::{
    progress::CombinedProgress,
    slice::{SliceConfig, SliceMode},
    units::{Milimeter, Milimeters},
};
use slicer::{
    geometry::{bounds::Bounds3D, mesh::Mesh},
    slicer::{Slicer, SlicerModel},
};

impl App {
    /// Slicen (⌘R, Knöpfe). ORSA (D2): ohne bewusst gewählten Drucker erst einmal „Slicen für
    /// …?“ fragen ([`crate::interface::printer_select::may_slice`]).
    pub fn slice(&mut self) {
        if crate::interface::printer_select::may_slice(self) {
            self.slice_now();
        }
    }

    /// Slicen ohne Rückfrage.
    pub fn slice_now(&mut self) {
        let device = &self.render_state.device;
        let platform_mm = self.project.slice_config.platform_size;
        // ORSA (T3a): Werkzeugteile ohne Stützen und Raft, Fuß auf der Platte
        let meshes = slice_inputs(&mut self.project.models, &platform_mm);
        let support_previews: Vec<_> = (self.project.models.iter_mut())
            .filter(|x| !x.hidden)
            .map(|x| {
                (!x.is_tool_part())
                    .then(|| x.supports.preview(device, crate::render::workspace::model::SUPPORT_COLOR))
                    .flatten()
            })
            .collect();

        if meshes.is_empty() {
            const NO_MODELS_ERROR: &str = concatcp!(
                "There are no models to slice. Add one by going to File ",
                CARET_RIGHT,
                " Import Model or drag and drop a model file into the workspace."
            );
            Popup::simple(tr!("Empty Workspace"), PopupIcon::Error, NO_MODELS_ERROR)
                .open(&mut self.popup);
            return;
        }

        info!("Starting slicing operation");

        // ORSA: gebohrte Löcher (Weltlage) für die Prüfung nach dem Slicen
        let hole_refs: Vec<crate::core::slice::hole_check::HoleRef> = (self.project.models.iter())
            .filter(|m| !m.hidden)
            .flat_map(|m| {
                let world = crate::core::project::holes::to_world(&m.mesh, m.holes.list());
                world.into_iter().enumerate().map(|(k, hole)| crate::core::slice::hole_check::HoleRef { model: m.name.clone(), number: k + 1, hole })
            })
            .collect();
        let slice_config = self.project.slice_config.clone();

        // Transform models from world-space to platform-space
        let mut preview_models = Vec::new();
        let mut bounds = Bounds3D::empty();
        let mut parts = Vec::new();
        for ((supports, mut model), support_preview) in meshes.into_iter().zip(support_previews) {
            bounds.extend(&model.bounds);
            preview_models.push(PreviewModel::for_model(device, &mut model));
            if supports.is_some()
                && let Some(preview) = support_preview
            {
                preview_models.push(preview);
            }
            parts.push((model.mesh, supports, model.exposure));
        }
        let (out, triangles) = slicer_models(parts, &slice_config);

        let preview = &self.config.render.preview;

        let aspect = preview.size.x as f32 / preview.size.y as f32;
        let (target, radius) = bounds.bounding_sphere();
        let mut camera = Camera {
            fov: preview.fov,
            target,
            ..Default::default()
        };
        camera.visible_sphere(aspect, radius);

        let previews = InteractivePreviews {
            camera: Mutex::new(camera),
            models: preview_models,
        };

        let slicer = Slicer::new(slice_config, out);
        let post_process = CombinedProgress::new();
        let slice_operation =
            SliceOperation::new(slicer.progress(), post_process.clone(), Some(previews));
        self.slice_operation.replace(slice_operation);
        // mslicer-ai: neues Ergebnis ist noch nicht gespeichert/gesendet
        self.state.print_exported = false;
        self.panels.show_layers();

        let triangles = Some(triangles);
        thread::spawn(clone!(
            [
                { self.slice_operation } as slice_operation,
                { self.project.post_processing } as post_processing
            ],
            move || {
                let slice_operation = slice_operation.as_ref().unwrap();

                match slicer.slice_config.mode {
                    SliceMode::Raster => {
                        let mut layers = slicer.slice_raster();
                        let mut config = slicer.slice_config;

                        post_processing.process(&mut config, &mut layers, post_process);
                        if !hole_refs.is_empty() {
                            let size = config.platform_size.xy().map(|x| x.get::<Milimeter>());
                            let check = crate::core::slice::hole_check::check_holes(&hole_refs, &layers, config.platform_resolution, size);
                            if !check.closed.is_empty() {
                                info!("Holes closed in the slice: {:?}", check.closed);
                            }
                            *slice_operation.hole_check.lock() = Some(check);
                        }
                        slice_operation.add_raster_result(config, layers, triangles);
                    }
                    SliceMode::Vector => {
                        let layers = slicer.slice_vector();
                        slice_operation.add_vector_result(
                            slicer.slice_config,
                            Arc::new(layers),
                            triangles,
                        );
                    }
                }
            }
        ));
    }
}

/// ORSA (T3a): zu slicende Modelle (ohne ausgeblendete) samt Stützen-Netz in Weltlage.
/// Werkzeugteile (Griff, Kalibrier-Testkörper) bekommen weder Stützen noch Raft und liegen mit dem
/// Fuß auf der Platte (Unterkante z = 0) – auch wenn sie (ältere Projektdatei, Assistent) Stützen
/// oder eine Anhebung hätten. Die Szene bleibt unverändert (Kopien).
pub(crate) fn slice_inputs(models: &mut [Model], platform: &Vector3<Milimeters>) -> Vec<(Option<Mesh>, Model)> {
    (models.iter_mut())
        .filter(|m| !m.hidden)
        .map(|m| {
            if m.is_tool_part() {
                let mut copy = m.clone();
                let lift = Bounds3D::from_mesh(&copy.mesh).min.z;
                if lift != 0.0 {
                    let pos = copy.mesh.position() - Vector3::z() * lift;
                    copy.set_position(platform, pos);
                }
                (None, copy)
            } else {
                (m.supports.mesh().as_ref().map(|x| x.0.clone()), m.clone())
            }
        })
        .collect()
}

/// Netze (Modell, ggf. Stützen-Netz, Belichtung) von Weltlage (mm) in Plattform-Pixel für den
/// Slicer; dazu die Zahl der Dreiecke.
pub(crate) fn slicer_models(parts: Vec<(Mesh, Option<Mesh>, u8)>, config: &SliceConfig) -> (Vec<SlicerModel>, u64) {
    let slice_height = config.slice_height.get::<Milimeter>();
    let platform_size = (config.platform_size.xy()).map(|x| x.get::<Milimeter>());
    let platform = config.platform_resolution.cast::<f32>();
    let mm_to_px = platform.component_div(&platform_size).push(1.0);
    let offset = (platform / 2.0).push(-slice_height / 2.0);

    let mut out = Vec::new();
    let mut triangles = 0;
    for (mesh, supports, exposure) in parts {
        for mut mesh in std::iter::once(mesh).chain(supports) {
            transform_mesh(&mut mesh, mm_to_px, offset);
            triangles += mesh.face_count() as u64;
            let bounds = Bounds3D::from_mesh(&mesh); // todo: no need to reaclc since only translation and scale are applied
            out.push(SlicerModel { mesh, bounds, exposure });
        }
    }
    (out, triangles)
}

pub(crate) fn transform_mesh(mesh: &mut Mesh, mm_to_px: Vector3<f32>, offset: Vector3<f32>) {
    mesh.set_scale_unchecked(mesh.scale().component_mul(&mm_to_px));
    mesh.set_position_unchecked(mesh.position().component_mul(&mm_to_px) + offset);
    mesh.update_transformation_matrix();
}

#[cfg(test)]
mod tests {
    use common::{slice::SliceConfig, units::Milimeters};
    use nalgebra::{Vector2, Vector3};
    use slicer::{geometry::mesh::Mesh, slicer::Slicer};

    use super::{slice_inputs, slicer_models};
    use crate::core::{
        calibration::body::Body,
        project::{
            model::{Model, ToolPart},
            supports::{EngineInput, Origin},
        },
    };

    /// T3a: Werkzeugteile (Griff, Kalibrier-Testkörper) werden ohne Raft und ohne Anhebung
    /// geslict – auch wenn sie (ältere Projektdatei) Stützen samt Raft hätten und angehoben
    /// wären: kein Stützen-Netz, Unterkante z = 0, die erste Schicht ist der Fuß (nicht leer, nicht
    /// größer als seine Grundfläche). Ein gewöhnliches Modell mit denselben Stützen behält den
    /// Raft.
    #[test]
    fn tool_parts_slice_on_plate_without_raft() {
        let platform = Vector3::new(100.0f32, 60.0, 100.0).map(Milimeters::new);
        let mut config = SliceConfig::default();
        config.platform_resolution = Vector2::new(1000, 600);
        config.platform_size = platform;
        config.slice_height = Milimeters::new(0.05);
        let px_per_mm2 = 10.0 * 10.0;

        let bodies: [(ToolPart, Body); 2] = [
            (ToolPart::TankGrip, crate::core::tank_cleaning::build(60.0).unwrap()),
            (ToolPart::CalibrationBody, crate::core::calibration::body::build(1).unwrap()),
        ];
        // Stützen samt Raft wie aus einer älteren Projektdatei, Modell darüber angehoben
        let lifted = |body: &Body| {
            let mut model = Model::from_mesh(Mesh::new(body.vertices.clone(), body.faces.clone()));
            model.update_oob(&platform);
            model.align_to_bed();
            model.update_oob(&platform);
            let footprint = model.bounds.size().xy();
            let input = EngineInput::new(&model.mesh, &model.visible_faces, None);
            let (set, _) = crate::task::run_generate(&input, None, &supportgen::Preset::Normal.params(), true);
            let lift = set.model_z_offset() - input.frame.anchor[2];
            assert!(lift > 0.5 && !set.supports.is_empty(), "Anhebung {lift}");
            model.supports.replace(set, input.frame, Origin::Ribbon, &model.mesh);
            let pos = model.mesh.position();
            model.set_position(&platform, pos.xy().push(lift));
            (model, footprint)
        };
        for (kind, body) in bodies {
            // gewöhnliches Modell: Stützen-Netz samt Raft wird mitgeslict
            let mut plain = vec![lifted(&body).0];
            let inputs = slice_inputs(&mut plain, &platform);
            assert!(inputs[0].0.is_some(), "{kind:?}: gewöhnliches Modell mit Raft");

            let (model, footprint) = lifted(&body);
            let mut models = vec![model.with_tool_part(kind)];
            let inputs = slice_inputs(&mut models, &platform);
            assert_eq!(inputs.len(), 1);
            let (supports, part) = &inputs[0];
            assert!(supports.is_none(), "{kind:?}: kein Stützen-/Raft-Netz");
            assert!(part.bounds.min.z.abs() < 1e-4, "{kind:?}: Unterkante {}", part.bounds.min.z);
            // die Szene bleibt unverändert
            assert!(models[0].bounds.min.z > 0.5);

            let parts = inputs.into_iter().map(|(s, m)| (m.mesh, s, m.exposure)).collect();
            let (out, _) = slicer_models(parts, &config);
            assert_eq!(out.len(), 1, "{kind:?}: nur das Teil selbst");
            let layers = Slicer::new(config.clone(), out).slice_raster();
            let first = layers[0].area as f32;
            assert!(first > 0.0, "{kind:?}: erste Schicht leer");
            let foot = footprint.x * footprint.y * px_per_mm2;
            assert!(first <= foot * 1.02, "{kind:?}: erste Schicht {first} px > Grundfläche {foot} px (Raft?)");
        }
    }
}
