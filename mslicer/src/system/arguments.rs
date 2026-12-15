use std::{
    env,
    path::{Path, PathBuf},
};

use tracing::warn;

use crate::{
    core::App,
    interface::popup::{Popup, PopupIcon, confirm_unsaved},
    task::{LoadSliced, MeshLoad, ProjectLoad},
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
            "stl" | "obj" => self.models.push((ext.into_owned(), path)),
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
            // ORSA: fehlende/unlesbare Datei meldet die UI, statt die App zu beenden
            match MeshLoad::file(path.clone(), name, ext) {
                Ok(task) => app.tasks.add(task),
                Err(err) => {
                    warn!("Cannot open `{}`: {err}", path.display());
                    let body = format!("{}\n{err}", path.display());
                    app.popup
                        .open(Popup::simple(tr!("Failed to Load Model"), PopupIcon::Error, body));
                }
            }
        }
    }
}
