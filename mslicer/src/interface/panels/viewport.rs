use std::time::{Duration, Instant};

use egui::{
    Align2, Area, Button, Color32, Context, Frame, Id, Order, Painter, PointerButton, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, Theme, Ui, Vec2, Widget, pos2, vec2,
};
use egui_phosphor::regular::{INFO, MAGNIFYING_GLASS};
use egui_wgpu::Callback;
use nalgebra::{Matrix4, Rotation3, Vector2, Vector3};
use slicer::geometry::bounds::Bounds2D;

use crate::{
    core::{
        App,
        project::model::Model,
        state::{AutoFit, GeometryHit, Tool, WorkspaceHover},
    },
    interface::{components::grid, panels::supports::manual_support_placement},
    render::{
        interface::basis::BasisRenderCallback,
        workspace::{WorkspaceRenderCallback, model::pick::pick_selection},
    },
    task::BuildAccelerationStructures,
};

/// Zeit nach „Alles anzeigen“, in der Änderungen der Ansicht bzw. Hülle erneut einpassen.
const AUTO_FIT_WINDOW: Duration = Duration::from_millis(1500);

/// Hülle für „Alles anzeigen“ auf 0,01 mm (Vergleich mit dem letzten Einpassen).
fn fit_key(app: &App) -> [i64; 6] {
    let b = crate::interface::ribbon::fit_bounds(app);
    if b.is_empty() {
        return [0; 6];
    }
    crate::system::live::bounds_key(&b)
}

const CANT_SUPPORT: &str =
    "Supports can't yet be placed. Click to initialize acceleration structures.";
const TOGGLE_HOVER_TIP: &str = "Toggle hover overlay.\nShift click to toggle detailed view.";

