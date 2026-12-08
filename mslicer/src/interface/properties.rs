//! mslicer-ai: rechte Seitenleiste „Eigenschaften“. Zeigt die Einstellungen, die zum aktiven
//! Reiter des Menübands gehören, statt sie als eigene Dock-Bereiche zu führen.

use egui::{Context, Frame, Margin, RichText, ScrollArea, SidePanel, Ui};

use crate::{
    core::App,
    interface::{
        panels::{notes, remote_print, slice_config, supports},
        ribbon::{self, RibbonTab},
    },
};

type PanelUi = fn(&mut App, &mut Ui, &Context);

pub fn ui(app: &mut App, ctx: &Context) {
    let (title, content): (&str, PanelUi) = match ribbon::active_tab(ctx) {
        RibbonTab::Model | RibbonTab::Orient => (tr!("Project Notes"), notes::ui),
        RibbonTab::Supports => (tr!("Support Settings"), supports::ui),
        RibbonTab::Slice => (tr!("Exposure & Details"), slice_config::ui),
        RibbonTab::Print => (tr!("Remote Print"), remote_print::ui),
        RibbonTab::Tools | RibbonTab::View => return,
    };

    SidePanel::right("mslicer_ai_properties")
        .resizable(true)
        .default_width(330.0)
        .min_width(260.0)
        .frame(Frame::side_top_panel(&ctx.style()).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ui.label(RichText::new(title.to_uppercase()).size(11.0).strong().color(ui.visuals().weak_text_color()));
            ui.separator();
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| content(app, ui, ctx));
        });
}
