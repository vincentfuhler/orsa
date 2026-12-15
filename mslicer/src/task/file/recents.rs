//! ORSA: Zuletzt geöffnete Dateien im Hintergrund prüfen. Früher lief `Recents::remove_broken`
//! beim Start im Hauptthread – liegt eine davon in einem geschützten Ordner (z. B. Downloads),
//! hing schon das `stat` am Freigabedialog von macOS, bevor das Fenster erschien.

use std::path::PathBuf;

use crate::{
    core::config::ui::Recents,
    task::{PollResult, Task, TaskApp, thread::TaskThread},
};

pub struct RecentsCheck {
    handle: TaskThread<Vec<PathBuf>>,
}

impl RecentsCheck {
    pub fn new(recents: &Recents) -> Self {
        let paths: Vec<PathBuf> = (recents.pinned.iter().chain(&recents.projects).chain(&recents.other))
            .map(|r| r.path.clone())
            .collect();
        Self { handle: TaskThread::spawn(move || missing(paths)) }
    }
}

/// Pfade, die sicher nicht mehr existieren. Nicht prüfbare (fehlende Freigabe) bleiben stehen.
fn missing(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.into_iter().filter(|p| matches!(p.try_exists(), Ok(false))).collect()
}

impl Task for RecentsCheck {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        self.handle.poll_ignore_err().into_poll_result(|missing| {
            missing.iter().for_each(|path| app.config.ui.recents.remove(path));
            PollResult::complete()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_paths_are_dropped() {
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let gone = PathBuf::from("/nonexistent-orsa/teil.stl");
        assert_eq!(missing(vec![here, gone.clone()]), vec![gone]);
    }
}