pub fn ui(app: &mut App, ui: &mut Ui, ctx: &Context) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());

    // mslicer-ai: „Alles anzeigen“ erst mit gültiger Größe der Ansicht (im ersten Frame ist die
    // gemerkte Größe noch 0 – das ergab unendlichen Abstand und eine leere Szene)
    // Kurz danach erneut einpassen, wenn sich die Ansicht (Chat-Leiste, Fenster) oder die Hülle
    // (Lage-Vorschau, Lagewechsel) noch ändert. Automatisches Einpassen nie, solange der Nutzer
    // die Kamera bewegt oder in den letzten 3 s bewegt hat; die Kamera gleitet statt zu springen.
    let now = Instant::now();
    app.state.camera_fit.observe(&app.camera, now);
    let user_recent = app.state.camera_fit.user_recent(now);
    // ORSA (K1-1): Dialog rechts (Kalibrier-Testkörper, Tankreinigung) – Platte links daneben
    // einpassen, danach zurück (vor „Alles anzeigen“: Einfügen rahmt die neuen Teile ein)
    crate::interface::popup::dialog_view(app, ctx, rect, now);
    let basis = fit_key(app);
    let refit = match app.state.auto_fit {
        Some(fit) if user_recent || fit.at.elapsed() > AUTO_FIT_WINDOW => {
            app.state.auto_fit = None;
            // ORSA: Einrahmen der eben geöffneten Modelle ist vorbei
            app.state.fit_focus.clear();
            false
        }
        Some(fit) => fit.rect != rect || fit.bounds != basis,
        None => false,
    };
    if app.state.pending_view_all && user_recent && !app.state.view_all_manual {
        app.state.pending_view_all = false;
        app.state.fit_focus.clear();
    }
    if app.state.pending_view_all || refit {
        let before = app.camera.clone();
        if crate::interface::ribbon::fit_view(app, rect) {
            let (target, distance) = (app.camera.target, app.camera.distance);
            app.camera = before;
            app.state.camera_fit.glide_to(&app.camera, target, distance, now);
            let at = match (app.state.pending_view_all, app.state.auto_fit) {
                (false, Some(fit)) => fit.at,
                _ => now,
            };
            app.state.pending_view_all = false;
            app.state.view_all_manual = false;
            app.state.auto_fit = Some(AutoFit { at, rect, bounds: basis });
        }
    }
    // ORSA: „Zeigen“ einer Risiko-Zone – Kamera gleitet hin, Zone pulsiert
    crate::interface::risk_overlay::update(app, ctx, rect, now);
    crate::interface::holes::update(app, ctx, rect, now);
    if app.state.camera_fit.step(&mut app.camera, now) {
        ctx.request_repaint();
    }
    if !app.camera.distance.is_finite() || !app.camera.target.iter().all(|x| x.is_finite()) {
        app.camera = Default::default();
    }
    let aspect = rect.width() / rect.height();
    let px = ui.input(|i| i.pointer.latest_pos()).unwrap_or_default();
    let uv = (px - rect.min) / rect.size();

    let shift_down = ui.input(|i| i.modifiers.shift);
    if shift_down
        && response.drag_started_by(PointerButton::Primary)
        && app.state.select_start.is_none()
    {
        app.state.select_start = Some(uv);
    }

    if !response.dragged_by(PointerButton::Primary)
        && let Some(start) = app.state.select_start.take()
    {
        let bounds = Bounds2D::<f32>::new_containing(&[
            Vector2::new(start.x, start.y),
            Vector2::new(uv.x, uv.y),
        ]);
        pick_selection(app, bounds);
    }

    let dragging_area = app.state.select_start.is_some();
    // ORSA (L3): Zug an einem Loch bewegt das Loch, nicht die Kamera
    let hole_vp = app.camera.view_projection_matrix(app.config.render.projection, aspect);
    let hole_drag = !dragging_area && crate::interface::holes::viewport_drag(app, &response, ui, rect, &hole_vp);
    let camera_moved = !dragging_area && !hole_drag && app.camera.handle_movement(&response, ui);

    let focused = ui.input(|i| i.focused);
    let mut is_moving = app.spacenav().handle_movement(focused);
    // mslicer-ai: auch Halten beim Ziehen zählt als Bewegung (bricht Gleiten ab, sperrt Einpassen)
    if camera_moved || is_moving || (response.dragged() && !dragging_area) {
        app.state.camera_fit.user_moved(Instant::now());
    }
    if is_moving {
        app.state.move_timeout = ((0.025 / app.fps.avg_frame_time(None)).round() as u32).min(60);
    } else if app.state.move_timeout > 0 {
        app.state.move_timeout -= 1;
        is_moving = true;
    }
    is_moving |= response.dragged() && !dragging_area && !hole_drag;
    app.state.workspace = WorkspaceHover::new(is_moving, aspect, uv);
    crate::interface::holes::viewport_hover(app, &response, rect);

    if app.state.tool == Tool::Support {
        manual_support_placement(app, false)
    } else {
        app.state.support_preview = None;
    }

    // mslicer-ai: im Sichtflächen-Modus markieren Klicks Flächen (Kamera bleibt)
    crate::interface::face_pick::hover(app);
    let hole_click = response.clicked()
        && !is_moving
        && app.state.face_pick.is_none()
        && response.interact_pointer_pos().is_some_and(|p| crate::interface::holes::viewport_click(app, p, rect, &hole_vp));
    if response.clicked() && !is_moving && app.state.face_pick.is_some() {
        crate::interface::face_pick::click(app);
    } else if response.clicked() && !is_moving && !hole_click {
        match app.state.tool {
            Tool::Select => {
                if let Some(hover) = app.state.hovered_geometry {
                    let shift = ui.input(|x| x.modifiers.shift);
                    if !hover.support {
                        app.state.selected.model_clicked(hover.model, shift);
                    }
                }
            }
            Tool::Support => {
                manual_support_placement(app, true);

                if let Some(hover) = app.state.hovered_geometry
                    && let Some(model) = app.project.model(hover.model)
                    && let Some(support) = model.supports.support_for_face(hover.face)
                {
                    (app.state.selected_supports).support_clicked(model.id, support);
                }

                if let Some(hover) = app.state.hovered_geometry
                    && let Some(model) = app.project.model(hover.model)
                    && !model.has_acceleration_structures()
                {
                    app.tasks.add(BuildAccelerationStructures::new(model));
                }
            }
            Tool::Orient => {
                let platform = app.project.slice_config.platform_size;
                if let Some(hover) = app.state.hovered_geometry
                    && let Some(model) = app.project.model(hover.model)
                {
                    let rotation = hover_rotation(model, hover.face as usize);

                    let center = model.bounds.center();
                    model.set_rotation(&platform, rotation);
                    model.set_bounds_center(&platform, center);
                    model.align_to_bed();
                }
            }
            // ORSA (L3): erledigt `holes::viewport_click`
            Tool::Hole => {}
        }
    }

    let painter = ui.painter();
    crate::interface::theme::paint_viewport_background(painter, rect, app.state.theme());
    let plate = app.project.slice_config.platform_size.map(|x| x.raw());
    let vp = app.camera.view_projection_matrix(app.config.render.projection, aspect);
    crate::interface::theme::paint_build_plate(painter, rect, &vp, [plate.x, plate.y], app.state.theme());
    crate::interface::calibration::paint_zones(app, painter, rect, &vp, ui.ctx().cumulative_pass_nr());

    let scale_factor = ui.ctx().pixels_per_point();
    let size = (Vector2::new(rect.width(), rect.height()) * scale_factor).map(|x| x.round() as u32);
    let callback = app.get_workspace_render_callback(size);
    painter.add(Callback::new_paint_callback(rect, callback));
    crate::interface::scene_hints::markers(app, painter, rect, &vp, response.hover_pos());
    crate::interface::risk_overlay::pulse_ring(app, painter, rect, &vp);
    crate::interface::holes::paint(app, painter, rect, &vp);

    paint_area_selection(painter, app, &rect, px);
    let gizmo = app.config.render.basis_size;
    crate::interface::theme::axis_gizmo(ui, &mut app.camera, rect, gizmo, app.state.theme());
    if app.state.face_pick.is_some() {
        crate::interface::face_pick::overlay(app, ctx, rect);
    } else {
        tool_keys_and_hint(app, ui, &rect);
    }
    crate::interface::risk_overlay::legend(app, ctx, rect);
    crate::interface::cards::ui(app, ctx, rect, true);
    crate::interface::scene_hints::orient_preview(app, ctx, ui, rect, &vp);
    crate::interface::holes::fallback_bar(app, ctx, rect);

    // Can't just use `response.contains_pointer()` since the hover overlay can
    // take focus away from the viewport.
    // mslicer-ai: im Sichtflächen-Modus keine Tooltips (verdecken die Klickstelle)
    if app.state.select_start.is_none()
        && app.state.face_pick.is_none()
        && let Some(hover) = app.state.hovered_geometry
        && response.rect.contains(px)
        && ctx.layer_id_at(px) == Some(ui.layer_id())
    {
        paint_hover_overlay(ui, app, hover, px);
    }
}

