//! A janela: palco à esquerda e o painel à direita, com a mesma cara do app 1.x.
use crate::camera::{self, Picture};
use crate::config;
use crate::engine::Link;
use crate::invite::Invite;
use crate::puppet::{resolve_rig, SLOTS};
use crate::room::{Command, Room, MAX_PEOPLE, RULES};
use crate::state::{Shared, State};
use eframe::egui::{self, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use eframe::egui_wgpu::RenderState;
use global_hotkey::{hotkey::HotKey, GlobalHotKeyManager};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[path = "ui_scene.rs"]
mod scene_ui;

const BG: Color32 = Color32::from_rgb(20, 19, 28);
const PANEL: Color32 = Color32::from_rgb(23, 21, 31);
const CARD: Color32 = Color32::from_rgb(33, 30, 46);
const FIELD: Color32 = Color32::from_rgb(43, 39, 59);
const LINE: Color32 = Color32::from_rgb(53, 48, 74);
const TEXT: Color32 = Color32::from_rgb(239, 236, 250);
const DIM: Color32 = Color32::from_rgb(156, 150, 184);
const ACC: Color32 = Color32::from_rgb(139, 108, 255);
const ACC2: Color32 = Color32::from_rgb(79, 224, 208);
const OFF: Color32 = Color32::from_rgb(68, 62, 94);

fn hex(s: &str) -> Option<Color32> {
    let h = s.strip_prefix('#')?;
    let v = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}
fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Actions,
    Tracking,
    Scene,
    Room,
}

pub struct App {
    shared: Shared,
    link: Arc<Mutex<Link>>,
    render: RenderState,
    preview: Option<(u64, egui::TextureId)>,
    camera_tex: Option<(usize, egui::TextureHandle)>,
    hotkeys: Option<GlobalHotKeyManager>,
    registered: Vec<HotKey>,
    /// id do atalho -> ação
    pub keymap: Arc<Mutex<HashMap<u32, String>>>,
    tab: Tab,
    clean: bool,
    editing: bool,
    capturing: Option<String>,
    models: Vec<std::path::PathBuf>,
    room_name: String,
    room_password: String,
    drag: Option<(String, bool)>,
    applied_top: bool,
    /// camada escolhida e o que o mouse está puxando
    selected: Option<u64>,
    grab: Option<scene_ui::Grab>,
    vcam_checked: Option<(Instant, bool)>,
    /// convite recebido por link, esperando você clicar em Entrar
    invite: Option<Invite>,
    pasted: String,
}

pub fn theme(ctx: &egui::Context) {
    // no Windows, a mesma fonte do app antigo
    #[cfg(windows)]
    if let Ok(bytes) = std::fs::read(format!("{}\\Fonts\\segoeui.ttf", std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()))) {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
        ctx.set_fonts(fonts);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.visuals.panel_fill = PANEL;
        s.visuals.window_fill = CARD;
        s.visuals.override_text_color = Some(TEXT);
        s.visuals.extreme_bg_color = FIELD;
        s.visuals.selection.bg_fill = ACC;
        s.visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
        let w = &mut s.visuals.widgets;
        for (v, fill, line) in [(&mut w.inactive, FIELD, Color32::TRANSPARENT), (&mut w.hovered, FIELD, ACC), (&mut w.active, ACC, ACC), (&mut w.open, FIELD, ACC), (&mut w.noninteractive, CARD, LINE)] {
            v.bg_fill = fill;
            v.weak_bg_fill = fill;
            v.bg_stroke = Stroke::new(1.0_f32, line);
            v.corner_radius = CornerRadius::same(10);
        }
        s.spacing.item_spacing = Vec2::new(7.0, 9.0);
        s.spacing.button_padding = Vec2::new(11.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(11.5));
    });
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(14)
        .inner_margin(Margin::same(13))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn title(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).strong().size(13.0));
}
fn hint(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).color(DIM).size(12.0));
}
fn ok(ui: &mut Ui, t: &str) {
    if !t.is_empty() {
        ui.label(RichText::new(t).color(ACC2).size(12.0));
    }
}

fn toggle(ui: &mut Ui, text: &str, value: &mut bool) -> bool {
    let width = ui.available_width();
    let galley = ui.painter().layout(text.into(), FontId::proportional(13.5), TEXT, width - 48.0);
    let (rect, mut r) = ui.allocate_exact_size(Vec2::new(width, galley.size().y.max(21.0)), Sense::click());
    if r.clicked() {
        *value = !*value;
        r.mark_changed();
    }
    ui.painter().galley(Pos2::new(rect.left(), rect.center().y - galley.size().y / 2.0), galley, TEXT);
    let track = Rect::from_min_size(Pos2::new(rect.right() - 36.0, rect.center().y - 10.5), Vec2::new(36.0, 21.0));
    let k = ui.ctx().animate_bool(r.id, *value);
    ui.painter().rect_filled(track, 11, if *value { ACC } else { OFF });
    ui.painter().circle_filled(Pos2::new(track.left() + 10.5 + 15.0 * k, track.center().y), 7.5, Color32::WHITE);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).changed()
}

fn slider(ui: &mut Ui, text: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32, show: impl Fn(f32) -> String) -> bool {
    ui.horizontal(|ui| {
        ui.label(text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(show(*value)).color(DIM).size(12.0)));
    });
    let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let mut changed = false;
    if let Some(p) = r.interact_pointer_pos() {
        let k = ((p.x - rect.left() - 8.0) / (rect.width() - 16.0)).clamp(0.0, 1.0);
        let v = (((lo + k * (hi - lo)) / step).round() * step).clamp(lo, hi);
        changed = v != *value;
        *value = v;
    }
    let k = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let x = rect.left() + 8.0 + k * (rect.width() - 16.0);
    let bar = Rect::from_min_max(Pos2::new(rect.left(), rect.center().y - 2.5), Pos2::new(rect.right(), rect.center().y + 2.5));
    ui.painter().rect_filled(bar, 3, OFF);
    ui.painter().rect_filled(Rect::from_min_max(bar.min, Pos2::new(x, bar.max.y)), 3, ACC);
    ui.painter().circle_filled(Pos2::new(x, rect.center().y), 10.5, ACC.gamma_multiply(0.4));
    ui.painter().circle_filled(Pos2::new(x, rect.center().y), 7.5, Color32::WHITE);
    changed
}

fn button(ui: &mut Ui, text: &str, width: f32, fill: Color32) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text)).fill(fill).min_size(Vec2::new(width, 32.0)))
}
/// Dois botões dividindo a largura.
fn pair(ui: &mut Ui, a: (&str, Color32), b: (&str, Color32)) -> (bool, bool) {
    let w = (ui.available_width() - 7.0) / 2.0;
    ui.horizontal(|ui| (button(ui, a.0, w, a.1).clicked(), button(ui, b.0, w, b.1).clicked())).inner
}

