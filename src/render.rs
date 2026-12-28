//! Desenho na placa de vídeo (wgpu). A geometria do modelo sobe uma vez; a cada quadro só vão as
//! matrizes dos ossos. A mesma cor do app antigo: textura sem borrar, sombra fixa por face,
//! fundo transparente com alfa pré-multiplicado.
use crate::model::{Frame, Model, Vertex};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;
use glam::{Mat4, Vec3};

const SHADER: &str = r#"
struct Camera { view_proj: mat4x4<f32> };
struct Material { frames: f32, offset: f32, cutoff: f32, textured: f32 };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<storage, read> bones: array<mat4x4<f32>>;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var smp: sampler;
@group(1) @binding(2) var<uniform> material: Material;

struct Out { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) light: f32 };

@vertex
fn vs(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) light: f32, @location(3) id: vec4<u32>, @location(4) w: vec4<f32>) -> Out {
  let p = vec4<f32>(pos, 1.0);
  var world = (bones[id.x] * p) * w.x;
  if (w.y > 0.0) { world += (bones[id.y] * p) * w.y; }
  if (w.z > 0.0) { world += (bones[id.z] * p) * w.z; }
  if (w.w > 0.0) { world += (bones[id.w] * p) * w.w; }
  var o: Out;
  // osso escondido tem matriz zero: o triângulo vira um ponto e some
  o.pos = camera.view_proj * world;
  o.uv = uv;
  o.light = light;
  return o;
}

fn srgb(c: vec3<f32>) -> vec3<f32> {
  return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
  // modelos sem textura aparecem num cinza arroxeado
  var color = vec4<f32>(0.485, 0.456, 0.571, 1.0);
  let sampled = textureSample(tex, smp, vec2<f32>(i.uv.x, fract(i.uv.y) / material.frames + material.offset));
  if (material.textured > 0.5) { color = sampled; }
  if (color.a < material.cutoff) { discard; }
  var a = color.a;
  if (material.cutoff > 0.05) { a = 1.0; }
  return vec4<f32>(srgb(color.rgb * i.light) * a, a);
}
"#;

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
const SAMPLES: u32 = 4;

pub struct Gpu {
    pipeline: wgpu::RenderPipeline,
    camera_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

/// Um modelo já na placa de vídeo, com a sua própria câmera.
pub struct GpuModel {
    vertices: wgpu::Buffer,
    camera: wgpu::Buffer,
    bones: wgpu::Buffer,
    group: wgpu::BindGroup,
    materials: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// (primeiro vértice, quantos, material)
    draws: Vec<(u32, u32, usize)>,
}

/// Onde a câmera olha: o enquadramento do modelo mais o ajuste do usuário.
#[derive(Clone, Copy)]
pub struct View {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
    pub angle: f32,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, x: 0.0, y: 0.0, angle: 0.0 }
    }
}

/// `shift` empurra o desenho na tela, medido em "alturas do palco" (usado na sala).
pub fn camera(f: &Frame, v: &View, aspect: f32, shift: [f32; 2]) -> Mat4 {
    let fov = 22.0f32.to_radians();
    let dist = f.size * 1.35 / (2.0 * (fov / 2.0).tan()) / v.zoom.max(0.01);
    let a = v.angle.to_radians();
    let k = f.size / 32.0;
    let target = Vec3::new(f.mid[0] + v.x * k, f.mid[1] + v.y * k, f.mid[2]);
    let eye = Vec3::new(target.x + a.sin() * dist, target.y, target.z - a.cos() * dist);
    let proj = Mat4::perspective_rh(fov, aspect.max(0.05), (dist / 100.0).max(0.01), dist * 6.0 + f.size * 4.0);
    Mat4::from_translation(Vec3::new(2.0 * shift[0] / aspect.max(0.05), -2.0 * shift[1], 0.0)) * proj * Mat4::look_at_rh(eye, target, Vec3::Y)
}