fn paint_area_selection(painter: &Painter, app: &mut App, rect: &Rect, px: Pos2) {
    if let Some(start) = app.state.select_start {
        let start = start * rect.size() + rect.min.to_vec2();
        let rect = Rect::from_two_pos(start.to_pos2(), px);

        let stroke = Stroke::new(2_f32, Color32::LIGHT_BLUE);
        let fill = Color32::LIGHT_BLUE.lerp_to_gamma(Color32::TRANSPARENT, 0.9);

        painter.rect_filled(rect, 4.0, fill);
        painter.rect_stroke(rect, 4.0, stroke, StrokeKind::Middle);
    }
}

/// mslicer-ai: Modi ohne schwebende Leiste. Tasten 1–3 wählen den Modus, Esc kehrt zur Auswahl
/// zurück; ein aktiver Modus zeigt unten einen kurzen Hinweis. Die Modi selbst stehen im Menüband.
fn tool_keys_and_hint(app: &mut App, ui: &Ui, rect: &Rect) {
    for tool in Tool::ALL {
        if app.config.keybinds.consume(ui.ctx(), tool.keybind()) {
            app.state.tool = tool;
        }
    }
    if app.state.tool != Tool::Select && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.state.tool = Tool::Select;
    }

    let hint = match app.state.tool {
        Tool::Select => return,
        Tool::Orient => tr!("Click a face to place it on the build plate · Esc ends"),
        Tool::Support => tr!("Click the model to place a support · Esc ends"),
        Tool::Hole => tr!("Click the model to place a hole · drag a hole to move it · Esc ends"),
    };
    let painter = ui.painter_at(*rect);
    let font = egui::FontId::proportional(13.0);
    let galley = painter.layout_no_wrap(hint.to_owned(), font, Color32::WHITE);
    let pad = vec2(14.0, 8.0);
    let size = galley.size() + pad * 2.0;
    let pos = pos2(rect.center().x - size.x / 2.0, rect.bottom() - size.y - 16.0);
    let bg = Rect::from_min_size(pos, size);
    painter.rect_filled(bg, 4.0, Color32::from_rgba_unmultiplied(22, 27, 33, 220));
    painter.rect_stroke(bg, 4.0, Stroke::new(1.0_f32, crate::interface::theme::ACCENT), StrokeKind::Inside);
    painter.galley(pos + pad, galley, Color32::WHITE);
}

