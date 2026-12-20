use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use egui::IconData;

pub mod arguments;
pub mod assistant_chat;
pub mod chat_attachments;
pub mod child_process;
pub mod live;
pub mod live_query;
pub mod memory;
pub mod open_files;
#[cfg(windows)]
pub mod windows;

#[cfg(all(not(target_os = "macos"), not(orsa_icon)))]
use crate::include_dist;

/// ORSA: Name des Konfigurationsordners unter dem Systemordner (macOS:
/// `~/Library/Application Support/ORSA`). Harzprofile darin teilt die App mit dem MCP-Server.
pub const CONFIG_DIR_NAME: &str = "ORSA";
/// Konfigurationsordner von mslicer, aus dem der erste Start von ORSA übernimmt.
pub const LEGACY_CONFIG_DIR_NAME: &str = "mslicer";
/// Wird beim Übernehmen nicht kopiert (schreibt jeder Start neu).
const SKIP_ON_MIGRATION: &[&str] = &["latest.log"];
/// Ersetzt den Systemordner (Basis für `ORSA`/`mslicer`), z. B. für Starttests mit eigenem
/// Konfigordner.
const CONFIG_HOME_VAR: &str = "ORSA_CONFIG_HOME";

/// ORSA: Konfigurationsordner. Fehlt er und gibt es den von mslicer, wird dessen Inhalt einmalig
/// kopiert (nicht verschoben). Zweiter Wert: `Some(Ok(mslicer-Ordner))` nach dem Kopieren,
/// `Some(Err(..))` wenn das Kopieren scheiterte, `None` ohne Übernahme.
pub fn config_dir() -> Result<(PathBuf, Option<Result<PathBuf>>)> {
    let base = config_base()?;
    let dir = base.join(CONFIG_DIR_NAME);
    let legacy = base.join(LEGACY_CONFIG_DIR_NAME);
    let migrated = migrate_legacy(&legacy, &dir).map(|r| r.map(|()| legacy));
    Ok((dir, migrated))
}

/// ORSA: Pfad des Konfigurationsordners wie [`config_dir`], ohne Übernahme aus mslicer (keine
/// Schreibzugriffe). Geht als `ORSA_CONFIG_DIR` an den Chat und den MCP-Server.
pub fn config_dir_path() -> Result<PathBuf> {
    Ok(config_base()?.join(CONFIG_DIR_NAME))
}

/// Systemordner für Konfigurationen (bzw. `ORSA_CONFIG_HOME`).
fn config_base() -> Result<PathBuf> {
    match std::env::var_os(CONFIG_HOME_VAR).filter(|v| !v.is_empty()) {
        Some(base) => Ok(PathBuf::from(base)),
        None => dirs::config_dir().context("No config directory on this system"),
    }
}

/// ORSA: Gibt es neben dem ORSA-Ordner einen von mslicer (die Konfiguration stammt dann von dort;
/// Text der Rückfrage „Aus mslicer übernommen: …“)?
pub fn legacy_config_exists() -> bool {
    config_base().is_ok_and(|base| base.join(LEGACY_CONFIG_DIR_NAME).is_dir())
}

/// Kopiert `legacy` nach `dir`, wenn `dir` fehlt und `legacy` ein Ordner ist. Das Design wird
/// dabei auf „System“ gesetzt: In mslicer-Konfigurationen steht oft noch ein `Light`, das nie
/// bewusst gewählt wurde (die Einstellung wurde früher nicht gespeichert).
fn migrate_legacy(legacy: &Path, dir: &Path) -> Option<Result<()>> {
    if dir.exists() || !legacy.is_dir() {
        return None;
    }
    Some(copy_dir(legacy, dir).and_then(|()| reset_theme(&dir.join("config.toml"))))
}

