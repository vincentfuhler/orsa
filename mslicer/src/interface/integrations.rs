//! ORSA: Einstellungen › „Integrationen“: ORSA als Druckziel in Fusion 360 („3D-Druck“ →
//! Druckprogramm „Benutzerdefiniert“) und SolidCraft („An Slicer senden“ › „Custom…“)
//! eintragen bzw. die Änderung zurücknehmen.
//!
//! Die Arbeit machen die Funktionen der Bibliothek `integrations` (Probelauf, Sicherung neben
//! der Datei, atomares Schreiben, Prüfung „Programm läuft“). Hier: Statuszeile je Programm,
//! „Einrichten“/„Rückgängig“ und der Zustimmungsdialog mit Probelauf-Zusammenfassung und
//! Sicherungspfad. Fusion kennt nur EIN benutzerdefiniertes Programm – ist schon ein anderes
//! eingetragen, nennt der Dialog es und fragt, ob ORSA es ersetzen soll.

use std::path::{Path, PathBuf};

use egui::{Color32, Id, Label, RichText, Ui};
use integrations::{FileChange, IntegrationError, ORSA_APP, files, fusion, process, solidcraft};

use crate::{
    core::App,
    interface::popup::{Popup, armed_dialog_buttons},
};

/// So lange (s) gilt ein gelesener Stand (liest Dateien und die Prozessliste).
const REFRESH_SECONDS: f64 = 5.0;

#[derive(Clone, Default)]
struct Status {
    checked_at: Option<f64>,
    orsa_installed: bool,
    fusion: AppStatus,
    solidcraft: AppStatus,
}

#[derive(Clone, Default)]
struct AppStatus {
    /// Einstellungsdatei gefunden
    found: bool,
    /// ORSA ist eingetragen
    set_up: bool,
    /// Kurzbeschreibung des Stands
    line: String,
    running: bool,
    /// jüngste Sicherung (für „Rückgängig“)
    backup: Option<PathBuf>,
}

fn status_id() -> Id {
    Id::new("orsa_integrations_status")
}

/// Stand beim nächsten Zeichnen neu lesen (nach Einrichten/Rückgängig).
fn invalidate(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_temp::<Status>(status_id()));
}

fn status(ctx: &egui::Context) -> Status {
    let now = ctx.input(|i| i.time);
    let cached = ctx.data(|d| d.get_temp::<Status>(status_id()));
    if let Some(status) = cached
        && status.checked_at.is_some_and(|t| now - t < REFRESH_SECONDS)
    {
        return status;
    }
    let commands = process::command_lines();
    let status = Status {
        checked_at: Some(now),
        orsa_installed: Path::new(ORSA_APP).exists(),
        fusion: fusion_status(commands.iter().any(|c| process::is_fusion(c))),
        solidcraft: solidcraft_status(commands.iter().any(|c| process::is_solidcraft_gui(c))),
    };
    ctx.data_mut(|d| d.insert_temp(status_id(), status.clone()));
    status
}

fn latest_backup(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().filter_map(|p| files::backups(p).ok()?.pop()).max_by(|a, b| a.file_name().cmp(&b.file_name()))
}

fn fusion_status(running: bool) -> AppStatus {
    let Some(dir) = fusion::options_dir() else { return AppStatus::default() };
    let paths = fusion::config_files(&dir);
    let backup = latest_backup(&paths);
    match fusion::inspect(&dir) {
        Ok(states) => {
            let state = states.into_iter().next().map(|(_, s)| s).unwrap_or_default();
            AppStatus {
                found: true,
                set_up: state.is_set_to(ORSA_APP),
                line: fusion_line(&state),
                running,
                backup,
            }
        }
        Err(_) => AppStatus {
            line: tr!("Fusion 360 not found (no settings file).").into(),
            running,
            backup,
            ..Default::default()
        },
    }
}

