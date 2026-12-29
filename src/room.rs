//! Sala entre PCs por retransmissão cifrada (MQTT público): ninguém se conecta direto em ninguém.
//! É o mesmo protocolo do app 1.3, então quem ainda está nele entra na mesma sala.
//! Tudo o que chega de fora é conferido antes de usar.
use crate::model::{Model, Pose};
use crate::state::Shared;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use glam::Vec3;
use rumqttc::{Client, Event, MqttOptions, Packet, QoS, Transport};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const BROKERS: [(&str, u16); 3] = [("wss://broker.hivemq.com:8884/mqtt", 8884), ("wss://test.mosquitto.org:8081/mqtt", 8081), ("wss://broker.emqx.io:8084/mqtt", 8084)];
const CHUNK: usize = 90_000;
const MAX_MESSAGE: usize = 45_000_000;
const MAX_MODEL: usize = 40_000_000;
pub const MAX_PEOPLE: usize = 16;
const SILENCE: Duration = Duration::from_secs(20);
pub const RULES: [(&str, &str); 3] = [("own", "Cada um mexe no seu"), ("all", "Todos mexem em todos"), ("host", "Só o host organiza")];

#[derive(Clone, Copy)]
pub struct Layout {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub angle: f32,
    pub hidden: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { x: 0.0, y: 0.0, scale: 0.8, angle: 0.0, hidden: false }
    }
}

impl Layout {
    fn json(&self) -> Value {
        json!({ "x": self.x, "y": self.y, "scale": self.scale, "angle": self.angle, "hidden": self.hidden })
    }
    fn clean(v: &Value, old: Layout) -> Layout {
        let num = |k: &str, lo: f32, hi: f32, d: f32| v[k].as_f64().map_or(d, |x| (x as f32).clamp(lo, hi));
        Layout { x: num("x", -3.0, 3.0, old.x), y: num("y", -2.0, 2.0, old.y), scale: num("scale", 0.15, 4.0, old.scale), angle: num("angle", -180.0, 180.0, old.angle), hidden: v["hidden"].as_bool().unwrap_or(old.hidden) }
    }
}

pub struct Member {
    pub name: String,
    pub model: Option<Arc<Model>>,
    pub text: Arc<str>,
    pub pose: Vec<Pose>,
    pub layout: Layout,
}

pub enum Command {
    Model(Arc<str>),
    Pose(Vec<Pose>),
    Edit(String, Layout),
    Layer(String, i32),
    Kick(String),
    Rule(String),
    Arrange,
    Leave,
    /// pacote que chegou de um servidor
    Packet(usize, Vec<u8>),
    Up(usize),
}

#[derive(Default)]
pub struct Room {
    pub me: String,
    pub host: bool,
    pub code: String,
    pub password: String,
    pub rule: String,
    /// limite de pessoas (só o host usa)
    pub max: usize,
    pub members: HashMap<String, Member>,
    /// de trás para a frente
    pub order: Vec<String>,
    pub connecting: bool,
    tx: Option<Sender<Command>>,
}

impl Room {
    pub fn active(&self) -> bool {
        !self.me.is_empty()
    }
    pub fn send(&self, c: Command) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
    }
    pub fn set_model(&mut self, text: Arc<str>) {
        self.send(Command::Model(text));
    }
    pub fn can_edit(&self, id: &str) -> bool {
        self.host || self.rule == "all" || (self.rule == "own" && self.me == id)
    }
    /// Mexe no boneco de alguém (vale na hora aqui e o host confirma).
    pub fn edit(&mut self, id: &str, layout: Layout) {
        if !self.can_edit(id) {
            return;
        }
        if let Some(m) = self.members.get_mut(id) {
            m.layout = layout;
        }
        self.send(Command::Edit(id.into(), layout));
    }
    pub fn leave(&mut self) {
        self.send(Command::Leave);
        *self = Room::default();
    }

    /// code = None cria a sala.
    pub fn start(shared: &Shared, code: Option<String>, name: String, password: String) {
        let (tx, rx) = channel();
        let (model, previous) = {
            let mut st = shared.lock();
            let previous = st.room.tx.take();
            st.room = Room { connecting: true, tx: Some(tx.clone()), ..Room::default() };
            (st.current.as_ref().map(|c| c.text.clone()), previous)
        };
        if let Some(p) = previous {
            let _ = p.send(Command::Leave);
        }
        let shared = shared.clone();
        std::thread::spawn(move || {
            let host = code.is_none();
            let mut net = Net { shared: shared.clone(), rx, tx, links: HashMap::new(), clients: Vec::new(), stop: Arc::new(AtomicBool::new(false)), next: 1, wrong: vec![], key: None, topic: String::new(), me: random(16) };
            let result = match code {
                None => net.host(&name, model, &password),
                Some(c) => net.join(&c, &name, model, &password),
            };
            let why = match result {
                Ok(why) => why,
                Err(e) => Some(format!("Não deu certo: {e}")),
            };
            net.shutdown();
            let mut st = shared.lock();
            // se já saímos (ou começamos outra sala), não mexe na de agora
            if let Some(why) = why {
                let _ = host;
                st.room = Room::default();
                st.say(&why, 9.0);
            }
        });
    }
}

