//! Lê um .bbmodel (4.x e 5.x) com as mesmas regras de eixo do Blockbench. A geometria é montada uma
//! vez; a cada quadro só mudam as matrizes dos ossos, que a placa de vídeo aplica.
use base64::Engine;
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde_json::Value;
use std::collections::HashMap;

const DEG: f32 = std::f32::consts::PI / 180.0;

// ---------- expressões (números ou molang simples) ----------
pub type Expr = Box<dyn Fn(f32) -> f32 + Send + Sync>;

fn constant(n: f32) -> Expr {
    Box::new(move |_| n)
}

fn tokens(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    let (mut out, mut i) = (vec![], 0);
    while i < c.len() {
        let x = c[i];
        let start = i;
        if x.is_ascii_digit() || (x == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
        } else if x.is_ascii_alphabetic() || x == '_' {
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_' || c[i] == '.') {
                i += 1;
            }
        } else if "-+*/(),".contains(x) {
            i += 1;
        } else {
            i += 1;
            continue;
        }
        out.push(c[start..i].iter().collect());
    }
    out
}

struct Parser {
    tk: Vec<String>,
    i: usize,
    depth: u32,
}

impl Parser {
    fn peek(&self) -> &str {
        self.tk.get(self.i).map_or("", String::as_str)
    }
    fn next(&mut self) -> String {
        self.i += 1;
        self.tk.get(self.i - 1).cloned().unwrap_or_default()
    }
    fn expr(&mut self) -> Expr {
        let mut l = self.term();
        while matches!(self.peek(), "+" | "-") {
            let plus = self.next() == "+";
            let (a, b) = (l, self.term());
            l = if plus { Box::new(move |t| a(t) + b(t)) } else { Box::new(move |t| a(t) - b(t)) };
        }
        l
    }
    fn term(&mut self) -> Expr {
        let mut l = self.unary();
        while matches!(self.peek(), "*" | "/") {
            let times = self.next() == "*";
            let (a, b) = (l, self.unary());
            l = if times {
                Box::new(move |t| a(t) * b(t))
            } else {
                Box::new(move |t| {
                    let d = b(t);
                    a(t) / if d == 0.0 { 1.0 } else { d }
                })
            };
        }
        l
    }
    fn unary(&mut self) -> Expr {
        self.depth += 1;
        if self.depth > 64 {
            return constant(0.0);
        }
        let x = self.next();
        let out = match x.as_str() {
            "-" => {
                let v = self.unary();
                Box::new(move |t| -v(t))
            }
            "+" => self.unary(),
            "(" => {
                let v = self.expr();
                self.i += 1;
                v
            }
            "query.anim_time" | "q.anim_time" | "query.life_time" | "q.life_time" => Box::new(|t| t),
            "math.pi" => constant(std::f32::consts::PI),
            f if f.starts_with("math.") => {
                let name = f.to_string();
                self.i += 1;
                let mut args = vec![self.expr()];
                while self.peek() == "," {
                    self.i += 1;
                    args.push(self.expr());
                }
                self.i += 1;
                Box::new(move |t| {
                    let g = |i: usize| args.get(i).map_or(0.0, |a| a(t));
                    let (a, b, c) = (g(0), g(1), g(2));
                    match name.as_str() {
                        "math.sin" => (a * DEG).sin(),
                        "math.cos" => (a * DEG).cos(),
                        "math.abs" => a.abs(),
                        "math.min" => a.min(b),
                        "math.max" => a.max(b),
                        "math.floor" => a.floor(),
                        "math.ceil" => a.ceil(),
                        "math.round" => a.round(),
                        "math.trunc" => a.trunc(),
                        "math.sqrt" => a.max(0.0).sqrt(),
                        "math.exp" => a.exp(),
                        "math.pow" => a.powf(b),
                        "math.mod" => a % if b == 0.0 { 1.0 } else { b },
                        "math.clamp" => a.max(b).min(c),
                        "math.lerp" => a + (b - a) * c,
                        "math.asin" => a.asin() / DEG,
                        "math.acos" => a.acos() / DEG,
                        "math.atan" => a.atan() / DEG,
                        _ => 0.0,
                    }
                })
            }
            n => constant(n.parse().unwrap_or(0.0)),
        };
        self.depth -= 1;
        out
    }
}

fn compile(v: Option<&Value>, base: f32) -> Expr {
    match v {
        None | Some(Value::Null) => constant(base),
        Some(Value::Number(n)) => constant(n.as_f64().unwrap_or(0.0) as f32),
        Some(Value::String(s)) => {
            let s = s.trim().to_lowercase();
            if s.is_empty() {
                return constant(0.0);
            }
            match s.parse::<f32>() {
                Ok(n) => constant(n),
                Err(_) => Parser { tk: tokens(&s), i: 0, depth: 0 }.expr(),
            }
        }
        _ => constant(base),
    }
}

