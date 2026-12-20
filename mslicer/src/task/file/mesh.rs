use std::{
    fs::File,
    io::{BufReader, BufWriter},
    mem,
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use clone_macro::clone;
use common::{
    progress::Progress,
    serde::{ReaderDeserializer, WriterSerializer},
};
use egui::Label;
use mesh_format::{Format, NamedMesh, load_meshes, save_mesh};
use nalgebra::Vector3;

use slicer::geometry::{
    bounds::Bounds3D,
    mesh::{Mesh, MeshInner},
};
use tracing::{info, warn};

use super::open::OpenWatch;
use crate::{
    core::{
        history::{Action, History, MERGE_WINDOW},
        project::{
            Project,
            model::{Model, ModelId},
            replace::{ReplacePlan, pair_parts, replacement},
        },
        state::UiState,
    },
    interface::popup::{Popup, PopupIcon, armed_dialog_buttons},
    system::arguments::{Arrival, arrival_line},
    task::{
        GenerateSupports, MeshAnalysis, PollResult, Task, TaskApp, TaskStatus, thread::TaskThread,
    },
};

/// ORSA: Ab so vielen Objekten in einer Datei (3MF-Bauteile) wird gefragt, ob sie zu einem
/// Modell zusammengeführt werden sollen.
pub const MERGE_ASK_ABOVE: usize = 16;
/// ORSA: Sammlung der Teile einer Datei ist ab mehr als so vielen Teilen zugeklappt.
pub const COLLAPSE_ABOVE: usize = 4;

/// ORSA: ein geladener Teil einer Datei (STL/OBJ: der einzige, 3MF: ein `<build><item>`):
/// Netz um die eigene Mitte (unten) zentriert, `offset` = Lage relativ zur Mitte aller Teile –
/// so bleibt die Anordnung der Teile erhalten.
pub struct LoadedPart {
    pub name: Option<String>,
    pub mesh: Mesh,
    pub offset: Vector3<f32>,
}

/// ORSA: Wohin das Geladene geht.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadMode {
    /// als neue Modelle
    New,
    /// ersetzt diese Modelle (gleiche Quelldatei, siehe [`crate::core::project::replace`])
    Replace(Vec<ModelId>),
}

pub struct MeshLoad {
    progress: Progress,
    /// ORSA: `Err` = verständliche Meldung (Datei nicht lesbar, unbekanntes Format, kaputt)
    handle: TaskThread<Result<Vec<LoadedPart>, String>>,
    /// ORSA: Öffnen der Datei (im Aufgaben-Thread; kann unter macOS am Freigabedialog hängen)
    watch: Option<OpenWatch>,

    name: String,
    file: Option<PathBuf>,
    mode: LoadMode,
    /// ORSA: von außen gekommen – Ergebnis als Zeile im Chat (siehe [`Arrival`])
    announce: bool,
}

impl MeshLoad {
    /// ORSA: blockiert nie – auch das Öffnen der Datei läuft im Aufgaben-Thread (siehe
    /// [`super::open`]); Fehler meldet [`Task::poll`] als Dialog.
    pub fn file(path: PathBuf, name: String, format: String) -> Self {
        Self::file_into(path, name, format, LoadMode::New)
    }

    /// ORSA: wie [`Self::file`], aber mit Ziel (neu oder vorhandene Modelle ersetzen).
    pub fn file_into(path: PathBuf, name: String, format: String, mode: LoadMode) -> Self {
        let progress = Progress::new();
        let watch = OpenWatch::new(&path);

        Self {
            handle: TaskThread::spawn(clone!([progress, watch, path], move || {
                let format = Format::from_extension(&format).ok_or_else(|| {
                    format!("{}: {format}\n{}", tr!("Unsupported file type"), path.display())
                })?;
                let file = watch.open(&path)?;
                let des = ReaderDeserializer::new(BufReader::new(file));
                let parts = load_meshes(des, format, &progress).map_err(|err| {
                    format!("{}\n{}\n\n{err:#}", tr!("The file could not be read as a 3D model."), path.display())
                })?;
                Ok(center_parts(parts))
            })),
            progress,
            watch: Some(watch),

            name,
            file: Some(path),
            mode,
            announce: false,
        }
    }

    /// ORSA: Ergebnis (geladen, ersetzt, Fehler) als Zeile im Chat melden.
    pub fn announced(mut self, announce: bool) -> Self {
        self.announce = announce;
        self
    }