/// Setzt `ui.theme` in einer übernommenen `config.toml` auf `"System"`; alle anderen Werte
/// bleiben. Ohne Datei bzw. ohne `[ui]` gilt ohnehin der Standard (System).
fn reset_theme(config_file: &Path) -> Result<()> {
    if !config_file.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(config_file)
        .with_context(|| format!("Reading {}", config_file.display()))?;
    let mut table: toml::Table = toml::from_str(&text)
        .with_context(|| format!("Parsing {}", config_file.display()))?;
    let Some(toml::Value::Table(ui)) = table.get_mut("ui") else {
        return Ok(());
    };
    if ui.get("theme").and_then(toml::Value::as_str) == Some("System") {
        return Ok(());
    }
    ui.insert("theme".into(), toml::Value::String("System".into()));
    fs::write(config_file, toml::to_string(&table)?)
        .with_context(|| format!("Writing {}", config_file.display()))
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).with_context(|| format!("Creating {}", to.display()))?;
    for entry in fs::read_dir(from).with_context(|| format!("Reading {}", from.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        if SKIP_ON_MIGRATION.iter().any(|s| name == *s) {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        if entry.file_type()?.is_dir() {
            copy_dir(&src, &dst)?;
        } else {
            fs::copy(&src, &dst)
                .with_context(|| format!("Copying {} to {}", src.display(), dst.display()))?;
        }
    }
    Ok(())
}

/// ORSA: Fenster-/Dock-Icon aus `mslicer/assets/orsa/orsa-256.png` (falls beim Bauen
/// vorhanden, siehe build.rs). Im macOS-App-Bundle gilt das Icon des Bundles.
#[cfg(orsa_icon)]
pub fn icon() -> IconData {
    if cfg!(target_os = "macos") && in_app_bundle() {
        return IconData::default();
    }
    let bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/orsa/orsa-256.png"));
    let icon = image::load_from_memory(bytes).unwrap();
    IconData {
        rgba: icon.to_rgba8().to_vec(),
        width: icon.width(),
        height: icon.height(),
    }
}

#[cfg(orsa_icon)]
fn in_app_bundle() -> bool {
    std::env::current_exe()
        .is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"))
}

// On MacOS the icons are loaded automacally from the icon.icns file.
#[cfg(all(target_os = "macos", not(orsa_icon)))]
pub fn icon() -> IconData {
    IconData::default()
}

#[cfg(all(not(target_os = "macos"), not(orsa_icon)))]
pub fn icon() -> IconData {
    let icon = image::load_from_memory(include_dist!("icon.png")).unwrap();
    IconData {
        rgba: icon.to_rgba8().to_vec(),
        width: icon.width(),
        height: icon.height(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_mslicer_config_once() {
        let root = std::env::temp_dir().join(format!("orsa-migrate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (legacy, dir) = (root.join("mslicer"), root.join("ORSA"));

        // ohne mslicer-Ordner: nichts zu tun
        assert!(migrate_legacy(&legacy, &dir).is_none());

        fs::create_dir_all(legacy.join("resins")).unwrap();
        fs::write(legacy.join("config.toml"), "a = 1").unwrap();
        fs::write(legacy.join("latest.log"), "log").unwrap();
        fs::write(legacy.join("resins/grau.toml"), "name = 'Grau'").unwrap();

        assert!(migrate_legacy(&legacy, &dir).unwrap().is_ok());
        assert_eq!(fs::read_to_string(dir.join("config.toml")).unwrap(), "a = 1");
        assert_eq!(fs::read_to_string(dir.join("resins/grau.toml")).unwrap(), "name = 'Grau'");
        assert!(!dir.join("latest.log").exists());
        // kopiert, nicht verschoben
        assert!(legacy.join("config.toml").exists());

        // ORSA-Ordner vorhanden: keine erneute Übernahme
        fs::write(dir.join("config.toml"), "a = 2").unwrap();
        assert!(migrate_legacy(&legacy, &dir).is_none());
        assert_eq!(fs::read_to_string(dir.join("config.toml")).unwrap(), "a = 2");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn migration_resets_theme_to_system() {
        use crate::core::config::Config;
        use egui::ThemePreference;

        let root = std::env::temp_dir().join(format!("orsa-migrate-theme-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (legacy, dir) = (root.join("mslicer"), root.join("ORSA"));
        fs::create_dir_all(&legacy).unwrap();
        let mut old = Config::default();
        old.ui.theme = ThemePreference::Light;
        old.ui.quick_layout_spacing = common::units::Milimeters::new(7.0);
        old.save(&legacy).unwrap();

        // erster Start: Design „System“, Rest unverändert, mslicer-Datei unberührt
        assert!(migrate_legacy(&legacy, &dir).unwrap().is_ok());
        let migrated = Config::load(&dir).unwrap();
        assert_eq!(migrated.ui.theme, ThemePreference::System);
        assert_eq!(migrated.ui.quick_layout_spacing.raw(), 7.0);
        assert_eq!(Config::load(&legacy).unwrap().ui.theme, ThemePreference::Light);

        // danach bewusst gewählt: bleibt (keine erneute Übernahme)
        let mut chosen = migrated;
        chosen.ui.theme = ThemePreference::Light;
        chosen.save(&dir).unwrap();
        assert!(migrate_legacy(&legacy, &dir).is_none());
        assert_eq!(Config::load(&dir).unwrap().ui.theme, ThemePreference::Light);

        let _ = fs::remove_dir_all(&root);
    }
}
