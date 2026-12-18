use std::{
    env,
    path::{Path, PathBuf},
};

use egui::Label;
use mesh_format::Format;
use tracing::{info, warn};

use crate::{
    core::{
        App,
        project::{
            model::ModelId,
            replace::{ReplacePlan, loaded_from},
        },
    },
    interface::popup::{Popup, armed_dialog_buttons, confirm_unsaved},
    system::open_files::{Sender, sender_of},
    task::{LoadMode, LoadSliced, MeshLoad, ProjectLoad},
};

pub struct Args {
    pub open: OpenInto,
    pub install: bool,
    /// mslicer-ai: Live-Kanal für externe Steuerung öffnen (siehe `system::live`); mit
    /// eingeschaltetem Assistenten startet er ohnehin, das Flag braucht es nur bei Assistent aus.
    pub live: bool,
}

#[derive(Default)]
pub struct OpenInto {
    project: Option<PathBuf>,
    sliced: Option<PathBuf>,
    models: Vec<(String, PathBuf)>,
    /// ORSA: von außen gekommen (Finder, Fusion, SolidCraft, zweiter Start) – Zeile im Chat
    announce: bool,
}

impl Args {
    pub fn parse() -> Self {
        let mut open = OpenInto::default();
        let mut install = false;
        let mut live = false;

        for arg in env::args().skip(1) {
            if let Some(flag) = arg.strip_prefix("--") {
                match flag {
                    "install" => install = true,
                    "live" => live = true,
                    x => warn!("Unknown flag `{x}`, ignoring"),
                }
                continue;
            }

            // ORSA: relativ zum Arbeitsordner auflösen (wichtig für die Übergabe an eine schon
            // laufende Instanz, die einen anderen Arbeitsordner hat)
            let path = Path::new(&arg);
            open.insert(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
        }

        Args {
            open,
            install,
            live,
        }
    }
}

impl OpenInto {
    /// ORSA: Dateien, die über den Start hinaus angekommen sind (Finder, zweite Instanz).
    pub fn from_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut open = Self::default();
        paths.into_iter().for_each(|path| open.insert(path));
        open
    }

    /// ORSA: Dateien kamen von außen (Apple Event, zweiter Start, Argumente): beim Öffnen eine
    /// Systemzeile im Chat („Datei aus Fusion übernommen: …“).
    pub fn announced(mut self) -> Self {
        self.announce = true;
        self
    }

    /// Alle zu öffnenden Dateien (Projekt, Slice-Datei, Modelle).
    pub fn paths(&self) -> Vec<PathBuf> {
        (self.project.iter().chain(&self.sliced).cloned())
            .chain(self.models.iter().map(|(_, path)| path.clone()))
            .collect()
    }

    pub fn insert(&mut self, path: PathBuf) {
        let Some(ext) = path.extension() else { return };
        let ext = ext.to_string_lossy();

        match ext.to_ascii_lowercase().as_str() {
            "mslicer" if self.project.is_none() => self.project = Some(path),
            "goo" | "ctb" | "nanodlp" if self.sliced.is_none() => self.sliced = Some(path),
            ext if Format::from_extension(ext).is_some() => self.models.push((ext.to_owned(), path)),
            _ => {}
        }
    }

    pub fn start(self, app: &mut App) {
        if let Some(path) = self.project {
            confirm_unsaved(app, move |_app| {
                vec![Box::new(ProjectLoad::new(path.to_path_buf()))]
            });
        }

        if let Some(path) = self.sliced {
            app.tasks.add(LoadSliced::new(path));
        }

        for (ext, path) in self.models {
            let name = (path.file_name())
                .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
                .into_owned();
            // ORSA: schon aus dieser Datei geladen (erneut aus Fusion/SolidCraft gesendet)?
            let loaded = loaded_from(app.project.models.iter().map(|m| (m.id, m.file.as_deref())), &path);
            if !loaded.is_empty() {
                ask_replace(app, path, name, ext, loaded, self.announce);
                continue;
            }
            // ORSA: öffnet erst im Aufgaben-Thread – eine hängende oder unlesbare Datei hält das
            // Fenster nicht auf; Fehler meldet die Aufgabe verständlich. Die Chat-Zeile kommt
            // erst mit dem Ergebnis (geladen, ersetzt, Fehler).
            app.tasks.add(MeshLoad::file(path, name, ext).announced(self.announce));
        }
    }
}

/// ORSA: Ausgang des Öffnens einer von außen gekommenen Datei (für die Chat-Zeile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    Opened,
    Replaced,
    Failed,
}

