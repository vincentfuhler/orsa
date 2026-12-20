//! ORSA: Dialog „Tankreinigung …“ (Konzept Tankreinigung T1, T2, T4).
//!
//! Zwei Reiter: „1 Griff drucken“ (Breite, Anzahl, Harzbedarf, Griff als Werkzeugteil auf die
//! Platte – EIN Verlaufsschritt) und „2 Tank reinigen“ (sechs Schritte mit Skizze und Haken zum
//! Mitlesen am Drucker). Zwischen Druck und Reinigung liegen Stunden: Ist ein Griff auf der
//! Platte oder wurde einer eingefügt und die Reinigung noch nicht abgehakt
//! ([`crate::core::config::ui::UiConfig::tank_grip_pending`]), öffnet der Dialog Reiter 2.
//!
//! Wege hinein: Menüband Werkzeuge › Wartung, Hilfe › „Tank reinigen mit Griff“, Chat-Vorschlag
//! „Tank reinigen“ und der Live-Befehl `tank_cleaning`. Der Dialog ist ein Werkzeugfenster rechts
//! am Fensterrand, die Platte rückt links daneben ([`Popup::at_right`], wie der Dialog
//! „Kalibrier-Testkörper“; nicht modal: slicen und drucken geht, während er offen ist).

use egui::{
    Color32, Frame, Label, Margin, Painter, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};

use crate::{
    core::{
        App,
        history::History,
        project::Project,
        state::UiState,
        tank_cleaning::{self as grip, DEPTH, HEIGHT},
    },
    interface::popup::{self, Popup},
    task::Task,
};

/// Reiter des Dialogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Print,
    Clean,
}

/// Anzahl der Schritte in Reiter 2.
pub const STEPS: usize = 6;

/// T4: Menüpfad der Tankreinigung am Drucker.
///
/// OFFEN: Den genauen Pfad für den Saturn 4 Ultra 16K hat Vincent noch nicht bestätigt – bis
/// dahin bewusst neutral. Sobald bekannt, hier eintragen (englisch, deutsche Übersetzung in
/// `i18n/de.toml`), gern je Drucker. Keine Belichtungszeiten nennen (Konzept T4/T5).
pub fn printer_menu_path() -> &'static str {
    tr!("Tank cleaning / clean tank in the printer's tools menu")
}

/// T4: die sechs Schritte von Reiter 2 (Oberflächensprache) – auch für Claude (`tank_cleaning`).
pub fn steps() -> [String; STEPS] {
    [
        tr!("Put on gloves. Wash the grip in IPA and let it dry.").to_owned(),
        tr!("Remove the build plate.").to_owned(),
        tr!("Lay the grip flat in the tank at the front edge: the tab points up and sticks out of the resin. The foot must lie over the screen.").to_owned(),
        tr!("Start the tank cleaning on the printer ({path}).").replace("{path}", printer_menu_path()),
        tr!("When it has finished, slowly peel the sheet off by the grip, from front to back.").to_owned(),
        tr!("Take leftovers out of the tank with the plastic spatula and check the film for cracks.").to_owned(),
    ]
}

/// T4: hervorgehobene Warnung bei Schritt 5.
pub fn metal_warning() -> &'static str {
    tr!("No metal tools on the film. Only fingers or a plastic spatula.")
}

/// T4: statt längerer Belichtung als Standard nur dieser Hinweis (Konzept: Abweichung vom Entwurf).
pub fn tear_hint() -> &'static str {
    tr!(
        "If the sheet tears while peeling, increase the cleaning time slightly next time, if the printer allows it."
    )
}

/// Zustand des Dialogs.
#[derive(Clone, Debug)]
pub struct Dialog {
    pub tab: Tab,
    pub width: f32,
    pub count: u8,
    /// Breite vom Nutzer geändert (sonst folgt sie dem Drucker)
    width_touched: bool,
    /// Zahl der zuletzt eingefügten Griffe (danach: „Jetzt normal slicen …“)
    inserted: Option<usize>,
    error: Option<String>,
    pub checks: [bool; STEPS],
    /// Harzbedarf je Griff zur Breite (µm) – nicht jeden Frame neu rechnen
    resin: Option<(i64, f32)>,
}

