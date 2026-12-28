//! Volume do microfone, para mexer a boca.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

pub struct Mic {
    /// volume (RMS) atual, guardado como bits de f32
    level: Arc<AtomicU32>,
    _stop: Sender<()>,
}

impl Mic {
    pub fn start() -> Result<Mic, String> {
        let level = Arc::new(AtomicU32::new(0));
        let out = level.clone();
        let (stop, stopped) = channel::<()>();
        let (ready, started) = channel::<Result<(), String>>();
        // o fluxo de áudio precisa viver na thread que o criou
        std::thread::spawn(move || {
            let run = || -> Result<cpal::Stream, String> {
                let device = cpal::default_host().default_input_device().ok_or("nenhum microfone")?;
                let config = device.default_input_config().map_err(|e| e.to_string())?;
                let fail = |_| {};
                fn rms(out: &AtomicU32, data: impl ExactSizeIterator<Item = f32>) {
                    let n = data.len().max(1) as f32;
                    let v = (data.map(|x| x * x).sum::<f32>() / n).sqrt();
                    out.store(v.to_bits(), Ordering::Relaxed);
                }
                let c = config.config();
                let stream = match config.sample_format() {
                    cpal::SampleFormat::F32 => device.build_input_stream(&c, move |d: &[f32], _| rms(&out, d.iter().copied()), fail, None),
                    cpal::SampleFormat::I16 => device.build_input_stream(&c, move |d: &[i16], _| rms(&out, d.iter().map(|&x| x as f32 / 32768.0)), fail, None),
                    cpal::SampleFormat::I32 => device.build_input_stream(&c, move |d: &[i32], _| rms(&out, d.iter().map(|&x| x as f32 / 2147483648.0)), fail, None),
                    cpal::SampleFormat::U16 => device.build_input_stream(&c, move |d: &[u16], _| rms(&out, d.iter().map(|&x| (x as f32 - 32768.0) / 32768.0)), fail, None),
                    other => return Err(format!("formato de áudio não suportado ({other})")),
                }
                .map_err(|e| e.to_string())?;
                stream.play().map_err(|e| e.to_string())?;
                Ok(stream)
            };
            match run() {
                Ok(stream) => {
                    let _ = ready.send(Ok(()));
                    let _ = stopped.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            }
        });
        started.recv().map_err(|_| "o microfone não respondeu".to_string())??;
        Ok(Mic { level, _stop: stop })
    }

    pub fn mouth(&self, gate: f32, gain: f32) -> f32 {
        ((f32::from_bits(self.level.load(Ordering::Relaxed)) - gate) * 9.0 * gain).clamp(0.0, 1.0)
    }
}
