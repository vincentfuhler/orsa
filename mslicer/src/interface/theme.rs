//! mslicer-ai: Farbschema im Stil moderner CAD/Slicer (SolidCraft, Bambu Studio):
//! Schiefergrau statt Schwarz, Blau als Akzent, weichere Rundungen und etwas mehr Luft.
//! Alle Farben an einer Stelle, damit der Fork-Diff in den übrigen Dateien minimal bleibt.

use egui::{
    Color32, Context, CornerRadius, Mesh, Painter, Rect, Shadow, Stroke, Theme, Visuals, pos2,
    style::{Selection, WidgetVisuals, Widgets},
};
use nalgebra::Vector3;

/// Akzentfarbe (Auswahl, aktive Elemente).
pub const ACCENT: Color32 = Color32::from_rgb(64, 120, 220);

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
