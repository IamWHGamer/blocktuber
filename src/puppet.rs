//! Nomes das animações -> o que o app faz com elas, e quais ossos o rastreio mexe.
use crate::model::{Extra, Model, Sample};
use glam::Vec3;
use std::collections::{HashMap, HashSet};

/// Parâmetros que o rastreio entrega, com o intervalo de cada um.
pub const PARAMS: [(&str, f32, f32); 21] = [
    ("mouth_open", 0.0, 1.0), ("smile", 0.0, 1.0), ("frown", 0.0, 1.0), ("mouth_o", 0.0, 1.0), ("mouth_x", -1.0, 1.0), ("tongue", 0.0, 1.0), ("cheek_puff", 0.0, 1.0),
    ("blink", 0.0, 1.0), ("blink_left", 0.0, 1.0), ("blink_right", 0.0, 1.0), ("brow_up", 0.0, 1.0), ("brow_down", 0.0, 1.0),
    ("eye_x", -1.0, 1.0), ("eye_y", -1.0, 1.0), ("eye_x_left", -1.0, 1.0), ("eye_x_right", -1.0, 1.0), ("eye_y_left", -1.0, 1.0), ("eye_y_right", -1.0, 1.0),
    ("head_yaw", -1.0, 1.0), ("head_pitch", -1.0, 1.0), ("head_roll", -1.0, 1.0),
];

pub type Params = HashMap<&'static str, f32>;

#[derive(Clone)]
pub struct Toggle {
    pub id: String,
    pub group: String,
    pub label: String,
}

#[derive(Default)]
pub struct Catalog {
    idle: Vec<String>,
    pub params: HashMap<&'static str, String>,
    pub toggles: Vec<Toggle>,
    pub buttons: Vec<Toggle>,
    ins: HashMap<String, (String, Option<f32>)>,
    outs: HashMap<String, String>,
}

fn after<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    (name.len() > prefix.len() && name.is_char_boundary(prefix.len()) && name[..prefix.len()].eq_ignore_ascii_case(prefix)).then(|| &name[prefix.len()..])
}

pub fn catalog(model: &Model) -> Catalog {
    let mut c = Catalog::default();
    for (name, _) in &model.animations {
        let lower = name.to_lowercase();
        if lower == "idle" || lower.starts_with("idle_") {
            c.idle.push(name.clone());
        } else if let Some(p) = after(name, "param_").and_then(|p| PARAMS.iter().find(|x| x.0 == p.to_lowercase())) {
            c.params.insert(p.0, name.clone());
        } else if let Some(rest) = after(name, "toggle_") {
            let (group, label) = match rest.split_once('/') {
                Some((g, l)) if !g.is_empty() && !l.is_empty() => (g, l),
                _ => ("", rest),
            };
            c.toggles.push(Toggle { id: name.clone(), group: group.into(), label: label.into() });
        } else if let Some(label) = after(name, "button_") {
            c.buttons.push(Toggle { id: name.clone(), group: String::new(), label: label.into() });
        } else if let Some((rest, is_in)) = after(name, "in_").map(|r| (r, true)).or_else(|| after(name, "out_").map(|r| (r, false))) {
            let (key, at) = match rest.rsplit_once('@').and_then(|(k, a)| Some((k, a.parse::<f32>().ok()?))) {
                Some((k, a)) if !k.is_empty() => (k, Some(a.min(1.0))),
                _ => (rest, None),
            };
            if is_in {
                c.ins.insert(key.into(), (name.clone(), at));
            } else {
                c.outs.insert(key.into(), name.clone());
            }
        }
    }
    c
}

struct Transition {
    anim: String,
    start: f64,
    toggle: String,
    at: f32,
    apply: bool,
}

pub struct Puppet {
    pub cat: Catalog,
    /// toggles escolhidos
    pub on: HashSet<String>,
    /// toggles que já valem no desenho
    applied: Vec<String>,
    transitions: Vec<Transition>,
    shots: Vec<(String, f64)>,
    since: HashMap<String, f64>,
    pending_removal: Vec<String>,
}

fn key_of(t: &Toggle) -> String {
    if t.group.is_empty() { t.label.clone() } else { format!("{}/{}", t.group, t.label) }
}

impl Puppet {
    pub fn new(model: &Model) -> Puppet {
        Puppet { cat: catalog(model), on: HashSet::new(), applied: vec![], transitions: vec![], shots: vec![], since: HashMap::new(), pending_removal: vec![] }
    }

