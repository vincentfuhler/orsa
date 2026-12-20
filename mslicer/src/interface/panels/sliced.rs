// todo: split this into multiple files

use std::{
    fs::File,
    io::{BufReader, Write},
    mem,
    sync::Arc,
    time::{Duration, Instant},
};

use egui::{
    Align, Align2, Area, Button, CollapsingHeader, Color32, ComboBox, Context, CornerRadius,
    CursorIcon, Event, FontId, Frame, Grid, Id, Image, ImageSource, Key, LayerId,
    Layout, Margin, Modifiers, MouseWheelUnit, Order, ProgressBar, Rect, Response, ScrollArea,
    Sense, Slider, StrokeKind, Ui, Vec2, Widget, load::SizedTexture, pos2, style::HandleShape,
    text_edit::TextEditState, vec2,
};
use egui_phosphor::regular::{
    ARROW_CLOCKWISE, ARROW_COUNTER_CLOCKWISE, CARET_DOWN, CARET_UP, CLOCK, CORNERS_IN, DROP,
    SIDEBAR, SWAP, TEXT_AA,
    VECTOR_THREE, VECTOR_TWO,
};
use egui_plot::{Line, LineStyle, Plot, VLine};
use egui_wgpu::Callback;
use epaint_default_fonts::UBUNTU_LIGHT;
use image::{ImageFormat, Rgba, RgbaImage, imageops::FilterType};
use nalgebra::Vector2;

use crate::{
    core::{
        App,
        config::{
            Config,
            sliced::{SlicePreviewCoordinateSpace, SlicePreviewView, SlicedConfig},
        },
        slice::{
            PreviewImage, SliceOperation,
            annotations::ISLAND_COLOR,
            result::{GenericSliceData, GenericSliceResult, RasterSliceResult, SliceResult},
        },
        state::{PreviewMode, UiState},
    },
    interface::{
        cards,
        components::{collapsing_toggle, dragger, grid},
        panels::slice_config::exposure_config,
        popup::{Popup, PopupIcon, PopupManager},
    },
    render::{slice_preview::SlicePreviewRenderCallback, workspace::PreviewRenderCallback},
    task::{
        FileDialog, IslandDetection, ReconstructMesh, ReconstructionMode, SaveSliced, TaskManager,
    },
    util::management::{LazyText, LazyTextureId},
};
use common::{
    container::Run,
    misc::{IMAGE_FORMATS, human_duration},
    progress::Progress,
    serde::DynamicSerializer,
    slice::{
        Layer, SliceConfig,
        format::{CtbFormat, Format, RasterFormat},
        print_time,
    },
    units::{Centimeter, Micrometer, Milimeter},
};

const FILENAME_POPUP_TEXT: &str =
    "To ensure the file name is unique, some extra random characters will be added on the end.";
const DETECT_ISLANDS_DESC: &str =
    "Will color disconnected chunks of voxels red in the slice preview.";
const SURFACE_AREA_DESC: &str = "Surface area in cm² of each layer. Layers with higher areas will adhere more to the FEP potentially causing print failures.";
const SLICING_DEFECTS: &str = "There were (potential) slicing defects detected on {layers}. Try using the mesh repair tool and slicing again.";
const DEFECT_EXPL: &str = "Defective meshes can cause incorrect slicing. See how many defects were detected in each layer.";