// ---------- animações ----------
#[derive(Clone, Copy, PartialEq)]
enum Interp {
    Linear,
    Step,
    CatmullRom,
    Bezier,
}

struct Handles {
    lt: Vec3,
    lv: Vec3,
    rt: Vec3,
    rv: Vec3,
}

struct Key {
    t: f32,
    interp: Interp,
    v: [Expr; 3],
    out: [Expr; 3],
    h: Handles,
}

struct Track {
    bone: String,
    rot: Vec<Key>,
    pos: Vec<Key>,
    scale: Vec<Key>,
}

pub struct Animation {
    pub length: f32,
    pub looping: String,
    tracks: Vec<Track>,
}

/// O que uma animação manda cada osso fazer num instante.
pub struct Sample {
    pub bone: usize,
    pub rot: Option<Vec3>,
    pub pos: Option<Vec3>,
    pub scale: Option<Vec3>,
}

fn value(k: &[Expr; 3], t: f32) -> Vec3 {
    Vec3::new(k[0](t), k[1](t), k[2](t))
}

fn bezier(a: &Key, b: &Key, j: usize, v1: f32, v2: f32, t: f32) -> f32 {
    let gap = b.t - a.t;
    let (x1, y1) = (a.t + a.h.rt[j].max(0.0).min(gap), v1 + a.h.rv[j]);
    let (x2, y2) = (b.t + b.h.lt[j].min(0.0).max(-gap), v2 + b.h.lv[j]);
    let at = |p0: f32, p1: f32, p2: f32, p3: f32, u: f32| {
        let w = 1.0 - u;
        w * w * w * p0 + 3.0 * w * w * u * p1 + 3.0 * w * u * u * p2 + u * u * u * p3
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..20 {
        let m = (lo + hi) / 2.0;
        if at(a.t, x1, x2, b.t, m) < t {
            lo = m;
        } else {
            hi = m;
        }
    }
    at(v1, y1, y2, v2, (lo + hi) / 2.0)
}

fn sample_channel(keys: &[Key], t: f32) -> Option<Vec3> {
    let (first, last) = (keys.first()?, keys.last()?);
    if t <= first.t {
        return Some(value(&first.v, t));
    }
    if t >= last.t {
        return Some(value(&last.out, t));
    }
    let hi = keys.partition_point(|k| k.t <= t).clamp(1, keys.len() - 1);
    let (a, b) = (&keys[hi - 1], &keys[hi]);
    let span = b.t - a.t;
    let f = (t - a.t) / if span == 0.0 { 1.0 } else { span };
    let p1 = value(&a.out, t);
    if a.interp == Interp::Step {
        return Some(p1);
    }
    let p2 = value(&b.v, t);
    if a.interp == Interp::Bezier || b.interp == Interp::Bezier {
        return Some(Vec3::from_array(std::array::from_fn(|j| bezier(a, b, j, p1[j], p2[j], t))));
    }
    if a.interp == Interp::CatmullRom || b.interp == Interp::CatmullRom {
        let p0 = value(&keys[(hi - 1).saturating_sub(1)].out, t);
        let p3 = value(&keys[(hi + 1).min(keys.len() - 1)].v, t);
        return Some(0.5 * (2.0 * p1 + (p2 - p0) * f + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * f * f + (3.0 * p1 - p0 - 3.0 * p2 + p3) * f * f * f));
    }
    Some(p1 + (p2 - p1) * f)
}

fn vec3_of(v: Option<&Value>, d: f32) -> Vec3 {
    match v.and_then(Value::as_array) {
        Some(a) if a.len() >= 3 => Vec3::new(num(&a[0], d), num(&a[1], d), num(&a[2], d)),
        _ => Vec3::splat(d),
    }
}
fn num(v: &Value, d: f32) -> f32 {
    v.as_f64().map(|x| x as f32).or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(d)
}

// ---------- geometria ----------
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub light: f32,
    pub bones: [u32; 4],
    pub weights: [f32; 4],
}

pub struct Texture {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub frames: u32,
    frame_time: f32,
    pub blend: bool,
}

impl Texture {
    pub fn frame_at(&self, t: f64) -> u32 {
        if self.frames > 1 {
            ((t * 20.0 / self.frame_time as f64).floor() as u64 % self.frames as u64) as u32
        } else {
            0
        }
    }
}

/// Um grupo de triângulos que usa a mesma textura (None = sem textura).
pub struct Batch {
    pub texture: Option<usize>,
    pub first: u32,
    pub count: u32,
}

pub struct Bone {
    pub uuid: String,
    pub name: String,
    pub parent: Option<usize>,
    pub hidden: bool,
    pos: Vec3,
    rot: Vec3,
    /// Caixa do que o grupo (e os filhos) desenha, nas coordenadas dele.
    bbox: Option<(Vec3, Vec3)>,
}

