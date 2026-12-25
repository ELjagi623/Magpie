//! 失焦照片筛查（第二轮 P11，R15，**试验性**）：算一张照片「最锐的地方有多锐」，按用户
//! 选的严格程度分成清晰 / 疑似失焦 / 无法判断。保留标记见 [`keep`]，后台批量分析见
//! [`runner`]。
//!
//! # 不变量
//!
//! - **只读**：分析不改任何照片文件，不在照片旁边建任何东西，不联网。结果只存数据目录的
//!   `cache\catalog.sqlite`（可重建的缓存，按大小 + 修改时间 + 算法版本失效）。
//! - **分数和分档分开**：分析只产生分数 `S` 和「无法判断」的原因；严格程度只是 `S` 的
//!   阈值（[`threshold`]），调节严格程度不需要重新分析（R15.4）。「无法判断」与严格程度
//!   无关，调到多严都不会变成疑似失焦。
//! - **拿不准就不判失焦**：太暗、太亮、细节太少、噪声太大、图太小、解不开的一律「无法
//!   判断」（R15.8、R15.10），一键删除永远不包含它们（R15.14）。
//! - 软件的判断只是建议：本模块不删除任何东西。
//!
//! # 算法（D20；中间值全部存档，样张到位后可以只改阈值重新标定）
//!
//! 1. 工作图：灰度，长边 [`WORK_EDGE`]（JPEG 用 DCT 缩放解码到不小于它的最小档再面积
//!    平均缩小；RAW 用最大的内嵌预览）。小于它的不判（R15.9）。
//! 2. 分成 12 × 8 块（竖拍 8 × 12），每块算对比度 `c`（灰度标准差，0–255）、Sobel 梯度
//!    能量均值 `G²`、拉普拉斯方差（辅助，存档）、Immerkær 噪声估计、过曝 / 欠曝占比。
//! 3. 噪声 `σn` 取平坦块的噪声（各块 Immerkær 估计的 10% 分位，不算过曝欠曝的块）；全图
//!    Immerkær 估计（会把纹理算进去）只存档。
//! 4. 每块的锐度 `g = (G² − 24σn²) / (c² − σn²)`：对比度归一化的 Tenengrad（和亮暗、反差
//!    无关，画面越糊越小），并扣掉白噪声在梯度里的份额（否则高感噪点会冒充细节，夜景里
//!    最「锐」的反而是平坦的噪点块）。JPEG 的噪声是相关的，这样扣只会扣少，分数只会偏高
//!    （不会把清晰的判成失焦）。
//! 5. 有纹理的块：`c ≥ max(8, 3σn)`，过曝 / 欠曝占比 < 30%。`S` = 有纹理的块里 `g` 最高
//!    的 3 块的平均：只要画面某处够锐就不算失焦，所以浅景深、追随拍摄不会被挑出（R15.6、
//!    R15.7）；整张糊掉的 `S` 最低（R15.5）。
//! 6. 无法判断：平均亮度 < 0.12 或 > 0.92；有纹理的块少于 4；最锐几块的梯度能量里噪声占
//!    一半以上（[`NOISE_SHARE`]）。
//! 7. 严格程度 0（宽松）/ 50（标准）/ 100（严格）对应 [`LOOSE`] / [`STANDARD`] /
//!    [`STRICT`] 三个阈值，中间在 `ln S` 上线性换算（[`threshold`]）。阈值用真实照片的合成
//!    模糊阶梯标定（`r15_focus` 的 `calibration_table`、`blur_ladder`）：宽松挑出工作图上
//!    高斯 σ ≥ 4 的模糊，严格挑出 σ ≥ 2 的；标准在这批素材上约等于 σ ≥ 3（夜景富士 JPEG
//!    本身就软，标准再高会把它们大批挑出来，宁可少挑）。
//!
//! 已知局限（第一版，Q16）：不专门识别「焦点落在背景上」；主体在画面里很小（不到 3 块）
//! 时，最锐几块里会混进虚的背景，分数偏低。准确度**没有用真实样张验证**。

pub mod keep;
pub mod runner;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use serde::{Deserialize, Serialize};

