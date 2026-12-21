use std::{borrow::Cow, path::PathBuf};

use chrono::{DateTime, Duration, Utc};
use common::units::Milimeters;
use egui::ThemePreference;
use serde::{Deserialize, Serialize};

pub const B_PER_MIB: usize = 0x100000;
/// ORSA: aktueller Stand von [`UiConfig::config_revision`] (siehe `Config::upgrade`).
pub const CONFIG_REVISION: u32 = 5;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    // Panels
    // mslicer-ai: früher `panels` (gespeichertes Andock-Layout); alte Einträge werden beim
    // Laden ignoriert und beim Speichern nicht mehr geschrieben.
    pub about: bool,
    pub tasks: bool,

    // Preferences
    /// ORSA: Design System/Hell/Dunkel. Alte Konfigurationen mit `"Dark"`/`"Light"` werden
    /// unverändert übernommen; fehlt der Eintrag, folgt die App dem System.
    pub theme: ThemePreference,
    /// mslicer-ai: Oberflächensprache
    pub language: crate::i18n::Language,
    /// mslicer-ai: Assistent (KI) ein/aus. Aus = überall ausgeblendet außer unter Werkzeuge,
    /// und der Live-Kanal nimmt keine Befehle an.
    pub assistant: bool,
    /// mslicer-ai: gewähltes Harzprofil (Dateiname ohne Endung in `resins/`)
    pub resin: Option<String>,
    pub history_max_mesh_size: u32, // in MiB
    pub quick_layout_spacing: Milimeters,
    pub hover_overlay: bool,
    pub hover_overlay_detail: bool,
    /// mslicer-ai: Karten über der 3D-Ansicht (links „Objekte“, rechts Ergebnis des Reiters)
    pub objects_card: bool,
    pub result_card: bool,
    /// ORSA: Querstreben der Stützen in der 3D-Ansicht zeigen (nur Anzeige – Slicen und Export
    /// enthalten sie immer); Ansicht › Darstellung › Streben
    pub show_braces: bool,
    /// mslicer-ai: Protokoll-Fenster (Ansicht › Fenster › Bereiche)
    pub logs: bool,
    /// mslicer-ai: Chat-Leiste rechts auf den schmalen Streifen eingeklappt (⌘J)
    pub assistant_collapsed: bool,
    /// mslicer-ai: Breite der Chat-Leiste als Anteil der Fensterbreite (Standard 1/3; angezeigt
    /// mindestens 300 Punkte, höchstens 50 %). Ersetzt die frühere feste Breite `chat_width`.
    pub chat_width_frac: f32,
    /// mslicer-ai: Pfad zur Claude-Code-CLI für den eingebauten Chat (`None` = PATH, dann
    /// `~/.local/bin/claude`)
    pub assistant_cli: Option<PathBuf>,
    /// mslicer-ai: Arbeitsverzeichnis des Chats (CLAUDE.md + MCP-Konfiguration);
    /// `None` = [`crate::system::assistant_chat::default_cwd`] (`$ORSA_MCP_DIR`, MCP-Repo neben der App, Kopie der Bundle-Dateien)
    pub assistant_cwd: Option<PathBuf>,
    /// mslicer-ai: Modell des Chats (`--model`); Standard = `model` aus
    /// `~/.claude/settings.json`, `None` = Standard der CLI
    pub assistant_model: Option<String>,
    /// ORSA (Tankreinigung T1): ein Griff wurde eingefügt, die Reinigung ist noch nicht
    /// abgehakt – „Tankreinigung …“ öffnet dann gleich Reiter 2
    pub tank_grip_pending: bool,

    // Update Check
    /// ORSA: gewünschte Häufigkeit der Update-Prüfung. Wirksam nur mit
    /// [`Self::update_check_consent`] (siehe [`Self::effective_update_check`]).
    pub update_check: UpdateCheckFrequency,
    /// ORSA: Einwilligung in die Update-Prüfung (Anfrage an api.github.com). Ohne sie stellt ORSA
    /// keine Anfrage; erteilt nur über das Häkchen im Begrüßungsdialog bzw. die Einstellung.
    /// Fehlt der Eintrag (ältere Datei), gilt: nicht eingewilligt.
    pub update_check_consent: bool,
    /// ORSA: einmalige Nachfrage „Update-Hinweise“ für bestehende Nutzer steht noch aus (nur nach
    /// dem Upgrade auf Revision 5 gesetzt; neue Installationen entscheiden im Begrüßungsdialog).
    /// „Aktivieren“, „Nein danke“ oder jede andere Entscheidung über die Update-Prüfung löscht
    /// sie; Schließen ohne Wahl nicht (nächster Start fragt wieder).
    pub update_prompt_pending: bool,
    pub last_update_check: Option<DateTime<Utc>>,
    /// ORSA-Version (`x.y.z`), für die „Diese Version überspringen“ gewählt wurde.
    pub ignore_update: Option<String>,

    // Tracked
    pub recents: Recents,

    /// ORSA: Stand einmaliger Korrekturen beim Laden. Fehlt der Eintrag (ältere Datei), gilt 0;
    /// neue Konfigurationen starten mit [`CONFIG_REVISION`].
    #[serde(default)]
    pub config_revision: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Recents {
    pub max: u8,

    pub pinned: Vec<RecentFile>,
    pub projects: Vec<RecentFile>,
    pub other: Vec<RecentFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentFile {
    pub path: PathBuf,
    pub date: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckFrequency {
    Never,
    EveryLaunch,
    Daily,
    Weekly,
}

impl Recents {
    pub fn is_empty(&self) -> bool {
        self.pinned.is_empty() && self.projects.is_empty() && self.other.is_empty()
    }

    pub fn remove(&mut self, path: &PathBuf) {
        self.projects.retain(|r| &r.path != path);
        self.other.retain(|r| &r.path != path);
        self.pinned.retain(|r| &r.path != path);
    }

    pub fn toggle_pin(&mut self, path: PathBuf) {
        let pinned = self.pinned.iter().any(|r| r.path == path);
        self.remove(&path);

        if pinned {
            self.add_recent(path);
        } else {
            self.pinned.push(RecentFile::new(path));
        }
    }

    pub fn add_recent(&mut self, path: PathBuf) {
        if self.pinned.iter().any(|r| r.path == path) {
            return;
        }

        let is_project_file = path
            .extension()
            .map(|ext| ext == "mslicer")
            .unwrap_or_default();
        let list = &mut [&mut self.other, &mut self.projects][is_project_file as usize];

        list.retain(|r| r.path != path);
        while list.len() >= self.max as usize {
            list.pop();
        }

        list.insert(0, RecentFile::new(path));
    }
}

impl RecentFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            date: Utc::now(),
        }
    }

    pub fn name(&self) -> Cow<'_, str> {
        self.path.file_name().unwrap().to_string_lossy()
    }
}

