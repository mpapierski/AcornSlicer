//! wgpu pipelines that draw the bed and plate objects into any colour target.

use crate::{OrbitCamera, Picture};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use crate::preview::{LayerVertex, PreviewBuffers, PreviewMesh, vertex_buffer};
use mesh::{ObjectId, Plate};
use std::collections::HashMap;
use std::sync::Arc;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Background colour behind the bed (non-linear, matches the UI chrome).
pub const CLEAR_COLOR: [f32; 3] = [0.25, 0.25, 0.265];

/// What to draw: the plate plus UI state that affects the image.
#[derive(Clone, Copy)]
pub struct SceneView<'a> {
    pub plate: &'a Plate,
    pub area: Option<&'a slicer::PrintArea>,
    pub selected: Option<ObjectId>,
    pub mode: ViewMode,
}

impl<'a> SceneView<'a> {
    /// The plate's meshes, as in the Prepare tab.
    pub fn prepare(plate: &'a Plate, selected: Option<ObjectId>) -> Self {
        Self {
            plate,
            area: None,
            selected,
            mode: ViewMode::Prepare,
        }
    }
}

#[derive(Clone, Copy)]
pub enum ViewMode {
    /// Shaded meshes with the selection highlighted.
    Prepare,
    /// Sliced layers instead of meshes.
    Preview(PreviewView),
    /// Isolate one intermediate artifact at the layer slider's current height.
    Inspect(PreviewView, crate::Inspection),
    /// Only what [`Renderer::set_picture`] got.
    Picture,
    /// Draw plate layers with per-move metrics, across all scheduled objects.
    Colored(PreviewView, crate::ColorMode),
    /// Show print history through the zero-based current move, inclusive.
    Playback {
        view: PreviewView,
        current: usize,
        show_travel: bool,
        color: crate::ColorMode,
    },
}

