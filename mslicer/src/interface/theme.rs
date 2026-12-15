//! mslicer-ai: Farbschema im Stil moderner CAD/Slicer (SolidCraft, Bambu Studio):
//! Schiefergrau statt Schwarz, Blau als Akzent, weichere Rundungen und etwas mehr Luft.
//! Alle Farben an einer Stelle, damit der Fork-Diff in den übrigen Dateien minimal bleibt.

use egui::{
    Color32, Context, CornerRadius, Mesh, Painter, Rect, Shadow, Stroke, Theme, ThemePreference,
    Visuals, pos2,
    style::{Selection, WidgetVisuals, Widgets},
};
use nalgebra::Vector3;

/// Akzentfarbe (Auswahl, aktive Elemente).
pub const ACCENT: Color32 = Color32::from_rgb(0, 112, 201); // #0070c9 (Entwurf)

/// Warnfarbe für Text/Symbole: im dunklen Modus helles Amber, im hellen ein dunkles Braun-Amber
/// (#8a5a00, ≥ 4,5 : 1 gegen Panel-, Fenster- und Kartengrund). Für gelbe Ränder nicht nötig.
pub const fn warn_text(theme: Theme) -> Color32 {
    match theme {
        Theme::Dark => Color32::from_rgb(232, 200, 121), // #e8c879
        Theme::Light => Color32::from_rgb(0x8a, 0x5a, 0x00),
    }
}

/// `warn_text` passend zu den aktuellen Visuals (dunkel/hell).
pub fn warn_text_for(visuals: &Visuals) -> Color32 {
    warn_text(if visuals.dark_mode { Theme::Dark } else { Theme::Light })
}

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
    /// Grund gewählter Elemente (`selectable_label`, `Button::selected`) und Schrift darauf.
    selection_bg: Color32,
    selection_fg: Color32,
    /// Deckkraft deaktivierter Elemente (egui-Vorgabe 0,5); Text bleibt so ≥ 3 : 1.
    disabled_alpha: f32,
}

/// `fg` mit Deckkraft `alpha` über `bg` gelegt (deckendes Ergebnis).
const fn blend(fg: Color32, bg: Color32, alpha: f32) -> Color32 {
    const fn ch(f: u8, b: u8, a: f32) -> u8 {
        (f as f32 * a + b as f32 * (1.0 - a) + 0.5) as u8
    }
    Color32::from_rgb(ch(fg.r(), bg.r(), alpha), ch(fg.g(), bg.g(), alpha), ch(fg.b(), bg.b(), alpha))
}

const DARK_PANEL: Color32 = Color32::from_rgb(35, 38, 45);

const DARK: Palette = Palette {
    panel: DARK_PANEL,
    window: Color32::from_rgb(42, 46, 54),
    extreme: Color32::from_rgb(27, 30, 35),
    faint: Color32::from_rgb(40, 44, 52),
    widget: Color32::from_rgb(52, 57, 67),
    widget_hover: Color32::from_rgb(62, 68, 80),
    widget_active: Color32::from_rgb(72, 80, 95),
    border: Color32::from_rgb(58, 63, 74),
    text: Color32::from_rgb(208, 213, 222),
    text_strong: Color32::from_rgb(240, 243, 248),
    text_weak: Color32::from_rgb(144, 151, 164), // #9097a4: ≥ 4,5 : 1 auch gegen window
    selection_bg: blend(ACCENT, DARK_PANEL, 0.55), // #104f83
    selection_fg: Color32::WHITE,
    disabled_alpha: 0.5,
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
    // #5c6470: ≥ 4,5 : 1 gegen panel, window und Kartengrund (vorher 4,1 : 1)
    text_weak: Color32::from_rgb(92, 100, 112),
    selection_bg: Color32::from_rgb(0xd6, 0xe6, 0xf7),
    selection_fg: Color32::from_rgb(0x0b, 0x3d, 0x6e),
    disabled_alpha: 0.6,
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
        // Gewählter Zustand: Schrift/Symbolstrich = selection.stroke (egui `interact_selectable`).
        selection: Selection {
            bg_fill: p.selection_bg,
            stroke: Stroke::new(1.0_f32, p.selection_fg),
        },
        disabled_alpha: p.disabled_alpha,
        widgets: Widgets {
            noninteractive: widget(p.panel, p.border, p.text, 4),
            inactive: widget(p.widget, p.widget, p.text, 5),
            hovered: widget(p.widget_hover, p.border, p.text_strong, 5),
            active: widget(p.widget_active, ACCENT, p.text_strong, 5),
            open: widget(p.widget_hover, p.border, p.text_strong, 5),
        },
        weak_text_color: Some(p.text_weak),
        warn_fg_color: warn_text(theme),
        ..base
    }
}

