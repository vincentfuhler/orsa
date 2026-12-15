//! ORSA: Risiko-Overlay in der 3D-Ansicht (Konzept Stützen v2, Paket 9).
//!
//! - Färbung: Modell-Pipeline (`render/workspace/model/pass/base.rs`, Bereiche aus
//!   [`crate::core::project::risk_overlay::RiskOverlay`]). Grün nie, Gelb und Rot in eigenen
//!   Tönen mit Punktraster am Modell bzw. flächig an den Stützen; Überhänge dabei gedämpft.
//! - Legende: klein unten links im freien Teil der Ansicht, solange das Overlay etwas färbt.
//! - „Zeigen“ (Halt-Karte): Kamera gleitet zur Zone ([`crate::render::camera::CameraFit`]) und
//!   blickt aus ihrer Richtung (`RiskZone::view_dir`: bei Mulden in die Öffnung, bei Unterseiten
//!   von schräg unten, bei Stützen von der Seite); die Zone füllt etwa ⅓ des freien Bereichs und
//!   pulsiert 2 s, dazu ein Ring um ihren Ort. Ist sie auch aus dieser Richtung verdeckt
//!   (Sichtprüfung gegen die Modelle), werden die Modelle so lange stark durchscheinend gezeichnet.
//! - Schalter „Risiken“: Stützen › Manuell und Ansicht › Darstellung (`state.risks_hidden`).

use std::time::Instant;

