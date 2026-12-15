use std::{
    fs::File,
    io::{BufReader, BufWriter},
    mem,
    path::PathBuf,
    sync::Arc,
};

use clone_macro::clone;
use common::{
    progress::Progress,
    serde::{ReaderDeserializer, WriterSerializer},
};
use mesh_format::{Format, load_mesh, save_mesh};

use slicer::geometry::mesh::{Mesh, MeshInner};
use tracing::{info, warn};

use super::open::OpenWatch;
use crate::{
    core::{history::Action, project::model::Model},
    interface::popup::{Popup, PopupIcon},
    task::{MeshAnalysis, PollResult, Task, TaskApp, TaskStatus, thread::TaskThread},
};

pub struct MeshLoad {
    progress: Progress,
    /// ORSA: `Err` = verständliche Meldung (Datei nicht lesbar, unbekanntes Format)
    handle: TaskThread<Result<Mesh, String>>,
    /// ORSA: Öffnen der Datei (im Aufgaben-Thread; kann unter macOS am Freigabedialog hängen)
    watch: Option<OpenWatch>,

    name: String,
    file: Option<PathBuf>,
}

impl MeshLoad {
    /// ORSA: blockiert nie – auch das Öffnen der Datei läuft im Aufgaben-Thread (siehe
    /// [`super::open`]); Fehler meldet [`Task::poll`] als Dialog.
    pub fn file(path: PathBuf, name: String, format: String) -> Self {
        let progress = Progress::new();
        let watch = OpenWatch::new(&path);

        Self {
            handle: TaskThread::spawn(clone!([progress, watch, path], move || {
                let format = Format::from_extension(&format).ok_or_else(|| {
                    format!("{}: {format}\n{}", tr!("Unsupported file type"), path.display())
                })?;
                let file = watch.open(&path)?;
                let des = ReaderDeserializer::new(BufReader::new(file));
                let mesh = load_mesh(des, format, &progress).unwrap();
                Ok(Mesh::new_boxed_centered(mesh.verts, mesh.faces))
            })),
            progress,
            watch: Some(watch),

            name,
            file: Some(path),
        }
    }

    pub fn complete(name: String, mesh: Mesh) -> Self {
        Self {
            progress: Progress::already_complete(),
            handle: TaskThread::complete(Ok(mesh)),
            watch: None,

            name,
            file: None,
        }
    }
}

impl Task for MeshLoad {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        if let Some(watch) = &self.watch {
            watch.poll_hint(app.popup);
        }
        let failure = tr!("Failed to Load Model");
        (self.handle.poll(app, failure)).into_poll_result(|mesh| {
            let mesh = match mesh {
                Ok(mesh) => mesh,
                Err(body) => {
                    warn!("Cannot load `{}`: {body}", self.name);
                    app.popup.open(Popup::simple(failure, PopupIcon::Error, body));
                    return PollResult::complete();
                }
            };
            info!(
                "Loaded model `{}` with {} faces",
                self.name,
                mesh.face_count()
            );

            if let Some(path) = self.file.as_ref() {
                app.config.ui.recents.add_recent(path.to_path_buf());
            }

            let mut model = Model::from_mesh(mesh)
                .with_name(mem::take(&mut self.name))
                .width_file(self.file.take())
                .with_random_color();
            model.update_oob(&app.project.slice_config.platform_size);
            let result = PollResult::complete().with_task(MeshAnalysis::new(&model));
            app.history.track(Action::ModelAdded { id: model.id });
            // neu importiertes Modell gleich auswählen
            app.state.selected.clear();
            app.state.selected.model_clicked(model.id, false);
            app.project.models.push(model);
            app.state.pending_view_all = true;
            result
        })
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: match &self.watch {
                Some(watch) => watch.status_name(tr!("Loading Model")),
                None => tr!("Loading Model").into(),
            },
            details: Some(format!("Loading `{}`", self.name)),
            progress: self.progress.progress(),
        })
    }
}

pub struct MeshSave {
    progress: Progress,
    handle: TaskThread<()>,
}

impl MeshSave {
    pub fn new(path: PathBuf, format: Format, mesh: Arc<MeshInner>) -> Self {
        // SAFETY: Both MeshInner and mesh_format::Mesh have the same layout.
        let mesh = unsafe { mem::transmute::<Arc<MeshInner>, Arc<mesh_format::Mesh>>(mesh) };
        let progress = Progress::new();

        let handle = TaskThread::spawn(clone!([progress], move || {
            let file = File::create(path).unwrap();
            let mut ser = WriterSerializer::new(BufWriter::new(file));
            save_mesh(&mut ser, format, &progress, &mesh);
        }));

        Self { progress, handle }
    }
}

impl Task for MeshSave {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        self.handle
            .poll(app, tr!("Failed to Save Mesh"))
            .into_poll_result(|_| PollResult::complete())
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: tr!("Saving Mesh").into(),
            details: None, // todo: use file name?
            progress: self.progress.progress(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::task::{file::open::tests::tempdir, thread::TaskResult};

    fn finish(task: &mut MeshLoad) -> Result<Mesh, String> {
        let start = Instant::now();
        loop {
            match task.handle.poll_ignore_err() {
                TaskResult::Completed(result) => return result,
                TaskResult::Pending if start.elapsed() < Duration::from_secs(10) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => panic!("Laden nicht beendet"),
            }
        }
    }

    /// Binäre STL mit einem Dreieck.
    fn one_triangle() -> Vec<u8> {
        let mut data = vec![0u8; 80];
        data.extend(1u32.to_le_bytes());
        for v in [[0.0f32, 0.0, 1.0], [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]] {
            v.iter().for_each(|x| data.extend(x.to_le_bytes()));
        }
        data.extend([0, 0]);
        data
    }

    /// Hängt das Öffnen (FIFO ohne Schreiber – wie am offenen Freigabedialog), kehrt
    /// `MeshLoad::file` trotzdem sofort zurück; die Aufgabe weiß, dass sie auf die Datei wartet.
    #[test]
    fn hanging_file_does_not_block() {
        let dir = tempdir("mesh-fifo");
        let path = dir.join("tray.stl");
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());

        let start = Instant::now();
        let task = MeshLoad::file(path, "tray.stl".into(), "stl".into());
        assert!(start.elapsed() < Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!task.watch.as_ref().unwrap().settled());
        assert!(task.status().is_some());
        // Der Aufgaben-Thread bleibt am FIFO hängen, bis der Testprozess endet.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_in_background_and_reports_unreadable_files() {
        let dir = tempdir("mesh-load");
        let path = dir.join("teil.stl");
        std::fs::write(&path, one_triangle()).unwrap();

        let mut ok = MeshLoad::file(path.clone(), "teil.stl".into(), "STL".into());
        assert_eq!(finish(&mut ok).unwrap().face_count(), 1);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut denied = MeshLoad::file(path.clone(), "teil.stl".into(), "stl".into());
        let err = finish(&mut denied).err().expect("nicht lesbar");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(err.starts_with(&tr!("No access to “{}”").replace("{}", &folder)), "{err}");

        let mut unknown = MeshLoad::file(dir.join("teil.xyz"), "teil.xyz".into(), "xyz".into());
        let err = finish(&mut unknown).err().expect("unbekanntes Format");
        assert!(err.starts_with(tr!("Unsupported file type")), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
