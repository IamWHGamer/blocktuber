//! Cena em camadas: imagens e o boneco empilhados num quadro do tamanho da saída.
//! A primeira camada da lista é a do fundo. Posição e tamanho são frações do quadro.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Layer {
    pub id: u64,
    pub name: String,
    /// arquivo da imagem dentro da pasta "cena"; vazio = o boneco
    pub file: String,
    /// centro
    pub x: f32,
    pub y: f32,
    /// largura em frações da largura do quadro, altura em frações da altura
    pub w: f32,
    pub h: f32,
    pub angle: f32,
    pub opacity: f32,
    pub flip: bool,
    pub hidden: bool,
    pub locked: bool,
}

impl Default for Layer {
    fn default() -> Self {
        Layer { id: 0, name: String::new(), file: String::new(), x: 0.5, y: 0.5, w: 1.0, h: 1.0, angle: 0.0, opacity: 1.0, flip: false, hidden: false, locked: false }
    }
}

impl Layer {
    pub fn is_avatar(&self) -> bool {
        self.file.is_empty()
    }

    /// Os 4 cantos em pixels do quadro: cima-esquerda, cima-direita, baixo-esquerda, baixo-direita.
    pub fn corners(&self, cw: f32, ch: f32) -> [[f32; 2]; 4] {
        let (hw, hh) = (self.w * cw / 2.0, self.h * ch / 2.0);
        [[-hw, -hh], [hw, -hh], [-hw, hh], [hw, hh]].map(|p| self.to_canvas(p, cw, ch))
    }

    /// De coordenadas da camada (pixels, a partir do centro, sem giro) para o quadro.
    pub fn to_canvas(&self, p: [f32; 2], cw: f32, ch: f32) -> [f32; 2] {
        let (s, c) = self.angle.to_radians().sin_cos();
        [self.x * cw + p[0] * c - p[1] * s, self.y * ch + p[0] * s + p[1] * c]
    }

    /// O contrário de `to_canvas`.
    pub fn to_local(&self, p: [f32; 2], cw: f32, ch: f32) -> [f32; 2] {
        let (s, c) = self.angle.to_radians().sin_cos();
        let (dx, dy) = (p[0] - self.x * cw, p[1] - self.y * ch);
        [dx * c + dy * s, -dx * s + dy * c]
    }

    /// O clique caiu nesta camada? No boneco só vale o miolo, para o fundo continuar clicável.
    pub fn hit(&self, p: [f32; 2], cw: f32, ch: f32) -> bool {
        let l = self.to_local(p, cw, ch);
        let (kx, ky) = if self.is_avatar() { (0.5, 0.85) } else { (1.0, 1.0) };
        l[0].abs() <= self.w * cw / 2.0 * kx && l[1].abs() <= self.h * ch / 2.0 * ky
    }

