//! 缩略图（第二轮 P7）：生成（本模块）、磁盘缓存（[`cache`]）、后台调度（[`service`]）。
//!
//! # 不变量
//!
//! - 对源文件**只读**。生成结果只写进数据目录的 `cache\thumbs\`，绝不写到项目文件夹或
//!   素材卡上。
//! - 生成失败不是程序错误：返回带稳定代码的 [`ThumbError`]（同时是语言文件里的键），
//!   文件照样列在界面上。损坏的数据不能让程序崩溃。
//! - 一次生成同时得到两档（长边 256 和 512）：两档用同一个解码缩放级别，不多花时间。

pub mod cache;
pub mod raster;
pub mod service;
mod video;

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use cardcopy_platform::Platform;

use crate::media::{self, MediaKind, preview};
use raster::Rgb;

/// 缩略图的两档长边。
pub const TIERS: [u32; 2] = [256, 512];
const QUALITY: u8 = 80;
/// 超过这个大小的 JPEG / 内嵌预览不整个读进内存。
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    Small,
    Large,
}

impl Tier {
    pub fn edge(self) -> u32 {
        match self {
            Tier::Small => TIERS[0],
            Tier::Large => TIERS[1],
        }
    }
}

/// 缩略图是从哪里取的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Jpeg,
    RawPreview,
    Shell,
    Ffmpeg,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbSet {
    pub small: Vec<u8>,
    pub large: Vec<u8>,
    /// 大档转正后的宽高。
    pub width: u32,
    pub height: u32,
    pub origin: Origin,
}

impl ThumbSet {
    pub fn tier(&self, tier: Tier) -> &[u8] {
        match tier {
            Tier::Small => &self.small,
            Tier::Large => &self.large,
        }
    }
}

/// 生成失败的稳定代码。
pub mod code {
    pub const EMPTY: &str = "thumb.empty";
    pub const UNSUPPORTED: &str = "thumb.unsupported";
    /// RAW 里没有能显示的内嵌预览。
    pub const NO_PREVIEW: &str = "thumb.no_preview";
    pub const DECODE_FAILED: &str = "thumb.decode_failed";
    /// 打不开或读取出错（盘断开等）。这种失败不记住，下次再试。
    pub const READ_FAILED: &str = "thumb.read_failed";
    pub const VIDEO_FAILED: &str = "thumb.video_failed";
    pub const TOO_LARGE: &str = "thumb.too_large";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbError {
    pub code: &'static str,
    /// 技术细节（进日志）。
    pub detail: String,
}

impl ThumbError {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        ThumbError {
            code,
            detail: detail.into(),
        }
    }

    /// 同样的文件再试一次还会失败。
    pub fn is_permanent(&self) -> bool {
        self.code != code::READ_FAILED
    }
}

impl From<io::Error> for ThumbError {
    fn from(e: io::Error) -> Self {
        ThumbError::new(code::READ_FAILED, e.to_string())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub allow_ffmpeg: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { allow_ffmpeg: true }
    }
}

/// 生成一个文件的两档缩略图。
pub fn generate(
    path: &Path,
    kind: MediaKind,
    platform: &dyn Platform,
    options: Options,
) -> Result<ThumbSet, ThumbError> {
    catch_unwind(AssertUnwindSafe(|| match kind {
        MediaKind::Jpeg => from_jpeg(path),
        MediaKind::Raw => from_raw(path),
        MediaKind::Video => from_video(path, platform, options),
        MediaKind::Sidecar | MediaKind::Other => Err(ThumbError::new(code::UNSUPPORTED, "")),
    }))
    .unwrap_or_else(|_| Err(ThumbError::new(code::DECODE_FAILED, "decoder panicked")))
}

/// 缩小、转正、编码出两档。
fn finish(image: Rgb, orientation: u16, origin: Origin) -> Result<ThumbSet, ThumbError> {
    let fail = |e: String| ThumbError::new(code::DECODE_FAILED, e);
    let large = raster::orient(raster::fit(image, TIERS[1]).map_err(fail)?, orientation);
    let large_jpeg = raster::encode(&large, QUALITY).map_err(fail)?;
    let (width, height) = (large.width, large.height);
    let small = raster::fit(large, TIERS[0]).map_err(fail)?;
    Ok(ThumbSet {
        small: raster::encode(&small, QUALITY).map_err(fail)?,
        large: large_jpeg,
        width,
        height,
        origin,
    })
}