/// Pose pronta de um osso (é isso que vai para os amigos da sala).
#[derive(Clone, Copy)]
pub struct Pose {
    pub visible: bool,
    pub pos: Vec3,
    pub rot: Vec3,
    pub scale: Vec3,
}

impl Pose {
    fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, quat(self.rot), self.pos)
    }
}

/// Mesma ordem 'ZYX' do three.js: R = Rz · Ry · Rx.
fn quat(r: Vec3) -> Quat {
    Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x)
}

#[derive(Default, Clone, Copy)]
pub struct Extra {
    pub rot: Option<Vec3>,
    pub scale: Option<Vec3>,
    pub mv: Option<[f32; 2]>,
    pub hinge: bool,
}

#[derive(Clone, Copy)]
pub struct Frame {
    pub size: f32,
    pub mid: [f32; 3],
    pub width: f32,
}

pub struct Model {
    pub bones: Vec<Bone>,
    /// Matriz que cada entrada dos vértices usa: (osso, inverso do repouso).
    pub joints: Vec<(usize, Mat4)>,
    pub vertices: Vec<Vertex>,
    pub batches: Vec<Batch>,
    pub textures: Vec<Texture>,
    pub animations: Vec<(String, Animation)>,
    pub frame: Frame,
    by_uuid: HashMap<String, usize>,
}

const FACES: [(&str, [[u8; 3]; 4], [f32; 3]); 6] = [
    ("north", [[1, 1, 0], [0, 1, 0], [1, 0, 0], [0, 0, 0]], [0.0, 0.0, -1.0]),
    ("south", [[0, 1, 1], [1, 1, 1], [0, 0, 1], [1, 0, 1]], [0.0, 0.0, 1.0]),
    ("east", [[1, 1, 1], [1, 1, 0], [1, 0, 1], [1, 0, 0]], [1.0, 0.0, 0.0]),
    ("west", [[0, 1, 0], [0, 1, 1], [0, 0, 0], [0, 0, 1]], [-1.0, 0.0, 0.0]),
    ("up", [[0, 1, 0], [1, 1, 0], [0, 1, 1], [1, 1, 1]], [0.0, 1.0, 0.0]),
    ("down", [[0, 0, 1], [1, 0, 1], [0, 0, 0], [1, 0, 0]], [0.0, -1.0, 0.0]),
];

fn shade(n: Vec3) -> f32 {
    let s = n * n;
    (s.x * 0.66 + s.y * if n.y > 0.0 { 1.0 } else { 0.55 } + s.z * 0.86).min(1.0)
}

fn texture_of(t: &Value, w: f32, h: f32) -> Texture {
    let blank = Texture { w: 1, h: 1, rgba: vec![0; 4], frames: 1, frame_time: 1.0, blend: false };
    let Some(data) = t["source"].as_str().filter(|s| s.starts_with("data:image/")).and_then(|s| s.split_once(',')) else { return blank };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.1.trim()) else { return blank };
    let Ok(img) = image::load_from_memory(&bytes) else { return blank };
    let img = img.to_rgba8();
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 || iw > 8192 || ih > 8192 {
        return blank;
    }
    // quadros empilhados (textura animada do Blockbench)
    let frames = ((ih as f32 * w) / (iw as f32 * h)).round().max(1.0) as u32;
    // meio-transparente (vidro, fantasma...) precisa de mistura; recorte comum não
    let soft = img.pixels().filter(|p| p[3] > 25 && p[3] < 230).count();
    let blend = soft as f64 > (iw * ih) as f64 * 0.02;
    Texture { w: iw, h: ih, rgba: img.into_raw(), frames, frame_time: num(&t["frame_time"], 1.0).max(1.0), blend }
}

struct Builder<'a> {
    elements: HashMap<&'a str, &'a Value>,
    groups: HashMap<&'a str, &'a Value>,
    bones: Vec<Bone>,
    rest: Vec<Pose>,
    /// (textura, vértices)
    buckets: Vec<(Option<usize>, Vec<Vertex>)>,
    uv_size: Vec<(f32, f32)>,
    joints: Vec<(usize, Mat4)>,
    rigid: HashMap<usize, u32>,
    armatures: Vec<Armature<'a>>,
}

struct Armature<'a> {
    node: usize,
    bones: Vec<(usize, &'a Value)>,
    meshes: Vec<&'a Value>,
}

fn is_node(e: &Value) -> bool {
    matches!(e["type"].as_str(), Some("armature" | "armature_bone"))
}

impl<'a> Builder<'a> {
    fn bucket(&mut self, tex: Option<usize>) -> &mut Vec<Vertex> {
        let i = match self.buckets.iter().position(|b| b.0 == tex) {
            Some(i) => i,
            None => {
                self.buckets.push((tex, vec![]));
                self.buckets.len() - 1
            }
        };
        &mut self.buckets[i].1
    }