use crate::media::{MediaKind, preview};
use crate::thumbs::raster::{self, Rgb};

/// 算法版本：算法本身（不是阈值）改了就加一，旧结果作废重新分析。
pub const ALGO_VERSION: u32 = 1;
/// 工作图的长边（像素）。
pub const WORK_EDGE: u32 = 1600;
/// 块的列数和行数（竖拍时对调）。
const GRID_LONG: usize = 12;
const GRID_SHORT: usize = 8;
/// 取最锐的几块。
const TOP_BLOCKS: usize = 3;
/// 有纹理的块的最低对比度（灰度标准差，0–255）。
const MIN_CONTRAST: f32 = 8.0;
/// 过曝或欠曝像素占比不低于它的块不算。
const MAX_CLIPPED: f32 = 0.30;
/// 灰度 ≤ 它算欠曝、≥ 255 − 它算过曝。
const CLIP_LEVEL: f32 = 3.0;
/// 有纹理的块少于它时无法判断。
const MIN_TEXTURED: usize = 4;
/// 平均亮度（0–1）范围之外无法判断。
const DARK: f32 = 0.12;
const BRIGHT: f32 = 0.92;
/// 最锐几块的梯度能量里噪声占到这个比例以上时无法判断（合成噪声测试定）。
pub const NOISE_SHARE: f32 = 0.5;
/// 有纹理的块的对比度至少是噪声的这么多倍。
const NOISE_CONTRAST: f32 = 3.0;
/// 白噪声（标准差 σ）经 3×3 Sobel 后 `Gx² + Gy²` 的期望是 `24σ²`。
const SOBEL_NOISE_GAIN: f32 = 24.0;
/// 平坦块的噪声取各块噪声估计的这个分位。
const NOISE_QUANTILE: f32 = 0.10;
const EPSILON: f32 = 1e-6;
/// 超过这个大小的文件 / 预览不整个读进内存。
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;

/// 宽松（严格程度 0）、标准（50）、严格（100）时的 `S` 阈值。`S` 低于阈值算疑似失焦。
/// 标定见模块注释第 6 条和 `crates/core/tests/r15_focus.rs` 的 `calibration_table`：
/// realcard-small 的 40 张 JPG 加高斯模糊后，σ = 4 时 `S` 最高 2.73、σ = 2 时最高 8.79；
/// 没加模糊时最低 3.73（一张看得出发虚的室内夜景）。
pub const LOOSE: f64 = 3.0;
pub const STANDARD: f64 = 4.0;
pub const STRICT: f64 = 10.0;
/// 三档对应的严格程度。
pub const LEVEL_LOOSE: f64 = 0.0;
pub const LEVEL_STANDARD: f64 = 50.0;
pub const LEVEL_STRICT: f64 = 100.0;

/// 「无法判断」的原因和分析失败的代码（同时是语言文件里的键）。
pub mod code {
    pub const FEW_DETAILS: &str = "focus.unsure.few_details";
    pub const DARK: &str = "focus.unsure.dark";
    pub const BRIGHT: &str = "focus.unsure.bright";
    pub const NOISY: &str = "focus.unsure.noisy";
    /// 照片本身比工作图小。
    pub const TOO_SMALL: &str = "focus.unsure.too_small";
    /// RAW 的内嵌预览比工作图小。
    pub const PREVIEW_SMALL: &str = "focus.unsure.preview_small";
    pub const NO_PREVIEW: &str = "focus.unsure.no_preview";
    /// 解不开（文件坏了或格式不支持）。
    pub const UNREADABLE: &str = "focus.unsure.unreadable";
    /// 读文件出错（盘断开等）。不记结果，下次再试。
    pub const READ_FAILED: &str = "focus.error.read_failed";
    /// 不是照片（视频不参与，R15.2）。
    pub const UNSUPPORTED: &str = "focus.error.unsupported";
}

/// 分析用的灰度工作图，0–255。
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl Work {
    pub fn long_edge(&self) -> usize {
        self.width.max(self.height)
    }
}

