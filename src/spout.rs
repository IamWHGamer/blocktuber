//! Thread do Spout: recebe quadros prontos e publica. Fora do Windows não existe Spout.
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(windows)]
#[path = "spout_win.rs"]
mod win;

/// BGRA com alfa pré-multiplicado, de cima para baixo, `stride` bytes por linha.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixels: Vec<u8>,
}

pub struct Spout {
    tx: SyncSender<Frame>,
    pub status: Arc<Mutex<String>>,
}

impl Spout {
    pub fn new() -> Spout {
        let (tx, rx) = sync_channel::<Frame>(1);
        let status = Arc::new(Mutex::new(String::new()));
        let report = status.clone();
        std::thread::spawn(move || {
            #[cfg(windows)]
            let mut sender: Option<win::Sender> = None;
            let (mut count, mut since) = (0u32, std::time::Instant::now());
            loop {
                match rx.recv_timeout(Duration::from_millis(700)) {
                    Ok(f) => {
                        #[cfg(windows)]
                        {
                            let result = (|| {
                                if sender.as_ref().is_none_or(|s| s.width != f.width || s.height != f.height) {
                                    sender = None; // fecha o anterior antes de anunciar o novo
                                    sender = Some(win::Sender::new(f.width, f.height)?);
                                }
                                sender.as_mut().unwrap().send(&f)
                            })();
                            if let Err(e) = result {
                                *report.lock().unwrap() = e;
                                (count, since) = (0, std::time::Instant::now());
                                continue;
                            }
                        }
                        count += 1;
                        let secs = since.elapsed().as_secs_f32();
                        if secs >= 1.0 {
                            *report.lock().unwrap() = format!("enviando {}×{} a {:.0} fps como \"BlockTuber\"", f.width, f.height, count as f32 / secs);
                            (count, since) = (0, std::time::Instant::now());
                        }
                    }
                    // desligado: some da lista do OBS
                    Err(RecvTimeoutError::Timeout) => {
                        #[cfg(windows)]
                        {
                            sender = None;
                        }
                        report.lock().unwrap().clear();
                        (count, since) = (0, std::time::Instant::now());
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Spout { tx, status }
    }

    /// Se o quadro anterior ainda não saiu, este é descartado.
    pub fn frame(&self, f: Frame) {
        let _ = self.tx.try_send(f);
    }
}