fn random(n: usize) -> String {
    const ABC: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut b = vec![0u8; n];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|&v| ABC[v as usize % ABC.len()] as char).collect()
}

fn keys(id: &str, password: &str) -> (Aes256Gcm, String) {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), id.as_bytes(), 600_000, &mut key);
    let hash: String = Sha256::digest(id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    (Aes256Gcm::new(&key.into()), format!("blocktuber1/{}", &hash[..32]))
}

fn seal(key: &Aes256Gcm, topic: &str, from: &str, head: &Value, body: &[u8]) -> Vec<u8> {
    let h = head.to_string();
    let mut plain = Vec::with_capacity(2 + h.len() + body.len());
    plain.extend_from_slice(&(h.len() as u16).to_be_bytes());
    plain.extend_from_slice(h.as_bytes());
    plain.extend_from_slice(body);
    let mut iv = [0u8; 12];
    let _ = getrandom::fill(&mut iv);
    let data = key.encrypt(Nonce::from_slice(&iv), Payload { msg: &plain, aad: topic.as_bytes() }).unwrap_or_default();
    let mut out = vec![1, from.len() as u8];
    out.extend_from_slice(from.as_bytes());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&data);
    out
}

/// (remetente, cabeçalho, pedaço)
fn unseal(key: &Aes256Gcm, topic: &str, packet: &[u8]) -> Option<(String, Value, Vec<u8>)> {
    let n = *packet.get(1)? as usize;
    if packet[0] != 1 || n > 32 || packet.len() < 2 + n + 12 {
        return None;
    }
    let from = std::str::from_utf8(&packet[2..2 + n]).ok()?.to_string();
    let at = 2 + n;
    let plain = key.decrypt(Nonce::from_slice(&packet[at..at + 12]), Payload { msg: &packet[at + 12..], aad: topic.as_bytes() }).ok()?;
    let h = u16::from_be_bytes([*plain.first()?, *plain.get(1)?]) as usize;
    let head = serde_json::from_slice(plain.get(2..2 + h)?).ok()?;
    Some((from, head, plain.get(2 + h..)?.to_vec()))
}

fn pack(v: &Value) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = e.write_all(v.to_string().as_bytes());
    e.finish().unwrap_or_default()
}

fn unpack(bytes: &[u8]) -> Option<Value> {
    let mut out = Vec::new();
    // o limite segura uma "bomba" de compressão
    flate2::read::DeflateDecoder::new(bytes).take(MAX_MESSAGE as u64 + 1).read_to_end(&mut out).ok()?;
    if out.len() > MAX_MESSAGE {
        return None;
    }
    serde_json::from_slice(&out).ok()
}

/// Na rede os ossos vão como no app 1.3: os grupos do modelo e, no fim, os dois pivôs.
fn pose_json(p: &[Pose]) -> Value {
    let r = |v: f32| (v as f64 * 1000.0).round() / 1000.0;
    Value::Array(p.iter().skip(2).chain(p.iter().take(2)).map(|p| json!([p.visible as u8, r(p.pos.x), r(p.pos.y), r(p.pos.z), r(p.rot.x), r(p.rot.y), r(p.rot.z), r(p.scale.x), r(p.scale.y), r(p.scale.z)])).collect())
}

fn apply_pose(pose: &mut [Pose], v: &Value) {
    let Some(list) = v.as_array() else { return };
    let n = pose.len();
    if n < 2 {
        return;
    }
    for (i, b) in list.iter().take(n).enumerate() {
        let Some(a) = b.as_array().filter(|a| a.len() >= 10) else { continue };
        let mut f = [0.0f32; 10];
        if !a.iter().take(10).zip(&mut f).all(|(v, o)| v.as_f64().is_some_and(|x| {
            *o = x as f32;
            o.is_finite()
        })) {
            continue;
        }
        let at = if i < n - 2 { i + 2 } else { i - (n - 2) };
        pose[at] = Pose { visible: f[0] != 0.0, pos: Vec3::new(f[1], f[2], f[3]), rot: Vec3::new(f[4], f[5], f[6]), scale: Vec3::new(f[7], f[8], f[9]) };
    }
}

fn short(v: &Value, n: usize) -> String {
    v.as_str().unwrap_or("").chars().take(n).collect()
}

