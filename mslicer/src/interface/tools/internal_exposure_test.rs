use common::units::Milimeter;
use egui::{Button, Ui, Widget};

use crate::{
    generator_tool,
    interface::{components::grid, popup::PopupApp},
};

pub const NAME: &str = "Internal Exposure Test";
pub const DESCRIPTION: &str = "Generates a rectangular prism with a gradient of voxel vales inside. Intended for use with translucent resins.";

pub fn interface(app: &mut PopupApp, ui: &mut Ui) -> bool {
    ui.label(crate::i18n::tr(DESCRIPTION));
    ui.add_space(8.0);

    let slicing = app.is_slicing();
    let tool = &mut app.state.tools.internal_exposure_test;
    grid("").show(ui, |ui| {
        ui.label(tr!("Size (mm)"));

        let size = tool.size.as_mut();
        let platform = (app.project.slice_config.platform_size).map(|x| x.get::<Milimeter>());

        ui.horizontal(|ui| {
            crate::interface::components::drag_value(&mut size[0])
                .max_decimals(2)
                .range(0.0..=platform.x)
                .ui(ui);
            ui.label("×");
            crate::interface::components::drag_value(&mut size[1])
                .max_decimals(2)
                .range(0.0..=platform.y)
                .ui(ui);
        });
        ui.end_row();

        ui.label(tr!("Cavity"));
        crate::interface::components::drag_value(&mut tool.wall).ui(ui);
        ui.end_row();

        ui.label(tr!("Border Exposure"));
        ui.horizontal(|ui| {
            crate::interface::components::drag_value(&mut tool.border_exposure)
                .range(0.0..=1.0)
                .speed(0.01)
                .ui(ui);
            ui.take_available_width();
        });
        ui.end_row();
    });
    ui.add_space(8.0);

    ui.centered_and_justified(|ui| {
        if ui.add_enabled(!slicing, Button::new(tr!("Generate"))).clicked() {
            generator_tool!(app, tool);
        }
    });

    false
}