impl Dialog {
    /// Neuer Dialog für `project`; Reiter 2, wenn ein Griff auf der Platte ist oder einer noch
    /// auf die Reinigung wartet (`pending`), sonst Reiter 1 – außer `tab` ist vorgegeben.
    pub fn new(project: &Project, pending: bool, tab: Option<Tab>) -> Self {
        let tab = tab.unwrap_or(if pending || grip::grip_in(project) {
            Tab::Clean
        } else {
            Tab::Print
        });
        Self {
            tab,
            width: grip::default_width(screen_width(project)),
            count: 1,
            width_touched: false,
            inserted: None,
            error: None,
            checks: [false; STEPS],
            resin: None,
        }
    }

    fn resin_per_grip(&mut self) -> f32 {
        let key = crate::core::cell_mesh::um(self.width);
        match self.resin {
            Some((k, ml)) if k == key => ml,
            _ => {
                let ml = grip::resin_ml(self.width);
                self.resin = Some((key, ml));
                ml
            }
        }
    }
}

/// Bildschirmbreite des gewählten Druckers (`None`: noch kein Drucker gewählt).
fn screen_width(project: &Project) -> Option<f32> {
    let known = !crate::core::config::printers::is_default_platform(&project.slice_config);
    known.then(|| project.slice_config.platform_size.x.raw())
}

/// Dialog öffnen (Menüband, Hilfe-Menü, Chat-Vorschlag, Live-Befehl); `tab`: Reiter vorgeben.
/// Ist er schon offen, bleibt er wie er ist.
pub fn open(app: &mut App, tab: Option<Tab>) {
    let mut dialog = Dialog::new(&app.project, app.config.ui.tank_grip_pending, tab);
    tracing::info!("Open tank cleaning dialog ({:?})", dialog.tab);
    Popup::new_seeded(tr!("Tank Cleaning"), move |app, ui| {
        let mut tasks = Vec::new();
        let mut pending = app.config.ui.tank_grip_pending;
        let close = dialog.show(
            ui,
            (app.project, app.history, app.state),
            &mut pending,
            &mut tasks,
        );
        if pending != app.config.ui.tank_grip_pending {
            app.config.ui.tank_grip_pending = pending;
            if let Err(err) = app.config.save(app.config_dir) {
                tracing::warn!("Failed to save config: {err}");
            }
        }
        app.tasks.extend_boxed(tasks);
        close
    })
    .close_button(true)
    .at_right()
    .open(&mut app.popup);
}

fn number(v: f32, decimals: usize) -> String {
    crate::i18n::format_number(v as f64, 0..=decimals)
}

