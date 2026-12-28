//! Câmera e rastreio em threads próprias: nada disso segura o desenho do boneco.
use crate::face::{Image, Tracker};
use crate::state::Shared;
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, TrySendError};
use std::sync::Arc;

/// Imagem RGB pronta (para a prévia e para o rastreio).
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// (nome, índice) das câmeras ligadas.
pub fn list() -> Vec<(String, CameraIndex)> {
    nokhwa::query(ApiBackend::Auto).map(|l| l.into_iter().map(|c| (c.human_name(), c.index().clone())).collect()).unwrap_or_default()
}

#[derive(Clone)]
pub struct Camera {
    stop: Arc<AtomicBool>,
}

impl Camera {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn wanted(res: &str, fps: &str) -> RequestedFormatType {
    let (w, h) = match res {
        "720" => (1280, 720),
        "1080" => (1920, 1080),
        "max" => return RequestedFormatType::AbsoluteHighestResolution,
        _ => (640, 480),
    };
    let fps = if fps == "max" { 120 } else { fps.parse().unwrap_or(30) };
    RequestedFormatType::Closest(CameraFormat::new(Resolution::new(w, h), FrameFormat::MJPEG, fps))
}

fn open(index: CameraIndex, res: &str, fps: &str) -> Result<nokhwa::Camera, String> {
    let mut last = String::new();
    // primeiro o que foi pedido; se a câmera não tiver, o que ela oferecer
    for t in [wanted(res, fps), RequestedFormatType::AbsoluteHighestFrameRate, RequestedFormatType::None] {
        match nokhwa::Camera::new(index.clone(), RequestedFormat::new::<RgbFormat>(t)).and_then(|mut c| c.open_stream().map(|_| c)) {
            Ok(c) => return Ok(c),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

fn yuv(y: u8, u: u8, v: u8) -> [u8; 3] {
    let (c, d, e) = ((y as i32 - 16) * 298, u as i32 - 128, v as i32 - 128);
    [((c + 409 * e + 128) >> 8).clamp(0, 255) as u8, ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8, ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8]
}

/// Decodifica o quadro cru. Imagens grandes saem reduzidas pela metade, um terço... (o rastreio não precisa de mais).
fn decode(format: FrameFormat, w: usize, h: usize, data: &[u8]) -> Option<Picture> {
    let step = w.max(h).div_ceil(960).max(1);
    let (ow, oh) = (w / step, h / step);
    let mut rgb = Vec::with_capacity(ow * oh * 3);
    match format {
        FrameFormat::MJPEG => {
            let mut dec = zune_jpeg::JpegDecoder::new(data);
            let full = dec.decode().ok()?;
            let info = dec.info()?;
            let (w, h) = (info.width as usize, info.height as usize);
            if full.len() < w * h * 3 {
                return None;
            }
            let step = w.max(h).div_ceil(960).max(1);
            if step == 1 {
                return Some(Picture { w, h, rgb: full });
            }
            let (ow, oh) = (w / step, h / step);
            let mut out = Vec::with_capacity(ow * oh * 3);
            for y in 0..oh {
                for x in 0..ow {
                    let i = (y * step * w + x * step) * 3;
                    out.extend_from_slice(&full[i..i + 3]);
                }
            }
            return Some(Picture { w: ow, h: oh, rgb: out });
        }
        FrameFormat::YUYV => {
            if data.len() < w * h * 2 {
                return None;
            }
            for y in 0..oh {
                for x in 0..ow {
                    let sx = x * step;
                    let i = (y * step * w + (sx & !1)) * 2;
                    rgb.extend_from_slice(&yuv(data[i + (sx & 1) * 2], data[i + 1], data[i + 3]));
                }
            }
        }
        FrameFormat::NV12 => {
            if data.len() < w * h * 3 / 2 {
                return None;
            }
            for y in 0..oh {
                for x in 0..ow {
                    let (sx, sy) = (x * step, y * step);
                    let c = w * h + sy / 2 * w + (sx & !1);
                    rgb.extend_from_slice(&yuv(data[sy * w + sx], data[c], data[c + 1]));
                }
            }
        }
        FrameFormat::RAWRGB | FrameFormat::RAWBGR => {
            if data.len() < w * h * 3 {
                return None;
            }
            let bgr = format == FrameFormat::RAWBGR;
            for y in 0..oh {
                for x in 0..ow {
                    let i = (y * step * w + x * step) * 3;
                    let p = &data[i..i + 3];
                    // o Windows entrega o BGR de baixo para cima
                    let p = if bgr { let j = ((h - 1 - y * step) * w + x * step) * 3; [data[j + 2], data[j + 1], data[j]] } else { [p[0], p[1], p[2]] };
                    rgb.extend_from_slice(&p);
                }
            }
        }
        FrameFormat::GRAY => {
            if data.len() < w * h {
                return None;
            }
            for y in 0..oh {
                for x in 0..ow {
                    rgb.extend_from_slice(&[data[y * step * w + x * step]; 3]);
                }
            }
        }
    }
    Some(Picture { w: ow, h: oh, rgb })
}

pub fn start(shared: Shared, name: String, res: String, fps: String) -> Camera {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let (tx, rx) = sync_channel::<Arc<Picture>>(1);

    // rastreio: sempre no quadro mais novo; se ainda está ocupado, o quadro é pulado
    let s = shared.clone();
    let f = flag.clone();
    std::thread::spawn(move || {
        let mut tracker = match Tracker::new() {
            Ok(t) => t,
            Err(e) => return s.lock().say(&format!("Rastreio não iniciou: {e}"), 9.0),
        };
        let (mut count, mut since) = (0u32, std::time::Instant::now());
        while let Ok(p) = rx.recv() {
            if f.load(Ordering::Relaxed) {
                break;
            }
            let face = tracker.process(&Image { w: p.w, h: p.h, rgb: &p.rgb }).ok().flatten();
            count += 1;
            let mut st = s.lock();
            if let Some(face) = face {
                st.mapper.push(face);
            }
            let secs = since.elapsed().as_secs_f32();
            if secs >= 1.0 {
                st.track_fps = count as f32 / secs;
                (count, since) = (0, std::time::Instant::now());
            }
        }
    });

    std::thread::spawn(move || {
        let index = list().into_iter().find(|c| c.0 == name).map_or(CameraIndex::Index(0), |c| c.1);
        let mut cam = match open(index, &res, &fps) {
            Ok(c) => c,
            Err(e) => {
                let mut st = shared.lock();
                st.say(&format!("Não consegui ligar a câmera: {e}"), 9.0);
                st.camera_off();
                return;
            }
        };
        let format = cam.camera_format();
        {
            let mut st = shared.lock();
            st.cam_info = format!("Câmera em {} × {}, {} fps", format.resolution().width(), format.resolution().height(), format.frame_rate());
        }
        let mut errors = 0;
        while !flag.load(Ordering::Relaxed) {
            let frame = match cam.frame() {
                Ok(f) => f,
                Err(e) => {
                    errors += 1;
                    if errors > 30 {
                        let mut st = shared.lock();
                        st.say(&format!("A câmera parou: {e}"), 9.0);
                        st.camera_off();
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    continue;
                }
            };
            errors = 0;
            let size = frame.resolution();
            let Some(p) = decode(frame.source_frame_format(), size.width() as usize, size.height() as usize, frame.buffer()) else { continue };
            let p = Arc::new(p);
            shared.lock().picture = Some(p.clone());
            if let Err(TrySendError::Disconnected(_)) = tx.try_send(p) {
                break;
            }
        }
        let _ = cam.stop_stream();
    });
    Camera { stop }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatos_de_camera() {
        // um quadro 4x2 de cada formato, tudo vermelho
        let near = |p: &Picture| p.rgb.chunks(3).all(|c| c[0] > 230 && c[1] < 30 && c[2] < 30);
        let yuyv = [82u8, 90, 82, 240].repeat(4);
        assert!(near(&decode(FrameFormat::YUYV, 4, 2, &yuyv).unwrap()));
        let mut nv12 = vec![82u8; 8];
        nv12.extend([90, 240, 90, 240]);
        assert!(near(&decode(FrameFormat::NV12, 4, 2, &nv12).unwrap()));
        assert!(near(&decode(FrameFormat::RAWRGB, 4, 2, &[255, 0, 0].repeat(8)).unwrap()));
        assert!(near(&decode(FrameFormat::RAWBGR, 4, 2, &[0, 0, 255].repeat(8)).unwrap()));
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(1280, 720, image::Rgb([255, 0, 0])).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let p = decode(FrameFormat::MJPEG, 1280, 720, jpeg.get_ref()).unwrap();
        assert_eq!((p.w, p.h, p.rgb.len()), (640, 360, 640 * 360 * 3));
        assert!(near(&p));
        // quadro cortado não pode derrubar o programa
        assert!(decode(FrameFormat::YUYV, 640, 480, &[0; 100]).is_none());
    }
}