    fn toggle(&self, id: &str) -> Option<Toggle> {
        self.cat.toggles.iter().find(|x| x.id == id).cloned()
    }

    pub fn set(&mut self, id: &str, value: bool, now: f64, instant: bool) {
        let Some(t) = self.toggle(id) else { return };
        if self.on.contains(id) == value {
            return;
        }
        if value {
            if !t.group.is_empty() {
                let others: Vec<Toggle> = self.cat.toggles.iter().filter(|o| o.group == t.group && o.id != id && self.on.contains(&o.id)).cloned().collect();
                for o in others {
                    self.release(&o, now, instant, true);
                }
            }
            self.on.insert(id.into());
            let tr = self.cat.ins.get(&key_of(&t)).or_else(|| self.cat.ins.get(&t.label)).cloned();
            self.drop_transition(id);
            match tr {
                Some((anim, at)) if !instant => self.transitions.push(Transition { anim, start: now, toggle: id.into(), at: at.unwrap_or(0.5), apply: true }),
                _ => self.apply(id, now),
            }
        } else {
            self.release(&t, now, instant, false);
        }
    }

    fn release(&mut self, t: &Toggle, now: f64, instant: bool, replaced: bool) {
        self.on.remove(&t.id);
        self.drop_transition(&t.id);
        let out = self.cat.outs.get(&key_of(t)).or_else(|| self.cat.outs.get(&t.label)).cloned();
        // trocando de opção no mesmo grupo: quem tem saída (`out_`) sai já, junto com a entrada da
        // nova (como no CPM); quem não tem fica até a nova "entrar", para não sobrar um buraco
        if replaced && !instant && out.is_none() {
            self.pending_removal.push(t.id.clone());
        } else {
            let showing = self.applied.contains(&t.id);
            self.applied.retain(|x| *x != t.id);
            if let Some(anim) = out.filter(|_| !instant && showing) {
                self.transitions.push(Transition { anim, start: now, toggle: t.id.clone(), at: 0.0, apply: false });
            }
        }
    }

    fn drop_transition(&mut self, id: &str) {
        self.transitions.retain(|x| x.toggle != id);
    }

    fn apply(&mut self, id: &str, now: f64) {
        if let Some(t) = self.toggle(id).filter(|t| !t.group.is_empty()) {
            let (same, keep): (Vec<String>, Vec<String>) = std::mem::take(&mut self.pending_removal).into_iter().partition(|old| self.toggle(old).is_some_and(|o| o.group == t.group));
            self.pending_removal = keep;
            for old in same {
                if !self.on.contains(&old) {
                    self.applied.retain(|x| *x != old);
                }
            }
        }
        if !self.applied.iter().any(|x| x == id) {
            self.applied.push(id.into());
        }
        self.since.insert(id.into(), now);
    }

    pub fn press(&mut self, id: &str, now: f64) {
        self.shots.retain(|s| s.0 != id);
        self.shots.push((id.into(), now));
    }

    /// Camadas de animação deste instante.
    pub fn layers(&mut self, model: &Model, now: f64, params: &Params) -> Vec<Sample> {
        let mut out = vec![];
        let len = |name: &str| model.animation(name).map_or(0.0, |a| a.length);
        for n in &self.cat.idle {
            if let Some(a) = model.animation(n) {
                let t = if a.looping == "loop" && a.length > 0.0 { now.rem_euclid(a.length as f64) as f32 } else { (now as f32).min(a.length) };
                model.sample(n, t, &mut out);
            }
        }
        for (p, lo, hi) in PARAMS {
            let Some(name) = self.cat.params.get(p) else { continue };
            let has = |k: &str| self.cat.params.contains_key(k);
            // se o modelo controla cada olho, o controle "dos dois" não se aplica
            if (p == "blink" && (has("blink_left") || has("blink_right"))) || (p == "eye_x" && (has("eye_x_left") || has("eye_x_right"))) || (p == "eye_y" && (has("eye_y_left") || has("eye_y_right"))) {
                continue;
            }
            let v = params.get(p).copied().unwrap_or(0.0).clamp(lo, hi);
            model.sample(name, (v - lo) / (hi - lo) * len(name), &mut out);
        }
        let due: Vec<String> = self
            .transitions
            .iter()
            .filter(|tr| tr.apply && !self.applied.contains(&tr.toggle) && now - tr.start >= (len(&tr.anim) * tr.at) as f64)
            .map(|tr| tr.toggle.clone())
            .collect();
        for id in due {
            self.apply(&id, now);
        }
        for id in &self.applied {
            let Some(a) = model.animation(id) else { continue };
            let t = now - self.since.get(id).copied().unwrap_or(0.0);
            let t = if a.looping == "hold" || a.looping == "once" { (t as f32).min(a.length) } else if a.length > 0.0 { t.rem_euclid(a.length as f64) as f32 } else { 0.0 };
            model.sample(id, t, &mut out);
        }
        self.transitions.retain(|tr| now - tr.start < len(&tr.anim) as f64);
        for tr in &self.transitions {
            model.sample(&tr.anim, (now - tr.start) as f32, &mut out);
        }
        self.shots.retain(|(name, start)| now - start <= len(name) as f64);
        for (name, start) in &self.shots {
            model.sample(name, (now - start) as f32, &mut out);
        }
        out
    }
}

