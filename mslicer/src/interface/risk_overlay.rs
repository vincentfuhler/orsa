//! ORSA: Risiko-Overlay in der 3D-Ansicht (Konzept Stützen v2, Paket 9).
//!
//! - Färbung: Modell-Pipeline (`render/workspace/model/pass/base.rs`, Bereiche aus
//!   [`crate::core::project::risk_overlay::RiskOverlay`]). Grün nie, Gelb und Rot in eigenen
//!   Tönen mit Punktraster am Modell bzw. flächig an den Stützen; Überhänge dabei gedämpft.
//! - Legende: klein unten links im freien Teil der Ansicht, solange das Overlay etwas färbt.
//! - „Zeigen“ (Halt-Karte): Kamera gleitet zur Zone ([`crate::render::camera::CameraFit`]), die
//!   Zone pulsiert 2 s; dazu ein Ring um ihren Ort (auch wenn sie verdeckt ist).
//! - Schalter „Risiken“: Stützen › Manuell und Ansicht › Darstellung (`state.risks_hidden`).

use std::time::Instant;

use egui::{Align2, Area, Color32, Context, Frame, Id, Margin, Order, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use nalgebra::{Matrix4, Vector2, Vector3};
use supportgen::Level;

use crate::{
    core::{
        App,
        config::render::Projection,
        project::{Project, model::ModelId, supports::ZoneWorld},
        state::{RiskFocus, UiState},
    },
    render::{
        camera::{Camera, CameraFit},
        workspace::model::{RISK_RED, RISK_YELLOW},
    },
};

/// Kleinster Radius, auf den „Zeigen“ einpasst (mm) – sonst fährt die Kamera bei einer einzelnen
/// Stütze zu nah heran und der Zusammenhang geht verloren.
const MIN_FIT_RADIUS: f32 = 6.0;
/// Rand um die Zone beim Einpassen.
const FIT_MARGIN: f32 = 1.5;

pub(crate) fn color32(c: common::color::SRgb<f32>) -> Color32 {
    let f = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(f(c.r), f(c.g), f(c.b))
}

pub(crate) fn level_color(level: Level) -> Color32 {
    color32(if level == Level::Red { RISK_RED } else { RISK_YELLOW })
}

/// Färbt das Overlay etwas – gibt es an einem sichtbaren Modell mit passenden Stützen eine
/// gelbe oder rote Zone? (Grün wird nie gefärbt.)
pub fn colored_levels(project: &Project) -> [bool; 2] {
    let mut out = [false; 2];
    for m in project.models.iter().filter(|m| !m.hidden) {
        for z in m.supports.risks().map(|r| r.zones.as_slice()).unwrap_or_default() {
            match z.level {
                Level::Yellow => out[0] = true,
                Level::Red => out[1] = true,
                Level::Green => {}
            }
        }
    }
    out
}

/// Wie [`colored_levels`]: mindestens eine gelbe oder rote Zone.
pub fn any_colored(app: &App) -> bool {
    colored_levels(&app.project).iter().any(|&x| x)
}

/// Legende zeigen? Nur bei aktivem Overlay mit mindestens einer gelben oder roten Zone.
pub fn legend_visible(state: &UiState, project: &Project) -> bool {
    !state.risks_hidden && colored_levels(project).iter().any(|&x| x)
}

/// „Zeigen“ für Zone `zone` von Modell `model`: Overlay einschalten, Kamera fährt hin, die
/// Zone pulsiert.
pub fn show_zone(state: &mut UiState, model: ModelId, zone: u32) {
    state.risks_hidden = false;
    state.risk_focus = Some(RiskFocus::new(model, zone));
}

/// Zone eines „Zeigen“ in Weltlage.
pub fn focus_target(project: &Project, focus: &RiskFocus) -> Option<ZoneWorld> {
    let model = project.models.iter().find(|m| m.id == focus.model)?;
    model.supports.zone_world(focus.zone)
}

/// Kamera gleitet so, dass die Kugel um `zone` (mit Rand) im freien Bereich `free` (normierte
/// Koordinaten der Ansicht) liegt. `false`, wenn es (noch) nicht geht.
pub fn glide_to_zone(
    camera: &Camera,
    fit: &mut CameraFit,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    zone: &ZoneWorld,
    now: Instant,
) -> bool {
    let mut target = camera.clone();
    let r = (zone.radius * FIT_MARGIN).max(MIN_FIT_RADIUS);
    if !target.fit_sphere(projection, aspect, zone.center, r, free) {
        return false;
    }
    fit.glide_to(camera, target.target, target.distance, now);
    true
}

/// Je Frame in der 3D-Ansicht (vor `camera_fit.step`): Gleiten für ein neues „Zeigen“ starten,
/// den Puls am Leben halten und nach 2 s beenden.
pub fn update(app: &mut App, ctx: &Context, viewport: Rect, now: Instant) {
    let Some(mut focus) = app.state.risk_focus else { return };
    if focus.pulse(now).is_none() {
        app.state.risk_focus = None;
        return;
    }
    if focus.glide {
        if let Some(zone) = focus_target(&app.project, &focus) {
            let free = crate::interface::cards::free_area(app, viewport).shrink(24.0);
            let free = if free.width() > 40.0 && free.height() > 40.0 { free } else { viewport };
            let ndc = |p: Pos2| {
                Vector2::new(
                    (p.x - viewport.left()) / viewport.width() * 2.0 - 1.0,
                    1.0 - (p.y - viewport.top()) / viewport.height() * 2.0,
                )
            };
            let aspect = viewport.width() / viewport.height();
            let free = [ndc(free.left_bottom()), ndc(free.right_top())];
            let projection = app.config.render.projection;
            if glide_to_zone(&app.camera, &mut app.state.camera_fit, projection, aspect, free, &zone, now) {
                focus.glide = false;
            }
        } else {
            // Zone gibt es nicht (mehr): nichts zeigen
            app.state.risk_focus = None;
            return;
        }
        app.state.risk_focus = Some(focus);
    }
    ctx.request_repaint();
}

/// Bildschirmpunkt eines Raumpunkts (`None` hinter der Kamera).
fn project(vp: &Matrix4<f32>, rect: Rect, p: Vector3<f32>) -> Option<Pos2> {
    let c = vp * p.push(1.0);
    if c.w <= 1e-4 || !c.iter().all(|x| x.is_finite()) {
        return None;
    }
    let ndc = c.xy() / c.w;
    Some(pos2(rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(), rect.min.y + (0.5 - ndc.y * 0.5) * rect.height()))
}

/// Ring um den Ort der gezeigten Zone, solange sie pulsiert (auch sichtbar, wenn die Zone hinter
/// dem Modell liegt).
pub fn pulse_ring(app: &App, painter: &Painter, rect: Rect, vp: &Matrix4<f32>) {
    let now = Instant::now();
    let Some((focus, level)) = app.state.risk_focus.and_then(|f| f.pulse(now).map(|p| (f, p))) else { return };
    let Some(zone) = focus_target(&app.project, &focus) else { return };
    let Some(center) = project(vp, rect, zone.anchor) else { return };
    // Bildschirmradius: Abstand zu einem Punkt im Abstand des Radius (quer zur Ansicht reicht hier)
    let edge = project(vp, rect, zone.anchor + Vector3::x() * zone.anchor_radius);
    let r = edge.map_or(12.0, |e| e.distance(center)).clamp(10.0, 80.0);
    let tone = app
        .project
        .models
        .iter()
        .find(|m| m.id == focus.model)
        .and_then(|m| m.supports.risks())
        .and_then(|map| map.zones.iter().find(|z| z.id == focus.zone))
        .map_or(Color32::WHITE, |z| level_color(z.level));
    let painter = painter.with_clip_rect(rect);
    let alpha = (110.0 + 145.0 * level) as u8;
    painter.circle_stroke(center, r + 4.0 * level, Stroke::new(3.0_f32, Color32::from_white_alpha(alpha)));
    painter.circle_stroke(center, r + 4.0 * level, Stroke::new(1.5_f32, tone));
}

/// Einträge der Legende: Risiko-Stufen, die gerade gefärbt sind, dazu die anderen Färbungen, die
/// zu sehen sind (damit jede Farbe eindeutig zuzuordnen ist).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendEntry {
    Yellow,
    Red,
    Overhang,
    Island,
    VisibleFace,
}

