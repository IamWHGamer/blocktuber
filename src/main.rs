//! BlockTuber 2: tudo em Rust. Rastreio do rosto, desenho na placa, Spout2, atalhos e sala.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod camera;
mod compose;
mod config;
mod engine;
mod face;
mod invite;
mod mic;
mod model;
mod puppet;
mod render;
mod room;
mod scene;
mod spout;
mod state;
mod track;
mod ui;
mod vcam;

use eframe::egui;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Só uma cópia aberta: a segunda traz a primeira para a frente.
#[cfg(windows)]
fn already_open() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE};
    unsafe {
        // o cadeado fica aberto até o programa fechar
        let _ = CreateMutexW(None, false, w!("BlockTuber_instancia_unica"));
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
        if let Ok(window) = FindWindowW(None, w!("BlockTuber")) {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
    }
    true
}
#[cfg(not(windows))]
fn already_open() -> bool {
    false
}

fn main() -> eframe::Result {
    if already_open() {
        if let Some(link) = invite::from_args() {
            invite::leave_for_running_app(&link);
        }
        return Ok(());
    }
    config::seed_models();
    invite::register_scheme();
    if let Some(link) = invite::from_args() {
        invite::leave_for_running_app(&link);
    }
    let icon = image::load_from_memory(include_bytes!("../assets/icon.png")).ok().map(|i| {
        let i = i.to_rgba8();
        egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }
    });
    let mut viewport = egui::ViewportBuilder::default().with_title("BlockTuber").with_inner_size([1280.0, 780.0]).with_min_inner_size([900.0, 560.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, renderer: eframe::Renderer::Wgpu, ..Default::default() };
    eframe::run_native(
        "BlockTuber",
        options,
        Box::new(|cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            ui::theme(&cc.egui_ctx);
            let render = cc.wgpu_render_state.clone().ok_or("sem placa de vídeo compatível")?;
            let shared = state::State::shared();
            {
                let mut st = shared.lock();
                let list = config::list_models();
                let last = std::path::PathBuf::from(&st.cfg.last);
                let first = if last.is_file() { Some(last) } else { list.iter().find(|p| p.to_string_lossy().to_lowercase().contains("remi")).or(list.first()).cloned() };
                if let Some(p) = first {
                    st.load_file(&p);
                }
            }
            let keymap: Arc<Mutex<HashMap<u32, String>>> = Default::default();
            // atalhos valem com o app em segundo plano
            let (s, k) = (shared.clone(), keymap.clone());
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state == HotKeyState::Pressed {
                    let action = k.lock().unwrap().get(&e.id).cloned();
                    if let Some(a) = action {
                        s.lock().activate(&a);
                    }
                }
            }));
            let link: Arc<Mutex<engine::Link>> = Default::default();
            engine::start(shared.clone(), link.clone(), cc.egui_ctx.clone(), render.device.clone(), render.queue.clone());
            Ok(Box::new(ui::App::new(shared, link, render, keymap)))
        }),
    )
}