/// Which slices to show in the Preview tab.
#[derive(Clone, Copy)]
pub struct PreviewView {
    /// The generation passed to [`Renderer::upload_preview`]. Layers are only
    /// drawn while it matches the uploaded one, so stale slices never show.
    pub generation: u64,
    /// Layers `0..=top_layer` are drawn; `top_layer` is highlighted.
    pub top_layer: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    light_dir: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ObjectUniform {
    offset: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MeshVertex {
    position: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub(crate) struct FlatVertex {
    pub position: [f32; 3],
    pub color: [f32; 4],
}

/// GPU copy of a sliced plate: buffers plus per-layer offsets.
struct GpuPreview {
    generation: u64,
    buffers: PreviewBuffers,
}

struct GpuMesh {
    source: Arc<mesh::Mesh>,
    buffer: wgpu::Buffer,
    vertex_count: u32,
}

struct BedGeometry {
    area: Option<slicer::PrintArea>,
    bed_size: [f32; 2],
    fill: wgpu::Buffer,
    fill_count: u32,
    lines: wgpu::Buffer,
    line_count: u32,
}

struct Targets {
    size: (u32, u32),
    depth: wgpu::TextureView,
    msaa: Option<wgpu::TextureView>,
}

/// Owns pipelines and GPU copies of meshes. Create one per device and colour format.
pub struct Renderer {
    color_format: wgpu::TextureFormat,
    sample_count: u32,
    mesh_pipeline: wgpu::RenderPipeline,
    layer_pipeline: wgpu::RenderPipeline,
    path_pipeline: wgpu::RenderPipeline,
    motion_pipeline: wgpu::RenderPipeline,
    preview_uniforms: wgpu::Buffer,
    preview_bind_group: wgpu::BindGroup,
    preview: Option<GpuPreview>,
    picture: Option<Picture>,
    fill_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    frame_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    object_layout: wgpu::BindGroupLayout,
    object_buffer: wgpu::Buffer,
    object_bind_group: wgpu::BindGroup,
    object_capacity: usize,
    object_stride: u64,
    meshes: HashMap<ObjectId, GpuMesh>,
    bed: Option<BedGeometry>,
    targets: Option<Targets>,
}

impl Renderer {
    /// `sample_count` is the MSAA level (1 or 4 are always supported for the
    /// formats used here).
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat, sample_count: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let uniform_entry = |dynamic| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame layout"),
            entries: &[uniform_entry(false)],
        });
        let object_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("object layout"),
            entries: &[uniform_entry(true)],
        });

        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame uniform"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame bind group"),
            layout: &frame_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            }],
        });

        let align = device.limits().min_uniform_buffer_offset_alignment as u64;
        let object_stride = (size_of::<ObjectUniform>() as u64).div_ceil(align) * align;
        let (object_buffer, object_bind_group) =
            Self::create_object_buffer(device, &object_layout, object_stride, 16);

        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh pipeline layout"),
            bind_group_layouts: &[Some(&frame_layout), Some(&object_layout)],
            immediate_size: 0,
        });
        let flat_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("flat pipeline layout"),
            bind_group_layouts: &[Some(&frame_layout)],
            immediate_size: 0,
        });

        let mesh_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
        let layer_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4, 2 => Unorm8x4];
        let flat_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let multisample = wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };
        let depth = |write: bool, bias: wgpu::DepthBiasState| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(write),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias,
        };

        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                        topology: wgpu::PrimitiveTopology,
                        depth_state: wgpu::DepthStencilState,
                        blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(depth_state),
                multisample,
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        fn vertices<T>(attributes: &[wgpu::VertexAttribute]) -> Option<wgpu::VertexBufferLayout<'_>> {
            Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<T>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            })
        }
        let mesh_pipeline = pipeline(
            "mesh pipeline",
            &mesh_layout,
            "vs_mesh",
            "fs_mesh",
            &[vertices::<MeshVertex>(&mesh_attrs)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(true, Default::default()),
            None,
        );
        let layer_pipeline = pipeline(
            "layer pipeline",
            &mesh_layout,
            "vs_layer",
            "fs_layer",
            &[vertices::<LayerVertex>(&layer_attrs)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(true, Default::default()),
            None,
        );
        let stroke = wgpu::VertexBufferLayout {
            array_stride: size_of::<crate::paths::Stroke>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Unorm8x4],
        };
        let metrics = wgpu::VertexBufferLayout {
            array_stride: 4,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![3 => Unorm8x4],
        };
        let path_pipeline = pipeline(
            "extrusion paths",
            &mesh_layout,
            "vs_path",
            "fs_layer",
            &[Some(stroke.clone())],
            wgpu::PrimitiveTopology::TriangleList,
            depth(true, Default::default()),
            None,
        );
        let motion_pipeline = pipeline(
            "ordered moves",
            &mesh_layout,
            "vs_motion",
            "fs_layer",
            &[Some(stroke), Some(metrics)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(true, Default::default()),
            None,
        );
        // Slot 0: plain layers. Slot 1: the highlighted top layer.
        let (preview_uniforms, preview_bind_group) =
            Self::create_object_buffer(device, &object_layout, object_stride, 2);
        // The bed surface is pushed back so objects resting on z=0 and the
        // grid lines win the depth test.
        let fill_pipeline = pipeline(
            "bed fill pipeline",
            &flat_layout,
            "vs_flat",
            "fs_flat",
            &[vertices::<FlatVertex>(&flat_attrs)],
            wgpu::PrimitiveTopology::TriangleList,
            depth(
                true,
                wgpu::DepthBiasState {
                    constant: 4,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            ),
            None,
        );
        let line_pipeline = pipeline(
            "bed line pipeline",
            &flat_layout,
            "vs_flat",
            "fs_flat",
            &[vertices::<FlatVertex>(&flat_attrs)],
            wgpu::PrimitiveTopology::LineList,
            depth(false, Default::default()),
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );

        Self {
            color_format,
            sample_count,
            mesh_pipeline,
            layer_pipeline,
            path_pipeline,
            motion_pipeline,
            preview_uniforms,
            preview_bind_group,
            preview: None,
            picture: None,
            fill_pipeline,
            line_pipeline,
            frame_buffer,
            frame_bind_group,
            object_layout,
            object_buffer,
            object_bind_group,
            object_capacity: 16,
            object_stride,
            meshes: HashMap::new(),
            bed: None,
            targets: None,
        }
    }

    pub fn color_format(&self) -> wgpu::TextureFormat {
        self.color_format
    }

    fn create_object_buffer(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        stride: u64,
        capacity: usize,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("object uniforms"),
            size: stride * capacity as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("object bind group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<ObjectUniform>() as u64),
                }),
            }],
        });
        (buffer, bind_group)
    }

    /// Uploads new meshes and frees ones no longer on the plate.
    fn sync_scene(&mut self, device: &wgpu::Device, plate: &Plate, area: Option<&slicer::PrintArea>) {
        self.meshes
            .retain(|id, gpu| plate.get(*id).is_some_and(|o| Arc::ptr_eq(&o.mesh, &gpu.source)));
        for object in plate.objects() {
            if self.meshes.contains_key(&object.id) {
                continue;
            }
            let m = &object.mesh;
            let vertices: Vec<MeshVertex> = m
                .positions
                .iter()
                .enumerate()
                .map(|(i, p)| MeshVertex {
                    position: *p,
                    normal: m.normals[i / 3],
                })
                .collect();
            let buffer = vertex_buffer(device, &object.name, bytemuck::cast_slice(&vertices));
            self.meshes.insert(
                object.id,
                GpuMesh {
                    source: m.clone(),
                    buffer,
                    vertex_count: vertices.len() as u32,
                },
            );
        }

        if self.bed.as_ref().is_none_or(|b| b.bed_size != plate.bed_size || b.area.as_ref() != area) {
            self.bed = Some(build_bed(device, plate.bed_size, area));
        }

        let preview_count = self
            .preview
            .as_ref()
            .and_then(|p| p.buffers.paths.as_ref())
            .map_or(0, |p| p.parts.len());
        let needed = plate.objects().len().max(preview_count).max(1);
        if needed > self.object_capacity {
            let capacity = needed.next_power_of_two();
            let (buffer, bind_group) =
                Self::create_object_buffer(device, &self.object_layout, self.object_stride, capacity);
            self.object_buffer = buffer;
            self.object_bind_group = bind_group;
            self.object_capacity = capacity;
        }
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let extent = wgpu::Extent3d {
            width: size.0.max(1),
            height: size.1.max(1),
            depth_or_array_layers: 1,
        };
        let make = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: self.sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        self.targets = Some(Targets {
            size,
            depth: make("depth", DEPTH_FORMAT),
            msaa: (self.sample_count > 1).then(|| make("msaa colour", self.color_format)),
        });
    }

    /// Uploads a preview built by [`crate::build_preview`], replacing the
    /// previous one (freed first), and frees the CPU copy of its vertices.
    pub fn upload_preview(&mut self, device: &wgpu::Device, mesh: PreviewMesh, generation: u64) {
        self.preview = None;
        self.set_preview(mesh.upload(device), generation);
    }

    /// Shows a preview uploaded elsewhere (for example on a worker thread)
    /// with [`PreviewMesh::upload`], replacing the previous one, which is
    /// handed back to be freed wherever suits.
    pub fn set_preview(&mut self, buffers: PreviewBuffers, generation: u64) -> Option<PreviewBuffers> {
        self.preview.replace(GpuPreview { generation, buffers }).map(|p| p.buffers)
    }

    /// Generation of the uploaded preview, if any.
    pub fn preview_generation(&self) -> Option<u64> {
        self.preview.as_ref().map(|p| p.generation)
    }

    /// Stops showing the slices, handing back their GPU copy to be freed
    /// wherever suits.
    pub fn clear_preview(&mut self) -> Option<PreviewBuffers> {
        self.preview.take().map(|p| p.buffers)
    }

    /// Keeps the result of a stage for [`ViewMode::Picture`] and hands back the one before it, to
    /// be freed wherever suits.
    pub fn set_picture(&mut self, picture: Option<Picture>) -> Option<Picture> {
        std::mem::replace(&mut self.picture, picture)
    }

    /// Records and submits one frame into `target`, which must be `size` pixels
    /// and use the renderer's colour format.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size: (u32, u32),
        camera: &OrbitCamera,
        scene: SceneView<'_>,
    ) -> wgpu::SubmissionIndex {
        self.sync_scene(device, scene.plate, scene.area);
        self.ensure_targets(device, size);

        let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
        let eye = camera.eye();
        // Key light comes from over the viewer's left shoulder.
        let forward = (camera.target - eye).normalize();
        let right = forward.cross(Vec3::Z).normalize_or(Vec3::X);
        let light = (-forward * 0.6 - right * 0.45 + Vec3::Z * 0.8).normalize();
        let frame = FrameUniform {
            view_proj: camera.view_proj(aspect).to_cols_array_2d(),
            eye: eye.extend(1.0).to_array(),
            light_dir: light.extend(0.0).to_array(),
        };
        queue.write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&frame));

        let preview = match scene.mode {
            ViewMode::Preview(view) | ViewMode::Colored(view, _) | ViewMode::Inspect(view, _)
            | ViewMode::Playback { view, .. } => self
                .preview
                .as_ref()
                .filter(|p| p.generation == view.generation && p.buffers.layer_count() > 0)
                .map(|p| (&p.buffers, view.top_layer.min(p.buffers.layer_count() - 1))),
            ViewMode::Prepare | ViewMode::Picture => None,
        };
        let picture = self.picture.as_ref().filter(|_| matches!(scene.mode, ViewMode::Picture));
        let paths = preview.and_then(|(p, top)| p.paths.as_ref().map(|paths| (paths, top)));
        // A negative travel flag clips by layer in the shader. Object-major
        // schedules can return to layer zero anywhere in the move stream.
        let ordered = match (scene.mode, paths) {
            (ViewMode::Playback { current, show_travel, color, .. }, Some((paths, top))) => {
                paths.motion.as_ref().map(|m| {
                    (m, current.min(m.count as usize - 1) as u32, top, u8::from(show_travel) as f32, color)
                })
            }
            (ViewMode::Colored(_, color), Some((paths, top))) => {
                paths.motion.as_ref().map(|m| (m, m.count, top, -1., color))
            }
            _ => None,
        };
        if ordered.is_some() || (matches!(scene.mode, ViewMode::Preview(_)) && paths.is_none()) {
            let (accent, layer, travel, channel) = match ordered {
                Some((_, _, top, travel, color)) => ([1., 0.94, 0.22, 1.], top as f32, travel, color as u8 as f32),
                None => ([1.0, 0.62, 0.15, 1.0], 0., 0., 0.),
            };
            for (slot, highlight) in [(0u64, 0.0f32), (1, 1.0)] {
                let uniform = ObjectUniform {
                    offset: [0.0; 4],
                    color: accent,
                    params: [channel, highlight, layer, travel],
                };
                queue.write_buffer(
                    &self.preview_uniforms,
                    slot * self.object_stride,
                    bytemuck::bytes_of(&uniform),
                );
            }
        }

        if let Some(picture) = picture {
            let uniform = ObjectUniform {
                offset: [picture.offset[0], picture.offset[1], 0., 0.],
                color: [0.; 4],
                params: [0., 0., picture.layer as f32, 0.],
            };
            queue.write_buffer(&self.preview_uniforms, 0, bytemuck::bytes_of(&uniform));
        }

        let mut draws = Vec::new();
        let mut object_bytes = vec![0u8; (self.object_stride as usize) * self.object_capacity];
        for (slot, object) in scene.plate.objects().iter().enumerate() {
            if !object.visible || !matches!(scene.mode, ViewMode::Prepare) {
                continue;
            }
            let selected = scene.selected == Some(object.id);
            let uniform = ObjectUniform {
                offset: [object.offset[0] as f32, object.offset[1] as f32, object.offset[2] as f32, 0.0],
                color: palette(object.id),
                params: [if selected { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            };
            let at = slot * self.object_stride as usize;
            object_bytes[at..at + size_of::<ObjectUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&uniform));
            draws.push((object.id, (slot as u64 * self.object_stride) as u32));
        }
        if let Some((paths, top)) = paths {
            for (slot, part) in paths.parts.iter().enumerate() {
                let uniform = ObjectUniform {
                    offset: [part.xy[0], part.xy[1], 0., 0.],
                    color: [0.; 4],
                    params: [0., 0., top as f32, 0.],
                };
                let at = slot * self.object_stride as usize;
                object_bytes[at..at + size_of::<ObjectUniform>()].copy_from_slice(bytemuck::bytes_of(&uniform));
            }
        }
        queue.write_buffer(&self.object_buffer, 0, &object_bytes);

        let targets = self.targets.as_ref().unwrap();
        let (view, resolve) = match &targets.msaa {
            Some(msaa) => (msaa, Some(target)),
            None => (target, None),
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let [r, g, b] = CLEAR_COLOR;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: r as f64,
                            g: g as f64,
                            b: b as f64,
                            a: 1.0,
                        }),
                        store: if resolve.is_some() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.frame_bind_group, &[]);

            pass.set_pipeline(&self.mesh_pipeline);
            for (id, offset) in draws {
                let gpu = &self.meshes[&id];
                pass.set_bind_group(1, &self.object_bind_group, &[offset]);
                pass.set_vertex_buffer(0, gpu.buffer.slice(..));
                pass.draw(0..gpu.vertex_count, 0..1);
            }

            // Preview: layers below the top one in their object's colour,
            // the top layer highlighted.
            if let Some((p, top)) = preview
                && !p.walls.is_empty()
            {
                let below = p.ranges.wall_range(top);
                pass.set_pipeline(&self.layer_pipeline);
                pass.set_bind_group(1, &self.preview_bind_group, &[0]);
                for (buffer, range) in p.walls.parts(0..below.start) {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(range, 0..1);
                }
                pass.set_bind_group(1, &self.preview_bind_group, &[self.object_stride as u32]);
                for (buffer, range) in p.walls.parts(below) {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(range, 0..1);
                }
            }

            if let Some((motion, current, _, _, _)) = ordered {
                pass.set_pipeline(&self.motion_pipeline);
                let end = current.saturating_add(1).min(motion.count);
                for (offset, moves) in [(0, 0..current), (self.object_stride as u32, current..end)] {
                    pass.set_bind_group(1, &self.preview_bind_group, &[offset]);
                    let geometry = motion.strokes.parts(moves.clone());
                    for ((buffer, range), (metrics, aligned)) in geometry.zip(motion.metrics.parts(moves)) {
                        debug_assert_eq!(range, aligned);
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        pass.set_vertex_buffer(1, metrics.slice(..));
                        pass.draw(0..18, range);
                    }
                }
            } else if let Some((paths, top)) = paths {
                pass.set_pipeline(&self.path_pipeline);
                for (slot, part) in paths.parts.iter().enumerate() {
                    pass.set_bind_group(
                        1,
                        &self.object_bind_group,
                        &[(slot as u64 * self.object_stride) as u32],
                    );
                    for (feature, data) in &part.features {
                        let start = match scene.mode {
                            ViewMode::Inspect(_, inspect)
                                if inspect.id == part.id && inspect.feature == *feature =>
                            {
                                top.checked_sub(1)
                                    .and_then(|i| data.ends.get(i))
                                    .copied()
                                    .unwrap_or(0)
                            }
                            ViewMode::Preview(_) | ViewMode::Colored(..) if feature.is_path() => 0,
                            _ => continue,
                        };
                        let end = data.ends.get(top).or(data.ends.last()).copied().unwrap_or(0);
                        if matches!(scene.mode, ViewMode::Inspect(..)) && top >= data.ends.len() {
                            continue;
                        }
                        for (buffer, range) in data.segments.parts(start..end) {
                            pass.set_vertex_buffer(0, buffer.slice(..));
                            pass.draw(0..18, range);
                        }
                    }
                }
            }

            if let Some(picture) = picture {
                pass.set_pipeline(&self.path_pipeline);
                pass.set_bind_group(1, &self.preview_bind_group, &[0]);
                for (buffer, range) in picture.strokes.parts(0..picture.count) {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..18, range);
                }
            }

            let bed = self.bed.as_ref().unwrap();
            pass.set_pipeline(&self.fill_pipeline);
            pass.set_vertex_buffer(0, bed.fill.slice(..));
            pass.draw(0..bed.fill_count, 0..1);
            pass.set_pipeline(&self.line_pipeline);
            pass.set_vertex_buffer(0, bed.lines.slice(..));
            pass.draw(0..bed.line_count, 0..1);
            if let Some((p, top)) = preview
                && p.paths.is_none()
            {
                for (buffer, range) in p.lines.parts(p.ranges.line_range(top)) {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(range, 0..1);
                }
            }
        }
        queue.submit([encoder.finish()])
    }
}