#[allow(dead_code)]
fn paint_toolbar(app: &mut App, ctx: &Context, rect: &Rect) {
    Area::new(Id::new("toolbar"))
        .anchor(Align2::LEFT_TOP, Vec2::splat(10.0))
        .constrain_to(*rect)
        .show(ctx, |ui| {
            Frame::new()
                .inner_margin(Vec2::splat(8.0))
                .corner_radius(ui.visuals().menu_corner_radius)
                .fill(Color32::BLACK.lerp_to_gamma(Color32::TRANSPARENT, 0.25))
                .show(ui, |ui| {
                    let button = |icon: &str| {
                        Button::new(RichText::new(icon).size(20.0)).min_size(Vec2::splat(30.0))
                    };

                    for (i, tool) in Tool::ALL.into_iter().enumerate() {
                        let button = (button(tool.icon()).selected(tool == app.state.tool).ui(ui))
                            .on_hover_text(format!("{}\nShortcut: {}", tool.name(), i + 1));

                        let shortcut = app.config.keybinds.consume(ui.ctx(), tool.keybind());
                        (button.clicked() || shortcut).then(|| app.state.tool = tool);
                    }

                    ui.separator();
                    let hover_overlay = &mut app.config.ui.hover_overlay;
                    let hover_detail = &mut app.config.ui.hover_overlay_detail;

                    let icon = [INFO, MAGNIFYING_GLASS][*hover_detail as usize];
                    *[hover_overlay, hover_detail][ui.input(|i| i.modifiers.shift) as usize] ^=
                        (button(icon).selected(*hover_overlay).ui(ui))
                            .on_hover_text(crate::i18n::tr(TOGGLE_HOVER_TIP))
                            .clicked();
                })
        });
}

#[allow(dead_code)]
fn paint_basis_vectors(painter: &Painter, app: &mut App, rect: &Rect) {
    let size = app.config.render.basis_size;
    if size == 0.0 {
        return;
    }

    let pad = 4.0;
    let color = |r, g, b, a| Color32::from_rgba_unmultiplied(r, g, b, a);
    let (color_bg, color_edge) = match app.state.theme() {
        Theme::Dark => (color(255, 255, 255, 40), color(255, 255, 255, 180)),
        Theme::Light => (color(0, 0, 0, 40), color(0, 0, 0, 180)),
    };
    let stroke = Stroke::new(1.5_f32, color_edge);

    let rect = Rect::from_min_size(
        pos2(rect.max.x - size - pad, rect.min.y + pad),
        vec2(size, size),
    );
    painter.rect_filled(rect, size / 2.0, color_bg);
    painter.rect_stroke(rect, size / 2.0, stroke, StrokeKind::Outside);

    painter.add(Callback::new_paint_callback(
        rect.expand(-pad),
        BasisRenderCallback {
            camera: app.camera.clone(),
        },
    ));
}