    /// Puxa uma alça até `p`. `hx`/`hy` dizem qual (-1, 0 ou 1); o lado oposto fica parado.
    /// Com `keep`, os cantos mantêm a proporção.
    pub fn resize(&mut self, hx: f32, hy: f32, p: [f32; 2], cw: f32, ch: f32, keep: bool) {
        let local = self.to_local(p, cw, ch);
        let (w, h) = (self.w * cw, self.h * ch);
        let mut nw = if hx != 0.0 { (local[0] * hx + w / 2.0).max(8.0) } else { w };
        let mut nh = if hy != 0.0 { (local[1] * hy + h / 2.0).max(8.0) } else { h };
        if keep && hx != 0.0 && hy != 0.0 {
            let k = (nw / w).max(nh / h);
            (nw, nh) = (w * k, h * k);
        }
        let centre = self.to_canvas([hx * (nw - w) / 2.0, hy * (nh - h) / 2.0], cw, ch);
        (self.x, self.y) = (centre[0] / cw, centre[1] / ch);
        (self.w, self.h) = (nw / cw, nh / ch);
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Scene {
    pub on: bool,
    pub layers: Vec<Layer>,
}

impl Scene {
    fn next_id(&self) -> u64 {
        self.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1
    }

    /// A cena sempre tem exatamente uma camada do boneco.
    pub fn normalize(&mut self) {
        let mut seen = false;
        self.layers.retain(|l| !l.is_avatar() || !std::mem::replace(&mut seen, true));
        if !seen {
            let id = self.next_id();
            self.layers.push(Layer { id, name: "Boneco".into(), ..Default::default() });
        }
    }

    /// Imagem nova: cobre o quadro se tiver quase o mesmo formato (fundo), senão entra menor no meio.
    /// Fundos entram atrás do boneco; o resto, na frente de tudo.
    pub fn add_image(&mut self, name: String, file: String, iw: u32, ih: u32, cw: f32, ch: f32) -> u64 {
        self.normalize();
        let id = self.next_id();
        let (iw, ih) = (iw.max(1) as f32, ih.max(1) as f32);
        let ratio = (iw / ih) / (cw / ch);
        let background = (0.8..1.25).contains(&ratio) && iw >= cw * 0.5;
        let k = if background { (cw / iw).max(ch / ih) } else { (cw * 0.5 / iw).min(ch * 0.5 / ih) };
        let layer = Layer { id, name, file, w: iw * k / cw, h: ih * k / ch, ..Default::default() };
        let at = if background { self.layers.iter().position(Layer::is_avatar).unwrap_or(0) } else { self.layers.len() };
        self.layers.insert(at, layer);
        id
    }

    /// +1 traz para a frente, -1 manda para trás.
    pub fn shift(&mut self, id: u64, by: i32) {
        let Some(i) = self.layers.iter().position(|l| l.id == id) else { return };
        let j = (i as i32 + by).clamp(0, self.layers.len() as i32 - 1) as usize;
        let layer = self.layers.remove(i);
        self.layers.insert(j, layer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn canto_oposto_fica_parado() {
        for angle in [0.0, 30.0, -135.0] {
            let mut l = Layer { file: "a".into(), w: 0.4, h: 0.4, angle, ..Default::default() };
            let before = l.corners(1280.0, 720.0)[0];
            let target = l.to_canvas([400.0, 200.0], 1280.0, 720.0);
            l.resize(1.0, 1.0, target, 1280.0, 720.0, false);
            let after = l.corners(1280.0, 720.0);
            assert!(close(after[0][0], before[0]) && close(after[0][1], before[1]));
            assert!(close(after[3][0], target[0]) && close(after[3][1], target[1]));
        }
    }

    #[test]
    fn lado_estica_so_um_eixo_e_canto_mantem_proporcao() {
        let mut l = Layer { file: "a".into(), w: 0.5, h: 0.5, ..Default::default() };
        l.resize(1.0, 0.0, [1280.0, 0.0], 1280.0, 720.0, true);
        assert!(close(l.h, 0.5) && l.w > 0.5);
        let mut l = Layer { file: "a".into(), w: 0.5, h: 0.5, ..Default::default() };
        l.resize(1.0, 1.0, [1280.0, 400.0], 1280.0, 720.0, true);
        assert!(close(l.w, l.h));
    }

    #[test]
    fn fundo_entra_atras_e_enfeite_na_frente() {
        let mut s = Scene::default();
        let bg = s.add_image("f".into(), "f.png".into(), 1920, 1080, 1280.0, 720.0);
        let item = s.add_image("i".into(), "i.png".into(), 300, 300, 1280.0, 720.0);
        assert_eq!(s.layers.first().unwrap().id, bg);
        assert_eq!(s.layers.last().unwrap().id, item);
        assert!(s.layers[1].is_avatar());
        s.shift(item, -5);
        assert_eq!(s.layers[0].id, item);
        s.normalize();
        assert_eq!(s.layers.iter().filter(|l| l.is_avatar()).count(), 1);
    }
}
