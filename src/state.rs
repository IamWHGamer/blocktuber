//! O que a janela, o desenho, a câmera e a sala compartilham.
use crate::camera::{Camera, Picture};
use crate::config::{self, Config, ModelCfg};
use crate::mic::Mic;
use crate::model::Model;
use crate::puppet::{resolve_rig, MotionOptions, Puppet};
use crate::room::Room;
use crate::track::{Mapper, Smoother};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

pub struct Loaded {
    pub path: Option<PathBuf>,
    pub name: String,
    pub text: Arc<str>,
    pub model: Arc<Model>,
}

pub struct State {
    pub cfg: Config,
    pub current: Option<Loaded>,
    pub puppet: Option<Puppet>,
    pub rig: [Option<usize>; 5],
    pub mapper: Mapper,
    pub smoother: Smoother,
    pub camera: Option<Camera>,
    pub picture: Option<Arc<Picture>>,
    pub cam_info: String,
    pub mic: Option<Mic>,
    pub face: bool,
    pub msg: Option<(String, Instant)>,
    pub track_fps: f32,
    pub render_fps: f32,
    pub spout_status: String,
    pub vcam_status: String,
    pub cameras: Vec<String>,
    /// atalhos precisam ser registrados de novo
    pub hotkeys_dirty: bool,
    pub room: Room,
    /// sala pedida pela janela: (código, nome, senha)
    pub pending_room: Option<(Option<String>, String, String)>,
    dirty: Option<Instant>,
    start: Instant,
    blink_at: f64,
}

