use egui::{Button, ComboBox, Ui, Widget};
use tools::test_pattern::Pattern;

use crate::{
    generator_tool,
    interface::{components::grid, popup::PopupApp},
};

pub const NAME: &str = "Test Pattern";
pub const DESCRIPTION: &str = "Generates patterns for testing and debugging purposes.";

pub fn interface(app: &mut PopupApp, ui: &mut Ui) -> bool {
    ui.label(crate::i18n::tr(DESCRIPTION));
    ui.add_space(8.0);

    let slicing = app.is_slicing();
    let tool = &mut app.state.tools.pattern_generator;

    grid("").show(ui, |ui| {
        ui.label(tr!("Pattern"));
        ComboBox::from_id_salt("pattern")
            .selected_text(tool.pattern.name())
            .show_ui(ui, |ui| {
                for pattern in Pattern::ALL {
                    ui.selectable_value(&mut tool.pattern, pattern, pattern.name());
                }
            });
        ui.end_row();

        ui.label(tr!("Layers"));
        ui.horizontal(|ui| {
            crate::interface::components::drag_value(&mut tool.layers).range(1..=u32::MAX).ui(ui);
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