// todo: dropdown enum macro?
impl UpdateCheckFrequency {
    pub const ALL: [Self; 4] = [Self::Never, Self::EveryLaunch, Self::Daily, Self::Weekly];

    pub fn name(&self) -> &'static str {
        match self {
            UpdateCheckFrequency::Never => "Never",
            UpdateCheckFrequency::EveryLaunch => "Every Launch",
            UpdateCheckFrequency::Daily => "Daily",
            UpdateCheckFrequency::Weekly => "Weekly",
        }
    }

    pub fn as_duration(&self) -> Option<Duration> {
        Some(match self {
            UpdateCheckFrequency::Never => return None,
            UpdateCheckFrequency::EveryLaunch => Duration::zero(),
            UpdateCheckFrequency::Daily => Duration::days(1),
            UpdateCheckFrequency::Weekly => Duration::days(7),
        })
    }

    pub fn enabled(&self) -> bool {
        !matches!(self, UpdateCheckFrequency::Never)
    }
}

impl UiConfig {
    /// Häufigkeit, mit der tatsächlich geprüft wird: ohne Einwilligung „Nie“.
    pub fn effective_update_check(&self) -> UpdateCheckFrequency {
        if self.update_check_consent { self.update_check } else { UpdateCheckFrequency::Never }
    }

    /// Darf ORSA überhaupt nach Updates fragen (Einwilligung und nicht „Nie“)?
    pub fn update_check_active(&self) -> bool {
        self.effective_update_check().enabled()
    }

    /// Häkchen „Beim Start nach neuen ORSA-Versionen suchen“: an = Einwilligung (mit der
    /// gewählten Häufigkeit, bei „Nie“ täglich), aus = keine Anfragen mehr.
    pub fn set_update_consent(&mut self, consent: bool) {
        self.update_check_consent = consent;
        self.update_prompt_pending = false;
        if consent && !self.update_check.enabled() {
            self.update_check = UpdateCheckFrequency::Daily;
        }
    }