impl Dialog {
    /// Inhalt zeichnen; `true` = schließen. `pending`: Griff wartet auf die Reinigung (wird beim
    /// Einfügen gesetzt, wenn alle Schritte abgehakt sind gelöscht). Eingefügte Griffe hängen
    /// ihre Analyse-Aufgaben an `tasks` an.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        (project, history, state): (&mut Project, &mut History, &mut UiState),
        pending: &mut bool,
        tasks: &mut Vec<Box<dyn Task>>,
    ) -> bool {
        ui.set_width(460.0);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (tab, label) in [
                (Tab::Print, tr!("1 Print grip")),
                (Tab::Clean, tr!("2 Clean tank")),
            ] {
                let text = RichText::new(label).size(14.0);
                if ui
                    .add(
                        egui::Button::new(text)
                            .selected(self.tab == tab)
                            .min_size(vec2(150.0, 28.0)),
                    )
                    .clicked()
                {
                    self.tab = tab;
                }
            }
        });
        ui.add_space(8.0);
        match self.tab {
            Tab::Print => self.print_tab(ui, (project, history, state), pending, tasks),
            Tab::Clean => self.clean_tab(ui, pending),
        }
    }

    fn print_tab(
        &mut self,
        ui: &mut Ui,
        (project, history, state): (&mut Project, &mut History, &mut UiState),
        pending: &mut bool,
        tasks: &mut Vec<Box<dyn Task>>,
    ) -> bool {
        let weak = ui.visuals().weak_text_color();
        let warn = crate::interface::theme::warn_text_for(ui.visuals());
        let screen = screen_width(project);
        let plate_x = project.slice_config.platform_size.x.raw();
        if !self.width_touched {
            self.width = grip::default_width(screen);
        }
        let (lo, hi) = grip::width_range(plate_x);
        let valid = grip::width_ok(self.width, plate_x);

        ui.horizontal_top(|ui| {
            ui.allocate_ui(vec2(300.0, 0.0), |ui| {
                ui.add(Label::new(tr!("The printer's tank cleaning leaves a thin cured sheet on the film. Print this grip first and lay it in the tank before cleaning: the sheet cures into its lattice and you peel it off by the tab.")).wrap());
            });
            grip_sketch(ui, vec2(140.0, 84.0));
        });
        ui.add_space(10.0);

        egui::Grid::new("orsa_tank_grip_fields")
            .num_columns(2)
            .spacing(vec2(10.0, 6.0))
            .show(ui, |ui| {
                ui.label(tr!("Width"));
                ui.horizontal(|ui| {
                    let mut width = self.width;
                    let resp = ui.scope(|ui| {
                        if !valid {
                            ui.visuals_mut().override_text_color = Some(warn);
                        }
                        ui.add(
                            crate::interface::components::drag_value(&mut width)
                                .range(1.0..=1000.0)
                                .speed(1.0)
                                .suffix(" mm")
                                .update_while_editing(false),
                        )
                    });
                    let resp = resp.inner;
                    resp.widget_info(|| {
                        let mut info = egui::WidgetInfo::drag_value(true, width as f64);
                        info.label = Some(tr!("Width").to_owned());
                        info
                    });
                    if width != self.width {
                        self.width = width;
                        self.width_touched = true;
                        self.error = None;
                    }
                    let range = format!("{}–{} mm", number(lo, 0), number(hi, 0));
                    ui.label(RichText::new(range).color(if valid { weak } else { warn }));
                });
                ui.end_row();
                ui.label(tr!("Count"));
                ui.horizontal(|ui| {
                    for n in 1..=grip::MAX_COUNT {
                        ui.selectable_value(&mut self.count, n, n.to_string());
                    }
                });
                ui.end_row();
            });

        ui.add_space(6.0);
        let ml = self.resin_per_grip() * self.count as f32;
        let facts = tr!("Foot {w} × {d} mm, tab {h} mm high, resin approx. {ml} ml")
            .replace("{w}", &number(self.width, 1))
            .replace("{d}", &number(DEPTH, 0))
            .replace("{h}", &number(HEIGHT, 0))
            .replace("{ml}", &number(ml, 1));
        ui.label(RichText::new(facts).strong());
        if screen.is_none() {
            ui.add(
                Label::new(
                    RichText::new(tr!("Choose a printer for a matching width.")).color(weak),
                )
                .wrap(),
            );
        }
        if !valid {
            let text = tr!("The width must be between {min} and {max} mm for this printer.")
                .replace("{min}", &number(lo, 0))
                .replace("{max}", &number(hi, 0));
            ui.add(Label::new(RichText::new(text).color(warn)).wrap());
        }
        if let Some(err) = &self.error {
            ui.add(Label::new(RichText::new(err.as_str()).color(warn)).wrap());
        }
        if self.inserted.is_some() {
            ui.add_space(6.0);
            let text = RichText::new(tr!("Now slice and print as usual, then tab 2."))
                .strong()
                .color(crate::interface::theme::ACCENT);
            ui.add(Label::new(text).wrap());
        }

        ui.add_space(10.0);
        let (mut done, mut insert) = (false, false);
        popup::armed_dialog_buttons_enabled(
            ui,
            "orsa_tank_grip",
            [
                (tr!("Done"), "Tank cleaning: done", &mut || done = true),
                (
                    tr!("Add Grip to Plate"),
                    "Tank cleaning: add grip",
                    &mut || insert = true,
                ),
            ],
            1,
            [true, valid],
        );
        if insert {
            match grip::insert((project, history, state), self.width, self.count) {
                Ok(out) => {
                    tracing::info!(
                        "Tank cleaning grip added: {} × {} mm",
                        out.ids.len(),
                        self.width
                    );
                    self.inserted = Some(out.ids.len());
                    self.error = None;
                    *pending = true;
                    tasks.extend(out.tasks);
                }
                Err(err) => self.error = Some(err),
            }
        }
        done
    }

    fn clean_tab(&mut self, ui: &mut Ui, pending: &mut bool) -> bool {
        let weak = ui.visuals().weak_text_color();
        let warn = crate::interface::theme::warn_text_for(ui.visuals());
        let steps = steps();
        egui::ScrollArea::vertical()
            .max_height(520.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, text) in steps.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        step_sketch(ui, i, vec2(64.0, 48.0));
                        ui.vertical(|ui| {
                            let label = RichText::new(format!("{}. {text}", i + 1)).size(15.0);
                            ui.checkbox(&mut self.checks[i], label);
                            if i == 4 {
                                Frame::new()
                                    .stroke(Stroke::new(1.5_f32, warn))
                                    .corner_radius(4)
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .show(ui, |ui| {
                                        let text = format!(
                                            "{}  {}",
                                            egui_phosphor::regular::WARNING,
                                            metal_warning()
                                        );
                                        ui.add(
                                            Label::new(
                                                RichText::new(text).size(15.0).strong().color(warn),
                                            )
                                            .wrap(),
                                        );
                                    });
                            }
                        });
                    });
                    ui.add_space(8.0);
                }
                ui.add(Label::new(RichText::new(tear_hint()).color(weak)).wrap());
            });
        if self.checks.iter().all(|c| *c) {
            ui.add_space(4.0);
            ui.label(RichText::new(tr!("All steps done – the tank is clean.")).strong());
            *pending = false;
        }
        ui.add_space(10.0);
        let mut done = false;
        popup::armed_dialog_buttons(
            ui,
            "orsa_tank_clean",
            [(tr!("Done"), "Tank cleaning: done", &mut || done = true)],
            0,
        );
        done
    }
}

