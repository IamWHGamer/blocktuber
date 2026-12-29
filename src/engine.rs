//! O coração: 60 vezes por segundo calcula a pose, desenha na placa e entrega ao Spout.
//! Roda na sua própria thread, então continua mesmo com a janela minimizada ou atrás do jogo.
use crate::compose::Compositor;
use crate::config::ViewCfg;
use crate::model::{Model, Pose};
use crate::render::{camera, draw, Gpu, GpuModel, Target, View};
use crate::room::Command;
use crate::scene::Layer;
use crate::spout::{Frame, Spout};
use crate::vcam::VirtualCam;
use crate::state::Shared;
use eframe::wgpu;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FPS: u32 = 60;

/// Conversa entre a janela e o motor.
#[derive(Default)]
pub struct Link {
    /// tamanho do palco em pixels (0 = janela não visível)
    pub stage: (u32, u32),
    /// última tela pronta para a janela mostrar, e um número que muda quando ela é recriada
    pub preview: Option<(wgpu::TextureView, u64)>,
}

/// Para onde vão os quadros lidos da placa.
struct Sinks {
    spout: Spout,
    vcam: VirtualCam,
    to_spout: bool,
    to_vcam: bool,
    bg: [u8; 3],
}

impl Sinks {
    fn send(&self, f: Frame) {
        if self.to_vcam && self.to_spout {
            self.vcam.frame(Frame { pixels: f.pixels.clone(), ..f }, self.bg);
            self.spout.frame(f);
        } else if self.to_vcam {
            self.vcam.frame(f, self.bg);
        } else if self.to_spout {
            self.spout.frame(f);
        }
    }
}

fn rgb(hex: &str) -> [u8; 3] {
    let v = hex.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok()).unwrap_or(0x14131c);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

struct Actor {
    model: Arc<Model>,
    pose: Vec<Pose>,
    view: View,
    shift: [f32; 2],
}

struct Slot {
    buffer: wgpu::Buffer,
    /// 0 livre, 1 esperando a placa, 2 pronto
    state: Arc<AtomicU8>,
}

struct Readback {
    size: (u32, u32),
    stride: u32,
    slots: Vec<Slot>,
    queue: VecDeque<usize>,
}

impl Readback {
    fn new(device: &wgpu::Device, w: u32, h: u32) -> Readback {
        let stride = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let slots = (0..3)
            .map(|_| Slot {
                buffer: device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (stride * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false }),
                state: Arc::new(AtomicU8::new(0)),
            })
            .collect();
        Readback { size: (w, h), stride, slots, queue: VecDeque::new() }
    }

    /// entrega, na ordem, o que a placa já terminou
    fn collect(&mut self, sinks: &Sinks) {
        while let Some(&i) = self.queue.front() {
            let slot = &self.slots[i];
            if slot.state.load(Ordering::Acquire) != 2 {
                return;
            }
            let pixels = slot.buffer.slice(..).get_mapped_range().to_vec();
            slot.buffer.unmap();
            slot.state.store(0, Ordering::Release);
            self.queue.pop_front();
            sinks.send(Frame { width: self.size.0, height: self.size.1, stride: self.stride, pixels });
        }
    }
}

struct Engine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    gpu: Gpu,
    compositor: Compositor,
    /// onde o boneco é desenhado antes de entrar na cena: [saída, janela]
    avatar: [Option<Target>; 2],
    models: HashMap<usize, (Arc<Model>, GpuModel)>,
    matrices: Vec<glam::Mat4>,
    start: Instant,
}