fn combo(ui: &mut Ui, id: &str, value: &mut String, options: &[(&str, &str)]) -> bool {
    let current = options.iter().find(|o| o.0 == value).map_or(value.as_str(), |o| o.1).to_string();
    let before = value.clone();
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(current).truncate().show_ui(ui, |ui| {
        for (v, t) in options {
            ui.selectable_value(value, v.to_string(), *t);
        }
    });
    *value != before
}

fn field(ui: &mut Ui, label: &str, text: &mut String, hint_text: &str, limit: usize) {
    ui.label(RichText::new(label).color(DIM).size(12.0));
    ui.add(egui::TextEdit::singleline(text).hint_text(hint_text).char_limit(limit).desired_width(f32::INFINITY).margin(Margin::symmetric(11, 8)));
}

fn key_name(k: egui::Key) -> Option<String> {
    use egui::Key::*;
    let n = k.name();
    Some(match k {
        Space => "Space".into(),
        ArrowUp => "Up".into(),
        ArrowDown => "Down".into(),
        ArrowLeft => "Left".into(),
        ArrowRight => "Right".into(),
        _ if n.len() == 1 => n.to_string(),
        _ if n.starts_with('F') && n[1..].parse::<u8>().is_ok() => n.to_string(),
        Home | End | PageUp | PageDown | Insert | Delete => n.to_string(),
        _ => return None,
    })
}

impl App {
    pub fn new(shared: Shared, link: Arc<Mutex<Link>>, render: RenderState, keymap: Arc<Mutex<HashMap<u32, String>>>) -> App {
        let hotkeys = GlobalHotKeyManager::new().ok();
        let room_name = String::new();
        {
            let mut st = shared.lock();
            st.hotkeys_dirty = true;
            if st.cfg.opts.mic {
                st.set_mic(true);
            }
        }
        list_cameras(&shared);
        App { shared, link, render, preview: None, camera_tex: None, hotkeys, registered: vec![], keymap, tab: Tab::Actions, clean: false, editing: false, capturing: None, models: config::list_models(), room_name, room_password: String::new(), drag: None, applied_top: false, selected: None, grab: None, vcam_checked: None, invite: None, pasted: String::new() }
    }

    fn register_hotkeys(&mut self, st: &mut State) {
        st.hotkeys_dirty = false;
        let Some(manager) = &self.hotkeys else { return };
        let _ = manager.unregister_all(&self.registered);
        self.registered.clear();
        let mut map = self.keymap.lock().unwrap();
        map.clear();
        let Some(items) = st.current.as_ref().and_then(|c| st.cfg.models.get(&c.name)).map(|c| c.items.clone()) else { return };
        let mut failed = vec![];
        for (id, item) in items.iter().filter(|i| !i.1.key.is_empty()) {
            match item.key.parse::<HotKey>() {
                Ok(k) if manager.register(k).is_ok() => {
                    map.insert(k.id(), id.clone());
                    self.registered.push(k);
                }
                _ => failed.push(item.key.clone()),
            }
        }
        if !failed.is_empty() {
            st.say(&format!("Atalho em uso por outro programa: {}", failed.join(", ")), 6.0);
        }
    }

    // ---------- palco ----------
    fn stage(&mut self, ui: &mut Ui, st: &mut State) {
        let rect = ui.max_rect();
        let bg = st.cfg.opts.bg.clone();
        let fill = hex(if bg == "custom" { &st.cfg.opts.bg_color } else { &bg }).unwrap_or(BG);
        ui.painter().rect_filled(rect, 0, fill);
        if bg == "#14131c" {
            // brilho no meio e os pontinhos
            let mut mesh = egui::Mesh::default();
            let c = Pos2::new(rect.center().x, rect.top() + rect.height() * 0.48);
            let r = Vec2::new(rect.width() * 0.42, rect.height() * 0.39);
            mesh.colored_vertex(c, Color32::from_rgb(42, 37, 69));
            for i in 0..=48 {
                let a = i as f32 / 48.0 * std::f32::consts::TAU;
                mesh.colored_vertex(c + Vec2::new(a.cos() * r.x, a.sin() * r.y), BG);
                if i > 0 {
                    mesh.add_triangle(0, i, i + 1);
                }
            }
            ui.painter().add(mesh);
            let dot = Color32::from_rgba_premultiplied(10, 10, 10, 10);
            let mut y = rect.top() + 13.0;
            while y < rect.bottom() {
                let mut x = rect.left() + 13.0;
                while x < rect.right() {
                    ui.painter().circle_filled(Pos2::new(x, y), 1.2, dot);
                    x += 26.0;
                }
                y += 26.0;
            }
        }
        let ppp = ui.ctx().pixels_per_point();
        let preview = {
            let mut l = self.link.lock().unwrap();
            l.stage = ((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32);
            l.preview.clone()
        };
        if let Some((view, generation)) = preview {
            if self.preview.is_none_or(|p| p.0 != generation) {
                let mut r = self.render.renderer.write();
                if let Some((_, old)) = self.preview.take() {
                    r.free_texture(&old);
                }
                let id = r.register_native_texture(&self.render.device, &view, eframe::wgpu::FilterMode::Linear);
                self.preview = Some((generation, id));
            }
            let shown = if st.cfg.scene.on { scene_ui::canvas_rect(rect, config::output_size(&st.cfg.opts)) } else { rect };
            ui.painter().image(self.preview.unwrap().1, shown, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }

        let response = ui.interact(rect, ui.id().with("palco"), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Grab);
        if st.cfg.scene.on {
            let at = scene_ui::canvas_rect(rect, config::output_size(&st.cfg.opts));
            if self.tab == Tab::Scene && !self.clean {
                self.scene_pointer(ui, st, at, &response);
                self.scene_overlay(ui, st, at);
            } else {
                self.pointer(ui, st, at, &response);
            }
        } else {
            self.pointer(ui, st, rect, &response);
        }

        if st.cfg.opts.show_cam {
            if let Some(p) = st.picture.clone() {
                let tex = self.camera_texture(ui.ctx(), &p);
                let size = Vec2::new(208.0, 208.0 * p.h as f32 / p.w.max(1) as f32);
                let at = Rect::from_min_size(rect.min + Vec2::splat(12.0), size);
                // espelhada, como num espelho
                egui::Image::new((tex, size)).uv(Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0))).corner_radius(14).paint_at(ui, at);
                ui.painter().rect_stroke(at, 14, Stroke::new(2.0_f32, ACC.gamma_multiply(0.55)), StrokeKind::Outside);
            }
        }
        let menu = Rect::from_min_size(Pos2::new(rect.right() - 48.0, rect.top() + 12.0), Vec2::splat(36.0));
        if ui.put(menu, egui::Button::new("☰").fill(FIELD.gamma_multiply(0.6))).on_hover_text("Esconder o painel (Tab)").clicked() {
            self.clean = !self.clean;
        }
        let centre = Rect::from_min_size(Pos2::new(menu.left() - 108.0, menu.top()), Vec2::new(100.0, 36.0));
        if ui.put(centre, egui::Button::new("Centralizar").fill(FIELD.gamma_multiply(0.6))).on_hover_text("Olhe pra frente e clique: centraliza o avatar, zera a rotação e alinha cabeça e olhos").clicked() {
            st.recenter();
        }
        if let Some((text, until)) = &st.msg {
            if *until > Instant::now() {
                let galley = ui.painter().layout(text.clone(), FontId::proportional(13.5), TEXT, rect.width() * 0.7);
                let size = galley.size() + Vec2::new(32.0, 18.0);
                let at = Rect::from_min_size(Pos2::new(rect.center().x - size.x / 2.0, rect.bottom() - size.y - 16.0), size);
                ui.painter().rect(at, 18, CARD, Stroke::new(1.0_f32, LINE), StrokeKind::Inside);
                ui.painter().galley(at.min + Vec2::new(16.0, 9.0), galley, TEXT);
            }
        }
    }