/// A stable, pleasant colour per object.
pub(crate) fn palette(id: ObjectId) -> [f32; 4] {
    const COLORS: [[f32; 3]; 6] = [
        [0.36, 0.62, 0.86],
        [0.45, 0.74, 0.52],
        [0.84, 0.52, 0.44],
        [0.70, 0.58, 0.86],
        [0.86, 0.76, 0.42],
        [0.46, 0.76, 0.78],
    ];
    let [r, g, b] = COLORS[(id.0 as usize).wrapping_sub(1) % COLORS.len()];
    [r, g, b, 1.0]
}

fn build_bed(device: &wgpu::Device, bed_size: [f32; 2], area: Option<&slicer::PrintArea>) -> BedGeometry {
    let [w, d] = bed_size;
    let fill_color = [0.15, 0.15, 0.16, 1.0];
    let v = |x: f32, y: f32, color: [f32; 4]| FlatVertex {
        position: [x, y, 0.0],
        color,
    };
    let fill = [
        v(0.0, 0.0, fill_color),
        v(w, 0.0, fill_color),
        v(w, d, fill_color),
        v(0.0, 0.0, fill_color),
        v(w, d, fill_color),
        v(0.0, d, fill_color),
    ];

    let minor = [1.0, 1.0, 1.0, 0.06];
    let major = [1.0, 1.0, 1.0, 0.16];
    let edge = [1.0, 1.0, 1.0, 0.45];
    let mut lines = Vec::new();
    let mut push = |a: [f32; 2], b: [f32; 2], c: [f32; 4]| {
        lines.push(v(a[0], a[1], c));
        lines.push(v(b[0], b[1], c));
    };
    let step = 10.0;
    let mut i = 1;
    while (i as f32) * step < w {
        let x = i as f32 * step;
        push([x, 0.0], [x, d], if i % 5 == 0 { major } else { minor });
        i += 1;
    }
    let mut i = 1;
    while (i as f32) * step < d {
        let y = i as f32 * step;
        push([0.0, y], [w, y], if i % 5 == 0 { major } else { minor });
        i += 1;
    }
    push([0.0, 0.0], [w, 0.0], edge);
    push([w, 0.0], [w, d], edge);
    push([w, d], [0.0, d], edge);
    push([0.0, d], [0.0, 0.0], edge);
    // Origin axes: X red, Y green.
    push([0.0, 0.0], [20.0, 0.0], [0.9, 0.3, 0.3, 1.0]);
    push([0.0, 0.0], [0.0, 20.0], [0.35, 0.85, 0.4, 1.0]);

    if let Some(area) = area {
        let mut outline = |ring: &slicer::Ring, color| {
            let mm = |p: &slicer::Point| p.map(|x| x as f32 / 1000.);
            for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                push(mm(a), mm(b), color);
            }
        };
        outline(&area.printable, [0.35, 0.85, 0.65, 1.0]);
        outline(&area.reach, [1.0, 0.69, 0.18, 1.0]);
        for zone in &area.excluded {
            outline(zone, [1.0, 0.25, 0.21, 1.0]);
        }
    }

    let make = |label, data: &[FlatVertex]| vertex_buffer(device, label, bytemuck::cast_slice(data));
    BedGeometry {
        area: area.cloned(),
        bed_size,
        fill: make("bed fill", &fill),
        fill_count: fill.len() as u32,
        lines: make("bed lines", &lines),
        line_count: lines.len() as u32,
    }
}
