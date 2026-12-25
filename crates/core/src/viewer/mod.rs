//! 全屏预览用的图片（第二轮 P8，R12.1–R12.5）：本模块决定 **100% 查看时显示哪张图**
//! 和生成「屏幕档」预览；后台调度见 [`service`]。
//!
//! # RAW 的清晰度来源
//!
//! 100% 查看要能判断对焦。依次尝试，取第一个「够清晰」的（长边不小于传感器长边的
//! [`MIN_SENSOR_PERCENT`]%）：
//!
//! 1. RAW 里最大的内嵌预览（[`FullKind::Embedded`]）；
//! 2. 同一次拍摄的 JPEG（[`FullKind::PairedJpeg`]，界面标注「显示的是同名 JPEG」）；
//! 3. Windows 自带的解码器（[`FullKind::Wic`]，装了 RAW 图像扩展的电脑才有）；
//! 4. 都不行就显示手头最大的一张，并**明确标注**分辨率有限（[`FullKind::Limited`]）。
//!
//! 传感器尺寸认不出来时不能判断「够不够」：只有比内嵌预览更大的 JPEG / 解码结果才采用，
//! 否则按「有限」标注。
//!
//! # 不变量
//!
//! - 对源文件**只读**。内嵌预览需要转正时，只在**内存里的副本**上写 EXIF 方向标记
//!   （[`with_orientation`]），像素不重新压缩。
//! - 损坏的数据只会得到带稳定代码的错误，不能让程序崩溃。

pub mod service;

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use cardcopy_platform::Platform;

use crate::media::preview::{self, Preview};
use crate::media::{self, MediaInfo, MediaKind};
use crate::thumbs::raster::{self, Rgb};
use crate::thumbs::{ThumbError, code};

/// 「够清晰」的下限：长边相对传感器长边的百分比。
pub const MIN_SENSOR_PERCENT: u32 = 60;
/// 屏幕档长边的范围。
pub const SCREEN_EDGE_RANGE: (u32, u32) = (640, 4096);
const SCREEN_QUALITY: u8 = 88;
const DECODED_QUALITY: u8 = 92;
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;

/// 100% 查看用的图是从哪里来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullKind {
    /// JPEG 原文件。
    Original,
    /// RAW 里的内嵌预览。
    Embedded,
    /// 同一次拍摄的 JPEG。
    PairedJpeg,
    /// 系统解码器解出的 RAW。
    Wic,
    /// 手头最大的一张，分辨率不够判断对焦。
    Limited,
}

impl FullKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FullKind::Original => "original",
            FullKind::Embedded => "embedded",
            FullKind::PairedJpeg => "paired_jpeg",
            FullKind::Wic => "wic",
            FullKind::Limited => "limited",
        }
    }

    /// 要在画面上说明的情况（语言文件里的键）。
    pub fn note_code(self) -> Option<&'static str> {
        match self {
            FullKind::PairedJpeg => Some("viewer.note.paired_jpeg"),
            FullKind::Limited => Some("viewer.note.limited"),
            FullKind::Original | FullKind::Embedded | FullKind::Wic => None,
        }
    }
}

/// 100% 查看用的图。
#[derive(Debug, Clone)]
pub struct FullImage {
    pub kind: FullKind,
    /// 一张完整的 JPEG；浏览器按里面的 EXIF 方向显示。
    pub jpeg: Vec<u8>,
    /// 转正后的像素宽高。
    pub width: u32,
    pub height: u32,
    /// 用了同名 JPEG 时它的文件名。
    pub paired: Option<String>,
}

fn fail(code: &'static str, detail: impl Into<String>) -> ThumbError {
    ThumbError {
        code,
        detail: detail.into(),
    }
}

fn read_all(path: &Path) -> Result<Vec<u8>, ThumbError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len == 0 {
        return Err(fail(code::EMPTY, ""));
    }
    if len > MAX_SOURCE_BYTES {
        return Err(fail(code::TOO_LARGE, len.to_string()));
    }
    let mut data = Vec::with_capacity(len as usize);
    file.read_to_end(&mut data)?;
    Ok(data)
}

