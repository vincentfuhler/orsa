//! mslicer-ai: Detailformulare als kleine Fenster, die aus dem Menüband geöffnet werden
//! (statt einer Seitenleiste). Jedes Fenster gehört zu einer Gruppe im Menüband.

use egui::{Context, Id, ScrollArea, Ui, Window};

use crate::{
    core::App,
    interface::panels::{notes, slice_config, supports},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flyout {
    /// Stützen › Voreinstellung › Erweitert
    SupportAdvanced,
    /// Slicen › Belichtung › Hub & Leistung
    ExposureTables,
    /// Slicen › Nachbearbeitung › Parameter
    PostProcessing,
    /// Slicen › Drucker › Eigener Drucker
    CustomPrinter,
    /// Modell › Datei › Notizen
    Notes,
}

impl Flyout {
    const ALL: [Self; 5] = [
        Self::SupportAdvanced,
        Self::ExposureTables,
        Self::PostProcessing,
        Self::CustomPrinter,
        Self::Notes,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::SupportAdvanced => tr!("Supports – Advanced"),
            Self::ExposureTables => tr!("Lift & Power"),
            Self::PostProcessing => tr!("Post-Processing Parameters"),
            Self::CustomPrinter => tr!("Custom Printer"),
            Self::Notes => tr!("Project Notes"),
        }
    }

    fn body(self, app: &mut App, ui: &mut Ui, ctx: &Context) {
        match self {
            Self::SupportAdvanced => supports::advanced(app, ui),
            Self::ExposureTables => slice_config::exposure_tables(app, ui),
            Self::PostProcessing => slice_config::post_processing(app, ui),
            Self::CustomPrinter => slice_config::custom_printer(app, ui),
            Self::Notes => notes::ui(app, ui, ctx),
        }
    }

    fn id(self) -> Id {
        Id::new(("mslicer_ai_flyout", self))
    }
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