    pub fn complete(name: String, mesh: Mesh) -> Self {
        let part = LoadedPart { name: None, mesh, offset: Vector3::zeros() };
        Self {
            progress: Progress::already_complete(),
            handle: TaskThread::complete(Ok(vec![part])),
            watch: None,

            name,
            file: None,
            mode: LoadMode::New,
            announce: false,
        }
    }
}

/// ORSA: Teile je um die eigene Mitte zentrieren (wie bisher ein einzelnes Netz: XY-Mitte,
/// Unterkante) und ihre Lage relativ zur gemeinsamen Mitte merken.
pub fn center_parts(parts: Vec<NamedMesh>) -> Vec<LoadedPart> {
    let anchor = |b: &Bounds3D| {
        let c = b.center();
        Vector3::new(c.x, c.y, b.min.z)
    };
    let bounds: Vec<Bounds3D> = parts.iter().map(|p| Bounds3D::from_verts(&p.mesh.verts)).collect();
    let Some(first) = bounds.first().cloned() else { return Vec::new() };
    let all = bounds.iter().skip(1).fold(first, |mut a, b| {
        a.min = a.min.inf(&b.min);
        a.max = a.max.sup(&b.max);
        a
    });
    let origin = anchor(&all);
    (parts.into_iter().zip(bounds))
        .map(|(part, bounds)| {
            let own = anchor(&bounds);
            let mut verts = part.mesh.verts;
            verts.iter_mut().for_each(|v| *v -= own);
            LoadedPart {
                name: part.name,
                mesh: Mesh::new_boxed(verts, part.mesh.faces),
                offset: own - origin,
            }
        })
        .collect()
}

/// ORSA: alle Teile zu einem Netz (Anordnung bleibt), zentriert.
pub fn merge_parts(parts: Vec<LoadedPart>) -> Mesh {
    if parts.len() == 1 {
        let part = parts.into_iter().next().unwrap();
        if part.offset == Vector3::zeros() {
            return part.mesh;
        }
        return merge_parts_inner(vec![part]);
    }
    merge_parts_inner(parts)
}

fn merge_parts_inner(parts: Vec<LoadedPart>) -> Mesh {
    let (mut verts, mut faces) = (Vec::new(), Vec::new());
    for part in parts {
        let base = verts.len() as u32;
        verts.extend(part.mesh.vertices().iter().map(|v| v + part.offset));
        faces.extend(part.mesh.faces().iter().map(|f| f.map(|i| i + base)));
    }
    Mesh::new_centered(verts, faces)
}

/// Name eines Teils: bei einem Teil der Dateiname, sonst der Name des Objekts aus der Datei
/// bzw. „<Dateiname> <n>“.
fn part_name(file_name: &str, part: Option<&str>, index: usize, count: usize) -> String {
    if count == 1 {
        return file_name.to_owned();
    }
    match part {
        Some(name) if !name.trim().is_empty() => name.trim().to_owned(),
        _ => {
            let stem = file_name.rsplit_once('.').map_or(file_name, |(stem, _)| stem);
            format!("{stem} {}", index + 1)
        }
    }
}

/// ORSA: `name`, bei Gleichheit mit einem vorhandenen Namen durchnummeriert: „Outer.3mf (2)“.
pub fn unique_name<'a>(name: &str, taken: impl IntoIterator<Item = &'a str> + Clone) -> String {
    let free = |candidate: &str| !taken.clone().into_iter().any(|t| t == candidate);
    if free(name) {
        return name.to_owned();
    }
    (2..).map(|n| format!("{name} ({n})")).find(|c| free(c)).unwrap()
}

/// ORSA: Teile als Gruppe an einen freien Platz der Platte schieben (Anordnung bleibt).
/// `false`: kein Platz frei – sie bleiben in der Mitte.
fn place_parts(parts: &mut [LoadedPart], models: &[Model], platform: &Vector3<common::units::Milimeters>) -> bool {
    use crate::core::project::placement::{Rect2, free_spot};
    use nalgebra::Vector2;
    let xy = |v: Vector3<f32>| Vector2::new(v.x, v.y);
    let footprint = (parts.iter())
        .map(|p| {
            let b = Bounds3D::from_verts(p.mesh.vertices());
            Rect2::new(xy(b.min + p.offset), xy(b.max + p.offset))
        })
        .reduce(|a, b| a.union(&b));
    let Some(footprint) = footprint else { return true };
    let occupied: Vec<Rect2> = models.iter().map(|m| Rect2::new(xy(m.bounds.min), xy(m.bounds.max))).collect();
    let half = Vector2::new(platform.x.raw(), platform.y.raw()) / 2.0;
    match free_spot(half, footprint.size(), &occupied) {
        Some(center) => {
            let shift = center - footprint.center();
            parts.iter_mut().for_each(|p| p.offset += Vector3::new(shift.x, shift.y, 0.0));
            true
        }
        None => false,
    }
}