fn exif_orientation(data: &[u8], name: &str) -> Option<u16> {
    media::read_info_from(&mut Cursor::new(data), data.len() as u64, name)
        .ok()
        .and_then(|i| i.orientation)
}

fn from_jpeg(path: &Path) -> Result<ThumbSet, ThumbError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len == 0 {
        return Err(ThumbError::new(code::EMPTY, ""));
    }
    if len > MAX_SOURCE_BYTES {
        return Err(ThumbError::new(code::TOO_LARGE, len.to_string()));
    }
    let mut data = Vec::with_capacity(len as usize);
    file.read_to_end(&mut data)?;
    let image = raster::decode_scaled(&data, TIERS[1])
        .map_err(|e| ThumbError::new(code::DECODE_FAILED, e))?;
    let orientation = exif_orientation(&data, "a.jpg").unwrap_or(1);
    finish(image, orientation, Origin::Jpeg)
}

fn from_raw(path: &Path) -> Result<ThumbSet, ThumbError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len == 0 {
        return Err(ThumbError::new(code::EMPTY, ""));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // 方向以 RAW 容器记录的为准（内嵌预览的像素通常没有转过）。
    let container = media::read_info_from(&mut file, len, &name)?.orientation;
    let previews = preview::read_previews_from(&mut file, len)?;
    // 够大的里面挑最小的（解码最快）；都不够大就从大到小试。
    let enough = previews
        .iter()
        .filter(|p| p.long_edge() >= TIERS[1])
        .min_by_key(|p| u64::from(p.width) * u64::from(p.height));
    let order = enough
        .into_iter()
        .chain(previews.iter().filter(|p| Some(*p) != enough));
    let mut failure = None;
    for p in order {
        if p.len > MAX_SOURCE_BYTES {
            continue;
        }
        file.seek(SeekFrom::Start(p.offset))?;
        let mut data = vec![0u8; p.len as usize];
        file.read_exact(&mut data)?;
        match raster::decode_scaled(&data, TIERS[1]) {
            Ok(image) => {
                let orientation = container
                    .or_else(|| exif_orientation(&data, "a.jpg"))
                    .unwrap_or(1);
                return finish(image, orientation, Origin::RawPreview);
            }
            Err(e) => failure = Some(ThumbError::new(code::DECODE_FAILED, e)),
        }
    }
    Err(failure.unwrap_or_else(|| ThumbError::new(code::NO_PREVIEW, "")))
}

fn from_video(
    path: &Path,
    platform: &dyn Platform,
    options: Options,
) -> Result<ThumbSet, ThumbError> {
    let len = File::open(path)?.metadata()?.len();
    if len == 0 {
        return Err(ThumbError::new(code::EMPTY, ""));
    }
    let (image, origin) = video::frame(path, platform, TIERS[1], options.allow_ffmpeg)
        .map_err(|e| ThumbError::new(code::VIDEO_FAILED, e))?;
    // 两个来源给出的画面都已经按视频的旋转标记转正。
    finish(image, 1, origin)
}

/// 正式缩略图出来之前先显示的小图：文件头部 EXIF 里内嵌的缩略图，转正后返回。只读文件
/// 开头的一小段；没有返回 `None`。
pub fn placeholder(path: &Path, kind: MediaKind) -> Option<Vec<u8>> {
    if !matches!(kind, MediaKind::Jpeg | MediaKind::Raw) {
        return None;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let info = media::read_info(path).ok()?;
        let data = media::read_thumbnail(path, info.thumbnail?).ok()??;
        let orientation = info.orientation.unwrap_or(1);
        if orientation == 1 {
            return Some(data);
        }
        let image = raster::decode_scaled(&data, TIERS[0]).ok()?;
        raster::encode(&raster::orient(image, orientation), QUALITY).ok()
    }))
    .ok()
    .flatten()
}
