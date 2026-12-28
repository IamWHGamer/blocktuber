//! Rastreio do rosto em Rust puro, com os mesmos modelos do MediaPipe Face Landmarker:
//! detector (BlazeFace) → recorte girado → 478 pontos → 52 expressões + rotação da cabeça.
use tract_onnx::prelude::*;

type Net = std::sync::Arc<TypedRunnableModel>;

fn net(data: &'static [u8], shape: &[usize]) -> TractResult<Net> {
    tract_onnx::onnx().model_for_read(&mut std::io::Cursor::new(data))?.with_input_fact(0, f32::fact(shape).into())?.into_optimized()?.into_runnable()
}

/// Imagem RGB da câmera.
pub struct Image<'a> {
    pub w: usize,
    pub h: usize,
    pub rgb: &'a [u8],
}

#[derive(Clone, Copy)]
struct Roi {
    cx: f32,
    cy: f32,
    size: f32,
    angle: f32,
}

/// Pontos do recorte que vão para o modelo de expressões (os mesmos 146 do MediaPipe).
const SUBSET: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80, 81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127,
    132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153, 154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172, 173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251,
    263, 267, 269, 270, 276, 282, 283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318, 321, 323, 324, 332, 334, 336, 338, 356, 361, 362, 365,
    373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386, 387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476,
    477,
];

/// Nomes das 52 expressões, na ordem de saída do modelo.
pub const SHAPES: [&str; 52] = [
    "_neutral", "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft", "browOuterUpRight", "cheekPuff", "cheekSquintLeft", "cheekSquintRight", "eyeBlinkLeft",
    "eyeBlinkRight", "eyeLookDownLeft", "eyeLookDownRight", "eyeLookInLeft", "eyeLookInRight", "eyeLookOutLeft", "eyeLookOutRight", "eyeLookUpLeft", "eyeLookUpRight",
    "eyeSquintLeft", "eyeSquintRight", "eyeWideLeft", "eyeWideRight", "jawForward", "jawLeft", "jawOpen", "jawRight", "mouthClose", "mouthDimpleLeft", "mouthDimpleRight",
    "mouthFrownLeft", "mouthFrownRight", "mouthFunnel", "mouthLeft", "mouthLowerDownLeft", "mouthLowerDownRight", "mouthPressLeft", "mouthPressRight", "mouthPucker",
    "mouthRight", "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper", "mouthSmileLeft", "mouthSmileRight", "mouthStretchLeft", "mouthStretchRight",
    "mouthUpperUpLeft", "mouthUpperUpRight", "noseSneerLeft", "noseSneerRight",
];

#[derive(Clone)]
pub struct Face {
    pub shapes: [f32; 52],
    /// Graus, na ordem Y·X·Z (o mesmo que o three.js usava).
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

impl Face {
    pub fn get(&self, name: &str) -> f32 {
        SHAPES.iter().position(|n| *n == name).map_or(0.0, |i| self.shapes[i])
    }
}

pub struct Tracker {
    detector: Net,
    mesh: Net,
    blend: Net,
    roi: Option<Roi>,
    anchors: Vec<(f32, f32)>,
    canonical: Vec<[f32; 4]>,
}

fn angle(x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    (y1 - y0).atan2(x1 - x0)
}

/// Recorta um quadrado girado da imagem, com interpolação. Fora da imagem fica preto.
fn crop(img: &Image, roi: Roi, out: usize, scale: f32, bias: f32) -> Tensor {
    let mut data = vec![0f32; out * out * 3];
    let (s, c) = roi.angle.sin_cos();
    let step = roi.size / out as f32;
    for y in 0..out {
        let dy = (y as f32 + 0.5) * step - roi.size / 2.0;
        for x in 0..out {
            let dx = (x as f32 + 0.5) * step - roi.size / 2.0;
            let px = roi.cx + c * dx - s * dy - 0.5;
            let py = roi.cy + s * dx + c * dy - 0.5;
            let (x0, y0) = (px.floor(), py.floor());
            let (fx, fy) = (px - x0, py - y0);
            let mut v = [0.0f32; 3];
            for (ox, oy, w) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
                let (ix, iy) = (x0 as isize + ox, y0 as isize + oy);
                if ix >= 0 && iy >= 0 && (ix as usize) < img.w && (iy as usize) < img.h {
                    let at = (iy as usize * img.w + ix as usize) * 3;
                    for k in 0..3 {
                        v[k] += img.rgb[at + k] as f32 * w;
                    }
                }
            }
            let at = (y * out + x) * 3;
            for k in 0..3 {
                data[at + k] = v[k] * scale + bias;
            }
        }
    }
    tract_ndarray::Array4::from_shape_vec((1, out, out, 3), data).unwrap().into()
}

