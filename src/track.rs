//! Do rosto detectado aos parâmetros do boneco (mesmas contas do app 1.x).
use crate::config::Opts;
use crate::face::{Face, SHAPES};
use crate::puppet::Params;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Instant;

/// O "zero" da calibração.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Neutral {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub gx: f32,
    pub gy: f32,
    pub s: HashMap<String, f32>,
    /// "rust" = medido por este rastreador (o do app 1.x tem um zero um pouco diferente)
    pub by: String,
}

/// para onde cada olho aponta, no SEU ponto de vista: x > 0 = sua direita, y > 0 = para cima
fn eyes(f: &Face) -> [[f32; 2]; 2] {
    let k = |n: &str| f.get(n);
    [
        [(k("eyeLookInLeft") - k("eyeLookOutLeft")) * 2.0, (k("eyeLookUpLeft") - k("eyeLookDownLeft")) * 1.6],
        [(k("eyeLookOutRight") - k("eyeLookInRight")) * 2.0, (k("eyeLookUpRight") - k("eyeLookDownRight")) * 1.6],
    ]
}

/// zona morta: perto do centro a íris fica exatamente olhando para a frente
fn centre(v: f32, dead: f32, gain: f32) -> f32 {
    v.signum() * ((v.abs() - dead).max(0.0) / (1.0 - dead).max(0.01) * gain).min(1.0)
}

#[derive(Default)]
pub struct Mapper {
    pub face: Option<(Face, Instant)>,
    last: [Option<[f32; 2]>; 2],
    mouth_open: bool,
    pucker: bool,
    pub samples: Option<(Vec<Face>, Instant)>,
}

impl Mapper {
    /// Recebe uma leitura do rastreador. Devolve a calibração quando ela termina.
    pub fn push(&mut self, f: Face) {
        if let Some((list, _)) = &mut self.samples {
            if f.get("eyeBlinkLeft") < 0.45 && f.get("eyeBlinkRight") < 0.45 {
                list.push(f.clone());
            }
        }
        self.face = Some((f, Instant::now()));
    }

    pub fn calibrate(&mut self) {
        self.samples = Some((vec![], Instant::now()));
    }

    /// Média (mediana) de alguns quadros com os olhos abertos. Some(None) = não achou o rosto.
    pub fn calibration(&mut self) -> Option<Option<Neutral>> {
        let done = self.samples.as_ref().is_some_and(|(l, t)| l.len() >= 20 || t.elapsed().as_secs_f32() > 1.8);
        if !done {
            return None;
        }
        let (list, _) = self.samples.take()?;
        if list.is_empty() {
            return Some(None);
        }
        let mid = |f: &dyn Fn(&Face) -> f32| {
            let mut v: Vec<f32> = list.iter().map(f).collect();
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        };
        let gaze = |f: &Face, j: usize| {
            let e = eyes(f);
            (e[0][j] + e[1][j]) / 2.0
        };
        Some(Some(Neutral {
            yaw: mid(&|f| f.yaw),
            pitch: mid(&|f| f.pitch),
            roll: mid(&|f| f.roll),
            gx: mid(&|f| gaze(f, 0)),
            gy: mid(&|f| gaze(f, 1)),
            s: SHAPES.iter().map(|&n| (n.to_string(), mid(&|f| f.get(n)))).collect(),
            by: "rust".into(),
        }))
    }