    /// Auswahl in den Einstellungen: „Nie“ nimmt die Einwilligung zurück, jede andere
    /// Häufigkeit erteilt sie.
    pub fn set_update_check(&mut self, freq: UpdateCheckFrequency) {
        self.update_prompt_pending = false;
        if freq.enabled() {
            self.update_check = freq;
            self.update_check_consent = true;
        } else {
            self.update_check_consent = false;
        }
    }
}

impl Default for Recents {
    fn default() -> Self {
        Self {
            max: 5,

            pinned: Default::default(),
            projects: Default::default(),
            other: Default::default(),
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            about: true,
            tasks: true,

            theme: ThemePreference::System,
            language: crate::i18n::Language::German,
            assistant: true,
            resin: None,
            history_max_mesh_size: 20,
            quick_layout_spacing: Milimeters::new(2.0),
            hover_overlay: true,
            hover_overlay_detail: false,
            objects_card: true,
            result_card: true,
            show_braces: true,
            logs: false,
            assistant_collapsed: false,
            chat_width_frac: 1.0 / 3.0,
            assistant_cli: None,
            assistant_cwd: None,
            assistant_model: crate::system::assistant_chat::default_model(),
            tank_grip_pending: false,

            update_check: UpdateCheckFrequency::Daily,
            update_check_consent: false,
            update_prompt_pending: false,
            last_update_check: None,
            ignore_update: None,

            recents: Default::default(),

            config_revision: CONFIG_REVISION,
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::ThemePreference;

    use super::{UiConfig, UpdateCheckFrequency};

    fn theme(toml_src: &str) -> ThemePreference {
        toml::from_str::<UiConfig>(toml_src).unwrap().theme
    }

    #[test]
    fn theme_preference_is_backwards_compatible() {
        assert_eq!(theme("theme = \"Dark\""), ThemePreference::Dark);
        assert_eq!(theme("theme = \"Light\""), ThemePreference::Light);
        assert_eq!(theme("theme = \"System\""), ThemePreference::System);
        assert_eq!(theme(""), ThemePreference::System);
    }

    #[test]
    fn theme_preference_roundtrips() {
        for pref in [ThemePreference::System, ThemePreference::Light, ThemePreference::Dark] {
            let cfg = UiConfig { theme: pref, ..Default::default() };
            let s = toml::to_string(&cfg).unwrap();
            assert_eq!(theme(&s), pref);
        }
    }

    /// Neue Konfiguration: keine Einwilligung, also keine Update-Prüfung.
    #[test]
    fn update_check_off_without_consent() {
        let cfg = UiConfig::default();
        assert!(!cfg.update_check_consent);
        assert!(!cfg.update_check_active());
        assert!(cfg.effective_update_check() == UpdateCheckFrequency::Never);
        // ältere Datei ohne Eintrag (mslicer-Standard „Every Launch“): ebenfalls nicht eingewilligt
        let old: UiConfig = toml::from_str("update_check = \"EveryLaunch\"").unwrap();
        assert!(!old.update_check_active());
    }

    #[test]
    fn update_consent_and_frequency_share_state() {
        let mut cfg = UiConfig::default();
        cfg.set_update_consent(true);
        assert!(cfg.update_check_active());
        assert!(cfg.effective_update_check() == UpdateCheckFrequency::Daily);

        cfg.set_update_check(UpdateCheckFrequency::Weekly);
        assert!(cfg.effective_update_check() == UpdateCheckFrequency::Weekly);
        // „Nie“ in den Einstellungen = Einwilligung zurück
        cfg.set_update_check(UpdateCheckFrequency::Never);
        assert!(!cfg.update_check_consent && !cfg.update_check_active());
        // Häkchen wieder an: frühere Häufigkeit bleibt
        cfg.set_update_consent(true);
        assert!(cfg.effective_update_check() == UpdateCheckFrequency::Weekly);
        cfg.set_update_consent(false);
        assert!(!cfg.update_check_active());
        // gespeichert und wieder geladen
        cfg.set_update_consent(true);
        let back: UiConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
        assert!(back.update_check_active());
        // eine gespeicherte Häufigkeit „Nie“ wird beim Einwilligen zu „täglich“
        let mut never = UiConfig { update_check: UpdateCheckFrequency::Never, ..Default::default() };
        never.set_update_consent(true);
        assert!(never.effective_update_check() == UpdateCheckFrequency::Daily);
    }
}
