//! Sicherung, atomares Schreiben und Rückgängig für fremde Einstellungsdateien.

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use crate::{FileChange, IntegrationError};

const BACKUP_TAG: &str = ".orsa-backup-";

/// Schreibt `new` nach `path`, sofern sich etwas ändert: vorher Sicherung neben der Datei,
/// dann atomar (temporäre Datei im selben Ordner + rename). Mit `dry_run` wird nichts
/// angefasst, nur gemeldet, ob sich etwas ändern würde.
pub fn write_with_backup(path: &Path, old: &[u8], new: &[u8], dry_run: bool) -> Result<FileChange> {
    let changed = old != new;
    let mut change = FileChange {
        path: path.to_owned(),
        changed,
        backup: None,
        dry_run,
    };
    if !changed || dry_run {
        return Ok(change);
    }
    change.backup = Some(backup(path)?);
    atomic_write(path, new)?;
    Ok(change)
}

/// Kopiert `path` nach `<name>.orsa-backup-<JJJJMMTT-hhmmss>` (bei Kollision mit `-2`, `-3` …).
pub fn backup(path: &Path) -> Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let base = format!("{}{BACKUP_TAG}{stamp}", file_name(path)?);
    let mut target = path.with_file_name(&base);
    let mut n = 2;
    while target.exists() {
        target = path.with_file_name(format!("{base}-{n}"));
        n += 1;
    }
    fs::copy(path, &target)
        .with_context(|| format!("Sicherung nach {} fehlgeschlagen", target.display()))?;
    Ok(target)
}

/// Alle Sicherungen zu `path`, älteste zuerst.
pub fn backups(path: &Path) -> Result<Vec<PathBuf>> {
    let prefix = format!("{}{BACKUP_TAG}", file_name(path)?);
    let dir = path.parent().context("Pfad ohne Ordner")?;
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix(&prefix) {
            // Zeitstempel + optionaler Zähler: nach (Zeitstempel, Zähler) sortieren
            found.push((sort_key(rest), entry.path()));
        }
    }
    found.sort();
    Ok(found.into_iter().map(|(_, p)| p).collect())
}

fn sort_key(rest: &str) -> String {
    // "20261218-153000" oder "20261218-153000-12" → Zähler links mit Nullen auffüllen
    let mut parts = rest.splitn(3, '-');
    let (date, time) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let counter: u32 = parts.next().and_then(|c| c.parse().ok()).unwrap_or(1);
    format!("{date}-{time}-{counter:08}")
}

/// Stellt die jüngste Sicherung wieder her (atomar). Die Sicherung bleibt liegen.
pub fn restore_latest(path: &Path, dry_run: bool) -> Result<FileChange> {
    let latest = (backups(path)?.pop()).ok_or_else(|| IntegrationError::NoBackup(path.into()))?;
    let backup = fs::read(&latest)?;
    let current = fs::read(path).unwrap_or_default();
    let changed = current != backup;
    if changed && !dry_run {
        atomic_write(path, &backup)?;
    }
    Ok(FileChange {
        path: path.to_owned(),
        changed,
        backup: Some(latest),
        dry_run,
    })
}

/// Temporäre Datei im selben Ordner, `fsync`, Rechte der alten Datei übernehmen, `rename`.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_file_name(format!(
        ".{}.orsa-tmp-{}",
        file_name(path)?,
        std::process::id()
    ));
    let result = (|| -> Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        if let Ok(meta) = fs::metadata(path) {
            fs::set_permissions(&tmp, meta.permissions())?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("Schreiben von {} fehlgeschlagen", path.display()))
}

fn file_name(path: &Path) -> Result<String> {
    Ok(path
        .file_name()
        .context("Pfad ohne Dateinamen")?
        .to_string_lossy()
        .into_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Eigener Testordner im System-Temp (nie in Programm-Einstellungen).
    pub fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("orsa-integrations-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backup_write_restore() {
        let dir = temp_dir("files");
        let path = dir.join("conf.xml");
        fs::write(&path, b"alt").unwrap();

        let dry = write_with_backup(&path, b"alt", b"neu", true).unwrap();
        assert!(dry.changed && dry.backup.is_none());
        assert_eq!(fs::read(&path).unwrap(), b"alt");

        let same = write_with_backup(&path, b"alt", b"alt", false).unwrap();
        assert!(!same.changed && same.backup.is_none());
        assert!(backups(&path).unwrap().is_empty());

        let done = write_with_backup(&path, b"alt", b"neu", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"neu");
        let backup = done.backup.unwrap();
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("conf.xml.orsa-backup-")
        );
        assert_eq!(fs::read(&backup).unwrap(), b"alt");

        // zweite Sicherung in derselben Sekunde → Zähler, jüngste wird wiederhergestellt
        fs::write(&path, b"zwischen").unwrap();
        write_with_backup(&path, b"zwischen", b"neuer", false).unwrap();
        assert_eq!(backups(&path).unwrap().len(), 2);
        let undo = restore_latest(&path, false).unwrap();
        assert!(undo.changed);
        assert_eq!(fs::read(&path).unwrap(), b"zwischen");
        // keine temporären Reste
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("orsa-tmp"))
            .count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn restore_without_backup() {
        let dir = temp_dir("nobackup");
        let path = dir.join("x");
        fs::write(&path, b"a").unwrap();
        let err = restore_latest(&path, false).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<IntegrationError>(),
            Some(IntegrationError::NoBackup(_))
        ));
        fs::remove_dir_all(&dir).unwrap();
    }
}