#[derive(Clone)]
pub struct Shared(Arc<Mutex<State>>);

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    pub fn shared() -> Shared {
        Shared(Arc::new(Mutex::new(State {
            cfg: config::load(),
            current: None,
            puppet: None,
            rig: [None; 5],
            mapper: Mapper::default(),
            smoother: Smoother::default(),
            camera: None,
            picture: None,
            cam_info: String::new(),
            mic: None,
            face: false,
            msg: None,
            track_fps: 0.0,
            render_fps: 0.0,
            spout_status: String::new(),
            vcam_status: String::new(),
            cameras: vec![],
            hotkeys_dirty: false,
            room: Room::default(),
            pending_room: None,
            dirty: None,
            start: Instant::now(),
            blink_at: 2.0,
        })))
    }

    pub fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    pub fn say(&mut self, text: &str, secs: f32) {
        self.msg = Some((text.into(), Instant::now() + std::time::Duration::from_secs_f32(secs)));
    }

    /// Marca as configurações para gravar (juntando várias mudanças seguidas).
    pub fn changed(&mut self) {
        self.dirty.get_or_insert_with(Instant::now);
    }

    pub fn flush(&mut self, force: bool) {
        if self.dirty.is_some_and(|t| force || t.elapsed().as_millis() > 400) {
            self.dirty = None;
            if let Err(e) = config::save(&self.cfg) {
                self.say(&format!("Não consegui salvar as configurações: {e}"), 6.0);
            }
        }
    }

    /// Botão "Centralizar": avatar no meio e de frente; com a câmera ligada, a pose de agora vira o zero.
    pub fn recenter(&mut self) {
        if self.room.active() {
            let me = self.room.me.clone();
            if let Some(mut l) = self.room.members.get(&me).map(|m| m.layout) {
                (l.x, l.y, l.angle) = (0.0, 0.0, 0.0);
                self.room.edit(&me, l);
            }
        } else if let Some(cfg) = self.model_cfg() {
            (cfg.view.x, cfg.view.y, cfg.view.angle) = (0.0, 0.0, 0.0);
            self.changed();
        }
        if self.camera.is_some() {
            self.mapper.calibrate();
            self.say("Olhe pra frente, parado…", 2.0);
        } else {
            self.say("Centralizado", 1.5);
        }
    }

    pub fn model_cfg(&mut self) -> Option<&mut ModelCfg> {
        let name = &self.current.as_ref()?.name;
        Some(self.cfg.models.entry(name.clone()).or_default())
    }

    pub fn load_file(&mut self, path: &Path) {
        match config::read_model(path) {
            Ok(text) => {
                let name = path.file_stem().map_or_else(|| "modelo".into(), |n| n.to_string_lossy().into_owned());
                self.load(Some(path.to_path_buf()), name, text);
            }
            Err(e) => self.say(&format!("Não consegui abrir o modelo: {e}"), 9.0),
        }
    }

    pub fn load(&mut self, path: Option<PathBuf>, name: String, text: String) {
        let model = match Model::parse(&text) {
            Ok(m) => Arc::new(m),
            Err(e) => return self.say(&format!("Não consegui abrir o modelo: {e}"), 9.0),
        };
        self.cfg.last = path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        // o Remi se chamava "Ashiko": leva junto o que você tinha personalizado
        if name == "Remi" && !self.cfg.models.contains_key("Remi") {
            if let Some(old) = self.cfg.models.get("Ashiko").cloned() {
                self.cfg.models.insert(name.clone(), old);
            }
        }
        let cfg = self.cfg.models.entry(name.clone()).or_default();
        let mut puppet = Puppet::new(&model);
        let now = self.start.elapsed().as_secs_f64();
        for id in &cfg.on {
            puppet.set(id, true, now, true);
        }
        self.rig = resolve_rig(&model, &cfg.rig);
        self.puppet = Some(puppet);
        let text: Arc<str> = text.into();
        self.room.set_model(text.clone());
        self.current = Some(Loaded { path, name, text, model });
        self.hotkeys_dirty = true;
        self.changed();
        if self.rig[0].is_none() {
            self.say("Não achei um osso de cabeça: o modelo inteiro vai acompanhar você. Dá para escolher em Rastreio → Ossos do modelo.", 9.0);
        }
    }

    /// Copia a imagem para a pasta da cena e cria a camada.
    pub fn add_image(&mut self, path: &Path) -> Option<u64> {
        let (iw, ih) = match image::image_dimensions(path) {
            Ok(s) => s,
            Err(e) => {
                self.say(&format!("Não consegui abrir a imagem: {e}"), 6.0);
                return None;
            }
        };
        let folder = config::scene_dir();
        let name = path.file_stem().map_or_else(|| "imagem".into(), |n| n.to_string_lossy().into_owned());
        let ext = path.extension().map_or_else(|| "png".into(), |e| e.to_string_lossy().to_lowercase());
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let file = format!("{stamp}.{ext}");
        if let Err(e) = std::fs::create_dir_all(&folder).and_then(|_| std::fs::copy(path, folder.join(&file))) {
            self.say(&format!("Não consegui copiar a imagem: {e}"), 6.0);
            return None;
        }
        if !self.cfg.scene.on {
            self.scene_on(true);
        }
        let (cw, ch) = config::output_size(&self.cfg.opts);
        let id = self.cfg.scene.add_image(name, file, iw, ih, cw as f32, ch as f32);
        self.changed();
        Some(id)
    }

    pub fn scene_on(&mut self, on: bool) {
        self.cfg.scene.on = on;
        if on {
            self.cfg.scene.normalize();
            self.widescreen();
        }
        self.changed();
    }

    /// O padrão quadrado não serve para cena nem para câmera: passa para 16:9.
    pub fn widescreen(&mut self) {
        if self.cfg.opts.spout_size == "1080x1080" {
            self.cfg.opts.spout_size = "1280x720".into();
        }
    }

    /// Liga/desliga um toggle ou dispara um botão.
    pub fn activate(&mut self, id: &str) {
        let now = self.now();
        let Some(p) = &mut self.puppet else { return };
        if p.cat.buttons.iter().any(|b| b.id == id) {
            p.press(id, now);
        } else {
            let on = !p.on.contains(id);
            p.set(id, on, now, false);
        }
        let on: Vec<String> = p.on.iter().cloned().collect();
        if let Some(c) = self.model_cfg() {
            c.on = on;
        }
        self.changed();
    }

    pub fn camera_off(&mut self) {
        if let Some(c) = self.camera.take() {
            c.stop();
        }
        self.picture = None;
        self.cam_info.clear();
        self.mapper.face = None;
        self.mapper.samples = None;
        self.track_fps = 0.0;
    }

    pub fn set_mic(&mut self, on: bool) {
        self.mic = None;
        if on {
            match Mic::start() {
                Ok(m) => self.mic = Some(m),
                Err(e) => {
                    self.say(&format!("Microfone: {e}"), 6.0);
                    self.cfg.opts.mic = false;
                }
            }
        }
    }

    /// Um passo da animação: rastreio -> suavização -> pose do seu boneco.
    pub fn step(&mut self, dt: f32) -> Option<Vec<crate::model::Pose>> {
        if let Some(result) = self.mapper.calibration() {
            match result {
                Some(n) => {
                    self.cfg.neutral = Some(n);
                    self.changed();
                    self.say("Calibrado!", 2.0);
                }
                None => self.say("Não achei seu rosto. Tente calibrar de novo.", 4.0),
            }
        }
        // o zero do app 1.x é um pouco diferente deste rastreador: calibra sozinho na primeira vez
        let ours = self.cfg.neutral.as_ref().is_some_and(|n| n.by == "rust");
        if !ours && self.mapper.samples.is_none() && self.mapper.face.as_ref().is_some_and(|f| f.1.elapsed().as_secs_f32() < 0.5) {
            self.mapper.calibrate();
        }
        let neutral = self.cfg.neutral.clone().filter(|_| ours).unwrap_or_default();
        let (mut raw, face) = self.mapper.params(&self.cfg.opts, &neutral);
        self.face = face;
        let now = self.now();
        if !face && self.cfg.opts.auto_blink {
            let d = now - self.blink_at;
            let k = if (0.0..0.18).contains(&d) { 1.0 - (d - 0.09).abs() / 0.09 } else { 0.0 } as f32;
            if d > 0.18 {
                self.blink_at = now + 2.0 + (self.start.elapsed().subsec_nanos() % 3000) as f64 / 1000.0;
            }
            for n in ["blink", "blink_left", "blink_right"] {
                raw.insert(n, k);
            }
        }
        if let Some(m) = &self.mic {
            let v = m.mouth(self.cfg.opts.mic_gate, self.cfg.opts.mic_gain);
            let open = raw.get("mouth_open").copied().unwrap_or(0.0);
            raw.insert("mouth_open", open.max(v));
        }
        self.smoother.step(&raw, &self.cfg.opts, dt);
        let loaded = self.current.as_ref()?;
        let puppet = self.puppet.as_mut()?;
        let mouth = self.cfg.models.get(&loaded.name).map(|c| c.mouth).unwrap_or_default();
        let o = &self.cfg.opts;
        let options = MotionOptions { head_bones: o.head_bones, body_follow: o.body_follow, mouth_move: o.mouth_move, mouth_pos: [mouth.x, mouth.y] };
        let layers = puppet.layers(&loaded.model, now, &self.smoother.v);
        let extra = crate::puppet::motion(&self.smoother.v, &options, &loaded.model, &self.rig, &puppet.cat);
        Some(loaded.model.pose(&layers, &extra))
    }
}
