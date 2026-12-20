use std::num::NonZero;

use common::units::Milimeter;
use encase::{DynamicUniformBuffer, ShaderSize, ShaderType};
use nalgebra::{Matrix4, Vector2, Vector3};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, BlendState, BufferBinding,
    BufferBindingType, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoder,
    CompareFunction, DepthBiasState, DepthStencilState, Device, Face, FragmentState, IndexFormat,
    LoadOp, Operations, PipelineLayoutDescriptor, PrimitiveState, RenderPass,
    RenderPassColorAttachment, RenderPassDepthStencilAttachment, RenderPassDescriptor,
    RenderPipeline, RenderPipelineDescriptor, ShaderStages, StencilFaceState, StencilState,
    StoreOp, TextureFormat, VertexState,
};

use crate::{
    core::{App, config::render::RenderStyle, project::model::ModelId, state::Tool, visible_faces},
    include_shader,
    render::{
        Gcx, VERTEX_BUFFER_LAYOUT,
        util::ResizingBuffer,
        workspace::model::{MultiStage, OVERHANG_DAMPED, RISK_RED, RISK_YELLOW, SUPPORT_COLOR, selected::Selected},
    },
};

pub struct BasePass {
    /// Eine Pipeline für beide Seiten (`front_facing` im Shader) oder – unter DX12 – zwei:
    /// Vorder- und Rückseiten getrennt per Culling, siehe [`BasePass::create`].
    pipelines: Vec<RenderPipeline>,
    group_layout: BindGroupLayout,
}

pub struct BaseResources {
    uniform: ResizingBuffer,
    uniform_offsets: Vec<u32>,
    selected: ResizingBuffer,
    bind_group: Option<BindGroup>,
}

#[derive(ShaderType, Clone)]
struct Uniforms {
    transform: Matrix4<f32>,
    model_transform: Matrix4<f32>,
    build_volume: Vector3<f32>,
    model_color: Vector3<f32>,
    render_style: u32,
    overhang_angle: f32,
    id: u32,
    selected: Vector2<u32>, // start, length
    /// mslicer-ai: Bereiche der Sichtflächen (start, length) im selben Speicherpuffer
    visible: Vector2<u32>,
    /// mslicer-ai: Fläche unter dem Zeiger im Wahlmodus (start, length)
    preview: Vector2<u32>,
    /// mslicer-ai: Kontrastfarbe der Markierung und zweiter Ton der Schraffur (sRGB)
    mark_color: Vector3<f32>,
    mark_alt: Vector3<f32>,
    /// ORSA: Risiko-Overlay – Bereiche gelb und rot, pulsierende Zone (start, length)
    risk_yellow: Vector2<u32>,
    risk_red: Vector2<u32>,
    pulse: Vector2<u32>,
    /// ORSA: ausgeblendete Dreiecke [start, end) (Querstreben bei „Streben“ aus)
    hide: Vector2<u32>,
    /// ORSA: Stärke des Pulses (0–1), Deckkraft der Überhang-Tönung (gedämpft bei Risiken),
    /// Punktraster der Risiko-Färbung (1 = Modell, 0 = Stützen: flächig)
    pulse_level: f32,
    overhang_mix: f32,
    risk_dots: u32,
    /// ORSA: Farben des Risiko-Overlays (sRGB, [`RISK_YELLOW`], [`RISK_RED`])
    risk_yellow_color: Vector3<f32>,
    risk_red_color: Vector3<f32>,
    /// ORSA: „Zeigen“ einer verdeckten Zone – diese Bereiche (Verdecker) stark durchscheinend
    /// zeichnen (Punktraster; die pulsierende Zone bleibt voll), (start, length)
    fade: Vector2<u32>,
    /// ORSA: Wände gebohrter Löcher (start, length) und ihre Farbe (sRGB, Loch-Farbe)
    hole_wall: Vector2<u32>,
    hole_color: Vector3<f32>,
    /// ORSA: Stärke des Risiko-Overlays (1 = voll, < 1 gedimmt Richtung Modellfarbe; derzeit
    /// immer voll, auch bei offener Loch-Vorschau). Die gezeigte Zone (`pulse`) bleibt immer voll.
    risk_dim: f32,
}