impl Engine {
    fn render(&mut self, actors: &[Actor], scene: Option<&[Layer]>, target: &Target, encoder_copy: Option<&Readback>, slot: usize) {
        let aspect = target.width as f32 / target.height as f32;
        let time = self.start.elapsed().as_secs_f64();
        for a in actors {
            let key = Arc::as_ptr(&a.model) as usize;
            let (model, gm) = self.models.entry(key).or_insert_with(|| (a.model.clone(), self.gpu.upload(&self.device, &self.queue, &a.model)));
            model.matrices(&a.pose, &mut self.matrices);
            gm.update(&self.queue, model, &self.matrices, camera(&model.frame, &a.view, aspect, a.shift), time);
        }
        let list: Vec<&GpuModel> = actors.iter().filter_map(|a| self.models.get(&(Arc::as_ptr(&a.model) as usize)).map(|m| &m.1)).collect();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        match scene {
            None => draw(&self.gpu, &mut encoder, target, &list),
            Some(layers) => {
                // boneco ampliado é desenhado maior, para não borrar
                let k = layers.iter().find(|l| l.is_avatar()).map_or(1.0, |l| l.w.max(l.h).clamp(1.0, 2.0));
                let max = self.device.limits().max_texture_dimension_2d;
                let size = (((target.width as f32 * k) as u32).min(max), ((target.height as f32 * k) as u32).min(max));
                let avatar = &mut self.avatar[encoder_copy.is_none() as usize];
                if avatar.as_ref().is_none_or(|a| (a.width, a.height) != size) {
                    *avatar = Some(Target::new(&self.device, size.0, size.1));
                }
                let avatar = avatar.as_ref().unwrap();
                draw(&self.gpu, &mut encoder, avatar, &list);
                self.compositor.draw(&self.device, &mut encoder, &target.view, (target.width, target.height), layers, &avatar.view);
            }
        }
        if let Some(r) = encoder_copy {
            encoder.copy_texture_to_buffer(
                target.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo { buffer: &r.slots[slot].buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(r.stride), rows_per_image: None } },
                wgpu::Extent3d { width: target.width, height: target.height, depth_or_array_layers: 1 },
            );
        }
        self.queue.submit([encoder.finish()]);
    }
}

fn view_of(v: ViewCfg) -> View {
    View { zoom: v.zoom, x: v.x, y: v.y, angle: v.angle }
}