/// 一块的测量值（存档用）：`[对比度 c, Sobel 梯度能量均值, 拉普拉斯方差, 噪声, 过曝欠曝占比]`。
pub type BlockValues = [f32; 5];

/// 一张工作图的全部测量值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    /// 整图锐度 `S`（有纹理的块不到 1 个时为 0）。
    pub score: f32,
    /// 平均亮度 0–1。
    pub mean: f32,
    /// 全图 Immerkær 噪声估计（含纹理，存档）。
    pub noise_global: f32,
    /// 平坦块的噪声 `σn`。
    pub noise: f32,
    /// 最锐几块的平均对比度。
    pub top_contrast: f32,
    /// 最锐几块的梯度能量里噪声估计占的比例（0–1）。
    pub noise_share: f32,
    pub textured: u32,
    /// 最锐几块的序号（按行排列）。
    pub top: Vec<u32>,
    pub cols: u32,
    pub rows: u32,
    pub blocks: Vec<BlockValues>,
}

impl Measure {
    /// 「无法判断」的原因；能判断时为 `None`。和严格程度无关。
    pub fn unsure(&self) -> Option<&'static str> {
        if self.mean < DARK {
            Some(code::DARK)
        } else if self.mean > BRIGHT {
            Some(code::BRIGHT)
        } else if (self.textured as usize) < MIN_TEXTURED {
            Some(code::FEW_DETAILS)
        } else if self.noise_share > NOISE_SHARE {
            Some(code::NOISY)
        } else {
            None
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Acc {
    n: f64,
    sum: f64,
    sum2: f64,
    grad: f64,
    lap: f64,
    lap2: f64,
    immerkaer: f64,
    clipped: f64,
}

/// 测量一张工作图（纯计算）。
pub fn measure(work: &Work) -> Measure {
    let (w, h) = (work.width, work.height);
    let (cols, rows) = if w >= h {
        (GRID_LONG, GRID_SHORT)
    } else {
        (GRID_SHORT, GRID_LONG)
    };
    let mut acc = vec![Acc::default(); cols * rows];
    let mut total = Acc::default();
    if w >= 3 && h >= 3 {
        let col_of: Vec<usize> = (0..w).map(|x| (x * cols / w).min(cols - 1)).collect();
        let d = &work.data;
        for y in 1..h - 1 {
            let row = (y * rows / h).min(rows - 1) * cols;
            let (up, mid, down) = (
                &d[(y - 1) * w..y * w],
                &d[y * w..(y + 1) * w],
                &d[(y + 1) * w..(y + 2) * w],
            );
            for x in 1..w - 1 {
                let (l, r) = (x - 1, x + 1);
                let v = mid[x];
                let gx = (up[r] + 2.0 * mid[r] + down[r]) - (up[l] + 2.0 * mid[l] + down[l]);
                let gy = (down[l] + 2.0 * down[x] + down[r]) - (up[l] + 2.0 * up[x] + up[r]);
                let lap = up[x] + down[x] + mid[l] + mid[r] - 4.0 * v;
                let imm = (up[l] + up[r] + down[l] + down[r])
                    - 2.0 * (up[x] + down[x] + mid[l] + mid[r])
                    + 4.0 * v;
                let a = &mut acc[row + col_of[x]];
                let v64 = f64::from(v);
                a.n += 1.0;
                a.sum += v64;
                a.sum2 += v64 * v64;
                a.grad += f64::from(gx * gx + gy * gy);
                a.lap += f64::from(lap);
                a.lap2 += f64::from(lap * lap);
                a.immerkaer += f64::from(imm.abs());
                if v <= CLIP_LEVEL || v >= 255.0 - CLIP_LEVEL {
                    a.clipped += 1.0;
                }
            }
        }
        for a in &acc {
            total.n += a.n;
            total.sum += a.sum;
            total.immerkaer += a.immerkaer;
        }
    }
    let immerkaer = |sum: f64, n: f64| -> f32 {
        if n <= 0.0 {
            0.0
        } else {
            ((std::f64::consts::PI / 2.0).sqrt() * sum / (6.0 * n)) as f32
        }
    };
    let blocks: Vec<BlockValues> = acc
        .iter()
        .map(|a| {
            if a.n < 1.0 {
                return [0.0, 0.0, 0.0, 0.0, 1.0];
            }
            let mean = a.sum / a.n;
            let var = (a.sum2 / a.n - mean * mean).max(0.0);
            let lap_mean = a.lap / a.n;
            let lap_var = (a.lap2 / a.n - lap_mean * lap_mean).max(0.0);
            [
                var.sqrt() as f32,
                (a.grad / a.n) as f32,
                lap_var as f32,
                immerkaer(a.immerkaer, a.n),
                (a.clipped / a.n) as f32,
            ]
        })
        .collect();
    let noise_global = immerkaer(total.immerkaer, total.n);
    // 平坦块的噪声：不算过曝欠曝的块（那里的噪声被削掉了）。
    let mut noises: Vec<f32> = blocks
        .iter()
        .filter(|b| b[4] < MAX_CLIPPED)
        .map(|b| b[3])
        .collect();
    noises.sort_by(f32::total_cmp);
    let noise = if noises.is_empty() {
        noise_global
    } else {
        let at = ((noises.len() - 1) as f32 * NOISE_QUANTILE).round() as usize;
        noises[at].min(noise_global)
    };
    // 白噪声在 Sobel 梯度能量里的份额（扣掉它，噪声就不会冒充细节；JPEG 的噪声是相关的，
    // 这样扣只会扣少，分数只会偏高、不会偏低）。
    let noise_grad = SOBEL_NOISE_GAIN * noise * noise;
    let gain = |b: &BlockValues| -> f32 {
        (b[1] - noise_grad).max(0.0) / (b[0] * b[0] - noise * noise).max(EPSILON)
    };
    let mut textured: Vec<usize> = (0..blocks.len())
        .filter(|&i| {
            let b = &blocks[i];
            b[0] >= MIN_CONTRAST.max(NOISE_CONTRAST * noise) && b[4] < MAX_CLIPPED
        })
        .collect();
    textured.sort_by(|&a, &b| {
        gain(&blocks[b])
            .total_cmp(&gain(&blocks[a]))
            .then(a.cmp(&b))
    });
    let top: Vec<usize> = textured.iter().copied().take(TOP_BLOCKS).collect();
    let average = |f: &dyn Fn(&BlockValues) -> f32| -> f32 {
        if top.is_empty() {
            0.0
        } else {
            top.iter().map(|&i| f(&blocks[i])).sum::<f32>() / top.len() as f32
        }
    };
    let top_grad = average(&|b| b[1]);
    Measure {
        score: average(&gain),
        noise_share: if top_grad > 0.0 {
            (noise_grad / top_grad).min(1.0)
        } else {
            1.0
        },
        mean: if total.n > 0.0 {
            (total.sum / total.n / 255.0) as f32
        } else {
            0.0
        },
        noise_global,
        noise,
        top_contrast: average(&|b| b[0]),
        textured: textured.len() as u32,
        top: top.iter().map(|&i| i as u32).collect(),
        cols: cols as u32,
        rows: rows as u32,
        blocks,
    }
}

// ---------- 严格程度 ----------

/// 严格程度（0–100，越大挑出的越多）对应的 `S` 阈值：0–50 在 `ln S` 上从宽松线性到标准，
/// 50–100 从标准线性到严格。界面里的同一公式见 `app/ui/focus.js`（`thresholdOf`）。
pub fn threshold(strictness: f64) -> f64 {
    let p = if strictness.is_finite() {
        strictness.clamp(0.0, 100.0)
    } else {
        LEVEL_STANDARD
    };
    let (from, to, t) = if p <= LEVEL_STANDARD {
        (LOOSE, STANDARD, p / LEVEL_STANDARD)
    } else {
        (
            STANDARD,
            STRICT,
            (p - LEVEL_STANDARD) / (LEVEL_STRICT - LEVEL_STANDARD),
        )
    };
    (from.ln() * (1.0 - t) + to.ln() * t).exp()
}

/// 分成三类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    Sharp,
    Soft,
    Unsure,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Sharp => "sharp",
            Class::Soft => "soft",
            Class::Unsure => "unsure",
        }
    }
}

