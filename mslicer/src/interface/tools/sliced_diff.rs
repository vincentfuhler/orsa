use std::{fs::File, mem, sync::Arc};

use common::slice::format::RasterFormat;
use egui::{Button, CollapsingHeader, ComboBox, RichText, Ui, vec2};
use egui_phosphor::regular::{FOLDER_OPEN, INFO, STACK_SIMPLE, SWAP};
use slicer::util;
use tools::sliced_diff::{Difference, Source, SourceId};

use crate::{
    core::slice::result::GenericSliceData,
    generator_tool,
    interface::{components::grid, popup::PopupApp},
    task::FileDialog,
};

pub const NAME: &str = "Sliced Diff";
pub const DESCRIPTION: &str =
    "Compares the layer data between two sliced files using your selected difference method.";

pub fn interface(app: &mut PopupApp, ui: &mut Ui) -> bool {
    ui.label(crate::i18n::tr(DESCRIPTION));
    ui.add_space(8.0);

    let slicing = app.is_slicing();

    if ui.button(cat!(SWAP, tr!(" Swap Files"))).clicked() {
        let tool = &mut app.state.tools.sliced_diff;
        mem::swap(&mut tool.new, &mut tool.old);
    }

    ui.add_space(8.0);
    grid("").show(ui, |ui| {
        ui.label(tr!("Old"));
        source_ui(app, ui, SourceId::Old);
        ui.end_row();

        ui.label(tr!("New"));
        source_ui(app, ui, SourceId::New);
        ui.end_row();

        let tool = &mut app.state.tools.sliced_diff;
        ui.label(tr!("Difference"));
        ComboBox::from_id_salt("difference")
            .selected_text(tool.difference.name())
            .show_ui(ui, |ui| {
                for difference in Difference::ALL {
                    ui.selectable_value(&mut tool.difference, difference, difference.name());
                }
            });
        ui.end_row();

        ui.label(tr!("Threshold"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut tool.threshold.0, "");
            ui.add_enabled(tool.threshold.0, crate::interface::components::drag_value(&mut tool.threshold.1));
            ui.take_available_width();
        });
        ui.end_row();
    });

    let tool = &mut app.state.tools.sliced_diff;
    let has_source = tool.sources_specified();
    let sources_match = tool.matching_sources();

    ui.add_space(8.0);
    CollapsingHeader::new(tr!("Result"))
        .enabled(tool.result.populated())
        .open((!tool.result.populated()).then_some(false))
        .default_open(true)
        .show(ui, |ui| {
            grid("diff_result").show(ui, |ui| {
                ui.label(tr!("Differing Voxels"));
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::thousands(tool.result.voxels()));
                    ui.take_available_width();
                });
                ui.end_row();

                ui.horizontal(|ui| {
                    ui.label(tr!("Value Difference"));
                    ui.label(crate::i18n::tr(INFO))
                        .on_hover_text(tr!("Uses your selected difference method."))
                });
                ui.label(tool.result.value().to_string());
                ui.end_row();
            });
        });

    ui.add_space(8.0);
    if has_source && !sources_match {
        ui.label(tr!("Layer resolutions don't match."));
        ui.add_space(8.0);
    }

    ui.vertical_centered(|ui| {
        let button = Button::new(tr!("Generate")).min_size(vec2(ui.available_width(), 0.0));
        if ui
            .add_enabled(!slicing && has_source && sources_match, button)
            .clicked()
        {
            generator_tool!(app, tool);
        }
    });

    false
}

fn source_ui(app: &mut PopupApp, ui: &mut Ui, id: SourceId) {
    ui.horizontal(|ui| {
        let source = app.state.tools.sliced_diff.source_mut(id);

        if let Some(result) = app.slice_operation.as_ref().map(|x| x.result())
            && let Some(result) = result.as_ref()
            && let GenericSliceData::Raster { data, .. } = result.slice_data()
        {
            if ui
                .button(crate::i18n::tr(STACK_SIMPLE))
                .on_hover_text(tr!("Just sliced"))
                .clicked()
            {
                *source = Source::Loaded {
                    config: result.config.clone(),
                    layers: Arc::new(data),
                };
            }
        } else {
            ui.add_enabled(false, Button::new(STACK_SIMPLE));
        }

        if ui
            .button(crate::i18n::tr(FOLDER_OPEN))
            .on_hover_text(tr!("Load from disk"))
            .clicked()
        {
            app.tasks.add(FileDialog::pick_file(
                (tr!("Sliced"), &["goo", "ctb", "nanodlp"]),
                move |app, path, _tasks| {
                    let file = File::open(path).unwrap();
                    let ext = path.extension().unwrap().to_string_lossy();
                    let format = RasterFormat::from_extension(&ext).unwrap();

                    *app.state.tools.sliced_diff.source_mut(id) = Source::File {
                        path: path.to_path_buf(),
                        file: Arc::new(util::load_sliced(&format, file).unwrap()),
                    };
                },
            ));
        }

        match source {
            Source::Empty => {
                ui.label(tr!("Unspecified"));
            }
            Source::File { path, file } => {
                let name = path.file_name().unwrap().to_string_lossy();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new(name).underline())
                        .on_hover_text(path.to_string_lossy());
                    ui.label(format!(" ({})", crate::i18n::count(file.layer_count(), tr!("layer"), tr!("layers"))));
                });
            }
            Source::Loaded { layers, .. } => {
                ui.label(format!("{} ({})", tr!("Loaded"), crate::i18n::count(layers.len(), tr!("layer"), tr!("layers"))));
            }
        };
    });
}