pub fn ui(app: &mut App, ui: &mut Ui, ctx: &Context) {
    let view_rect = ui.max_rect();
    // mslicer-ai: CentralPanel ohne Rahmen – Grund (u. a. hinter der Schichtleiste) folgt dem
    // Modus, sonst scheint die dunkle Löschfarbe durch und die Schrift ist kaum lesbar
    ui.painter().rect_filled(view_rect, CornerRadius::ZERO, ui.visuals().panel_fill);
    // ORSA (D5): Ergebnis für einen anderen Drucker (vor dem Sperren des Ergebnisses ermitteln)
    let stale = crate::interface::printer_select::stale_note(app);
    // idk man
    let ptr = app as *mut _;

    if let Some(slice_operation) = &app.slice_operation {
        let progress = &slice_operation.progress;

        if let Some(result) = slice_operation.result().as_mut() {

            if mem::take(&mut result.fresh) {
                // mslicer-ai: oberste Schicht mit Modell zeigen statt Schicht 1
                app.state.preview_layer = top_layer(&result.inner);
                app.state.last_preview_layer = 0;
                app.state.preview_offset = Vector2::zeros();
                app.state.preview_scale = 1.0;

                if let GenericSliceData::Raster { data, .. } = result.slice_data()
                    && let Some((layers, _defects)) = error_stats(&data)
                {
                    let body = crate::i18n::tr(SLICING_DEFECTS)
                        .replace("{layers}", &crate::i18n::count(layers, tr!("layer"), tr!("layers")));
                    app.popup
                        .open(Popup::simple(tr!("Slicing Defects"), PopupIcon::Warning, body));
                }

                let layers = result.inner.layers();
                app.state.layer_count = (layers, layers.to_string().len() as u8);
                app.state.preview_mode = PreviewMode::Static;
                // mslicer-ai: Schicht-Details nach dem Slicen nicht von selbst öffnen
                app.config.sliced.sidebar = false;
            }

            // mslicer-ai: Schichtregler rechts (links neben der Ergebnis-Karte)
            let slider_rect = slider_rect(view_rect, app.config.ui.result_card);

            // mslicer-ai: Schicht-Details als Fenster statt Seitenleiste (nur auf Klick in der
            // Schichtleiste), anfangs rechts unten links neben Schichtregler und Beschriftung
            if result.inner.as_raster().is_some() && app.config.sliced.sidebar {
                let mut open = true;
                let corner = pos2(
                    slider_rect.left() - HANDLE_LABEL_SPACE,
                    view_rect.bottom() - cards::SLICED_BAR - cards::MARGIN,
                );
                egui::Window::new(tr!("Layer Details"))
                    .open(&mut open)
                    .collapsible(true)
                    .resizable(true)
                    .default_width(300.0)
                    .default_height((view_rect.height() * 0.6).min(480.0))
                    .pivot(Align2::RIGHT_BOTTOM)
                    .default_pos(corner)
                    .constrain_to(view_rect)
                    .show(ui.ctx(), |ui| {
                        ScrollArea::vertical().show(ui, |ui| {
                            let app = SidebarApp {
                                ptr,
                                state: &mut app.state,
                                config: &mut app.config,
                                tasks: &mut app.tasks,
                                popup: &mut app.popup,
                            };
                            sidebar(slice_operation, result, app, ui);
                        })
                    });
                // Fenster geschlossen: Schalter in der Schichtleiste wieder aus
                (!open).then(|| app.config.sliced.sidebar = false);
            }

            match &mut result.inner {
                GenericSliceResult::Raster(raster) => {
                    let slice_height = result.config.slice_height.get::<Milimeter>();
                    layer_keys(&mut app.state, ctx);
                    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                        let state = &mut app.state;
                        ui.horizontal(|ui| {
                            // Schichtzahl: anklicken zum Eingeben, ziehen zum Blättern
                            ui.spacing_mut().item_spacing.x = 4.0;
                            crate::interface::components::drag_value(&mut state.preview_layer)
                                .range(1..=state.layer_count.0)
                                .speed(0.25)
                                .ui(ui)
                                .on_hover_text(tr!("Click to enter a layer number, drag to scroll. Keys: Up/Down, Page Up/Down, Home/End."));
                            let z = layer_z(raster, state.preview_layer, slice_height);
                            ui.label(format!("/ {} · {}", state.layer_count.0, mm(z)));
                            if ui.small_button(CARET_UP).clicked() {
                                state.preview_layer += 1;
                            }
                            if ui.small_button(CARET_DOWN).clicked() {
                                state.preview_layer = state.preview_layer.saturating_sub(1);
                            }
                            ui.spacing_mut().item_spacing.x = 8.0;

                            ui.separator();
                            if ui.button(cat!(CORNERS_IN, tr!(" Reset View"))).clicked() {
                                state.preview_offset = Vector2::zeros();
                                state.preview_scale = 1.0;
                            }
                            let details = format!("{SIDEBAR} {}", tr!("Layer Details"));
                            ui.toggle_value(&mut app.config.sliced.sidebar, details);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let duration = human_duration(raster.print_time.convert());
                                ui.add_space(2.0);
                                ui.label(format!("{CLOCK} {duration}"));

                                ui.separator();
                                let volume = raster.volume.get::<Centimeter>();
                                ui.label(format!("{DROP} {volume:.2} ml"));

                                ui.take_available_width();
                            });
                        });

                        // Some printers have non square pixels, this option
                        // allows you to select between seeing each pixel as a
                        // square or as the actual shape on the printer.
                        let platform = result.config.platform_resolution;
                        let pixel_aspect = match app.config.sliced.coordinate_space {
                            SlicePreviewCoordinateSpace::ScreenSpace => 1.0,
                            SlicePreviewCoordinateSpace::WorldSpace => {
                                let platform_size = (result.config.platform_size.xy())
                                    .map(|x| x.get::<Milimeter>());
                                let aspect = platform.cast::<f32>().component_div(&platform_size);
                                (aspect.y / aspect.x).recip()
                            }
                        };

                        slice_preview(
                            state,
                            ui,
                            raster,
                            platform,
                            pixel_aspect,
                            &app.config.sliced,
                        );
                    });

                    layer_scrubber(&mut app.state, ctx, slider_rect, raster, slice_height);
                }
                GenericSliceResult::Vector(_) => {
                    ui.add_space(8.0);
                    ui.label(tr!("Vector formats don't yet support previews…"));
                }
            }
        } else {
            Grid::new("slice_operation")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    ui.label(tr!("Slicing"));
                    ui.add(ProgressBar::new(progress.progress()).show_percentage());
                    ui.end_row();

                    let post_process = &slice_operation.post_processing_progress;
                    for i in 0..post_process.count() {
                        let progress = post_process[i].progress();
                        let name = [tr!("Variable Layer Heights"), tr!("Elephant Foot Fixer")][i];
                        if progress > 0.0 {
                            ui.label(name);
                            ui.add(ProgressBar::new(progress).show_percentage());
                            ui.end_row();
                        }
                    }
                });
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("You can start a slice operation by pressing the"));
            ui.code(tr!("Slice"));
            ui.label(tr!("button on the top bar, or with the"));
            ui.code(tr!("Ctrl+R"));
            ui.label(tr!("keyboard shortcut."));
        });
    }

    // ORSA (D5): Hinweis oben in der Schichtansicht
    if let Some(text) = stale {
        let color = crate::interface::theme::warn_text_for(ui.visuals());
        egui::Area::new(egui::Id::new("orsa_stale_slice"))
            .fixed_pos(view_rect.left_top() + egui::vec2(12.0, 12.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(egui::RichText::new(format!("{} {text}", egui_phosphor::regular::WARNING)).color(color));
                });
            });
    }

    // mslicer-ai: Karten wie im Entwurf auch über der Schichtansicht
    cards::ui(app, ctx, view_rect, false);
}