/// 一键删除对一个文件的判断（R15.14）。只有 [`Pick::Delete`] 会被删。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pick {
    Delete,
    Sharp,
    /// 无法判断：永远不删。
    Unsure,
    NotAnalyzed,
    /// 标了保留。
    Kept,
    /// 打过星或颜色标签，默认视为保留（R15.13）。
    Marked,
}

/// 一键删除时这个文件删不删：疑似失焦、没标保留、没打星或标签的才删。`outcome` 为空
/// 表示还没分析（或分析结果已经过时）。
pub fn pick(outcome: Option<&Outcome>, kept: bool, marked: bool, strictness: f64) -> Pick {
    match outcome.map(|o| o.class(strictness)) {
        None => Pick::NotAnalyzed,
        Some(Class::Unsure) => Pick::Unsure,
        Some(Class::Sharp) => Pick::Sharp,
        Some(Class::Soft) if marked => Pick::Marked,
        Some(Class::Soft) if kept => Pick::Kept,
        Some(Class::Soft) => Pick::Delete,
    }
}

/// 用户打过星（1–5）或颜色标签：默认视为保留（R15.13）。「拒绝」不算。
pub fn user_marked(marks: &crate::marks::Marks) -> bool {
    marks.rating.is_some_and(|r| r >= 1) || marks.label.is_some()
}