fn info_of(data: &[u8]) -> Option<MediaInfo> {
    media::read_info_from(&mut Cursor::new(data), data.len() as u64, "a.jpg").ok()
}

fn swaps(orientation: u16) -> bool {
    (5..=8).contains(&orientation)
}

fn oriented((w, h): (u32, u32), orientation: u16) -> (u32, u32) {
    if swaps(orientation) { (h, w) } else { (w, h) }
}

/// 让一张内存里的 JPEG 带上给定的 EXIF 方向（只改元数据，不重新压缩）。本来就对时原样
/// 返回。
pub fn with_orientation(mut jpeg: Vec<u8>, orientation: u16) -> Vec<u8> {
    let own = info_of(&jpeg).and_then(|i| i.orientation);
    if own.unwrap_or(1) == orientation || !jpeg.starts_with(&[0xFF, 0xD8]) {
        return jpeg;
    }
    if own.is_some() && patch_orientation(&mut jpeg, orientation) {
        return jpeg;
    }
    // 在最前面插一个只有方向标记的 Exif 段（解码器认第一个）。
    let mut segment = vec![0xFF, 0xE1, 0, 34];
    segment.extend(b"Exif\0\0");
    segment.extend(b"MM\0\x2a\0\0\0\x08");
    segment.extend(1u16.to_be_bytes());
    segment.extend(0x0112u16.to_be_bytes());
    segment.extend(3u16.to_be_bytes());
    segment.extend(1u32.to_be_bytes());
    segment.extend(orientation.to_be_bytes());
    segment.extend([0, 0, 0, 0, 0, 0]);
    jpeg.splice(2..2, segment);
    jpeg
}

/// 改第一个 Exif 段 IFD0 里已有的方向值。
fn patch_orientation(jpeg: &mut [u8], orientation: u16) -> bool {
    let mut pos = 2;
    while pos + 10 <= jpeg.len() && jpeg[pos] == 0xFF {
        let len = usize::from(u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]));
        if jpeg[pos + 1] == 0xE1 && &jpeg[pos + 4..pos + 10] == b"Exif\0\0" {
            let tiff = pos + 10;
            let end = (pos + 2 + len).min(jpeg.len());
            let Some(body) = jpeg.get_mut(tiff..end) else {
                return false;
            };
            let big = body.starts_with(b"MM");
            let u16_at = |b: &[u8], at: usize| {
                b.get(at..at + 2).map(|v| {
                    if big {
                        u16::from_be_bytes([v[0], v[1]])
                    } else {
                        u16::from_le_bytes([v[0], v[1]])
                    }
                })
            };
            let Some(ifd) = body.get(4..8).map(|v| {
                let v = [v[0], v[1], v[2], v[3]];
                if big {
                    u32::from_be_bytes(v) as usize
                } else {
                    u32::from_le_bytes(v) as usize
                }
            }) else {
                return false;
            };
            let Some(count) = u16_at(body, ifd) else {
                return false;
            };
            for i in 0..usize::from(count) {
                let entry = ifd + 2 + i * 12;
                if u16_at(body, entry) == Some(0x0112) && u16_at(body, entry + 2) == Some(3) {
                    let bytes = if big {
                        orientation.to_be_bytes()
                    } else {
                        orientation.to_le_bytes()
                    };
                    let Some(value) = body.get_mut(entry + 8..entry + 10) else {
                        return false;
                    };
                    value.copy_from_slice(&bytes);
                    return true;
                }
            }
            return false;
        }
        pos += 2 + len;
    }
    false
}

/// 两个文件是不是同一次拍摄：同一目录、同一主文件名由调用方保证，这里排除「编号撞车」的
/// 情况——两边都记了拍摄时间或机型却对不上。
fn same_shot(raw: &MediaInfo, jpeg: &MediaInfo) -> bool {
    let times = match (&raw.capture, &jpeg.capture) {
        (Some(a), Some(b)) => {
            a.naive.format("%F %T").to_string() == b.naive.format("%F %T").to_string()
        }
        _ => true,
    };
    let models = match (&raw.camera.model, &jpeg.camera.model) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    times && models
}