/// ORSA: Chat-Zeile für eine von außen gekommene Datei, erst nach dem Ergebnis. Den Absender
/// nennt sie nur, wenn er sicher erkannt ist ([`sender_of`]).
pub fn arrival_line(path: &Path, name: &str, arrival: Arrival) -> String {
    let text = match (arrival, sender_of(path)) {
        (Arrival::Failed, _) => tr!("File could not be loaded: {name}"),
        (Arrival::Replaced, _) => tr!("File replaced: {name}"),
        (Arrival::Opened, Sender::Fusion) => tr!("File taken over from Fusion: {name}"),
        (Arrival::Opened, Sender::SolidCraft) => tr!("File taken over from SolidCraft: {name}"),
        (Arrival::Opened, Sender::Unknown) => tr!("File opened: {name}"),
    };
    text.replace("{name}", name)
}

/// ORSA: „<Datei> ist schon geladen“ – Ersetzen (Lage, Skalierung und Stützen-Einstellungen
/// bleiben, Stützen neu; Löcher und Sichtflächen gehen verloren; ein ⌘Z), als neues Modell
/// laden oder abbrechen. Gemerkt wird nichts.
fn ask_replace(app: &mut App, path: PathBuf, name: String, ext: String, loaded: Vec<ModelId>, announce: bool) {
    info!("`{}` is already loaded ({} model(s)) – asking", path.display(), loaded.len());
    let title = tr!("“{file}” is already loaded").replace("{file}", &name);
    let key = ("orsa_replace_loaded", path.clone());
    Popup::new_seeded(title, move |app, ui| {
        // Stand jedes Mal neu: das Modell kann sich geändert haben, während der Dialog offen ist
        let plans: Vec<ReplacePlan> = (app.project.models.iter())
            .filter(|m| loaded.contains(&m.id))
            .map(ReplacePlan::of)
            .collect();
        if plans.is_empty() {
            // inzwischen gelöscht: einfach neu laden
            app.tasks.add(MeshLoad::file(path.clone(), name.clone(), ext.clone()).announced(announce));
            return true;
        }
        ui.add_space(8.0);
        let mut text = match plans.len() {
            1 => tr!("Replace the model with the new version of the file? Position, rotation and scale stay."),
            _ => tr!("Replace the models from this file with the new version? Position, rotation and scale stay."),
        }
        .to_owned();
        if plans.iter().any(|p| p.regenerate.is_some()) {
            text += "\n";
            text += tr!("Supports are generated again with the same settings.");
        }
        if plans.iter().any(ReplacePlan::loses_work) {
            text += "\n";
            text += tr!("Drilled holes and defined visible faces are lost when replacing.");
        }
        ui.add(Label::new(text).wrap());
        ui.add_space(8.0);
        let (mut cancel, mut add, mut replace) = (false, false, false);
        armed_dialog_buttons(
            ui,
            key.clone(),
            [
                (tr!("Cancel"), "Datei schon geladen: Abbrechen", &mut || cancel = true),
                (tr!("As New Model"), "Datei schon geladen: als neues Modell", &mut || add = true),
                (crate::i18n::tr_ctx("replace dialog", "Replace"), "Datei schon geladen: Ersetzen", &mut || replace = true),
            ],
            2,
        );
        if replace {
            let mode = LoadMode::Replace(loaded.clone());
            app.tasks.add(MeshLoad::file_into(path.clone(), name.clone(), ext.clone(), mode).announced(announce));
        } else if add {
            app.tasks.add(MeshLoad::file(path.clone(), name.clone(), ext.clone()).announced(announce));
        }
        cancel || add || replace
    })
    .open(&mut app.popup);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pfade aus Argumenten/Apple Events werden nur gesammelt, nie gelesen: auch eine Datei, deren
    /// Öffnen hängen würde (FIFO ohne Schreiber), hält das Sammeln nicht auf.
    #[test]
    fn collecting_paths_reads_nothing() {
        let dir = std::env::temp_dir().join(format!("orsa-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("tray.stl");
        let _ = std::fs::remove_file(&fifo);
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());

        let missing = PathBuf::from("/nonexistent-orsa/projekt.mslicer");
        let sliced = PathBuf::from("/nonexistent-orsa/druck.ctb");
        let open = OpenInto::from_paths([fifo.clone(), missing.clone(), sliced.clone(), "notiz.txt".into()]);
        assert_eq!(open.paths(), vec![missing, sliced, fifo]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn arrival_lines_name_origin_only_when_known() {
        let tmp = Path::new("/private/tmp/kaputt.3mf");
        assert_eq!(arrival_line(tmp, "kaputt.3mf", Arrival::Failed), tr!("File could not be loaded: {name}").replace("{name}", "kaputt.3mf"));
        assert_eq!(arrival_line(tmp, "x", Arrival::Opened), tr!("File opened: {name}").replace("{name}", "x"));
        let fusion = Path::new("/var/folders/1g/a/T/Neutron/x.3mf");
        assert_eq!(arrival_line(fusion, "x", Arrival::Opened), tr!("File taken over from Fusion: {name}").replace("{name}", "x"));
        assert_eq!(arrival_line(fusion, "x", Arrival::Replaced), tr!("File replaced: {name}").replace("{name}", "x"));
    }
}