    fn pointer(&mut self, ui: &Ui, st: &mut State, rect: Rect, r: &egui::Response) {
        let delta = r.drag_delta();
        let turn = r.dragged_by(egui::PointerButton::Secondary);
        let scroll = if r.hovered() { ui.input(|i| i.raw_scroll_delta.y) } else { 0.0 };
        let h = rect.height().max(1.0);
        let wrap = |a: f32| (a + 540.0).rem_euclid(360.0) - 180.0;
        if st.room.active() {
            // qual boneco está debaixo do mouse (o da frente ganha)
            let at = |st: &State, p: Pos2| {
                let (px, py) = ((p.x - rect.center().x) / h, (p.y - rect.center().y) / h);
                st.room.order.iter().rev().find(|id| {
                    st.room.members.get(*id).is_some_and(|m| {
                        let Some(model) = &m.model else { return false };
                        let (l, f) = (m.layout, model.frame);
                        !l.hidden && (px - l.x).abs() < (l.scale * f.width / f.size / 1.35 / 2.0).max(0.08) && (py - l.y).abs() < l.scale / 1.35 / 2.0
                    })
                }).cloned()
            };
            if r.drag_started() {
                let start = ui.input(|i| i.pointer.press_origin());
                self.drag = start.and_then(|p| at(st, p)).map(|id| (id, turn));
                if self.drag.as_ref().is_some_and(|d| !st.room.can_edit(&d.0)) {
                    st.say("Você não pode mover esse boneco nesta sala.", 2.5);
                    self.drag = None;
                }
            }
            if let Some((id, turn)) = &self.drag {
                if delta != Vec2::ZERO {
                    if let Some(mut l) = st.room.members.get(id).map(|m| m.layout) {
                        if *turn {
                            l.angle = wrap(l.angle + delta.x * 0.5);
                        } else {
                            l.x = (l.x + delta.x / h).clamp(-3.0, 3.0);
                            l.y = (l.y + delta.y / h).clamp(-2.0, 2.0);
                        }
                        st.room.edit(id, l);
                    }
                }
            }
            if scroll != 0.0 {
                if let Some(id) = r.hover_pos().and_then(|p| at(st, p)) {
                    if let Some(mut l) = st.room.members.get(&id).map(|m| m.layout) {
                        l.scale = (l.scale * if scroll > 0.0 { 1.08 } else { 1.0 / 1.08 }).clamp(0.15, 4.0);
                        st.room.edit(&id, l);
                    }
                }
            }
        } else {
            let Some(size) = st.current.as_ref().map(|c| c.model.frame.size) else { return };
            let Some(cfg) = st.model_cfg() else { return };
            let v = &mut cfg.view;
            let mut changed = false;
            if delta != Vec2::ZERO {
                if turn {
                    v.angle = wrap(v.angle + delta.x * 0.5);
                } else {
                    let unit = size * 1.35 / v.zoom / h / (size / 32.0);
                    v.x += delta.x * unit;
                    v.y += delta.y * unit;
                }
                changed = true;
            }
            if scroll != 0.0 {
                v.zoom = (v.zoom * if scroll > 0.0 { 1.08 } else { 1.0 / 1.08 }).clamp(0.4, 4.0);
                changed = true;
            }
            if changed {
                st.changed();
            }
        }
        if r.drag_stopped() {
            self.drag = None;
        }
    }

    fn camera_texture(&mut self, ctx: &egui::Context, p: &Arc<Picture>) -> egui::TextureId {
        let key = Arc::as_ptr(p) as usize;
        match &mut self.camera_tex {
            Some((k, t)) => {
                if *k != key {
                    *k = key;
                    t.set(egui::ColorImage::from_rgb([p.w, p.h], &p.rgb), egui::TextureOptions::LINEAR);
                }
                t.id()
            }
            none => {
                let t = ctx.load_texture("camera", egui::ColorImage::from_rgb([p.w, p.h], &p.rgb), egui::TextureOptions::LINEAR);
                none.insert((key, t)).1.id()
            }
        }
    }