    fn joint(&mut self, bone: usize) -> u32 {
        if let Some(&j) = self.rigid.get(&bone) {
            return j;
        }
        self.joints.push((bone, Mat4::IDENTITY));
        let j = self.joints.len() as u32 - 1;
        self.rigid.insert(bone, j);
        j
    }

    fn push_bone(&mut self, uuid: String, name: String, parent: Option<usize>, hidden: bool, pos: Vec3, rot: Vec3) -> usize {
        self.bones.push(Bone { uuid, name, parent, hidden, pos, rot, bbox: None });
        self.rest.push(Pose { visible: !hidden, pos, rot, scale: Vec3::ONE });
        self.bones.len() - 1
    }

    fn walk(&mut self, uuid: &str, children: Option<&'a Vec<Value>>, node: Option<&'a Value>, parent: usize, parent_origin: Vec3, armature: Option<usize>, depth: u32) {
        if depth > 64 || self.bones.len() > 4000 {
            return;
        }
        let extra = self.groups.get(uuid).copied().or_else(|| self.elements.get(uuid).copied().filter(|e| is_node(e)));
        let info = extra.or(node);
        let get = |k: &str| info.map_or(&Value::Null, |i| &i[k]);
        let children = children.or_else(|| get("children").as_array());
        let kind = get("type").as_str().unwrap_or("");
        let (origin, rot) = (vec3_of(Some(get("origin")), 0.0), vec3_of(Some(get("rotation")), 0.0) * DEG);
        let is_bone = kind == "armature_bone";
        let name = get("name").as_str().unwrap_or("").to_string();
        let hidden = get("visibility").as_bool() == Some(false);
        // ossos de armature guardam a posição relativa ao osso pai; grupos, a posição absoluta
        let from = if is_bone { Vec3::ZERO } else { parent_origin };
        let me = self.push_bone(uuid.to_string(), name, Some(parent), hidden, origin - from, rot);
        let mut armature = armature;
        if kind == "armature" {
            armature = Some(self.armatures.len());
            self.armatures.push(Armature { node: me, bones: vec![], meshes: vec![] });
        } else if is_bone {
            if let (Some(a), Some(i)) = (armature, info) {
                self.armatures[a].bones.push((me, &i["vertex_weights"]));
            }
        }
        let own = if is_bone || kind == "armature" { Vec3::ZERO } else { origin };
        let mut cubes = vec![];
        for child in children.into_iter().flatten() {
            match child.as_str() {
                Some(id) => {
                    let Some(e) = self.elements.get(id).copied() else { continue };
                    if is_node(e) {
                        self.walk(id, e["children"].as_array(), None, me, own, armature, depth + 1);
                    } else {
                        cubes.push(e);
                    }
                }
                None => self.walk(child["uuid"].as_str().unwrap_or(""), child["children"].as_array(), Some(child), me, own, armature, depth + 1),
            }
        }
        if let Some(a) = armature.filter(|&a| self.armatures[a].node == me) {
            let (meshes, rest): (Vec<_>, Vec<_>) = cubes.into_iter().partition(|e| e["type"] == "mesh");
            self.armatures[a].meshes.extend(meshes);
            cubes = rest;
        }
        self.add_elements(me, &cubes, own, hidden, None);
    }

