//! ORSA: Dialog „Kalibrier-Testkörper …“ (Menüband Werkzeuge › Kalibrieren) und Zonenraster in
//! der 3D-Ansicht (Konzept Kalibrierung K2/K2a, erster Baustein vor der Kalibrier-Karte).
//!
//! Der Dialog wählt die Anordnung (Zonenreihe 4/6/8, Referenz, Einzelkörper) und die
//! Zonen-Optionen, zeigt das Raster solange als Vorschau auf der Platte und fügt die Körper als
//! EINEN Verlaufsschritt ein (danach ausgewählt). Knöpfe über
//! [`popup::armed_dialog_buttons_enabled`] (feste Ids, Klick erst nach kurzer Zeit).

use egui::{
    Color32, FontId, Label, Painter, Pos2, Rect, RichText, Stroke, StrokeKind, Ui, pos2, vec2,
};
use nalgebra::{Matrix4, Vector2, Vector3};

use crate::{
    core::{
        App,
        calibration::{self, CalibrationOverlay, Layout, LayoutKind, ZoneGrid, layout::Corner},
        history::History,
        project::Project,
        state::UiState,
    },
    interface::popup::{self, Popup},
    task::Task,
};

/// Zustand des Dialogs.
#[derive(Clone, Debug, Default)]
pub struct Dialog {
    pub layout: Layout,
    /// Meldung, wenn das Einfügen scheiterte
    error: Option<String>,
}

/// Dialog öffnen (Menüband).
pub fn open(app: &mut App) {
    popup(Dialog::default()).open(&mut app.popup);
}

/// Der Dialog als Fenster.
fn popup(mut dialog: Dialog) -> Popup {
    Popup::new_seeded(tr!("Calibration Test Body"), move |app, ui| {
        let mut tasks = Vec::new();
        let close = dialog.show(ui, (app.project, app.history, app.state), &mut tasks);
        app.tasks.extend_boxed(tasks);
        close
    })
    // K1-1: rechts am Fensterrand, die Platte rückt links daneben – das Zonenraster samt
    // Beschriftung bleibt sichtbar
    .at_right()
}

fn corner_text(corner: Corner) -> &'static str {
    match corner {
        Corner::BackLeft => tr!("back left"),
        Corner::BackRight => tr!("back right"),
        Corner::FrontLeft => tr!("front left"),
        Corner::FrontRight => tr!("front right"),
    }
}

