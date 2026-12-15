use std::{io::BufReader, mem, path::PathBuf};

use anyhow::Context;
use clone_macro::clone;
use common::{progress::Progress, serde::ReaderDeserializer};
use mesh_format::{Format, load_mesh};

use slicer::geometry::mesh::Mesh;
use tracing::info;

use super::open::OpenWatch;
use crate::{
    core::project::model::ModelId,
    task::{MeshAnalysis, PollResult, Task, TaskApp, TaskStatus, thread::TaskThread},
};

pub struct ReloadModel {
    progress: Progress,
    handle: TaskThread<Mesh>,
    watch: OpenWatch,

    model: ModelId,
    path: PathBuf,
    name: String,
}

impl ReloadModel {
    pub fn new(model: ModelId, name: String, path: PathBuf) -> Self {
        let ext = (path.extension().context(tr!("Unspecified file type")).unwrap()).to_string_lossy();
        let format = Format::from_extension(&ext).unwrap();

        // ORSA: Öffnen erst im Aufgaben-Thread (kann unter macOS am Freigabedialog hängen)
        let watch = OpenWatch::new(&path);
        let progress = Progress::new();
        Self {
            handle: TaskThread::spawn(clone!([progress, watch, path], move || {
                let file = watch.open(&path).unwrap_or_else(|err| panic!("{err}"));
                let des = ReaderDeserializer::new(BufReader::new(file));
                let mesh = load_mesh(des, format, &progress).unwrap();
                Mesh::new_boxed_centered(mesh.verts, mesh.faces)
            })),
            progress,
            watch,

            model,
            path,
            name,
        }
    }
}

impl Task for ReloadModel {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        self.watch.poll_hint(app.popup);
        (self.handle.poll(app, tr!("Failed to Load Model"))).into_poll_result(|mesh| {
            info!(
                "Reloaded model `{}` with {} faces",
                self.name,
                mesh.face_count()
            );

            let platform_size = app.project.slice_config.platform_size;
            if let Some(model) = app.project.model(self.model) {
                app.config.ui.recents.add_recent(self.path.to_path_buf());
                model.replace_mesh(mesh, Some(mem::take(&mut self.path)), &platform_size);
                PollResult::complete().with_task(MeshAnalysis::new(model))
            } else {
                PollResult::complete()
            }
        })
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: self.watch.status_name(tr!("Reloading Model")),
            details: Some(format!("Loading `{}`", self.name)),
            progress: self.progress.progress(),
        })
    }
}