    fn add_elements(&mut self, bone: usize, list: &[&Value], origin: Vec3, group_hidden: bool, skin: Option<&dyn Fn(&str, &str) -> ([u32; 4], [f32; 4])>) {
        let joint = self.joint(bone);
        for e in list {
            // cubo oculto dentro de grupo oculto continua valendo (o olho do grupo desliga os dois)
            if e["visibility"].as_bool() == Some(false) && !group_hidden {
                continue;
            }
            let eo = vec3_of(e.get("origin"), 0.0);
            let q = quat(vec3_of(e.get("rotation"), 0.0) * DEG);
            let name = e["name"].as_str().unwrap_or("").to_lowercase();
            let emit = num(&e["light_emission"], 0.0) > 0.0 || name.contains("glow") || name.contains("brilho");
            let place = |p: Vec3| q * (p - eo) + (eo - origin);
            let uuid = e["uuid"].as_str().unwrap_or("");
            let kind = e["type"].as_str().unwrap_or("cube");
            let rigid = ([joint, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
            let texture = |f: &Value, count: usize| f["texture"].as_u64().map(|t| t as usize).filter(|&t| t < count);
            let count = self.uv_size.len();
            if kind == "mesh" {
                let verts = &e["vertices"];
                for f in e["faces"].as_object().into_iter().flat_map(|m| m.values()) {
                    let Some(ids) = f["vertices"].as_array().filter(|v| (3..=64).contains(&v.len())) else { continue };
                    let mut ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
                    let tex = texture(f, count);
                    let local = |id: &str| vec3_of(verts.get(id), 0.0);
                    if ids.len() == 4 {
                        // ordena o quadrilátero em volta do centro
                        let c = ids.iter().map(|i| local(i)).sum::<Vec3>() / 4.0;
                        let v: Vec<Vec3> = ids.iter().map(|i| local(i) - c).collect();
                        let n = v[0].cross(v[1]).normalize_or_zero();
                        let u = v[0].normalize_or_zero();
                        let w = n.cross(u);
                        let mut order: Vec<(f32, &str)> = ids.iter().zip(&v).map(|(id, p)| (p.dot(w).atan2(p.dot(u)), *id)).collect();
                        order.sort_by(|a, b| a.0.total_cmp(&b.0));
                        ids = order.into_iter().map(|x| x.1).collect();
                    }
                    if ids.len() < 3 {
                        continue;
                    }
                    let pts: Vec<Vec3> = ids.iter().map(|i| place(eo + local(i))).collect();
                    let n = (pts[1] - pts[0]).cross(pts[2] - pts[0]).normalize_or_zero();
                    let light = if emit { 1.0 } else { shade(n) };
                    let vertex = |i: usize| {
                        let uv = tex.map_or([0.0, 0.0], |t| {
                            let u = &f["uv"][ids[i]];
                            [num(&u[0], 0.0) / self.uv_size[t].0, num(&u[1], 0.0) / self.uv_size[t].1]
                        });
                        let (bones, weights) = skin.map_or(rigid, |s| s(uuid, ids[i]));
                        Vertex { pos: pts[i].to_array(), uv, light, bones, weights }
                    };
                    let tris: Vec<Vertex> = (2..ids.len()).flat_map(|j| [vertex(0), vertex(j - 1), vertex(j)]).collect();
                    self.bucket(tex).extend(tris);
                }
                continue;
            }
            if kind != "cube" {
                continue;
            }
            let inflate = num(&e["inflate"], 0.0);
            let lo = vec3_of(e.get("from"), 0.0) - Vec3::splat(inflate);
            let hi = vec3_of(e.get("to"), 0.0) + Vec3::splat(inflate);
            for (face, corners, normal) in FACES {
                let f = &e["faces"][face];
                if !f.is_object() || f["texture"].is_null() && f.get("texture").is_some() || f["texture"] == Value::Bool(false) {
                    continue;
                }
                let tex = texture(f, count);
                let r = &f["uv"];
                let (u1, v1, u2, v2) = (num(&r[0], 0.0), num(&r[1], 0.0), num(&r[2], 0.0), num(&r[3], 0.0));
                let mut uvs = [[u1, v1], [u2, v1], [u1, v2], [u2, v2]];
                const RING: [usize; 4] = [0, 1, 3, 2];
                let steps = (num(&f["rotation"], 0.0) / 90.0).rem_euclid(4.0) as usize;
                if steps > 0 {
                    let old = uvs;
                    for (j, corner) in RING.iter().enumerate() {
                        uvs[*corner] = old[RING[(j + 4 - steps) % 4]];
                    }
                }
                let light = if emit { 1.0 } else { shade(q * Vec3::from_array(normal)) };
                let quad: [Vertex; 4] = std::array::from_fn(|i| {
                    let c = corners[i];
                    let p = Vec3::new(if c[0] == 1 { hi.x } else { lo.x }, if c[1] == 1 { hi.y } else { lo.y }, if c[2] == 1 { hi.z } else { lo.z });
                    let uv = tex.map_or([0.0, 0.0], |t| [uvs[i][0] / self.uv_size[t].0, uvs[i][1] / self.uv_size[t].1]);
                    Vertex { pos: place(p).to_array(), uv, light, bones: rigid.0, weights: rigid.1 }
                });
                self.bucket(tex).extend([0usize, 2, 1, 2, 3, 1].map(|i| quad[i]));
            }
        }
    }

    fn worlds(&self, poses: &[Pose]) -> Vec<Mat4> {
        let mut out: Vec<Mat4> = Vec::with_capacity(poses.len());
        for (i, p) in poses.iter().enumerate() {
            let parent = self.bones[i].parent.map_or(Mat4::IDENTITY, |b| out[b]);
            out.push(parent * p.matrix());
        }
        out
    }

    /// Malhas de uma armature: cada vértice segue até 4 ossos, com os pesos do Blockbench.
    fn add_skins(&mut self) {
        for a in std::mem::take(&mut self.armatures) {
            if a.meshes.is_empty() {
                continue;
            }
            if a.bones.is_empty() {
                self.add_elements(a.node, &a.meshes, Vec3::ZERO, self.bones[a.node].hidden, None);
                continue;
            }
            let worlds = self.worlds(&self.rest);
            let bind = worlds[a.node];
            let base = self.joints.len() as u32;
            for (bone, _) in &a.bones {
                self.joints.push((*bone, worlds[*bone].inverse() * bind));
            }
            // vértice sem peso nenhum fica preso ao próprio nó da armature
            let still = self.joint(a.node);
            let weights_of = |mesh: &str, key: &str| {
                let short = format!("{}:{key}", mesh.get(..6).unwrap_or(mesh));
                let mut list: Vec<(u32, f32)> = a
                    .bones
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (_, w))| {
                        let v = w.get(&short).or_else(|| w.get(key)).map(|v| num(v, 0.0))?;
                        (v != 0.0).then_some((base + i as u32, v))
                    })
                    .collect();
                list.sort_by(|x, y| y.1.total_cmp(&x.1));
                list.truncate(4);
                let total: f32 = list.iter().map(|x| x.1).sum();
                if total == 0.0 {
                    return ([still, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
                }
                (std::array::from_fn(|i| list.get(i).map_or(0, |x| x.0)), std::array::from_fn(|i| list.get(i).map_or(0.0, |x| x.1 / total)))
            };
            self.add_elements(a.node, &a.meshes, Vec3::ZERO, false, Some(&weights_of));
        }
    }

    /// Posição de um vértice no mundo, para medir o modelo.
    fn place(&self, v: &Vertex, worlds: &[Mat4]) -> (usize, Vec3) {
        let mut p = Vec3::ZERO;
        for i in 0..4 {
            if v.weights[i] != 0.0 {
                let (bone, inverse) = self.joints[v.bones[i] as usize];
                p += (worlds[bone] * inverse).transform_point3(Vec3::from(v.pos)) * v.weights[i];
            }
        }
        (self.joints[v.bones[0] as usize].0, p)
    }

    fn visible(&self) -> Vec<bool> {
        let mut out: Vec<bool> = Vec::with_capacity(self.bones.len());
        for b in &self.bones {
            out.push(!b.hidden && b.parent.is_none_or(|p| out[p]));
        }
        out
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let worlds = self.worlds(&self.rest);
        let visible = self.visible();
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for (_, verts) in &self.buckets {
            for v in verts {
                let (bone, p) = self.place(v, &worlds);
                if visible[bone] {
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        if lo.x > hi.x { (Vec3::new(-8.0, 0.0, -8.0), Vec3::new(8.0, 32.0, 8.0)) } else { (lo, hi) }
    }
}

fn parse_animation(a: &Value, bones: &HashMap<String, usize>) -> Animation {
    let mut tracks = vec![];
    for (uuid, an) in a["animators"].as_object().into_iter().flatten() {
        let _ = bones;
        let mut t = Track { bone: uuid.clone(), rot: vec![], pos: vec![], scale: vec![] };
        for k in an["keyframes"].as_array().into_iter().flatten() {
            let channel = k["channel"].as_str().unwrap_or("");
            let base = if channel == "scale" { 1.0 } else { 0.0 };
            let uniform = k["uniform"].as_bool().unwrap_or(false);
            let point = |d: &Value| {
                let x = d.get("x").filter(|v| !v.is_null());
                let other = |axis: &str| d.get(axis).filter(|v| !v.is_null()).or(if uniform { x } else { None });
                [compile(x, base), compile(other("y"), base), compile(other("z"), base)]
            };
            let empty = Value::Null;
            let pts = k["data_points"].as_array().filter(|p| !p.is_empty());
            let first = pts.and_then(|p| p.first()).unwrap_or(&empty);
            let last = pts.and_then(|p| p.last()).unwrap_or(&empty);
            let interp = match k["interpolation"].as_str() {
                Some("step") => Interp::Step,
                Some("catmullrom") => Interp::CatmullRom,
                Some("bezier") => Interp::Bezier,
                _ => Interp::Linear,
            };
            let handle = |name: &str, d: f32| if k[name].is_array() { vec3_of(k.get(name), d) } else { Vec3::splat(d) };
            let h = Handles { lt: handle("bezier_left_time", -0.1), lv: handle("bezier_left_value", 0.0), rt: handle("bezier_right_time", 0.1), rv: handle("bezier_right_value", 0.0) };
            let key = Key { t: num(&k["time"], 0.0), interp, v: point(first), out: point(last), h };
            match channel {
                "rotation" => t.rot.push(key),
                "position" => t.pos.push(key),
                "scale" => t.scale.push(key),
                _ => {}
            }
        }
        for list in [&mut t.rot, &mut t.pos, &mut t.scale] {
            list.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        tracks.push(t);
    }
    Animation { length: num(&a["length"], 0.0), looping: a["loop"].as_str().unwrap_or("once").to_string(), tracks }
}

impl Model {
    pub fn parse(text: &str) -> Result<Model, String> {
        let json: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| "o arquivo não é um .bbmodel válido".to_string())?;
        let (Some(outliner), Some(elements)) = (json["outliner"].as_array(), json["elements"].as_array()) else {
            return Err("este arquivo não parece um .bbmodel".into());
        };
        let res = (num(&json["resolution"]["width"], 16.0), num(&json["resolution"]["height"], 16.0));
        let mut textures = vec![];
        let mut uv_size = vec![];
        for t in json["textures"].as_array().into_iter().flatten().take(64) {
            let w = Some(num(&t["uv_width"], 0.0)).filter(|&v| v > 0.0).unwrap_or(res.0).max(1.0);
            let h = Some(num(&t["uv_height"], 0.0)).filter(|&v| v > 0.0).unwrap_or(res.1).max(1.0);
            uv_size.push((w, h));
            textures.push(texture_of(t, w, h));
        }
        let by_id = |v: &'_ [Value]| -> HashMap<String, usize> { v.iter().enumerate().filter_map(|(i, e)| Some((e["uuid"].as_str()?.to_string(), i))).collect() };
        let _ = by_id;
        let index = |v: &[Value]| -> Vec<(String, usize)> { v.iter().enumerate().filter_map(|(i, e)| Some((e["uuid"].as_str()?.to_string(), i))).collect() };
        let element_ids = index(elements);
        let empty = vec![];
        let groups = json["groups"].as_array().unwrap_or(&empty);
        let group_ids = index(groups);
        let mut b = Builder {
            elements: element_ids.iter().map(|(k, i)| (k.as_str(), &elements[*i])).collect(),
            groups: group_ids.iter().map(|(k, i)| (k.as_str(), &groups[*i])).collect(),
            bones: vec![], rest: vec![], buckets: vec![], uv_size, joints: vec![], rigid: HashMap::new(), armatures: vec![],
        };
        // tudo dentro de um "pivô" no centro: modelos sem osso de cabeça se mexem inteiros
        let pivot = b.push_bone("__pivo".into(), "__pivo".into(), None, false, Vec3::ZERO, Vec3::ZERO);
        let content = b.push_bone("__conteudo".into(), "__conteudo".into(), Some(pivot), false, Vec3::ZERO, Vec3::ZERO);
        let mut loose = vec![];
        for n in outliner {
            match n.as_str() {
                Some(id) => {
                    let Some(e) = b.elements.get(id).copied() else { continue };
                    if is_node(e) {
                        b.walk(id, e["children"].as_array(), None, content, Vec3::ZERO, None, 0);
                    } else {
                        loose.push(e);
                    }
                }
                None => b.walk(n["uuid"].as_str().unwrap_or(""), n["children"].as_array(), Some(n), content, Vec3::ZERO, None, 0),
            }
        }
        b.add_elements(content, &loose, Vec3::ZERO, false, None);
        b.add_skins();

        // o pivô vai para o centro do modelo (é em volta dele que o modelo inteiro inclina)
        let (lo, hi) = b.bounds();
        let c = (lo + hi) / 2.0;
        for (i, p) in [(pivot, c), (content, -c)] {
            b.bones[i].pos = p;
            b.rest[i].pos = p;
        }
        let (lo, hi) = b.bounds();
        let size = (hi.y - lo.y).max((hi.x - lo.x) * 0.8).max((hi.z - lo.z) * 0.6).max(0.5);
        let frame = Frame { size, mid: ((lo + hi) / 2.0).to_array(), width: hi.x - lo.x };

        // caixa de cada grupo no espaço dele (para fechar os olhos em volta do próprio meio)
        let worlds = b.worlds(&b.rest);
        let inverses: Vec<Mat4> = worlds.iter().map(|m| m.inverse()).collect();
        let mut boxes: Vec<Option<(Vec3, Vec3)>> = vec![None; b.bones.len()];
        for (_, verts) in &b.buckets {
            for v in verts {
                // malha presa a esqueleto não entra (como no app antigo)
                if v.weights[0] != 1.0 {
                    continue;
                }
                let (bone, p) = b.place(v, &worlds);
                let mut node = Some(bone);
                while let Some(i) = node {
                    let q = inverses[i].transform_point3(p);
                    boxes[i] = Some(boxes[i].map_or((q, q), |(a, z)| (a.min(q), z.max(q))));
                    node = b.bones[i].parent;
                }
            }
        }
        for (bone, bbox) in b.bones.iter_mut().zip(boxes) {
            bone.bbox = bbox;
        }

        let mut vertices = vec![];
        let mut batches = vec![];
        for (texture, verts) in std::mem::take(&mut b.buckets) {
            batches.push(Batch { texture, first: vertices.len() as u32, count: verts.len() as u32 });
            vertices.extend(verts);
        }
        // os semitransparentes por último
        batches.sort_by_key(|b| b.texture.is_some_and(|t| textures[t].blend));
        let by_uuid: HashMap<String, usize> = b.bones.iter().enumerate().map(|(i, x)| (x.uuid.clone(), i)).collect();
        let mut animations: Vec<(String, Animation)> = vec![];
        for a in json["animations"].as_array().into_iter().flatten() {
            let name = a["name"].as_str().unwrap_or("").to_string();
            animations.retain(|x| x.0 != name);
            animations.push((name, parse_animation(a, &by_uuid)));
        }
        if b.joints.is_empty() {
            b.joints.push((pivot, Mat4::IDENTITY));
        }
        Ok(Model { bones: b.bones, joints: b.joints, vertices, batches, textures, animations, frame, by_uuid })
    }

    pub fn animation(&self, name: &str) -> Option<&Animation> {
        self.animations.iter().find(|a| a.0 == name).map(|a| &a.1)
    }

    pub fn sample(&self, name: &str, t: f32, out: &mut Vec<Sample>) {
        let Some(a) = self.animation(name) else { return };
        for tr in &a.tracks {
            let Some(&bone) = self.by_uuid.get(&tr.bone) else { continue };
            out.push(Sample { bone, rot: sample_channel(&tr.rot, t), pos: sample_channel(&tr.pos, t), scale: sample_channel(&tr.scale, t) });
        }
    }

    pub fn rest(&self) -> Vec<Pose> {
        self.bones.iter().map(|b| Pose { visible: !b.hidden, pos: b.pos, rot: b.rot, scale: Vec3::ONE }).collect()
    }

    /// layers: amostras das animações; extra: o que o rastreio soma em cada osso.
    pub fn pose(&self, layers: &[Sample], extra: &HashMap<usize, Extra>) -> Vec<Pose> {
        struct Acc {
            rot: Vec3,
            pos: Vec3,
            scale: Vec3,
            visible: Option<bool>,
        }
        let mut acc: Vec<Option<Acc>> = (0..self.bones.len()).map(|_| None).collect();
        for s in layers {
            let hidden = self.bones[s.bone].hidden;
            let a = acc[s.bone].get_or_insert(Acc { rot: Vec3::ZERO, pos: Vec3::ZERO, scale: Vec3::ONE, visible: None });
            a.rot += s.rot.unwrap_or(Vec3::ZERO);
            a.pos += s.pos.unwrap_or(Vec3::ZERO);
            if let Some(sc) = s.scale {
                let on = sc.abs().max_element() > 0.001;
                if on {
                    a.scale *= sc.abs().max(Vec3::splat(0.001));
                }
                // grupo oculto: basta uma fonte ligar. grupo visível: basta uma fonte desligar.
                a.visible = Some(match a.visible {
                    None => on,
                    Some(v) if hidden => v || on,
                    Some(v) => v && on,
                });
            }
        }
        let mut out = self.rest();
        for (i, p) in out.iter_mut().enumerate() {
            if let Some(a) = &acc[i] {
                p.pos += Vec3::new(-a.pos.x, a.pos.y, a.pos.z);
                p.rot += Vec3::new(-a.rot.x, -a.rot.y, a.rot.z) * DEG;
                p.scale = a.scale;
                p.visible = a.visible.unwrap_or(!self.bones[i].hidden);
            }
            if let Some(x) = extra.get(&i) {
                self.apply_extra(i, x, p);
            }
        }
        out
    }

    /// Muito modelo deixa o pivô do grupo lá no zero; por isso os olhos fecham em volta do próprio
    /// meio, e a mandíbula com pivô longe usa a parte de trás/cima dela.
    fn apply_extra(&self, bone: usize, x: &Extra, p: &mut Pose) {
        let mut about = None;
        if let Some((lo, hi)) = self.bones[bone].bbox {
            let c = (lo + hi) / 2.0;
            if x.scale.is_some() {
                about = Some(c);
            } else if x.hinge && c.length() > (hi - lo).length() {
                about = Some(Vec3::new(c.x, hi.y, hi.z));
            }
        }
        let before = about.map(|a| quat(p.rot) * (a * p.scale));
        if let Some(r) = x.rot {
            p.rot += r;
        }
        if let Some(s) = x.scale {
            p.scale *= s;
        }
        if let (Some(a), Some(b)) = (about, before) {
            p.pos += b - quat(p.rot) * (a * p.scale);
        }
        // deslocamento em "pixels" do Blockbench; x positivo = direita da tela
        if let Some([mx, my]) = x.mv {
            p.pos.x -= mx;
            p.pos.y += my;
        }
    }

    /// Matrizes para a placa de vídeo (osso escondido vira zero e some).
    pub fn matrices(&self, poses: &[Pose], out: &mut Vec<Mat4>) {
        let mut world: Vec<(Mat4, bool)> = Vec::with_capacity(self.bones.len());
        for (b, p) in self.bones.iter().zip(poses) {
            let (parent, visible) = b.parent.map_or((Mat4::IDENTITY, true), |i| world[i]);
            world.push((parent * p.matrix(), visible && p.visible));
        }
        out.clear();
        out.extend(self.joints.iter().map(|(bone, inverse)| if world[*bone].1 { world[*bone].0 * *inverse } else { Mat4::ZERO }));
    }
}
