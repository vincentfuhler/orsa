use egui::{
    Color32, Context, Frame, Id, Image, ImageSource, Modal, RichText, Widget, include_image,
};

use crate::{
    ORSA_VERSION, VERSION,
    core::{
        App,
        config::{printers::PrinterConfirmation, ui::UiConfig},
    },
    interface::popup::armed_dialog_buttons,
};

#[cfg(orsa_icon)]
const LOGO: ImageSource = include_image!("../../../assets/orsa/orsa-256.png");
#[cfg(not(orsa_icon))]
const LOGO: ImageSource = include_image!("../../../../dist/icon.png");
const BACKGROUND_TINT: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 100);

/// Begrüßung (erster Start); unter Hilfe › Über ORSA steht stattdessen [`ABOUT_DESCRIPTION`].
const DESCRIPTION: &str = "Welcome to ORSA – Open Resin Slicing Assistant: a slicer for MSLA resin printers with a built-in AI assistant.";
const BASED_ON: &str = "ORSA is based on mslicer by Connor Slade (GPL-3.0), a high-performance, open-source slicer for MSLA resin printers.";
const ABOUT_DESCRIPTION: &str = "A slicer for MSLA resin printers with a built-in AI assistant.";
/// Einwilligungstext unter dem Häkchen (Begrüßung, Über ORSA) und in der einmaligen Nachfrage
/// für bestehende Nutzer (`interface::update_prompt`).
pub(crate) const UPDATE_CHECK_NOTE: &str = "Asks GitHub (api.github.com) for the latest ORSA release. GitHub sees your IP address; nothing else is sent. You can change this later under Settings › Updates.";

const GITHUB_LINK: &str = "https://github.com/connorslade/mslicer";
const HOMEPAGE_LINK: &str = "https://mslicer.com";
/// ORSA: „Erste Schritte mit ORSA“ (Begrüßung und „Über ORSA“) – die Ziele stehen nur hier.
pub const ORSA_GETTING_STARTED: &str = "https://github.com/vincentfuhler/orsa/blob/main/docs/getting-started.md";
pub const ORSA_GETTING_STARTED_DE: &str = "https://github.com/vincentfuhler/orsa/blob/main/docs/getting-started.de.md";

/// Anleitung in der Oberflächensprache.
pub fn getting_started_url() -> &'static str {
    match crate::i18n::language() {
        crate::i18n::Language::German => ORSA_GETTING_STARTED_DE,
        _ => ORSA_GETTING_STARTED,
    }
}

/// Hauptknopf der ersten Seite: beim ersten Start (mit Druckerschritt) „Weiter“, sonst (Hilfe ›
/// Über ORSA) „Schließen“.
fn primary_label(printer_step: bool) -> &'static str {
    if printer_step { tr!("Next") } else { tr!("Close") }
}

/// Einleitender Satz: „Willkommen …“ nur in der Begrüßung, unter Hilfe › Über ORSA neutral.
fn description(welcome: bool) -> &'static str {
    if welcome { DESCRIPTION } else { ABOUT_DESCRIPTION }
}

/// Seite des Begrüßungsdialogs (ORSA: 1 Willkommen, 2 Drucker).
fn page_id() -> Id {
    Id::new("orsa_welcome_page")
}

/// Häkchen „nach neuen ORSA-Versionen suchen“ auf Seite 1 der Begrüßung, bis sie verlassen wird.
fn update_choice_id() -> Id {
    Id::new("orsa_welcome_update_choice")
}

/// Seite 1 der Begrüßung verlassen: „Weiter“ (bzw. Return) speichert das Häkchen als Entscheidung
/// über die Update-Prüfung; „Später“/Esc entscheidet nichts (keine Einwilligung, keine Anfrage).
fn leave_intro(ui: &mut UiConfig, update_choice: bool, next: bool) {
    if next {
        ui.set_update_consent(update_choice);
    }
}

