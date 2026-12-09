//! mslicer-ai: Detailformulare als kleine Fenster, die aus dem Menüband geöffnet werden
//! (statt einer Seitenleiste). Jedes Fenster gehört zu einer Gruppe im Menüband.

use egui::{Context, Id, ScrollArea, Ui, Window};

use crate::{
    core::App,
    interface::{
        panels::{notes, slice_config, supports},
        popup::Popup,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flyout {
    /// Stützen › Voreinstellung › Erweitert
    SupportAdvanced,
    /// Slicen › Slicen › Erweitert: Boden-/Übergangsschichten, Slice-Modus, Nachbearbeitung,
    /// Hub & Leistung
    SliceAdvanced,
    /// Slicen › Drucker › Eigener Drucker
    CustomPrinter,
    /// Modell › Datei › Notizen
    Notes,
}

impl Flyout {
    const ALL: [Self; 4] = [
        Self::SupportAdvanced,
        Self::SliceAdvanced,
        Self::CustomPrinter,
        Self::Notes,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::SupportAdvanced => tr!("Supports – Advanced"),
            Self::SliceAdvanced => tr!("Slice – Advanced"),
            Self::CustomPrinter => tr!("Custom Printer"),
            Self::Notes => tr!("Project Notes"),
        }
    }

    fn body(self, app: &mut App, ui: &mut Ui, ctx: &Context) {
        match self {
            Self::SupportAdvanced => supports::advanced(app, ui),
            Self::SliceAdvanced => slice_advanced(app, ui),
            Self::CustomPrinter => slice_config::custom_printer(app, ui),
            Self::Notes => notes::ui(app, ui, ctx),
        }
    }

    fn id(self) -> Id {
        Id::new(("mslicer_ai_flyout", self))
    }
}

/// Slicen › Erweitert: alles, was nicht direkt im Menüband steht.
fn slice_advanced(app: &mut App, ui: &mut Ui) {
    egui::Grid::new("flyout_slice_advanced").num_columns(2).spacing(egui::vec2(12.0, 4.0)).show(ui, |ui| {
        ui.label(tr!("Bottom Layers"));
        slice_config::bottom_layers_field(app, ui);
        ui.end_row();
        ui.label(tr!("Transition Layers")).on_hover_text(slice_config::transition_tip());
        slice_config::transition_layers_field(app, ui);
        ui.end_row();
        ui.label(tr!("Slice Mode"));
        slice_config::mode_combo(app, ui);
        ui.end_row();
        ui.label(tr!("Exposure Curve"));
        let open = ui
            .button(tr!("Edit…"))
            .on_hover_text(tr!("Maps grayscale values of anti-aliased edges to the exposure."))
            .clicked();
        if open {
            Popup::new(tr!("Exposure Curve"), slice_config::exposure_curve)
                .close_button(true)
                .open(&mut app.popup);
        }
        ui.end_row();
    });

    ui.add_space(6.0);
    ui.separator();
    ui.strong(tr!("Post-Processing"));
    slice_config::post_toggles(app, ui);
    let post = &app.project.post_processing;
    if post.variable_layer_height.enabled || post.elephant_foot_fixer.enabled {
        slice_config::post_processing(app, ui);
    }

    ui.add_space(6.0);
    ui.separator();
    ui.strong(tr!("Lift & Power"));
    slice_config::exposure_tables(app, ui);
}

pub fn is_open(ctx: &Context, flyout: Flyout) -> bool {
    ctx.data(|d| d.get_temp::<bool>(flyout.id()).unwrap_or(false))
}

pub fn toggle(ctx: &Context, flyout: Flyout) {
    let open = !is_open(ctx, flyout);
    ctx.data_mut(|d| d.insert_temp(flyout.id(), open));
}

pub fn ui(app: &mut App, ctx: &Context) {
    let screen = ctx.content_rect();
    for (i, flyout) in Flyout::ALL.into_iter().enumerate() {
        let mut open = is_open(ctx, flyout);
        if !open {
            continue;
        }
        Window::new(flyout.title())
            .id(flyout.id().with("window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(380.0)
            .default_pos(screen.center_top() + egui::vec2(-190.0 + i as f32 * 24.0, 150.0 + i as f32 * 24.0))
            .show(ctx, |ui| {
                ScrollArea::vertical().max_height(screen.height() * 0.7).show(ui, |ui| flyout.body(app, ui, ctx));
            });
        ctx.data_mut(|d| d.insert_temp(flyout.id(), open));
    }
}