/// Statuszeile für Fusion aus dem gelesenen Stand.
fn fusion_line(state: &fusion::FusionState) -> String {
    if state.is_set_to(ORSA_APP) {
        return tr!("Set up: 3D Print sends to ORSA.").into();
    }
    match state.custom_app_name() {
        Some(name) => tr!("Not set up – custom program in Fusion: {name}").replace("{name}", &name),
        None => tr!("Not set up.").into(),
    }
}

fn solidcraft_status(running: bool) -> AppStatus {
    let Some(path) = solidcraft::config_path() else { return AppStatus::default() };
    let backup = latest_backup(std::slice::from_ref(&path));
    match solidcraft::inspect(&path) {
        Ok(state) => {
            let set_up = state.has_app(ORSA_APP);
            let line = match (set_up, state.custom_slicers.len()) {
                (true, _) => tr!("ORSA is listed under Custom….").to_owned(),
                (false, n) => tr!("Not set up – own slicer programs in SolidCraft: {n}").replace("{n}", &n.to_string()),
            };
            AppStatus { found: true, set_up, line, running, backup }
        }
        Err(_) => AppStatus {
            line: tr!("SolidCraft not found (no settings file).").into(),
            running,
            backup,
            ..Default::default()
        },
    }
}

/// Abschnitt „Integrationen“ im Einstellungsfenster.
pub fn ui(app: &mut App, ui: &mut Ui) {
    let status = status(ui.ctx());
    ui.label(
        RichText::new(tr!("Send models straight to ORSA from your CAD program. ORSA changes the other program's settings only with your consent and keeps a backup next to the file."))
            .small()
            .weak(),
    );
    if !status.orsa_installed {
        ui.add_space(4.0);
        let text = tr!("The integration needs ORSA installed at {path} – please install it there first.").replace("{path}", ORSA_APP);
        ui.add(Label::new(RichText::new(text).color(warning(ui))).wrap());
    }
    ui.add_space(6.0);

    // Fusion 360
    ui.strong("Autodesk Fusion 360");
    app_status(ui, &status.fusion, tr!("Fusion is running – quit it before setting up or undoing (it rewrites its settings when it quits)."));
    ui.horizontal(|ui| {
        let can_setup = status.orsa_installed && status.fusion.found && !status.fusion.set_up;
        let setup = ui.add_enabled(can_setup, egui::Button::new(tr!("Set Up")));
        let setup = if status.fusion.set_up {
            setup.on_disabled_hover_text(tr!("Already set up"))
        } else {
            setup.on_disabled_hover_text(tr!("Not possible: ORSA or Fusion is missing"))
        };
        if setup.clicked() {
            open_fusion_setup(app);
        }
        let undo = ui.add_enabled(status.fusion.backup.is_some(), egui::Button::new(tr!("Undo")));
        if undo.on_disabled_hover_text(tr!("No backup yet")).clicked()
            && let Some(backup) = status.fusion.backup.clone()
        {
            open_undo(app, Target::Fusion, backup);
        }
    });
    ui.add_space(8.0);

    // SolidCraft
    ui.strong("SolidCraft");
    app_status(ui, &status.solidcraft, tr!("SolidCraft is running – quit it before undoing (it rewrites its settings when it quits)."));
    ui.add(Label::new(RichText::new(tr!("Choose ORSA once in SolidCraft under Send to Slicer › Custom…; schema not known yet")).small().weak()).wrap());
    ui.horizontal(|ui| {
        ui.add_enabled(false, egui::Button::new(tr!("Set Up")))
            .on_disabled_hover_text(tr!("Choose ORSA once in SolidCraft under Send to Slicer › Custom…; schema not known yet"));
        let undo = ui.add_enabled(status.solidcraft.backup.is_some(), egui::Button::new(tr!("Undo")));
        if undo.on_disabled_hover_text(tr!("No backup yet")).clicked()
            && let Some(backup) = status.solidcraft.backup.clone()
        {
            open_undo(app, Target::SolidCraft, backup);
        }
    });
}

fn warning(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(230, 200, 110) } else { Color32::from_rgb(150, 100, 0) }
}

