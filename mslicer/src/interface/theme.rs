//! mslicer-ai: Farbschema im Stil moderner CAD/Slicer (SolidCraft, Bambu Studio):
//! Schiefergrau statt Schwarz, Blau als Akzent, weichere Rundungen und etwas mehr Luft.
//! Alle Farben an einer Stelle, damit der Fork-Diff in den übrigen Dateien minimal bleibt.

use egui::{
    Color32, Context, CornerRadius, Mesh, Painter, Rect, Shadow, Stroke, Theme, Visuals, pos2,
    style::{Selection, WidgetVisuals, Widgets},
};
use nalgebra::Vector3;

/// Akzentfarbe (Auswahl, aktive Elemente).
pub const ACCENT: Color32 = Color32::from_rgb(0, 112, 201); // #0070c9 (Entwurf)

struct Palette {
    panel: Color32,
    window: Color32,
    extreme: Color32,
    faint: Color32,
    widget: Color32,
    widget_hover: Color32,
    widget_active: Color32,
    border: Color32,
    text: Color32,
    text_strong: Color32,
    text_weak: Color32,
}

const DARK: Palette = Palette {
    panel: Color32::from_rgb(35, 38, 45),
    window: Color32::from_rgb(42, 46, 54),
    extreme: Color32::from_rgb(27, 30, 35),
    faint: Color32::from_rgb(40, 44, 52),
    widget: Color32::from_rgb(52, 57, 67),
    widget_hover: Color32::from_rgb(62, 68, 80),
    widget_active: Color32::from_rgb(72, 80, 95),
    border: Color32::from_rgb(58, 63, 74),
    text: Color32::from_rgb(208, 213, 222),
    text_strong: Color32::from_rgb(240, 243, 248),
    text_weak: Color32::from_rgb(140, 147, 160),
};

const LIGHT: Palette = Palette {
    panel: Color32::from_rgb(240, 242, 246),
    window: Color32::from_rgb(250, 251, 253),
    extreme: Color32::from_rgb(255, 255, 255),
    faint: Color32::from_rgb(232, 235, 240),
    widget: Color32::from_rgb(222, 226, 233),
    widget_hover: Color32::from_rgb(210, 216, 225),
    widget_active: Color32::from_rgb(196, 204, 216),
    border: Color32::from_rgb(205, 210, 218),
    text: Color32::from_rgb(45, 50, 60),
    text_strong: Color32::from_rgb(15, 18, 24),
    text_weak: Color32::from_rgb(110, 118, 130),
};

fn widget(bg: Color32, border: Color32, fg: Color32, radius: u8) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0_f32, border),
        corner_radius: CornerRadius::same(radius),
        fg_stroke: Stroke::new(1.0_f32, fg),
        expansion: 0.0,
    }
}

pub fn visuals(theme: Theme) -> Visuals {
    let (base, p) = match theme {
        Theme::Dark => (Visuals::dark(), &DARK),
        Theme::Light => (Visuals::light(), &LIGHT),
    };
    Visuals {
        collapsing_header_frame: true,
        panel_fill: p.panel,
        window_fill: p.window,
        extreme_bg_color: p.extreme,
        faint_bg_color: p.faint,
        code_bg_color: p.extreme,
        window_stroke: Stroke::new(1.0_f32, p.border),
        window_corner_radius: CornerRadius::same(8),
        menu_corner_radius: CornerRadius::same(6),
        window_shadow: Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(90),
        },
        popup_shadow: Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(80),
        },
        hyperlink_color: ACCENT,
        selection: Selection {
            bg_fill: ACCENT.gamma_multiply(0.55),
            stroke: Stroke::new(1.0_f32, ACCENT),
        },
        widgets: Widgets {
            noninteractive: widget(p.panel, p.border, p.text, 4),
            inactive: widget(p.widget, p.widget, p.text, 5),
            hovered: widget(p.widget_hover, p.border, p.text_strong, 5),
            active: widget(p.widget_active, ACCENT, p.text_strong, 5),
            open: widget(p.widget_hover, p.border, p.text_strong, 5),
        },
        weak_text_color: Some(p.text_weak),
        ..base
    }
}

/// Visuals + etwas großzügigere Abstände; pro Frame aufgerufen (billig).
pub fn apply(ctx: &Context, theme: Theme) {
    ctx.set_visuals(visuals(theme));
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.spacing.interact_size.y = 22.0;
        s.spacing.window_margin = egui::Margin::same(10);
        s.spacing.menu_margin = egui::Margin::same(8);
    });
}