pub fn legend_entries(app: &App) -> Vec<LegendEntry> {
    // gefärbt wird nur in der Darstellung „Gerendert“
    let rendered = app.config.render.style == crate::core::config::render::RenderStyle::Rendered;
    if !rendered || app.state.face_pick.is_some() || !legend_visible(&app.state, &app.project) {
        return Vec::new();
    }
    let [yellow, red] = colored_levels(&app.project);
    let mut out = Vec::new();
    if yellow {
        out.push(LegendEntry::Yellow);
    }
    if red {
        out.push(LegendEntry::Red);
    }
    if app.config.render.overhangs.0 {
        out.push(LegendEntry::Overhang);
    }
    let markers = app.live.as_ref().is_some_and(|l| !l.markers().is_empty());
    if markers && app.config.render.markers && app.config.ui.assistant {
        out.push(LegendEntry::Island);
    }
    if app.config.render.visible_faces && app.project.models.iter().any(|m| !m.hidden && !m.visible_faces.is_empty()) {
        out.push(LegendEntry::VisibleFace);
    }
    out
}

/// Kleine Legende unten links im freien Teil der Ansicht.
pub fn legend(app: &App, ctx: &Context, viewport: Rect) {
    let entries = legend_entries(app);
    if entries.is_empty() {
        return;
    }
    let free = crate::interface::cards::free_area(app, viewport);
    let mark = app
        .project
        .models
        .iter()
        .find(|m| !m.hidden && !m.visible_faces.is_empty())
        .map(|m| crate::core::visible_faces::mark_colors(m.color).0);
    Area::new(Id::new("orsa_risk_legend"))
        .order(Order::Middle)
        .fixed_pos(pos2(free.left() + 16.0, viewport.bottom() - 16.0))
        .pivot(Align2::LEFT_BOTTOM)
        .constrain_to(viewport)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(22, 27, 33, 215))
                .corner_radius(4.0)
                .inner_margin(Margin::symmetric(9, 6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                    for e in entries {
                        ui.horizontal(|ui| {
                            swatch(ui, e, mark);
                            let text = match e {
                                LegendEntry::Yellow => tr!("Risk: check"),
                                LegendEntry::Red => tr!("Risk: critical"),
                                LegendEntry::Overhang => tr!("Overhang (dimmed)"),
                                LegendEntry::Island => tr!("Island without hold"),
                                LegendEntry::VisibleFace => tr!("Visible face"),
                            };
                            ui.label(egui::RichText::new(text).size(11.5).color(Color32::from_gray(235)));
                        });
                    }
                });
        });
}

