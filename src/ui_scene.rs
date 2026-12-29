//! Editor da cena em camadas (lista no painel e alças no palco) e o cartão da câmera virtual.
use super::*;
use crate::scene::Layer;

/// Margem em volta do quadro no palco, para as alças não sumirem na borda.
pub const MARGIN: f32 = 28.0;

#[derive(Clone, Copy)]
pub enum Grab {
    /// distância do ponteiro ao centro, em pixels do quadro
    Move(Vec2),
    Resize(f32, f32),
    Rotate,
}

const HANDLES: [(f32, f32); 8] = [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)];

/// Onde o quadro aparece dentro do palco.
pub fn canvas_rect(stage: Rect, canvas: (u32, u32)) -> Rect {
    let room = stage.shrink(MARGIN);
    let k = (room.width() / canvas.0 as f32).min(room.height() / canvas.1 as f32).max(0.01);
    Rect::from_center_size(stage.center(), Vec2::new(canvas.0 as f32 * k, canvas.1 as f32 * k))
}

fn screen(at: Rect, p: [f32; 2]) -> Pos2 {
    at.min + Vec2::new(p[0], p[1])
}

fn handle_at(l: &Layer, at: Rect, h: (f32, f32)) -> Pos2 {
    let (w, hh) = (at.width(), at.height());
    screen(at, l.to_canvas([h.0 * l.w * w / 2.0, h.1 * l.h * hh / 2.0], w, hh))
}

fn rotate_handle(l: &Layer, at: Rect) -> Pos2 {
    let (w, h) = (at.width(), at.height());
    screen(at, l.to_canvas([0.0, -l.h * h / 2.0 - 22.0], w, h))
}

