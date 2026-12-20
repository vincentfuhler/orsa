//! ORSA: Dateien nur im Hintergrund öffnen.
//!
//! Unter macOS kann schon das Öffnen (oder ein `stat`) einer Datei in einem geschützten Ordner
//! (Downloads, Schreibtisch, Dokumente, Wechselmedien) hängen, solange der Freigabedialog des
//! Systems (TCC) offen ist – im Hauptthread hieße das: kein Fenster, keine Meldung. Deshalb öffnen
//! die Lade-Aufgaben ihre Datei im Aufgaben-Thread über [`OpenWatch`]; die UI sieht, ob das Öffnen
//! noch aussteht, zeigt nach [`WAIT_HINT_AFTER`] einen Hinweis und bei Fehlern eine verständliche
//! Meldung ([`open_error`]).

use std::{
    fs::File,
    io,
    path::{Component, Path},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::interface::popup::{Popup, PopupIcon, PopupManager};

/// Ab dieser Wartezeit auf das Öffnen erscheint der Hinweis „Warte auf Zugriff …“.
pub const WAIT_HINT_AFTER: Duration = Duration::from_secs(5);

/// `EPERM`: unter macOS die Antwort der Datenschutz-Freigabe (TCC), nicht der Dateirechte.
const EPERM: i32 = 1;

/// Beobachtet das Öffnen einer Datei im Hintergrund (Klon in den Thread, Klon in der Aufgabe).
#[derive(Clone)]
pub struct OpenWatch(Arc<WatchInner>);

struct WatchInner {
    started: Instant,
    /// Ordner, auf den gewartet wird (für Hinweis und Meldung)
    folder: String,
    /// `open` ist zurückgekehrt (erfolgreich oder nicht)
    settled: AtomicBool,
    /// Hinweis schon gezeigt
    hinted: AtomicBool,
}

impl OpenWatch {
    pub fn new(path: &Path) -> Self {
        Self(Arc::new(WatchInner {
            started: Instant::now(),
            folder: access_folder(path),
            settled: AtomicBool::new(false),
            hinted: AtomicBool::new(false),
        }))
    }

    /// Öffnet `path` (im Aufgaben-Thread aufrufen). Fehler als verständlicher Text.
    pub fn open(&self, path: &Path) -> Result<File, String> {
        let file = File::open(path);
        self.0.settled.store(true, Ordering::Release);
        file.map_err(|err| open_error(path, &err))
    }

    /// Öffnen ist zurückgekehrt.
    pub fn settled(&self) -> bool {
        self.0.settled.load(Ordering::Acquire)
    }

    /// Wartet schon länger als `after` auf das Öffnen.
    fn waiting_longer_than(&self, after: Duration) -> bool {
        !self.settled() && self.0.started.elapsed() >= after
    }

    /// Wartet auffällig lange (siehe [`WAIT_HINT_AFTER`]).
    pub fn waiting(&self) -> bool {
        self.waiting_longer_than(WAIT_HINT_AFTER)
    }

    /// „Warte auf Zugriff auf „Downloads“ …“
    pub fn waiting_text(&self) -> String {
        tr!("Waiting for access to “{}” …").replace("{}", &self.0.folder)
    }

    /// Name für die Aufgabenliste: während des Wartens der Hinweis, sonst `name`.
    pub fn status_name(&self, name: &'static str) -> std::borrow::Cow<'static, str> {
        if self.waiting() { self.waiting_text().into() } else { name.into() }
    }

    /// In `poll` der Aufgabe aufrufen: zeigt nach [`WAIT_HINT_AFTER`] einmal einen Hinweis, der
    /// sich von selbst schließt, sobald das Öffnen zurückkehrt (das Laden läuft weiter).
    pub fn poll_hint(&self, popup: &mut PopupManager) {
        if self.waiting() && !self.0.hinted.swap(true, Ordering::Relaxed) {
            popup.open(self.hint_popup());
        }
    }

    fn hint_popup(&self) -> Popup {
        let body = format!(
            "{}\n{}",
            self.waiting_text(),
            tr!("macOS may be asking for permission – answer the system dialog, or allow ORSA under System Settings › Privacy & Security › Files and Folders.")
        );
        let watch = self.clone();
        Popup::simple_until(tr!("Waiting for Access"), PopupIcon::Info, body, move || watch.settled())
    }
}

/// Ordner, dessen Freigabe fehlt: geschützte Ordner im Benutzerordner (Downloads, Schreibtisch,
/// Dokumente …) auch für Dateien in Unterordnern, Wechselmedien unter `/Volumes/<Name>`, sonst der
/// Ordner der Datei.
pub fn access_folder(path: &Path) -> String {
    const PROTECTED: [&str; 6] = ["Downloads", "Desktop", "Documents", "Pictures", "Movies", "Music"];
    if let Some(rest) = dirs::home_dir().and_then(|home| path.strip_prefix(home).ok())
        && let Some(Component::Normal(first)) = rest.components().next()
        && PROTECTED.iter().any(|p| first == *p)
        && rest.components().count() > 1
    {
        return first.to_string_lossy().into_owned();
    }
    if let Ok(rest) = path.strip_prefix("/Volumes")
        && let Some(Component::Normal(volume)) = rest.components().next()
    {
        return volume.to_string_lossy().into_owned();
    }
    path.parent()
        .and_then(|p| p.file_name())
        .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Verständliche Meldung für einen Fehler beim Öffnen von `path` (Pfad in der letzten Zeile).
pub fn open_error(path: &Path, err: &io::Error) -> String {
    let folder = access_folder(path);
    let reason = match err.kind() {
        // EPERM: Datenschutz-Freigabe des Systems; EACCES: Dateirechte
        io::ErrorKind::PermissionDenied if err.raw_os_error() == Some(EPERM) => format!(
            "{} – {}",
            tr!("No access to “{}”").replace("{}", &folder),
            tr!("allow ORSA under System Settings › Privacy & Security › Files and Folders.")
        ),
        io::ErrorKind::PermissionDenied => format!(
            "{} – {}",
            tr!("No access to “{}”").replace("{}", &folder),
            tr!("the file may not be read (check its permissions in Finder › Get Info).")
        ),
        io::ErrorKind::NotFound => tr!("The file does not exist (anymore).").to_owned(),
        io::ErrorKind::IsADirectory => tr!("This is a folder, not a file.").to_owned(),
        _ => err.to_string(),
    };
    format!("{reason}\n{}", path.display())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn folder_names() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(access_folder(&home.join("Downloads/tray.stl")), "Downloads");
        assert_eq!(access_folder(&home.join("Downloads/a/b/tray.stl")), "Downloads");
        assert_eq!(access_folder(&home.join("Desktop/x.stl")), "Desktop");
        assert_eq!(access_folder(Path::new("/Volumes/USB Stick/teil.stl")), "USB Stick");
        assert_eq!(access_folder(Path::new("/tmp/modelle/teil.stl")), "modelle");
    }

    #[test]
    fn eperm_points_to_privacy_settings() {
        let path = dirs::home_dir().unwrap().join("Downloads/tray.stl");
        let msg = open_error(&path, &io::Error::from_raw_os_error(EPERM));
        let expected = format!(
            "{} – {}",
            tr!("No access to “{}”").replace("{}", "Downloads"),
            tr!("allow ORSA under System Settings › Privacy & Security › Files and Folders.")
        );
        assert!(msg.starts_with(&expected), "{msg}");
        assert!(msg.ends_with(&*path.to_string_lossy()), "{msg}");
    }

    /// Nicht lesbare Datei (chmod 000): verständliche Meldung statt „os error 13“.
    #[test]
    #[cfg(unix)]
    fn unreadable_file_gives_readable_message() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir("unreadable");
        let path = dir.join("teil.stl");
        std::fs::write(&path, b"solid x\nendsolid x\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();

        let watch = OpenWatch::new(&path);
        let msg = watch.open(&path).unwrap_err();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(watch.settled());
        let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
        let expected = format!(
            "{} – {}",
            tr!("No access to “{}”").replace("{}", &folder),
            tr!("the file may not be read (check its permissions in Finder › Get Info).")
        );
        assert!(msg.starts_with(&expected), "{msg}");
        assert!(!msg.contains("os error"), "{msg}");
    }

    #[test]
    fn missing_file() {
        let path = PathBuf::from("/nonexistent-orsa/teil.stl");
        let msg = OpenWatch::new(&path).open(&path).unwrap_err();
        assert!(msg.starts_with(tr!("The file does not exist (anymore).")), "{msg}");
    }

    /// Hängendes Öffnen (FIFO ohne Schreiber, wie ein offener Freigabedialog): die Wartezeit wird
    /// erkannt, ohne den aufrufenden Thread zu blockieren.
    #[test]
    fn hanging_open_is_detected() {
        let dir = tempdir("fifo");
        let path = dir.join("haengt.stl");
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());

        let watch = OpenWatch::new(&path);
        let thread = std::thread::spawn({
            let (watch, path) = (watch.clone(), path.clone());
            move || watch.open(&path).is_ok()
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!watch.settled());
        assert!(watch.waiting_longer_than(Duration::from_millis(10)));
        assert!(!watch.waiting(), "Hinweis erst nach {WAIT_HINT_AFTER:?}");

        // Schreiber öffnen → das Öffnen kehrt zurück
        drop(std::fs::OpenOptions::new().write(true).open(&path).unwrap());
        assert!(thread.join().unwrap());
        assert!(watch.settled() && !watch.waiting_longer_than(Duration::ZERO));
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(crate) fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orsa-open-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
