use std::{fs::File, io::Write};

use common::units::Micrometer;
use egui::{Align, Button, ComboBox, Layout, Ui, Widget, vec2};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular::{BOUNDING_BOX, EYE, INFO, TRASH};
use tools::misc::alignment::Alignment;

use crate::{
    generator_tool,
    interface::{components::grid, popup::PopupApp},
    task::{FileDialog, MultiFileDialog},
};

pub const NAME: &str = "Printed Circuit Board";
pub const DESCRIPTION: &str = "Use your MSLA resin printer to expose UV sensitive photoresist or soldermask for PCB manufacturing.";
pub const DOCS_PAGE: &str = "https://mslicer.com/docs/pcb-photolighography";

pub fn interface(app: &mut PopupApp, ui: &mut Ui) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;

        ui.label(crate::i18n::tr(DESCRIPTION));
        ui.label(tr!(" See the "));
        ui.hyperlink_to(tr!("PCB Photolighography"), DOCS_PAGE);
        ui.label(tr!(" docs for more info information."));
    });
    ui.add_space(8.0);

    let slicing = app.is_slicing();
    let tool = &mut app.state.tools.printed_circuit_board;

    ui.horizontal(|ui| {
        if ui.button(tr!("Load Gerbers")).clicked() {
            app.tasks.add(MultiFileDialog::pick_files(
                (tr!("Gerber"), &["gbr"]),
                |app, paths, _tasks| {
                    (paths.iter()).for_each(|path| app.state.tools.printed_circuit_board.load(path))
                },
            ));
        }

        ui.add_enabled_ui(!tool.layers.is_empty(), |ui| {
            if ui.button(tr!("Export SVG")).clicked() {
                let svg = tool.svg();
                app.tasks.add(FileDialog::save_file(
                    (tr!("SVG"), &["svg"]),
                    move |_app, path, _tasks| {
                        File::create(path.with_extension("svg"))
                            .unwrap()
                            .write_all(svg.as_bytes())
                            .unwrap();
                    },
                ));
            }
        });
    });

    if !tool.layers.is_empty() {
        ui.add_space(8.0);

        ui.separator();
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::auto())
            .column(Column::auto())
            .column(Column::auto())
            .column(Column::auto().at_least(150.0))
            .column(Column::remainder())
            .header(16.0, |mut row| {
                row.col(|_| {});
                row.col(|ui| {
                    ui.label(crate::i18n::tr(EYE)).on_hover_text(tr!("Layer visible"));
                });
                row.col(|ui| {
                    ui.label(crate::i18n::tr(BOUNDING_BOX)).on_hover_text(tr!("Part of bounding box"));
                });

                for label in [tr!("Layer"), tr!("Project")] {
                    row.col(|ui| {
                        ui.label(label);
                    });
                }
            })
            .body(|mut body| {
                let mut delete = None;
                for (i, layer) in tool.layers.iter_mut().enumerate() {
                    body.row(16.0, |mut row| {
                        row.col(|ui| {
                            ui.style_mut().visuals.button_frame = false;
                            ui.button(crate::i18n::tr(TRASH)).clicked().then(|| delete = Some(i));
                        });

                        row.col(|ui| {
                            ui.checkbox(&mut layer.mode.polygon, "");
                        });
                        row.col(|ui| {
                            ui.checkbox(&mut layer.mode.bounds, "");
                        });

                        row.col(|ui| {
                            ui.label(or_unknown(&layer.gerber.layer));
                        });

                        row.col(|ui| {
                            ui.label(or_unknown(&layer.gerber.name));
                        });
                    });
                }

                if let Some(idx) = delete {
                    tool.layers.remove(idx);
                }
            });

        ui.separator();
    }

    ui.add_space(8.0);
    grid("").show(ui, |ui| {
        ui.label(tr!("Exposure"));
        ui.horizontal(|ui| {
            crate::interface::components::drag_value(tool.exposure_time.raw_mut())
                .suffix(" s")
                .speed(0.1)
                .range(0.0..=f32::MAX)
                .ui(ui);
            ui.take_available_width();
        });
        ui.end_row();

        ui.label(tr!("Alignment"));
        alignment(ui, &mut tool.alignment);
        ui.end_row();

        ui.label(tr!("Photoresist"));
        ComboBox::from_id_salt("photoresist")
            .selected_text(if tool.invert { tr!("Positive") } else { tr!("Negative") })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut tool.invert, false, tr!("Negative"));
                ui.selectable_value(&mut tool.invert, true, tr!("Positive"));
            });
        ui.end_row();

        ui.label(tr!("Circle Error"));
        tool.max_circle_error.with::<Micrometer, _>(|x| {
            crate::interface::components::drag_value(x)
                .suffix(" μm")
                .speed(1.0)
                .range(1.0..=f32::MAX)
                .ui(ui);
        });
        ui.end_row();
    });

    ui.add_space(8.0);
    ui.collapsing(tr!("Offset"), |ui| {
        ui.label(tr!("All offset distances are in millimeters."));

        grid("").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr!("Pre Offset"));
                ui.label(crate::i18n::tr(INFO)).on_hover_text(tr!("Applied before flip"));
            });
            ui.horizontal(|ui| {
                ui.add(crate::interface::components::drag_value(tool.pre_offset.x.raw_mut()).speed(0.1));
                ui.label("×");
                ui.add(crate::interface::components::drag_value(tool.pre_offset.y.raw_mut()).speed(0.1));
            });
            ui.end_row();

            ui.horizontal(|ui| {
                ui.label(tr!("Post Offset"));
                ui.label(crate::i18n::tr(INFO)).on_hover_text(tr!("Applied after flip"));
            });
            ui.horizontal(|ui| {
                ui.add(crate::interface::components::drag_value(tool.post_offset.x.raw_mut()).speed(0.1));
                ui.label("×");
                ui.add(crate::interface::components::drag_value(tool.post_offset.y.raw_mut()).speed(0.1));
                ui.take_available_width();
            });
            ui.end_row();
        });
    });

    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        ui.checkbox(&mut tool.flip.enabled, "");
        ui.collapsing(tr!("Flip"), |ui| {
            grid("").show(ui, |ui| {
                ui.label(tr!("Angle"));
                crate::interface::components::drag_value(&mut tool.flip.angle).suffix("°").ui(ui);
                ui.end_row();

                ui.label(tr!("Offset"));
                crate::interface::components::drag_value(tool.flip.offset.raw_mut())
                    .suffix(tr!(" mm"))
                    .ui(ui);
                ui.end_row();

                ui.label(tr!("Alignment"));
                ui.horizontal(|ui| {
                    alignment(ui, &mut tool.flip.alignment);
                    ui.take_available_width();
                });
                ui.end_row();
            });
        });
    });

    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        let button = Button::new(tr!("Generate")).min_size(vec2(ui.available_width(), 0.0));
        if ui
            .add_enabled(!slicing && !tool.layers.is_empty(), button)
            .clicked()
        {
            generator_tool!(app, tool);
        }
    });

    false
}

fn alignment(ui: &mut Ui, value: &mut Alignment) {
    ComboBox::from_id_salt("alignment")
        .selected_text(value.name())
        .show_ui(ui, |ui| {
            for alignment in Alignment::ALL {
                ui.selectable_value(value, alignment, alignment.name());
            }
        });
}

fn or_unknown(val: &Option<String>) -> &str {
    val.as_ref().map(|x| x.as_str()).unwrap_or(tr!("Unknown"))
}