use egui::{Align2, Area, Color32, Context, Frame, Id, Margin, Order, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use nalgebra::{Matrix4, Vector2, Vector3};
use supportgen::Level;

use crate::{
    core::{
        App,
        config::render::Projection,
        project::{
            Project,
            model::ModelId,
            supports::{SupportId, ZoneWorld},
        },
        state::{RiskFocus, UiState},
    },
    render::{
        camera::{Camera, CameraFit, FAR},
        workspace::model::{RISK_RED, RISK_YELLOW},
    },
};

/// Kleinster Radius, auf den „Zeigen“ einpasst (mm) – sonst fährt die Kamera bei einer einzelnen
/// Stütze zu nah heran und der Zusammenhang geht verloren.
const MIN_FIT_RADIUS: f32 = 6.0;
/// Anteil des freien Bereichs (kürzere Seite), den die gezeigte Zone füllt.
pub const ZONE_SHARE: f32 = 1.0 / 3.0;
/// Sind weniger Stichpunkte der Zone frei zu sehen, wird durchscheinend gezeichnet.
pub const SEE_THROUGH_BELOW: f32 = 0.25;
/// Abstand der Stichpunkte für die Sichtprüfung vor der Fläche (mm).
const PROBE_OFFSET: f32 = 0.3;
/// Höchstzahl Stichpunkte für die Sichtprüfung bzw. Dreiecke für die Größe im Bild.
const MAX_PROBES: usize = 24;
const MAX_EXTENT_FACES: usize = 2000;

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

/// Punkte einer gezeigten Zone in Weltlage.
#[derive(Clone, Debug, Default)]
pub struct ZoneSamples {
    /// Ecken ihrer Dreiecke bzw. Kontakt und Landung ihrer Stützen – Größe im Bild
    pub extent: Vec<Vector3<f32>>,
    /// Punkte knapp vor ihren Flächen bzw. an ihren Stützen (in der Luft) – Sichtprüfung
    pub probes: Vec<Vector3<f32>>,
}

/// Punkte der Zone eines „Zeigen“ ([`ZoneSamples`]); leer, wenn es Modell oder Zone nicht gibt.
pub fn zone_samples(project: &Project, focus: &RiskFocus) -> ZoneSamples {
    let mut out = ZoneSamples::default();
    let Some(model) = project.models.iter().find(|m| m.id == focus.model) else { return out };
    let Some(zone) = model.supports.risks().and_then(|r| r.zones.iter().find(|z| z.id == focus.zone)) else { return out };
    let mesh = &model.mesh;
    let faces: Vec<usize> = zone.faces.iter().map(|&f| f as usize).filter(|&f| f < mesh.face_count()).collect();
    let stride = |n: usize, max: usize| n.div_ceil(max).max(1);
    for &f in faces.iter().step_by(stride(faces.len(), MAX_EXTENT_FACES)) {
        out.extent.extend(mesh.face_verts(f));
    }
    for &f in faces.iter().step_by(stride(faces.len(), MAX_PROBES)) {
        let v = mesh.face_verts(f);
        let n = mesh.transform_normal(&mesh.normal(f)).try_normalize(1e-9).unwrap_or_else(Vector3::zeros);
        out.probes.push((v[0] + v[1] + v[2]) / 3.0 + n * PROBE_OFFSET);
    }
    let supports: Vec<_> = zone.supports.iter().filter_map(|&id| model.supports.get(SupportId(id))).collect();
    for (i, s) in supports.iter().enumerate() {
        let [contact, tip, landing] = s.points;
        out.extent.extend([contact, landing]);
        if i % stride(supports.len(), MAX_PROBES) == 0 {
            out.probes.push((tip + landing) * 0.5);
        }
    }
    out
}

/// Mitte und Radius der Zone quer zur Blickrichtung `dir` (Einheitsvektor): so groß erscheint
/// sie im Bild. Ohne Punkte die Kugel um die Hülle.
pub fn extent_in_view(zone: &ZoneWorld, points: &[Vector3<f32>], dir: Vector3<f32>) -> (Vector3<f32>, f32) {
    if points.is_empty() {
        return (zone.center, zone.radius);
    }
    let (lo, hi) = points.iter().fold((points[0], points[0]), |(lo, hi), p| (lo.inf(p), hi.sup(p)));
    let center = (lo + hi) * 0.5;
    let r = points
        .iter()
        .map(|p| {
            let d = p - center;
            (d - dir * d.dot(&dir)).norm()
        })
        .fold(supportgen::risk::MIN_RADIUS_MM * 0.5, f32::max);
    (center, r)
}

/// Kamera für „Zeigen“: Blick aus der Richtung der Zone (`view_dir`; ältere Karten: aktuelle
/// Richtung), Zone mittig im freien Bereich `free` (normierte Koordinaten der Ansicht) und etwa
/// [`ZONE_SHARE`] seiner kürzeren Seite groß. `None`, wenn es (noch) nicht geht.
pub fn zone_camera(
    camera: &Camera,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    zone: &ZoneWorld,
    samples: &ZoneSamples,
) -> Option<Camera> {
    let mut target = camera.clone();
    if let Some(angle) = zone.view.and_then(|v| camera.angle_for(v)) {
        target.angle = angle;
    }
    let dir = target.position(1.0).normalize();
    let (center, r) = extent_in_view(zone, &samples.extent, dir);
    // Kugel für `fit_sphere`, in deren Abstand die Zone [`ZONE_SHARE`] des Bereichs einnimmt:
    // parallel linear; perspektivisch füllt die Kugel den Bereich mit ihrem Umriss (Abstand
    // R·√(1+tan²)/tan), die Zone erscheint in diesem Abstand also um √(1+tan²) kleiner
    let fit = match projection {
        Projection::Orthographic => r / ZONE_SHARE,
        Projection::Perspective => {
            let half = (free[1] - free[0]) / 2.0;
            let t = (camera.fov / 2.0).tan();
            let tan = (half.y * t).min(half.x * aspect * t);
            r / ZONE_SHARE / (1.0 + tan * tan).sqrt()
        }
    };
    let fit = if fit.is_finite() { fit.max(MIN_FIT_RADIUS) } else { MIN_FIT_RADIUS };
    target.fit_sphere(projection, aspect, center, fit, free).then_some(target)
}

/// Kamera gleitet zur Zone ([`zone_camera`]); liefert die Zielkamera.
#[allow(clippy::too_many_arguments)]
pub fn glide_to_zone(
    camera: &Camera,
    fit: &mut CameraFit,
    projection: Projection,
    aspect: f32,
    free: [Vector2<f32>; 2],
    zone: &ZoneWorld,
    samples: &ZoneSamples,
    now: Instant,
) -> Option<Camera> {
    let target = zone_camera(camera, projection, aspect, free, zone, samples)?;
    fit.glide_view(camera, target.target, target.distance, target.angle, now);
    Some(target)
}

/// Anteil der Stichpunkte `probes`, die von `camera` aus frei zu sehen sind (Strahl zur Kamera
/// trifft kein sichtbares Modell). `None` ohne Stichpunkte oder ohne fertige Beschleunigungs-
/// struktur (BVH) – dann ist nichts bekannt.
pub fn visible_share(project: &Project, camera: &Camera, projection: Projection, probes: &[Vector3<f32>]) -> Option<f32> {
    let models: Vec<_> = project.models.iter().filter(|m| !m.hidden).filter_map(|m| Some((m, m.bvh.as_ref()?))).collect();
    if probes.is_empty() || models.is_empty() {
        return None;
    }
    let toward = camera.position(1.0).normalize();
    let eye = camera.target + camera.position(camera.distance);
    let free = probes
        .iter()
        .filter(|&&p| {
            let to = match projection {
                Projection::Perspective => eye,
                Projection::Orthographic => p + toward * (FAR / 2.0),
            };
            !models.iter().any(|(m, bvh)| bvh.intersect_segment(&m.mesh, p, to).is_some())
        })
        .count();
    Some(free as f32 / probes.len() as f32)
}

/// Durchscheinend zeichnen? Fast nichts der Zone ist von `camera` aus zu sehen.
pub fn needs_see_through(project: &Project, camera: &Camera, projection: Projection, samples: &ZoneSamples) -> bool {
    visible_share(project, camera, projection, &samples.probes).is_some_and(|s| s < SEE_THROUGH_BELOW)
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
            let samples = zone_samples(&app.project, &focus);
            if let Some(target) = glide_to_zone(&app.camera, &mut app.state.camera_fit, projection, aspect, free, &zone, &samples, now) {
                focus.see_through = needs_see_through(&app.project, &target, projection, &samples);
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
        model_project(testmodels::cup(), [0.0; 3])
    }

    /// Modell `tm` in Lage `rot_deg` (Grad, wie die Lage-Anzeige) mit Stützen, Risikokarte und
    /// BVH (für die Sichtprüfung) wie nach „Stützen generieren“.
    pub(crate) fn model_project(tm: meshkit::Mesh, rot_deg: [f32; 3]) -> (Project, ModelId) {
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_rotation(&platform, Vector3::from(rot_deg.map(f32::to_radians)));
        model.set_position(&platform, Vector3::new(30.0, -20.0, 0.0));
        model.align_to_bed();
        let bvh = slicer::geometry::partitioning::Bvh::build(model.mesh.inner(), common::progress::Progress::new());
        model.bvh = Some(std::sync::Arc::new(bvh));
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

    /// Bildschirmrechteck (Pixel) der Punkte `pts` mit Kamera `cam` im Bild `rect`.
    fn screen_box(cam: &Camera, projection: Projection, rect: Rect, pts: &[Vector3<f32>]) -> Rect {
        let vp = cam.view_projection_matrix(projection, rect.aspect_ratio());
        let mut b = Rect::NOTHING;
        for p in pts {
            b.extend_with(super::project(&vp, rect, *p).expect("vor der Kamera"));
        }
        b
    }

    /// „Zeigen“ setzt ein Kamera-Ziel: Mitte der Zone in der Bildmitte des freien Bereichs, die
    /// Zone ganz im Bild und etwa ⅓ so groß wie seine kürzere Seite; Puls 2 s.
    #[test]
    fn show_zone_targets_the_zone() {
        let (project, id) = cup_project();
        let mut state = UiState::default();
        state.risks_hidden = true;
        let zone_id = project.models[0].supports.risks().unwrap().zones[0].id;
        show_zone(&mut state, id, zone_id);
        assert!(!state.risks_hidden, "Zeigen schaltet das Overlay ein");
        let focus = state.risk_focus.unwrap();
        assert!(focus.glide && focus.pulse(focus.at).is_some() && !focus.see_through);
        assert!(focus.pulse(focus.at + RiskFocus::PULSE).is_none(), "Puls endet nach 2 s");
        let zone = focus_target(&project, &focus).expect("Zone in Weltlage");
        let samples = zone_samples(&project, &focus);
        assert!(!samples.extent.is_empty() && !samples.probes.is_empty());

        let now = Instant::now();
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 1000.0));
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let camera = Camera::default();
            let mut fit = CameraFit::default();
            let target = glide_to_zone(&camera, &mut fit, projection, 1.5, free, &zone, &samples, now).expect("Ziel");
            let mut cam = camera.clone();
            fit.step(&mut cam, now + std::time::Duration::from_secs(10));
            assert_eq!(cam.key(), target.key(), "Gleiten endet am Ziel (samt Blickwinkel)");
            let b = screen_box(&cam, projection, rect, &samples.extent);
            assert!(rect.contains_rect(b), "{}: Zone {b:?} nicht ganz im Bild", projection.name());
            assert!((b.center() - rect.center()).length() < 0.1 * rect.height(), "{}: Zone nicht mittig {b:?}", projection.name());
            let share = b.width().max(b.height()) / rect.height();
            assert!((0.25..=0.45).contains(&share), "{}: Zone füllt {share} statt ≈ ⅓", projection.name());
        }
        // Anker liegt in der Zone
        assert!((zone.anchor - zone.center).norm() <= zone.radius + 1e-3);
    }

    /// P9a (Befund cup.stl, Lage [180, −45, 180]): „Zeigen“ bei der Harzfalle blickt in die
    /// Öffnung des Bechers, die Zone füllt etwa ⅓ des Bildes und ist zu sehen – kein
    /// Durchscheinen. Auch aus einer Kamera, die anfangs von hinten unten schaut.
    #[test]
    fn show_resin_trap_looks_into_the_opening() {
        let rot = [180.0, -45.0, 180.0];
        let (project, id) = model_project(testmodels::cup(), rot);
        let map = project.models[0].supports.risks().unwrap();
        let trap = map.zones.iter().find(|z| z.kind == supportgen::RiskKind::ResinTrap).expect("Harzfalle");
        assert_eq!(trap.level, Level::Red);
        let focus = RiskFocus::new(id, trap.id);
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        // Öffnung des Bechers in der Welt: Achse +Z des Modells, gedreht wie das Modell
        let r = rot.map(f32::to_radians);
        let opening = nalgebra::Rotation3::from_euler_angles(r[0], r[1], r[2]) * Vector3::z();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 1000.0));
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        let mut behind = Camera::default();
        behind.angle = Vector2::new(1.2, -0.6);
        for start in [Camera::default(), behind] {
            for projection in [Projection::Perspective, Projection::Orthographic] {
                let cam = zone_camera(&start, projection, 1.5, free, &zone, &samples).expect("Ziel");
                let forward = -cam.position(1.0).normalize();
                assert!(forward.dot(&opening) < -0.8, "{}: Blick {forward:?} nicht in die Öffnung {opening:?}", projection.name());
                let b = screen_box(&cam, projection, rect, &samples.extent);
                let share = b.width().max(b.height()) / rect.height();
                assert!((0.25..=0.45).contains(&share), "{}: Zone füllt {share} statt ≈ ⅓", projection.name());
                let seen = visible_share(&project, &cam, projection, &samples.probes).expect("Sichtprüfung");
                assert!(seen >= 0.5, "{}: nur {seen} der Harzfalle zu sehen", projection.name());
                assert!(!needs_see_through(&project, &cam, projection, &samples));
            }
        }
    }

    /// P9a: Ist die Zone von nirgends zu sehen (geschlossener Hohlraum der Hohlkugel), wird
    /// durchscheinend gezeichnet; ohne BVH ist nichts bekannt (kein Durchscheinen).
    #[test]
    fn hidden_zone_is_seen_through() {
        let (mut project, id) = model_project(testmodels::hollow_sphere(), [0.0; 3]);
        let map = project.models[0].supports.risks().unwrap();
        let void = map.zones.iter().find(|z| z.kind == supportgen::RiskKind::ClosedVoid).expect("Hohlraum");
        let focus = RiskFocus::new(id, void.id);
        let zone = focus_target(&project, &focus).unwrap();
        let samples = zone_samples(&project, &focus);
        let free = [Vector2::new(-1.0, -1.0), Vector2::new(1.0, 1.0)];
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let cam = zone_camera(&Camera::default(), projection, 1.5, free, &zone, &samples).unwrap();
            assert_eq!(visible_share(&project, &cam, projection, &samples.probes), Some(0.0));
            assert!(needs_see_through(&project, &cam, projection, &samples), "{}: Transparenz-Flag", projection.name());
        }
        project.models[0].bvh = None;
        let cam = zone_camera(&Camera::default(), Projection::Perspective, 1.5, free, &zone, &samples).unwrap();
        assert!(!needs_see_through(&project, &cam, Projection::Perspective, &samples));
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