impl App {
    /// Mouse no palco editando a cena. Tudo em pontos da tela, relativos ao quadro `at`.
    pub(super) fn scene_pointer(&mut self, ui: &Ui, st: &mut State, at: Rect, r: &egui::Response) {
        let (w, h) = (at.width(), at.height());
        let selected = self.selected;
        if r.drag_started() || r.clicked() {
            if let Some(p) = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos())) {
                let local = [p.x - at.left(), p.y - at.top()];
                let current = st.cfg.scene.layers.iter().find(|l| Some(l.id) == selected && !l.locked && !l.hidden);
                // primeiro as alças da camada escolhida, depois o que estiver por cima
                let handle = current.and_then(|l| {
                    if rotate_handle(l, at).distance(p) < 11.0 {
                        return Some(Grab::Rotate);
                    }
                    HANDLES.iter().find(|k| handle_at(l, at, **k).distance(p) < 11.0).map(|k| Grab::Resize(k.0, k.1))
                });
                self.grab = handle.or_else(|| {
                    let found = st.cfg.scene.layers.iter().rev().find(|l| !l.hidden && !l.locked && l.hit(local, w, h));
                    self.selected = found.map(|l| l.id);
                    found.map(|l| Grab::Move(Vec2::new(local[0] - l.x * w, local[1] - l.y * h)))
                });
                if !r.drag_started() {
                    self.grab = None;
                }
            }
        }
        if r.drag_stopped() {
            self.grab = None;
        }
        let shift = ui.input(|i| i.modifiers.shift);
        let scroll = if r.hovered() { ui.input(|i| i.raw_scroll_delta.y) } else { 0.0 };
        let grab = self.grab;
        let mut changed = false;
        if let Some(l) = st.cfg.scene.layers.iter_mut().find(|l| Some(l.id) == self.selected && !l.locked) {
            if let (Some(grab), Some(p)) = (grab, r.interact_pointer_pos()) {
                let local = [p.x - at.left(), p.y - at.top()];
                match grab {
                    Grab::Move(off) => {
                        (l.x, l.y) = ((local[0] - off.x) / w, (local[1] - off.y) / h);
                        // gruda no centro
                        if !shift {
                            if (l.x - 0.5).abs() * w < 6.0 {
                                l.x = 0.5;
                            }
                            if (l.y - 0.5).abs() * h < 6.0 {
                                l.y = 0.5;
                            }
                        }
                    }
                    Grab::Resize(hx, hy) => l.resize(hx, hy, local, w, h, !shift),
                    Grab::Rotate => {
                        let a = (local[1] - l.y * h).atan2(local[0] - l.x * w).to_degrees() + 90.0;
                        let a = (a + 540.0).rem_euclid(360.0) - 180.0;
                        l.angle = if shift { (a / 15.0).round() * 15.0 } else { a };
                    }
                }
                changed = true;
            }
            if scroll != 0.0 {
                let k = if scroll > 0.0 { 1.06 } else { 1.0 / 1.06 };
                (l.w, l.h) = ((l.w * k).clamp(0.02, 8.0), (l.h * k).clamp(0.02, 8.0));
                changed = true;
            }
        }
        if changed {
            st.changed();
        }
    }

    /// Contorno e alças da camada escolhida (só na janela, não sai na transmissão).
    pub(super) fn scene_overlay(&self, ui: &Ui, st: &State, at: Rect) {
        let painter = ui.painter();
        painter.rect_stroke(at, 0, Stroke::new(1.0_f32, LINE), StrokeKind::Outside);
        let Some(l) = st.cfg.scene.layers.iter().find(|l| Some(l.id) == self.selected && !l.hidden) else { return };
        let c = l.corners(at.width(), at.height()).map(|p| screen(at, p));
        let color = if l.locked { DIM } else { ACC2 };
        for (a, b) in [(0, 1), (1, 3), (3, 2), (2, 0)] {
            painter.line_segment([c[a], c[b]], Stroke::new(1.5_f32, color));
        }
        if l.locked {
            return;
        }
        for k in HANDLES {
            painter.circle(handle_at(l, at, k), 5.0, Color32::WHITE, Stroke::new(1.5_f32, ACC));
        }
        painter.line_segment([handle_at(l, at, (0.0, -1.0)), rotate_handle(l, at)], Stroke::new(1.0_f32, color));
        painter.circle(rotate_handle(l, at), 6.0, ACC2, Stroke::new(1.5_f32, Color32::WHITE));
    }

    pub(super) fn scene_card(&mut self, ui: &mut Ui, st: &mut State) {
        let pct = |v: f32| format!("{:.0}%", v * 100.0);
        card(ui, |ui| {
            title(ui, "Cena em camadas");
            let mut on = st.cfg.scene.on;
            if toggle(ui, "Usar fundo e camadas", &mut on) {
                st.scene_on(on);
            }
            if !st.cfg.scene.on {
                return hint(ui, "Monte o seu fundo com várias imagens e posicione o boneco onde quiser.");
            }
            if button(ui, "Adicionar imagem…", ui.available_width(), ACC).clicked() {
                st.say("\u{1}imagem", 0.0);
            }
            hint(ui, "No palco: arraste para mover, cantos mudam o tamanho, lados esticam, bolinha de cima gira. Shift solta a proporção. Dá para arrastar imagens para a janela.");
            st.cfg.scene.normalize();
            let (mut mv, mut remove, mut dirty) = (None, None, false);
            // a de cima da lista é a da frente
            for l in st.cfg.scene.layers.iter_mut().rev() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.spacing_mut().button_padding.x = 5.0;
                    let on = self.selected == Some(l.id);
                    let name: String = l.name.chars().take(18).collect();
                    let w = (ui.available_width() - 138.0).max(60.0);
                    if ui.add_sized([w, 30.0], egui::Button::new(RichText::new(name).size(12.5)).fill(if on { ACC } else { FIELD }).truncate()).clicked() {
                        self.selected = Some(l.id);
                    }
                    if ui.button(if l.hidden { "—" } else { "👁" }).on_hover_text("Mostrar ou esconder").clicked() {
                        l.hidden = !l.hidden;
                        dirty = true;
                    }
                    if ui.button(if l.locked { "🔒" } else { "🔓" }).on_hover_text("Travar no lugar").clicked() {
                        l.locked = !l.locked;
                        dirty = true;
                    }
                    if ui.button("⬆").on_hover_text("Trazer para a frente").clicked() {
                        mv = Some((l.id, 1));
                    }
                    if ui.button("⬇").on_hover_text("Mandar para trás").clicked() {
                        mv = Some((l.id, -1));
                    }
                });
            }
            let (cw, ch) = config::output_size(&st.cfg.opts);
            if let Some(l) = st.cfg.scene.layers.iter_mut().find(|l| Some(l.id) == self.selected) {
                ui.separator();
                ui.add_enabled_ui(!l.locked, |ui| {
                    dirty |= slider(ui, "Largura", &mut l.w, 0.02..=3.0, 0.01, pct);
                    dirty |= slider(ui, "Altura", &mut l.h, 0.02..=3.0, 0.01, pct);
                    dirty |= slider(ui, "Giro", &mut l.angle, -180.0..=180.0, 1.0, |v| format!("{v:.0}°"));
                    dirty |= slider(ui, "Opacidade", &mut l.opacity, 0.0..=1.0, 0.01, pct);
                    dirty |= toggle(ui, "Espelhar", &mut l.flip);
                    let (fill, reset) = pair(ui, ("Preencher quadro", FIELD), ("Centralizar", FIELD));
                    if fill {
                        (l.x, l.y, l.w, l.h, l.angle) = (0.5, 0.5, 1.0, 1.0, 0.0);
                        dirty = true;
                    }
                    if reset {
                        (l.x, l.y) = (0.5, 0.5);
                        dirty = true;
                    }
                    if !l.is_avatar() && button(ui, "Remover camada", ui.available_width(), FIELD).clicked() {
                        remove = Some(l.id);
                    }
                });
                hint(ui, &format!("Quadro de saída: {cw} × {ch}"));
            }
            if let Some((id, by)) = mv {
                st.cfg.scene.shift(id, by);
                dirty = true;
            }
            if let Some(id) = remove {
                if let Some(i) = st.cfg.scene.layers.iter().position(|l| l.id == id) {
                    let old = st.cfg.scene.layers.remove(i);
                    let _ = std::fs::remove_file(config::scene_dir().join(old.file));
                    self.selected = None;
                    dirty = true;
                }
            }
            if dirty {
                st.changed();
            }
        });
    }

    pub(super) fn camera_card(&mut self, ui: &mut Ui, st: &mut State) {
        card(ui, |ui| {
            title(ui, "Câmera virtual · Go Live, Discord…");
            if !cfg!(windows) {
                return hint(ui, "A câmera virtual só existe no Windows.");
            }
            // consultar o registro a cada quadro é desperdício
            if self.vcam_checked.is_none_or(|t| t.0.elapsed().as_secs() >= 2) {
                self.vcam_checked = Some((Instant::now(), crate::vcam::installed()));
            }
            let installed = self.vcam_checked.is_some_and(|t| t.1);
            if !installed {
                if button(ui, "Instalar câmera BlockTuber", ui.available_width(), ACC).clicked() {
                    match crate::vcam::install() {
                        Ok(()) => {
                            st.cfg.opts.vcam = true;
                            st.widescreen();
                            st.changed();
                            st.say("Instalando… depois reabra o app onde vai usar a câmera.", 6.0);
                        }
                        Err(e) => st.say(&e, 6.0),
                    }
                }
                return hint(ui, "O Windows pede permissão de administrador uma vez. Não precisa do OBS.");
            }
            if toggle(ui, "Transmitir na câmera BlockTuber", &mut st.cfg.opts.vcam) {
                if st.cfg.opts.vcam {
                    st.widescreen();
                }
                st.changed();
            }
            hint(ui, "No outro app, escolha a câmera “BlockTuber”. A câmera não tem transparência: onde não há imagem, sai a cor do fundo.");
            ok(ui, &st.vcam_status);
            if button(ui, "Desinstalar câmera", ui.available_width(), FIELD).clicked() {
                if let Err(e) = crate::vcam::uninstall() {
                    st.say(&e, 6.0);
                }
                st.cfg.opts.vcam = false;
                st.changed();
            }
        });
    }
}