fn paint_hover_overlay(ui: &mut Ui, app: &mut App, hover: GeometryHit, px: Pos2) {
    let p = Vec2::splat(8.0);
    let enabled = app.config.ui.hover_overlay;
    let detail = app.config.ui.hover_overlay_detail;

    let Some(model) = app.project.model(hover.model) else {
        return;
    };

    if !enabled && !(app.state.tool == Tool::Support && !model.has_acceleration_structures()) {
        return;
    }

    Area::new(Id::new("hover_overlay"))
        .order(Order::Tooltip)
        .fixed_pos(px + vec2(p.x, -p.y))
        .pivot(Align2::LEFT_BOTTOM)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            let id = Id::new("toolbar");
            let last_size = ui.data(|d| d.get_temp::<Vec2>(id));

            // kinda jank but better than nothing
            if let Some(last_size) = last_size {
                let rect = Align2::LEFT_BOTTOM.anchor_size(px + vec2(p.x, -p.y), last_size);
                ui.shrink_clip_rect(rect);
            }

            let response = Frame::new()
                .inner_margin(p)
                .corner_radius(ui.visuals().menu_corner_radius)
                .fill(Color32::BLACK.lerp_to_gamma(Color32::TRANSPARENT, 0.25))
                .show(ui, |ui| {
                    ui.style_mut().visuals.override_text_color = Some(Color32::WHITE);
                    ui.set_max_width(300.0);

                    if enabled {
                        grid("overlay").spacing([8.0, 4.0]).show(ui, |ui| {
                            ui.label(tr!("Model"));
                            ui.label(&model.name);
                            ui.end_row();

                            if detail && !hover.support {
                                ui.label(tr!("Face"));
                                let [a, b, c] = model.mesh.face(hover.face as usize);
                                ui.label(format!("{} ({a}, {b}, {c})", hover.face));
                                ui.end_row();

                                ui.label(tr!("Normal"));
                                let normal = model.mesh.normal(hover.face as usize);
                                let transformed_normal = model.mesh.transform_normal(&normal);
                                ui.vertical(|ui| {
                                    ui.label(format_vector(&normal));

                                    if transformed_normal != normal {
                                        ui.horizontal(|ui| {
                                            ui.label(format_vector(&transformed_normal));
                                            ui.label(tr!("(Transformed)"));
                                        });
                                    }
                                });
                                ui.end_row();
                            }

                            if hover.support
                                && let Some(id) = model.supports.support_for_face(hover.face)
                                && let Some(support) = model.supports.get(id)
                            {
                                ui.label(tr!("Support"));
                                ui.label(format!("#{}", id.raw()));
                                ui.end_row();

                                ui.label(tr!("Radius"));
                                ui.label(format!(
                                    "{:.2}mm ({:.2}mm tip)",
                                    support.radius, support.tip_radius
                                ));
                                ui.end_row();

                                ui.label(tr!("Touch Point"));
                                ui.vertical(|ui| {
                                    ui.label(format_vector(&support.points[0]));

                                    if detail {
                                        ui.label(format_vector(&support.points[1]));
                                        ui.label(format_vector(&support.points[2]));
                                    }
                                });
                                ui.end_row();
                            }

                            if app.state.tool == Tool::Orient {
                                ui.label(tr!("Rotation"));
                                let rotation = hover_rotation(model, hover.face as usize)
                                    .map(|x| x.to_degrees());
                                ui.label(format!(
                                    "{:.2}° × {:.2}° × {:.2}°",
                                    rotation.x, rotation.y, rotation.z
                                ));
                                ui.end_row();
                            }
                        });
                    }

                    if app.state.tool == Tool::Support && !model.has_acceleration_structures() {
                        enabled.then(|| ui.add_space(8.0));
                        ui.label(crate::i18n::tr(CANT_SUPPORT));
                    }
                })
                .response;

            ui.memory_mut(|m| m.data.insert_temp(id, response.rect.size()));
        });
}

fn format_vector(normal: &Vector3<f32>) -> String {
    const SIGN: [&str; 2] = ["", "+"];
    format!(
        "‹{}{:.2}, {}{:.2}, {}{:.2}›",
        SIGN[(normal.x > 0.0) as usize],
        normal.x,
        SIGN[(normal.y > 0.0) as usize],
        normal.y,
        SIGN[(normal.z > 0.0) as usize],
        normal.z,
    )
}

impl App {
    pub fn get_workspace_render_callback(
        &mut self,
        viewport: Vector2<u32>,
    ) -> WorkspaceRenderCallback {
        WorkspaceRenderCallback {
            app: self as *mut _,
            viewport,
        }
    }

    pub fn view_projection(&self) -> Matrix4<f32> {
        let aspect = self.state.workspace.aspect;
        self.camera
            .view_projection_matrix(self.config.render.projection, aspect)
    }
}

fn hover_rotation(model: &Model, face: usize) -> Vector3<f32> {
    let normal = model.mesh.normal(face);
    let down = Vector3::new(0.0, 0.0, -1.0);
    let matrix = Rotation3::rotation_between(&normal, &down);

    if let Some(matrix) = matrix {
        let (roll, pitch, yaw) = matrix.euler_angles();
        Vector3::new(roll, pitch, yaw)
    } else {
        Vector3::zeros()
    }
}