/// Farbfeld eines Legenden-Eintrags, wie es in 3D aussieht (Punktraster, Punkt, Schraffur).
fn swatch(ui: &mut Ui, e: LegendEntry, mark: Option<Vector3<f32>>) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 12.0), Sense::hover());
    let p = ui.painter();
    let dots = |p: &Painter, tone: Color32| {
        let fill = Color32::from_rgb(
            (tone.r() as f32 * 0.7 + 150.0 * 0.3) as u8,
            (tone.g() as f32 * 0.7 + 150.0 * 0.3) as u8,
            (tone.b() as f32 * 0.7 + 150.0 * 0.3) as u8,
        );
        p.rect_filled(rect, 2.0, fill);
        let dark = Color32::from_rgb((tone.r() as f32 * 0.45) as u8, (tone.g() as f32 * 0.45) as u8, (tone.b() as f32 * 0.45) as u8);
        for (x, y) in [(4.5, 3.5), (11.5, 3.5), (8.0, 8.5), (15.0, 8.5), (1.0, 8.5)] {
            p.circle_filled(rect.min + vec2(x, y), 1.4, dark);
        }
    };
    match e {
        LegendEntry::Yellow => dots(p, color32(RISK_YELLOW)),
        LegendEntry::Red => dots(p, color32(RISK_RED)),
        LegendEntry::Overhang => {
            // blasses Oliv (OVERHANG_COLOR im Shader), gedämpft auf Grau
            p.rect_filled(rect, 2.0, Color32::from_rgb(160, 160, 140));
        }
        LegendEntry::Island => {
            p.circle(rect.center(), 4.0, crate::interface::scene_hints::ISLAND_MARKER, Stroke::new(1.5_f32, Color32::from_white_alpha(230)));
        }
        LegendEntry::VisibleFace => {
            let c = mark.unwrap_or(Vector3::new(0.95, 0.15, 0.65));
            let tone = color32(common::color::SRgb { r: c.x, g: c.y, b: c.z });
            p.rect_filled(rect, 2.0, Color32::from_gray(200));
            let clip = p.with_clip_rect(rect);
            for i in -2..5 {
                let x = rect.left() + i as f32 * 6.0;
                clip.line_segment([pos2(x, rect.bottom()), pos2(x + 12.0, rect.top())], Stroke::new(2.5_f32, tone));
            }
        }
    }
}