    // ---------- painel ----------
    fn panel(&mut self, ui: &mut Ui, st: &mut State) {
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.add(egui::Image::new(egui::include_image!("../assets/icon.png")).fit_to_exact_size(Vec2::splat(30.0)));
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(RichText::new("Block").size(18.0).strong());
            ui.label(RichText::new("Tuber").size(18.0).strong().color(Color32::from_rgb(169, 143, 255)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                let (text, color) = if st.camera.is_none() { ("câmera desligada", DIM) } else if st.face { ("rosto detectado", ACC2) } else { ("procurando seu rosto…", DIM) };
                egui::Frame::new().fill(CARD).corner_radius(12).inner_margin(Margin::symmetric(10, 4)).show(ui, |ui| ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new(text).color(color).size(11.5));
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.5, color);
                }));
            });
        });
        ui.add_space(4.0);
        self.tabs(ui);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                match self.tab {
                    Tab::Actions => self.tab_actions(ui, st),
                    Tab::Tracking => self.tab_tracking(ui, st),
                    Tab::Scene => self.tab_scene(ui, st),
                    Tab::Room => self.tab_room(ui, st),
                }
            });
        });
    }

    fn tabs(&mut self, ui: &mut Ui) {
        egui::Frame::new().outer_margin(Margin::symmetric(12, 0)).fill(CARD).corner_radius(12).inner_margin(Margin::same(3)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 2.0;
            let w = (ui.available_width() - 6.0) / 4.0;
            ui.horizontal(|ui| {
                for (tab, text) in [(Tab::Actions, "✨ Ações"), (Tab::Tracking, "📷 Rastreio"), (Tab::Scene, "🎬 Cena"), (Tab::Room, "👥 Sala")] {
                    let on = self.tab == tab;
                    let label = RichText::new(text).color(if on { Color32::WHITE } else { DIM }).size(13.0);
                    if ui.add_sized([w, 32.0], egui::Button::new(label).fill(if on { ACC } else { Color32::TRANSPARENT })).clicked() {
                        self.tab = tab;
                    }
                }
            });
        });
    }

    fn tab_actions(&mut self, ui: &mut Ui, st: &mut State) {
        card(ui, |ui| {
            title(ui, "Modelo");
            let current = st.current.as_ref().map(|c| c.name.clone()).unwrap_or_default();
            let mut pick = None;
            ui.horizontal(|ui| {
                let w = ui.available_width() - 90.0;
                egui::ComboBox::from_id_salt("modelos").width(w).selected_text(current).truncate().show_ui(ui, |ui| {
                    for p in &self.models {
                        let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let on = st.current.as_ref().is_some_and(|c| c.path.as_deref() == Some(p));
                        if ui.selectable_label(on, name).clicked() {
                            pick = Some(p.clone());
                        }
                    }
                });
                if button(ui, "Abrir…", ui.available_width(), FIELD).clicked() {
                    pick = Some(std::path::PathBuf::new());
                }
            });
            match pick {
                Some(p) if p.as_os_str().is_empty() => st.say("\u{1}abrir", 0.0),
                Some(p) => st.load_file(&p),
                None => {}
            }
            let (reload, folder) = pair(ui, ("Recarregar", FIELD), ("Pasta de modelos", FIELD));
            if reload {
                self.models = config::list_models();
                if let Some(p) = st.current.as_ref().and_then(|c| c.path.clone()) {
                    st.load_file(&p);
                    st.say("Modelo recarregado", 3.0);
                }
            }
            if folder {
                let opener = if cfg!(windows) { "explorer" } else { "xdg-open" };
                let _ = std::process::Command::new(opener).arg(config::models_dir()).spawn();
            }
        });
        card(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui, "Toggles e botões");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(if self.editing { "Pronto" } else { "Personalizar" }).clicked() {
                        self.editing = !self.editing;
                        self.capturing = None;
                    }
                });
            });
            self.actions(ui, st);
        });
    }

    fn actions(&mut self, ui: &mut Ui, st: &mut State) {
        let Some(p) = &st.puppet else { return hint(ui, "Abra um modelo .bbmodel (botão Abrir, ou arraste o arquivo para a janela).") };
        let Some(name) = st.current.as_ref().map(|c| c.name.clone()) else { return };
        // (id, rótulo, grupo, ligado)
        let mut list: Vec<(String, String, String, bool)> = p.cat.toggles.iter().map(|t| (t.id.clone(), t.label.clone(), if t.group.is_empty() { "Extras".into() } else { t.group.clone() }, p.on.contains(&t.id))).collect();
        list.extend(p.cat.buttons.iter().map(|b| (b.id.clone(), b.label.clone(), "Botões".into(), false)));
        if list.is_empty() {
            return hint(ui, "Este modelo não tem toggle_ nem button_ nas animações.");
        }
        let order = st.cfg.models.get(&name).map(|c| c.order.clone()).unwrap_or_default();
        list.sort_by_key(|x| order.iter().position(|o| *o == x.0).unwrap_or(1_000_000));
        let mut groups: Vec<String> = vec![];
        for x in &list {
            if !groups.contains(&x.2) {
                groups.push(x.2.clone());
            }
        }
        let ids: Vec<String> = list.iter().map(|x| x.0.clone()).collect();
        let mut activate = None;
        let mut dirty = false;
        for group in groups {
            let entries: Vec<_> = list.iter().filter(|x| x.2 == group).collect();
            let items = &st.cfg.models.entry(name.clone()).or_default().items;
            if !self.editing && entries.iter().all(|e| items.get(&e.0).is_some_and(|i| i.hidden)) {
                continue;
            }
            ui.label(RichText::new(group.to_uppercase()).color(DIM).size(11.5));
            if self.editing {
                for (id, label, ..) in entries {
                    dirty |= self.editor(ui, st, &name, id, label, &ids);
                }
            } else {
                let w = (ui.available_width() - 7.0) / 2.0;
                let visible: Vec<_> = entries.into_iter().filter(|e| !items.get(&e.0).is_some_and(|i| i.hidden)).collect();
                for row in visible.chunks(2) {
                    ui.horizontal(|ui| {
                        for (id, label, _, on) in row.iter().map(|x| &**x) {
                            let item = items.get(id).cloned().unwrap_or_default();
                            let color = hex(&item.color);
                            let text = if item.label.is_empty() { label.clone() } else { item.label };
                            let ink = if *on { Color32::from_rgb(15, 12, 24) } else { TEXT };
                            let mut job = egui::text::LayoutJob::default();
                            job.append(&text, 0.0, egui::TextFormat::simple(FontId::proportional(13.5), ink));
                            if !item.key.is_empty() {
                                job.append(&format!("\n{}", item.key), 0.0, egui::TextFormat::simple(FontId::proportional(11.0), ink.gamma_multiply(0.65)));
                            }
                            job.wrap.max_width = w - 22.0;
                            let galley = ui.painter().layout_job(job);
                            let (rect, r) = ui.allocate_exact_size(Vec2::new(w, (galley.size().y + 20.0).max(38.0)), Sense::click());
                            let fill = if *on { color.unwrap_or(ACC) } else { FIELD };
                            ui.painter().rect(rect, 10, fill, Stroke::new(1.0_f32, if r.hovered() { ACC } else { Color32::TRANSPARENT }), StrokeKind::Inside);
                            if !*on {
                                let bar = Rect::from_min_size(rect.min + Vec2::new(0.0, 5.0), Vec2::new(3.0, rect.height() - 10.0));
                                ui.painter().rect_filled(bar, 2, color.unwrap_or(Color32::from_rgb(85, 73, 127)));
                            }
                            ui.painter().galley(Pos2::new(rect.left() + 11.0, rect.center().y - galley.size().y / 2.0), galley, ink);
                            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                activate = Some(id.clone());
                            }
                        }
                    });
                }
            }
        }
        if let Some(id) = activate {
            st.activate(&id);
        }
        if dirty {
            st.changed();
        }
    }

    fn editor(&mut self, ui: &mut Ui, st: &mut State, name: &str, id: &str, label: &str, ids: &[String]) -> bool {
        let mut dirty = false;
        let cfg = st.cfg.models.entry(name.to_string()).or_default();
        let item = cfg.items.entry(id.to_string()).or_default();
        let (mut mv, mut keys_changed) = (0i32, false);
        egui::Frame::new().fill(FIELD).corner_radius(10).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.visuals_mut().widgets.inactive.weak_bg_fill = CARD;
            ui.visuals_mut().extreme_bg_color = CARD;
            ui.horizontal(|ui| {
                let mut text = if item.label.is_empty() { label.to_string() } else { item.label.clone() };
                if ui.add(egui::TextEdit::singleline(&mut text).id_salt(("nome", id)).desired_width(ui.available_width() - 50.0)).changed() {
                    item.label = if text == label { String::new() } else { text };
                    dirty = true;
                }
                let c = hex(&item.color).unwrap_or(ACC);
                let mut rgb = [c.r(), c.g(), c.b()];
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    item.color = to_hex(rgb);
                    dirty = true;
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding.x = 8.0;
                let waiting = self.capturing.as_deref() == Some(id);
                let text = if waiting { "Aperte… (Esc apaga)" } else if item.key.is_empty() { "Definir atalho" } else { &item.key };
                if ui.button(text).clicked() {
                    self.capturing = Some(id.to_string());
                }
                if waiting {
                    let pressed = ui.input(|i| i.events.iter().find_map(|e| match e {
                        egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                        _ => None,
                    }));
                    if let Some((key, m)) = pressed {
                        if key == egui::Key::Escape {
                            item.key.clear();
                        } else if let Some(main) = key_name(key) {
                            item.key = [m.ctrl.then_some("Control"), m.alt.then_some("Alt"), m.shift.then_some("Shift"), Some(main.as_str())].into_iter().flatten().collect::<Vec<_>>().join("+");
                        }
                        self.capturing = None;
                        (dirty, keys_changed) = (true, true);
                    }
                }
                if ui.button("↑").clicked() {
                    mv = -1;
                }
                if ui.button("↓").clicked() {
                    mv = 1;
                }
                if ui.button(if item.hidden { "Mostrar" } else { "Ocultar" }).clicked() {
                    item.hidden = !item.hidden;
                    dirty = true;
                }
            });
        });
        if mv != 0 {
            let mut order = ids.to_vec();
            if let Some(i) = order.iter().position(|x| x == id) {
                let j = i as i32 + mv;
                if j >= 0 && (j as usize) < order.len() {
                    order.swap(i, j as usize);
                    cfg.order = order;
                    dirty = true;
                }
            }
        }
        st.hotkeys_dirty |= keys_changed;
        dirty
    }

    fn restart_camera(&self, st: &mut State) {
        st.camera_off();
        let o = &st.cfg.opts;
        st.camera = Some(camera::start(self.shared.clone(), o.camera.clone(), o.cam_res.clone(), o.cam_fps.clone()));
    }

    fn tab_tracking(&mut self, ui: &mut Ui, st: &mut State) {
        let mut dirty = false;
        card(ui, |ui| {
            title(ui, "Câmera");
            let cameras = st.cameras.clone();
            let shown = if cameras.contains(&st.cfg.opts.camera) { st.cfg.opts.camera.clone() } else { cameras.first().cloned().unwrap_or_else(|| "nenhuma câmera".into()) };
            let mut restart = false;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("camera").width(ui.available_width() - 44.0).selected_text(shown).truncate().show_ui(ui, |ui| {
                    for c in &cameras {
                        if ui.selectable_label(*c == st.cfg.opts.camera, c).clicked() {
                            st.cfg.opts.camera = c.clone();
                            (dirty, restart) = (true, true);
                        }
                    }
                });
                if ui.button("⟳").on_hover_text("Procurar câmeras de novo").clicked() {
                    list_cameras(&self.shared);
                }
            });
            let on = st.camera.is_some();
            let (start, calib) = pair(ui, (if on { "Desligar câmera" } else { "Ligar câmera" }, ACC), ("Calibrar", FIELD));
            if start {
                if on {
                    st.camera_off();
                } else {
                    self.restart_camera(st);
                }
            }
            if calib {
                if st.camera.is_none() {
                    st.say("Ligue a câmera primeiro.", 3.0);
                } else {
                    st.mapper.calibrate();
                    st.say("Olhe pra frente, parado…", 2.0);
                }
            }
            hint(ui, "Calibrar: olhe pra frente com o rosto relaxado e fique parado um instante.");
            ui.label(RichText::new("Qualidade").color(DIM).size(12.0));
            let res = combo(ui, "res", &mut st.cfg.opts.cam_res, &[("padrao", "Leve (640 × 480)"), ("720", "HD (1280 × 720)"), ("1080", "Full HD (1920 × 1080)"), ("max", "Máxima da câmera")]);
            ui.label(RichText::new("Quadros por segundo").color(DIM).size(12.0));
            let fps = combo(ui, "fps", &mut st.cfg.opts.cam_fps, &[("30", "30 fps"), ("60", "60 fps"), ("max", "Máximo da câmera")]);
            if res || fps {
                dirty = true;
                restart = on;
            }
            ok(ui, &st.cam_info);
            if st.camera.is_some() {
                ok(ui, &format!("Rastreio: {:.0} leituras por segundo · desenho: {:.0} fps", st.track_fps, st.render_fps));
            }
            if restart && st.camera.is_some() {
                self.restart_camera(st);
            }
            hint(ui, "Qualidade alta gasta mais do PC. Muitas câmeras só chegam a 60 fps em resolução menor.");
            dirty |= toggle(ui, "Mostrar minha câmera", &mut st.cfg.opts.show_cam);
        });
        card(ui, |ui| {
            title(ui, "Espelhamento");
            let m = st.cfg.opts.mirror;
            let (a, b) = pair(ui, ("Espelho", if m { ACC } else { FIELD }), ("Mesmo lado", if m { FIELD } else { ACC }));
            if a || b {
                st.cfg.opts.mirror = a;
                dirty = true;
            }
            hint(ui, "Espelho: você vira ou pisca pra esquerda e o boneco faz do lado esquerdo da tela.\nMesmo lado: o seu lado esquerdo é o lado esquerdo do personagem.");
        });
        card(ui, |ui| {
            title(ui, "Ossos do modelo");
            hint(ui, "Qualquer .bbmodel funciona. Se o boneco não se mexer como você quer, escolha aqui que grupo é cada coisa. Animações com os nomes do guia têm prioridade.");
            let Some(model) = st.current.as_ref().map(|c| c.model.clone()) else { return };
            let auto = resolve_rig(&model, &HashMap::new());
            let mut changed = false;
            let Some(cfg) = st.model_cfg() else { return };
            for (i, (slot, label)) in SLOTS.iter().enumerate() {
                ui.label(RichText::new(*label).color(DIM).size(12.0));
                let chosen = cfg.rig.get(*slot).cloned().unwrap_or_default();
                let auto_text = auto[i].map_or("Automático (não achei)".to_string(), |b| format!("Automático ({})", model.bones[b].name));
                let shown = match chosen.as_str() {
                    "" => auto_text.clone(),
                    "-" => "Nenhum".into(),
                    u => model.bones.iter().find(|b| b.uuid == u).map_or(auto_text.clone(), |b| b.name.clone()),
                };
                let mut new = chosen.clone();
                egui::ComboBox::from_id_salt(*slot).width(ui.available_width()).selected_text(shown).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(&mut new, String::new(), auto_text);
                    ui.selectable_value(&mut new, "-".into(), "Nenhum");
                    for b in model.bones.iter().filter(|b| !b.uuid.starts_with("__") && !b.name.is_empty()) {
                        ui.selectable_value(&mut new, b.uuid.clone(), &b.name);
                    }
                });
                if new != chosen {
                    cfg.rig.insert(slot.to_string(), new);
                    changed = true;
                }
            }
            if changed {
                st.rig = resolve_rig(&model, &cfg.rig);
                dirty = true;
            }
        });
        let pct = |v: f32| format!("{:.0}%", v * 100.0);
        card(ui, |ui| {
            title(ui, "Olhos · nível de rastreio");
            let o = &mut st.cfg.opts;
            if combo(ui, "nivel", &mut o.eye_level, &[("estavel", "Estável (olhos juntos, sem tremer)"), ("equilibrado", "Equilibrado (pisca cada olho)"), ("preciso", "Preciso (responde a tudo)"), ("meu", "Meu ajuste")]) {
                // níveis prontos para o olhar e a piscada
                if let Some((gain, dead, smooth, link)) = match o.eye_level.as_str() {
                    "estavel" => Some((0.75, 0.42, 0.82, true)),
                    "equilibrado" => Some((0.9, 0.28, 0.65, false)),
                    "preciso" => Some((1.15, 0.12, 0.35, false)),
                    _ => None,
                } {
                    (o.eye_gain, o.eye_dead, o.eye_smooth, o.link_eyes) = (gain, dead, smooth, link);
                }
                dirty = true;
            }
            dirty |= slider(ui, "Foco no olhar para a frente", &mut o.eye_focus, 0.0..=1.0, 0.05, pct);
            let mut eyes = false;
            eyes |= slider(ui, "Quanto a íris anda", &mut o.eye_gain, 0.2..=2.0, 0.05, pct);
            eyes |= slider(ui, "Zona parada no centro", &mut o.eye_dead, 0.0..=0.7, 0.01, pct);
            eyes |= slider(ui, "Suavização do olhar", &mut o.eye_smooth, 0.0..=0.92, 0.01, pct);
            if eyes {
                o.eye_level = "meu".into();
                dirty = true;
            }
            dirty |= slider(ui, "Compensar giro da cabeça", &mut o.head_comp, 0.0..=2.0, 0.05, pct);
            dirty |= toggle(ui, "Travar os olhos para a frente", &mut o.eye_lock);
            hint(ui, "Depois de mexer, clique em Calibrar olhando para onde você costuma olhar (a tela), não para a câmera.");
        });
        card(ui, |ui| {
            title(ui, "Movimento");
            let o = &mut st.cfg.opts;
            dirty |= toggle(ui, "Cabeça e corpo seguem o rosto", &mut o.head_bones);
            if toggle(ui, "Mover os dois olhos juntos", &mut o.link_eyes) {
                o.eye_level = "meu".into();
                dirty = true;
            }
            dirty |= toggle(ui, "Inverter a íris (esquerda ↔ direita)", &mut o.invert_eye_x);
            dirty |= toggle(ui, "Inverter a íris (cima ↔ baixo)", &mut o.invert_eye_y);
            dirty |= toggle(ui, "Trocar o olho esquerdo com o direito", &mut o.swap_eyes);
            dirty |= toggle(ui, "Piscar sozinho sem câmera", &mut o.auto_blink);
            dirty |= slider(ui, "Movimento da cabeça", &mut o.head_gain, 0.0..=2.5, 0.05, pct);
            dirty |= slider(ui, "Corpo acompanha", &mut o.body_follow, 0.0..=1.0, 0.05, pct);
            dirty |= slider(ui, "Boca", &mut o.mouth_gain, 0.3..=2.5, 0.05, pct);
            dirty |= slider(ui, "Boca: abrir só a partir de", &mut o.mouth_gate, 0.02..=0.4, 0.01, pct);
            dirty |= slider(ui, "Boca para os lados", &mut o.mouth_move, 0.0..=2.0, 0.05, pct);
            dirty |= toggle(ui, "Inverter a boca (esquerda ↔ direita)", &mut o.invert_mouth_x);
            dirty |= slider(ui, "Piscada", &mut o.blink_gain, 0.5..=2.0, 0.05, pct);
            dirty |= slider(ui, "Suavização", &mut o.smooth, 0.0..=0.9, 0.05, pct);
            if let Some(cfg) = st.model_cfg() {
                let m = &mut cfg.mouth;
                dirty |= slider(ui, "Posição da boca: lado", &mut m.x, -3.0..=3.0, 0.1, |v| format!("{v:.1}"));
                dirty |= slider(ui, "Posição da boca: altura", &mut m.y, -3.0..=3.0, 0.1, |v| format!("{v:.1}"));
            }
        });
        card(ui, |ui| {
            title(ui, "Microfone");
            let mut mic = st.cfg.opts.mic;
            if toggle(ui, "Boca pelo microfone", &mut mic) {
                st.cfg.opts.mic = mic;
                st.set_mic(mic);
                dirty = true;
            }
            let o = &mut st.cfg.opts;
            dirty |= slider(ui, "Ganho", &mut o.mic_gain, 0.2..=4.0, 0.1, pct);
            dirty |= slider(ui, "Ignorar ruído", &mut o.mic_gate, 0.0..=0.1, 0.002, |v| format!("{:.0}", v * 1000.0));
        });
        if dirty {
            st.changed();
        }
    }

    fn tab_scene(&mut self, ui: &mut Ui, st: &mut State) {
        let pct = |v: f32| format!("{:.0}%", v * 100.0);
        self.scene_card(ui, st);
        self.camera_card(ui, st);
        let mut dirty = false;
        card(ui, |ui| {
            title(ui, "Enquadramento");
            let Some(cfg) = st.model_cfg() else { return hint(ui, "Abra um modelo primeiro.") };
            let v = &mut cfg.view;
            dirty |= slider(ui, "Zoom", &mut v.zoom, 0.4..=4.0, 0.02, pct);
            dirty |= slider(ui, "Posição horizontal", &mut v.x, -30.0..=30.0, 0.5, |v| format!("{v:.1}"));
            dirty |= slider(ui, "Posição vertical", &mut v.y, -30.0..=30.0, 0.5, |v| format!("{v:.1}"));
            dirty |= slider(ui, "Girar o personagem", &mut v.angle, -180.0..=180.0, 1.0, |v| format!("{v:.0}°"));
            if button(ui, "Centralizar", ui.available_width(), FIELD).clicked() {
                *v = Default::default();
                dirty = true;
            }
            hint(ui, "No palco: botão esquerdo arrasta, botão direito gira, roda do mouse dá zoom.");
        });
        card(ui, |ui| {
            title(ui, "Fundo");
            let o = &mut st.cfg.opts;
            dirty |= combo(ui, "fundo", &mut o.bg, &[("#14131c", "Escuro"), ("#00ff00", "Verde (chroma key)"), ("#ff00ff", "Magenta (chroma key)"), ("custom", "Cor escolhida")]);
            ui.horizontal(|ui| {
                ui.label("Cor escolhida");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let c = hex(&o.bg_color).unwrap_or(ACC);
                    let mut rgb = [c.r(), c.g(), c.b()];
                    if ui.color_edit_button_srgb(&mut rgb).changed() {
                        o.bg_color = to_hex(rgb);
                        dirty = true;
                    }
                });
            });
            dirty |= toggle(ui, "Janela sempre por cima", &mut o.on_top);
        });
        card(ui, |ui| {
            title(ui, "Spout2 · fundo transparente no OBS");
            if !cfg!(windows) {
                return hint(ui, "O Spout2 só existe no Windows.");
            }
            let o = &mut st.cfg.opts;
            dirty |= toggle(ui, "Enviar por Spout2", &mut o.spout);
            dirty |= combo(ui, "spout", &mut o.spout_size, &[("1080x1080", "1080 × 1080"), ("720x720", "720 × 720"), ("1280x720", "1280 × 720"), ("1920x1080", "1920 × 1080")]);
            hint(ui, "No OBS (com o plugin obs-spout2): Fontes → + → Spout2 Capture → remetente BlockTuber → em “Composite mode” escolha Premultiplied Alpha.");
            ok(ui, &st.spout_status);
        });
        card(ui, |ui| {
            title(ui, "Pasta das configurações");
            hint(ui, "Onde ficam suas preferências, calibração, atalhos e cores dos botões.");
            ui.label(RichText::new(config::dir().0.display().to_string()).color(DIM).size(12.0));
            if button(ui, "Escolher…", ui.available_width(), FIELD).clicked() {
                st.say("\u{1}pasta", 0.0);
            }
        });
        if dirty {
            st.changed();
        }
    }

    fn tab_room(&mut self, ui: &mut Ui, st: &mut State) {
        let pct = |v: f32| format!("{:.0}%", v * 100.0);
        if !st.room.active() {
            let mut start = None;
            card(ui, |ui| {
                title(ui, "Entrar com um link");
                field(ui, "Cole o convite", &mut self.pasted, "https://…", 600);
                if button(ui, "Abrir convite", ui.available_width(), FIELD).clicked() {
                    match Invite::parse(&self.pasted) {
                        Some(i) => {
                            self.invite = Some(i);
                            self.pasted.clear();
                        }
                        None => st.say("Esse link não é um convite do BlockTuber.", 4.0),
                    }
                }
            });
            card(ui, |ui| {
                title(ui, "Usar junto com amigos");
                let mut name = st.cfg.opts.player_name.clone();
                field(ui, "Seu nome", &mut name, "Como os outros vão ver você", 24);
                if name != st.cfg.opts.player_name {
                    st.cfg.opts.player_name = name;
                    st.changed();
                }
                field(ui, "Nome da sala (só para entrar; ao criar, o app gera)", &mut self.room_name, "Ex.: K7MP-X2QA", 9);
                field(ui, "Senha da sala", &mut self.room_password, "Ao criar, deixe vazio: o app gera uma forte", 40);
                let o = &mut st.cfg.opts;
                if slider(ui, "Máximo de pessoas na sala que você criar", &mut o.room_max, 2.0..=MAX_PEOPLE as f32, 1.0, |v| format!("{v:.0}")) {
                    st.changed();
                }
                if st.room.connecting {
                    ok(ui, "Conectando…");
                    if button(ui, "Cancelar", ui.available_width(), FIELD).clicked() {
                        st.room.leave();
                    }
                } else {
                    let (host, join) = pair(ui, ("Criar sala", ACC), ("Entrar", FIELD));
                    if (host || join) && st.current.is_none() {
                        st.say("Abra um modelo antes.", 4.0);
                    } else if host || join {
                        start = Some(join);
                    }
                }
                hint(ui, "Funciona pela internet. Quem está na sala recebe uma cópia do seu modelo, então chame só quem você confia. Tudo passa cifrado por um servidor público de retransmissão: ninguém vê o seu IP.");
            });
            if let Some(join) = start {
                st.say(if join { "Entrando na sala…" } else { "Criando a sala…" }, 30.0);
                // a sala pega o mesmo cadeado: começa fora dele
                st.pending_room = Some((join.then(|| self.room_name.clone()), st.cfg.opts.player_name.clone(), self.room_password.clone()));
            }
            return;
        }
        card(ui, |ui| {
            let mut leave = false;
            ui.horizontal(|ui| {
                title(ui, "Sala");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| leave = ui.button("Sair").clicked());
            });
            if leave {
                st.room.leave();
                st.say("Você saiu da sala.", 3.0);
                return;
            }
            let code = format!("{}-{}", st.room.code.get(..4).unwrap_or(""), st.room.code.get(4..).unwrap_or(""));
            let mut c = code.clone();
            field(ui, "Nome da sala", &mut c, "", 9);
            let mut p = st.room.password.clone();
            field(ui, "Senha", &mut p, "", 40);
            if st.room.host {
                if button(ui, "Copiar link de convite", ui.available_width(), ACC).clicked() {
                    let host = st.room.members.get("host").map(|m| m.name.clone()).unwrap_or_default();
                    let invite = Invite { code: st.room.code.clone(), password: st.room.password.clone(), host };
                    ui.ctx().copy_text(invite.link());
                    st.say("Link copiado. Quem tiver o link entra sem senha.", 4.0);
                }
                let mut max = st.room.max as f32;
                let now = st.room.members.len();
                if slider(ui, &format!("Máximo de pessoas ({now} na sala)"), &mut max, 2.0..=MAX_PEOPLE as f32, 1.0, |v| format!("{v:.0}")) {
                    st.room.max = max as usize;
                    st.cfg.opts.room_max = max;
                    st.changed();
                }
            }
            ui.label(RichText::new("Quem pode mover").color(DIM).size(12.0));
            ui.add_enabled_ui(st.room.host, |ui| {
                let mut rule = st.room.rule.clone();
                if combo(ui, "regra", &mut rule, &RULES) {
                    st.room.rule = rule.clone();
                    st.room.send(Command::Rule(rule));
                }
            });
            if st.room.host && button(ui, "Organizar lado a lado", ui.available_width(), FIELD).clicked() {
                st.room.send(Command::Arrange);
            }
            hint(ui, "No palco: arraste um boneco para mover, roda do mouse muda o tamanho, botão direito gira.");
        });
        let order: Vec<String> = st.room.order.iter().rev().cloned().collect();
        for (i, id) in order.iter().enumerate() {
            let can = st.room.can_edit(id);
            let Some(m) = st.room.members.get(id) else { continue };
            let mut l = m.layout;
            let who = format!("{}{}{}{}", m.name, if *id == st.room.me { " (você)" } else { "" }, if id == "host" { " · host" } else { "" }, if m.model.is_none() { " · enviando modelo…" } else { "" });
            card(ui, |ui| {
                title(ui, &who);
                ui.add_enabled_ui(can, |ui| {
                    let mut changed = slider(ui, "Tamanho", &mut l.scale, 0.15..=3.0, 0.01, pct);
                    changed |= slider(ui, "Giro", &mut l.angle, -180.0..=180.0, 1.0, |v| format!("{v:.0}°"));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().button_padding.x = 7.0;
                        if ui.add_enabled(i > 0, egui::Button::new("↑ Frente")).clicked() {
                            st.room.send(Command::Layer(id.clone(), 1));
                        }
                        if ui.add_enabled(i + 1 < order.len(), egui::Button::new("↓ Trás")).clicked() {
                            st.room.send(Command::Layer(id.clone(), -1));
                        }
                        if ui.button(if l.hidden { "Mostrar" } else { "Ocultar" }).clicked() {
                            l.hidden = !l.hidden;
                            changed = true;
                        }
                        if st.room.host && id != "host" && ui.button("Remover").clicked() {
                            st.room.send(Command::Kick(id.clone()));
                        }
                    });
                    if changed && can {
                        st.room.edit(id, l);
                    }
                });
            });
        }
    }
}

