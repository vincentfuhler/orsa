use egui::Context;

use crate::core::App;

pub mod drag_and_drop;
pub mod top_bar;
pub mod welcome;

pub fn ui(app: &mut App, ctx: &Context) {
    drag_and_drop::update(app, ctx);
    welcome::ui(app, ctx);
    crate::interface::printer_select::ui(app, ctx);
    top_bar::ui(app, ctx);
    crate::interface::ribbon::ui(app, ctx);
    crate::interface::settings::ui(app, ctx);
    crate::interface::flyouts::ui(app, ctx);
}