    /// converte para os parâmetros do app. "mirror" = como um espelho.
    pub fn params(&mut self, o: &Opts, n: &Neutral) -> (Params, bool) {
        let mut out = Params::new();
        let Some((r, seen)) = &self.face else { return (out, false) };
        if seen.elapsed().as_millis() >= 700 {
            return (out, false);
        }
        let s = |k: &str| (r.get(k) - n.s.get(k).copied().unwrap_or(0.0) * 0.8).max(0.0);
        let g = |v: f32, k: f32| (v * k).min(1.0);
        let side = if o.mirror { 1.0 } else { -1.0 };
        out.insert("yaw", -(r.yaw - n.yaw) * o.head_gain * side);
        out.insert("pitch", -(r.pitch - n.pitch) * o.head_gain);
        out.insert("roll", (r.roll - n.roll) * o.head_gain * side);
        let lips = s("jawOpen") - s("mouthClose") * 0.6 + (s("mouthLowerDownLeft") + s("mouthLowerDownRight")) * 0.18;
        // abre num ponto e só fecha bem abaixo dele: lábios quase fechados não ficam piscando a boca
        let gate = o.mouth_gate.max(0.01);
        self.mouth_open = lips > if self.mouth_open { gate * 0.6 } else { gate };
        let open = if self.mouth_open { g(((lips - gate * 0.5).max(0.0) * o.mouth_gain * 1.9).powf(0.75), 1.0) } else { 0.0 };
        out.insert("mouth_open", open);
        let shift = s("mouthRight") - s("mouthLeft");
        out.insert("mouth_x", shift.signum() * g((shift.abs() - 0.04).max(0.0), 4.0) * side * if o.invert_mouth_x { -1.0 } else { 1.0 });
        out.insert("smile", g((s("mouthSmileLeft") + s("mouthSmileRight")) / 2.0, 1.4));
        out.insert("frown", g((s("mouthFrownLeft") + s("mouthFrownRight")) / 2.0, 2.5));
        // o "O" também faz a boca aparecer: só quando o bico é claro
        let pucker = s("mouthPucker");
        self.pucker = pucker > if self.pucker { 0.3 } else { 0.45 };
        out.insert("mouth_o", if self.pucker { g(pucker, 1.3) } else { 0.0 });
        out.insert("cheek_puff", g(s("cheekPuff"), 1.6));
        out.insert("tongue", g(s("tongueOut"), 2.0));
        let (mut bl, mut br) = (r.get("eyeBlinkLeft"), r.get("eyeBlinkRight"));
        // ao piscar um olho só, o rastreador "vaza" um pouco para o outro: descarta o vazamento
        let d = bl - br;
        if d > 0.15 {
            br *= (1.0 - (d - 0.15) * 5.0).max(0.0);
        }
        if d < -0.15 {
            bl *= (1.0 + (d + 0.15) * 5.0).max(0.0);
        }
        let lid = |v: f32| ((v - 0.18) / 0.34 * o.blink_gain).clamp(0.0, 1.0);
        let [gl, gr] = eyes(r);
        // quem olha para a tela e vira a cabeça gira os olhos ao contrário: desconta isso
        let turn = r.yaw - n.yaw;
        let comp = turn * 0.03 * o.head_comp;
        // de cabeça muito virada o rastreio do olho não é confiável: volta para o centro
        let trust = if o.eye_lock { 0.0 } else { ((40.0 - turn.abs()) / 15.0).clamp(0.0, 1.0) };
        let focus = o.eye_focus.clamp(0.0, 1.0);
        // olhando para a tela o seu olho passeia bastante: com foco, a zona parada cresce (mais ainda de cabeça virada)
        let dead = (o.eye_dead + (0.65 - o.eye_dead).max(0.0) * focus + (turn.abs() / 100.0).min(0.15) * focus).min(0.85);
        // e a íris anda menos, para o olhar de lado não ficar estranho
        let (gain, reach) = (o.eye_gain * trust, 1.0 - 0.45 * focus);
        // [piscada, x, y]
        let look = |g: [f32; 2], blink: f32| [blink, centre(g[0] - n.gx - comp, dead, gain) * reach * side, centre(g[1] - n.gy, dead, gain) * reach];
        let mut l = look(gl, lid(bl));
        let mut rr = look(gr, lid(br));
        // de olho fechado o rastreador "inventa" a direção: segura a última
        let [first, second] = &mut self.last;
        for (e, last) in [(&mut l, first), (&mut rr, second)] {
            match *last {
                Some(p) if e[0] > 0.5 => {
                    e[1] = p[0];
                    e[2] = p[1];
                }
                _ => *last = Some([e[1], e[2]]),
            }
        }
        if o.link_eyes {
            let m = [l[0].max(rr[0]), (l[1] + rr[1]) / 2.0, (l[2] + rr[2]) / 2.0];
            l = m;
            rr = m;
        } else if focus > 0.0 {
            // os dois olham para o mesmo lado (sem vesguice), mas cada um pisca sozinho
            for i in 1..3 {
                let m = (l[i] + rr[i]) / 2.0;
                l[i] = m;
                rr[i] = m;
            }
        }
        out.insert("blink", (l[0] + rr[0]) / 2.0);
        // espelho: seu olho esquerdo é o do lado esquerdo da tela, ou seja, o olho DIREITO do personagem
        let (mut left, mut right) = if o.mirror != o.swap_eyes { (rr, l) } else { (l, rr) };
        for e in [&mut left, &mut right] {
            if o.invert_eye_x {
                e[1] = -e[1];
            }
            if o.invert_eye_y {
                e[2] = -e[2];
            }
        }
        out.insert("blink_left", left[0]);
        out.insert("blink_right", right[0]);
        out.insert("eye_x_left", left[1]);
        out.insert("eye_x_right", right[1]);
        out.insert("eye_y_left", left[2]);
        out.insert("eye_y_right", right[2]);
        out.insert("eye_x", (left[1] + right[1]) / 2.0);
        out.insert("eye_y", (left[2] + right[2]) / 2.0);
        out.insert("brow_up", g(s("browInnerUp"), 1.8));
        out.insert("brow_down", g((s("browDownLeft") + s("browDownRight")) / 2.0, 1.8));
        (out, true)
    }
}