fn slice_preview(
    state: &mut UiState,
    ui: &mut egui::Ui,
    result: &mut RasterSliceResult,
    platform: Vector2<u32>,
    pixel_aspect: f32,
    sliced: &SlicedConfig,
) {
    let flip = matches!(sliced.view, SlicePreviewView::Screen);
    let multisample = sliced.multisample;
    let rotation = sliced.rotation.to_radians();

    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        let available_size = ui.available_size() - Vec2::new(5.0, 5.0);
        let [width, height] = *platform.as_ref();

        Frame::canvas(ui.style())
            .fill(ui.style().visuals.panel_fill)
            .show(ui, |ui| {
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(available_size.x, available_size.y),
                    Sense::drag(),
                );

                let drag = response.drag_delta();
                let aspect = rect.width() / rect.height() * height as f32 / width as f32;
                let preview_scale = state.preview_scale.powi(2);
                state.preview_offset.x -=
                    drag.x / rect.width() * width as f32 / preview_scale * aspect;
                state.preview_offset.y += drag.y / rect.height() * height as f32 / preview_scale;

                if let Some(pointer) = response.hover_pos()
                    && rect.contains(pointer)
                {
                    let dimensions = Vec2::new(width as f32, height as f32);
                    let aspect = rect.width() / rect.height() * dimensions.y / dimensions.x;

                    let scroll = ui.input(|x| x.smooth_scroll_delta);
                    state.preview_scale = (state.preview_scale + scroll.y * 0.01).clamp(0.5, 10.0);

                    if scroll.y != 0.0 {
                        // Scale around the cursor, not the center of the layer
                        let t = (pointer - rect.min) / (rect.max - rect.min) - Vec2::splat(0.5);
                        let delta = (t * Vec2::new(aspect, 1.0) * dimensions)
                            * (preview_scale.recip() - state.preview_scale.powi(-2));
                        state.preview_offset.x += delta.x;
                        state.preview_offset.y -= delta.y;
                    }
                }

                let mut scale = Vector2::repeat(state.preview_scale.powi(2));
                flip.then(|| scale.y *= -1.0);

                state.preview_layer = state.preview_layer.clamp(1, state.layer_count.0);
                let new_preview = if ui.is_rect_visible(rect)
                    && (state.last_preview_layer != state.preview_layer
                        || result.annotations.take_updated())
                {
                    state.last_preview_layer = state.preview_layer;

                    let layer_idx = state.preview_layer - 1;
                    let layer = result.layers[layer_idx].data.clone();
                    let annotations = result.annotations.lock().get_layer(layer_idx);

                    Some((layer, annotations))
                } else {
                    None
                };

                let callback = Callback::new_paint_callback(
                    rect,
                    SlicePreviewRenderCallback {
                        dimensions: platform,
                        offset: state.preview_offset,
                        rotation,
                        aspect: rect.width() / rect.height(),
                        pixel_aspect,
                        scale,
                        new_preview,
                        multisample,
                    },
                );
                ui.painter().add(callback);
            });
    });
}

/// mslicer-ai: Breite der Spalte des Schichtreglers (Regler samt Hintergrund)
const SLIDER_WIDTH: f32 = 30.0;
/// Platz links vom Regler für die Beschriftung am Griff („312 / 620 · 15,60 mm“)
const HANDLE_LABEL_SPACE: f32 = 150.0;
/// oben frei für den Umschalter „3D | Schichten“ (8 px Abstand + ~40 px Höhe + Lücke)
const SWITCH_SPACE: f32 = 56.0;

/// Spalte des Schichtreglers: rechts in der Szene, links neben der Ergebnis-Karte, zwischen dem
/// Umschalter oben und der Schichtleiste unten.
fn slider_rect(view: Rect, result_card: bool) -> Rect {
    let right = view.right() - if result_card { cards::RIGHT_CARD_SPACE } else { cards::MARGIN };
    let bottom = view.bottom() - cards::SLICED_BAR - cards::MARGIN;
    let top = (view.top() + SWITCH_SPACE).min(bottom - 80.0);
    Rect::from_min_max(pos2(right - SLIDER_WIDTH, top), pos2(right, bottom))
}

/// Höchste Schicht mit Modell (sonst die letzte), 1-basiert.
fn top_layer(result: &GenericSliceResult) -> usize {
    let layers = result.layers();
    match result {
        GenericSliceResult::Raster(raster) => (raster.layers.iter())
            .rposition(|l| l.area > 0)
            .map_or(layers, |i| i + 1),
        _ => layers,
    }
    .max(1)
}

/// Höhe der Schicht (1-basiert) in mm: z der Schicht, sonst Schichthöhe × Nummer.
fn layer_z(raster: &RasterSliceResult, layer: usize, slice_height: f32) -> f32 {
    (raster.layers.get(layer.wrapping_sub(1)))
        .map(|l| l.height.get::<Milimeter>())
        .filter(|z| *z > 0.0)
        .unwrap_or(slice_height * layer as f32)
}

/// „15,60 mm“ (Dezimalzeichen nach Sprache).
fn mm(z: f32) -> String {
    let text = format!("{z:.2} mm");
    match crate::i18n::language() {
        crate::i18n::Language::German => text.replace('.', ","),
        crate::i18n::Language::English => text,
    }
}

/// Blättern mit der Tastatur, solange die Schichtansicht aktiv ist und kein Textfeld den Fokus
/// hat: ↑/↓ ±1, Bild↑/↓ ±10, Pos1/Ende erste/letzte Schicht. Läuft vor den Widgets, damit ein
/// fokussierter Regler dieselbe Taste nicht noch einmal auswertet.
fn layer_keys(state: &mut UiState, ctx: &Context) {
    let focused = ctx.memory(|m| m.focused());
    if focused.is_some_and(|id| TextEditState::load(ctx, id).is_some()) {
        return;
    }
    let count = state.layer_count.0.max(1) as i64;
    let mut layer = state.preview_layer as i64;
    ctx.input_mut(|i| {
        let mut key = |key: Key| i.count_and_consume_key(Modifiers::NONE, key) as i64;
        layer += key(Key::ArrowUp) - key(Key::ArrowDown);
        layer += 10 * (key(Key::PageUp) - key(Key::PageDown));
        if key(Key::Home) > 0 {
            layer = 1;
        }
        if key(Key::End) > 0 {
            layer = count;
        }
    });
    state.preview_layer = layer.clamp(1, count) as usize;
}

