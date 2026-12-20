//! mslicer-ai: Harzprofil-Auswahl oben im Bereich „Druckeinstellungen“.

use std::sync::Arc;

use egui::{Color32, Id, RichText, TextEdit, Ui};

use crate::{
    core::{
        App, official_resins,
        resins::{self, Current, Resin},
    },
    interface::popup::Popup,
};

const CACHE: &str = "mslicer_ai_resins";
const LAST_CURRENT: &str = "mslicer_ai_current_written";
/// Rand des „…“-Knopfs bei Abweichung (Text: `theme::warn_text`, je nach Modus)
const AMBER: Color32 = Color32::from_rgb(232, 200, 121);

type Resins = Arc<Vec<(String, Resin)>>;
/// ORSA: Liste samt Schlüssel (Drucker, Sprache, gewähltes eingebautes Profil) – ändert sich einer,
/// wird neu aufgebaut.
type Cached = Arc<(String, Resins)>;

fn list(ui: &Ui, app: &App) -> Resins {
    list_in(ui.ctx(), app)
}

/// Eigene Profile und – für einen Elegoo-Drucker – die eingebauten aus der Elegoo-Tabelle.
fn list_in(ctx: &egui::Context, app: &App) -> Resins {
    let printer = resins::official_printer(app.state.selected_printer);
    let selected = app.project.resin.as_deref().filter(|id| official_resins::is_official(id));
    let key = format!("{printer:?}|{}|{selected:?}", app.config.ui.language.code());
    if let Some(c) = ctx.data(|d| d.get_temp::<Cached>(Id::new(CACHE)))
        && c.0 == key
    {
        return c.1.clone();
    }
    let r: Resins = Arc::new(resins::load_with_official(&app.config_dir, printer, selected));
    ctx.data_mut(|d| d.insert_temp(Id::new(CACHE), Arc::new((key, r.clone()))));
    r
}

fn reload(ui: &Ui) {
    invalidate(ui.ctx());
}

/// Profilliste neu einlesen lassen (z. B. nachdem der Assistent ein Harz gewählt hat).
pub(crate) fn invalidate(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Cached>(Id::new(CACHE)));
}

/// Gewähltes Harzprofil (Dateiname ohne Endung, Profil) – für die Ergebnis-Karte.
pub(crate) fn current(ui: &Ui, app: &App) -> Option<(String, Resin)> {
    let all = list(ui, app);
    let selected = app.project.resin.as_ref()?;
    let (stem, mut resin) = all.iter().find(|(k, _)| k == selected).cloned()?;
    resin.name = shown_name(&stem, &resin).to_owned();
    Some((stem, resin))
}

/// ORSA: Name in der Oberfläche ([`resins::display_name`]).
fn shown_name<'a>(stem: &str, resin: &'a Resin) -> &'a str {
    resins::display_name(stem, resin)
}

/// Harz-Gruppe im Menüband, zwei Zeilen: Auswahl + „…“-Menü, darunter Status, Dichte und Preis.
pub fn ribbon(app: &mut App, ui: &mut Ui) {
    let all = list(ui, app);
    let selected = app.project.resin.clone();
    let current = selected.as_ref().and_then(|s| all.iter().find(|(k, _)| k == s)).map(|(k, r)| (k.clone(), r.clone()));
    let modified = current
        .as_ref()
        .is_none_or(|(_, resin)| !resin.matches(&app.project.slice_config, &app.config.sliced));

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            picker(app, ui, &all, selected.as_deref(), current.as_ref().map(|(k, r)| shown_name(k, r)));
            menu(app, ui, current.as_ref(), modified);
        });

        ui.horizontal(|ui| {
            let warn = crate::interface::theme::warn_text_for(ui.visuals());
            match &current {
                Some((_, resin)) => {
                    let calibrated = if resin.calibrated { tr!("calibrated") } else { tr!("not calibrated") };
                    let (text, color) = if modified {
                        (tr!("Differs from the profile"), warn)
                    } else if resin.calibrated {
                        (calibrated, ui.visuals().text_color())
                    } else {
                        (calibrated, warn)
                    };
                    let official = current.as_ref().and_then(|(id, _)| official_resins::ranges(id));
                    let (text, color) = match official {
                        // eingebaut: Herkunft statt „nicht kalibriert“, solange nichts abweicht
                        Some(_) if !modified => (tr!("Elegoo table"), ui.visuals().text_color()),
                        _ => (text, color),
                    };
                    ui.label(RichText::new(text).color(color).size(12.0))
                        .on_hover_text(format!("{calibrated} · {}", resin.source));
                }
                None => {
                    ui.label(RichText::new(tr!("Choose a resin profile")).color(warn).size(12.0));
                }
            }
            density_price(app, ui);
        });
    });
}