// ---------------------------------------------------------------- Skizzen

/// Farben der Skizzen: Linie, Harz, Licht, Teil.
struct Ink {
    line: Stroke,
    resin: Color32,
    light: Color32,
    part: Color32,
    weak: Color32,
}

fn ink(ui: &Ui) -> Ink {
    let text = ui.visuals().text_color();
    Ink {
        line: Stroke::new(1.5_f32, text.gamma_multiply(0.8)),
        resin: Color32::from_rgba_unmultiplied(231, 175, 0, 90),
        light: Color32::from_rgb(231, 175, 0),
        part: crate::interface::theme::ACCENT,
        weak: ui.visuals().weak_text_color(),
    }
}

/// Zeichenfläche: `at(x, y)` mit x, y in 0..1 (oben links = 0, 0).
fn canvas(ui: &mut Ui, size: egui::Vec2) -> (Painter, impl Fn(f32, f32) -> Pos2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    let at = move |x: f32, y: f32| {
        pos2(
            rect.left() + x * rect.width(),
            rect.top() + y * rect.height(),
        )
    };
    (painter, at)
}

/// Seitenansicht des Griffs: Fuß flach mit Noppen, Lasche hoch, Wulst oben.
fn grip_sketch(ui: &mut Ui, size: egui::Vec2) {
    let k = ink(ui);
    let (p, at) = canvas(ui, size);
    // Platte
    p.line_segment(
        [at(0.02, 0.94), at(0.98, 0.94)],
        Stroke::new(1.0_f32, k.weak),
    );
    // Noppen und Fuß
    for x in [0.10, 0.28, 0.46, 0.64] {
        p.rect_filled(
            Rect::from_min_max(at(x, 0.90), at(x + 0.05, 0.94)),
            0.0,
            k.part,
        );
    }
    p.rect_filled(
        Rect::from_min_max(at(0.08, 0.84), at(0.78, 0.90)),
        0.0,
        k.part,
    );
    // Lasche mit Wulst
    p.rect_filled(
        Rect::from_min_max(at(0.70, 0.16), at(0.78, 0.84)),
        0.0,
        k.part,
    );
    let r = 0.08 * size.x;
    p.circle_filled(at(0.74, 0.14), r * 0.75, k.part);
    // Maße andeuten
    p.line_segment(
        [at(0.88, 0.10), at(0.88, 0.94)],
        Stroke::new(1.0_f32, k.weak),
    );
    p.line_segment(
        [at(0.08, 0.99), at(0.78, 0.99)],
        Stroke::new(1.0_f32, k.weak),
    );
}