/// mslicer-ai: senkrechter Schichtregler über der Szene (rechts), mit Beschriftung am Griff.
/// Das Mausrad blättert, solange der Zeiger über dem Regler steht (über der Szene zoomt es).
fn layer_scrubber(state: &mut UiState, ctx: &Context, rect: Rect, result: &mut RasterSliceResult, slice_height: f32) {
    let id = Id::new("mslicer_ai_layer_slider");
    Area::new(id)
        .order(Order::Middle)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ctx, |ui| {
            let visuals = ui.visuals();
            let frame = Frame::new()
                .fill(visuals.panel_fill.gamma_multiply(0.9))
                .stroke(visuals.widgets.noninteractive.bg_stroke)
                .corner_radius(CornerRadius::same(3))
                .inner_margin(Margin::symmetric(0, 6));
            frame.show(ui, |ui| {
                ui.set_width(SLIDER_WIDTH);
                ui.vertical_centered(|ui| {
                    let (slider, handle) = layer_slider(state, ui, result, rect.height() - 14.0);

                    // Mausrad über dem Regler: eine Schicht je Raste (Trackpad: je ~20 px)
                    if slider.contains_pointer() {
                        let acc_id = id.with("scroll");
                        let mut acc = ui.data(|d| d.get_temp::<f32>(acc_id)).unwrap_or(0.0);
                        ui.input_mut(|i| {
                            for event in &i.events {
                                if let Event::MouseWheel { unit, delta, .. } = event {
                                    acc += match unit {
                                        MouseWheelUnit::Point => delta.y / 20.0,
                                        MouseWheelUnit::Line => delta.y,
                                        MouseWheelUnit::Page => delta.y * 10.0,
                                    };
                                }
                            }
                            i.smooth_scroll_delta = Vec2::ZERO;
                            i.raw_scroll_delta = Vec2::ZERO;
                        });
                        let steps = acc.trunc();
                        ui.data_mut(|d| d.insert_temp(acc_id, acc - steps));
                        let layer = state.preview_layer as i64 + steps as i64;
                        state.preview_layer = layer.clamp(1, state.layer_count.0.max(1) as i64) as usize;
                    }

                    // Beschriftung links am Griff, auf eigener Ebene (fängt keine Maus ab)
                    let z = layer_z(result, state.preview_layer, slice_height);
                    let text = format!("{} / {} · {}", state.preview_layer, state.layer_count.0, mm(z));
                    let painter = ctx.layer_painter(LayerId::new(Order::Middle, id.with("label")));
                    let visuals = ui.visuals();
                    let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), visuals.strong_text_color());
                    let size = galley.size() + vec2(12.0, 6.0);
                    let y = handle.clamp(rect.top() + size.y / 2.0, rect.bottom() - size.y / 2.0);
                    let label = Rect::from_center_size(pos2(rect.left() - 6.0 - size.x / 2.0, y), size);
                    painter.rect(
                        label,
                        CornerRadius::same(3),
                        visuals.panel_fill,
                        visuals.widgets.noninteractive.bg_stroke,
                        StrokeKind::Inside,
                    );
                    painter.galley(label.min + vec2(6.0, 3.0), galley, visuals.strong_text_color());
                });
            });
        });
}

/// Senkrechter Regler über alle Schichten mit Markierungen (Inseln); liefert die Antwort des
/// Reglers und die y-Lage des Griffs.
fn layer_slider(state: &mut UiState, ui: &mut egui::Ui, result: &mut RasterSliceResult, height: f32) -> (Response, f32) {
    ui.spacing_mut().slider_width = height;

    let layer_count = state.layer_count.0.max(1);
    let slider = Slider::new(&mut state.preview_layer, 1..=layer_count)
        .vertical()
        .handle_shape(HandleShape::Rect { aspect_ratio: 1.0 })
        .show_value(false)
        .ui(ui)
        .on_hover_text(tr!("Drag or scroll to change the layer"));

    let painter = ui.painter_at(slider.rect);
    let slice = slider.rect.height() / layer_count as f32;

    let visuals = ui.style().interact(&slider);
    let rail = ui.spacing().slider_rail_height;
    let handle_r = slider.rect.width() / 2.5;
    let height = slider.rect.height() - 2.0 * handle_r;
    let pos = |t: f32| slider.rect.center_bottom() - Vec2::Y * (handle_r + height * t);
    let steps = layer_count.saturating_sub(1).max(1) as f32;

    let slider_t = (state.preview_layer.clamp(1, layer_count) - 1) as f32 / steps;
    let handle_inner_r = handle_r - visuals.fg_stroke.width;
    let handle_t = (handle_inner_r + visuals.expansion) / height;

    let annotations = result.annotations.lock();
    for i in 0..layer_count {
        if annotations.contains(i) {
            let t = i as f32 / steps;
            let width = if (slider_t - t).abs() < handle_t {
                handle_inner_r * 2.0 + visuals.expansion
            } else {
                rail
            };

            let rect = Rect::from_center_size(pos(t), Vec2::new(width, slice * 2.0));
            painter.rect_filled(rect, 0, ISLAND_COLOR);
        }
    }
    drop(annotations);

    let rect = Rect::from_center_size(
        pos(slider_t),
        2.0 * Vec2::splat(handle_r + visuals.expansion),
    );
    painter.rect(
        rect,
        visuals.corner_radius,
        Color32::TRANSPARENT,
        visuals.fg_stroke,
        StrokeKind::Inside,
    );
    let handle = pos(slider_t).y;
    (slider, handle)
}