fn app_status(ui: &mut Ui, status: &AppStatus, running: &str) {
    let color = if status.set_up { Color32::from_rgb(110, 190, 120) } else { ui.visuals().text_color() };
    ui.add(Label::new(RichText::new(&status.line).color(color)).wrap());
    if status.running {
        ui.add(Label::new(RichText::new(running).color(warning(ui))).wrap());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Fusion,
    SolidCraft,
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Self::Fusion => "Fusion 360",
            Self::SolidCraft => "SolidCraft",
        }
    }
}

/// Inhalt eines Integrationsdialogs: Frage oder Ergebnis.
enum Step {
    Ask,
    Done(String),
}

/// Text des Zustimmungsdialogs für Fusion aus dem Probelauf.
fn fusion_consent_text(changes: &[FileChange], previous: Option<&str>) -> String {
    let mut text = tr!("ORSA will be entered in Fusion as the custom print program (3D Print › Print Utility “Custom”).").to_owned();
    for change in changes.iter().filter(|c| c.changed) {
        text += "\n\n";
        text += &tr!("File that changes: {path}").replace("{path}", &change.path.display().to_string());
        text += "\n";
        text += &tr!("Backup beforehand: {path}").replace("{path}", &format!("{}.orsa-backup-…", change.path.display()));
    }
    if let Some(previous) = previous {
        text += "\n\n";
        text += &tr!("Fusion knows only one custom program. Currently entered: “{name}” – replace it with ORSA?").replace("{name}", previous);
    }
    text
}

fn open_fusion_setup(app: &mut App) {
    let Some(dir) = fusion::options_dir() else { return };
    // Probelauf: was würde sich ändern, ist schon ein anderes Programm eingetragen?
    let (changes, previous) = match fusion::install_with(&dir, ORSA_APP, false, true, false) {
        Ok(changes) => (changes, None),
        Err(err) => match err.downcast_ref::<IntegrationError>() {
            Some(IntegrationError::WouldReplace { previous }) => {
                let changes = fusion::install_with(&dir, ORSA_APP, true, true, false).unwrap_or_default();
                (changes, Some(previous.clone()))
            }
            _ => {
                show_result(app, Target::Fusion, format!("{}\n\n{err:#}", tr!("Could not read the Fusion settings.")));
                return;
            }
        },
    };
    let text = fusion_consent_text(&changes, previous.as_deref());
    let replace = previous.is_some();
    let mut step = Step::Ask;
    let title = tr!("Set up {app}").replace("{app}", Target::Fusion.name());
    Popup::new_seeded(title, move |_app, ui| {
        ui.add_space(8.0);
        if let Step::Done(text) = &step {
            return result_body(ui, text);
        }
        ui.add(Label::new(text.as_str()).wrap());
        ui.add_space(8.0);
        let (mut cancel, mut ok) = (false, false);
        let label = match replace {
            true => tr!("Replace with ORSA"),
            false => tr!("Set Up"),
        };
        armed_dialog_buttons(
            ui,
            "orsa_integration_fusion_setup",
            [(tr!("Cancel"), "Fusion einrichten: Abbrechen", &mut || cancel = true), (label, "Fusion einrichten: bestätigt", &mut || ok = true)],
            1,
        );
        if ok {
            step = Step::Done(match fusion::install(&dir, ORSA_APP, replace, false) {
                Ok(changes) => done_text(&changes),
                Err(err) => error_text(&err, Target::Fusion),
            });
            invalidate(ui.ctx());
        }
        cancel
    })
    .open(&mut app.popup);
}

