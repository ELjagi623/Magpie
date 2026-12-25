//! 失焦筛查（第二轮 P11）测试用的合成图像：随机「落叶」纹理（大小不一的圆片层层覆盖，
//! 边缘锐利，统计上像自然照片）、高斯模糊、水平运动模糊、噪声、拼合，以及编码成 JPEG。
//!
//! 只在测试和性能测量里用。人工模糊只能验证流程和单调性，**不能代替真实样张验证准确度**。

use crate::focus::Work;

/// xorshift64*。
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// [0, 1)。
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// 标准正态（Box–Muller）。
    pub fn normal(&mut self) -> f32 {
        let u1 = self.unit().max(1e-7);
        let u2 = self.unit();
        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
    }
}

/// 「落叶」纹理：`count` 个圆片，半径按幂律分布在 `[r_min, r_max]`，灰度在
/// `[low, high]` 里随机。
pub fn dead_leaves(width: usize, height: usize, seed: u64, low: f32, high: f32) -> Work {
    let mut rng = Rng::new(seed);
    let mut data = vec![(low + high) / 2.0; width * height];
    let (r_min, r_max) = (3.0f32, (width.max(height) as f32) / 8.0);
    let count = (width * height) / 150;
    for _ in 0..count {
        let cx = rng.unit() * width as f32;
        let cy = rng.unit() * height as f32;
        // 幂律：小圆多、大圆少（p(r) ∝ r⁻³）。
        let u = rng.unit();
        let r = 1.0 / ((1.0 - u) / (r_min * r_min) + u / (r_max * r_max)).sqrt();
        let value = low + rng.unit() * (high - low);
        let (x0, x1) = (
            (cx - r).max(0.0) as usize,
            ((cx + r) as usize + 1).min(width),
        );
        let (y0, y1) = (
            (cy - r).max(0.0) as usize,
            ((cy + r) as usize + 1).min(height),
        );
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                if dx * dx + dy * dy <= r * r {
                    data[y * width + x] = value;
                }
            }
        }
    }
    Work {
        width,
        height,
        data,
    }
}

fn convolve_rows(src: &Work, kernel: &[f32]) -> Work {
    let r = kernel.len() / 2;
    let (w, h) = (src.width, src.height);
    let mut out = vec![0.0; w * h];
    for y in 0..h {
        let row = &src.data[y * w..(y + 1) * w];
        for x in 0..w {
            let mut s = 0.0;
            for (k, weight) in kernel.iter().enumerate() {
                let xi = (x + k).saturating_sub(r).min(w - 1);
                s += row[xi] * weight;
            }
            out[y * w + x] = s;
        }
    }
    Work {
        width: w,
        height: h,
        data: out,
    }
}

fn transpose(src: &Work) -> Work {
    let (w, h) = (src.width, src.height);
    let mut out = vec![0.0; w * h];
    for y in 0..h {
        for x in 0..w {
            out[x * h + y] = src.data[y * w + x];
        }
    }
    Work {
        width: h,
        height: w,
        data: out,
    }
}

fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil().max(1.0) as i32;
    let mut k: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = k.iter().sum();
    for v in &mut k {
        *v /= sum;
    }
    k
}

/// 高斯模糊（边缘按最近的像素延伸）。`sigma ≤ 0` 原样返回。
pub fn gaussian(src: &Work, sigma: f32) -> Work {
    if sigma <= 0.0 {
        return src.clone();
    }
    let k = gaussian_kernel(sigma);
    transpose(&convolve_rows(&transpose(&convolve_rows(src, &k)), &k))
}

/// 水平方向的运动模糊（长 `length` 像素的匀速拖影）。
pub fn motion_horizontal(src: &Work, length: usize) -> Work {
    let n = length.max(1) | 1;
    convolve_rows(src, &vec![1.0 / n as f32; n])
}

/// 加高斯噪声并截到 0–255。
pub fn noisy(src: &Work, sigma: f32, seed: u64) -> Work {
    let mut rng = Rng::new(seed);
    let mut out = src.clone();
    for v in &mut out.data {
        *v = (*v + sigma * rng.normal()).clamp(0.0, 255.0);
    }
    out
}

/// 把灰度线性映射到 `[low, high]`（做低对比度的雾状画面）。
pub fn squeeze(src: &Work, low: f32, high: f32) -> Work {
    let (min, max) = src
        .data
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    let span = (max - min).max(1e-3);
    let mut out = src.clone();
    for v in &mut out.data {
        *v = low + (*v - min) / span * (high - low);
    }
    out
}

/// `back` 上矩形 `[x0, x1) × [y0, y1)`（按宽高的比例给）换成 `front` 的内容。
pub fn paste(back: &Work, front: &Work, rect: (f32, f32, f32, f32)) -> Work {
    let (w, h) = (back.width, back.height);
    let (x0, x1) = ((rect.0 * w as f32) as usize, (rect.1 * w as f32) as usize);
    let (y0, y1) = ((rect.2 * h as f32) as usize, (rect.3 * h as f32) as usize);
    let mut out = back.clone();
    for y in y0..y1.min(h) {
        for x in x0..x1.min(w) {
            out.data[y * w + x] = front.data[y * w + x];
        }
    }
    out
}

/// 灰度图编码成 JPEG（RGB，三个分量相同）。
pub fn encode_jpeg(work: &Work, quality: u8) -> Vec<u8> {
    let rgb: Vec<u8> = work
        .data
        .iter()
        .flat_map(|&v| {
            let b = v.round().clamp(0.0, 255.0) as u8;
            [b, b, b]
        })
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality)
        .encode(
            &rgb,
            work.width as u16,
            work.height as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .expect("encode jpeg");
    out
}

/// 走查和手工试用的一组合成照片（1600 × 1066）：两张清晰、σ = 2 / 4 / 8 的模糊各一张、
/// 另外两张 σ = 8（给「保留」和「打星」用）、一张均匀灰（无法判断）。文件名前加 `prefix`。
/// 已有同名文件时报错，不覆盖。返回写出的文件。
pub fn write_samples(
    dir: &std::path::Path,
    prefix: &str,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let texture =
        |seed: u64, sigma: f32| gaussian(&dead_leaves(1600, 1066, seed, 20.0, 235.0), sigma);
    let flat = Work {
        width: 1600,
        height: 1066,
        data: vec![128.0; 1600 * 1066],
    };
    let set = [
        ("sharp-1.jpg", texture(11, 0.0)),
        ("sharp-2.jpg", texture(12, 0.0)),
        ("blur-2.jpg", texture(13, 2.0)),
        ("blur-4.jpg", texture(14, 4.0)),
        ("blur-8.jpg", texture(15, 8.0)),
        ("blur-8-keep.jpg", texture(16, 8.0)),
        ("blur-8-rate.jpg", texture(17, 8.0)),
        ("flat.jpg", flat),
    ];
    let mut out = Vec::new();
    for (name, work) in set {
        let path = dir.join(format!("{prefix}{name}"));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(&encode_jpeg(&work, 92))?;
        out.push(path);
    }
    Ok(out)
}
