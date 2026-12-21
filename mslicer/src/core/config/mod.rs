use std::{fs, path::Path};

use anyhow::Result;
use common::slice::SliceConfig;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::{
    core::config::{
        peripherals::{RemotePrintConfig, SpacenavConfig},
        printers::{Printer, PrinterChoice, PrinterConfirmation},
        render::RenderConfig,
        sliced::SlicedConfig,
        ui::UiConfig,
    },
    interface::keybinds::Keybinds,
};

pub mod peripherals;
pub mod printers;
pub mod render;
pub mod sliced;
pub mod ui;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ui: UiConfig,
    pub render: RenderConfig,
    pub sliced: SlicedConfig,
    pub spacenav: SpacenavConfig,
    pub remote_print: RemotePrintConfig,
    pub default_slice_config: SliceConfig,
    pub keybinds: Keybinds,

    pub printers: Vec<Printer>,
    /// ORSA: Druckerwahl bestätigt? (Begrüßungsdialog, Chip in der Titelleiste)
    pub printer: PrinterChoice,
    #[cfg(windows)]
    pub portable: bool,
}

impl Config {
    pub fn load_or_default(config_dir: &Path) -> Self {
        match Self::load(config_dir) {
            Ok(mut config) => {
                if config.upgrade() {
                    match config.save(config_dir) {
                        Ok(()) => info!("Upgraded config to revision {}", config.ui.config_revision),
                        Err(err) => warn!("Failed to save upgraded config: {}", err),
                    }
                }
                config
            }
            Err(err) => {
                // todo: copy old config so its not lost
                warn!("Failed to load config, using defaults: {}", err);
                Config::default()
            }
        }
    }

    pub fn load(config_dir: &Path) -> Result<Self> {
        let config_file = config_dir.join("config.toml");
        Ok(if config_file.exists() {
            let file = fs::read(&config_file)?;
            let string = String::from_utf8_lossy(&file);
            let config = toml::from_str(&string)?;
            info!("Successfully loaded config file");
            config
        } else {
            info!("No config file found, using defaults");
            Self::default()
        })
    }

    /// ORSA: einmalige Korrekturen für ältere Konfigurationen; `true`, wenn sich etwas geändert
    /// hat (dann speichern). Revision 1: Design auf „System“ – ein `Light` aus der mslicer-Übernahme
    /// vor dem Fix in `system::migrate_legacy` wurde nie bewusst gewählt.
    ///
    /// Revision 2: Kürzel ohne ⌘/Strg auf Texttasten (z. B. „D“ = Löschen, „F“ = Teilen) auf die
    /// neuen Standards – getippter Text gehört jetzt dem Chat und darf nie das Projekt ändern.
    ///
    /// Revision 3: Druckerwahl – eine vorhandene (oder aus mslicer übernommene) Konfiguration hat
    /// einen Drucker, der aber nie bewusst bestätigt wurde: einmal nachfragen (D4).
    ///
    /// Revision 4: den unveränderten Platzhalter „Custom Printer“ der früheren Standardkonfiguration
    /// aus den eigenen Druckern entfernen (echte eigene Drucker bleiben).
    ///
    /// Revision 5: die Update-Prüfung fragt jetzt GitHub nach ORSA-Releases und nur mit
    /// Einwilligung. Ältere Konfigurationen gelten als nicht eingewilligt; der Stand der früheren
    /// mslicer-Prüfung (Zeitpunkt, ignorierte mslicer-Version) wird verworfen. Bestehende Nutzer
    /// werden einmal gefragt (`interface::update_prompt`).
    pub fn upgrade(&mut self) -> bool {
        let revision = self.ui.config_revision;
        if revision < 1 {
            self.ui.theme = egui::ThemePreference::System;
        }
        if revision < 2 {
            self.keybinds.migrate_text_keys();
        }
        if revision < 3 && self.printer.confirmation == PrinterConfirmation::Fresh {
            self.printer.confirmation = PrinterConfirmation::Inherited;
        }
        if revision < 4 {
            self.printers.retain(|p| !printers::is_seeded_placeholder(p));
        }
        if revision < 5 {
            self.ui.update_check_consent = false;
            self.ui.update_prompt_pending = true;
            self.ui.last_update_check = None;
            self.ui.ignore_update = None;
        }
        self.ui.config_revision = self.ui.config_revision.max(ui::CONFIG_REVISION);
        self.ui.config_revision != revision
    }