/// „…“-Menü neben der Profilwahl: Abweichung übernehmen/verwerfen und Profile verwalten.
fn menu(app: &mut App, ui: &mut Ui, current: Option<&(String, Resin)>, modified: bool) {
    // mslicer-ai: weicht das Harz vom Profil ab, bekommt der Knopf einen gelben Rand
    let differs = modified && current.is_some();
    let mut button = egui::Button::new(RichText::new(egui_phosphor::regular::DOTS_THREE).size(13.0)).min_size(egui::vec2(24.0, 24.0));
    if differs {
        button = button.stroke(egui::Stroke::new(1.5_f32, AMBER));
    }
    let resp = ui.add(button).on_hover_text(tr!("Manage resin profiles"));
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_width(190.0);
        let official = current.filter(|(id, _)| official_resins::is_official(id));
        if let Some((id, resin)) = official {
            official_info(ui, id, resin);
            ui.separator();
        }
        if ui.add_enabled(differs, egui::Button::new(tr!("Reset to Profile"))).clicked()
            && let Some((_, resin)) = current
        {
            resin.apply(&mut app.project.slice_config, &mut app.config.sliced);
        }
        if let Some((id, resin)) = official {
            // eingebaut: nie an Ort und Stelle ändern – Änderungen landen in einer eigenen Kopie
            if ui.button(tr!("Save as Own Profile…")).on_hover_text(tr!("Built-in profiles are read-only. Saves the current values as your own profile.")).clicked() {
                let name = official_resins::plain_name(id).unwrap_or_else(|| resin.name.clone());
                let source = format!("{} {}", tr!("Own copy, based on:"), resin.source);
                new_profile_with(app, Some(resin.clone()), name, Some(source));
            }
        } else if ui.add_enabled(differs, egui::Button::new(tr!("Save to Profile"))).clicked()
            && let Some((stem, resin)) = current
        {
            let updated = Resin::from_current(resin, &app.project.slice_config, &app.config.sliced);
            if resins::save(&app.config_dir, stem, &updated).is_ok() {
                reload(ui);
            }
        }
        ui.separator();
        if ui.button(tr!("New Profile…")).clicked() {
            new_profile(app, current.map(|(_, r)| r.clone()));
        }
        if ui.button(tr!("Open Folder")).clicked() {
            let _ = open::that(resins::resin_dir(&app.config_dir));
        }
        if ui.button(tr!("Reload")).clicked() {
            reload(ui);
        }
    });
}

/// Auswahlknopf mit aufklappender Liste und Suchfeld (alle Suchwörter müssen vorkommen).
fn picker(app: &mut App, ui: &mut Ui, all: &Resins, selected: Option<&str>, label: Option<&str>) {
    let text = format!("{}  {}", label.unwrap_or(tr!("No profile")), egui_phosphor::regular::CARET_DOWN);
    let resp = ui.add(egui::Button::new(RichText::new(text).size(13.0)).min_size(egui::vec2(200.0, 24.0)));
    let search_id = Id::new("mslicer_ai_resin_search");
    egui::Popup::menu(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            // ORSA: breiter für Name und Belichtung der Elegoo-Tabelle in einer Zeile
            ui.set_width(380.0);
            let mut query: String = ui.ctx().data(|d| d.get_temp(search_id)).unwrap_or_default();
            let field = ui.add(
                TextEdit::singleline(&mut query)
                    .hint_text(tr!("Search resin …"))
                    .desired_width(f32::INFINITY),
            );
            if resp.clicked() {
                field.request_focus();
            }
            ui.ctx().data_mut(|d| d.insert_temp(search_id, query.clone()));
            let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
            ui.separator();
            let mut shown = 0;
            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                ui.spacing_mut().button_padding.y = 4.0;
                let mut official_header: Option<&str> = None;
                for (stem, resin) in all.iter() {
                    let hay = format!("{} {} {}", resin.name, shown_name(stem, resin), resin.source).to_lowercase();
                    if !words.iter().all(|w| hay.contains(w)) {
                        continue;
                    }
                    shown += 1;
                    let ranges = official_resins::ranges(stem);
                    let printer = official_resins::printer_of(stem);
                    if ranges.is_some() && official_header.is_none() {
                        // ORSA: eingebaute Profile der Elegoo-Tabelle als eigene Gruppe
                        official_header = printer;
                        if shown > 1 {
                            ui.separator();
                        }
                        official_group_header(ui, stem);
                    }
                    let on = selected == Some(stem.as_str());
                    let r = match ranges {
                        // ORSA: in der Gruppe ohne Zusatz „(Elegoo-Tabelle)“, Belichtung rechtsbündig
                        // und schwach in derselben Zeile; ein langer Name wird gekürzt
                        Some(r) => {
                            let mut name = official_resins::plain_name(stem).unwrap_or_else(|| resin.name.clone());
                            // gewähltes Profil eines anderen Druckers: Drucker dazuschreiben
                            if printer != official_header && let Some(p) = printer {
                                name.push_str(&format!(" · Elegoo {p}"));
                            }
                            let value = RichText::new(range_label(resin.exposure_s, r.exposure_s)).weak();
                            let button = egui::Button::selectable(on, RichText::new(&name)).right_text(value).truncate();
                            ui.add(button).on_hover_text(format!("{name}\n{}", resin.source))
                        }
                        None => ui.selectable_label(on, RichText::new(shown_name(stem, resin))).on_hover_text(&resin.source),
                    };
                    if r.clicked() {
                        resin.apply(&mut app.project.slice_config, &mut app.config.sliced);
                        app.project.resin = Some(stem.clone());
                        app.config.ui.resin = Some(stem.clone()); // Vorgabe für neue Projekte
                        ui.ctx().data_mut(|d| d.remove::<String>(search_id));
                        ui.close();
                    }
                }
                if shown == 0 {
                    ui.label(RichText::new(tr!("No resin matches the search.")).weak());
                }
                });
            });
        });
}