/// ORSA: Teile als neue Modelle anlegen (je ein Verlaufsschritt „Modell geladen“), an einen
/// freien Platz neben vorhandenen Modellen, mit eindeutigen Namen; mehrere Teile einer Datei
/// als Sammlung (ab 5 Teilen zugeklappt). Die Kamera rahmt die neuen Modelle ein. Auswahl:
/// die neuen Modelle (`add_to_selection`: zur bestehenden Auswahl, dann ohne Sammlung).
/// Liefert die Analyse-Aufgaben.
pub fn add_parts(
    (project, history, state): (&mut Project, &mut History, &mut UiState),
    file: Option<PathBuf>,
    file_name: &str,
    mut parts: Vec<LoadedPart>,
    add_to_selection: bool,
) -> Vec<Box<dyn Task>> {
    let count = parts.len();
    let platform = project.slice_config.platform_size;
    let mut tasks: Vec<Box<dyn Task>> = Vec::new();
    if !place_parts(&mut parts, &project.models, &platform) {
        let note = tr!("No free space on the build plate – “{name}” was placed in the middle.").replace("{name}", file_name);
        state.chat_notes.push((note, None));
    }
    if !add_to_selection {
        state.selected.clear();
    }
    let collection = (count > 1 && !add_to_selection).then(|| {
        let stem = file_name.rsplit_once('.').map_or(file_name, |(stem, _)| stem);
        let mut collection = crate::core::project::Collection::new(stem.to_owned());
        collection.collapsed = count > COLLAPSE_ABOVE;
        history.track(Action::CollectionAdded { id: collection.id });
        let id = collection.id;
        project.collections.push(collection);
        id
    });
    let mut added = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        let name = part_name(file_name, part.name.as_deref(), i, count);
        let name = unique_name(&name, project.models.iter().map(|m| m.name.as_str()));
        let mut model = Model::from_mesh(part.mesh)
            .with_name(name)
            .width_file(file.clone())
            .with_collection(collection)
            .with_random_color();
        model.set_position(&platform, part.offset);
        info!("Loaded model `{}` with {} faces", model.name, model.mesh.face_count());
        tasks.push(Box::new(MeshAnalysis::new(&model)));
        history.track(Action::ModelAdded { id: model.id });
        // neu importierte Modelle gleich auswählen
        state.selected.model_clicked(model.id, add_to_selection || i > 0);
        added.push(model.id);
        project.models.push(model);
    }
    state.fit_focus = added;
    state.pending_view_all = true;
    tasks
}

