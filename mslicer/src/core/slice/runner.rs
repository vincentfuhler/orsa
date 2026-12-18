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
        slice::{InteractivePreviews, SliceOperation},
        state::PreviewModel,
    },
    interface::{
        popup::{Popup, PopupIcon},
    },
    render::camera::Camera,
};
use common::{progress::CombinedProgress, slice::SliceMode, units::Milimeter};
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
        let meshes = (self.project.models.iter_mut())
            .filter(|x| !x.hidden)
            .map(|x| {
                (
                    (
                        x.supports.mesh().as_ref().map(|x| x.0.clone()),
                        x.supports.preview(device, crate::render::workspace::model::SUPPORT_COLOR),
                    ),
                    x.clone(),
                )
            })
            .collect::<Vec<_>>();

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
        let slice_height = slice_config.slice_height.get::<Milimeter>();
        let platform_size = (slice_config.platform_size.xy()).map(|x| x.get::<Milimeter>());

        let platform = slice_config.platform_resolution.cast::<f32>();
        let mm_to_px = platform.component_div(&platform_size).push(1.0);

        // Transform models from world-space to platform-space
        let mut out = Vec::new();
        let mut preview_models = Vec::new();

        let mut triangles = 0;
        let mut bounds = Bounds3D::empty();

        for (supports, mut model) in meshes.into_iter() {
            // preview
            bounds.extend(&model.bounds);
            preview_models.push(PreviewModel::for_model(device, &mut model));

            // slicing
            let (mut mesh, exposure) = (model.mesh, model.exposure);
            let offset = (platform / 2.0).push(-slice_height / 2.0);

            transform_mesh(&mut mesh, mm_to_px, offset);
            triangles += mesh.face_count() as u64;
            let bounds = Bounds3D::from_mesh(&mesh); // todo: no need to reaclc since only translation and scale are applied
            out.push(SlicerModel {
                mesh,
                bounds,
                exposure,
            });

            if let (Some(mut mesh), Some(preview)) = supports {
                preview_models.push(preview);

                transform_mesh(&mut mesh, mm_to_px, offset);
                triangles += mesh.face_count() as u64;
                let bounds = Bounds3D::from_mesh(&mesh);
                out.push(SlicerModel {
                    mesh,
                    bounds,
                    exposure,
                });
            }
        }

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
                                info!("Löcher im Slice verschlossen: {:?}", check.closed);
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

pub(crate) fn transform_mesh(mesh: &mut Mesh, mm_to_px: Vector3<f32>, offset: Vector3<f32>) {
    mesh.set_scale_unchecked(mesh.scale().component_mul(&mm_to_px));
    mesh.set_position_unchecked(mesh.position().component_mul(&mm_to_px) + offset);
    mesh.update_transformation_matrix();
}