/// 显示用的清晰度 0–100：在宽松阈值的 1/4 到严格阈值的 4 倍之间按 `ln S` 线性换算。
pub fn sharpness(score: f64) -> u8 {
    let (lo, hi) = ((LOOSE / 4.0).ln(), (STRICT * 4.0).ln());
    if score.is_nan() || score <= 0.0 {
        return 0;
    }
    (((score.ln() - lo) / (hi - lo)).clamp(0.0, 1.0) * 100.0).round() as u8
}

// ---------- 结果 ----------

/// 一个文件的分析结果（存进缓存）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// 整图锐度 `S`；没有算出来（图太小、解不开）时为空。
    pub score: Option<f64>,
    /// 无法判断的原因代码。
    pub unsure: Option<String>,
    /// `jpeg` / `raw_preview`。
    pub source: String,
    /// 用来分析的图（缩小前）的宽高。
    pub width: u32,
    pub height: u32,
    pub measure: Option<Measure>,
}

impl Outcome {
    fn unsure(source: &str, why: &str, size: (u32, u32)) -> Outcome {
        Outcome {
            score: None,
            unsure: Some(why.to_string()),
            source: source.to_string(),
            width: size.0,
            height: size.1,
            measure: None,
        }
    }

    /// 按严格程度分类。
    pub fn class(&self, strictness: f64) -> Class {
        match (&self.unsure, self.score) {
            (None, Some(s)) if s < threshold(strictness) => Class::Soft,
            (None, Some(_)) => Class::Sharp,
            _ => Class::Unsure,
        }
    }
}

/// 分析一张工作图。
pub fn judge(work: &Work, source: &str, size: (u32, u32)) -> Outcome {
    if work.long_edge() < WORK_EDGE as usize {
        return Outcome::unsure(source, code::TOO_SMALL, size);
    }
    let m = measure(work);
    Outcome {
        score: Some(f64::from(m.score)),
        unsure: m.unsure().map(str::to_string),
        source: source.to_string(),
        width: size.0,
        height: size.1,
        measure: Some(m),
    }
}

// ---------- 读文件 ----------

static DECODES: AtomicU64 = AtomicU64::new(0);

/// 本进程里为失焦分析解码过几张图（测试「调节严格程度不重新分析」用）。
pub fn decode_count() -> u64 {
    DECODES.load(Ordering::Relaxed)
}