/// mslicer-ai: Kennzahlen des aktuellen Slice-Ergebnisses für die Ergebnis-Karte.
pub(crate) struct Summary {
    pub layers: usize,
    pub print_time: String,
    pub volume_ml: f32,
    pub defect_layers: u64,
    pub vector: bool,
    /// Dauer des Slicens bzw. Ladens
    pub duration: String,
    /// gesliced (sonst aus Datei geladen)
    pub sliced: bool,
    /// Durchsatz (Schichten/s, ggf. Dreiecke/s) als Hinweis zur Dauer
    pub speed: String,
}

pub(crate) fn summary(app: &App) -> Option<Summary> {
    let op = app.slice_operation.as_ref()?;
    let guard = op.result();
    let result = guard.as_ref()?;
    let (duration, sliced) = (result.completion(), result.sliced);
    let secs = result.elapsed.as_secs_f32().max(f32::EPSILON);
    let mut speed = format!("{:.1} {}", result.layers() as f32 / secs, tr!("layers/s"));
    if let Some(triangles) = result.triangles {
        speed += &format!("\n{:.1} {}", triangles as f32 / secs, tr!("triangles/s"));
    }
    Some(match &result.inner {
        GenericSliceResult::Raster(raster) => Summary {
            layers: raster.layers.len(),
            print_time: human_duration(raster.print_time.convert()),
            volume_ml: raster.volume.get::<Centimeter>(),
            defect_layers: error_stats(&raster.layers).map(|x| x.0).unwrap_or(0),
            vector: false,
            duration: duration.clone(),
            sliced,
            speed: speed.clone(),
        },
        _ => Summary {
            layers: 0,
            print_time: String::new(),
            volume_ml: 0.0,
            defect_layers: 0,
            vector: true,
            duration,
            sliced,
            speed,
        },
    })
}

/// mslicer-ai: Inhalt des Menüs „Netz rekonstruieren“ (Fuß der Slice-Ergebnis-Karte).
pub(crate) fn reconstruct_menu(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(tr!("Subsample"));
        crate::interface::components::drag_value(&mut *app.state.reconstruct_subsample)
            .suffix("×")
            .ui(ui);
    });
    ui.separator();

    for mode in ReconstructionMode::ALL {
        if ui.button(mode.name()).clicked() {
            reconstruct_mesh(app, mode);
            ui.close();
        }
    }
}

/// mslicer-ai: Netz aus den Schichten des Raster-Ergebnisses rekonstruieren.
fn reconstruct_mesh(app: &mut App, mode: ReconstructionMode) {
    let Some(op) = app.slice_operation.as_ref() else { return };
    let guard = op.result();
    let Some(result) = guard.as_ref() else { return };
    if let GenericSliceResult::Raster(raster) = &result.inner {
        app.tasks.add(ReconstructMesh::new(
            result.config.clone(),
            raster.layers.clone(),
            mode,
            *app.state.reconstruct_subsample,
        ));
    }
}

/// mslicer-ai: Slice-Ergebnis verwerfen (ohne Rückfrage).
pub(crate) fn unload(app: &mut App) {
    app.slice_operation = None;
    app.state.print_exported = false;
}

/// mslicer-ai: `None` ohne Raster-Ergebnis, sonst ob die Inselerkennung schon lief.
pub(crate) fn islands_state(app: &App) -> Option<bool> {
    let op = app.slice_operation.as_ref()?;
    let guard = op.result();
    match &guard.as_ref()?.inner {
        GenericSliceResult::Raster(raster) => Some(raster.detected_islands),
        _ => None,
    }
}

/// mslicer-ai: Inselerkennung auf dem Slice-Ergebnis starten (Menüband).
pub(crate) fn detect_islands(app: &mut App) {
    let Some(op) = app.slice_operation.as_ref() else { return };
    let mut guard = op.result();
    let Some(result) = guard.as_mut() else { return };
    let resolution = result.config.platform_resolution;
    if let GenericSliceResult::Raster(raster) = &mut result.inner
        && !raster.detected_islands
    {
        raster.detected_islands = true;
        app.tasks.add(IslandDetection::new(resolution, raster.layers.clone(), raster.annotations.clone()));
    }
}

pub(crate) const DETECT_ISLANDS_TIP: &str = DETECT_ISLANDS_DESC;

/// mslicer-ai: aktuelles Slice-Ergebnis als .ctb an einen Netzwerkdrucker senden (Menüband).
pub(crate) fn remote_send(app: &mut App, mainboard: String) {
    let Some(op) = app.slice_operation.as_ref() else { return };
    let data = {
        let guard = op.result();
        let Some(result) = guard.as_ref() else { return };
        let file = result.slice_data().file(
            &Progress::new(),
            &result.config,
            &op.preview(),
            RasterFormat::Ctb(CtbFormat::Encrypted).into(),
        );
        let mut serializer = DynamicSerializer::new();
        file.serialize(&mut serializer, &Progress::new());
        Arc::new(serializer.into_inner())
    };
    name_popup(mainboard, data).open(&mut app.popup);
}

