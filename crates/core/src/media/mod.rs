//! 读照片和视频里记录的拍摄时间、相机等信息（第二轮 P3；备份识别和选片也用它）。
//!
//! # 不变量
//!
//! - **只读**，且每个文件最多读 [`READ_BUDGET`] 字节（R4.4：不为了看信息把整张卡读一遍）。
//! - 读不出时间**不算错误**：`capture` 为 `None`，`missing` 给出原因。只有打不开文件或
//!   读取出错才返回 `Err`（调用方据此判断卡是否被拔掉）。
//! - 拍摄时间只认相机记录的字段（EXIF `DateTimeOriginal` / `DateTimeDigitized`、视频
//!   `mvhd`）。不用 EXIF `DateTime`（修图软件会改它），也不用文件修改时间（不可靠，
//!   见需求 2.3）。
//!
//! 解析是自己实现的：现成的库读 TIFF 系 RAW 时要读整个文件，或给不出内嵌缩略图的位置。

mod containers;
pub mod preview;
mod reader;
mod tiff;
mod xmp;

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use chrono::{FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::quickkey::{self, QuickKey};

pub(crate) use containers::CANON_UUID;
pub use reader::{HEAD_BYTES, READ_BUDGET};
pub use xmp::xmp_packets;

/// 按扩展名认出的文件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaKind {
    Jpeg,
    /// RAF / NEF / ARW / CR2 / CR3 / DNG。
    Raw,
    /// MOV / MP4。
    Video,
    /// XMP。
    Sidecar,
    #[default]
    Other,
}

impl MediaKind {
    pub fn of_name(name: &str) -> MediaKind {
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => MediaKind::Jpeg,
            "raf" | "nef" | "arw" | "cr2" | "cr3" | "dng" => MediaKind::Raw,
            "mov" | "mp4" => MediaKind::Video,
            "xmp" => MediaKind::Sidecar,
            _ => MediaKind::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Jpeg => "jpeg",
            MediaKind::Raw => "raw",
            MediaKind::Video => "video",
            MediaKind::Sidecar => "sidecar",
            MediaKind::Other => "other",
        }
    }
}

/// 拍摄时间取自哪个字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSource {
    ExifOriginal,
    ExifDigitized,
    /// MOV / MP4 的 `mvhd`（UTC）。
    VideoHeader,
}

/// 文件里记录的拍摄时间，原样保存，换算见 [`crate::timeline`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureTime {
    /// 记录的钟面时间（含亚秒）。
    pub naive: NaiveDateTime,
    /// 记录的时区偏移；没有记录时为 `None`。视频时间是 UTC，这里是 +00:00。
    pub offset: Option<FixedOffset>,
    /// 亚秒字段的原始数字。
    pub subsec: Option<String>,
    pub source: TimeSource,
}

/// 读不到拍摄时间的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingTime {
    /// 这类文件不解析（sidecar、其它格式）。
    Unsupported,
    /// 文件开头不是认识的格式（损坏或扩展名不符）。
    BadHeader,
    /// 格式认识，但里面没有可用的拍摄时间。
    NoTime,
    /// 读取出错。
    ReadError,
}

impl MissingTime {
    /// 稳定代码（同时是语言文件里的键）。
    pub fn code(self) -> &'static str {
        match self {
            MissingTime::Unsupported => "capture.unsupported",
            MissingTime::BadHeader => "capture.bad_header",
            MissingTime::NoTime => "capture.no_time",
            MissingTime::ReadError => "capture.read_error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CameraTags {
    pub make: Option<String>,
    pub model: Option<String>,
    /// 机身序列号。
    pub serial: Option<String>,
}

/// 内嵌缩略图（一张完整的小 JPEG）在文件里的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThumbRef {
    pub offset: u64,
    pub len: u32,
}

/// 一个文件里读到的信息。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaInfo {
    pub kind: MediaKind,
    pub capture: Option<CaptureTime>,
    /// `capture` 为 `None` 时的原因。
    pub missing: Option<MissingTime>,
    pub camera: CameraTags,
    pub lens: Option<String>,
    /// 焦距（毫米）。
    pub focal_length: Option<f64>,
    pub f_number: Option<f64>,
    /// 快门时间（分子, 分母），单位秒。
    pub exposure: Option<(u32, u32)>,
    pub iso: Option<u32>,
    /// EXIF 方向（1–8）。
    pub orientation: Option<u16>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    /// EXIF `Rating`（`0x4746`）。
    pub exif_rating: Option<u32>,
    pub thumbnail: Option<ThumbRef>,
    /// 开头 `min(64 KB, 文件大小)` 字节的 BLAKE3；没读过为 `None`。
    pub head_hash: Option<[u8; 32]>,
    /// 解析拍摄信息实际读取的字节数。
    pub bytes_read: u64,
    /// 快速指纹；只有 [`read_info_keyed`] 会算。
    pub quick_key: Option<QuickKey>,
    /// 为快速指纹另外读的结尾字节数。
    pub key_bytes_read: u64,
}