struct RawFile {
    file: File,
    info: MediaInfo,
    /// 从大到小。
    previews: Vec<Preview>,
    sensor: Option<(u32, u32)>,
}

impl RawFile {
    fn open(path: &Path) -> Result<RawFile, ThumbError> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if len == 0 {
            return Err(fail(code::EMPTY, ""));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let info = media::read_info_from(&mut file, len, &name)?;
        let previews = preview::read_previews_from(&mut file, len)?;
        let mut sensor = preview::sensor_size_from(&mut file, len)?;
        // CR3 的传感器尺寸写在 CMT 里；比内嵌预览还小的不是传感器尺寸。
        if sensor.is_none()
            && let (Some(w), Some(h)) = (info.width, info.height)
            && previews.first().is_none_or(|p| w.max(h) > p.long_edge())
        {
            sensor = Some((w, h));
        }
        Ok(RawFile {
            file,
            info,
            previews,
            sensor,
        })
    }

    /// 长边为 `long` 的图能不能用来判断对焦。传感器尺寸未知时返回 `false`。
    fn sharp_enough(&self, long: u32) -> bool {
        self.sensor.is_some_and(|(w, h)| {
            u64::from(long) * 100 >= u64::from(w.max(h)) * u64::from(MIN_SENSOR_PERCENT)
        })
    }

    /// 够清晰；或者传感器尺寸未知、但比所有内嵌预览都大。
    fn acceptable(&self, long: u32) -> bool {
        match self.sensor {
            Some(_) => self.sharp_enough(long),
            None => self.previews.first().is_some_and(|p| long > p.long_edge()),
        }
    }

    fn preview_bytes(&mut self, p: Preview) -> Result<Vec<u8>, ThumbError> {
        if p.len > MAX_SOURCE_BYTES {
            return Err(fail(code::TOO_LARGE, p.len.to_string()));
        }
        self.file.seek(SeekFrom::Start(p.offset))?;
        let mut data = vec![0u8; p.len as usize];
        self.file.read_exact(&mut data)?;
        Ok(data)
    }

    /// 内嵌预览该按什么方向显示：以 RAW 容器记的为准，没有再看预览自己的。
    fn orientation_of(&self, preview: &[u8]) -> u16 {
        self.info
            .orientation
            .or_else(|| info_of(preview).and_then(|i| i.orientation))
            .unwrap_or(1)
    }

    fn embedded(&mut self, p: Preview, kind: FullKind) -> Result<FullImage, ThumbError> {
        let data = self.preview_bytes(p)?;
        let orientation = self.orientation_of(&data);
        let (width, height) = oriented((p.width, p.height), orientation);
        Ok(FullImage {
            kind,
            jpeg: with_orientation(data, orientation),
            width,
            height,
            paired: None,
        })
    }
}

/// JPEG 原文件作为 100% 图。
fn jpeg_file(path: &Path, kind: FullKind) -> Result<FullImage, ThumbError> {
    let jpeg = read_all(path)?;
    let size = preview::jpeg_size(path)?
        .ok_or_else(|| fail(code::DECODE_FAILED, "not a displayable JPEG"))?;
    let orientation = info_of(&jpeg).and_then(|i| i.orientation).unwrap_or(1);
    let (width, height) = oriented(size, orientation);
    Ok(FullImage {
        kind,
        jpeg,
        width,
        height,
        paired: None,
    })
}

/// 系统解码器的结果转成 100% 图。有的解码器已经按方向转过，有的没有：按画面是横是竖
/// 判断。
fn decoded(raw: &RawFile, path: &Path, platform: &dyn Platform) -> Option<FullImage> {
    let image = match platform.decode_image(path) {
        Ok(image) => image,
        Err(e) => {
            tracing::debug!("system decoder failed: {}: {e}", path.display());
            return None;
        }
    };
    let mut rgb = Rgb {
        width: image.width,
        height: image.height,
        data: image.rgb,
    };
    if rgb.data.len() as u64 != u64::from(rgb.width) * u64::from(rgb.height) * 3 {
        return None;
    }
    let orientation = raw.info.orientation.unwrap_or(1);
    if swaps(orientation)
        && let Some((w, h)) = raw.sensor
        && (rgb.width > rgb.height) == (w > h)
    {
        rgb = raster::orient(rgb, orientation);
    }
    let jpeg = raster::encode(&rgb, DECODED_QUALITY).ok()?;
    Some(FullImage {
        kind: FullKind::Wic,
        jpeg,
        width: rgb.width,
        height: rgb.height,
        paired: None,
    })
}