/// Kleine Skizze zu Schritt `i` (0-basiert).
fn step_sketch(ui: &mut Ui, i: usize, size: egui::Vec2) {
    let k = ink(ui);
    let (p, at) = canvas(ui, size);
    let thick = Stroke::new(2.5_f32, k.part);
    let vat = |p: &Painter| {
        p.line_segment([at(0.06, 0.30), at(0.06, 0.82)], k.line);
        p.line_segment([at(0.06, 0.82), at(0.94, 0.82)], k.line);
        p.line_segment([at(0.94, 0.82), at(0.94, 0.30)], k.line);
    };
    let arrow = |p: &Painter, from: Pos2, to: Pos2, color: Color32| {
        let s = Stroke::new(1.5_f32, color);
        p.line_segment([from, to], s);
        let d = (to - from).normalized() * 6.0;
        let n = vec2(-d.y, d.x) * 0.6;
        p.line_segment([to, to - d + n], s);
        p.line_segment([to, to - d - n], s);
    };
    match i {
        // Handschuhe, Griff in IPA
        0 => {
            vat(&p);
            p.rect_filled(
                Rect::from_min_max(at(0.07, 0.50), at(0.93, 0.81)),
                0.0,
                Color32::from_rgba_unmultiplied(90, 160, 230, 80),
            );
            p.line_segment([at(0.25, 0.78), at(0.55, 0.78)], thick);
            p.line_segment([at(0.55, 0.78), at(0.55, 0.28)], thick);
            p.text(
                at(0.75, 0.15),
                egui::Align2::CENTER_CENTER,
                "IPA",
                egui::FontId::proportional(11.0),
                k.line.color,
            );
        }
        // Druckplatte ausbauen
        1 => {
            p.rect_filled(
                Rect::from_min_max(at(0.18, 0.62), at(0.82, 0.72)),
                1.0,
                k.weak,
            );
            p.line_segment([at(0.5, 0.62), at(0.5, 0.35)], k.line);
            arrow(&p, at(0.80, 0.55), at(0.80, 0.12), k.part);
            p.line_segment([at(0.06, 0.92), at(0.94, 0.92)], k.line);
        }
        // Griff an die Vorderkante legen (vorne = links), Lasche ragt aus dem Harz
        2 => {
            vat(&p);
            p.rect_filled(
                Rect::from_min_max(at(0.07, 0.58), at(0.93, 0.81)),
                0.0,
                k.resin,
            );
            p.line_segment([at(0.09, 0.78), at(0.40, 0.78)], thick);
            p.line_segment([at(0.40, 0.78), at(0.40, 0.18)], thick);
            p.circle_filled(at(0.40, 0.15), 3.0, k.part);
        }
        // Tankreinigung am Drucker: Bildschirm belichtet
        3 => {
            vat(&p);
            p.rect_filled(
                Rect::from_min_max(at(0.07, 0.62), at(0.93, 0.81)),
                0.0,
                k.resin,
            );
            p.rect_filled(
                Rect::from_min_max(at(0.04, 0.88), at(0.96, 0.96)),
                1.0,
                k.light,
            );
            for x in [0.2, 0.35, 0.5, 0.65, 0.8] {
                p.line_segment([at(x, 0.86), at(x, 0.66)], Stroke::new(1.0_f32, k.light));
            }
        }
        // Abziehen von vorne nach hinten
        4 => {
            vat(&p);
            p.line_segment(
                [at(0.30, 0.80), at(0.92, 0.80)],
                Stroke::new(2.0_f32, k.light),
            );
            p.line_segment(
                [at(0.30, 0.80), at(0.18, 0.55)],
                Stroke::new(2.0_f32, k.light),
            );
            p.line_segment([at(0.18, 0.55), at(0.30, 0.20)], thick);
            arrow(&p, at(0.40, 0.30), at(0.80, 0.12), k.part);
        }
        // Reste mit dem Kunststoffspatel, Folie prüfen
        _ => {
            vat(&p);
            p.line_segment(
                [at(0.35, 0.78), at(0.55, 0.70)],
                Stroke::new(4.0_f32, k.weak),
            );
            p.line_segment(
                [at(0.55, 0.70), at(0.85, 0.20)],
                Stroke::new(2.0_f32, k.weak),
            );
            p.circle_stroke(at(0.22, 0.55), 6.0, Stroke::new(1.5_f32, k.part));
            p.line_segment(
                [at(0.27, 0.62), at(0.33, 0.70)],
                Stroke::new(1.5_f32, k.part),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use common::units::Milimeters;
    use egui::{Context, Event, RawInput, accesskit};
    use nalgebra::Vector3;

    use super::*;

    fn saturn_project() -> Project {
        let mut project = Project::default();
        let (b, m) = crate::core::config::printers::find_preset("Elegoo", "Saturn 4 Ultra 16K")
            .expect("Vorlage");
        let preset = &asset_data::DEFAULT_PRINTERS[b].1[m];
        project.slice_config.platform_size = Vector3::from(preset.volume).map(Milimeters::new);
        project
    }

    fn node(out: &egui::FullOutput, label: &str) -> Option<(accesskit::NodeId, accesskit::Node)> {
        let update = out.platform_output.accesskit_update.as_ref()?;
        update
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .map(|(id, n)| (*id, n.clone()))
    }

    fn click(target: accesskit::NodeId) -> Event {
        Event::AccessKitActionRequest(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target,
            data: None,
        })
    }

    struct Harness {
        ctx: Context,
        frame: u32,
        dialog: Dialog,
        project: Project,
        history: History,
        state: UiState,
        pending: bool,
        tasks: Vec<Box<dyn Task>>,
        closed: bool,
    }

    impl Harness {
        fn new(project: Project) -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let dialog = Dialog::new(&project, false, None);
            Self {
                ctx,
                frame: 0,
                dialog,
                project,
                history: History::default(),
                state: UiState::default(),
                pending: false,
                tasks: Vec::new(),
                closed: false,
            }
        }

        fn run(&mut self, events: Vec<Event>) -> egui::FullOutput {
            self.frame += 1;
            let input = RawInput {
                events,
                time: Some(self.frame as f64 / 60.0),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 900.0))),
                ..Default::default()
            };
            let Self {
                ctx,
                dialog,
                project,
                history,
                state,
                pending,
                tasks,
                closed,
                ..
            } = self;
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    *closed |= dialog.show(ui, (project, history, state), pending, tasks);
                });
            })
        }

        fn settle(&mut self) -> egui::FullOutput {
            let mut out = self.run(vec![]);
            for _ in 0..30 {
                out = self.run(vec![]);
            }
            out
        }
    }

    /// T2: Saturn 4 Ultra 16K – Breite vorbelegt und zulässig; Anzahl 2, „Griff zur Platte
    /// hinzufügen“ → EIN Verlaufsschritt mit zwei Werkzeugteilen, Hinweis auf Reiter 2,
    /// `pending` gesetzt; der Dialog bleibt offen. Ein neuer Dialog öffnet dann Reiter 2.
    #[test]
    fn dialog_inserts_two_grips_one_undo_step() {
        let mut h = Harness::new(saturn_project());
        assert_eq!(h.dialog.tab, Tab::Print);
        let out = h.settle();
        assert_eq!(h.dialog.width, 190.0, "aus dem Drucker vorbelegt");
        let two = node(&out, "2").expect("Anzahl 2");
        h.run(vec![click(two.0)]);
        assert_eq!(h.dialog.count, 2);
        let out = h.settle();
        let add = node(&out, tr!("Add Grip to Plate")).expect("Knopf");
        assert!(!add.1.is_disabled());
        h.run(vec![click(add.0)]);
        assert!(!h.closed, "Dialog bleibt offen");
        assert_eq!(h.history.history.len(), 1, "ein Verlaufsschritt");
        assert_eq!(h.project.models.len(), 2);
        assert!(
            h.project
                .models
                .iter()
                .all(|m| m.tool_part == Some(crate::core::project::model::ToolPart::TankGrip))
        );
        assert_eq!(h.tasks.len(), 2);
        assert!(h.pending);
        h.settle();
        assert_eq!(
            h.dialog.inserted,
            Some(2),
            "Hinweis „Jetzt normal slicen …“"
        );
        assert!(h.history.undo_in(&mut h.project));
        assert!(h.project.models.is_empty());

        // später: Griff auf der Platte bzw. noch nicht gereinigt → Reiter 2
        assert_eq!(Dialog::new(&h.project, true, None).tab, Tab::Clean);
        assert!(h.history.redo_in(&mut h.project));
        assert_eq!(Dialog::new(&h.project, false, None).tab, Tab::Clean);
        assert_eq!(
            Dialog::new(&h.project, false, Some(Tab::Print)).tab,
            Tab::Print
        );
    }

    /// T2: zu breit – Knopf gesperrt, Hinweis rot, nichts eingefügt. Ohne Drucker: 80 mm.
    #[test]
    fn too_wide_locks_the_button() {
        let mut h = Harness::new(saturn_project());
        h.dialog.width = 205.0;
        h.dialog.width_touched = true;
        let out = h.settle();
        let add = node(&out, tr!("Add Grip to Plate")).expect("Knopf");
        assert!(add.1.is_disabled());
        h.run(vec![click(add.0)]);
        assert!(h.project.models.is_empty() && h.history.history.is_empty());

        let h = Harness::new(Project::default());
        assert_eq!(h.dialog.width, grip::DEFAULT_WIDTH);
    }

    /// T4: sechs Schritte mit Haken; alle abgehakt → `pending` gelöscht.
    #[test]
    fn checklist_clears_pending() {
        let mut h = Harness::new(saturn_project());
        h.dialog.tab = Tab::Clean;
        h.pending = true;
        let out = h.settle();
        let boxes: Vec<accesskit::NodeId> = (out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter())
        .filter(|(_, n)| n.role() == accesskit::Role::CheckBox)
        .map(|(id, _)| *id)
        .collect();
        assert_eq!(boxes.len(), STEPS);
        for id in boxes {
            h.run(vec![click(id)]);
            assert!(h.pending || h.dialog.checks.iter().all(|c| *c));
        }
        h.run(vec![]);
        assert!(h.dialog.checks.iter().all(|c| *c));
        assert!(!h.pending);
        // Schritt 4 nennt den (noch neutralen) Menüpfad
        let out = h.settle();
        let labels: Vec<String> = (out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter())
        .filter_map(|(_, n)| n.label().map(str::to_owned))
        .collect();
        assert!(
            labels.iter().any(|l| l.contains(printer_menu_path())),
            "{labels:?}"
        );
    }
}
