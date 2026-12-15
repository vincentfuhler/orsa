use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
};

use clone_macro::clone;
use common::{
    progress::Progress,
    serde::{ReaderDeserializer, WriterSerializer},
};
use tracing::info;

use super::open::OpenWatch;
use crate::{
    core::project::Project,
    task::{MeshAnalysis, PollResult, Task, TaskApp, TaskStatus, thread::TaskThread},
};

type Callback = Box<dyn FnOnce(&mut TaskApp) -> Vec<Box<dyn Task>>>;

pub struct ProjectLoad {
    progress: Progress,
    path: PathBuf,
    handle: TaskThread<Project>,
    /// ORSA: Öffnen im Aufgaben-Thread beobachten (Hinweis bei hängender Freigabe)
    watch: OpenWatch,
}

pub struct ProjectSave {
    progress: Progress,
    path: PathBuf,

    handle: TaskThread<()>,
    callback: Option<Callback>,
}

impl ProjectLoad {
    pub fn new(path: PathBuf) -> Self {
        let progress = Progress::new();

        info!("Loading project from `{}`", path.display());
        let watch = OpenWatch::new(&path);
        let handle = TaskThread::spawn(clone!([progress, path, watch], move || {
            // ORSA: Meldung im Fehlerdialog verständlich (statt „os error …“)
            let file = watch.open(&path).unwrap_or_else(|err| panic!("{err}"));
            let mut des = ReaderDeserializer::new(BufReader::new(file));
            Project::deserialize(&mut des, progress)
                .unwrap()
                .with_path(path)
        }));

        Self {
            progress,
            path,
            handle,
            watch,
        }
    }
}

impl ProjectSave {
    pub fn new(project: Project, path: PathBuf) -> Self {
        let progress = Progress::new();

        info!("Saving project to `{}`", path.display());
        let handle = TaskThread::spawn(clone!([progress, path], move || {
            let file = File::create(path).unwrap();
            let mut ser = WriterSerializer::new(BufWriter::new(file));
            project.serialize(&mut ser, progress);
        }));

        Self {
            progress,
            path,

            handle,
            callback: None,
        }
    }

    pub fn with_callback(
        self,
        callback: impl FnOnce(&mut TaskApp) -> Vec<Box<dyn Task>> + 'static,
    ) -> Self {
        Self {
            callback: Some(Box::new(callback)),
            ..self
        }
    }
}

impl Task for ProjectLoad {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        self.watch.poll_hint(app.popup);
        (self.handle.poll(app, tr!("Failed to Load Project"))).into_poll_result(|project| {
            app.config.ui.recents.add_recent(self.path.to_path_buf());
            *app.project = project;
            app.history.clear();
            // erstes Modell des geladenen Projekts auswählen
            app.state.selected.clear();
            if let Some(first) = app.project.models.first() {
                app.state.selected.model_clicked(first.id, false);
            }
            app.state.anisotropic_aa = app.project.slice_config.supersample.is_anisotropic();
            app.state.pending_view_all = true;

            let mut result = PollResult::complete();
            let count = app.project.models.len();
            let mut seen_meshes = HashSet::new();
            for (i, model) in app.project.models.iter_mut().enumerate() {
                model.update_oob(&app.project.slice_config.platform_size);

                // Only spawn these tasks one per mesh, not per instance
                if seen_meshes.insert(model.mesh.mesh_id()) {
                    result = result.with_task(MeshAnalysis::new(model));
                }

                info!(
                    " {} Loaded model `{}` with {} faces",
                    if i + 1 < count { "│" } else { "└" },
                    model.name,
                    model.mesh.face_count()
                );
            }

            result
        })
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: self.watch.status_name(tr!("Loading Project")),
            details: Some(format!("Loading `{}`", file_name(&self.path))),
            progress: self.progress.progress(),
        })
    }
}

impl Task for ProjectSave {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        (self.handle.poll(app, tr!("Failed to Save Project"))).into_poll_result(|_| {
            app.config.ui.recents.add_recent(self.path.to_path_buf());
            if let Some(callback) = self.callback.take() {
                PollResult::complete().with_tasks(callback(app))
            } else {
                PollResult::complete()
            }
        })
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: tr!("Saving Project").into(),
            details: Some(format!("Saving `{}`", file_name(&self.path))),
            progress: self.progress.progress(),
        })
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}
