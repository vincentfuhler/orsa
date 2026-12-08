//! mslicer-ai: Harzprofil-Auswahl oben im Bereich „Druckeinstellungen“.

use std::sync::Arc;

use asset_data::DEFAULT_PRINTERS;
use egui::{Color32, ComboBox, Id, RichText, TextEdit, Ui};

use crate::{
    core::{
        App,
        resins::{self, Current, Resin},
        selected::SelectedPrinter,
    },
    interface::popup::Popup,
};

const CACHE: &str = "mslicer_ai_resins";
const LAST_CURRENT: &str = "mslicer_ai_current_written";
const AMBER: Color32 = Color32::from_rgb(232, 200, 121);

type Resins = Arc<Vec<(String, Resin)>>;

fn list(ui: &Ui, app: &App) -> Resins {
    if let Some(r) = ui.ctx().data(|d| d.get_temp::<Resins>(Id::new(CACHE))) {
        return r;
    }
    let r: Resins = Arc::new(resins::load_all(&app.config_dir));
    ui.ctx().data_mut(|d| d.insert_temp(Id::new(CACHE), r.clone()));
    r
}

fn reload(ui: &Ui) {
    ui.ctx().data_mut(|d| d.remove::<Resins>(Id::new(CACHE)));
}

/// Harz-Gruppe im Menüband: Auswahl, Status, Aktionen – drei Zeilen.
pub fn ribbon(app: &mut App, ui: &mut Ui) {
    let all = list(ui, app);
    let selected = app.project.resin.clone();
    let current = selected.as_ref().and_then(|s| all.iter().find(|(k, _)| k == s)).map(|(k, r)| (k.clone(), r.clone()));

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ComboBox::from_id_salt("mslicer_ai_resin")
            .width(230.0)
            .height(420.0)
            .selected_text(current.as_ref().map(|(_, r)| r.name.as_str()).unwrap_or(tr!("No profile")))
            .show_ui(ui, |ui| {
                for (stem, resin) in all.iter() {
                    let on = selected.as_deref() == Some(stem.as_str());
                    if ui.selectable_label(on, &resin.name).on_hover_text(&resin.source).clicked() {
                        resin.apply(&mut app.project.slice_config, &mut app.config.sliced);
                        app.project.resin = Some(stem.clone());
                        app.config.ui.resin = Some(stem.clone()); // Vorgabe für neue Projekte
                    }
                }
            });

        let modified = match &current {
            Some((stem, resin)) => {
                let (text, color) = if resin.calibrated {
                    (tr!("calibrated"), ui.visuals().text_color())
                } else {
                    (tr!("not calibrated"), AMBER)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(text).color(color).size(12.0)).on_hover_text(&resin.source);
                    ui.label(RichText::new(format!("· {:.2} g/ml · {} µm", resin.density_g_ml, (resin.layer_height_mm * 1000.0).round())).weak().size(12.0));
                });
                let modified = !resin.matches(&app.project.slice_config, &app.config.sliced);
                ui.horizontal(|ui| {
                    if modified {
                        ui.label(RichText::new(tr!("Differs from the profile")).color(AMBER).size(12.0));
                        if ui.small_button(tr!("Reset")).clicked() {
                            resin.apply(&mut app.project.slice_config, &mut app.config.sliced);
                        }
                        if ui.small_button(tr!("Save to Profile")).clicked() {
                            let updated = Resin::from_current(resin, &app.project.slice_config, &app.config.sliced);
                            if resins::save(&app.config_dir, stem, &updated).is_ok() {
                                reload(ui);
                            }
                        }
                    } else {
                        actions(app, ui, Some(resin.clone()));
                    }
                });
                modified
            }
            None => {
                ui.label(RichText::new(tr!("Choose a resin profile")).color(AMBER).size(12.0));
                ui.horizontal(|ui| actions(app, ui, None));
                true
            }
        };
        write_current(app, ui, modified);
    });
}

fn actions(app: &mut App, ui: &mut Ui, base: Option<Resin>) {
    if ui.small_button(tr!("New Profile…")).clicked() {
        let base = base.unwrap_or_else(|| toml::from_str(resins::PLACEHOLDER).unwrap());
        let mut name = String::new();
        Popup::new(tr!("New Resin Profile"), move |app, ui| {
            ui.label(tr!("Name of the resin (e.g. brand, colour, version):"));
            ui.add(TextEdit::singleline(&mut name).desired_width(260.0));
            let mut close = false;
            ui.horizontal(|ui| {
                if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tr!("Save"))).clicked() {
                    let mut r = Resin::from_current(&base, &app.project.slice_config, &app.config.sliced);
                    r.name = name.trim().to_owned();
                    r.source = tr!("Own values, saved from mslicer").to_owned();
                    r.calibrated = false;
                    let stem = resins::slug(&r.name);
                    if resins::save(&app.config_dir, &stem, &r).is_ok() {
                        app.project.resin = Some(stem.clone());
                        app.config.ui.resin = Some(stem);
                        ui.ctx().data_mut(|d| d.remove::<Resins>(Id::new(CACHE)));
                    }
                    close = true;
                }
                close |= ui.button(tr!("Cancel")).clicked();
            });
            close
        })
        .open(&mut app.popup);
    }
    if ui.small_button(tr!("Folder")).on_hover_text(tr!("Open Folder")).clicked() {
        let _ = open::that(resins::resin_dir(&app.config_dir));
    }
    if ui.small_button(tr!("Reload")).clicked() {
        reload(ui);
    }
}

/// Meldet Drucker + Harz an den mslicer-ai MCP-Server (nur bei Änderung).
fn write_current(app: &App, ui: &Ui, modified: bool) {
    let printer_name = match app.state.selected_printer {
        SelectedPrinter::Project => tr!("Custom").to_owned(),
        SelectedPrinter::Custom(i) => app.config.printers[i].name.to_string(),
        SelectedPrinter::Preset(brand, model) => {
            let brand = DEFAULT_PRINTERS[brand];
            format!("{} {}", brand.0, brand.1[model].name)
        }
    };
    let cfg = &app.project.slice_config;
    let current = Current {
        printer_name,
        resolution_px: [cfg.platform_resolution.x, cfg.platform_resolution.y],
        build_volume_mm: [cfg.platform_size.x.raw(), cfg.platform_size.y.raw(), cfg.platform_size.z.raw()],
        resin: app.project.resin.clone(),
        modified,
    };
    let last = ui.ctx().data(|d| d.get_temp::<Arc<Current>>(Id::new(LAST_CURRENT)));
    if last.as_deref() != Some(&current) {
        if resins::write_current(&app.config_dir, &current).is_ok() {
            ui.ctx().data_mut(|d| d.insert_temp(Id::new(LAST_CURRENT), Arc::new(current)));
        }
    }
}