/// TIFF 里取到的原始字段。
#[derive(Debug, Default)]
pub(crate) struct ExifTags {
    make: Option<String>,
    model: Option<String>,
    serial: Option<String>,
    lens: Option<String>,
    orientation: Option<u32>,
    original: Option<String>,
    original_offset: Option<String>,
    original_subsec: Option<String>,
    digitized: Option<String>,
    digitized_offset: Option<String>,
    digitized_subsec: Option<String>,
    focal_length: Option<(u32, u32)>,
    f_number: Option<(u32, u32)>,
    exposure: Option<(u32, u32)>,
    iso: Option<u32>,
    pixel_width: Option<u32>,
    pixel_height: Option<u32>,
    image_width: Option<u32>,
    image_height: Option<u32>,
    rating: Option<u32>,
}

impl ExifTags {
    fn apply(self, info: &mut MediaInfo) {
        let ratio = |(n, d): (u32, u32)| f64::from(n) / f64::from(d);
        let capture = capture_from(
            self.original,
            self.original_offset,
            self.original_subsec,
            TimeSource::ExifOriginal,
        )
        .or_else(|| {
            capture_from(
                self.digitized,
                self.digitized_offset,
                self.digitized_subsec,
                TimeSource::ExifDigitized,
            )
        });
        info.capture = capture;
        info.camera = CameraTags {
            make: self.make,
            model: self.model,
            serial: self.serial,
        };
        info.lens = self.lens;
        info.focal_length = self.focal_length.map(ratio);
        info.f_number = self.f_number.map(ratio);
        info.exposure = self.exposure;
        info.iso = self.iso;
        info.orientation = self
            .orientation
            .and_then(|o| u16::try_from(o).ok())
            .filter(|o| (1..=8).contains(o));
        info.width = self.pixel_width.or(self.image_width);
        info.height = self.pixel_height.or(self.image_height);
        info.exif_rating = self.rating;
    }
}

fn capture_from(
    text: Option<String>,
    offset: Option<String>,
    subsec: Option<String>,
    source: TimeSource,
) -> Option<CaptureTime> {
    let mut naive = parse_exif_datetime(&text?)?;
    let subsec = subsec.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    if let Some(digits) = &subsec {
        let nanos = format!("{digits:0<9}")[..9].parse().unwrap_or(0);
        naive = naive.with_nanosecond(nanos).unwrap_or(naive);
    }
    Some(CaptureTime {
        naive,
        offset: offset.as_deref().and_then(parse_offset),
        subsec,
        source,
    })
}

/// `2026:11:28 08:30:14`。相机没设时间时常见的全 0 或空格写法返回 `None`。
fn parse_exif_datetime(s: &str) -> Option<NaiveDateTime> {
    let mut parts = s
        .split([':', ' ', '-', 'T'])
        .filter(|p| !p.is_empty())
        .map(|p| p.parse::<u32>().ok());
    let mut next = || parts.next().flatten();
    let (y, mo, d) = (next()?, next()?, next()?);
    let (h, mi, sec) = (next()?, next()?, next()?);
    if !(1900..=9999).contains(&y) {
        return None;
    }
    Some(NaiveDateTime::new(
        NaiveDate::from_ymd_opt(y as i32, mo, d)?,
        NaiveTime::from_hms_opt(h, mi, sec)?,
    ))
}

/// `+08:00`、`-06:00`。
pub fn parse_offset(s: &str) -> Option<FixedOffset> {
    let s = s.trim();
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    let (h, m) = rest.split_once(':')?;
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    if !(0..=14).contains(&h) || !(0..60).contains(&m) {
        return None;
    }
    FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}

/// 从任意可定位的数据里读信息。`name` 只用来按扩展名决定要不要解析。
pub fn read_info_from<R: Read + Seek>(
    source: &mut R,
    len: u64,
    name: &str,
) -> io::Result<MediaInfo> {
    let kind = MediaKind::of_name(name);
    let mut info = MediaInfo {
        kind,
        ..Default::default()
    };
    let mut r = reader::BoundedReader::new(source, len)?;
    parse_into(&mut r, &mut info)?;
    Ok(info)
}