pub fn ui(app: &mut App, ctx: &Context) {
    // ORSA (D1): neue Konfiguration ohne Druckerwahl → Begrüßung mit Schritt „Drucker“
    let printer_step = app.config.printer.confirmation.wants_welcome_step();
    if !app.config.ui.about && app.config.printer.confirmation == PrinterConfirmation::Fresh {
        app.config.ui.about = true;
    }
    if !app.config.ui.about {
        return;
    }
    let mut page: u8 = ctx.data(|d| d.get_temp(page_id())).unwrap_or(1);
    if !printer_step {
        page = 1;
    }
    // Seite 2: eigener Dialog fester Größe (Auswahl mit Liste und Skizze)
    if page == 2 {
        use crate::interface::printer_select::{WelcomeOutcome, welcome_page};
        match welcome_page(app, ctx) {
            WelcomeOutcome::Stay => {}
            WelcomeOutcome::Back => page = 1,
            WelcomeOutcome::Close => {
                app.config.ui.about = false;
                page = 1;
            }
        }
        ctx.data_mut(|d| d.insert_temp(page_id(), page));
        return;
    }
    let focus_before = ctx.memory(|m| m.focused());
    let mut update_choice: bool = ctx
        .data(|d| d.get_temp(update_choice_id()))
        .unwrap_or_else(|| app.config.ui.update_check_active());

    let mut close = false;
    let mut later = false;
    let modal = Modal::new(Id::new("about"))
        .backdrop_color(BACKGROUND_TINT)
        .frame(Frame::window(&ctx.style()))
        .show(ctx, |ui| {
            ui.set_width(400.0);

            if printer_step {
                ui.label(RichText::new(tr!("Step {n} of 2").replace("{n}", "1")).weak());
            }
            ui.vertical_centered(|ui| {
                Image::new(LOGO).max_width(80.0).ui(ui);
                ui.heading(format!("ORSA v{ORSA_VERSION}"));
                ui.label(RichText::new("Open Resin Slicing Assistant").weak());
                ui.label(RichText::new(format!("{} v{VERSION}", tr!("based on mslicer"))).small().weak());
            });
            ui.separator();

            ui.label(crate::i18n::tr(description(printer_step)));
            ui.add_space(5.0);
            ui.label(crate::i18n::tr(BASED_ON));
            ui.add_space(5.0);

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;

                ui.label(tr!("Source code of mslicer is available on Github at "));
                ui.hyperlink_to(tr!("@connorslade/mslicer"), GITHUB_LINK)
                    .on_hover_text(crate::i18n::tr(GITHUB_LINK));
                ui.label(tr!(" and documentation is available at "));
                ui.hyperlink_to("mslicer.com", HOMEPAGE_LINK)
                    .on_hover_text(crate::i18n::tr(HOMEPAGE_LINK));
                ui.label(".");
            });

            ui.add_space(5.0);
            // ORSA: Update-Prüfung nur mit Einwilligung – Häkchen anfangs aus, solange nicht
            // eingewilligt. Beim ersten Start gilt es erst mit „Weiter“, unter Hilfe › Über ORSA
            // sofort.
            if printer_step {
                ui.checkbox(&mut update_choice, tr!("Check for new ORSA versions on GitHub at startup"));
            } else {
                let mut active = app.config.ui.update_check_active();
                if ui
                    .checkbox(&mut active, tr!("Check for new ORSA versions on GitHub at startup"))
                    .changed()
                {
                    app.config.ui.set_update_consent(active);
                }
            }
            // U1: Grundlage der Einwilligung – gleiche Größe wie die übrigen Erklärtexte
            ui.add(egui::Label::new(crate::i18n::tr(UPDATE_CHECK_NOTE)).wrap());

            ui.add_space(5.0);
            if !printer_step {
                // gleiche Knöpfe wie die übrigen Dialoge (32 pt, Namen für Bedienungshilfen)
                armed_dialog_buttons(
                    ui,
                    "orsa_about_buttons",
                    [
                        (primary_label(false), "About ORSA: close", &mut || app.config.ui.about = false),
                        (tr!("Getting started with ORSA"), "About ORSA: getting started", &mut || {
                            let _ = open::that_detached(getting_started_url());
                        }),
                    ],
                    0,
                );
                return;
            }
            // ORSA: mit Druckerschritt – Weiter (Return) und Später (Esc)
            // eigener Knopf-Eintrag für die Bedienungshilfe (der Link erschien dort nur als Text)
            ui.hyperlink_to(tr!("Getting started with ORSA"), getting_started_url()).widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr!("Getting started with ORSA"))
            });
            ui.add_space(5.0);
            let mut next = false;
            armed_dialog_buttons(
                ui,
                "orsa_welcome_intro",
                [
                    (tr!("Later"), "Welcome: later", &mut || later = true),
                    (primary_label(true), "Welcome: next", &mut || next = true),
                ],
                1,
            );
            let enter = focus_before.is_none() && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none());
            if next || enter {
                leave_intro(&mut app.config.ui, update_choice, true);
                page = 2;
            }
        });

    if printer_step {
        // Esc wie „Später“ (nicht bei offenem Aufklapper, z. B. Formatwahl)
        let esc = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if later || esc {
            leave_intro(&mut app.config.ui, update_choice, false);
            crate::interface::printer_select::welcome_later(app);
            close = true;
        }
    } else if ctx.input(|i| !i.keys_down.is_empty()) || modal.should_close() {
        close = true;
    }
    if close {
        app.config.ui.about = false;
        app.state.printer_ui.welcome = None;
        page = 1;
    }
    ctx.data_mut(|d| {
        d.insert_temp(page_id(), page);
        // Häkchen nur, solange Seite 1 der Begrüßung offen ist; danach wieder aus der Konfiguration
        if printer_step && page == 1 && !close {
            d.insert_temp(update_choice_id(), update_choice);
        } else {
            d.remove::<bool>(update_choice_id());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Q1: „Weiter“ beim ersten Start, „Schließen“ unter Hilfe › Über ORSA.
    #[test]
    fn primary_label_per_mode() {
        crate::i18n::set_language(crate::i18n::Language::German);
        assert_eq!(primary_label(true), "Weiter");
        assert_eq!(primary_label(false), "Schließen");
    }

    /// „Über ORSA“ ohne Begrüßung; der Einwilligungstext nennt den Abschnitt „Updates“.
    #[test]
    fn about_has_no_welcome_and_note_points_to_updates() {
        assert!(description(true).starts_with("Welcome"));
        assert!(!description(false).contains("Welcome"));
        assert!(UPDATE_CHECK_NOTE.contains("api.github.com") && UPDATE_CHECK_NOTE.ends_with("Settings › Updates."));
        crate::i18n::set_language(crate::i18n::Language::German);
        assert!(!crate::i18n::tr(description(false)).contains("Willkommen"));
        assert!(crate::i18n::tr(UPDATE_CHECK_NOTE).contains("Einstellungen › Updates"));
    }

    /// „Erste Schritte“ führt zu ORSA, nicht mehr zu mslicer.com (ein Ziel, eine Konstante).
    #[test]
    fn getting_started_points_to_orsa() {
        assert!(ORSA_GETTING_STARTED.starts_with("https://"));
        assert!(!ORSA_GETTING_STARTED.contains("mslicer.com"));
        let src = include_str!("welcome.rs");
        assert!(!src.contains(concat!("mslicer.com/docs/", "getting-started")));
        assert_eq!(src.matches(concat!("https://github.com/vincentfuhler/", "orsa")).count(), 2, "Ziele nur in den Konstanten");
        crate::i18n::set_language(crate::i18n::Language::English);
        assert_eq!(getting_started_url(), ORSA_GETTING_STARTED);
        crate::i18n::set_language(crate::i18n::Language::German);
        assert_eq!(getting_started_url(), ORSA_GETTING_STARTED_DE);
        assert_eq!(crate::i18n::tr("Getting started with ORSA"), "Erste Schritte mit ORSA");
    }

    /// Update-Prüfung: Häkchen + „Weiter“ = Einwilligung (gespeichert), „Später“ entscheidet
    /// nichts, Häkchen aus + „Weiter“ nimmt eine frühere Einwilligung zurück.
    #[test]
    fn welcome_checkbox_sets_update_consent() {
        let mut ui = UiConfig::default();
        // neue Installation: Häkchen anfangs aus (keine vorausgefüllte Einwilligung)
        assert!(!ui.update_check_active());

        leave_intro(&mut ui, true, false);
        assert!(!ui.update_check_consent, "Später: keine Entscheidung");

        leave_intro(&mut ui, true, true);
        assert!(ui.update_check_consent && ui.update_check_active());
        let saved: UiConfig = toml::from_str(&toml::to_string(&ui).unwrap()).unwrap();
        assert!(saved.update_check_active(), "Einwilligung wird gespeichert");

        leave_intro(&mut ui, false, true);
        assert!(!ui.update_check_consent && !ui.update_check_active());
    }

    #[test]
    fn update_check_note_translated() {
        crate::i18n::set_language(crate::i18n::Language::German);
        assert_ne!(crate::i18n::tr(UPDATE_CHECK_NOTE), UPDATE_CHECK_NOTE);
        assert!(crate::i18n::tr(UPDATE_CHECK_NOTE).contains("api.github.com"));
    }
}
