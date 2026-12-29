//! Câmera virtual "BlockTuber": usa o filtro DirectShow do Unity Capture (MIT, ver assets/camera).
//! Fora do Windows não existe.
use crate::spout::Frame;
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(windows)]
#[path = "vcam_win.rs"]
mod win;

/// A câmera não tem transparência: junta o quadro (BGRA pré-multiplicado, de cima para baixo)
/// com a cor do fundo e entrega RGBA de baixo para cima, que é o que o filtro espera.
pub fn convert(f: &Frame, bg: [u8; 3], out: &mut Vec<u8>) {
    let (w, h, stride) = (f.width as usize, f.height as usize, f.stride as usize);
    out.resize(w * h * 4, 0);
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let src = &f.pixels[(h - 1 - y) * stride..][..w * 4];
        for (d, s) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let rest = 255 - s[3] as u16;
            let mix = |c: u8, b: u8| (c as u16 + (b as u16 * rest + 127) / 255).min(255) as u8;
            d.copy_from_slice(&[mix(s[2], bg[0]), mix(s[1], bg[1]), mix(s[0], bg[2]), 255]);
        }
    }
}

pub struct VirtualCam {
    tx: SyncSender<(Frame, [u8; 3])>,
    pub status: Arc<Mutex<String>>,
}

impl VirtualCam {
    pub fn new() -> VirtualCam {
        let (tx, rx) = sync_channel::<(Frame, [u8; 3])>(1);
        let status = Arc::new(Mutex::new(String::new()));
        let report = status.clone();
        std::thread::spawn(move || {
            #[cfg(windows)]
            let mut sender: Option<win::Sender> = None;
            let mut buffer = Vec::new();
            loop {
                match rx.recv_timeout(Duration::from_millis(700)) {
                    Ok((f, bg)) => {
                        convert(&f, bg, &mut buffer);
                        #[cfg(windows)]
                        let text = {
                            let s = sender.get_or_insert_with(win::Sender::default);
                            if !s.connect() {
                                "pronta: escolha a câmera BlockTuber no outro app".into()
                            } else if s.send(f.width, f.height, &buffer) {
                                format!("transmitindo {}×{}", f.width, f.height)
                            } else {
                                "quadro grande demais para a câmera".to_string()
                            }
                        };
                        #[cfg(not(windows))]
                        let text = String::new();
                        *report.lock().unwrap() = text;
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        #[cfg(windows)]
                        {
                            sender = None;
                        }
                        report.lock().unwrap().clear();
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        VirtualCam { tx, status }
    }

    /// Se o quadro anterior ainda não saiu, este é descartado.
    pub fn frame(&self, f: Frame, bg: [u8; 3]) {
        let _ = self.tx.try_send((f, bg));
    }
}

#[cfg(windows)]
pub use win::{install, installed, uninstall};
#[cfg(not(windows))]
pub fn installed() -> bool {
    false
}
#[cfg(not(windows))]
pub fn install() -> Result<(), String> {
    Err("A câmera virtual só existe no Windows.".into())
}
#[cfg(not(windows))]
pub fn uninstall() -> Result<(), String> {
    install()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverte_as_linhas_troca_as_cores_e_aplica_o_fundo() {
        // em cima: azul opaco (BGRA); embaixo: transparente. 4 bytes de sobra em cada linha.
        let f = Frame { width: 1, height: 2, stride: 8, pixels: vec![255, 0, 0, 255, 9, 9, 9, 9, 0, 0, 0, 0, 9, 9, 9, 9] };
        let mut out = vec![];
        convert(&f, [10, 200, 30], &mut out);
        assert_eq!(out, vec![10, 200, 30, 255, 0, 0, 255, 255]);
    }
}

/// precisa de um programa recebendo (o filtro da câmera ou um simulador)
#[cfg(all(test, windows))]
#[test]
#[ignore]
fn envia_para_a_camera() {
    let cam = VirtualCam::new();
    // em cima vermelho, embaixo azul (BGRA)
    let mut pixels = [0u8, 0, 255, 255].repeat(64 * 32);
    pixels.extend([255u8, 0, 0, 255].repeat(64 * 32));
    for _ in 0..200 {
        cam.frame(Frame { width: 64, height: 64, stride: 256, pixels: pixels.clone() }, [0; 3]);
        std::thread::sleep(Duration::from_millis(33));
    }
    println!("status: {}", cam.status.lock().unwrap());
}

#[cfg(all(test, windows))]
mod install_test {
    /// Instala de verdade (pede administrador). Rode à mão.
    #[test]
    #[ignore]
    fn instala_a_camera() {
        assert!(!super::installed(), "já estava instalada");
        super::install().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(15));
        assert!(super::installed());
    }
}