/// A outra ponta: por onde responder, e os pedaços que estão chegando.
struct Link {
    broker: usize,
    open: [bool; 2],
    parts: [(Vec<u8>, u64); 2],
    /// id na sala (vazio até o "hello" ser aceito)
    id: String,
    refused: bool,
    seen: Instant,
}

impl Link {
    fn new(broker: usize) -> Link {
        Link { broker, open: [false; 2], parts: Default::default(), id: String::new(), refused: false, seen: Instant::now() }
    }
    /// junta os pedaços; devolve a mensagem quando completa
    fn take(&mut self, ch: usize, head: &Value, body: &[u8]) -> Option<Value> {
        let (i, n) = (head["i"].as_u64()?, head["n"].as_u64()?);
        let (buf, next) = &mut self.parts[ch];
        if i == 0 {
            buf.clear();
            *next = 0;
        }
        if i != *next || buf.len() + body.len() > MAX_MESSAGE {
            buf.clear();
            *next = 0;
            return None;
        }
        buf.extend_from_slice(body);
        *next += 1;
        if *next < n {
            return None;
        }
        *next = 0;
        unpack(&std::mem::take(buf))
    }
}

fn channel_of(v: &Value) -> Option<usize> {
    match v.as_str() {
        Some("ctl") => Some(0),
        Some("pose") => Some(1),
        _ => None,
    }
}
const CH: [&str; 2] = ["ctl", "pose"];

struct Net {
    shared: Shared,
    rx: Receiver<Command>,
    tx: Sender<Command>,
    /// host: por remetente; convidado: só "host"
    links: HashMap<String, Link>,
    clients: Vec<Option<Client>>,
    stop: Arc<AtomicBool>,
    next: u32,
    wrong: Vec<Instant>,
    key: Option<Aes256Gcm>,
    topic: String,
    me: String,
}