impl App {
    /// "Sala de Fulano", com o botão Entrar.
    fn invite_window(&mut self, ctx: &egui::Context) {
        let Some(invite) = self.invite.clone() else { return };
        let shared = self.shared.clone();
        let mut st = shared.lock();
        let (mut join, mut close) = (false, false);
        egui::Window::new("Convite").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
            ui.set_width(300.0);
            let who = if invite.host.is_empty() { "um amigo" } else { &invite.host };
            ui.label(RichText::new(format!("Sala de {who}")).size(19.0).strong());
            hint(ui, &format!("{}-{}", &invite.code[..4], &invite.code[4..]));
            if st.room.active() {
                hint(ui, "Você vai sair da sala em que está.");
            }
            field(ui, "Seu nome", &mut st.cfg.opts.player_name, "Como os outros vão ver você", 24);
            let (a, b) = pair(ui, ("Entrar", ACC), ("Agora não", FIELD));
            (join, close) = (a, b);
        });
        if join && st.current.is_none() {
            st.say("Abra um modelo antes.", 4.0);
            join = false;
        }
        if join {
            st.changed();
            st.say("Entrando na sala…", 30.0);
            let name = st.cfg.opts.player_name.clone();
            drop(st);
            Room::start(&self.shared, Some(invite.code), name, invite.password);
            self.tab = Tab::Room;
        }
        if join || close {
            self.invite = None;
        }
    }
}