/// Bereiche des Risiko-Overlays für ein Modell: Modell [gelb, rot], Stützen [gelb, rot] und die
/// pulsierende Zone (Modell, Stützen).
#[derive(Default)]
struct RiskRanges {
    model: [Vec<[u32; 2]>; 2],
    supports: [Vec<[u32; 2]>; 2],
    zone: Option<(Vec<[u32; 2]>, Vec<[u32; 2]>)>,
}

/// Bereiche je Zeichnung im Speicherpuffer (sortiert, ohne Überlappung, `[start, end)`).
#[derive(Default)]
struct Ranges {
    selected: Vec<[u32; 2]>,
    visible: Vec<[u32; 2]>,
    preview: Vec<[u32; 2]>,
    risk_yellow: Vec<[u32; 2]>,
    risk_red: Vec<[u32; 2]>,
    pulse: Vec<[u32; 2]>,
    fade: Vec<[u32; 2]>,
    hole_wall: Vec<[u32; 2]>,
}

impl BasePass {
    /// `split_faces` (DX12): FXC übersetzt den Fragment-Shader mit `front_facing` und
    /// `primitive_index` nicht (error X4576 – naga legt SV_IsFrontFace vor SV_PrimitiveID, FXC
    /// verlangt es umgekehrt). Dann zeichnen `frag_front`/`frag_back` die Seiten getrennt.
    pub fn create(device: &Device, texture: TextureFormat, split_faces: bool) -> Self {
        let shader = device
            .create_shader_module(include_shader!("workspace/model/base.wgsl", "common.wgsl"));

        let group_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: Some(Uniforms::SHADER_SIZE),
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: NonZero::new(8),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&group_layout],
            push_constant_ranges: &[],
        });

        let targets = [
            // target
            Some(ColorTargetState {
                format: texture,
                blend: Some(BlendState::ALPHA_BLENDING),
                write_mask: ColorWrites::all(),
            }),
            // model
            Some(ColorTargetState {
                format: TextureFormat::Rg32Uint,
                blend: None,
                write_mask: ColorWrites::all(),
            }),
            // normals
            Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::all(),
            }),
        ];
        let variants: &[(&str, Option<Face>)] = if split_faces {
            &[
                ("frag_front", Some(Face::Back)),
                ("frag_back", Some(Face::Front)),
            ]
        } else {
            &[("frag", None)]
        };
        let pipelines = (variants.iter())
            .map(|&(entry_point, cull_mode)| {
                device.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("Model"),
                    layout: Some(&pipeline_layout),
                    vertex: VertexState {
                        module: &shader,
                        entry_point: None,
                        buffers: &[VERTEX_BUFFER_LAYOUT],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(FragmentState {
                        module: &shader,
                        entry_point: Some(entry_point),
                        targets: &targets,
                        compilation_options: Default::default(),
                    }),
                    primitive: PrimitiveState {
                        cull_mode,
                        ..Default::default()
                    },
                    depth_stencil: Some(DepthStencilState {
                        format: TextureFormat::Depth32Float,
                        depth_write_enabled: true,
                        depth_compare: CompareFunction::Less,
                        stencil: StencilState {
                            front: StencilFaceState::IGNORE,
                            back: StencilFaceState::IGNORE,
                            read_mask: 0,
                            write_mask: 0,
                        },
                        bias: DepthBiasState {
                            constant: 0,
                            slope_scale: 0.0,
                            clamp: 0.0,
                        },
                    }),
                    multisample: Default::default(),
                    multiview: None,
                    cache: None,
                })
            })
            .collect();

        Self {
            pipelines,
            group_layout,
        }
    }

    fn render_pass<'a>(
        &self,
        encoder: &'a mut CommandEncoder,
        multi: &MultiStage,
    ) -> RenderPass<'a> {
        encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("Model"),
            color_attachments: &[
                Some(RenderPassColorAttachment {
                    view: &multi.target_a,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                    depth_slice: None,
                }),
                Some(RenderPassColorAttachment {
                    view: &multi.model_target,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color {
                            r: u32::MAX as f64,
                            g: u32::MAX as f64,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: StoreOp::Store,
                    },
                    depth_slice: None,
                }),
                Some(RenderPassColorAttachment {
                    view: &multi.normal_target,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                    depth_slice: None,
                }),
            ],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &multi.depth_target,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        })
    }

    pub fn paint(&self, encoder: &mut CommandEncoder, app: &mut App, multi: &MultiStage) {
        let resources = &multi.base;
        let Some(bind_group) = &resources.bind_group else {
            return;
        };

        let mut render_pass = self.render_pass(encoder, multi);
        let indexes: Vec<usize> = (app.project.models.iter().enumerate())
            .filter(|(_, x)| !x.hidden)
            .map(|(idx, _)| idx)
            .collect();

        for pipeline in &self.pipelines {
            render_pass.set_pipeline(pipeline);

            let mut i = 0;
            for &idx in &indexes {
                render_pass.set_bind_group(0, bind_group, &[resources.uniform_offsets[i]]);
                i += 1;

                let model = &app.project.models[idx];
                let buffers = model.try_get_buffers().unwrap();
                render_pass.set_vertex_buffer(0, buffers.vertex_buffer.slice(..));
                render_pass.set_index_buffer(buffers.index_buffer.slice(..), IndexFormat::Uint32);
                render_pass.draw_indexed(0..(model.mesh.face_count() as u32 * 3), 0, 0..1);

                // mslicer-ai: in der Lage-Vorschau keine Stützen der alten Lage (wie in `prepare`)
                let previewed = crate::system::live::preview_of(app, model.id).is_some();
                if let Some((buffers, count)) =
                    model.supports.try_get_buffers().filter(|_| !previewed)
                {
                    render_pass.set_bind_group(0, bind_group, &[resources.uniform_offsets[i]]);
                    i += 1;

                    render_pass.set_vertex_buffer(0, buffers.vertex_buffer.slice(..));
                    render_pass
                        .set_index_buffer(buffers.index_buffer.slice(..), IndexFormat::Uint32);
                    render_pass.draw_indexed(0..count, 0, 0..1);
                }
            }
        }
    }

    pub fn paint_preview(&self, encoder: &mut CommandEncoder, app: &mut App, multi: &MultiStage) {
        let (Some(bind_group), Some(Some(interactive))) = (
            &multi.base.bind_group,
            (app.slice_operation.as_ref()).map(|x| x.interactive_previews.as_ref()),
        ) else {
            return;
        };

        let mut render_pass = self.render_pass(encoder, multi);
        for pipeline in &self.pipelines {
            render_pass.set_pipeline(pipeline);

            for (i, model) in interactive.models.iter().enumerate() {
                render_pass.set_bind_group(0, bind_group, &[multi.base.uniform_offsets[i]]);

                let buffers = &model.mesh;
                render_pass.set_vertex_buffer(0, buffers.vertex_buffer.slice(..));
                render_pass.set_index_buffer(buffers.index_buffer.slice(..), IndexFormat::Uint32);
                render_pass.draw_indexed(0..(model.faces as u32 * 3), 0, 0..1);
            }
        }
    }
}

