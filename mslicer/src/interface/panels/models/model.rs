use egui::{ComboBox, Ui, Widget};
use egui_phosphor::regular::{LINK_BREAK, LINK_SIMPLE};
use nalgebra::Vector3;

use crate::{
    core::{App, history::ModelAction, project::model::MeshUnit},
    interface::components::{dragger, history_tracked_model},
};

const UNIT_TIP: &str = "Common polygon mesh formats like .stl and .obj don't include unit information. For this reason you need to manually specify the units for each mesh, although Millimeters, the default, is often correct.";
const CUSTOM_UNIT_TIP: &str = "To use a custom unit, input the conversion factor from the input unit to Millimeters. For example if your mesh was defined in feet (for some reason) you would use 30.48.";

/// mslicer-ai: Position für das Menüband (Modell › Transformieren).
pub fn position_field(app: &mut App, ui: &mut Ui, i: usize) {
    let platform = &app.project.slice_config.platform_size;
    let model = &mut app.project.models[i];
    let id = model.id;
    let mut position = model.mesh.position();
    let editing = dragger::vec3(ui, position.as_mut(), |x| x.speed(0.1).fixed_decimals(1));
    history_tracked_model(
        (editing, ui, &mut app.history),
        (id, || ModelAction::Position(model.mesh.position())),
    );
    (editing && model.mesh.position() != position).then(|| model.set_position(platform, position));
}

/// mslicer-ai: Skalierung (mit Kopplung) für das Menüband.
pub fn scale_field(app: &mut App, ui: &mut Ui, i: usize) {
    let platform = &app.project.slice_config.platform_size;
    let model = &mut app.project.models[i];
    let id = model.id;
    let factor = model.unit.conversion();
    let mut scale = model.mesh.scale() / factor;
    let editing = if model.ui.locked_scale {
        dragger::vec3_proportional(ui, scale.as_mut(), |x| x.speed(0.01).range(0.001..=f32::MAX).fixed_decimals(2))
    } else {
        dragger::vec3(ui, scale.as_mut(), |x| x.speed(0.01).range(0.001..=f32::MAX).fixed_decimals(2))
    };
    history_tracked_model(
        (editing, ui, &mut app.history),
        (id, || ModelAction::Scale(model.mesh.scale())),
    );
    scale *= factor;
    (editing && model.mesh.scale() != scale).then(|| model.set_scale(platform, scale));
    let hint = if model.ui.locked_scale { tr!("Scale axes separately") } else { tr!("Scale proportionally") };
    model.ui.locked_scale ^= ui
        .button([LINK_BREAK, LINK_SIMPLE][model.ui.locked_scale as usize])
        .on_hover_text(hint)
        .clicked();
}

/// mslicer-ai: Einheit des Netzes für das Menüband.
pub fn unit_field(app: &mut App, ui: &mut Ui, i: usize) {
    let platform = &app.project.slice_config.platform_size;
    let model = &mut app.project.models[i];
    let last_factor = model.unit.conversion();
    ComboBox::from_id_salt("ribbon_units")
        .width(110.0)
        .selected_text(model.unit.name())
        .show_ui(ui, |ui| {
            for unit in MeshUnit::ALL {
                ui.selectable_value(&mut model.unit, unit, unit.name());
            }
        })
        .response
        .on_hover_text(crate::i18n::tr(UNIT_TIP));
    if let MeshUnit::Custom(factor) = &mut model.unit {
        crate::interface::components::drag_value(factor).speed(0.1).ui(ui).on_hover_text(crate::i18n::tr(CUSTOM_UNIT_TIP));
    }
    let factor = model.unit.conversion();
    if factor != last_factor {
        let scale = model.mesh.scale() * factor / last_factor;
        model.set_scale(platform, scale);
    }
}

/// mslicer-ai: Drehung (Grad) für das Menüband (Ausrichten › Drehung).
pub fn rotation_field(app: &mut App, ui: &mut Ui, i: usize) {
    let platform = &app.project.slice_config.platform_size;
    let model = &mut app.project.models[i];
    let id = model.id;
    let mut rotation = rad_to_deg(model.mesh.rotation());
    let editing = dragger::vec3(ui, rotation.as_mut(), |x| x.suffix("°").fixed_decimals(1));
    history_tracked_model(
        (editing, ui, &mut app.history),
        (id, || ModelAction::Rotation(model.mesh.rotation())),
    );
    if editing {
        let rad = deg_to_rad(rotation);
        (model.mesh.rotation() != rad).then(|| model.set_rotation(platform, rad));
    }
}

fn rad_to_deg(pos: Vector3<f32>) -> Vector3<f32> {
    pos.map(|x| x.to_degrees())
}

fn deg_to_rad(pos: Vector3<f32>) -> Vector3<f32> {
    pos.map(|x| x.to_radians())
}