pub const SLOTS: [(&str, &str); 5] =
    [("head", "Cabeça"), ("body", "Corpo"), ("jaw", "Boca / mandíbula"), ("eyeL", "Olho esquerdo (do personagem)"), ("eyeR", "Olho direito (do personagem)")];

fn clean(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => Some('a'),
            'é' | 'ê' | 'è' | 'ë' => Some('e'),
            'í' | 'ì' | 'ï' => Some('i'),
            'ó' | 'ô' | 'õ' | 'ö' => Some('o'),
            'ú' | 'ù' | 'ü' => Some('u'),
            'ç' => Some('c'),
            '\u{300}'..='\u{36f}' => None,
            c => Some(c),
        })
        .collect()
}

fn rules(slot: &str) -> &'static [&'static str] {
    const EYE: &str = "(eye|olho|eyelid|palpebra)";
    match slot {
        "head" => &["^(head|cabeca|h_head|bone_head|kopf)$", "^头$", "^(head|cabeca)($|[^w]|w($|[^e]))", "(head|cabeca)"],
        "body" => &["^(tronco|body|torso|corpo)$", "^(body|torso|corpo|chest|tronco|upper_?body)", "(torso|chest|spine|waist|body)"],
        "jaw" => &["^(jaw|mandibula|queixo|lower_?jaw)", "(jaw|mandibula)", "^(mouth|boca)"],
        "eyeL" => {
            const _: &str = EYE;
            &["(eye|olho|eyelid|palpebra)[ _.-]*(l|e|left|esq|esquerdo|esquerda)($|[^a-z])", "(^|[^a-z])(l|e|left|esq|esquerdo|esquerda)[ _.-]*(eye|olho|eyelid|palpebra)"]
        }
        _ => &["(eye|olho|eyelid|palpebra)[ _.-]*(r|d|right|dir|direito|direita)($|[^a-z])", "(^|[^a-z])(r|d|right|dir|direito|direita)[ _.-]*(eye|olho|eyelid|palpebra)"],
    }
}

/// Osso de cada função: o que o usuário escolheu, ou o achado pelo nome.
pub fn resolve_rig(model: &Model, chosen: &HashMap<String, String>) -> [Option<usize>; 5] {
    std::array::from_fn(|i| {
        let slot = SLOTS[i].0;
        let pick = chosen.get(slot).map(String::as_str).unwrap_or("");
        if pick == "-" {
            return None;
        }
        let bones = || model.bones.iter().enumerate().filter(|(_, b)| !b.uuid.starts_with("__"));
        if let Some((n, _)) = bones().find(|(_, b)| b.uuid == pick) {
            return Some(n);
        }
        rules(slot).iter().find_map(|r| {
            let re = regex_lite::Regex::new(r).ok()?;
            bones().find(|(_, b)| {
                let name = clean(&b.name);
                re.is_match(&name) && !(slot == "head" && *r == "(head|cabeca)" && ["wear", "phone", "band", "set"].iter().any(|x| name.contains(x)))
            })
            .map(|x| x.0)
        })
    })
}

fn inside(model: &Model, bone: usize, parent: usize) -> bool {
    let mut b = model.bones[bone].parent;
    while let Some(i) = b {
        if i == parent {
            return true;
        }
        b = model.bones[i].parent;
    }
    false
}

pub struct MotionOptions {
    pub head_bones: bool,
    pub body_follow: f32,
    pub mouth_move: f32,
    pub mouth_pos: [f32; 2],
}