impl BaseResources {
    pub fn new(gcx: &Gcx) -> Self {
        let device = &gcx.device;
        let uniform = ResizingBuffer::new(device, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let selected = ResizingBuffer::new(device, BufferUsages::STORAGE | BufferUsages::COPY_DST);

        Self {
            uniform,
            selected,
            uniform_offsets: Vec::new(),
            bind_group: None,
        }
    }

    fn recreate_bind_group(&mut self, gcx: &Gcx, layout: &BindGroupLayout) {
        let bind_group = gcx.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &self.uniform,
                        offset: 0,
                        size: Some(Uniforms::SHADER_SIZE),
                    }),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: &self.selected,
                        offset: 0,
                        size: None,
                    }),
                },
            ],
        });

        self.bind_group.replace(bind_group);
    }

    fn write_uniforms(
        &mut self,
        gcx: &Gcx,
        app: &mut App,
        layout: &BindGroupLayout,
        mut callback: impl FnMut(&mut App, &Gcx, ModelId) -> Vec<(Uniforms, Ranges)>,
    ) {
        self.uniform_offsets.clear();

        let mut uniform_buffer = DynamicUniformBuffer::new(Vec::new());
        let mut selected_words = Vec::new();

        let ids = (app.project.models.iter_mut())
            .filter(|x| !x.hidden)
            .map(|x| x.id)
            .collect::<Vec<_>>();

        for model_id in ids {
            let model = app.project.model(model_id).unwrap();
            model.get_buffers(&gcx.device);
            model.supports.get_buffers(&gcx.device);

            for (mut uniform, r) in callback(app, gcx, model_id) {
                let mut push = |v: &[[u32; 2]]| {
                    let span = Vector2::new(selected_words.len(), v.len()).cast();
                    selected_words.extend_from_slice(v);
                    span
                };
                uniform.selected = push(&r.selected);
                uniform.visible = push(&r.visible);
                uniform.preview = push(&r.preview);
                uniform.risk_yellow = push(&r.risk_yellow);
                uniform.risk_red = push(&r.risk_red);
                uniform.pulse = push(&r.pulse);
                uniform.fade = push(&r.fade);
                uniform.hole_wall = push(&r.hole_wall);

                let offset = uniform_buffer.write(&uniform);
                self.uniform_offsets.push(offset.unwrap() as u32);
            }
        }

        selected_words.resize(selected_words.len().max(1), [0; 2]);
        let uniform = self.uniform.write(gcx, &uniform_buffer.into_inner());
        let selected = self.selected.write_slice(gcx, &selected_words);

        if !self.uniform_offsets.is_empty() && (uniform || selected) {
            self.recreate_bind_group(gcx, layout);
        }
    }

    pub fn prepare(
        &mut self,
        gcx: &Gcx,
        app: &mut App,
        pass: &BasePass,
        view_projection: Matrix4<f32>,
    ) {
        let render_style = app.config.render.style as u32;
        let build_volume = (app.project.slice_config)
            .platform_size
            .map(|x| x.get::<Milimeter>());

        let (show_overhang, overhang_angle) = app.config.render.overhangs;
        let overhang_angle = show_overhang.then_some(overhang_angle);
        let overhang_angle = overhang_angle
            .map(|x| x.to_radians())
            .unwrap_or(f32::from_bits(u32::MAX));

        // ORSA: Risiko-Overlay (Schalter „Risiken“) und Puls einer gezeigten Zone
        let now = std::time::Instant::now();
        // (nicht im Wahlmodus „Sichtflächen“ – dort zählen nur die Markierungen)
        let show_risks = !app.state.risks_hidden && app.state.face_pick.is_none();
        let focus = app.state.risk_focus.as_ref().and_then(|f| f.pulse(now).map(|p| (f.clone(), p)));
        // verdeckte Zone: ihre Verdecker (Modelle, Stützen, Streben, Raft) durchscheinend,
        // solange sie pulsiert
        let see_through = (focus.as_ref())
            .filter(|(f, _)| !f.glide && !f.see_through.is_empty())
            .map(|(f, _)| f.see_through.clone())
            // ORSA: „Zeigen“ eines Lochs – Stützen und Raft im Blickweg (U6)
            .or_else(|| (app.state.hole_focus.as_ref()).filter(|f| !f.glide && !f.see_through.is_empty()).map(|f| f.see_through.clone()));
        let show_braces = app.config.ui.show_braces;
        // Überhänge gedämpft, solange das Overlay etwas färbt (Farben nicht verwechselbar)
        let overhang_mix = if show_risks && crate::interface::risk_overlay::any_colored(app) { OVERHANG_DAMPED } else { 1.0 };
        // ORSA: Lochwände dezent in der Loch-Farbe (Reiter Ausrichten und Stützen)
        let hole_walls = app.state.show_hole_walls;
        let c = crate::interface::holes::HOLE_CYAN;
        let hole_color = Vector3::new(c.r(), c.g(), c.b()).map(|x| x as f32 / 255.0);

        self.write_uniforms(gcx, app, &pass.group_layout, |app, gcx, model_id| {
            // mslicer-ai: Lage-Vorschau des Assistenten – in der Vorschau-Lage, gelb getönt
            let preview = crate::system::live::preview_of(app, model_id).map(|p| p.transform);
            let model = app.project.model(model_id).unwrap();
            model.get_buffers(&gcx.device);

            let model_transform = preview.flatten().unwrap_or(*model.mesh.transformation_matrix());
            let mut model_color: Vector3<f32> = model.color.to_srgb().into();
            if preview.is_some() {
                model_color = model_color * 0.3 + Vector3::new(0.95, 0.74, 0.25) * 0.7;
            }
            let (mark_color, mark_alt) = visible_faces::mark_colors(model.color);
            let base = Uniforms {
                transform: view_projection * model_transform,
                model_transform,
                build_volume,
                model_color,
                render_style,
                overhang_angle,
                id: model.id.raw(),
                selected: Vector2::zeros(),
                visible: Vector2::zeros(),
                preview: Vector2::zeros(),
                mark_color,
                mark_alt,
                risk_yellow: Vector2::zeros(),
                risk_red: Vector2::zeros(),
                pulse: Vector2::zeros(),
                hide: Vector2::zeros(),
                pulse_level: 0.0,
                overhang_mix,
                risk_dots: 1,
                risk_yellow_color: RISK_YELLOW.into(),
                risk_red_color: RISK_RED.into(),
                fade: Vector2::zeros(),
                hole_wall: Vector2::zeros(),
                hole_color,
                // ORSA: auch bei offener Loch-Vorschau voll (P9a) – die Zonen, um die es in der
                // Vorschau geht (z. B. Saugnapf), stehen dauerhaft in ihrer Stufenfarbe mit
                // Punktraster, nicht blass Richtung Modellfarbe
                risk_dim: 1.0,
            };

            // mslicer-ai: im Sichtflächen-Modus statt des Dreiecks die ganze Fläche als Vorschau
            let picking = app.state.face_pick.as_ref().filter(|p| p.model == model.id);
            let mut selected = Selected::default();
            if app.state.tool == Tool::Orient
                && app.state.face_pick.is_none()
                && let Some(hover) = app.state.hovered_geometry
                && !hover.support
                && hover.model == model.id
            {
                selected.set_selected(hover.face);
            }
            let visible = match picking {
                Some(p) => p.marked_ranges().to_vec(),
                None if app.config.render.visible_faces => visible_faces::ranges(&model.visible_faces),
                None => Vec::new(),
            };
            let hover = picking.map(|p| p.hover_ranges().to_vec()).unwrap_or_default();

            // ORSA: Risiko-Overlay nicht in der Lage-Vorschau (Karte gehört zur alten Lage)
            let pulse = focus.as_ref().filter(|(f, _)| f.model == model.id && preview.is_none());
            // Bereiche aus dem gecachten Overlay (gebaut nur bei neuer Karte bzw. neuem Netz)
            let mut overlay = RiskRanges::default();
            if preview.is_none()
                && app.state.face_pick.is_none()
                && (show_risks || pulse.is_some())
                && let Some(o) = model.supports.overlay()
            {
                let zone = pulse.and_then(|(f, _)| o.zone(f.zone));
                if show_risks {
                    overlay = RiskRanges { model: o.model.clone(), supports: o.supports.clone(), zone: None };
                } else if let Some(z) = zone {
                    // Overlay ausgeschaltet: die gezeigte Zone trotzdem in ihrer Stufenfarbe
                    let k = (z.level == Some(supportgen::risk::Level::Red)) as usize;
                    overlay.model[k] = z.model.clone();
                    overlay.supports[k] = z.supports.clone();
                }
                overlay.zone = zone.map(|z| (z.model.clone(), z.supports.clone()));
            }
            let pulse_level = pulse.map_or(0.0, |(_, p)| *p);
            let [yellow, red] = std::mem::take(&mut overlay.model);
            let ranges = Ranges {
                selected: selected.into_inner(),
                visible,
                preview: hover,
                risk_yellow: yellow,
                risk_red: red,
                pulse: overlay.zone.as_mut().map(|z| std::mem::take(&mut z.0)).unwrap_or_default(),
                // nicht in der Lage-Vorschau
                fade: if preview.is_none() && see_through.as_ref().is_some_and(|s| s.model(model.id)) {
                    vec![[0, model.mesh.face_count() as u32]]
                } else {
                    Vec::new()
                },
                hole_wall: if hole_walls { model.holes.wall_ranges().to_vec() } else { Vec::new() },
            };
            let mut out = vec![(Uniforms { pulse_level, ..base.clone() }, ranges)];

            // mslicer-ai: Lage-Vorschau – die Stützen passen zur alten Lage, nicht zum gekippten
            // Vorschaumodell: ausblenden (werden nach dem Übernehmen neu erzeugt)
            if preview.is_none() && model.supports.get_buffers(&gcx.device).is_some() {
                // Querstreben nur in der Anzeige ausblenden (Slicen nutzt dasselbe Netz ganz)
                let hide = model.supports.hidden_faces(show_braces);
                let (mesh, support_faces) = model.supports.mesh().as_ref().unwrap();
                let model_transform = mesh.transformation_matrix();
                let uniform = Uniforms {
                    transform: view_projection * model_transform,
                    model_transform: *model_transform,
                    model_color: SUPPORT_COLOR.into(),
                    id: base.id | 1 << 31,
                    overhang_angle: f32::from_bits(0xFFFFFFFF),
                    hide: hide.map_or(Vector2::zeros(), |r| Vector2::new(r.start, r.end)),
                    pulse_level,
                    risk_dots: 0,
                    ..base
                };

                let mut selected = Selected::default();
                for support in app.state.selected_supports.for_model(model.id) {
                    if let Some(faces) = support_faces.of(support.raw()) {
                        selected.set_selected_range(faces.into());
                    }
                }

                let [yellow, red] = std::mem::take(&mut overlay.supports);
                let ranges = Ranges {
                    selected: selected.into_inner(),
                    risk_yellow: yellow,
                    risk_red: red,
                    pulse: overlay.zone.take().map(|z| z.1).unwrap_or_default(),
                    fade: see_through.as_ref().map(|s| s.support_ranges(model.id).to_vec()).unwrap_or_default(),
                    ..Default::default()
                };
                out.push((uniform, ranges));
            }

            out
        });
    }

    pub fn prepare_preview(
        &mut self,
        gcx: &Gcx,
        app: &mut App,
        pass: &BasePass,
        view: Matrix4<f32>,
    ) {
        let Some(Some(interactive)) =
            (app.slice_operation.as_ref()).map(|x| x.interactive_previews.as_ref())
        else {
            return;
        };

        self.uniform_offsets.clear();

        let mut uniform_buffer = DynamicUniformBuffer::new(Vec::new());
        let mut selected_words = Vec::new();

        for model in interactive.models.iter() {
            let uniform = Uniforms {
                transform: view * model.transform,
                model_transform: model.transform,
                build_volume: Vector3::repeat(f32::MAX),
                model_color: model.color.into(),
                render_style: RenderStyle::Rendered as u32,
                overhang_angle: f32::from_bits(0xFFFFFFFF),
                id: 0,
                selected: Vector2::zeros(),
                visible: Vector2::zeros(),
                preview: Vector2::zeros(),
                mark_color: Vector3::zeros(),
                mark_alt: Vector3::zeros(),
                risk_yellow: Vector2::zeros(),
                risk_red: Vector2::zeros(),
                pulse: Vector2::zeros(),
                hide: Vector2::zeros(),
                pulse_level: 0.0,
                overhang_mix: 1.0,
                risk_dots: 0,
                risk_yellow_color: RISK_YELLOW.into(),
                risk_red_color: RISK_RED.into(),
                fade: Vector2::zeros(),
                hole_wall: Vector2::zeros(),
                hole_color: Vector3::zeros(),
                risk_dim: 1.0,
            };

            let selected = Selected::default().into_inner();
            selected_words.extend_from_slice(&selected);

            let offset = uniform_buffer.write(&uniform);
            self.uniform_offsets.push(offset.unwrap() as u32);
        }

        selected_words.resize(selected_words.len().max(1), [0; 2]);
        let uniform = self.uniform.write(gcx, &uniform_buffer.into_inner());
        let selected = self.selected.write_slice(gcx, &selected_words);

        if !self.uniform_offsets.is_empty() && (uniform || selected) {
            self.recreate_bind_group(gcx, &pass.group_layout);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga;

    /// Shader gültig (naga) und `Context` im Shader genauso groß wie [`Uniforms`] (gleiche
    /// Felder in gleicher Reihenfolge, sonst liest der Shader verschobene Werte).
    #[test]
    fn shader_valid_and_matches_uniforms() {
        let src = concat!(
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/workspace/model/base.wgsl")),
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/common.wgsl"))
        );
        let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        let mut v = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
        v.validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
        let (span, last) = (module.types.iter())
            .find_map(|(_, t)| match (&t.inner, t.name.as_deref()) {
                (naga::TypeInner::Struct { span, members }, Some("Context")) => Some((*span, members.last()?.name.clone())),
                _ => None,
            })
            .expect("struct Context");
        assert_eq!(u64::from(span), Uniforms::SHADER_SIZE.get());
        assert_eq!(last.as_deref(), Some("risk_dim"));
    }
}