/// Dichte und Preis des Harzes (für Masse und Kosten im Slice-Ergebnis).
fn density_price(app: &mut App, ui: &mut Ui) {
    use crate::core::config::sliced::Currency;
    let sliced = &mut app.config.sliced;
    ui.add(crate::interface::components::drag_value(&mut sliced.resin_density).range(0.0..=5.0).speed(0.01).fixed_decimals(2).suffix(" g/ml"))
        .on_hover_text(tr!("Density"));
    ui.add(crate::interface::components::drag_value(&mut sliced.resin_cost).range(0.0..=f32::MAX).speed(0.1).fixed_decimals(2).suffix("/l"))
        .on_hover_text(tr!("Price per litre"));
    egui::ComboBox::from_id_salt("mslicer_ai_currency")
        .width(16.0)
        .selected_text(sliced.currency.symbol().to_string())
        .show_ui(ui, |ui| {
            for currency in Currency::ALL {
                ui.selectable_value(&mut sliced.currency, currency, currency.name());
            }
        });
}

/// ORSA: Kopfzeile der eingebauten Profile in der Auswahl („Elegoo-Tabelle · Saturn 4 Ultra 16K“)
/// mit Link zur Quelle.
fn official_group_header(ui: &mut Ui, id: &str) {
    ui.horizontal(|ui| {
        let printer = official_resins::printer_of(id).unwrap_or_default();
        ui.label(RichText::new(format!("{} · Elegoo {printer}", tr!("Elegoo table"))).strong().size(12.0))
            .on_hover_text(official_resins::attribution());
        ui.hyperlink_to(RichText::new(tr!("Source")).size(12.0), official_resins::source_url())
            .on_hover_text(official_resins::source_url());
    });
    ui.label(RichText::new(tr!("Read-only, values are the middle of Elegoo's range. Not calibrated.")).weak().size(11.0));
}

/// „2,55 s (2,3–2,8 s)“
fn range_label(value: f32, range: [f32; 2]) -> String {
    format!("{} s ({})", official_resins::num(value), official_resins::range_text(range))
}

/// ORSA: Angaben zum gewählten eingebauten Profil im „…“-Menü (Werte mit Spannen, Quelle als Link).
fn official_info(ui: &mut Ui, id: &str, resin: &Resin) {
    let Some(ranges) = official_resins::ranges(id) else { return };
    ui.label(RichText::new(tr!("Elegoo table (read-only)")).strong().size(12.0));
    ui.label(RichText::new(format!("{} {}", tr!("Exposure"), range_label(resin.exposure_s, ranges.exposure_s))).size(12.0));
    ui.label(
        RichText::new(format!("{} {}", tr!("Bottom exposure"), range_label(resin.bottom_exposure_s, ranges.bottom_exposure_s))).size(12.0),
    );
    ui.label(RichText::new(official_resins::attribution()).weak().size(11.0));
    ui.hyperlink_to(RichText::new(tr!("Open source at elegoo.com")).size(12.0), official_resins::source_url())
        .on_hover_text(official_resins::source_url());
}