pub fn start(shared: Shared, link: Arc<Mutex<Link>>, ctx: eframe::egui::Context, device: wgpu::Device, queue: wgpu::Queue) {
    std::thread::Builder::new()
        .name("desenho".into())
        .spawn(move || {
            let gpu = Gpu::new(&device);
            let compositor = Compositor::new(&device);
            let mut engine = Engine { device, queue, gpu, compositor, avatar: [None, None], models: HashMap::new(), matrices: vec![], start: Instant::now() };
            let mut sinks = Sinks { spout: Spout::new(), vcam: VirtualCam::new(), to_spout: false, to_vcam: false, bg: [0; 3] };
            let mut preview: Option<Target> = None;
            let mut generation = 0u64;
            let mut output: Option<(Target, Readback)> = None;
            let step = Duration::from_secs(1) / FPS;
            let mut next = Instant::now();
            let mut last = Instant::now();
            let mut pose_sent = Instant::now();
            let (mut frames, mut since) = (0u32, Instant::now());
            loop {
                let now = Instant::now();
                if now < next {
                    std::thread::sleep(next - now);
                }
                next = (next + step).max(Instant::now() - step);
                let dt = last.elapsed().as_secs_f32().min(0.1);
                last = Instant::now();

                let stage = {
                    let stage = link.lock().unwrap().stage;
                    let mut st = shared.lock();
                    let own = st.step(dt);
                    let mut actors = vec![];
                    let own_model = st.current.as_ref().map(|c| c.model.clone());
                    if st.room.active() {
                        for id in &st.room.order {
                            let Some(m) = st.room.members.get(id) else { continue };
                            if m.layout.hidden {
                                continue;
                            }
                            let l = m.layout;
                            // o seu boneco é o próprio modelo rastreado, não a cópia enviada aos amigos
                            let (model, pose) = if *id == st.room.me { (own_model.clone(), own.clone()) } else { (m.model.clone(), Some(m.pose.clone())) };
                            if let (Some(model), Some(pose)) = (model, pose) {
                                actors.push(Actor { model, pose, view: View { zoom: l.scale, x: 0.0, y: 0.0, angle: l.angle }, shift: [l.x, l.y] });
                            }
                        }
                        // pela internet bastam 20 poses por segundo
                        if pose_sent.elapsed() > Duration::from_millis(47) {
                            if let Some(p) = &own {
                                pose_sent = Instant::now();
                                st.room.send(Command::Pose(p.clone()));
                            }
                        }
                    } else if let (Some(model), Some(pose)) = (own_model, own) {
                        let view = st.current.as_ref().and_then(|c| st.cfg.models.get(&c.name)).map(|c| c.view).unwrap_or_default();
                        actors.push(Actor { model, pose, view: view_of(view), shift: [0.0, 0.0] });
                    }
                    let o = &st.cfg.opts;
                    sinks.to_spout = cfg!(windows) && o.spout;
                    sinks.to_vcam = cfg!(windows) && o.vcam;
                    sinks.bg = rgb(if o.bg == "custom" { &o.bg_color } else { &o.bg });
                    let scene: Option<Vec<Layer>> = st.cfg.scene.on.then(|| st.cfg.scene.layers.clone());
                    let canvas = crate::config::output_size(o);
                    let out_size = ((sinks.to_spout || sinks.to_vcam) && (scene.is_some() || !actors.is_empty())).then_some(canvas);
                    st.flush(false);
                    frames += 1;
                    let secs = since.elapsed().as_secs_f32();
                    if secs >= 1.0 {
                        st.render_fps = frames as f32 / secs;
                        (frames, since) = (0, Instant::now());
                        st.spout_status = sinks.spout.status.lock().unwrap().clone();
                        st.vcam_status = sinks.vcam.status.lock().unwrap().clone();
                    }
                    drop(st);

                    // esquece modelos que saíram
                    engine.models.retain(|k, v| Arc::strong_count(&v.0) > 1 || actors.iter().any(|a| Arc::as_ptr(&a.model) as usize == *k));

                    if let Some(layers) = &scene {
                        engine.compositor.prepare(&engine.device, &engine.queue, &crate::config::scene_dir(), layers);
                    }

                    // tela da saída (Spout e câmera virtual)
                    if let Some((w, h)) = out_size {
                        if output.as_ref().is_none_or(|o| o.1.size != (w, h)) {
                            output = Some((Target::new(&engine.device, w, h), Readback::new(&engine.device, w, h)));
                        }
                        let (target, back) = output.as_mut().unwrap();
                        let _ = engine.device.poll(wgpu::PollType::Poll);
                        back.collect(&sinks);
                        if let Some(i) = back.slots.iter().position(|s| s.state.load(Ordering::Acquire) == 0) {
                            engine.render(&actors, scene.as_deref(), target, Some(back), i);
                            let state = back.slots[i].state.clone();
                            state.store(1, Ordering::Release);
                            back.slots[i].buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| state.store(if r.is_ok() { 2 } else { 0 }, Ordering::Release));
                            back.queue.push_back(i);
                        }
                    } else {
                        output = None;
                    }
                    // tela da janela
                    if stage.0 > 0 && stage.1 > 0 {
                        let max = engine.device.limits().max_texture_dimension_2d;
                        let mut size = (stage.0.min(max), stage.1.min(max));
                        // com a cena, a janela mostra o mesmo formato da saída
                        if scene.is_some() {
                            let k = (size.0 as f32 / canvas.0 as f32).min(size.1 as f32 / canvas.1 as f32);
                            size = (((canvas.0 as f32 * k) as u32).max(1), ((canvas.1 as f32 * k) as u32).max(1));
                        }
                        if preview.as_ref().is_none_or(|p| (p.width, p.height) != size) {
                            preview = Some(Target::new(&engine.device, size.0, size.1));
                            generation += 1;
                        }
                        let target = preview.as_ref().unwrap();
                        engine.render(&actors, scene.as_deref(), target, None, 0);
                        link.lock().unwrap().preview = Some((target.view.clone(), generation));
                    }
                    // entrega logo o quadro anterior se a placa já terminou
                    if let Some((_, back)) = output.as_mut() {
                        let _ = engine.device.poll(wgpu::PollType::Poll);
                        back.collect(&sinks);
                    }
                    stage
                };
                if stage.0 > 0 {
                    ctx.request_repaint();
                }
            }
        })
        .expect("thread de desenho");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// quanto a CPU gasta por quadro (pose + matrizes), fora o desenho na placa
    #[test]
    #[ignore]
    fn custo_por_quadro() {
        let shared = crate::state::State::shared();
        shared.lock().load_file(std::path::Path::new(&std::env::var("MODELO_A").unwrap()));
        let mut mats = vec![];
        let t = Instant::now();
        for _ in 0..600 {
            let mut st = shared.lock();
            let pose = st.step(1.0 / 60.0).unwrap();
            st.current.as_ref().unwrap().model.matrices(&pose, &mut mats);
        }
        println!("CPU por quadro: {:?}", t.elapsed() / 600);
    }
}
