//! Pastas e configurações. O config.json é o mesmo do app 1.x: o que você ajustou continua valendo.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Opts {
    pub mirror: bool,
    pub head_bones: bool,
    pub link_eyes: bool,
    pub eye_level: String,
    pub eye_gain: f32,
    pub eye_dead: f32,
    pub eye_smooth: f32,
    pub head_comp: f32,
    pub eye_lock: bool,
    /// 0 = o olho acompanha tudo; 1 = quase sempre olhando para a frente
    pub eye_focus: f32,
    #[serde(rename = "invertEyeX")]
    pub invert_eye_x: bool,
    #[serde(rename = "invertEyeY")]
    pub invert_eye_y: bool,
    pub swap_eyes: bool,
    pub auto_blink: bool,
    pub show_cam: bool,
    pub head_gain: f32,
    pub body_follow: f32,
    pub mouth_gain: f32,
    /// quanto a sua boca precisa abrir para a do boneco começar a abrir
    pub mouth_gate: f32,
    pub mouth_move: f32,
    #[serde(rename = "invertMouthX")]
    pub invert_mouth_x: bool,
    pub blink_gain: f32,
    pub smooth: f32,
    pub mic: bool,
    pub mic_gain: f32,
    pub mic_gate: f32,
    pub cam_res: String,
    pub cam_fps: String,
    pub player_name: String,
    pub spout: bool,
    pub spout_size: String,
    /// enviar para a câmera virtual "BlockTuber"
    pub vcam: bool,
    /// quantas pessoas cabem na sala que você cria (contando você)
    pub room_max: f32,
    pub bg: String,
    pub bg_color: String,
    pub on_top: bool,
    pub camera: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            mirror: true, head_bones: true, link_eyes: false, eye_level: "equilibrado".into(), eye_gain: 0.9, eye_dead: 0.28, eye_smooth: 0.65, head_comp: 1.0, eye_lock: false, eye_focus: 0.7,
            invert_eye_x: true, invert_eye_y: false, swap_eyes: false, auto_blink: true, show_cam: false, head_gain: 1.0, body_follow: 0.3, mouth_gain: 1.0, mouth_gate: 0.12, mouth_move: 1.0,
            invert_mouth_x: false, blink_gain: 1.0, smooth: 0.45, mic: false, mic_gain: 1.0, mic_gate: 0.012, cam_res: "padrao".into(), cam_fps: "30".into(), player_name: String::new(),
            spout: true, spout_size: "1080x1080".into(), vcam: false, room_max: 8.0, bg: "#14131c".into(), bg_color: "#3366ff".into(), on_top: false, camera: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Item {
    pub label: String,
    pub color: String,
    pub key: String,
    pub hidden: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct ViewCfg {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
    pub angle: f32,
}
impl Default for ViewCfg {
    fn default() -> Self {
        ViewCfg { zoom: 1.0, x: 0.0, y: 0.0, angle: 0.0 }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Default)]
#[serde(default)]
pub struct Mouth {
    pub x: f32,
    pub y: f32,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct ModelCfg {
    pub on: Vec<String>,
    pub items: BTreeMap<String, Item>,
    pub order: Vec<String>,
    pub view: ViewCfg,
    pub rig: std::collections::HashMap<String, String>,
    pub mouth: Mouth,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub opts: Opts,
    pub models: BTreeMap<String, ModelCfg>,
    pub neutral: Option<crate::track::Neutral>,
    pub scene: crate::scene::Scene,
    pub last: String,
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// %APPDATA%\BlockTuber (no Linux, ~/.config/BlockTuber).
pub fn home() -> PathBuf {
    #[cfg(windows)]
    let base = env_dir("APPDATA");
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| env_dir("HOME").join(".config"));
    base.join("BlockTuber")
}

/// Pasta de configs em uso. O segundo valor avisa que a pasta escolhida sumiu.
pub fn dir() -> (PathBuf, bool) {
    match fs::read_to_string(home().join("pasta-configs.txt")) {
        Ok(s) if !s.trim().is_empty() => {
            let p = PathBuf::from(s.trim());
            if p.is_dir() { (p, false) } else { (home(), true) }
        }
        _ => (home(), false),
    }
}

fn write_safe(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

/// Lê campo por campo: um valor estranho (o app antigo gravava texto em alguns) não apaga o resto.
pub fn load() -> Config {
    let text = fs::read_to_string(dir().0.join("config.json")).unwrap_or_default();
    let Ok(mut v) = serde_json::from_str::<Value>(&text) else { return Config::default() };
    if let Some(opts) = v.get_mut("opts").and_then(Value::as_object_mut) {
        let good = serde_json::to_value(Opts::default()).unwrap_or_default();
        opts.retain(|k, val| match good.get(k) {
            Some(d) => (d.is_number() && val.is_number()) || (d.is_boolean() && val.is_boolean()) || (d.is_string() && val.is_string()),
            None => false,
        });
    }
    serde_json::from_value(v.clone()).unwrap_or_else(|_| {
        let mut c = Config::default();
        c.opts = serde_json::from_value(v["opts"].clone()).unwrap_or_default();
        c.scene = serde_json::from_value(v["scene"].clone()).unwrap_or_default();
        c
    })
}

pub fn save(cfg: &Config) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    write_safe(&dir().0.join("config.json"), text.as_bytes()).map_err(|e| e.to_string())
}

/// Passa a usar `new`. Se ela já tem config.json, ele vale (devolve true); senão leva o atual.
pub fn set_dir(new: &Path) -> Result<bool, String> {
    let old = dir().0;
    fs::create_dir_all(new).map_err(|e| e.to_string())?;
    let existing = new.join("config.json").is_file();
    if !existing && old != new && old.join("config.json").is_file() {
        fs::copy(old.join("config.json"), new.join("config.json")).map_err(|e| e.to_string())?;
    }
    write_safe(&home().join("pasta-configs.txt"), new.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    Ok(existing && old != new)
}

/// Pasta BlockTuber-modelos ao lado do programa (ou na sua pasta, se não der para escrever ali).
pub fn models_dir() -> PathBuf {
    let program = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok());
    match program.and_then(|e| e.parent().map(|p| p.join("BlockTuber-modelos"))) {
        Some(d) if !d.starts_with("/usr") && fs::create_dir_all(&d).is_ok() => d,
        _ if cfg!(windows) => env_dir("USERPROFILE").join("Documents").join("BlockTuber-modelos"),
        _ => env_dir("HOME").join("BlockTuber-modelos"),
    }
}

/// Coloca o modelo BASE e o guia na pasta, sem nunca passar por cima do que já existe.
pub fn seed_models() {
    let d = models_dir();
    if fs::create_dir_all(&d).is_err() {
        return;
    }
    for (name, text) in [("BASE.bbmodel", include_str!("../modelos/BASE.bbmodel")), ("COMO-FAZER.md", include_str!("../modelos/COMO-FAZER.md"))] {
        if !d.join(name).exists() {
            let _ = fs::write(d.join(name), text);
        }
    }
}

pub fn list_models() -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = fs::read_dir(models_dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bbmodel"))).collect();
    list.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    list
}

/// Texto do modelo; texturas guardadas fora do arquivo são lidas do .png ao lado e colocadas dentro.
pub fn read_model(path: &Path) -> Result<String, String> {
    use base64::Engine;
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 80_000_000 {
        return Err("arquivo grande demais".into());
    }
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let Ok(mut json) = serde_json::from_str::<Value>(&text) else { return Ok(text) };
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut changed = false;
    for t in json.get_mut("textures").and_then(Value::as_array_mut).into_iter().flatten() {
        if t["source"].as_str().is_some_and(|s| s.starts_with("data:image/")) {
            continue;
        }
        let name = t["name"].as_str().unwrap_or("");
        let found = [t["relative_path"].as_str().map(|r| folder.join(r)), t["path"].as_str().filter(|p| !p.is_empty()).map(Into::into), (!name.is_empty()).then(|| folder.join(name))]
            .into_iter()
            .flatten()
            .find(|p: &PathBuf| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) && p.is_file());
        if let Some(Ok(bytes)) = found.map(fs::read) {
            t["source"] = Value::String(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)));
            changed = true;
        }
    }
    Ok(if changed { json.to_string() } else { text })
}

/// Onde ficam as imagens usadas na cena.
pub fn scene_dir() -> PathBuf {
    dir().0.join("cena")
}

/// Tamanho do quadro enviado ao Spout e à câmera (e o formato da cena em camadas).
pub fn output_size(opts: &Opts) -> (u32, u32) {
    let (w, h) = opts.spout_size.split_once('x').unwrap_or(("1080", "1080"));
    (w.parse().unwrap_or(1080u32).clamp(64, 3840), h.parse().unwrap_or(1080u32).clamp(64, 2160))
}

pub fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|x| ["png", "jpg", "jpeg", "webp", "gif", "bmp"].iter().any(|e| x.eq_ignore_ascii_case(e)))
}