/// Em outra thread: procurar câmeras mexe com o sistema e não pode travar a janela.
fn list_cameras(shared: &Shared) {
    let s = shared.clone();
    std::thread::spawn(move || {
        let names: Vec<String> = camera::list().into_iter().map(|c| c.0).collect();
        s.lock().cameras = names;
    });
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let shared = self.shared.clone();
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        let typing = ctx.wants_keyboard_input();
        if self.capturing.is_none() && !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
            self.clean = !self.clean;
        }
        // o link pode chegar a qualquer momento, de outra cópia do app
        ctx.request_repaint_after(std::time::Duration::from_millis(700));
        if let Some(i) = crate::invite::take_pending() {
            self.invite = Some(i);
        }
        let (mut dialog, on_top, pending);
        {
            let mut st = shared.lock();
            if let Some(p) = dropped {
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bbmodel")) {
                    st.load_file(&p);
                } else if config::is_image(&p) {
                    if let Some(id) = st.add_image(&p) {
                        self.selected = Some(id);
                        self.tab = Tab::Scene;
                    }
                }
            }
            if !self.clean {
                egui::SidePanel::right("painel").exact_width(356.0).resizable(false).frame(egui::Frame::new().fill(PANEL)).show(ctx, |ui| {
                    self.panel(ui, &mut st);
                });
            }
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ctx, |ui| self.stage(ui, &mut st));
            if st.hotkeys_dirty && self.capturing.is_none() {
                self.register_hotkeys(&mut st);
            }
            // pedidos de janelas do sistema: abertas só depois de soltar o cadeado
            dialog = st.msg.as_ref().and_then(|m| m.0.strip_prefix('\u{1}').map(str::to_string));
            if dialog.is_some() {
                st.msg = None;
            }
            on_top = st.cfg.opts.on_top;
            pending = st.pending_room.take();
        }
        self.invite_window(ctx);
        if let Some((code, name, password)) = pending {
            Room::start(&self.shared, code, name, password);
        }
        if on_top != self.applied_top {
            self.applied_top = on_top;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal }));
        }
        match dialog.take().as_deref() {
            Some("abrir") => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Modelo do Blockbench", &["bbmodel"]).pick_file() {
                    self.shared.lock().load_file(&p);
                    self.models = config::list_models();
                }
            }
            Some("imagem") => {
                if let Some(files) = rfd::FileDialog::new().add_filter("Imagem", &["png", "jpg", "jpeg", "webp", "gif", "bmp"]).pick_files() {
                    let mut st = self.shared.lock();
                    for p in files {
                        if let Some(id) = st.add_image(&p) {
                            self.selected = Some(id);
                        }
                    }
                }
            }
            Some("pasta") => {
                self.shared.lock().flush(true);
                if let Some(dir) = rfd::FileDialog::new().set_title("Pasta para as configurações do BlockTuber").set_directory(config::dir().0).pick_folder() {
                    let result = config::set_dir(&dir);
                    let mut st = self.shared.lock();
                    match result {
                        Ok(true) => {
                            st.cfg = config::load();
                            st.hotkeys_dirty = true;
                            st.say("Usando as configurações que já estavam na pasta.", 6.0);
                        }
                        Ok(false) => st.say("Configurações salvas na pasta escolhida.", 6.0),
                        Err(e) => st.say(&format!("Não consegui usar essa pasta: {e}"), 9.0),
                    }
                }
            }
            _ => {}
        }
        // o motor pede o redesenho a 60 fps; aqui só um pulso de reserva
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    fn on_exit(&mut self) {
        let mut st = self.shared.lock();
        st.room.leave();
        st.camera_off();
        st.changed();
        st.flush(true);
        drop(st);
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
}