fn floats(t: &TValue) -> Vec<f32> {
    t.to_plain_array_view::<f32>().map(|a| a.iter().copied().collect()).unwrap_or_default()
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x.clamp(-100.0, 100.0)).exp())
}

/// Rotação que melhor leva o rosto padrão até o rosto visto (Horn, com pesos).
fn rotation(pairs: &[([f64; 3], [f64; 3], f64)]) -> [[f64; 3]; 3] {
    let total: f64 = pairs.iter().map(|p| p.2).sum::<f64>().max(1e-9);
    let (mut ca, mut cb) = ([0.0; 3], [0.0; 3]);
    for (a, b, w) in pairs {
        for i in 0..3 {
            ca[i] += a[i] * w / total;
            cb[i] += b[i] * w / total;
        }
    }
    let mut m = [[0.0f64; 3]; 3];
    for (a, b, w) in pairs {
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += w * (a[i] - ca[i]) * (b[j] - cb[j]);
            }
        }
    }
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = m;
    let n = [
        [xx + yy + zz, yz - zy, zx - xz, xy - yx],
        [yz - zy, xx - yy - zz, xy + yx, zx + xz],
        [zx - xz, xy + yx, -xx + yy - zz, yz + zy],
        [xy - yx, zx + xz, yz + zy, -xx - yy + zz],
    ];
    // maior autovetor por iteração de potência (com deslocamento para todos ficarem positivos)
    let shift: f64 = n.iter().flatten().map(|v| v.abs()).sum::<f64>();
    let mut q = [1.0, 0.0, 0.0, 0.0];
    for _ in 0..200 {
        let mut r = [0.0; 4];
        for i in 0..4 {
            r[i] = shift * q[i] + (0..4).map(|j| n[i][j] * q[j]).sum::<f64>();
        }
        let len = r.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
        q = r.map(|v| v / len);
    }
    let [w, x, y, z] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