/// RGB 转灰度并面积平均缩小到长边 [`WORK_EDGE`]（不放大）。
pub fn work_from_rgb(rgb: &Rgb) -> Result<Work, String> {
    let gray: Vec<u8> = rgb
        .data
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            let y = 0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]);
            y.round().clamp(0.0, 255.0) as u8
        })
        .collect();
    let long = rgb.long_edge();
    let (width, height, data) = if long <= WORK_EDGE {
        (rgb.width, rgb.height, gray)
    } else {
        let scaled = |side: u32| {
            ((u64::from(side) * u64::from(WORK_EDGE) + u64::from(long) / 2) / u64::from(long))
                .max(1) as u32
        };
        let (w, h) = (scaled(rgb.width), scaled(rgb.height));
        let src = ImageRef::new(rgb.width, rgb.height, &gray, PixelType::U8)
            .map_err(|e| e.to_string())?;
        let mut dst = Image::new(w, h, PixelType::U8);
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Box));
        Resizer::new()
            .resize(&src, &mut dst, &options)
            .map_err(|e| e.to_string())?;
        (w, h, dst.into_vec())
    };
    Ok(Work {
        width: width as usize,
        height: height as usize,
        data: data.into_iter().map(f32::from).collect(),
    })
}

/// 工作图和它是从哪里来的。
pub struct Loaded {
    pub work: Work,
    pub source: &'static str,
    /// 解码出来（缩小前）的宽高。
    pub size: (u32, u32),
}

/// 读不出来的情况：`Unsure` 记结果（再试也一样），`Failed` 不记（下次再试）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    Unsure(&'static str, &'static str, (u32, u32)),
    Failed(&'static str, String),
}

fn decode(data: &[u8], source: &'static str) -> Result<Loaded, LoadError> {
    DECODES.fetch_add(1, Ordering::Relaxed);
    let rgb = raster::decode_scaled(data, WORK_EDGE)
        .map_err(|_| LoadError::Unsure(source, code::UNREADABLE, (0, 0)))?;
    let size = (rgb.width, rgb.height);
    if rgb.long_edge() < WORK_EDGE {
        let why = if source == "raw_preview" {
            code::PREVIEW_SMALL
        } else {
            code::TOO_SMALL
        };
        return Err(LoadError::Unsure(source, why, size));
    }
    let work =
        work_from_rgb(&rgb).map_err(|_| LoadError::Unsure(source, code::UNREADABLE, size))?;
    Ok(Loaded { work, source, size })
}

/// 读一个文件的工作图。只读。
pub fn load(path: &Path, kind: MediaKind) -> Result<Loaded, LoadError> {
    let io = |e: std::io::Error| LoadError::Failed(code::READ_FAILED, e.to_string());
    match kind {
        MediaKind::Jpeg => {
            let mut file = File::open(path).map_err(io)?;
            let len = file.metadata().map_err(io)?.len();
            if len == 0 || len > MAX_SOURCE_BYTES {
                return Err(LoadError::Unsure("jpeg", code::UNREADABLE, (0, 0)));
            }
            let mut data = Vec::with_capacity(len as usize);
            file.read_to_end(&mut data).map_err(io)?;
            decode(&data, "jpeg")
        }
        MediaKind::Raw => {
            let source = "raw_preview";
            let mut file = File::open(path).map_err(io)?;
            let len = file.metadata().map_err(io)?.len();
            let previews = preview::read_previews_from(&mut file, len).map_err(io)?;
            // 最大的那个（RAW 本身不解）。
            let Some(best) = previews
                .iter()
                .filter(|p| p.len > 0 && p.len <= MAX_SOURCE_BYTES)
                .max_by_key(|p| u64::from(p.width) * u64::from(p.height))
            else {
                return Err(LoadError::Unsure(source, code::NO_PREVIEW, (0, 0)));
            };
            if best.long_edge() > 0 && best.long_edge() < WORK_EDGE {
                return Err(LoadError::Unsure(
                    source,
                    code::PREVIEW_SMALL,
                    (best.width, best.height),
                ));
            }
            file.seek(SeekFrom::Start(best.offset)).map_err(io)?;
            let mut data = vec![0u8; best.len as usize];
            file.read_exact(&mut data).map_err(io)?;
            decode(&data, source)
        }
        _ => Err(LoadError::Failed(code::UNSUPPORTED, String::new())),
    }
}

