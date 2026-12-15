use common::units::Micrometer;
use egui::{Button, ComboBox, RichText, Ui, Widget, vec2};
use egui_phosphor::regular::INFO;
use tools::phonograph_record::audio::{Channels, Equalization};

use crate::{
    interface::{components::grid, popup::PopupApp},
    mesh_generator_tool,
    task::FileDialog,
};

pub const NAME: &str = "Phonograph Record";
pub const DESCRIPTION: &str = "Generates a phonograph record mesh from an audio file.";
pub const MESH_GEN_TIP: &str = "The mesh generation mode. A minimal mesh may not slice in other programs or when rotated (excluding yaw).";

pub fn interface(app: &mut PopupApp, ui: &mut Ui) -> bool {
    ui.label(crate::i18n::tr(DESCRIPTION));
    ui.add_space(8.0);

    let slicing = app.is_slicing();
    let tool = &mut app.state.tools.phonograph_record;

    let audio_loaded = !tool.audio.as_os_str().is_empty();
    ui.horizontal(|ui| {
        if ui.button(tr!("Load Audio")).clicked() {
            app.tasks.add(FileDialog::pick_file(
                (tr!("Waveform Audio"), &["wav"]),
                |app, path, _tasks| {
                    app.state.tools.phonograph_record.audio = path.to_path_buf();
                },
            ));
        }

        if audio_loaded {
            let name = tool.audio.file_name().unwrap().to_string_lossy();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(tr!("Loaded "));
                ui.label(RichText::new(name).underline())
                    .on_hover_text(tool.audio.to_string_lossy());
                ui.label(".");
            });
        }
    });

    ui.add_space(8.0);
    ui.collapsing(tr!("Audio Processing"), |ui| {
        grid("audio").show(ui, |ui| {
            ui.label(tr!("Channels"));
            ComboBox::from_id_salt("channels")
                .selected_text(tool.channels.name())
                .show_ui(ui, |ui| {
                    for channels in Channels::ALL {
                        ui.selectable_value(&mut tool.channels, channels, channels.name());
                    }
                });
            ui.end_row();

            ui.label(tr!("Equalization"));
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("eq")
                    .selected_text(tool.equalization.name())
                    .show_ui(ui, |ui| {
                        for eq in Equalization::ALL {
                            ui.add_enabled_ui(eq != Equalization::Riaa, |ui| {
                                ui.selectable_value(&mut tool.equalization, eq, eq.name());
                            });
                        }
                    });
                ui.take_available_width();
            });
            ui.end_row();
        });
    });

    ui.collapsing(tr!("Disk"), |ui| {
        grid("disk").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr!("Mesh Generation"));
                ui.label(crate::i18n::tr(INFO)).on_hover_text(crate::i18n::tr(MESH_GEN_TIP));
            });
            ComboBox::from_id_salt("mesh")
                .selected_text([tr!("Minimal"), tr!("Watertight")][tool.watertight as usize])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut tool.watertight, false, tr!("Minimal"));
                    ui.selectable_value(&mut tool.watertight, true, tr!("Watertight"));
                });
            ui.end_row();

            ui.label(tr!("Outer Radius"));
            crate::interface::components::drag_value(tool.outer_radius.raw_mut())
                .suffix(tr!(" mm"))
                .ui(ui);
            ui.end_row();

            ui.label(tr!("Inner Radius"));
            crate::interface::components::drag_value(tool.inner_radius.raw_mut())
                .suffix(tr!(" mm"))
                .ui(ui);
            ui.end_row();

            // todo: make a dropdown
            ui.label(tr!("Hole Radius"));
            crate::interface::components::drag_value(tool.hole_radius.raw_mut())
                .suffix(tr!(" mm"))
                .ui(ui);
            ui.end_row();

            ui.label(tr!("Thickness"));
            ui.horizontal(|ui| {
                crate::interface::components::drag_value(tool.thickness.raw_mut())
                    .suffix(tr!(" mm"))
                    .ui(ui);
                ui.take_available_width();
            });
            ui.end_row();
        });
    });

    ui.collapsing(tr!("Groove"), |ui| {
        grid("groove").show(ui, |ui| {
            ui.label(tr!("Pitch"));
            ui.horizontal(|ui| {
                tool.pitch.with::<Micrometer, _>(|x| {
                    crate::interface::components::drag_value(x).suffix(" μm").ui(ui);
                });
                ui.take_available_width();
            });
            ui.end_row();

            ui.label(tr!("Width"));
            tool.width.with::<Micrometer, _>(|x| {
                crate::interface::components::drag_value(x).suffix(" μm").ui(ui);
            });
            ui.end_row();

            ui.label(tr!("Modulation"));
            tool.modulation.with::<Micrometer, _>(|x| {
                crate::interface::components::drag_value(x).suffix(" μm").ui(ui);
            });
            ui.end_row();

            ui.label(tr!("Resolution"));
            crate::interface::components::drag_value(&mut tool.groove_resolution)
                .suffix(tr!(" Hz"))
                .ui(ui);
            ui.end_row();

            ui.label(tr!("Playback Speed"));
            crate::interface::components::drag_value(&mut tool.rpm).suffix(tr!(" RPM")).ui(ui);
            ui.end_row();
        });
    });

    ui.add_space(8.0);

    // todo: make this a component
    ui.vertical_centered(|ui| {
        let button = Button::new(tr!("Generate")).min_size(vec2(ui.available_width(), 0.0));
        if ui.add_enabled(!slicing && audio_loaded, button).clicked() {
            mesh_generator_tool!(app, tool, tr!("Record"));
        }
    });

    false
}