fn full_raw(
    path: &Path,
    pair: Option<&Path>,
    platform: &dyn Platform,
) -> Result<FullImage, ThumbError> {
    let mut raw = RawFile::open(path)?;
    let largest = raw.previews.first().copied();
    if let Some(p) = largest
        && raw.sharp_enough(p.long_edge())
    {
        return raw.embedded(p, FullKind::Embedded);
    }
    // 同名 JPEG：读不出来就当没有。
    let paired = pair.and_then(|pair| {
        let info = media::read_info(pair).ok()?;
        if !same_shot(&raw.info, &info) {
            return None;
        }
        let mut image = jpeg_file(pair, FullKind::PairedJpeg).ok()?;
        image.paired = pair.file_name().map(|n| n.to_string_lossy().into_owned());
        Some(image)
    });
    let long = |i: &FullImage| i.width.max(i.height);
    if let Some(image) = &paired
        && raw.acceptable(long(image))
    {
        return Ok(image.clone());
    }
    let wic = decoded(&raw, path, platform);
    if let Some(image) = &wic
        && raw.acceptable(long(image))
    {
        return Ok(image.clone());
    }
    // 都不够：给手头最大的一张，标注分辨率有限。
    let embedded_long = largest.map_or(0, |p| p.long_edge());
    let other = [paired, wic]
        .into_iter()
        .flatten()
        .filter(|i| long(i) > embedded_long)
        .max_by_key(long);
    if let Some(mut image) = other {
        image.kind = FullKind::Limited;
        return Ok(image);
    }
    match largest {
        Some(p) => raw.embedded(p, FullKind::Limited),
        None => Err(fail(code::NO_PREVIEW, "")),
    }
}

/// 100% 查看用的图。`pair` 是同一目录里同一主文件名的 JPEG（只对 RAW 有用）。
pub fn full_image(
    path: &Path,
    kind: MediaKind,
    pair: Option<&Path>,
    platform: &dyn Platform,
) -> Result<FullImage, ThumbError> {
    catch_unwind(AssertUnwindSafe(|| match kind {
        MediaKind::Jpeg => jpeg_file(path, FullKind::Original),
        MediaKind::Raw => full_raw(path, pair, platform),
        _ => Err(fail(code::UNSUPPORTED, "")),
    }))
    .unwrap_or_else(|_| Err(fail(code::DECODE_FAILED, "decoder panicked")))
}

/// 缩到屏幕大小、转正、重新编码。
fn fit_to_screen(jpeg: &[u8], orientation: u16, edge: u32) -> Result<Vec<u8>, ThumbError> {
    let bad = |e: String| fail(code::DECODE_FAILED, e);
    let image = raster::decode_scaled(jpeg, edge).map_err(bad)?;
    let image = raster::orient(raster::fit(image, edge).map_err(bad)?, orientation);
    raster::encode(&image, SCREEN_QUALITY).map_err(bad)
}

fn screen_raw(
    path: &Path,
    pair: Option<&Path>,
    platform: &dyn Platform,
    edge: u32,
) -> Result<Vec<u8>, ThumbError> {
    let mut raw = RawFile::open(path)?;
    // 够铺满屏幕、或本身就够判断对焦的内嵌预览直接用（够大的里面挑最小的，解码快）。
    let enough = raw
        .previews
        .iter()
        .rev()
        .find(|p| p.long_edge() >= edge)
        .or_else(|| {
            raw.previews
                .first()
                .filter(|p| raw.sharp_enough(p.long_edge()))
        })
        .copied();
    if let Some(p) = enough {
        let data = raw.preview_bytes(p)?;
        let orientation = raw.orientation_of(&data);
        return fit_to_screen(&data, orientation, edge);
    }
    // 内嵌预览太小：走和 100% 一样的来源。
    let full = full_raw(path, pair, platform)?;
    let orientation = info_of(&full.jpeg).and_then(|i| i.orientation).unwrap_or(1);
    fit_to_screen(&full.jpeg, orientation, edge)
}