/// Visuals + etwas großzügigere Abstände; pro Frame aufgerufen (billig).
/// `preference` ist die gespeicherte Wahl; bei `System` folgt egui dem Betriebssystem (auch bei
/// einem Wechsel zur Laufzeit). Gibt den in diesem Frame tatsächlich aktiven Modus zurück.
pub fn apply(ctx: &Context, preference: ThemePreference) -> Theme {
    if ctx.options(|o| o.theme_preference) != preference {
        ctx.set_theme(preference);
    }
    let theme = ctx.theme();
    ctx.set_visuals(visuals(theme));
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.spacing.interact_size.y = 22.0;
        s.spacing.window_margin = egui::Margin::same(10);
        s.spacing.menu_margin = egui::Margin::same(8);
        // mslicer-ai: Zahlen in Eingabefeldern nach Oberflächensprache („43,5°“ bzw. „43.5°“)
        s.number_formatter = egui::style::NumberFormatter::new(crate::i18n::format_number);
    });
    theme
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

/// Kontrastverhältnis nach WCAG 2.x (1 … 21), Alpha wird ignoriert. Nur für die Tests.
#[cfg(test)]
pub fn contrast(a: Color32, b: Color32) -> f32 {
    fn luminance(c: Color32) -> f32 {
        let lin = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wcag_formula() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(ACCENT, ACCENT) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn palette_contrast() {
        for (name, p) in [("dark", &DARK), ("light", &LIGHT)] {
            for (bg_name, bg) in [("panel", p.panel), ("window", p.window)] {
                for (fg_name, fg, min) in [("text", p.text, 4.5), ("text_strong", p.text_strong, 4.5), ("text_weak", p.text_weak, 4.5)] {
                    let c = contrast(fg, bg);
                    assert!(c >= min, "{name}: {fg_name} gegen {bg_name} {c:.2} < {min}");
                }
                // deaktivierte Elemente: Text mit disabled_alpha über dem Grund
                let faded = blend(p.text, bg, p.disabled_alpha);
                let c = contrast(faded, bg);
                assert!(c >= 3.0, "{name}: deaktiviert gegen {bg_name} {c:.2} < 3");
            }
            let c = contrast(p.selection_fg, p.selection_bg);
            assert!(c >= 4.5, "{name}: Auswahl {c:.2} < 4.5");
        }
    }

    #[test]
    fn warn_text_contrast() {
        for (name, theme, p) in [("dark", Theme::Dark, &DARK), ("light", Theme::Light, &LIGHT)] {
            for (bg_name, bg) in [("panel", p.panel), ("window", p.window), ("faint", p.faint)] {
                let c = contrast(warn_text(theme), bg);
                assert!(c >= 4.5, "{name}: warn_text gegen {bg_name} {c:.2} < 4.5");
            }
        }
        // Kartengrund und Kartenkopf (cards.rs, hell)
        for bg in [Color32::from_rgb(250, 251, 253), Color32::from_rgb(225, 234, 247), Color32::from_rgb(240, 243, 247)] {
            let c = contrast(warn_text(Theme::Light), bg);
            assert!(c >= 4.5, "light: warn_text gegen Karte {bg:?} {c:.2} < 4.5");
        }
    }
}