/// p = valores suavizados do rastreio; as animações que o modelo já traz têm prioridade.
pub fn motion(p: &Params, o: &MotionOptions, model: &Model, rig: &[Option<usize>; 5], cat: &Catalog) -> HashMap<usize, Extra> {
    let mut m: HashMap<usize, Extra> = HashMap::new();
    let get = |k: &str| p.get(k).copied().unwrap_or(0.0);
    let [head, body, jaw, eye_l, eye_r] = *rig;
    if o.head_bones {
        let r = Vec3::new(get("pitch"), get("yaw"), get("roll")) * (std::f32::consts::PI / 180.0);
        let b = o.body_follow;
        let soft = Vec3::new(r.x * b * 0.5, r.y * b, r.z * b);
        match (head, body) {
            // a cabeça está dentro do corpo: o corpo leva uma parte e a cabeça o resto
            (Some(h), Some(bd)) if inside(model, h, bd) => {
                m.entry(bd).or_default().rot = Some(soft);
                m.entry(h).or_default().rot = Some(Vec3::new(r.x * (1.0 - b * 0.5), r.y * (1.0 - b), r.z * (1.0 - b)));
            }
            (Some(h), bd) => {
                m.entry(h).or_default().rot = Some(r);
                if let Some(bd) = bd {
                    m.entry(bd).or_default().rot = Some(soft);
                }
            }
            // sem osso de cabeça: o modelo inteiro acompanha, mais de leve (o pivô é o osso 0)
            (None, _) => m.entry(0).or_default().rot = Some(Vec3::new(r.x * 0.4, r.y * 0.6, r.z * 0.6)),
        }
    }
    let has = |k: &str| cat.params.contains_key(k);
    if let Some(j) = jaw {
        if !has("mouth_open") {
            let open = get("mouth_open");
            let name = model.bones[j].name.to_lowercase();
            if (name.contains("mouth") || name.contains("boca")) && !(name.contains("jaw") || name.contains("mand")) {
                m.entry(j).or_default().scale = Some(Vec3::new(1.0, 1.0 + open * 1.5, 1.0));
            } else {
                let e = m.entry(j).or_default();
                e.rot = Some(Vec3::new(-open * 25.0 * std::f32::consts::PI / 180.0, 0.0, 0.0));
                e.hinge = true;
            }
        }
        // boca de um lado para o outro (sem param_mouth_x) e o ajuste fino de posição
        let x = o.mouth_pos[0] + if has("mouth_x") { 0.0 } else { get("mouth_x") * o.mouth_move * 0.7 };
        if x != 0.0 || o.mouth_pos[1] != 0.0 {
            m.entry(j).or_default().mv = Some([x, o.mouth_pos[1]]);
        }
    }
    if !has("blink") && !has("blink_left") && !has("blink_right") {
        if let Some(e) = eye_l {
            m.entry(e).or_default().scale = Some(Vec3::new(1.0, 1.0 - 0.9 * get("blink_left"), 1.0));
        }
        if let Some(e) = eye_r.filter(|&e| Some(e) != eye_l) {
            m.entry(e).or_default().scale = Some(Vec3::new(1.0, 1.0 - 0.9 * get("blink_right"), 1.0));
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puppet(with_out: bool) -> Puppet {
        let t = |l: &str| Toggle { id: l.into(), group: "R".into(), label: l.into() };
        let mut cat = Catalog { toggles: vec![t("A"), t("B")], ..Catalog::default() };
        cat.ins.insert("R/B".into(), ("in_b".into(), Some(1.0)));
        if with_out {
            cat.outs.insert("R/A".into(), "out_a".into());
        }
        Puppet { cat, on: HashSet::new(), applied: vec![], transitions: vec![], shots: vec![], since: HashMap::new(), pending_removal: vec![] }
    }

    #[test]
    fn saida_e_entrada_juntas() {
        let mut p = puppet(true);
        p.set("A", true, 0.0, true);
        p.set("B", true, 1.0, false);
        let running: Vec<(&str, f64)> = p.transitions.iter().map(|x| (x.anim.as_str(), x.start)).collect();
        assert_eq!(running, vec![("out_a", 1.0), ("in_b", 1.0)]);
        assert!(p.applied.is_empty());
    }

    #[test]
    fn sem_saida_a_antiga_espera() {
        let mut p = puppet(false);
        p.set("A", true, 0.0, true);
        p.set("B", true, 1.0, false);
        assert_eq!(p.applied, vec!["A".to_string()]);
    }
}
