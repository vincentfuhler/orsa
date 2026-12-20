//! ORSA als Druckziel in anderen Programmen eintragen (Fusion 360 „3D-Druck“ → Druckprogramm
//! „Benutzerdefiniert“, SolidCraft „Send to Slicer“ → „Custom…“).
//!
//! Noch nicht in der Oberfläche verdrahtet. Jede Integration besteht aus
//! - reinen Funktionen auf dem Dateitext (testbar an Kopien, nie an der echten Datei),
//! - Datei-Helfern ([`files`]): Probelauf (`dry_run`), Sicherung neben der Datei
//!   (`<name>.orsa-backup-<zeitstempel>`), atomares Schreiben, Rückgängig aus der Sicherung,
//! - einer Prüfung, ob das Zielprogramm läuft ([`process`]): beide Programme schreiben ihre
//!   Einstellungen beim Beenden zurück und würden die Änderung überschreiben.
//!
//! Alle Schreibvorgänge sind idempotent: ist schon alles eingetragen, wird weder geschrieben
//! noch gesichert.

pub mod files;
pub mod fusion;
pub mod process;
pub mod solidcraft;

use std::{fmt, path::PathBuf};

/// Gibt es die Integrationen auf diesem System? Pfade (`~/Library/…`, `/Applications`) und die
/// Prozessprüfung (`ps`) gibt es bisher nur für macOS; anderswo blendet die App den Bereich aus.
// TODO(windows): Fusion (`%LOCALAPPDATA%\Autodesk\Neutron Platform\Options`?) und SolidCraft
// unter Windows nachziehen (Pfade, Prozessprüfung ohne `ps`, Ziel `orsa.exe` statt `ORSA.app`).
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// Standardpfad der installierten App (siehe `scripts/bundle_macos_ai.sh --install`).
pub const ORSA_APP: &str = "/Applications/ORSA.app";

/// Fehler, auf die die Oberfläche gezielt reagieren soll (per `anyhow::Error::downcast_ref`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrationError {
    /// Das Zielprogramm läuft – erst beenden lassen.
    AppRunning(&'static str),
    /// Fusion kennt nur EIN benutzerdefiniertes Druckprogramm; es ist schon ein anderes
    /// eingetragen. Nachfragen, dann mit `replace_other = true` wiederholen.
    WouldReplace { previous: String },
    /// Die Einstellungsdatei existiert nicht (Programm nie gestartet / nicht installiert).
    ConfigMissing(PathBuf),
    /// Das Format eines Eintrags ist nicht sicher bekannt (siehe TODO in [`solidcraft`]).
    SchemaUnknown(&'static str),
    /// Keine Sicherung zum Wiederherstellen vorhanden.
    NoBackup(PathBuf),
}

impl fmt::Display for IntegrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AppRunning(app) => write!(f, "{app} läuft – bitte zuerst beenden"),
            Self::WouldReplace { previous } => {
                write!(
                    f,
                    "es ist bereits ein anderes Programm eingetragen: {previous}"
                )
            }
            Self::ConfigMissing(path) => {
                write!(f, "Einstellungsdatei nicht gefunden: {}", path.display())
            }
            Self::SchemaUnknown(what) => write!(f, "Format unbekannt: {what}"),
            Self::NoBackup(path) => write!(f, "keine Sicherung für {}", path.display()),
        }
    }
}

impl std::error::Error for IntegrationError {}

/// Ergebnis für eine Datei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: PathBuf,
    /// Inhalt hätte sich geändert / hat sich geändert.
    pub changed: bool,
    /// Angelegte Sicherung (nur wenn wirklich geschrieben wurde).
    pub backup: Option<PathBuf>,
    pub dry_run: bool,
}