impl Tracker {
    pub fn new() -> TractResult<Tracker> {
        let mut anchors = Vec::with_capacity(896);
        for (grid, n) in [(16usize, 2usize), (8, 6)] {
            for y in 0..grid {
                for x in 0..grid {
                    for _ in 0..n {
                        anchors.push(((x as f32 + 0.5) / grid as f32, (y as f32 + 0.5) / grid as f32));
                    }
                }
            }
        }
        let canonical = include_bytes!("../assets/canonico.bin")
            .chunks_exact(16)
            .map(|c| std::array::from_fn(|i| f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap())))
            .collect();
        Ok(Tracker {
            detector: net(include_bytes!("../assets/face_detector.onnx"), &[1, 128, 128, 3])?,
            mesh: net(include_bytes!("../assets/face_landmarks_detector.onnx"), &[1, 256, 256, 3])?,
            blend: net(include_bytes!("../assets/face_blendshapes.onnx"), &[1, 146, 2])?,
            roi: None,
            anchors,
            canonical,
        })
    }

    fn detect(&self, img: &Image) -> TractResult<Option<Roi>> {
        // a imagem inteira num quadrado (com bordas pretas)
        let side = img.w.max(img.h) as f32;
        let full = Roi { cx: img.w as f32 / 2.0, cy: img.h as f32 / 2.0, size: side, angle: 0.0 };
        let out = self.detector.run(tvec!(crop(img, full, 128, 1.0 / 127.5, -1.0).into()))?;
        let (boxes, scores) = (floats(&out[0]), floats(&out[1]));
        let Some((i, score)) = scores.iter().map(|&s| sigmoid(s)).enumerate().max_by(|a, b| a.1.total_cmp(&b.1)) else { return Ok(None) };
        // o limite é baixo de propósito: a malha confere logo depois se é mesmo um rosto
        if score < 0.35 || boxes.len() < (i + 1) * 16 {
            return Ok(None);
        }
        let b = &boxes[i * 16..i * 16 + 16];
        let (ax, ay) = self.anchors[i];
        let to = |x: f32, y: f32| (full.cx - side / 2.0 + x * side, full.cy - side / 2.0 + y * side);
        let (cx, cy) = to(b[0] / 128.0 + ax, b[1] / 128.0 + ay);
        let (w, h) = (b[2] / 128.0 * side, b[3] / 128.0 * side);
        let (rx, ry) = to(b[4] / 128.0 + ax, b[5] / 128.0 + ay);
        let (lx, ly) = to(b[6] / 128.0 + ax, b[7] / 128.0 + ay);
        Ok(Some(Roi { cx, cy, size: w.max(h) * 1.5, angle: angle(rx, ry, lx, ly) }))
    }

    /// Procura o rosto e mede expressões e posição. Enquanto ele está à vista, o detector não roda.
    pub fn process(&mut self, img: &Image) -> TractResult<Option<Face>> {
        let roi = match self.roi {
            Some(r) => r,
            None => match self.detect(img)? {
                Some(r) => r,
                None => return Ok(None),
            },
        };
        let out = self.mesh.run(tvec!(crop(img, roi, 256, 1.0 / 255.0, 0.0).into()))?;
        let raw = floats(&out[0]);
        let presence = out.get(1).map(floats).and_then(|v| v.first().copied()).map_or(0.0, sigmoid);
        if raw.len() < 1434 || presence < 0.5 {
            self.roi = None;
            return Ok(None);
        }
        let (s, c) = roi.angle.sin_cos();
        let k = roi.size / 256.0;
        let points: Vec<[f32; 3]> = raw
            .chunks_exact(3)
            .map(|p| {
                let (dx, dy) = (p[0] * k - roi.size / 2.0, p[1] * k - roi.size / 2.0);
                [roi.cx + c * dx - s * dy, roi.cy + s * dx + c * dy, p[2] * k]
            })
            .collect();

        // recorte do próximo quadro a partir dos pontos deste
        let tilt = angle(points[33][0], points[33][1], points[263][0], points[263][1]);
        let (ts, tc) = tilt.sin_cos();
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &points {
            let r = [tc * p[0] + ts * p[1], -ts * p[0] + tc * p[1]];
            for i in 0..2 {
                lo[i] = lo[i].min(r[i]);
                hi[i] = hi[i].max(r[i]);
            }
        }
        let (mx, my) = ((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0);
        self.roi = Some(Roi { cx: tc * mx - ts * my, cy: ts * mx + tc * my, size: (hi[0] - lo[0]).max(hi[1] - lo[1]) * 1.5, angle: tilt });

        let subset: Vec<f32> = SUBSET.iter().flat_map(|&i| [points[i][0], points[i][1]]).collect();
        let input: Tensor = tract_ndarray::Array3::from_shape_vec((1, 146, 2), subset).unwrap().into();
        let scores = floats(&self.blend.run(tvec!(input.into()))?[0]);
        let mut shapes = [0.0; 52];
        for (d, v) in shapes.iter_mut().zip(scores) {
            *d = v;
        }

        let pairs: Vec<_> = self
            .canonical
            .iter()
            .enumerate()
            .filter(|(_, v)| v[3] > 0.0)
            .map(|(i, v)| ([v[0] as f64, v[1] as f64, v[2] as f64], [points[i][0] as f64, -points[i][1] as f64, -points[i][2] as f64], v[3] as f64))
            .collect();
        let r = rotation(&pairs);
        let pitch = (-r[1][2].clamp(-1.0, 1.0)).asin();
        let yaw = r[0][2].atan2(r[2][2]);
        let roll = r[1][0].atan2(r[1][1]);
        Ok(Some(Face { shapes, yaw: yaw.to_degrees() as f32, pitch: pitch.to_degrees() as f32, roll: roll.to_degrees() as f32 }))
    }
}
