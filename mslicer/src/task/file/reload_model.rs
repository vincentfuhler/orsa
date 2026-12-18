use std::{io::BufReader, mem, path::PathBuf};

use clone_macro::clone;
use common::{progress::Progress, serde::ReaderDeserializer};
use mesh_format::{Format, load_mesh};

use slicer::geometry::mesh::Mesh;
use tracing::{info, warn};

use super::open::OpenWatch;
use crate::{
    core::project::model::ModelId,
    interface::popup::{Popup, PopupIcon},
    task::{MeshAnalysis, PollResult, Task, TaskApp, TaskStatus, thread::TaskThread},
};

pub struct ReloadModel {
    progress: Progress,
    /// ORSA: `Err` = verständliche Meldung statt Absturz
    handle: TaskThread<Result<Mesh, String>>,
    watch: OpenWatch,

    model: ModelId,
    path: PathBuf,
    name: String,
}

impl ReloadModel {
    pub fn new(model: ModelId, name: String, path: PathBuf) -> Self {
        // ORSA: Öffnen erst im Aufgaben-Thread (kann unter macOS am Freigabedialog hängen);
        // Fehler (Endung, Zugriff, kaputte Datei) kommen als Meldung statt als Absturz
        let watch = OpenWatch::new(&path);
        let progress = Progress::new();
        Self {
            handle: TaskThread::spawn(clone!([progress, watch, path], move || {
                let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                let format = (ext.as_deref().and_then(Format::from_extension)).ok_or_else(|| {
                    format!("{}: {}\n{}", tr!("Unsupported file type"), ext.as_deref().unwrap_or("–"), path.display())
                })?;
                let file = watch.open(&path)?;
                let des = ReaderDeserializer::new(BufReader::new(file));
                let mesh = load_mesh(des, format, &progress).map_err(|err| {
                    format!("{}\n{}\n\n{err:#}", tr!("The file could not be read as a 3D model."), path.display())
                })?;
                Ok(Mesh::new_boxed_centered(mesh.verts, mesh.faces))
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
        let failure = tr!("Failed to Load Model");
        (self.handle.poll(app, failure)).into_poll_result(|mesh| {
            let mesh = match mesh {
                Ok(mesh) => mesh,
                Err(body) => {
                    warn!("Cannot reload `{}`: {body}", self.name);
                    app.popup.open(Popup::simple(failure, PopupIcon::Error, body));
                    return PollResult::complete();
                }
            };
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