/// Hintergrund des 3D-Arbeitsbereichs: vertikaler Verlauf statt Schwarz.
pub fn paint_viewport_background(painter: &Painter, rect: Rect, theme: Theme) {
    let (top, bottom) = match theme {
        Theme::Dark => (Color32::from_rgb(58, 63, 73), Color32::from_rgb(30, 33, 39)),
        Theme::Light => (Color32::from_rgb(236, 239, 244), Color32::from_rgb(200, 206, 215)),
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(pos2(rect.right(), rect.bottom()), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

/// Druckplatte als eigene Fläche unter der 3D-Szene (die Szene wird transparent darüber gerendert).
/// `vp`: View-Projection-Matrix der Kamera, `plate`: Plattformgröße X/Y in mm.
pub fn paint_build_plate(painter: &Painter, rect: Rect, vp: &nalgebra::Matrix4<f32>, plate: [f32; 2], theme: Theme) {
    let (hx, hy) = (plate[0] / 2.0, plate[1] / 2.0);
    let mut pts = Vec::with_capacity(4);
    for (x, y) in [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)] {
        let c = vp * nalgebra::Vector4::new(x, y, 0.0, 1.0);
        if c.w <= 1e-4 {
            return; // Ecke hinter der Kamera – lieber nichts zeichnen als Unsinn
        }
        let ndc = c.xy() / c.w;
        pts.push(pos2(
            rect.min.x + (ndc.x * 0.5 + 0.5) * rect.width(),
            rect.min.y + (0.5 - ndc.y * 0.5) * rect.height(),
        ));
    }
    let (fill, edge) = match theme {
        Theme::Dark => (Color32::from_rgb(74, 81, 94), Color32::from_rgb(140, 150, 168)),
        Theme::Light => (Color32::from_rgb(214, 219, 228), Color32::from_rgb(120, 130, 148)),
    };
    painter.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
    pts.push(pts[0]);
    painter.add(egui::Shape::line(pts, Stroke::new(1.5_f32, edge)));
}

/// Farbe der Bauraum-Linien und des Plattformgitters (linear RGB).
pub fn build_plate_line(theme: Theme) -> Vector3<f32> {
    match theme {
        Theme::Dark => Vector3::new(0.30, 0.34, 0.40),
        Theme::Light => Vector3::new(0.55, 0.58, 0.64),
    }
}

/// Achsen-Gizmo oben rechts im Arbeitsbereich (ersetzt die 3D-Pfeile):
/// beschriftete Farbkreise für +X/+Y/+Z, dezente Kreise für die Gegenrichtungen.
/// Klick auf einen Kreis dreht die Ansicht entlang dieser Achse.
pub fn axis_gizmo(ui: &egui::Ui, camera: &mut crate::render::camera::Camera, viewport: Rect, size: f32, theme: Theme) {
    use std::f32::consts::FRAC_PI_2;
    if size <= 0.0 {
        return;
    }
    let pad = 10.0;
    let rect = Rect::from_min_size(
        pos2(viewport.max.x - size - pad, viewport.min.y + pad),
        egui::vec2(size, size),
    );
    let center = rect.center();
    let radius = size / 2.0;
    let painter = ui.painter_at(rect.expand(2.0));

    let (bg, ring, label) = match theme {
        Theme::Dark => (Color32::from_rgba_unmultiplied(30, 33, 40, 150), Color32::from_rgba_unmultiplied(255, 255, 255, 28), Color32::WHITE),
        Theme::Light => (Color32::from_rgba_unmultiplied(255, 255, 255, 170), Color32::from_rgba_unmultiplied(0, 0, 0, 30), Color32::WHITE),
    };

    // Kamerabasis
    let eye = camera.position(1.0).normalize();
    let forward = -eye;
    let up_hint = camera.up();
    let right = forward.cross(&up_hint).normalize();
    let up = right.cross(&forward);

    let response = ui.interact(rect, ui.id().with("axis_gizmo"), egui::Sense::click());
    let hovered = response.hover_pos();
    if response.hovered() {
        painter.circle_filled(center, radius, bg.gamma_multiply(1.4));
    } else {
        painter.circle_filled(center, radius, bg);
    }
    painter.circle_stroke(center, radius, Stroke::new(1.0_f32, ring));

    let axes = [
        (Vector3::x(), "X", Color32::from_rgb(226, 76, 76)),
        (Vector3::y(), "Y", Color32::from_rgb(108, 186, 72)),
        (Vector3::z(), "Z", Color32::from_rgb(70, 128, 236)),
    ];
    let len = radius * 0.62;
    let knob = (radius * 0.17).clamp(6.0, 11.0);
    // (Tiefe, Punkt, Farbe, Beschriftung, Richtung)
    let mut items = Vec::new();
    for (axis, name, color) in axes {
        for sign in [1.0f32, -1.0] {
            let a = axis * sign;
            let p = center + egui::vec2(a.dot(&right), -a.dot(&up)) * len;
            items.push((a.dot(&eye), p, color, (sign > 0.0).then_some(name), a));
        }
    }
    items.sort_by(|a, b| a.0.total_cmp(&b.0)); // hinten zuerst

    let mut clicked_axis = None;
    for (_, p, color, name, dir) in &items {
        let hot = hovered.is_some_and(|h| h.distance(*p) <= knob + 2.0);
        if response.clicked() && hot {
            clicked_axis = Some(*dir);
        }
        match name {
            Some(n) => {
                painter.line_segment([center, *p], Stroke::new(2.0_f32, *color));
                let fill = if hot { color.gamma_multiply(1.25) } else { *color };
                painter.circle_filled(*p, knob, fill);
                painter.text(*p, egui::Align2::CENTER_CENTER, *n, egui::FontId::proportional(knob * 1.15), label);
            }
            None => {
                painter.circle_filled(*p, knob * 0.62, color.gamma_multiply(if hot { 0.8 } else { 0.35 }));
                painter.circle_stroke(*p, knob * 0.62, Stroke::new(1.2_f32, *color));
            }
        }
    }

    if let Some(dir) = clicked_axis {
        // Kamera auf die angeklickte Achsseite setzen (Blick zum Ziel)
        let elev_limit = FRAC_PI_2 - 1e-3;
        if dir.z.abs() > 0.5 {
            camera.angle.y = elev_limit * dir.z.signum();
        } else {
            camera.angle.x = dir.y.atan2(dir.x);
            camera.angle.y = 0.0;
        }
    }
    if response.hovered() {
        response.on_hover_text(crate::i18n::tr("Click an axis to view along it."));
    }
}