/// 用已经读好开头的有界读取器解析。
fn parse_into<R: Read + Seek>(
    r: &mut reader::BoundedReader<'_, R>,
    info: &mut MediaInfo,
) -> io::Result<()> {
    info.head_hash = Some(*blake3::hash(r.head()).as_bytes());
    let parsed = match info.kind {
        MediaKind::Jpeg | MediaKind::Raw | MediaKind::Video => containers::parse(r, info),
        MediaKind::Sidecar | MediaKind::Other => {
            info.missing = Some(MissingTime::Unsupported);
            info.bytes_read = r.bytes_read();
            return Ok(());
        }
    };
    info.bytes_read = r.bytes_read();
    if let Some(e) = r.take_error() {
        return Err(e);
    }
    if info.capture.is_none() {
        info.missing = Some(if parsed {
            MissingTime::NoTime
        } else {
            MissingTime::BadHeader
        });
    }
    Ok(())
}

/// 与 [`read_info_from`] 一样，另外读结尾一段算出快速指纹（[`MediaInfo::quick_key`]）。
/// 开头那一段只读一次。结尾读不出来时拍摄信息照常返回，只是没有指纹。
pub fn read_info_keyed_from<R: Read + Seek>(
    source: &mut R,
    len: u64,
    name: &str,
) -> io::Result<MediaInfo> {
    let mut info = MediaInfo {
        kind: MediaKind::of_name(name),
        ..Default::default()
    };
    let head = {
        let mut r = reader::BoundedReader::new(source, len)?;
        parse_into(&mut r, &mut info)?;
        r.into_head()
    };
    if head.len() == quickkey::span_len(len)
        && let Ok(tail) = quickkey::read_tail(source, len)
    {
        info.quick_key = Some(QuickKey::new(len, &head, &tail));
        info.key_bytes_read = tail.len() as u64;
    }
    Ok(info)
}

fn open_named(path: &Path) -> io::Result<(File, u64, String)> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok((file, len, name))
}

/// 打开并读取一个文件的信息（只读）。
pub fn read_info(path: &Path) -> io::Result<MediaInfo> {
    let (mut file, len, name) = open_named(path)?;
    read_info_from(&mut file, len, &name)
}

/// 打开并读取一个文件的信息和快速指纹（只读）。
pub fn read_info_keyed(path: &Path) -> io::Result<MediaInfo> {
    let (mut file, len, name) = open_named(path)?;
    read_info_keyed_from(&mut file, len, &name)
}

/// 读出内嵌缩略图。内容不是 JPEG 时返回 `None`。
pub fn read_thumbnail(path: &Path, thumb: ThumbRef) -> io::Result<Option<Vec<u8>>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(thumb.offset))?;
    let mut buf = Vec::with_capacity(thumb.len as usize);
    file.take(u64::from(thumb.len)).read_to_end(&mut buf)?;
    Ok(buf.starts_with(&[0xFF, 0xD8]).then_some(buf))
}

/// 把一张 JPEG 写成界面能直接显示的 `data:` 地址。
pub fn jpeg_data_uri(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(23 + data.len().div_ceil(3) * 4);
    out.push_str("data:image/jpeg;base64,");
    for chunk in data.chunks(3) {
        let mut word = [0u8; 3];
        word[..chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes([0, word[0], word[1], word[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(bits >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_times_and_offsets() {
        let t = parse_exif_datetime("2026:11:28 08:30:14").unwrap();
        assert_eq!(t.to_string(), "2026-11-28 08:30:14");
        for bad in [
            "0000:00:00 00:00:00",
            "    :  :     :  :  ",
            "2026:13:01 00:00:00",
            "2026:11:28",
            "",
        ] {
            assert!(parse_exif_datetime(bad).is_none(), "{bad:?}");
        }
        assert_eq!(parse_offset("+08:00").unwrap().local_minus_utc(), 8 * 3600);
        assert_eq!(parse_offset("-06:30").unwrap().local_minus_utc(), -23400);
        for bad in ["   :  ", "+25:00", "08:00", "+08", ""] {
            assert!(parse_offset(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn data_uri_is_standard_base64() {
        for (input, expected) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (&[0xFF, 0xD8, 0xFF, 0xE0], "/9j/4A=="),
        ] {
            assert_eq!(
                jpeg_data_uri(input),
                format!("data:image/jpeg;base64,{expected}")
            );
        }
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(MediaKind::of_name("A.JpG"), MediaKind::Jpeg);
        for raw in ["a.raf", "a.NEF", "a.arw", "a.cr2", "a.CR3", "a.dng"] {
            assert_eq!(MediaKind::of_name(raw), MediaKind::Raw, "{raw}");
        }
        assert_eq!(MediaKind::of_name("a.mov"), MediaKind::Video);
        assert_eq!(MediaKind::of_name("a.xmp"), MediaKind::Sidecar);
        assert_eq!(MediaKind::of_name("a.heic"), MediaKind::Other);
        assert_eq!(MediaKind::of_name("noext"), MediaKind::Other);
    }
}
