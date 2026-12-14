use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use egui::IconData;

pub mod arguments;
pub mod assistant_chat;
pub mod live;
pub mod live_query;
pub mod memory;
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

/// ORSA: Konfigurationsordner. Fehlt er und gibt es den von mslicer, wird dessen Inhalt einmalig
/// kopiert (nicht verschoben). Zweiter Wert: `Some(Ok(mslicer-Ordner))` nach dem Kopieren,
/// `Some(Err(..))` wenn das Kopieren scheiterte, `None` ohne Übernahme.
pub fn config_dir() -> Result<(PathBuf, Option<Result<PathBuf>>)> {
    let base = dirs::config_dir().context("No config directory on this system")?;
    let dir = base.join(CONFIG_DIR_NAME);
    let legacy = base.join(LEGACY_CONFIG_DIR_NAME);
    let migrated = migrate_legacy(&legacy, &dir).map(|r| r.map(|()| legacy));
    Ok((dir, migrated))
}

/// Kopiert `legacy` nach `dir`, wenn `dir` fehlt und `legacy` ein Ordner ist.
fn migrate_legacy(legacy: &Path, dir: &Path) -> Option<Result<()>> {
    if dir.exists() || !legacy.is_dir() {
        return None;
    }
    Some(copy_dir(legacy, dir))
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
}
