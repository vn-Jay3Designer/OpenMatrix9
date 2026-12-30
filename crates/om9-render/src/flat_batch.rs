// SPDX-License-Identifier: LGPL-2.1-or-later
//! Large batches of flat screen-space lines and triangles, drawn inside the UI pass.
//!
//! The UI toolkit expands every line into eight vertices of one shared buffer that must fit
//! the device's largest buffer. Here a line is one 24-byte instance in buffers of bounded size, and
//! the vertex shader builds the same triangles, so the picture does not change.
use wgpu::util::DeviceExt as _;

/// A line in UI points.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FlatLine {
    pub from: [f32; 2],
    pub to: [f32; 2],
    /// Premultiplied, gamma space.
    pub color: [u8; 4],
    /// Stroke width in points; the shader derives the soft edge from it.
    pub width: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FlatVertex {
    pub at: [f32; 2],
    pub color: [u8; 4],
}

/// No buffer of a batch is larger than this, whatever the device allows.
const CHUNK_BYTES: usize = 64 << 20;

/// Two ends of four rails (soft, core, core, soft): three strips and the two end caps, in the
/// order and with the diagonals of the UI toolkit.
const LINE_INDICES: [u16; 30] = [
    0, 1, 2, 0, 2, 3, //
    0, 1, 4, 1, 4, 5, 1, 2, 5, 2, 5, 6, 2, 3, 6, 3, 6, 7, //
    4, 5, 6, 4, 6, 7,
];

const SHADER: &str = r#"
struct Locals { screen: vec2<f32>, feather: f32, pad: f32 };
@group(0) @binding(0) var<uniform> locals: Locals;
struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32> };

fn on_screen(p: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(2.0 * p.x / locals.screen.x - 1.0, 1.0 - 2.0 * p.y / locals.screen.y, 0.0, 1.0);
}

@vertex
fn line(@builtin(vertex_index) index: u32, @location(0) a: vec2<f32>, @location(1) b: vec2<f32>,
        @location(2) color: vec4<f32>, @location(3) width: f32) -> Out {
    let along = normalize(b - a);
    let normal = vec2<f32>(along.y, -along.x);
    let far_end = index >= 4u;
    let rail = index % 4u;
    let soft = rail == 0u || rail == 3u;
    let side = select(-1.0, 1.0, rail < 2u);
    var inner = 0.5 * (width - locals.feather);
    var outer = 0.5 * (width + locals.feather);
    var cap = locals.feather;
    if width <= 0.9 * locals.feather {
        inner = 0.0;
        outer = locals.feather;
        cap = 0.0;
    }
    var p = select(a, b, far_end) + normal * side * select(inner, outer, soft);
    if soft { p += along * cap * select(-1.0, 1.0, far_end); }
    var out: Out;
    out.position = on_screen(p);
    out.color = select(color, vec4<f32>(0.0), soft);
    return out;
}

@vertex
fn triangle(@location(0) p: vec2<f32>, @location(1) color: vec4<f32>) -> Out {
    var out: Out;
    out.position = on_screen(p);
    out.color = color;
    return out;
}

@fragment
fn gamma_target(in: Out) -> @location(0) vec4<f32> { return in.color; }

@fragment
fn linear_target(in: Out) -> @location(0) vec4<f32> {
    let low = in.color.rgb / 12.92;
    let high = pow((in.color.rgb + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(high, low, in.color.rgb < vec3<f32>(0.04045)), in.color.a);
}
"#;

pub struct FlatPipelines {
    lines: wgpu::RenderPipeline,
    triangles: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    indices: wgpu::Buffer,
}

/// Buffers of one batch for one frame.
pub struct FlatBuffers {
    view: wgpu::BindGroup,
    chunks: Vec<(wgpu::Buffer, u32)>,
}

impl FlatPipelines {
    /// For the UI pass: one sample, no depth, premultiplied blending.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("om9 flat batch"), source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("om9 flat batch"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0, visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("om9 flat batch"), bind_group_layouts: &[Some(&layout)], immediate_size: 0,
        });
        let build = |entry: &str, buffer: wgpu::VertexBufferLayout<'_>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("om9 flat batch"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(entry), buffers: &[Some(buffer)], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(if format.is_srgb() { "linear_target" } else { "gamma_target" }),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
                            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                                dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let lines = build("line", wgpu::VertexBufferLayout {
            array_stride: size_of::<FlatLine>() as u64, step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4, 3 => Float32],
        });
        let triangles = build("triangle", wgpu::VertexBufferLayout {
            array_stride: size_of::<FlatVertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4],
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("om9 flat batch"), contents: bytemuck::cast_slice(&LINE_INDICES), usage: wgpu::BufferUsages::INDEX,
        });
        Self { lines, triangles, layout, indices }
    }

    pub fn upload_lines(&self, device: &wgpu::Device, queue: &wgpu::Queue, screen: [f32; 2], feather: f32, lines: &[FlatLine]) -> FlatBuffers {
        self.upload(device, queue, screen, feather, lines, 1)
    }

    pub fn upload_triangles(&self, device: &wgpu::Device, queue: &wgpu::Queue, screen: [f32; 2], corners: &[FlatVertex]) -> FlatBuffers {
        self.upload(device, queue, screen, 0., corners, 3)
    }

    fn upload<T: bytemuck::Pod>(&self, device: &wgpu::Device, queue: &wgpu::Queue, screen: [f32; 2], feather: f32,
        items: &[T], group: usize) -> FlatBuffers {
        let locals = device.create_buffer(&wgpu::BufferDescriptor { label: Some("om9 flat batch view"), size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&locals, 0, bytemuck::cast_slice(&[screen[0], screen[1], feather, 0.]));
        let view = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("om9 flat batch"), layout: &self.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: locals.as_entire_binding() }] });
        let largest = CHUNK_BYTES.min(usize::try_from(device.limits().max_buffer_size).unwrap_or(usize::MAX));
        let per_chunk = (largest / size_of::<T>() / group * group).max(group);
        let chunks = items.chunks(per_chunk).map(|part| {
            let bytes: &[u8] = bytemuck::cast_slice(part);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("om9 flat batch"), size: bytes.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            queue.write_buffer(&buffer, 0, bytes);
            (buffer, part.len() as u32)
        }).collect();
        FlatBuffers { view, chunks }
    }

    pub fn draw_lines(&self, pass: &mut wgpu::RenderPass<'_>, buffers: &FlatBuffers) {
        pass.set_pipeline(&self.lines);
        pass.set_bind_group(0, &buffers.view, &[]);
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
        for (buffer, count) in &buffers.chunks {
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw_indexed(0..LINE_INDICES.len() as u32, 0, 0..*count);
        }
    }

    pub fn draw_triangles(&self, pass: &mut wgpu::RenderPass<'_>, buffers: &FlatBuffers) {
        pass.set_pipeline(&self.triangles);
        pass.set_bind_group(0, &buffers.view, &[]);
        for (buffer, count) in &buffers.chunks {
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }
}