impl Dialog {
    /// Inhalt zeichnen; `true` = schließen. Eingefügte Modelle hängen ihre Analyse-Aufgaben an
    /// `tasks` an.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        (project, history, state): (&mut Project, &mut History, &mut UiState),
        tasks: &mut Vec<Box<dyn Task>>,
    ) -> bool {
        let platform = project.slice_config.platform_size;
        let plate = Vector2::new(platform.x.raw(), platform.y.raw());
        let weak = ui.visuals().weak_text_color();
        let warn = crate::interface::theme::warn_text_for(ui.visuals());

        ui.add_space(4.0);
        ui.add(Label::new(tr!("ORSA's own test body (20 × 20 mm, 6 mm high): pins, holes, slots, bridges and text in graded sizes plus a large number. It stands directly on the plate, without supports.")).wrap());
        ui.add_space(8.0);

        ui.label(RichText::new(tr!("Layout")).strong());
        let kind = &mut self.layout.kind;
        ui.radio_value(
            kind,
            LayoutKind::Zones,
            tr!("Zone series – one body per zone of the printer"),
        );
        ui.radio_value(
            kind,
            LayoutKind::Reference,
            tr!("Reference print – same positions, one exposure"),
        );
        ui.radio_value(
            kind,
            LayoutKind::Single,
            tr!("Single body – centred (iterative calibration)"),
        );

        let grid = &mut self.layout.grid;
        if self.layout.kind != LayoutKind::Single {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(tr!("Zones"));
                for n in ZoneGrid::COUNTS {
                    let (cols, rows) = ZoneGrid { count: n, ..*grid }.dims();
                    ui.selectable_value(&mut grid.count, n, format!("{n} ({cols} × {rows})"));
                }
            });
            ui.checkbox(&mut grid.mirror, tr!("Mirror order (zone 1 on the right)"));
            ui.checkbox(&mut grid.flip, tr!("Reverse order (zone 1 at the front)"));
        }

        ui.add_space(8.0);
        let hint = match self.layout.kind {
            LayoutKind::Zones => tr!("Then enter one exposure time per zone on the printer under Tools › Resin Calibration. Zone 1 is {corner}, numbered row by row – the number on each body is its zone. The printer's zone layout is not documented: check it with the first print.")
                .replace("{corner}", corner_text(self.layout.grid.first_corner())),
            LayoutKind::Reference => tr!("Print all bodies with one exposure time, without resin calibration on the printer: the result shows how evenly the plate exposes.").to_owned(),
            LayoutKind::Single => tr!("One body in the middle of the plate: print it with the middle of the exposure range, then adjust – at most three rounds.").to_owned(),
        };
        ui.add(Label::new(RichText::new(hint).color(weak)).wrap());

        let fits = self.layout.fits(plate);
        if !fits {
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(tr!("The test bodies do not fit on this plate.")).color(warn),
                )
                .wrap(),
            );
        }
        if let Some(err) = &self.error {
            ui.add_space(6.0);
            ui.add(Label::new(RichText::new(err.as_str()).color(warn)).wrap());
        }

        // Grundlage für die spätere Foto-Auswertung: Zuordnung Nummer → Zone → Lage und Sollmaße.
        // K1-2: Entwicklerknopf, nur unter dem eingeklappten „Details“
        ui.add_space(6.0);
        egui::CollapsingHeader::new(tr!("Details"))
            .id_salt("orsa_calibration_details")
            .default_open(false)
            .show(ui, |ui| {
                let copy = ui.add_enabled(
                    fits,
                    egui::Button::new(tr!("Copy layout and feature table (JSON)")).small(),
                );
                if copy.on_hover_text(tr!("Copies which number sits in which zone and the nominal size and position of every feature on the body.")).clicked() {
                    let json = serde_json::to_string_pretty(&self.layout.manifest(plate)).unwrap_or_default();
                    ui.ctx().copy_text(json);
                }
            });

        // Raster-Vorschau auf der Platte, solange der Dialog offen ist
        let pass = ui.ctx().cumulative_pass_nr();
        state.calibration_preview =
            Some((self.layout.uses_zones().then_some(self.layout.grid), pass));

        ui.add_space(10.0);
        let (mut cancel, mut insert) = (false, false);
        popup::armed_dialog_buttons_enabled(
            ui,
            "orsa_calibration_bodies",
            [
                (tr!("Cancel"), "Calibration bodies: cancel", &mut || {
                    cancel = true
                }),
                (tr!("Insert"), "Calibration bodies: insert", &mut || {
                    insert = true
                }),
            ],
            1,
            [true, fits],
        );
        let mut close = cancel;
        if insert {
            match calibration::insert((project, history, state), &self.layout) {
                Ok(t) => {
                    tasks.extend(t);
                    close = true;
                }
                Err(err) => self.error = Some(err),
            }
        }
        if close {
            state.calibration_preview = None;
        }
        close
    }
}

// ---------------------------------------------------------------- Zonenraster

fn project_point(vp: &Matrix4<f32>, rect: Rect, p: Vector3<f32>) -> Option<Pos2> {
    let c = vp * p.push(1.0);
    if c.w <= 1e-4 {
        return None;
    }
    let ndc = c.xy() / c.w;
    Some(pos2(
        rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(),
        rect.min.y + (0.5 - ndc.y * 0.5) * rect.height(),
    ))
}

/// Innenabstand der Zonen-Beschriftung.
const LABEL_PAD: egui::Vec2 = vec2(5.0, 2.0);