impl Net {
    fn connect(&mut self, i: usize, subscribe: String) {
        let (url, port) = BROKERS[i];
        let mut o = MqttOptions::new(format!("bt{}", random(16)), url, port);
        o.set_transport(Transport::wss_with_default_config());
        // só nos testes: servidor local, sem TLS
        #[cfg(test)]
        {
            o = MqttOptions::new(format!("bt{}", random(16)), "ws://127.0.0.1:9001/mqtt", 9001);
            o.set_transport(Transport::Ws);
        }
        o.set_keep_alive(Duration::from_secs(30));
        o.set_max_packet_size(300_000, 300_000);
        let (client, mut connection) = Client::new(o, 64);
        while self.clients.len() <= i {
            self.clients.push(None);
        }
        self.clients[i] = Some(client.clone());
        let (tx, stop) = (self.tx.clone(), self.stop.clone());
        std::thread::spawn(move || {
            for event in connection.iter() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match event {
                    Ok(Event::Incoming(Packet::ConnAck(_))) => {
                        let _ = client.try_subscribe(&subscribe, QoS::AtLeastOnce);
                    }
                    Ok(Event::Incoming(Packet::SubAck(_))) => {
                        let _ = tx.send(Command::Up(i));
                    }
                    Ok(Event::Incoming(Packet::Publish(p))) => {
                        let _ = tx.send(Command::Packet(i, p.payload.to_vec()));
                    }
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(2500)),
                }
            }
        });
    }

    fn shutdown(&mut self) {
        // espera o "tchau" sair antes de desligar
        std::thread::sleep(Duration::from_millis(300));
        self.stop.store(true, Ordering::Relaxed);
        for c in self.clients.iter().flatten() {
            let _ = c.try_disconnect();
        }
    }

    /// Cifra e publica para uma ponta. `to` é o remetente (host) ou "host" (convidado).
    fn post(&self, to: &str, head: Value, body: &[u8], wait: bool) -> bool {
        let (Some(link), Some(key)) = (self.links.get(to), &self.key) else { return false };
        let Some(Some(client)) = self.clients.get(link.broker) else { return false };
        let (topic, from) = if to == "host" { (format!("{}/h", self.topic), self.me.as_str()) } else { (format!("{}/g/{to}", self.topic), "h") };
        let data = seal(key, &topic, from, &head, body);
        if wait { client.publish(topic, QoS::AtLeastOnce, false, data).is_ok() } else { client.try_publish(topic, QoS::AtLeastOnce, false, data).is_ok() }
    }

    fn message(&self, to: &str, ch: usize, value: &Value) {
        if !self.links.get(to).is_some_and(|l| l.open[ch]) {
            return;
        }
        let bytes = pack(value);
        let n = bytes.len().div_ceil(CHUNK).max(1);
        for (i, part) in bytes.chunks(CHUNK).enumerate() {
            // a pose nunca espera: se a internet engasgar, pula um quadro
            if !self.post(to, json!({ "t": "data", "ch": CH[ch], "i": i, "n": n }), part, ch == 0) {
                break;
            }
        }
    }

    fn broadcast(&self, ch: usize, value: &Value, except: &str) {
        for (from, l) in &self.links {
            if !l.id.is_empty() && l.id != except {
                self.message(from, ch, value);
            }
        }
    }

    fn scene(&self) -> Value {
        let st = self.shared.lock();
        let r = &st.room;
        let members: Vec<Value> = r.order.iter().filter_map(|id| r.members.get(id).map(|m| json!({ "id": id, "name": m.name, "layout": m.layout.json() }))).collect();
        json!({ "rule": r.rule, "order": r.order, "members": members })
    }

    fn push_scene(&self) {
        let v = json!({ "t": "scene", "scene": self.scene() });
        self.broadcast(0, &v, "");
    }

    fn set_member_model(&self, id: &str, text: &str) -> bool {
        if text.len() > MAX_MODEL {
            return false;
        }
        let Ok(model) = Model::parse(text) else { return false };
        let pose = model.rest();
        let mut st = self.shared.lock();
        let Some(m) = st.room.members.get_mut(id) else { return false };
        m.model = Some(Arc::new(model));
        m.text = text.into();
        m.pose = pose;
        true
    }

    fn add_member(&self, id: &str, name: &str) {
        let name: String = name.chars().take(24).collect();
        let name = if name.trim().is_empty() { "Sem nome".to_string() } else { name };
        let mut st = self.shared.lock();
        st.room.members.insert(id.into(), Member { name, model: None, text: "".into(), pose: vec![], layout: Layout::default() });
        st.room.order.push(id.into());
    }

    /// Só o host: coloca todo mundo lado a lado.
    fn arrange(&self) {
        {
            let mut st = self.shared.lock();
            let r = &mut st.room;
            let n = r.members.len();
            let scale = if n < 3 { 0.8 } else { (1.8 / n as f32).max(0.35) };
            for (i, id) in r.order.clone().iter().enumerate() {
                if let Some(m) = r.members.get_mut(id) {
                    m.layout.x = (i as f32 - (n as f32 - 1.0) / 2.0) * scale * 0.65;
                    m.layout.y = 0.0;
                    m.layout.scale = scale;
                }
            }
        }
        self.push_scene();
    }

    fn remove(&mut self, from: &str) {
        let Some(link) = self.links.remove(from) else { return };
        if link.id.is_empty() {
            return;
        }
        {
            let mut st = self.shared.lock();
            st.room.members.remove(&link.id);
            st.room.order.retain(|x| *x != link.id);
        }
        self.push_scene();
    }

    fn do_edit(&mut self, who: &str, id: &str, patch: &Value) {
        {
            let mut st = self.shared.lock();
            let r = &mut st.room;
            let allowed = who == "host" || r.rule == "all" || (r.rule == "own" && who == id);
            if let Some(m) = r.members.get_mut(id).filter(|_| allowed) {
                m.layout = Layout::clean(patch, m.layout);
            }
        }
        self.push_scene(); // mesmo recusado: devolve a cena certa para quem pediu
    }

    fn do_layer(&mut self, who: &str, id: &str, dir: i32) {
        {
            let mut st = self.shared.lock();
            let r = &mut st.room;
            let allowed = who == "host" || r.rule == "all" || (r.rule == "own" && who == id);
            if let Some(i) = r.order.iter().position(|x| x == id) {
                let j = i as i32 + dir.signum();
                if allowed && j >= 0 && (j as usize) < r.order.len() {
                    r.order.swap(i, j as usize);
                }
            }
        }
        self.push_scene();
    }

    fn gone(&self) -> bool {
        self.shared.lock().room.tx.is_none()
    }

    // ---------- host ----------
    fn host(&mut self, name: &str, model: Option<Arc<str>>, password: &str) -> Result<Option<String>, String> {
        let password = password.trim().chars().take(40).collect::<String>();
        if !password.is_empty() && password.chars().count() < 12 {
            return Err("senha curta: use 12 caracteres ou mais, ou deixe vazio para o app gerar".into());
        }
        let password = if password.is_empty() { random(16) } else { password };
        let code = random(8).to_uppercase();
        let id = format!("blocktuber-sala-{code}");
        let (key, topic) = keys(&id, &password);
        self.key = Some(key);
        self.topic = topic;
        for i in 0..BROKERS.len() {
            self.connect(i, format!("{}/h", self.topic));
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Command::Up(_)) => break,
                Ok(Command::Leave) => return Ok(None),
                Ok(_) => {}
                Err(_) => return Err("sem acesso ao servidor de salas".into()),
            }
        }
        {
            let mut st = self.shared.lock();
            let tx = st.room.tx.clone();
            st.room = Room { me: "host".into(), host: true, code, password: password.clone(), rule: "own".into(), max: (st.cfg.opts.room_max as usize).clamp(2, MAX_PEOPLE), tx, ..Room::default() };
            st.say("Sala criada: mande o link de convite para os amigos.", 5.0);
        }
        self.add_member("host", name);
        if let Some(text) = model {
            self.set_member_model("host", &text);
        }
        let mut beat = Instant::now();
        loop {
            if beat.elapsed() > Duration::from_secs(3) {
                beat = Instant::now();
                self.broadcast(1, &json!({ "t": "ping" }), "");
                let dead: Vec<String> = self.links.iter().filter(|l| l.1.seen.elapsed() > SILENCE).map(|l| l.0.clone()).collect();
                dead.iter().for_each(|d| self.remove(d));
            }
            let command = match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(c) => c,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            };
            match command {
                Command::Packet(broker, data) => self.from_guest(broker, &data, &password),
                Command::Model(text) => {
                    if text.len() > MAX_MODEL {
                        return Ok(Some("Seu modelo passa de 40 MB: saí da sala.".into()));
                    }
                    self.set_member_model("host", &text);
                    self.broadcast(0, &json!({ "t": "model", "id": "host", "text": &*text }), "");
                }
                Command::Pose(p) => self.broadcast(1, &json!({ "t": "pose", "id": "host", "bones": pose_json(&p) }), ""),
                Command::Edit(id, l) => self.do_edit("host", &id, &l.json()),
                Command::Layer(id, dir) => self.do_layer("host", &id, dir),
                Command::Rule(rule) => {
                    self.shared.lock().room.rule = rule;
                    self.push_scene();
                }
                Command::Arrange => self.arrange(),
                Command::Kick(id) => {
                    if let Some(from) = self.links.iter().find(|l| l.1.id == id).map(|l| l.0.clone()) {
                        self.message(&from, 0, &json!({ "t": "kick", "why": "o host removeu você da sala" }));
                        self.remove(&from);
                    }
                }
                Command::Leave => {
                    for from in self.links.keys().cloned().collect::<Vec<_>>() {
                        for ch in 0..2 {
                            self.post(&from, json!({ "t": "close", "ch": CH[ch] }), &[], false);
                        }
                    }
                    return Ok(None);
                }
                Command::Up(_) => {}
            }
        }
    }

    fn from_guest(&mut self, broker: usize, packet: &[u8], password: &str) {
        let topic = format!("{}/h", self.topic);
        let Some(key) = &self.key else { return };
        let n = packet.get(1).copied().unwrap_or(0) as usize;
        let from = packet.get(2..2 + n).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
        if packet.first() != Some(&1) || from.len() != 16 || !from.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
            return;
        }
        let from = from.to_string();
        let Some((_, head, body)) = unseal(key, &topic, packet) else {
            // senha errada: avisa (sem cifra, porque as chaves não batem)
            if let Some(Some(c)) = self.clients.get(broker) {
                let _ = c.try_publish(format!("{}/g/{from}", self.topic), QoS::AtLeastOnce, false, vec![2u8, 0]);
            }
            return;
        };
        let Some(ch) = channel_of(&head["ch"]) else { return };
        match head["t"].as_str() {
            Some("open") => {
                if !self.links.contains_key(&from) && self.links.len() >= MAX_PEOPLE * 2 {
                    return;
                }
                let link = self.links.entry(from.clone()).or_insert_with(|| Link::new(broker));
                // o convidado pode ter trocado de servidor: responde pelo que ele está usando agora
                link.broker = broker;
                link.open[ch] = true;
                link.seen = Instant::now();
                self.post(&from, json!({ "t": "ack", "ch": CH[ch] }), &[], false);
            }
            Some("close") => self.remove(&from),
            Some("data") => {
                let Some(link) = self.links.get_mut(&from) else { return };
                link.seen = Instant::now();
                if let Some(msg) = link.take(ch, &head, &body) {
                    self.guest_message(&from, &msg, password);
                }
            }
            _ => {}
        }
    }

    fn guest_message(&mut self, from: &str, d: &Value, password: &str) {
        let Some(link) = self.links.get(from) else { return };
        let (id, refused) = (link.id.clone(), link.refused);
        if d["t"] == "hello" {
            if !id.is_empty() || refused {
                return;
            }
            // muitas senhas erradas seguidas param de ser atendidas por um minuto
            self.wrong.retain(|t| t.elapsed() < Duration::from_secs(60));
            let blocked = self.wrong.len() >= 10;
            let why = if blocked {
                Some("muitas tentativas; espere um minuto")
            } else if short(&d["password"], 40).trim() != password {
                self.wrong.push(Instant::now());
                Some("senha errada")
            } else if { let st = self.shared.lock(); st.room.members.len() >= st.room.max } {
                Some("a sala está cheia")
            } else {
                None
            };
            if let Some(why) = why {
                self.message(from, 0, &json!({ "t": "kick", "why": why }));
                if let Some(l) = self.links.get_mut(from) {
                    l.refused = true;
                }
                return;
            }
            let id = format!("p{}", self.next);
            self.next += 1;
            self.add_member(&id, &short(&d["name"], 24));
            if let Some(l) = self.links.get_mut(from) {
                l.id = id.clone();
            }
            self.message(from, 0, &json!({ "t": "welcome", "id": id, "scene": self.scene() }));
            let models: Vec<(String, Arc<str>)> = self.shared.lock().room.members.iter().filter(|m| !m.1.text.is_empty()).map(|m| (m.0.clone(), m.1.text.clone())).collect();
            for (other, text) in models {
                self.message(from, 0, &json!({ "t": "model", "id": other, "text": &*text }));
            }
            self.arrange();
            return;
        }
        if id.is_empty() {
            return;
        }
        match d["t"].as_str() {
            Some("model") => {
                let Some(text) = d["text"].as_str() else { return };
                if self.set_member_model(&id, text) {
                    self.broadcast(0, &json!({ "t": "model", "id": id, "text": text }), &id);
                }
            }
            Some("pose") => {
                if let Some(m) = self.shared.lock().room.members.get_mut(&id) {
                    apply_pose(&mut m.pose, &d["bones"]);
                }
                self.broadcast(1, &json!({ "t": "pose", "id": id, "bones": d["bones"] }), &id);
            }
            Some("edit") => self.do_edit(&id, &short(&d["id"], 8), &d["patch"]),
            Some("layer") => self.do_layer(&id, &short(&d["id"], 8), if d["dir"].as_f64().unwrap_or(0.0) > 0.0 { 1 } else { -1 }),
            _ => {}
        }
    }

    // ---------- convidado ----------
    fn join(&mut self, code: &str, name: &str, model: Option<Arc<str>>, password: &str) -> Result<Option<String>, String> {
        let code: String = code.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect();
        if code.len() != 8 {
            return Err("o nome da sala tem 8 letras e números".into());
        }
        let password: String = password.trim().chars().take(40).collect();
        if password.is_empty() {
            return Err("digite a senha da sala".into());
        }
        let (key, topic) = keys(&format!("blocktuber-sala-{code}"), &password);
        self.topic = topic;
        let mine = format!("{}/g/{}", self.topic, self.me);
        let mut reached = false;
        let mut connected = false;
        self.key = Some(key);
        'brokers: for i in 0..BROKERS.len() {
            self.connect(i, mine.clone());
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Command::Up(b)) if b == i => break,
                    Ok(Command::Leave) => return Ok(None),
                    Ok(_) => {}
                    Err(_) => continue 'brokers,
                }
            }
            reached = true;
            self.links.insert("host".into(), Link::new(i));
            for ch in CH {
                self.post("host", json!({ "t": "open", "ch": ch }), &[], false);
            }
            let deadline = Instant::now() + Duration::from_secs(6);
            loop {
                match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Command::Packet(_, data)) => {
                        if data.first() == Some(&2) {
                            return Err("senha errada".into());
                        }
                        let Some((_, head, _)) = self.key.as_ref().and_then(|k| unseal(k, &mine, &data)) else { continue };
                        if head["t"] == "ack" {
                            if let (Some(ch), Some(l)) = (channel_of(&head["ch"]), self.links.get_mut("host")) {
                                l.open[ch] = true;
                                if l.open == [true, true] {
                                    connected = true;
                                    break 'brokers;
                                }
                            }
                        }
                    }
                    Ok(Command::Leave) => return Ok(None),
                    Ok(_) => {}
                    Err(_) => continue 'brokers,
                }
            }
        }
        if !connected {
            return Err(if reached { "sala não encontrada: o convite não vale mais ou o nome está errado" } else { "sem acesso ao servidor de salas" }.into());
        }
        self.message("host", 0, &json!({ "t": "hello", "name": name, "password": password }));
        let joined = Instant::now();
        let mut beat = Instant::now();
        let mut welcomed = false;
        let mut pending_model = model;
        loop {
            if !welcomed && joined.elapsed() > Duration::from_secs(45) {
                return Err("não consegui conectar ao host (confira a internet dos dois)".into());
            }
            if beat.elapsed() > Duration::from_secs(3) {
                beat = Instant::now();
                self.message("host", 1, &json!({ "t": "ping" }));
                if self.links.get("host").is_some_and(|l| l.seen.elapsed() > SILENCE) {
                    return Ok(Some("A conexão com o host caiu.".into()));
                }
            }
            let command = match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(c) => c,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            };
            match command {
                Command::Packet(_, data) => {
                    let Some((_, head, body)) = self.key.as_ref().and_then(|k| unseal(k, &mine, &data)) else { continue };
                    let Some(ch) = channel_of(&head["ch"]) else { continue };
                    if head["t"] == "close" {
                        return Ok(Some("A sala foi encerrada.".into()));
                    }
                    let Some(link) = self.links.get_mut("host") else { continue };
                    link.seen = Instant::now();
                    if head["t"] != "data" {
                        continue;
                    }
                    let Some(d) = link.take(ch, &head, &body) else { continue };
                    match d["t"].as_str() {
                        Some("welcome") if !welcomed => {
                            welcomed = true;
                            {
                                let mut st = self.shared.lock();
                                st.room.me = short(&d["id"], 8);
                                st.room.code = code.clone();
                                st.room.password = password.clone();
                                st.room.connecting = false;
                                st.say("Você entrou na sala.", 4.0);
                            }
                            self.apply_scene(&d["scene"]);
                            if let Some(text) = pending_model.take() {
                                if !self.send_my_model(&text) {
                                    return Ok(Some("Seu modelo passa de 40 MB: saí da sala.".into()));
                                }
                            }
                        }
                        Some("kick") => return Ok(Some(format!("Sala: {}", short(&d["why"], 80)))),
                        Some("scene") => self.apply_scene(&d["scene"]),
                        Some("model") => {
                            let id = short(&d["id"], 8);
                            if let Some(text) = d["text"].as_str().filter(|_| id != self.shared.lock().room.me) {
                                self.set_member_model(&id, text);
                            }
                        }
                        Some("pose") => {
                            let id = short(&d["id"], 8);
                            let mut st = self.shared.lock();
                            if id != st.room.me {
                                if let Some(m) = st.room.members.get_mut(&id) {
                                    apply_pose(&mut m.pose, &d["bones"]);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Command::Model(text) if welcomed => {
                    if !self.send_my_model(&text) {
                        return Ok(Some("Seu modelo passa de 40 MB: saí da sala.".into()));
                    }
                }
                Command::Model(text) => pending_model = Some(text),
                Command::Pose(p) if welcomed => self.message("host", 1, &json!({ "t": "pose", "bones": pose_json(&p) })),
                Command::Edit(id, l) => self.message("host", 0, &json!({ "t": "edit", "id": id, "patch": l.json() })),
                Command::Layer(id, dir) => self.message("host", 0, &json!({ "t": "layer", "id": id, "dir": dir })),
                Command::Leave => {
                    for ch in CH {
                        self.post("host", json!({ "t": "close", "ch": ch }), &[], false);
                    }
                    return Ok(None);
                }
                _ => {}
            }
        }
    }

    fn send_my_model(&self, text: &str) -> bool {
        if text.len() > MAX_MODEL {
            return false;
        }
        let me = self.shared.lock().room.me.clone();
        self.set_member_model(&me, text);
        self.message("host", 0, &json!({ "t": "model", "text": text }));
        true
    }

    fn apply_scene(&self, s: &Value) {
        if self.gone() {
            return;
        }
        let Some(list) = s["members"].as_array() else { return };
        let mut st = self.shared.lock();
        let r = &mut st.room;
        r.rule = RULES.iter().find(|x| s["rule"] == x.0).map_or("own", |x| x.0).into();
        let ids: Vec<String> = list.iter().take(MAX_PEOPLE).map(|x| short(&x["id"], 8)).collect();
        r.members.retain(|id, _| ids.contains(id));
        for (x, id) in list.iter().zip(&ids) {
            let m = r.members.entry(id.clone()).or_insert_with(|| Member { name: short(&x["name"], 24), model: None, text: "".into(), pose: vec![], layout: Layout::default() });
            m.layout = Layout::clean(&x["layout"], m.layout);
        }
        let order: Vec<String> = s["order"].as_array().map_or_else(|| ids.clone(), |a| a.iter().map(|x| short(x, 8)).collect());
        r.order.clear();
        for id in order {
            if r.members.contains_key(&id) && !r.order.contains(&id) {
                r.order.push(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;

    fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !f() {
            assert!(Instant::now() < end, "demorou: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn person(file: &str) -> Shared {
        let s = State::shared();
        s.lock().load_file(std::path::Path::new(file));
        assert!(s.lock().current.is_some(), "{:?}", s.lock().msg);
        s
    }

    /// precisa de um broker MQTT em ws://127.0.0.1:9001
    #[test]
    #[ignore]
    fn sala_entre_dois() {
        let base = std::env::var("MODELO_A").unwrap();
        let other = std::env::var("MODELO_B").unwrap();
        let a = person(&base);
        let b = person(&other);
        Room::start(&a, None, "Ashiko".into(), "segredo-bem-longo-1".into());
        wait("criar", 20, || a.lock().room.active());
        let code = a.lock().room.code.clone();
        Room::start(&b, Some(code.clone()), "Errado".into(), "senha-errada-123".into());
        wait("recusar", 30, || !b.lock().room.connecting && !b.lock().room.active());
        println!("senha errada -> {:?}", b.lock().msg.as_ref().map(|m| &m.0));
        assert_eq!(a.lock().room.members.len(), 1);
        Room::start(&b, Some(code.to_lowercase()), "Amigo".into(), "segredo-bem-longo-1".into());
        wait("entrar", 30, || b.lock().room.active());
        wait("modelos", 30, || [&a, &b].iter().all(|s| {
            let st = s.lock();
            st.room.members.len() == 2 && st.room.members.values().all(|m| m.model.is_some())
        }));
        let guest = b.lock().room.me.clone();
        // pose do convidado chega ao host
        let mut pose = b.lock().current.as_ref().unwrap().model.rest();
        pose[3].rot.y = 0.5;
        b.lock().room.send(Command::Pose(pose.clone()));
        wait("pose", 10, || a.lock().room.members[&guest].pose.get(3).is_some_and(|p| (p.rot.y - 0.5).abs() < 0.01));
        // convidado move o próprio boneco, mas não o do host
        let mut l = b.lock().room.members[&guest].layout;
        l.y = 0.3;
        b.lock().room.edit(&guest, l);
        wait("mover", 10, || (a.lock().room.members[&guest].layout.y - 0.3).abs() < 0.01);
        assert!(!b.lock().room.can_edit("host"));
        a.lock().room.rule = "all".into();
        a.lock().room.send(Command::Rule("all".into()));
        wait("regra", 10, || b.lock().room.can_edit("host"));
        b.lock().room.leave();
        wait("sair", 10, || a.lock().room.members.len() == 1);
        Room::start(&b, Some(code), "Amigo".into(), "segredo-bem-longo-1".into());
        wait("voltar", 30, || b.lock().room.members.len() == 2);
        a.lock().room.leave();
        wait("encerrar", 15, || !b.lock().room.active());
        println!("host saiu -> {:?}", b.lock().msg.as_ref().map(|m| &m.0));
    }

    /// precisa de um broker MQTT em ws://127.0.0.1:9001
    #[test]
    #[ignore]
    fn convite_limite_e_validade() {
        use crate::invite::Invite;
        let file = std::env::var("MODELO_A").unwrap();
        let (a, b, c) = (person(&file), person(&file), person(&file));
        a.lock().cfg.opts.room_max = 2.0;
        Room::start(&a, None, "Ashiko".into(), String::new());
        wait("criar", 20, || a.lock().room.active());
        let link = {
            let st = a.lock();
            Invite { code: st.room.code.clone(), password: st.room.password.clone(), host: "Ashiko".into() }.link()
        };
        let i = Invite::parse(&link).unwrap();
        Room::start(&b, Some(i.code.clone()), "Um".into(), i.password.clone());
        wait("entrar pelo link", 30, || b.lock().room.active());
        Room::start(&c, Some(i.code.clone()), "Dois".into(), i.password.clone());
        wait("sala cheia", 30, || !c.lock().room.connecting && !c.lock().room.active());
        assert!(c.lock().msg.as_ref().unwrap().0.contains("cheia"));
        a.lock().room.leave();
        wait("encerrar", 15, || !b.lock().room.active());
        Room::start(&c, Some(i.code), "Dois".into(), i.password);
        wait("link vencido", 60, || !c.lock().room.connecting && !c.lock().room.active());
        println!("depois de fechar -> {:?}", c.lock().msg.as_ref().map(|m| &m.0));
        assert!(c.lock().msg.as_ref().unwrap().0.contains("não vale mais"));
    }

    /// host Rust para um convidado do app 1.3: escreve código em $SAIDA e mostra o que chegou
    #[test]
    #[ignore]
    fn host_para_o_app_antigo() {
        let a = person(&std::env::var("MODELO_A").unwrap());
        Room::start(&a, None, "Rust".into(), "segredo-bem-longo-1".into());
        wait("criar", 20, || a.lock().room.active());
        std::fs::write(std::env::var("SAIDA").unwrap(), a.lock().room.code.clone()).unwrap();
        wait("convidado com modelo", 90, || a.lock().room.members.iter().any(|m| m.0 != "host" && m.1.model.is_some()));
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            let own = a.lock().step(0.05);
            if let Some(mut p) = own {
                p[3].rot.y = 0.4;
                a.lock().room.send(Command::Pose(p));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        for (id, m) in &a.lock().room.members {
            let turned = m.pose.iter().filter(|p| p.rot.y.abs() > 0.05).count();
            println!("{id} {} ossos={} girados={turned} layout=({:.2},{:.2})", m.name, m.pose.len(), m.layout.x, m.layout.y);
        }
        a.lock().room.leave();
        std::thread::sleep(Duration::from_secs(1));
    }
}