/// ORSA: Modelle `ids` durch die neu geladenen Teile ersetzen – EIN Verlaufsschritt; Stützen
/// werden mit den alten Parametern neu erzeugt (gehen im selben Schritt auf). Ein Modell:
/// alle Teile zusammengeführt. Mehrere: Zuordnung nach Name, dann Reihenfolge; übrige Teile
/// kommen als neue Modelle dazu. Sind die Modelle nicht mehr da, wird neu geladen.
pub fn replace_parts(
    (project, history, state): (&mut Project, &mut History, &mut UiState),
    ids: &[ModelId],
    file: Option<PathBuf>,
    file_name: &str,
    parts: Vec<LoadedPart>,
) -> Vec<Box<dyn Task>> {
    let ids: Vec<ModelId> = ids.iter().copied().filter(|id| project.models.iter().any(|m| m.id == *id)).collect();
    if ids.is_empty() {
        return add_parts((project, history, state), file, file_name, parts, false);
    }

    let (pairs, extra): (Vec<(ModelId, Mesh)>, Vec<LoadedPart>) = if ids.len() == 1 {
        (vec![(ids[0], merge_parts(parts))], Vec::new())
    } else {
        let names: Vec<(ModelId, String)> = (ids.iter())
            .filter_map(|id| project.models.iter().find(|m| m.id == *id).map(|m| (*id, m.name.clone())))
            .collect();
        let models: Vec<(ModelId, &str)> = names.iter().map(|(id, n)| (*id, n.as_str())).collect();
        let part_names: Vec<&str> = parts.iter().map(|p| p.name.as_deref().unwrap_or("")).collect();
        let (paired, rest) = pair_parts(&models, &part_names);
        let mut slots: Vec<Option<LoadedPart>> = parts.into_iter().map(Some).collect();
        let pairs = (paired.into_iter())
            .filter_map(|(id, p)| slots[p].take().map(|part| (id, part.mesh)))
            .collect();
        let extra = rest.into_iter().filter_map(|p| slots[p].take()).collect();
        (pairs, extra)
    };

    let platform = project.slice_config.platform_size;
    let mut tasks: Vec<Box<dyn Task>> = Vec::new();
    let (mut previous, mut regen) = (Vec::new(), Vec::new());
    state.selected.clear();
    state.selected_supports.clear();
    for (i, (id, mesh)) in pairs.into_iter().enumerate() {
        let Some(slot) = project.models.iter_mut().find(|m| m.id == id) else { continue };
        let plan = ReplacePlan::of(slot);
        let new = replacement(slot, mesh, file.clone(), &platform);
        info!("Replaced model `{}` with {} faces", new.name, new.mesh.face_count());
        previous.push(mem::replace(slot, new));
        tasks.push(Box::new(MeshAnalysis::new(slot)));
        if let Some(params) = plan.regenerate {
            // mit den Parametern des alten Satzes; gesperrte Stützen passen nicht zum neuen Netz
            tasks.push(Box::new(GenerateSupports::generate(slot, params, false)));
            regen.push(id);
        }
        state.selected.model_clicked(id, i > 0);
    }
    if !previous.is_empty() {
        let merge_until = (!regen.is_empty()).then(|| Instant::now() + MERGE_WINDOW);
        history.track(Action::ModelsReplaced { models: previous, regen, merge_until });
    }
    if !extra.is_empty() {
        // übrige Teile neu dazu; die ersetzten Modelle bleiben ausgewählt
        tasks.extend(add_parts((project, history, state), file, file_name, extra, true));
    }
    tasks
}

/// ORSA: Viele Objekte in einer Datei – zusammenführen oder einzeln laden? (modal, Knöpfe erst
/// nach kurzer Zeit scharf, für Bedienungshilfen benannt)
fn ask_merge(popup: &mut crate::interface::popup::PopupManager, file: Option<PathBuf>, file_name: String, parts: Vec<LoadedPart>, announce: bool) {
    let count = parts.len();
    let mut parts = Some(parts);
    let title = tr!("Many objects in one file");
    let key = ("orsa_merge_parts", file_name.clone(), count);
    Popup::new(title, move |app, ui| {
        ui.add_space(8.0);
        let text = tr!("“{file}” contains {n} objects. Merge them into one model or load each as its own model?")
            .replace("{file}", &file_name)
            .replace("{n}", &crate::i18n::thousands(count));
        ui.add(Label::new(text).wrap());
        ui.add_space(8.0);
        let (mut cancel, mut separate, mut merge) = (false, false, false);
        armed_dialog_buttons(
            ui,
            key.clone(),
            [
                (tr!("Cancel"), "Parts: cancel", &mut || cancel = true),
                (tr!("Load Separately"), "Parts: load separately", &mut || separate = true),
                (tr!("Merge into One Model"), "Parts: merge", &mut || merge = true),
            ],
            2,
        );
        let choice = match (cancel, separate, merge) {
            (_, true, _) => 1,
            (_, _, true) => 2,
            (true, _, _) => 0,
            _ => return false,
        };
        if let Some(parts) = parts.take() {
            if announce && choice != 0
                && let Some(path) = &file
            {
                app.state.chat_notes.push((arrival_line(path, &file_name, Arrival::Opened), None));
            }
            let sink = (&mut *app.project, &mut *app.history, &mut *app.state);
            let tasks = match choice {
                1 => add_parts(sink, file.clone(), &file_name, parts, false),
                2 => {
                    let mesh = merge_parts(parts);
                    let part = LoadedPart { name: None, mesh, offset: Vector3::zeros() };
                    add_parts(sink, file.clone(), &file_name, vec![part], false)
                }
                _ => Vec::new(),
            };
            app.tasks.extend_boxed(tasks);
        }
        true
    })
    .open(popup);
}