fn name_popup(mainboard_id: String, data: Arc<Vec<u8>>) -> Popup {
    Popup::new(tr!("Remote Send"), move |app, ui| {
        ui.horizontal(|ui| {
            ui.label(tr!("File Name:"));
            ui.text_edit_singleline(&mut app.state.working_filename);
        });

        ui.add_space(5.0);
        ui.label(crate::i18n::tr(FILENAME_POPUP_TEXT));
        ui.add_space(5.0);

        let spacing = ui.style().spacing.item_spacing.x;
        let width = (ui.available_size().x - spacing) / 2.0;
        let min_size = Vec2::new(width, 0.0);

        let mut close = false;
        let id = Id::new(&mainboard_id).with("remote_print");
        ui.centered_and_justified(|ui| {
            Grid::new(id)
                .min_col_width(width)
                .num_columns(2)
                .show(ui, |ui| {
                    close = ui.add(Button::new(tr!("Close")).min_size(min_size)).clicked();
                    if ui.add(Button::new(tr!("Send")).min_size(min_size)).clicked() {
                        close = true;
                        let name = mem::take(&mut app.state.working_filename)
                            .replace([' ', '/'], "_")
                            .replace("..", "");
                        app.remote_print
                            .upload(
                                &mainboard_id,
                                data.clone(),
                                name,
                                RasterFormat::Ctb(CtbFormat::Encrypted),
                            )
                            .unwrap();
                        app.state.print_exported = true;
                    }
                });
        });

        close
    })
}

pub fn save_file(
    config: SliceConfig,
    preview: Arc<RgbaImage>,
    format: Format,
    data: GenericSliceData,
    goo: crate::core::config::printers::GooTarget,
) -> FileDialog {
    FileDialog::save_file(
        (format.name(), &[format.extension()]),
        move |_app, path, tasks| {
            let path = path.with_extension(format.extension());
            let file_name = path.file_name().unwrap().to_string_lossy();
            let mut out = File::create(&path).unwrap();

            tasks.push(Box::new(SaveSliced::new(
                (format, data.clone(), config, preview),
                goo.clone(),
                file_name.into_owned(),
                move |bytes| out.write_all(&bytes).unwrap(),
            )));
        },
    )
}

struct SidebarApp<'a> {
    // :|
    // ill fix it eventually!
    ptr: *mut App,

    state: &'a mut UiState,
    config: &'a mut Config,
    tasks: &'a mut TaskManager,
    popup: &'a mut PopupManager,
}