impl Gpu {
    pub fn new(device: &wgpu::Device) -> Gpu {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let buffer = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[buffer(0, wgpu::ShaderStages::VERTEX, wgpu::BufferBindingType::Uniform), buffer(1, wgpu::ShaderStages::VERTEX, wgpu::BufferBindingType::Storage { read_only: true })],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                buffer(2, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Uniform),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&camera_layout, &material_layout], push_constant_ranges: &[] });
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32, 3 => Uint32x4, 4 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout { array_stride: size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes }],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: true, depth_compare: wgpu::CompareFunction::LessEqual, stencil: Default::default(), bias: Default::default() }),
            multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });
        Gpu { pipeline, camera_layout, material_layout, sampler }
    }

    pub fn upload(&self, device: &wgpu::Device, queue: &wgpu::Queue, m: &Model) -> GpuModel {
        let usage = |u| u | wgpu::BufferUsages::COPY_DST;
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: if m.vertices.is_empty() { &[0; size_of::<Vertex>()] } else { bytemuck::cast_slice(&m.vertices) },
            usage: wgpu::BufferUsages::VERTEX,
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64, usage: usage(wgpu::BufferUsages::UNIFORM), mapped_at_creation: false });
        let bones = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64 * m.joints.len().max(1) as u64, usage: usage(wgpu::BufferUsages::STORAGE), mapped_at_creation: false });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.camera_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: camera.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: bones.as_entire_binding() }],
        });
        let max = device.limits().max_texture_dimension_2d;
        let material = |w: u32, h: u32, rgba: &[u8], values: [f32; 4]| {
            let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
            let tex = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] },
                wgpu::util::TextureDataOrder::LayerMajor,
                rgba,
            );
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&values), usage: usage(wgpu::BufferUsages::UNIFORM) });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.material_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.create_view(&Default::default())) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: uniform.as_entire_binding() },
                ],
            });
            (uniform, group)
        };
        let mut materials: Vec<_> = m
            .textures
            .iter()
            .map(|t| {
                let values = [t.frames as f32, 0.0, if t.blend { 0.02 } else { 0.1 }, 1.0];
                if t.w > max || t.h > max {
                    material(1, 1, &[180, 174, 196, 255], [1.0, 0.0, 0.1, 1.0])
                } else {
                    material(t.w, t.h, &t.rgba, values)
                }
            })
            .collect();
        materials.push(material(1, 1, &[255; 4], [1.0, 0.0, 0.1, 0.0]));
        let blank = materials.len() - 1;
        let draws = m.batches.iter().map(|b| (b.first, b.count, b.texture.unwrap_or(blank))).collect();
        GpuModel { vertices, camera, bones, group, materials, draws }
    }
}

impl GpuModel {
    /// Manda as matrizes, a câmera e o quadro das texturas animadas.
    pub fn update(&self, queue: &wgpu::Queue, m: &Model, matrices: &[Mat4], view_proj: Mat4, time: f64) {
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&view_proj));
        queue.write_buffer(&self.bones, 0, bytemuck::cast_slice(matrices));
        for (t, (uniform, _)) in m.textures.iter().zip(&self.materials) {
            if t.frames > 1 {
                queue.write_buffer(uniform, 4, bytemuck::bytes_of(&(t.frame_at(time) as f32 / t.frames as f32)));
            }
        }
    }
}

/// Tela fora da janela: cor com 4 amostras, profundidade e a imagem final.
pub struct Target {
    pub width: u32,
    pub height: u32,
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
}

impl Target {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Target {
        let make = |format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let texture = make(FORMAT, 1, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC);
        let view = texture.create_view(&Default::default());
        let msaa = make(FORMAT, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default());
        let depth = make(DEPTH, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default());
        Target { width, height, texture, view, msaa, depth }
    }
}

/// Desenha os modelos de trás para a frente (cada um com a profundidade limpa).
pub fn draw(gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, target: &Target, models: &[&GpuModel]) {
    let mut first = true;
    for i in 0..models.len().max(1) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.msaa,
                depth_slice: None,
                resolve_target: Some(&target.view),
                ops: wgpu::Operations { load: if first { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        first = false;
        let Some(m) = models.get(i) else { continue };
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, &m.group, &[]);
        pass.set_vertex_buffer(0, m.vertices.slice(..));
        for &(start, count, material) in &m.draws {
            pass.set_bind_group(1, &m.materials[material].1, &[]);
            pass.draw(start..start + count, 0..1);
        }
    }
}