/// 分析一个文件。`Err` 是这次没分析成、不该记下来的情况（读文件出错、不是照片）。
pub fn analyze_file(path: &Path, kind: MediaKind) -> Result<Outcome, (&'static str, String)> {
    let run = || match load(path, kind) {
        Ok(loaded) => Ok(judge(&loaded.work, loaded.source, loaded.size)),
        Err(LoadError::Unsure(source, why, size)) => Ok(Outcome::unsure(source, why, size)),
        Err(LoadError::Failed(code, detail)) => Err((code, detail)),
    };
    let source = if kind == MediaKind::Raw {
        "raw_preview"
    } else {
        "jpeg"
    };
    catch_unwind(AssertUnwindSafe(run))
        .unwrap_or_else(|_| Ok(Outcome::unsure(source, code::UNREADABLE, (0, 0))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, v: f32) -> Work {
        Work {
            width: w,
            height: h,
            data: vec![v; w * h],
        }
    }

    #[test]
    fn thresholds_run_from_loose_to_strict() {
        assert!((threshold(LEVEL_LOOSE) - LOOSE).abs() < 1e-12);
        assert!((threshold(LEVEL_STRICT) - STRICT).abs() < 1e-12);
        let mid = threshold(LEVEL_STANDARD);
        assert!(LOOSE < mid && mid < STRICT);
        assert!((mid - STANDARD).abs() < 1e-9);
        // 和界面（app/ui-test/unit/focus.test.mjs）核对的同一张表。
        for (p, t) in [(25.0, 12f64.sqrt()), (75.0, 40f64.sqrt())] {
            assert!((threshold(p) - t).abs() < 1e-9, "{p}");
        }
        assert!((threshold(-5.0) - LOOSE).abs() < 1e-12);
        assert!((threshold(500.0) - STRICT).abs() < 1e-12);
        let mut last = 0.0;
        for p in 0..=100 {
            let t = threshold(f64::from(p));
            assert!(t > last);
            last = t;
        }
    }

    #[test]
    fn unsure_does_not_depend_on_strictness() {
        let o = Outcome {
            score: Some(0.0001),
            unsure: Some(code::NOISY.into()),
            source: "jpeg".into(),
            width: 1,
            height: 1,
            measure: None,
        };
        for p in [0.0, 50.0, 100.0] {
            assert_eq!(o.class(p), Class::Unsure);
        }
        let soft = Outcome {
            unsure: None,
            ..o.clone()
        };
        assert_eq!(soft.class(0.0), Class::Soft);
        let sharp = Outcome {
            score: Some(STRICT * 2.0),
            ..soft
        };
        assert_eq!(sharp.class(100.0), Class::Sharp);
    }

    #[test]
    fn flat_images_have_no_details() {
        let m = measure(&flat(1600, 1066, 128.0));
        assert_eq!(m.textured, 0);
        assert_eq!(m.unsure(), Some(code::FEW_DETAILS));
        assert_eq!(measure(&flat(1600, 1066, 10.0)).unsure(), Some(code::DARK));
        assert_eq!(
            measure(&flat(1600, 1066, 250.0)).unsure(),
            Some(code::BRIGHT)
        );
        // 竖拍：8 列 12 行。
        let m = measure(&flat(1066, 1600, 128.0));
        assert_eq!((m.cols, m.rows), (8, 12));
        assert_eq!(m.blocks.len(), 96);
        // 太小的图不判。
        let o = judge(&flat(800, 600, 128.0), "jpeg", (800, 600));
        assert_eq!(o.unsure.as_deref(), Some(code::TOO_SMALL));
        assert_eq!(o.score, None);
        // 退化的尺寸不会出错。
        let _ = measure(&flat(2, 2, 1.0));
    }

    #[test]
    fn sharpness_is_monotonic_and_bounded() {
        assert_eq!(sharpness(0.0), 0);
        assert_eq!(sharpness(f64::NAN), 0);
        assert_eq!(sharpness(1e9), 100);
        assert!(sharpness(LOOSE) < sharpness(STRICT));
    }
}