/// Text des Schalters „Risiken“ (Menüband) – mit Zustand im Tooltip.
pub fn toggle_hover(on: bool) -> &'static str {
    if on { tr!("Risk overlay shown – click to hide") } else { tr!("Risk overlay hidden – click to show") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::project::{model::Model, supports::EngineInput},
        task::{adopt_result, run_generate},
    };
    use common::units::Milimeters;
    use slicer::geometry::mesh::Mesh;
    use supportgen::SupportParams;

    /// Becher (Saugnapf, rot) mit Stützen und Risikokarte wie nach „Stützen generieren“.
    pub(crate) fn cup_project() -> (Project, ModelId) {
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::cup();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(30.0, -20.0, 0.0));
        model.align_to_bed();
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, report) = run_generate(&input, None, &SupportParams::default(), true);
        let mut history = crate::core::history::History::default();
        adopt_result(&mut model, &mut history, crate::core::history::StateChange::GenerateSupports, (set.clone(), &report, input.frame), &platform);
        let epoch = model.supports.start_risks().unwrap();
        let (frame, _) = model.supports.active_frame().unwrap();
        let input = EngineInput::new(&model.mesh, &[], Some(&frame));
        let mut map = crate::core::project::supports::compute_risks(&input, &set, Some(&report));
        input.model_faces(&mut map);
        model.supports.finish_risks(epoch, Some(map));
        let id = model.id;
        project.models.push(model);
        (project, id)
    }

    /// Legende nur bei aktivem Overlay mit mindestens einer gelben oder roten Zone.
    #[test]
    fn legend_only_with_colored_zones() {
        let (mut project, _) = cup_project();
        let mut state = UiState::default();
        assert!(legend_visible(&state, &project), "Saugnapf rot → Legende");
        assert!(colored_levels(&project)[1], "Rot vorhanden");
        state.risks_hidden = true;
        assert!(!legend_visible(&state, &project), "Overlay aus → keine Legende");
        state.risks_hidden = false;
        // nur grüne Zonen (bzw. keine): keine Legende
        let mut green = project.models[0].supports.risks().unwrap().clone();
        green.zones.clear();
        green.level = Level::Green;
        let model = &mut project.models[0];
        let (set, (frame, _), mesh) = (model.supports.active().unwrap().clone(), model.supports.active_frame().unwrap(), model.mesh.clone());
        model.supports.replace(set, frame, Default::default(), &mesh);
        let epoch = model.supports.start_risks().unwrap();
        model.supports.finish_risks(epoch, Some(green));
        assert!(project.models[0].supports.risks().is_some());
        assert!(!legend_visible(&state, &project), "nur Grün → keine Legende");
        // ohne Karte: keine Legende
        assert!(!legend_visible(&state, &Project::default()));
    }

    /// „Zeigen“ setzt ein Kamera-Ziel, das die Zone enthält: nach dem Gleiten liegt die Kugel um
    /// die Zone ganz im Bild, die Mitte der Zone in der Bildmitte des freien Bereichs.
    #[test]
    fn show_zone_targets_the_zone() {
        let (project, id) = cup_project();
        let mut state = UiState::default();
        state.risks_hidden = true;
        let zone_id = project.models[0].supports.risks().unwrap().zones[0].id;
        show_zone(&mut state, id, zone_id);
        assert!(!state.risks_hidden, "Zeigen schaltet das Overlay ein");
        let focus = state.risk_focus.unwrap();
        assert!(focus.glide && focus.pulse(focus.at).is_some());
        assert!(focus.pulse(focus.at + RiskFocus::PULSE).is_none(), "Puls endet nach 2 s");
        let zone = focus_target(&project, &focus).expect("Zone in Weltlage");

        let mut camera = Camera::default();
        let mut fit = CameraFit::default();
        let now = Instant::now();
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        for projection in [Projection::Perspective, Projection::Orthographic] {
            assert!(glide_to_zone(&camera.clone(), &mut fit, projection, 1.5, free, &zone, now));
            let mut cam = camera.clone();
            fit.step(&mut cam, now + std::time::Duration::from_secs(10));
            assert!((cam.target - zone.center).norm() < 1e-3, "Ziel = Mitte der Zone");
            let vp = cam.view_projection_matrix(projection, 1.5);
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 1000.0));
            for d in [Vector3::x(), -Vector3::x(), Vector3::y(), -Vector3::y(), Vector3::z(), -Vector3::z()] {
                let p = super::project(&vp, rect, zone.center + d * zone.radius).expect("vor der Kamera");
                assert!(rect.contains(p), "{}: Rand der Zone {p:?} außerhalb des Bilds", projection.name());
            }
            camera = Camera::default();
        }
        // Anker liegt in der Zone
        assert!((zone.anchor - zone.center).norm() <= zone.radius + 1e-3);
    }

    /// Risiko-Farben: Farbton passend zu den Signalfarben der Karten, aber klar verschieden von
    /// Insel-Rot (Markierungen), Überhang-Tönung und Stützenfarbe.
    #[test]
    fn risk_colors_are_distinct() {
        use crate::interface::signal::{Signal, hue_sat, signal_color};
        let lab = |c: Color32| {
            let s = common::color::SRgb::new(c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0);
            common::color::OkLab::from_linear_srgb(s.to_linear_rgb())
        };
        let dist = |a: Color32, b: Color32| {
            let (a, b) = (lab(a), lab(b));
            ((a.l - b.l).powi(2) + (a.a - b.a).powi(2) + (a.b - b.b).powi(2)).sqrt()
        };
        let (yellow, red) = (color32(RISK_YELLOW), color32(RISK_RED));
        let island = crate::interface::scene_hints::ISLAND_MARKER;
        let overhang = Color32::from_rgb(171, 166, 97); // OVERHANG_COLOR im Shader
        let support = color32(crate::render::workspace::model::SUPPORT_COLOR);
        assert!(dist(red, island) >= 0.08, "Risiko-Rot ≈ Insel-Rot: {}", dist(red, island));
        assert!(dist(yellow, overhang) >= 0.12, "Risiko-Gelb ≈ Überhang: {}", dist(yellow, overhang));
        assert!(dist(red, support) >= 0.15 && dist(yellow, support) >= 0.15);
        assert!(dist(red, yellow) >= 0.2);
        let hue_gap = |a: f32, b: f32| ((a - b).abs() % 360.0).min(360.0 - (a - b).abs() % 360.0);
        for dark in [true, false] {
            let (sr, _) = hue_sat(signal_color(dark, Signal::Red));
            let (sy, _) = hue_sat(signal_color(dark, Signal::Yellow));
            assert!(hue_gap(hue_sat(red).0, sr) <= 20.0, "Rot passt nicht zum Signal-Rot");
            assert!(hue_gap(hue_sat(yellow).0, sy) <= 15.0, "Gelb passt nicht zum Signal-Gelb");
        }
        let (_, sat) = hue_sat(red);
        assert!(sat >= 0.9, "Risiko-Rot kräftig");
    }
}