/// 适应屏幕用的预览：长边不超过 `edge`（不放大），已经转正。
pub fn screen_image(
    path: &Path,
    kind: MediaKind,
    pair: Option<&Path>,
    platform: &dyn Platform,
    edge: u32,
) -> Result<Vec<u8>, ThumbError> {
    let edge = edge.clamp(SCREEN_EDGE_RANGE.0, SCREEN_EDGE_RANGE.1);
    catch_unwind(AssertUnwindSafe(|| match kind {
        MediaKind::Jpeg => {
            let data = read_all(path)?;
            let orientation = info_of(&data).and_then(|i| i.orientation).unwrap_or(1);
            fit_to_screen(&data, orientation, edge)
        }
        MediaKind::Raw => screen_raw(path, pair, platform, edge),
        _ => Err(fail(code::UNSUPPORTED, "")),
    }))
    .unwrap_or_else(|_| Err(fail(code::DECODE_FAILED, "decoder panicked")))
}

/// 打开着的文件夹里找同名 JPEG 时用：`candidate` 是不是 `raw` 的同目录、同主文件名的
/// JPEG。两个参数都是相对打开的文件夹、用 `/` 分隔的路径。
pub fn is_pair_path(raw: &str, candidate: &str) -> bool {
    let split = |p: &str| {
        let (dir, name) = p.rsplit_once('/').unwrap_or(("", p));
        let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
        (dir.to_lowercase(), stem.to_lowercase())
    };
    MediaKind::of_name(candidate) == MediaKind::Jpeg && split(raw) == split(candidate)
}

/// 找同一目录里 `raw` 的同名 JPEG（按常见扩展名直接查磁盘；测试和命令行用）。
pub fn sibling_jpeg(raw: &Path) -> io::Result<Option<PathBuf>> {
    for ext in ["jpg", "JPG", "jpeg", "JPEG"] {
        let candidate = raw.with_extension(ext);
        if candidate.try_exists()? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_jpeg() -> Vec<u8> {
        raster::encode(
            &Rgb {
                width: 40,
                height: 20,
                data: vec![90; 40 * 20 * 3],
            },
            80,
        )
        .unwrap()
    }

    fn orientation(jpeg: &[u8]) -> Option<u16> {
        info_of(jpeg).and_then(|i| i.orientation)
    }

    #[test]
    fn orientation_is_added_or_patched_without_touching_pixels() {
        let plain = plain_jpeg();
        assert_eq!(with_orientation(plain.clone(), 1), plain);
        let turned = with_orientation(plain.clone(), 6);
        assert_eq!(orientation(&turned), Some(6));
        assert!(turned.ends_with(&plain[2..]), "只插了一个段");
        // 已经有方向标记的原地改，长度不变。
        let again = with_orientation(turned.clone(), 8);
        assert_eq!(orientation(&again), Some(8));
        assert_eq!(again.len(), turned.len());
        let back = with_orientation(again, 1);
        assert_eq!(orientation(&back), Some(1));
        assert_eq!(
            raster::decode_scaled(&back, 4000).unwrap(),
            raster::decode_scaled(&plain, 4000).unwrap()
        );
    }

    #[test]
    fn pair_means_same_folder_and_stem() {
        assert!(is_pair_path("a/DSCF1.RAF", "a/dscf1.JPG"));
        assert!(is_pair_path("DSCF1.RAF", "DSCF1.jpeg"));
        for no in ["b/DSCF1.JPG", "a/DSCF2.JPG", "a/DSCF1.MOV", "DSCF1.JPG"] {
            assert!(!is_pair_path("a/DSCF1.RAF", no), "{no}");
        }
    }
}