fn open_undo(app: &mut App, target: Target, backup: PathBuf) {
    let text = tr!("Restore the backup {path}? The change made by ORSA is undone.")
        .replace("{path}", &backup.display().to_string());
    let mut step = Step::Ask;
    let title = tr!("Undo {app}").replace("{app}", target.name());
    Popup::new_seeded(title, move |_app, ui| {
        ui.add_space(8.0);
        if let Step::Done(text) = &step {
            return result_body(ui, text);
        }
        ui.add(Label::new(text.as_str()).wrap());
        ui.add_space(8.0);
        let (mut cancel, mut ok) = (false, false);
        armed_dialog_buttons(
            ui,
            ("orsa_integration_undo", target.name()),
            [(tr!("Cancel"), "Integration rückgängig: Abbrechen", &mut || cancel = true), (tr!("Restore"), "Integration rückgängig: bestätigt", &mut || ok = true)],
            1,
        );
        if ok {
            let result = match target {
                Target::Fusion => fusion::options_dir().map(|dir| fusion::undo(&dir, false)),
                Target::SolidCraft => solidcraft::config_path().map(|p| solidcraft::undo(&p, false).map(|c| vec![c])),
            };
            step = Step::Done(match result {
                Some(Ok(_)) => tr!("Restored. The other program uses its previous settings again at its next start.").to_owned(),
                Some(Err(err)) => error_text(&err, target),
                None => tr!("Settings folder not found.").to_owned(),
            });
            invalidate(ui.ctx());
        }
        cancel
    })
    .open(&mut app.popup);
}

fn show_result(app: &mut App, target: Target, text: String) {
    let title = tr!("Set up {app}").replace("{app}", target.name());
    Popup::new_seeded(title, move |_app, ui| {
        ui.add_space(8.0);
        result_body(ui, &text)
    })
    .open(&mut app.popup);
}

fn result_body(ui: &mut Ui, text: &str) -> bool {
    ui.add(Label::new(text).wrap());
    ui.add_space(8.0);
    let mut close = false;
    armed_dialog_buttons(ui, "orsa_integration_result", [(tr!("Close"), "Integration: Schließen", &mut || close = true)], 0);
    close
}

fn done_text(changes: &[FileChange]) -> String {
    let backups: Vec<String> = changes.iter().filter_map(|c| c.backup.as_ref()).map(|b| b.display().to_string()).collect();
    if backups.is_empty() {
        return tr!("Already set up – nothing changed.").into();
    }
    let mut text = tr!("Set up. In Fusion, choose 3D Print › Print Utility “Custom” – ORSA opens with the exported file.").to_owned();
    for backup in backups {
        text += "\n";
        text += &tr!("Backup: {path}").replace("{path}", &backup);
    }
    text
}

fn error_text(err: &anyhow::Error, target: Target) -> String {
    match err.downcast_ref::<IntegrationError>() {
        Some(IntegrationError::AppRunning(_)) => {
            tr!("{app} is running. Please quit it and try again – otherwise it overwrites the change when it quits.").replace("{app}", target.name())
        }
        Some(IntegrationError::NoBackup(_)) => tr!("There is no backup to restore.").into(),
        _ => format!("{}\n\n{err:#}", tr!("That did not work.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_text_names_file_backup_and_previous_app() {
        let change = FileChange { path: "/x/NMachineSpecificOptions.xml".into(), changed: true, backup: None, dry_run: true };
        let text = fusion_consent_text(&[change], Some("ELEGOO SatelLite"));
        assert!(text.contains("/x/NMachineSpecificOptions.xml.orsa-backup-…"), "{text}");
        assert!(text.contains("ELEGOO SatelLite"), "{text}");

        let state = fusion::FusionState {
            custom_app: Some("/Applications/ELEGOO SatelLite.app".into()),
            ..Default::default()
        };
        assert!(fusion_line(&state).contains("ELEGOO SatelLite"));
        let set = fusion::FusionState {
            preparation: Some(fusion::PREPARATION_PRINT_UTILITY.into()),
            utility: Some(fusion::UTILITY_CUSTOM.into()),
            custom_app: Some(ORSA_APP.into()),
        };
        assert_eq!(fusion_line(&set), tr!("Set up: 3D Print sends to ORSA."));

        let err = anyhow::Error::from(IntegrationError::AppRunning("Autodesk Fusion"));
        assert!(error_text(&err, Target::Fusion).contains("Fusion 360"));
    }
}
