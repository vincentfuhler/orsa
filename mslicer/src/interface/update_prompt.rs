//! ORSA: einmalige Nachfrage „Update-Hinweise“ für bestehende Nutzer.
//!
//! Seit Revision 5 der Konfiguration fragt ORSA nur mit Einwilligung bei GitHub nach neuen
//! Versionen. Neue Installationen entscheiden im Begrüßungsdialog (Häkchen); wer ORSA schon vorher
//! benutzt hat (oder die Konfiguration aus mslicer übernommen hat), bekommt stattdessen einmal
//! diese kleine Karte oben in der Szene – nicht blockierend, erst wenn Begrüßung und
//! Druckerfragen (D4) erledigt sind. „Aktivieren“ und „Nein danke“ speichern die Entscheidung
//! (die Karte kommt nie wieder), das Kreuz schließt nur für diese Sitzung.

use egui::{
    Align, Align2, Button, Context, Frame, Id, Label, Layout, Margin, Order, Rect, RichText,
    Stroke, WidgetInfo, WidgetType, pos2,
};
use egui_phosphor::regular::X;

use crate::{
    core::{App, config::ui::UiConfig},
    interface::{
        cards, chat, elements::welcome::UPDATE_CHECK_NOTE, popup::armed_dialog_buttons,
        theme::ACCENT,
    },
};

const WIDTH: f32 = 360.0;

/// Entscheidung in der Karte speichern: Einwilligung erteilt bzw. abgelehnt, Nachfrage erledigt.
pub(crate) fn answer(ui: &mut UiConfig, enable: bool) {
    ui.set_update_consent(enable);
    ui.update_prompt_pending = false;
}

/// Karte jetzt zeigen? Nur bei ausstehender Nachfrage, nicht nach Schließen in dieser Sitzung und
/// nicht, solange der Begrüßungsdialog, eine Druckerfrage oder die Sichtflächen-Wahl ansteht.
fn due(app: &App) -> bool {
    app.config.ui.update_prompt_pending
        && !app.state.update_prompt_closed
        && !app.config.ui.about
        && app.state.face_pick.is_none()
        && !crate::interface::printer_select::busy(app)
}