// todo: do smth abt these args sob
fn sidebar(operation: &SliceOperation, result: &mut SliceResult, app: SidebarApp, ui: &mut Ui) {
    CollapsingHeader::new(tr!("Preview Image"))
        .default_open(true)
        .show(ui, |ui| {
            let mut previews = operation.previews.lock();
            let preview = previews.as_mut().unwrap();
            let mut reset_preview = false;

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button(cat!(SWAP, tr!(" Replace"))).clicked() {
                    let preview_size = app.config.render.preview.size;
                    let task = FileDialog::pick_file(
                        (tr!("Image"), &IMAGE_FORMATS),
                        move |app, path, _tasks| {
                            let format = ImageFormat::from_path(path).unwrap();
                            let file = BufReader::new(File::open(path).unwrap());

                            let image = image::load(file, format).unwrap().resize(
                                preview_size.x,
                                preview_size.y,
                                FilterType::Triangle,
                            );

                            if let Some(operation) = app.slice_operation.as_mut() {
                                operation.add_preview(image.to_rgba8());
                            }
                        },
                    );
                    app.tasks.add(task);
                }

                if ui.button(cat!(TEXT_AA, tr!(" Add Text"))).clicked() {
                    let mut text = String::default();
                    let mut size = 10.0;
                    Popup::new(tr!("Add Text"), move |app, ui| {
                        grid("text").show(ui, |ui| {
                            ui.label(tr!("Text"));
                            ui.text_edit_singleline(&mut text);
                            ui.end_row();

                            ui.label(tr!("Size"));
                            ui.horizontal(|ui| {
                                crate::interface::components::drag_value(&mut size).suffix("%").ui(ui);
                                ui.take_available_width();
                            });
                            ui.end_row();
                        });

                        let mut close = false;
                        ui.centered_and_justified(|ui| {
                            if ui.button(tr!("Composite")).clicked() {
                                if let Some(slice_operation) = app.slice_operation.as_mut()
                                    && let Some(image) = slice_operation.previews.lock().as_mut()
                                {
                                    // todo: dont keep re-parsing
                                    let font =
                                        ab_glyph::FontRef::try_from_slice(UBUNTU_LIGHT).unwrap();
                                    let size = image.image.height() as f32 * size / 100.0;
                                    let color = Rgba([255, 255, 255, 255]);
                                    let new = imageproc::drawing::draw_text(
                                        &*image.image,
                                        color,
                                        0,
                                        0,
                                        size,
                                        &font,
                                        &text,
                                    );

                                    *image = PreviewImage {
                                        image: Arc::new(new),
                                        texture: LazyTextureId::empty(),
                                    };
                                }

                                close = true;
                            }
                        });

                        close
                    })
                    .open(app.popup);
                }

                if operation.interactive_previews.is_some() {
                    ui.separator();
                    let icon = [VECTOR_TWO, VECTOR_THREE][(operation.interactive_previews.is_some()
                        && app.state.preview_mode == PreviewMode::Interactive)
                        as usize];
                    if ui.button(icon).clicked() {
                        app.state.preview_mode = app.state.preview_mode.other();
                        app.state.last_preview_interact = None;
                    }
                }
            });

            ui.add_space(4.0);
            let available = ui.available_width();
            let cursor = if operation.interactive_previews.is_some() {
                [CursorIcon::Grab, CursorIcon::Grabbing]
                    [ui.input(|i| i.pointer.primary_down()) as usize]
            } else {
                CursorIcon::Default
            };

            if let Some(interactive) = &operation.interactive_previews
                && app.state.preview_mode == PreviewMode::Interactive
            {
                let scale_factor = ui.ctx().pixels_per_point();
                let size = (app.config.render.preview.size.cast::<f32>() * scale_factor)
                    .map(|x| x.round() as u32);
                let large_aspect = size.x as f32 / size.y as f32;
                let (response, painter) =
                    ui.allocate_painter(vec2(available, available / large_aspect), Sense::all());

                if interactive.camera.lock().handle_movement(&response, ui) {
                    app.state.last_preview_interact = Some(Instant::now());
                }

                if let Some(last) = app.state.last_preview_interact
                    && last.elapsed() > Duration::from_secs(1)
                {
                    app.state.preview_mode = PreviewMode::Static;
                    reset_preview = true;
                }

                if response.hovered() {
                    ui.input_mut(|i| {
                        // todo: surely there is a better way...
                        i.raw_scroll_delta.y = 0.0;
                        i.smooth_scroll_delta.y = 0.0;
                    });
                }

                let callback = PreviewRenderCallback {
                    app: app.ptr,
                    viewport: Vector2::new(size.x, size.y),
                };

                let rect = response.on_hover_cursor(cursor).rect;
                painter.add(Callback::new_paint_callback(rect, callback));
            } else {
                let (width, height) = (preview.image.width(), preview.image.height());

                let size = vec2(available, available / width as f32 * height as f32);
                let texture =
                    SizedTexture::new(preview.texture.get(ui.ctx(), &preview.image), size);

                let response = Image::new(ImageSource::Texture(texture))
                    .sense(Sense::all())
                    .ui(ui)
                    .on_hover_cursor(cursor)
                    .on_hover_text(LazyText::new(move || format!("{width}×{height}")));

                if response.clicked()
                    || response.drag_started()
                    || (response.hovered() && ui.input(|i| i.smooth_scroll_delta.y != 0.0))
                {
                    app.state.preview_mode = PreviewMode::Interactive;
                }
            }

            reset_preview.then(|| previews.take());
        });

    CollapsingHeader::new(tr!("Slice Preview"))
        .default_open(true)
        .show(ui, |ui| {
            let sliced = &mut app.config.sliced;
            grid("slice_preview").show(ui, |ui| {
                ui.label(tr!("Coordinate Space"));
                ComboBox::from_id_salt("coordinate_space")
                    .selected_text(sliced.coordinate_space.name())
                    .show_ui(ui, |ui| {
                        for mode in SlicePreviewCoordinateSpace::ALL {
                            ui.selectable_value(&mut sliced.coordinate_space, *mode, mode.name());
                        }
                    });
                ui.end_row();

                ui.label(tr!("View Direction"));
                ComboBox::from_id_salt("view")
                    .selected_text(sliced.view.name())
                    .show_ui(ui, |ui| {
                        for view in SlicePreviewView::ALL {
                            ui.selectable_value(&mut sliced.view, *view, view.name());
                        }
                    });
                ui.end_row();

                ui.label(tr!("Rotation"));
                ui.horizontal(|ui| {
                    crate::interface::components::drag_value(&mut sliced.rotation)
                        .range(-180.0..=180.0)
                        .suffix("°")
                        .ui(ui);

                    let mut rotate_by =
                        |angle: f32| sliced.rotation = (sliced.rotation + angle) % 360.0 - 180.0;

                    (ui.button(crate::i18n::tr(ARROW_CLOCKWISE)).clicked()).then(|| rotate_by(270.0));
                    (ui.button(crate::i18n::tr(ARROW_COUNTER_CLOCKWISE)).clicked()).then(|| rotate_by(450.0));
                });
                ui.end_row();

                ui.label(tr!("Anti-Aliasing"));
                ui.horizontal(|ui| {
                    crate::interface::components::drag_value(&mut sliced.multisample)
                        .range(1..=64)
                        .suffix("×")
                        .ui(ui);
                    ui.take_available_width();
                });
                ui.end_row();
            });
        });

    ui.add_space(8.0);
    ui.heading(tr!("Exposure"));

    let mut exposure_changed = false;
    ui.collapsing(tr!("Config"), |ui| {
        grid("exposure").show(ui, |ui| {
            ui.label(tr!("First Layers"));
            exposure_changed |= dragger::height(
                ui,
                result.config.slice_height,
                &mut result.config.first_layers,
            );
            ui.end_row();

            ui.label(tr!("Transition Layers"));
            ui.horizontal(|ui| {
                exposure_changed |= dragger::height(
                    ui,
                    result.config.slice_height,
                    &mut result.config.transition_layers,
                );
                ui.take_available_width();
            });
            ui.end_row();
        });
    });

    ui.collapsing(tr!("Normal Layers"), |ui| {
        exposure_changed |= exposure_config(ui, &mut result.config.exposure_config, true);
    });

    ui.collapsing(tr!("First Layers"), |ui| {
        exposure_changed |= exposure_config(ui, &mut result.config.first_exposure_config, true);
    });

    let raster = result.inner.as_raster_mut().unwrap();
    if exposure_changed {
        for (i, layer) in raster
            .layers
            .iter_mut()
            .enumerate()
            .filter(|(_, l)| !l.unique_exposure)
        {
            layer.exposure = result.config.exposure_config(i as u32).into_owned();
        }
    }

    // todo: disabling exposure override leaves exposure config as is.
    let layer = &mut raster.layers[app.state.preview_layer - 1];
    layer.unique_exposure = collapsing_toggle(
        tr!("Current Layer Override"),
        layer.unique_exposure,
        |ui| {
            ui.add_enabled_ui(layer.unique_exposure, |ui| {
                exposure_changed |= exposure_config(ui, &mut layer.exposure, true);
            });
        },
        true,
        ui,
    );

    // If any exposure setting was changed, recalculate the print time.
    exposure_changed.then(|| raster.print_time = print_time(raster.layers.iter()));
    let layer = &mut raster.layers[app.state.preview_layer - 1];

    ui.add_space(8.0);
    ui.heading(tr!("Analysis"));

    CollapsingHeader::new(tr!("Resin Usage"))
        .default_open(true)
        .show(ui, |ui| {
            let volume = raster.volume.get::<Centimeter>(); // cm³ = ml

            grid("resin_usage")
                .num_columns(3)
                .spacing([30.0, 4.0])
                .show(ui, |ui| {
                    ui.label(tr!("Volume"));
                    ui.label(format!("{volume:.2} mL",));
                    ui.end_row();

                    ui.label(tr!("Mass"));
                    ui.label(format!("{:.2} g", volume * app.config.sliced.resin_density));
                    ui.weak(format!("{:.2} {}", app.config.sliced.resin_density, tr!("g/mL")))
                        .on_hover_text(tr!("Density and price are set with the resin in the ribbon (Slice › Resin)."));
                    ui.end_row();

                    ui.label(tr!("Cost"));
                    let symbol = app.config.sliced.currency.symbol();
                    ui.label(format!(
                        "{}{:.2}",
                        symbol,
                        volume * app.config.sliced.resin_cost / 1000.0
                    ));
                    ui.weak(format!("{:.2} {symbol}/L", app.config.sliced.resin_cost))
                        .on_hover_text(tr!("Density and price are set with the resin in the ribbon (Slice › Resin)."));
                    ui.end_row();
                });
        });

    CollapsingHeader::new(tr!("File Properties"))
        .default_open(true)
        .show(ui, |ui| {
            grid("file").show(ui, |ui| {
                let duration = human_duration(raster.print_time.convert());
                ui.label(tr!("Print Time"));
                ui.horizontal(|ui| {
                    ui.label(duration);
                    ui.take_available_width();
                });
                ui.end_row();

                ui.label(tr!("Layer Height"));
                if let Some(range) = result.variable_layer_thickness {
                    let [min, max] = range.map(|x| x.get::<Micrometer>());
                    ui.label(format!("{} ({min:.0}–{max:.0} μm)", tr!("Variable")));
                } else {
                    let slice_height = result.config.slice_height.get::<Micrometer>();
                    ui.label(format!("{slice_height:.0} μm"));
                }
                ui.end_row();
            });

            ui.visuals_mut().collapsing_header_frame = false;
            ui.collapsing(tr!("Printer"), |ui| {
                grid("file_printer").show(ui, |ui| {
                    let size = result.config.platform_size.map(|x| x.get::<Milimeter>());
                    ui.label(tr!("Size (mm)"));
                    ui.horizontal(|ui| {
                        ui.label(format!("{} × {} × {}", size.x, size.y, size.z));
                        ui.take_available_width();
                    });
                    ui.end_row();

                    let resolution = result.config.platform_resolution;
                    ui.label(tr!("Resolution"));
                    ui.label(format!("{} × {}", resolution.x, resolution.y));
                    ui.end_row();
                });
            })
        });

    ui.collapsing(tr!("Layer Properties"), |ui| {
        grid("layer").show(ui, |ui| {
            let layer_height = layer.height.get::<Milimeter>();
            ui.label(tr!("Layer Height"));
            ui.label(format!("{layer_height:.2} mm"))
                .on_hover_text(format!("{layer_height} mm"));
            ui.end_row();

            ui.label(tr!("Runs"));
            ui.label(crate::i18n::thousands(layer.data.len()));
            ui.end_row();

            let memory = (layer.data.len() * mem::size_of::<Run>()) as f32 / 1024.0; // in KiB
            ui.label(tr!("Memory Usage"));
            ui.horizontal(|ui| {
                if memory > 1024.0 {
                    ui.label(format!("{:.1} MiB", memory / 1024.0));
                } else {
                    ui.label(format!("{memory:.1} KiB"));
                }
                ui.take_available_width();
            });
        });
    });

    ui.collapsing(tr!("Surface Area"), |ui| {
        ui.label(crate::i18n::tr(SURFACE_AREA_DESC));
        ui.add_space(8.0);

        Plot::new("surface_area")
            .width(ui.available_width())
            .allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .view_aspect(3.0)
            .show(ui, |plot| {
                let px_area = result.config.pixel_area();
                let layers = &result.inner.as_raster().unwrap().layers;
                let series = layers
                    .iter()
                    .enumerate()
                    .map(|(x, layer)| {
                        let area = layer.area as f32 * px_area;
                        [(x + 1) as f64, area.get::<Centimeter>() as f64]
                    })
                    .collect::<Vec<_>>();
                plot.add(Line::new("", series).color(Color32::WHITE));
                plot.add(
                    VLine::new("", (app.state.preview_layer - 1) as f32)
                        .color(Color32::RED)
                        .style(LineStyle::Dashed { length: 4.0 }),
                );
            });
    });

    ui.collapsing(tr!("Defects"), |ui| {
        let layers = &result.inner.as_raster().unwrap().layers;
        let mut has_defects = false;

        let defects = (layers.iter())
            .inspect(|x| has_defects |= x.defects > 0)
            .enumerate()
            .map(|(i, x)| [(i + 1) as f64, x.defects as f64])
            .collect::<Vec<_>>();

        if has_defects {
            ui.label(crate::i18n::tr(DEFECT_EXPL));
            ui.add_space(8.0);

            Plot::new("defects")
                .width(ui.available_width())
                .allow_drag(false)
                .allow_zoom(false)
                .allow_scroll(false)
                .allow_boxed_zoom(false)
                .view_aspect(3.0)
                .show(ui, |plot| {
                    plot.add(Line::new("", defects).color(Color32::WHITE));
                    plot.add(
                        VLine::new("", (app.state.preview_layer - 1) as f32)
                            .color(Color32::RED)
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                });
        } else {
            ui.label(tr!("No defects detected while slicing."));
        }
    });
}

fn error_stats(layers: &[Layer]) -> Option<(u64, u64)> {
    let (mut count, mut scan_lines) = (0, 0);
    for layer in layers.iter() {
        count += (layer.defects > 0) as u64;
        scan_lines += layer.defects;
    }

    (count > 0).then_some((count, scan_lines))
}