impl Task for MeshLoad {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        if let Some(watch) = &self.watch {
            watch.poll_hint(app.popup);
        }
        let failure = tr!("Failed to Load Model");
        let announce = |state: &mut UiState, file: &Option<PathBuf>, name: &str, arrival: Arrival| {
            if let Some(path) = file {
                state.chat_notes.push((arrival_line(path, name, arrival), None));
            }
        };
        (self.handle.poll(app, failure)).into_poll_result(|parts| {
            let parts = match parts {
                Ok(parts) => parts,
                Err(body) => {
                    warn!("Cannot load `{}`: {body}", self.name);
                    app.popup.open(Popup::simple(failure, PopupIcon::Error, body));
                    if self.announce {
                        announce(app.state, &self.file, &self.name, Arrival::Failed);
                    }
                    return PollResult::complete();
                }
            };

            if let Some(path) = self.file.as_ref() {
                app.config.ui.recents.add_recent(path.to_path_buf());
            }
            let name = mem::take(&mut self.name);
            let file = self.file.take();
            let replacing = match &self.mode {
                LoadMode::Replace(ids) => ids.iter().any(|id| app.project.models.iter().any(|m| m.id == *id)),
                LoadMode::New => false,
            };
            let arrival = if replacing { Arrival::Replaced } else { Arrival::Opened };
            if self.announce && !(matches!(self.mode, LoadMode::New) && parts.len() > MERGE_ASK_ABOVE) {
                announce(app.state, &file, &name, arrival);
            }
            let sink = (&mut *app.project, &mut *app.history, &mut *app.state);
            let tasks = match &self.mode {
                LoadMode::Replace(ids) => replace_parts(sink, ids, file, &name, parts),
                LoadMode::New if parts.len() > MERGE_ASK_ABOVE => {
                    ask_merge(app.popup, file, name, parts, self.announce);
                    Vec::new()
                }
                LoadMode::New => add_parts(sink, file, &name, parts, false),
            };
            PollResult::complete().with_tasks(tasks)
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
    use std::time::{Duration, Instant};

    use super::*;
    use crate::task::{file::open::tests::tempdir, thread::TaskResult};

    fn finish(task: &mut MeshLoad) -> Result<Vec<LoadedPart>, String> {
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
    #[cfg(unix)]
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
    #[cfg(unix)] // chmod 000
    fn loads_in_background_and_reports_unreadable_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir("mesh-load");
        let path = dir.join("teil.stl");
        std::fs::write(&path, one_triangle()).unwrap();

        let mut ok = MeshLoad::file(path.clone(), "teil.stl".into(), "STL".into());
        assert_eq!(finish(&mut ok).unwrap()[0].mesh.face_count(), 1);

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

    fn named(name: Option<&str>, min: [f32; 3], size: f32) -> NamedMesh {
        let [x, y, z] = min;
        let verts = vec![
            Vector3::new(x, y, z),
            Vector3::new(x + size, y, z),
            Vector3::new(x, y + size, z),
            Vector3::new(x, y, z + size),
        ];
        let faces = vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        NamedMesh {
            name: name.map(str::to_owned),
            mesh: mesh_format::Mesh { verts: verts.into_boxed_slice(), faces: faces.into_boxed_slice() },
        }
    }

    /// Mehrere Teile: jedes zentriert, Anordnung über `offset` erhalten; Zusammenführen ergibt
    /// wieder die ursprüngliche Lage zueinander.
    #[test]
    fn parts_keep_their_arrangement() {
        let parts = center_parts(vec![named(Some("A"), [0.0, 0.0, 0.0], 10.0), named(None, [30.0, 0.0, 5.0], 10.0)]);
        assert_eq!(parts.len(), 2);
        // gemeinsame Mitte: x 0..40 → 20, y 0..10 → 5, z unten 0
        assert_eq!(parts[0].offset, Vector3::new(-15.0, 0.0, 0.0));
        assert_eq!(parts[1].offset, Vector3::new(15.0, 0.0, 5.0));
        let b = Bounds3D::from_verts(parts[1].mesh.vertices());
        assert_eq!((b.center().x, b.center().y, b.min.z), (0.0, 0.0, 0.0));

        let merged = merge_parts(parts);
        assert_eq!(merged.face_count(), 8);
        let b = Bounds3D::from_verts(merged.vertices());
        assert_eq!((b.max.x - b.min.x, b.max.z - b.min.z), (40.0, 15.0));

        assert_eq!(part_name("halter.3mf", None, 0, 1), "halter.3mf");
        assert_eq!(part_name("halter.3mf", Some(" Deckel "), 0, 2), "Deckel");
        assert_eq!(part_name("halter.3mf", None, 1, 2), "halter 2");
    }

    /// Kaputte 3MF: verständliche Meldung statt Absturz (früher `unwrap`).
    #[test]
    fn broken_3mf_reports_error() {
        let dir = tempdir("mesh-3mf");
        let path = dir.join("kaputt.3mf");
        std::fs::write(&path, b"kein zip").unwrap();
        let mut task = MeshLoad::file(path, "kaputt.3mf".into(), "3mf".into());
        let err = finish(&mut task).err().expect("Fehler erwartet");
        assert!(err.starts_with(tr!("The file could not be read as a 3D model.")), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ersetzen über die Aufgabe: gleiche Id und Lage, neue Quelldatei, ein Verlaufsschritt;
    /// übrige Teile kommen als neue Modelle dazu.
    #[test]
    fn replace_parts_swaps_models_in_one_step() {
        use crate::core::{history::History, state::UiState};
        let mut project = Project::default();
        let mut history = History::default();
        let mut state = UiState::default();
        let first = center_parts(vec![named(Some("A"), [0.0, 0.0, 0.0], 10.0)]);
        add_parts((&mut project, &mut history, &mut state), Some("/tmp/a.3mf".into()), "a.3mf", first, false);
        let id = project.models[0].id;
        let platform = project.slice_config.platform_size;
        project.models[0].set_position(&platform, Vector3::new(5.0, 6.0, 0.0));
        let steps = history.history.len();

        let parts = center_parts(vec![named(Some("A"), [0.0, 0.0, 0.0], 20.0), named(Some("B"), [40.0, 0.0, 0.0], 5.0)]);
        let tasks = replace_parts((&mut project, &mut history, &mut state), &[id], Some("/tmp/a.3mf".into()), "a.3mf", parts);
        assert!(!tasks.is_empty());
        assert_eq!(project.models.len(), 1, "ein Modell: Teile zusammengeführt");
        let model = &project.models[0];
        assert_eq!(model.id, id);
        assert_eq!(model.mesh.position().xy(), Vector3::new(5.0, 6.0, 0.0).xy());
        assert_eq!(model.mesh.face_count(), 8);
        assert_eq!(history.history.len(), steps + 1);
        assert!(history.undo_in(&mut project));
        assert_eq!(project.models[0].mesh.face_count(), 4);
    }

    #[test]
    fn duplicate_names_are_numbered() {
        let taken = ["Outer.3mf", "Outer.3mf (2)", "x.3mf"];
        assert_eq!(unique_name("Outer.3mf", taken.iter().copied()), "Outer.3mf (3)");
        assert_eq!(unique_name("x.3mf", taken.iter().copied()), "x.3mf (2)");
        assert_eq!(unique_name("neu.3mf", taken.iter().copied()), "neu.3mf");
    }

    /// Neu geöffnete Modelle landen neben vorhandenen, mehrere Teile als zugeklappte Sammlung
    /// mit eindeutigen Namen; die Kamera rahmt nur die neuen ein.
    #[test]
    fn new_parts_go_to_free_space_as_group() {
        use crate::core::{history::History, state::UiState};
        let mut project = Project::default();
        let (mut history, mut state) = (History::default(), UiState::default());
        let sink = |p: &mut Project, h: &mut History, s: &mut UiState, parts| {
            add_parts((p, h, s), Some("/tmp/a.3mf".into()), "a.3mf", parts, false);
        };
        sink(&mut project, &mut history, &mut state, center_parts(vec![named(None, [0.0, 0.0, 0.0], 30.0)]));
        let first = project.models[0].bounds.clone();
        let parts = (0..6).map(|i| named(Some("Teil"), [i as f32 * 12.0, 0.0, 0.0], 10.0)).collect();
        sink(&mut project, &mut history, &mut state, center_parts(parts));
        assert_eq!(project.models.len(), 7);
        let overlaps = |a: &Bounds3D, b: &Bounds3D| a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y;
        for m in &project.models[1..] {
            assert!(!overlaps(&m.bounds, &first), "{} liegt im ersten Modell", m.name);
        }
        assert_eq!(project.models[1].name, "Teil");
        assert_eq!(project.models[2].name, "Teil (2)");
        assert_eq!(project.collections.len(), 1);
        assert!(project.collections[0].collapsed, "6 Teile: zugeklappt");
        assert!(project.models[1..].iter().all(|m| m.collection == Some(project.collections[0].id)));
        assert_eq!(state.fit_focus.len(), 6);
        assert!(state.chat_notes.is_empty(), "Platz war frei");
    }
}