/// Pro Frame aus [`cards::ui`] (3D- und Schichtansicht): Karte oben mittig im freien Bereich.
pub fn ui(app: &mut App, ctx: &Context, viewport: Rect) {
    if !due(app) {
        return;
    }
    let free = cards::free_area_for(&app.config.ui, viewport);
    let choice = std::cell::Cell::new(None);
    let mut close = false;
    egui::Area::new(Id::new("orsa_update_prompt"))
        .order(Order::Foreground)
        .fixed_pos(pos2(free.center().x, viewport.top() + cards::MARGIN))
        .pivot(Align2::CENTER_TOP)
        .constrain_to(free)
        .show(ctx, |ui| {
            Frame::popup(ui.style())
                .stroke(Stroke::new(1.0_f32, ACCENT))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(WIDTH.min(free.width() - 40.0).max(200.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr!("Update notifications")).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            chat::keyed(ui, "orsa_update_prompt_close", |ui| {
                                let resp = ui
                                    .add(Button::new(X).frame(false))
                                    .on_hover_text(tr!("Ask again at the next start"));
                                let name = tr!("Close update notifications");
                                resp.widget_info(|| {
                                    WidgetInfo::labeled(WidgetType::Button, true, name)
                                });
                                close =
                                    chat::armed_click(ui, &resp, "Update prompt: close").is_some();
                            });
                        });
                    });
                    ui.add_space(2.0);
                    ui.add(
                        Label::new(tr!("ORSA can check for new ORSA versions at startup.")).wrap(),
                    );
                    ui.add_space(2.0);
                    // derselbe Einwilligungstext wie unter dem Häkchen der Begrüßung (U1: normale Größe)
                    ui.add(Label::new(crate::i18n::tr(UPDATE_CHECK_NOTE)).wrap());
                    ui.add_space(6.0);
                    armed_dialog_buttons(
                        ui,
                        "orsa_update_prompt_buttons",
                        [
                            (tr!("No thanks"), "Update prompt: no thanks", &mut || {
                                choice.set(Some(false))
                            }),
                            (tr!("Enable"), "Update prompt: enable", &mut || {
                                choice.set(Some(true))
                            }),
                        ],
                        1,
                    );
                });
        });

    if let Some(enable) = choice.get() {
        tracing::info!(
            "Update notifications {} via prompt",
            if enable { "enabled" } else { "declined" }
        );
        answer(&mut app.config.ui, enable);
        app.save_config();
        if enable {
            // gerade eingewilligt: gleich einmal prüfen statt erst beim nächsten Start
            crate::task::update_check_if_scheduled(app);
        }
    } else if close {
        app.state.update_prompt_closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{Config, ui::UpdateCheckFrequency};

    /// `config.toml` von ORSA 0.2.0 (Revision 4) – dieselbe Datei dient der Abnahme von Hand.
    const FIXTURE_0_2_0: &str = include_str!("../../tests/fixtures/config-0.2.0/config.toml");

    /// Konfiguration einer früheren ORSA-Version (Revision 4) nach dem Laden.
    fn migrated() -> UiConfig {
        let mut config: Config = toml::from_str(FIXTURE_0_2_0).unwrap();
        assert_eq!(config.ui.config_revision, 4);
        assert!(config.upgrade());
        config.ui
    }

    /// Ende zu Ende über die Datei: Laden hebt auf Revision 5, die Nachfrage steht an, keine
    /// Einwilligung; die Antwort wird gespeichert und beim nächsten Laden nicht wieder gefragt.
    #[test]
    fn fixture_file_is_asked_once() {
        let dir = std::env::temp_dir().join(format!("orsa-update-prompt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), FIXTURE_0_2_0).unwrap();
        let mut config = Config::load_or_default(&dir);
        assert_eq!(
            config.ui.config_revision,
            crate::core::config::ui::CONFIG_REVISION
        );
        assert!(config.ui.update_prompt_pending && !config.ui.update_check_active());
        assert!(
            config.printer.confirmation.is_confirmed(),
            "keine Druckerfrage davor"
        );
        // Schließen ohne Wahl ändert die Konfiguration nicht: nächster Start fragt wieder
        assert!(Config::load_or_default(&dir).ui.update_prompt_pending);
        answer(&mut config.ui, true);
        config.save(&dir).unwrap();
        let again = Config::load_or_default(&dir);
        assert!(!again.ui.update_prompt_pending && again.ui.update_check_active());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrated_config_is_asked_new_one_is_not() {
        let ui = migrated();
        assert!(ui.update_prompt_pending);
        assert!(!ui.update_check_active(), "vor der Antwort keine Anfrage");
        let mut fresh = Config::default();
        assert!(!fresh.upgrade());
        assert!(
            !fresh.ui.update_prompt_pending,
            "neue Installation: Häkchen in der Begrüßung"
        );
    }

    /// Solange die Nachfrage offen ist, ist keine Prüfung fällig – auch nicht bei „Bei jedem Start“.
    #[test]
    fn no_check_due_before_answer() {
        let mut ui = migrated();
        ui.update_check = UpdateCheckFrequency::EveryLaunch;
        assert!(ui.update_prompt_pending);
        assert_eq!(ui.effective_update_check(), UpdateCheckFrequency::Never);
    }

    #[test]
    fn enable_gives_consent_and_ends_prompt() {
        let mut ui = migrated();
        answer(&mut ui, true);
        assert!(ui.update_check_consent && ui.update_check_active());
        assert_eq!(
            ui.update_check,
            UpdateCheckFrequency::Daily,
            "gespeicherte Häufigkeit bleibt"
        );
        assert!(!ui.update_prompt_pending);
    }

    #[test]
    fn no_thanks_refuses_and_ends_prompt() {
        let mut ui = migrated();
        answer(&mut ui, false);
        assert!(!ui.update_check_consent && !ui.update_check_active());
        assert!(!ui.update_prompt_pending);
    }

    /// Entscheidung woanders (Begrüßung, Über ORSA, Einstellungen) erledigt die Nachfrage auch.
    #[test]
    fn other_decisions_end_prompt() {
        let mut ui = migrated();
        ui.set_update_check(UpdateCheckFrequency::Never);
        assert!(!ui.update_prompt_pending && !ui.update_check_active());
        let mut ui = migrated();
        ui.set_update_consent(true);
        assert!(!ui.update_prompt_pending && ui.update_check_active());
    }

    /// Die Entscheidung übersteht Speichern und Laden; erneutes Laden fragt nicht wieder.
    #[test]
    fn answer_survives_reload() {
        let mut config: Config = toml::from_str("[ui]\nconfig_revision = 3\n").unwrap();
        config.upgrade();
        answer(&mut config.ui, false);
        let mut loaded: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert!(!loaded.upgrade());
        assert!(!loaded.ui.update_prompt_pending && !loaded.ui.update_check_consent);
    }
}