/// Suavização por parâmetro e os ângulos de cabeça usados pelas animações.
#[derive(Default)]
pub struct Smoother {
    pub v: Params,
}

impl Smoother {
    pub fn step(&mut self, raw: &Params, o: &Opts, dt: f32) {
        let keep = o.smooth.powf(dt * 30.0);
        let keys = ["yaw", "pitch", "roll"].into_iter().chain(crate::puppet::PARAMS.iter().map(|p| p.0));
        for k in keys {
            let target = raw.get(k).copied().unwrap_or(0.0);
            let old = self.v.get(k).copied().unwrap_or(0.0);
            // boca abre quase na hora e fecha um pouco mais devagar
            let fast = if k.starts_with("blink") { 0.35 } else if k == "mouth_open" { if target > old { 0.3 } else { 0.65 } } else { 1.0 };
            let a = if k.starts_with("eye_") { o.eye_smooth.powf(dt * 30.0) } else { keep * fast };
            self.v.insert(k, old * a + target * (1.0 - a));
        }
        let get = |v: &Params, k: &str| v.get(k).copied().unwrap_or(0.0);
        let (y, p, r) = (get(&self.v, "yaw"), get(&self.v, "pitch"), get(&self.v, "roll"));
        self.v.insert("head_yaw", (-y / 45.0).clamp(-1.0, 1.0));
        self.v.insert("head_pitch", (-p / 45.0).clamp(-1.0, 1.0));
        self.v.insert("head_roll", (r / 35.0).clamp(-1.0, 1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(amount: f32, focus: f32) -> f32 {
        let mut shapes = [0.0; 52];
        for n in ["eyeLookInLeft", "eyeLookOutRight"] {
            shapes[SHAPES.iter().position(|&s| s == n).unwrap()] = amount;
        }
        let mut m = Mapper::default();
        m.push(Face { shapes, yaw: 0.0, pitch: 0.0, roll: 0.0 });
        let o = Opts { eye_focus: focus, ..Opts::default() };
        m.params(&o, &Neutral::default()).0["eye_x"].abs()
    }

    #[test]
    fn labios_quase_fechados_nao_abrem_a_boca() {
        let mut m = Mapper::default();
        let mut jaw = |v: f32| {
            let mut shapes = [0.0; 52];
            shapes[SHAPES.iter().position(|&s| s == "jawOpen").unwrap()] = v;
            m.push(Face { shapes, yaw: 0.0, pitch: 0.0, roll: 0.0 });
            m.params(&Opts::default(), &Neutral::default()).0["mouth_open"]
        };
        assert_eq!(jaw(0.09), 0.0);
        assert!(jaw(0.2) > 0.07);
        assert!(jaw(0.09) > 0.0, "já aberta, só fecha abaixo do ponto de fechar");
        assert_eq!(jaw(0.05), 0.0);
    }

    #[test]
    fn olhando_para_a_tela_o_olho_fica_na_frente() {
        assert_eq!(look(0.22, 0.7), 0.0);
        assert!(look(0.22, 0.0) > 0.0);
    }

    #[test]
    fn olhar_de_lado_de_proposito_ainda_mexe_mas_com_limite() {
        let v = look(0.5, 0.7);
        assert!(v > 0.5 && v <= 0.69, "{v}");
    }
}