    pub fn save(&self, config_dir: &Path) -> Result<()> {
        fs::create_dir_all(config_dir)?;

        let config_file = config_dir.join("config.toml");
        let string = toml::to_string(self)?;
        fs::write(config_file, string)?;
        Ok(())
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ui: Default::default(),
            render: Default::default(),
            sliced: Default::default(),
            spacenav: Default::default(),
            remote_print: Default::default(),
            default_slice_config: Default::default(),
            keybinds: Default::default(),

            // ORSA: keine eigenen Drucker vorgegeben (früher ein Platzhalter „Custom Printer“)
            printers: Vec::new(),
            printer: Default::default(),
            #[cfg(windows)]
            portable: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::ThemePreference;

    use super::{ui::CONFIG_REVISION, Config};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("orsa-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn old_config_theme_reset_once() {
        let dir = temp_dir("config-rev0");
        std::fs::write(dir.join("config.toml"), "[ui]\ntheme = \"Light\"\n").unwrap();

        let config = Config::load_or_default(&dir);
        assert_eq!(config.ui.theme, ThemePreference::System);
        assert_eq!(config.ui.config_revision, CONFIG_REVISION);
        // gespeichert: beim nächsten Laden keine erneute Korrektur
        let saved = Config::load(&dir).unwrap();
        assert_eq!(saved.ui.theme, ThemePreference::System);
        assert_eq!(saved.ui.config_revision, CONFIG_REVISION);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn current_config_keeps_light() {
        let dir = temp_dir("config-rev1");
        std::fs::write(
            dir.join("config.toml"),
            "[ui]\ntheme = \"Light\"\nconfig_revision = 1\n",
        )
        .unwrap();

        let config = Config::load_or_default(&dir);
        assert_eq!(config.ui.theme, ThemePreference::Light);
        assert_eq!(config.ui.config_revision, CONFIG_REVISION);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gespeicherte Ein-Buchstaben-Kürzel (Löschen = D, Teilen = F …) werden einmalig auf die
    /// neuen Standards mit ⌘ umgestellt; eigene Belegungen mit ⌘ bleiben.
    #[test]
    fn letter_keybinds_migrated_once() {
        use crate::interface::keybinds::{Keybind, Keybinds};
        use egui::{Key, KeyboardShortcut, Modifiers};
        let dir = temp_dir("config-keys");
        let mut old = Config::default();
        old.ui.config_revision = 1;
        *old.keybinds.get_mut(Keybind::Delete) = KeyboardShortcut::new(Modifiers::NONE, Key::D);
        *old.keybinds.get_mut(Keybind::Split) = KeyboardShortcut::new(Modifiers::NONE, Key::F);
        *old.keybinds.get_mut(Keybind::Duplicate) = KeyboardShortcut::new(Modifiers::NONE, Key::C);
        *old.keybinds.get_mut(Keybind::Layout) = KeyboardShortcut::new(Modifiers::COMMAND, Key::K);
        old.save(&dir).unwrap();

        let config = Config::load_or_default(&dir);
        let def = Keybinds::default();
        for bind in [Keybind::Delete, Keybind::Split, Keybind::Duplicate] {
            assert!(config.keybinds.get(bind) == def.get(bind), "{}", bind.name());
        }
        assert!(config.keybinds.get(Keybind::Layout) == KeyboardShortcut::new(Modifiers::COMMAND, Key::K));
        assert_eq!(Config::load(&dir).unwrap().ui.config_revision, CONFIG_REVISION);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_config_starts_current() {
        let mut config = Config::default();
        assert_eq!(config.ui.config_revision, CONFIG_REVISION);
        assert!(!config.upgrade());
        // neue Installation: Drucker noch nie gewählt (Schritt im Begrüßungsdialog)
        assert_eq!(config.printer.confirmation, super::printers::PrinterConfirmation::Fresh);
    }

    /// ORSA (P1): neue Konfiguration ohne eigene Drucker; der alte Platzhalter verschwindet beim
    /// Laden, eigene Drucker (auch umbenannte oder geänderte Platzhalter) bleiben.
    #[test]
    fn seeded_placeholder_dropped_once() {
        use super::printers::{is_seeded_placeholder, seeded_placeholder};
        assert!(Config::default().printers.is_empty());

        let dir = temp_dir("seeded-printer");
        let mut old = Config::default();
        old.ui.config_revision = 3;
        old.printers.push(seeded_placeholder());
        let mut changed = seeded_placeholder();
        changed.resolution.x = 10_000;
        old.printers.push(changed);
        let mut renamed = seeded_placeholder();
        renamed.name = "Mein Saturn".into();
        old.printers.push(renamed);
        old.save(&dir).unwrap();

        let config = Config::load_or_default(&dir);
        assert_eq!(config.printers.len(), 2, "nur der unveränderte Platzhalter fällt weg");
        assert!(config.printers.iter().all(|p| !is_seeded_placeholder(p)));
        assert!(config.printers.iter().any(|p| p.name == "Mein Saturn"));
        assert!(config.printers.iter().any(|p| p.resolution.x == 10_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ORSA (D4): vorhandene bzw. aus mslicer übernommene Konfiguration → Drucker einmal
    /// bestätigen; danach (gespeichert) nie wieder.
    #[test]
    fn existing_config_asks_printer_once() {
        use super::printers::PrinterConfirmation;
        for (name, text) in [
            ("printer-mslicer", "[ui]\nabout = false\n"),
            ("printer-rev2", "[ui]\nconfig_revision = 2\n"),
        ] {
            let dir = temp_dir(name);
            std::fs::write(dir.join("config.toml"), text).unwrap();
            let mut config = Config::load_or_default(&dir);
            assert_eq!(config.printer.confirmation, PrinterConfirmation::Inherited, "{name}");
            config.printer.confirmation = config.printer.confirmation.confirm();
            config.save(&dir).unwrap();
            let again = Config::load_or_default(&dir);
            assert_eq!(again.printer.confirmation, PrinterConfirmation::Confirmed, "{name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        // ohne Datei: neue Installation
        let dir = temp_dir("printer-none");
        assert_eq!(Config::load_or_default(&dir).printer.confirmation, PrinterConfirmation::Fresh);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ORSA (Update-Prüfung nur mit Einwilligung): vorhandene Konfigurationen (0.1.x/0.2.0, auch
    /// aus mslicer übernommen) gelten als nicht eingewilligt; der alte mslicer-Stand fällt weg.
    /// Eine einmal erteilte Einwilligung übersteht das nächste Laden.
    #[test]
    fn existing_config_has_no_update_consent() {
        let dir = temp_dir("update-consent");
        std::fs::write(
            dir.join("config.toml"),
            "[ui]\nupdate_check = \"EveryLaunch\"\nignore_update = \"0.4.0\"\n\
             last_update_check = \"2026-01-01T00:00:00Z\"\nconfig_revision = 4\n",
        )
        .unwrap();
        let mut config = Config::load_or_default(&dir);
        assert!(!config.ui.update_check_consent && !config.ui.update_check_active());
        assert!(config.ui.ignore_update.is_none() && config.ui.last_update_check.is_none());
        assert!(config.ui.update_prompt_pending, "bestehende Nutzer einmal fragen");

        config.ui.set_update_consent(true);
        config.save(&dir).unwrap();
        assert!(Config::load_or_default(&dir).ui.update_check_active());
        let _ = std::fs::remove_dir_all(&dir);

        // ohne Datei: neue Installation, ebenfalls ohne Einwilligung
        let dir = temp_dir("update-consent-none");
        let fresh = Config::load_or_default(&dir);
        assert!(!fresh.ui.update_check_active());
        assert!(!fresh.ui.update_prompt_pending, "neue Installation: Häkchen in der Begrüßung");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
