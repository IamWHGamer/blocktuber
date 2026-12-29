//! Junta as camadas da cena na placa: cada uma é um retângulo com textura, de trás para a frente.
use crate::render::FORMAT;
use crate::scene::Layer;
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;
use std::collections::HashMap;
use std::path::Path;

const SHADER: &str = r#"
struct Quad { corners: array<vec4<f32>, 4>, params: vec4<f32> };
@group(0) @binding(0) var<uniform> quad: Quad;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;

struct Out { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
  var order = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
  let c = order[i];
  var o: Out;
  o.pos = vec4<f32>(quad.corners[c].xy, 0.0, 1.0);
  var u = f32(c & 1u);
  if (quad.params.y > 0.5) { u = 1.0 - u; }
  o.uv = vec2<f32>(u, f32(c >> 1u));
  return o;
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
  // a textura já vem com alfa pré-multiplicado
  return textureSample(tex, smp, i.uv) * quad.params.x;
}
"#;

/// Lado maior de uma imagem na placa.
const MAX_SIDE: u32 = 2560;

pub struct Compositor {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// None = não deu para abrir (não tenta de novo a cada quadro)
    images: HashMap<String, Option<wgpu::TextureView>>,
}

fn load(device: &wgpu::Device, queue: &wgpu::Queue, path: &Path) -> Option<wgpu::TextureView> {
    let mut img = image::open(path).ok()?;
    let max = MAX_SIDE.min(device.limits().max_texture_dimension_2d);
    if img.width() > max || img.height() > max {
        img = img.thumbnail(max, max);
    }
    let mut rgba = img.to_rgba8();
    // pré-multiplica e já troca para a ordem da saída (BGRA é só a ordem na tela, a amostra volta em RGBA)
    for p in rgba.pixels_mut() {
        let a = p.0[3] as u16;
        for c in &mut p.0[..3] {
            *c = ((*c as u16 * a + 127) / 255) as u8;
        }
    }
    let size = wgpu::Extent3d { width: rgba.width(), height: rgba.height(), depth_or_array_layers: 1 };
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] },
        wgpu::util::TextureDataOrder::LayerMajor,
        &rgba,
    );
    Some(texture.create_view(&Default::default()))
}

impl Compositor {
    pub fn new(device: &wgpu::Device) -> Compositor {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        Compositor { pipeline, layout, sampler, images: HashMap::new() }
    }

    /// Carrega o que falta e solta o que saiu da cena.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, folder: &Path, layers: &[Layer]) {
        self.images.retain(|f, _| layers.iter().any(|l| l.file == *f));
        for l in layers.iter().filter(|l| !l.is_avatar()) {
            self.images.entry(l.file.clone()).or_insert_with(|| load(device, queue, &folder.join(&l.file)));
        }
    }

    /// `avatar` é o boneco já desenhado num quadro do mesmo formato, com fundo transparente.
    pub fn draw(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, size: (u32, u32), layers: &[Layer], avatar: &wgpu::TextureView) {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let groups: Vec<wgpu::BindGroup> = layers
            .iter()
            .filter(|l| !l.hidden)
            .filter_map(|l| {
                let view = if l.is_avatar() { avatar } else { self.images.get(&l.file)?.as_ref()? };
                let mut data = [0.0f32; 20];
                for (i, p) in l.corners(w, h).iter().enumerate() {
                    data[i * 4] = p[0] / w * 2.0 - 1.0;
                    data[i * 4 + 1] = 1.0 - p[1] / h * 2.0;
                }
                data[16] = l.opacity.clamp(0.0, 1.0);
                data[17] = l.flip as u8 as f32;
                let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&data), usage: wgpu::BufferUsages::UNIFORM });
                Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    ],
                }))
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        for g in &groups {
            pass.set_bind_group(0, g, &[]);
            pass.draw(0..6, 0..1);
        }
    }
}