/// Beschriftungen „Zone n“ des Rasters (Nummer, Fläche samt Rand auf dem Bildschirm, Text): in
/// der hinteren linken Ecke jeder Zone.
fn zone_labels(
    painter: &Painter,
    grid: ZoneGrid,
    plate: Vector2<f32>,
    vp: &Matrix4<f32>,
    rect: Rect,
) -> Vec<(u8, Rect, std::sync::Arc<egui::Galley>)> {
    let font = FontId::proportional(12.0);
    let mut out = Vec::new();
    for zone in grid.zones(plate) {
        let inset = 6.0_f32.min(zone.size().min() / 4.0);
        let Some(pos) = project_point(vp, rect, Vector3::new(zone.min.x + inset, zone.max.y - inset, 0.0)) else {
            continue;
        };
        let text = format!("{} {}", tr!("Zone"), zone.number);
        let galley = painter.layout_no_wrap(text, font.clone(), Color32::WHITE);
        let r = Rect::from_center_size(pos, galley.size() + LABEL_PAD * 2.0);
        out.push((zone.number, r, galley));
    }
    out
}

/// Zonenraster auf der Platte: dünne Linien zwischen den Zonen und die Zonennummer in der
/// hinteren linken Ecke jeder Zone. Vor den Modellen gezeichnet (Modelle verdecken es).
pub fn paint_zones(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>, pass: u64) {
    let Some(grid) = CalibrationOverlay::active(&app.state, &app.project, pass) else {
        return;
    };
    let platform = app.project.slice_config.platform_size;
    let plate = Vector2::new(platform.x.raw(), platform.y.raw());
    let painter = painter.with_clip_rect(rect);
    let accent = crate::interface::theme::ACCENT;
    let line = Stroke::new(1.5_f32, accent.gamma_multiply(0.9));
    let at = |x: f32, y: f32| project_point(vp, rect, Vector3::new(x, y, 0.0));

    let (cols, rows) = grid.dims();
    let (hx, hy) = (plate.x / 2.0, plate.y / 2.0);
    for c in 1..cols {
        let x = -hx + c as f32 * plate.x / cols as f32;
        if let (Some(a), Some(b)) = (at(x, -hy), at(x, hy)) {
            painter.line_segment([a, b], line);
        }
    }
    for r in 1..rows {
        let y = hy - r as f32 * plate.y / rows as f32;
        if let (Some(a), Some(b)) = (at(-hx, y), at(hx, y)) {
            painter.line_segment([a, b], line);
        }
    }

    for (_, r, galley) in zone_labels(&painter, grid, plate, vp, rect) {
        let pad = LABEL_PAD;
        painter.rect_filled(r, 3.0, accent.gamma_multiply(0.85));
        painter.rect_stroke(
            r,
            3.0,
            Stroke::new(1.0_f32, Color32::from_white_alpha(120)),
            StrokeKind::Inside,
        );
        painter.galley(r.min + pad, galley, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use egui::{Context, Event, RawInput, accesskit};

    use super::*;

    fn saturn_project() -> Project {
        let mut project = Project::default();
        project.slice_config.platform_size =
            Vector3::new(211.68f32, 118.37, 220.0).map(common::units::Milimeters::new);
        project
    }

    /// Knoten mit Beschriftung `label` (Deutsch oder Englisch) aus der AccessKit-Ausgabe.
    fn node(out: &egui::FullOutput, label: &str) -> Option<(accesskit::NodeId, accesskit::Node)> {
        let update = out.platform_output.accesskit_update.as_ref()?;
        update
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .map(|(id, n)| (*id, n.clone()))
    }

    /// Dialog in einem leeren Fenster zeichnen, Zeit läuft mit 60 Hz.
    struct Harness {
        ctx: Context,
        frame: u32,
        dialog: Dialog,
        project: Project,
        history: History,
        state: UiState,
        tasks: Vec<Box<dyn Task>>,
        closed: bool,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            Self {
                ctx,
                frame: 0,
                dialog: Dialog::default(),
                project: saturn_project(),
                history: History::default(),
                state: UiState::default(),
                tasks: Vec::new(),
                closed: false,
            }
        }

        fn run(&mut self, events: Vec<Event>) -> egui::FullOutput {
            self.frame += 1;
            let input = RawInput {
                events,
                time: Some(self.frame as f64 / 60.0),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let Self {
                ctx,
                dialog,
                project,
                history,
                state,
                tasks,
                closed,
                ..
            } = self;
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    *closed |= dialog.show(ui, (project, history, state), tasks);
                });
            })
        }
    }

    /// Bedienung über Bedienungshilfen: Zonenreihe 6 wählen, „Einfügen“ klicken → EIN
    /// Verlaufsschritt mit 6 ausgewählten Modellen, Dialog schließt, Vorschau weg.
    #[test]
    fn dialog_inserts_one_undo_step() {
        let mut h = Harness::new();
        let mut out = h.run(vec![]);
        for _ in 0..30 {
            out = h.run(vec![]);
        }
        let six = node(&out, "6 (3 × 2)").expect("Wahl 6 Zonen");
        assert_eq!(six.1.role(), accesskit::Role::Button);
        let click = |target| {
            Event::AccessKitActionRequest(accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target,
                data: None,
            })
        };
        h.run(vec![click(six.0)]);
        assert_eq!(h.dialog.layout.grid.count, 6);
        assert!(
            h.state
                .calibration_preview
                .is_some_and(|(g, _)| g.is_some_and(|g| g.count == 6)),
            "Vorschau zeigt das Raster"
        );

        for _ in 0..30 {
            out = h.run(vec![]);
        }
        let insert = node(&out, tr!("Insert")).expect("Einfügen");
        assert_eq!(insert.1.role(), accesskit::Role::Button);
        assert!(node(&out, tr!("Cancel")).is_some());
        h.run(vec![click(insert.0)]);
        assert!(h.closed, "Dialog schließt");
        assert_eq!(h.history.history.len(), 1, "ein Verlaufsschritt");
        assert_eq!(h.project.models.len(), 6);
        assert_eq!(h.tasks.len(), 6, "Analyse je Modell");
        assert_eq!(h.state.selected.selected_models().count(), 6);
        // Werkzeugteile (T3): keine Stützen, keine Risikomeldungen, keine Löcher-Werkzeuge
        assert!(h.project.models.iter().all(|m| m.is_tool_part()));
        assert!(h.state.calibration_preview.is_none());
        assert!(
            h.state
                .calibration_overlay
                .as_ref()
                .is_some_and(|o| o.grid.count == 6 && o.models.len() == 6)
        );
        assert!(h.history.undo_in(&mut h.project));
        assert!(h.project.models.is_empty());
    }

    /// K1-2: „Anordnung … kopieren (JSON)“ steht erst unter dem aufgeklappten „Details“.
    #[test]
    fn copy_button_only_under_details() {
        let mut h = Harness::new();
        let mut out = h.run(vec![]);
        for _ in 0..5 {
            out = h.run(vec![]);
        }
        let copy = tr!("Copy layout and feature table (JSON)");
        assert!(node(&out, copy).is_none(), "zugeklappt");
        let details = node(&out, tr!("Details")).expect("Details");
        h.run(vec![Event::AccessKitActionRequest(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target: details.0,
            data: None,
        })]);
        for _ in 0..20 {
            out = h.run(vec![]);
        }
        assert!(node(&out, copy).is_some(), "aufgeklappt");
    }

    /// Ein Klick auf „Einfügen“ gleich beim Erscheinen zählt nicht (armed click).
    #[test]
    fn fresh_insert_click_is_ignored() {
        let mut h = Harness::new();
        let out = h.run(vec![]);
        let out = node(&out, tr!("Insert"))
            .map(|n| n.0)
            .or_else(|| node(&h.run(vec![]), tr!("Insert")).map(|n| n.0));
        let target = out.expect("Einfügen");
        h.run(vec![Event::AccessKitActionRequest(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target,
                data: None,
            },
        )]);
        assert!(h.history.history.is_empty() && !h.closed);
    }

    /// K1-1: Saturn 4 Ultra 16K (211,68 × 118,37 mm), 8 Zonen, Dialog offen – bei 1412 × 840 und
    /// 1920 × 1112 (Chat-Leiste ein Drittel, Menüband oben verschieden hoch) liegen alle
    /// Zonen-Beschriftungen frei: in der 3D-Ansicht, nicht unter dem Dialog, nicht unter Objekte-
    /// oder Ergebnis-Karte; die Platte ist nicht winzig. Beide Projektionen.
    #[test]
    fn zone_labels_visible_beside_dialog() {
        use crate::{
            core::config::{Config, render::Projection, ui::UiConfig},
            interface::{
                cards,
                panels::Panels,
                popup::{PopupApp, PopupManager},
            },
            render::camera::Camera,
            task::TaskManager,
        };
        use egui::{LayerId, Pos2};

        let grid = ZoneGrid { count: 8, mirror: false, flip: false };
        let plate = Vector2::new(211.68f32, 118.37);
        for (w, h) in [(1412.0f32, 840.0f32), (1920.0, 1112.0)] {
            for top in [120.0f32, 180.0] {
                let ctx = Context::default();
                let chat = crate::interface::chat::panel_width(1.0 / 3.0, w);
                let viewport = Rect::from_min_max(pos2(0.0, top), pos2(w - chat, h));
                let mut popups = PopupManager::default();
                let mut dialog = Dialog::default();
                dialog.layout.grid = grid;
                popup(dialog).open(&mut popups);

                let mut config_dir = std::path::PathBuf::new();
                let mut panels = Panels::default();
                let mut tasks = TaskManager::new();
                let mut remote_print = remote_print::manager::RemotePrintManager::default();
                let mut slice_operation = None;
                let mut camera = Camera::default();
                let mut state = UiState::default();
                let mut config = Config::default();
                let mut project = saturn_project();
                let mut history = History::default();
                for frame in 0..10 {
                    let input = RawInput {
                        time: Some(frame as f64 / 60.0),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))),
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| {
                        popup::set_viewport_rect(ctx, viewport);
                        let mut app = PopupApp {
                            config_dir: &mut config_dir,
                            panels: &mut panels,
                            tasks: &mut tasks,
                            remote_print: &mut remote_print,
                            slice_operation: &mut slice_operation,
                            camera: &mut camera,
                            state: &mut state,
                            config: &mut config,
                            project: &mut project,
                            history: &mut history,
                        };
                        popups.show(ctx, &mut app, true);
                    });
                }
                let dialog = popup::right_dialog_rect(&ctx).expect("Dialog rechts");
                assert!(dialog.width() > 300.0, "{w}×{h}: Dialog {dialog:?}");

                let free = popup::beside_dialog(cards::free_area_for(&UiConfig::default(), viewport), dialog);
                let painter = Painter::new(ctx.clone(), LayerId::background(), viewport);
                for projection in Projection::ALL {
                    let case = format!("{w}×{h}, Menüband bis {top}, {}", projection.name());
                    let (target, distance) = popup::plate_view(&Camera::default(), projection, viewport, free, plate)
                        .unwrap_or_else(|| panic!("{case}: kein Platz für die Platte"));
                    let camera = Camera { target, distance, ..Default::default() };
                    let vp = camera.view_projection_matrix(projection, viewport.width() / viewport.height());
                    let labels = zone_labels(&painter, grid, plate, &vp, viewport);
                    assert_eq!(labels.len(), 8, "{case}");
                    for (n, r, _) in &labels {
                        assert!(viewport.contains_rect(*r), "{case}: Zone {n} {r:?} außerhalb der Ansicht {viewport:?}");
                        assert!(!r.intersects(dialog), "{case}: Zone {n} {r:?} unter dem Dialog {dialog:?}");
                        assert!(free.contains_rect(*r), "{case}: Zone {n} {r:?} unter einer Karte (frei {free:?})");
                    }
                    let x = |n: u8| labels.iter().find(|l| l.0 == n).unwrap().1.center().x;
                    assert!(x(4) - x(1) > 120.0, "{case}: Platte zu klein ({} px)", x(4) - x(1));
                }
            }
        }
    }

    /// Hinweistext nennt die Ecke der Zone 1 passend zu Spiegeln/Umkehren.
    #[test]
    fn corner_hint_follows_options() {
        let g = |mirror, flip| ZoneGrid {
            count: 8,
            mirror,
            flip,
        };
        assert_eq!(
            corner_text(g(false, false).first_corner()),
            tr!("back left")
        );
        assert_eq!(
            corner_text(g(true, false).first_corner()),
            tr!("back right")
        );
        assert_eq!(
            corner_text(g(false, true).first_corner()),
            tr!("front left")
        );
        assert_eq!(
            corner_text(g(true, true).first_corner()),
            tr!("front right")
        );
    }
}