/// ORSA: Spanne der Elegoo-Tabelle zur Belichtung im Menüband („2,3–2,8 s“), wenn ein eingebautes
/// Profil gewählt ist.
pub(crate) fn official_range(app: &App, bottom: bool) -> Option<String> {
    let ranges = official_resins::ranges(app.project.resin.as_deref()?)?;
    Some(official_resins::range_text(if bottom { ranges.bottom_exposure_s } else { ranges.exposure_s }))
}

fn new_profile(app: &mut App, base: Option<Resin>) {
    new_profile_with(app, base, String::new(), None);
}

/// Dialog „Neues Harzprofil“: `name` vorbelegt, `source` (sonst „Eigene Werte …“) für Kopien.
fn new_profile_with(app: &mut App, base: Option<Resin>, name: String, source: Option<String>) {
    let base = base.unwrap_or_else(|| toml::from_str(resins::PLACEHOLDER).unwrap());
    let mut name = name;
    Popup::new(tr!("New Resin Profile"), move |app, ui| {
        ui.label(tr!("Name of the resin (e.g. brand, colour, version):"));
        ui.add(TextEdit::singleline(&mut name).desired_width(260.0));
        let mut close = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tr!("Save"))).clicked() {
                let mut r = Resin::from_current(&base, &app.project.slice_config, &app.config.sliced);
                r.name = name.trim().to_owned();
                r.source = source.clone().unwrap_or_else(|| tr!("Own values, saved from ORSA").to_owned());
                r.calibrated = false;
                let stem = resins::slug(&r.name);
                if resins::save(&app.config_dir, &stem, &r).is_ok() {
                    app.project.resin = Some(stem.clone());
                    app.config.ui.resin = Some(stem);
                    invalidate(ui.ctx());
                }
                close = true;
            }
            close |= ui.button(tr!("Cancel")).clicked();
        });
        close
    })
    .open(&mut app.popup);
}

/// Meldet Drucker, Harz und Oberflächensprache an den mslicer-ai MCP-Server (nur bei Änderung).
/// Läuft jeden Frame (nicht nur, solange die Harz-Gruppe im Menüband zu sehen ist): ein
/// Sprachwechsel in den Einstellungen geht so sofort nach `current.toml`.
pub fn publish_current(app: &App, ctx: &egui::Context) {
    let all = list_in(ctx, app);
    let modified = app
        .project
        .resin
        .as_ref()
        .and_then(|s| all.iter().find(|(k, _)| k == s))
        .is_none_or(|(_, resin)| !resin.matches(&app.project.slice_config, &app.config.sliced));
    let printer_name = crate::interface::panels::slice_config::printer_name(app);
    let cfg = &app.project.slice_config;
    let goo = crate::core::config::printers::goo_target(app.state.selected_printer);
    let current = Current {
        printer_name,
        resolution_px: [cfg.platform_resolution.x, cfg.platform_resolution.y],
        build_volume_mm: [cfg.platform_size.x.raw(), cfg.platform_size.y.raw(), cfg.platform_size.z.raw()],
        resin: app.project.resin.clone(),
        modified,
        printer_confirmed: app.config.printer.confirmation.is_confirmed(),
        output_format: Some(crate::core::config::printers::format_key(crate::interface::printer_select::output_format(app)).to_owned()),
        ui_language: Some(app.config.ui.language.code().to_owned()),
        goo_per_layer_settings: Some(goo.per_layer_settings),
        goo_printer_name: goo.printer_name,
    };
    let last = ctx.data(|d| d.get_temp::<Arc<Current>>(Id::new(LAST_CURRENT)));
    if last.as_deref() != Some(&current) {
        // ORSA: eingebautes Profil gewählt – Kopie für den MCP-Server (liest `resins/<kennung>.toml`)
        if let Some(id) = current.resin.as_deref().filter(|id| official_resins::is_official(id))
            && let Err(err) = resins::mirror_official(&app.config_dir, id)
        {
            tracing::warn!("Mirror built-in resin profile {id}: {err:#}");
        }
        if resins::write_current(&app.config_dir, &current).is_ok() {
            ctx.data_mut(|d| d.insert_temp(Id::new(LAST_CURRENT), Arc::new(current)));
        }
    }
}
