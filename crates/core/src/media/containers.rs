//! 各种文件容器里找拍摄信息：JPEG（APP1 EXIF）、富士 RAF（内嵌 JPEG）、TIFF 系 RAW、
//! 佳能 CR3（ISO BMFF 里的 CMT1 / CMT2）、MOV / MP4（`moov/mvhd`、`udta`）。
//!
//! 按**文件头**选择解析方法（扩展名写错的文件也能读对）。

use std::io::{Read, Seek};

use chrono::{DateTime, Utc};

use super::reader::BoundedReader;
use super::tiff::{Tiff, clean_text, tag};
use super::{CaptureTime, ExifTags, MediaInfo, ThumbRef, TimeSource};

/// 超过这个大小的内嵌图当作预览图而不是缩略图。
const MAX_THUMB_BYTES: u32 = 128 * 1024;
const MAX_JPEG_SEGMENTS: usize = 64;
const MAX_BOXES: usize = 512;
/// 自 1904-01-01 到 1970-01-01 的秒数（QuickTime 时间起点）。
const QUICKTIME_EPOCH_OFFSET: i64 = 2_082_844_800;
/// 早于 1990 年的视频时间视为没有写（很多软件填 0）。
const EARLIEST_VIDEO_UNIX: i64 = 631_152_000;
/// 佳能 CR3 元数据所在的 uuid 盒。
pub(crate) const CANON_UUID: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];

/// 认出了文件头返回 `true`（不代表一定读到了拍摄时间）。
pub(crate) fn parse<R: Read + Seek>(r: &mut BoundedReader<R>, info: &mut MediaInfo) -> bool {
    let head = r.head();
    if head.starts_with(&[0xFF, 0xD8]) {
        parse_jpeg(r, 0, info)
    } else if head.starts_with(b"FUJIFILMCCD-RAW") {
        parse_raf(r, info)
    } else if head.starts_with(&[b'I', b'I', 42, 0]) || head.starts_with(&[b'M', b'M', 0, 42]) {
        parse_tiff(r, 0, info)
    } else if head.get(4..8).is_some_and(is_bmff_first_box) {
        parse_bmff(r, info)
    } else {
        false
    }
}

fn is_bmff_first_box(kind: &[u8]) -> bool {
    // 老式 QuickTime 文件可以没有 ftyp。
    matches!(
        kind,
        b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip"
    )
}

fn be32(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

fn be64(b: &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(..8)?.try_into().ok()?))
}

// ---------- JPEG / RAF / TIFF ----------

fn parse_jpeg<R: Read + Seek>(r: &mut BoundedReader<R>, start: u64, info: &mut MediaInfo) -> bool {
    if r.read(start, 2).as_deref() != Some(&[0xFF, 0xD8]) {
        return false;
    }
    let mut pos = start + 2;
    for _ in 0..MAX_JPEG_SEGMENTS {
        let Some(h) = r.read(pos, 4) else { break };
        if h[0] != 0xFF {
            break;
        }
        let marker = h[1];
        if marker == 0xFF {
            pos += 1; // 填充字节
            continue;
        }
        // SOS / EOI：之后是图像数据。
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u64::from(u16::from_be_bytes([h[2], h[3]]));
        if len < 2 {
            break;
        }
        if marker == 0xE1 && r.read(pos + 4, 6).as_deref() == Some(b"Exif\0\0") {
            parse_tiff(r, pos + 10, info);
            break;
        }
        pos += 2 + len;
    }
    true
}

fn parse_raf<R: Read + Seek>(r: &mut BoundedReader<R>, info: &mut MediaInfo) -> bool {
    // 头部 0x54 处的大端 u32 是内嵌 JPEG 的偏移。
    if let Some(offset) = r.read(0x54, 4).and_then(|b| be32(&b)) {
        parse_jpeg(r, u64::from(offset), info);
    }
    true
}

fn parse_tiff<R: Read + Seek>(r: &mut BoundedReader<R>, base: u64, info: &mut MediaInfo) -> bool {
    let Some((t, first)) = Tiff::open(r, base) else {
        return false;
    };
    let mut tags = ExifTags::default();
    if let Some(ifd0) = t.ifd(r, first) {
        read_main_tags(r, &t, &ifd0, &mut tags);
        let exif = ifd0.get(tag::EXIF_IFD).copied();
        if let Some(exif) = exif
            && let Some(off) = t.uint(r, &exif)
            && let Some(sub) = t.ifd(r, off)
        {
            read_main_tags(r, &t, &sub, &mut tags);
        }
        if ifd0.next != 0
            && let Some(ifd1) = t.ifd(r, ifd0.next)
        {
            let offset = ifd1.get(tag::THUMB_OFFSET).copied();
            let length = ifd1.get(tag::THUMB_LENGTH).copied();
            let offset = offset.and_then(|e| t.uint(r, &e));
            let length = length.and_then(|e| t.uint(r, &e));
            if let (Some(o), Some(len)) = (offset, length)
                && len > 4
                && len <= MAX_THUMB_BYTES
                && t.base + u64::from(o) + u64::from(len) <= r.len()
            {
                info.thumbnail = Some(ThumbRef {
                    offset: t.base + u64::from(o),
                    len,
                });
            }
        }
    }
    tags.apply(info);
    true
}

/// 从一个 IFD 里取字段（IFD0 和 Exif IFD 用同一个函数：有些 DNG 把拍摄时间放在 IFD0，
/// CR3 的 CMT2 则是直接以 Exif IFD 开头的 TIFF）。已经取到的字段不覆盖。
fn read_main_tags<R: Read + Seek>(
    r: &mut BoundedReader<R>,
    t: &Tiff,
    ifd: &super::tiff::Ifd,
    out: &mut ExifTags,
) {
    macro_rules! take {
        ($field:ident, $tag:expr, $method:ident) => {
            if out.$field.is_none()
                && let Some(e) = ifd.get($tag).copied()
            {
                out.$field = t.$method(r, &e);
            }
        };
    }
    take!(make, tag::MAKE, ascii);
    take!(model, tag::MODEL, ascii);
    take!(serial, tag::BODY_SERIAL, ascii);
    take!(serial, tag::DNG_CAMERA_SERIAL, ascii);
    take!(lens, tag::LENS_MODEL, ascii);
    take!(orientation, tag::ORIENTATION, uint);
    take!(original, tag::DATE_TIME_ORIGINAL, ascii);
    take!(original_offset, tag::OFFSET_TIME_ORIGINAL, ascii);
    take!(original_subsec, tag::SUBSEC_ORIGINAL, ascii);
    take!(digitized, tag::DATE_TIME_DIGITIZED, ascii);
    take!(digitized_offset, tag::OFFSET_TIME_DIGITIZED, ascii);
    take!(digitized_subsec, tag::SUBSEC_DIGITIZED, ascii);
    take!(focal_length, tag::FOCAL_LENGTH, rational);
    take!(f_number, tag::F_NUMBER, rational);
    take!(exposure, tag::EXPOSURE_TIME, rational);
    take!(iso, tag::ISO, uint);
    take!(pixel_width, tag::PIXEL_X, uint);
    take!(pixel_height, tag::PIXEL_Y, uint);
    take!(image_width, tag::IMAGE_WIDTH, uint);
    take!(image_height, tag::IMAGE_HEIGHT, uint);
    take!(rating, tag::RATING, uint);
}

// ---------- ISO BMFF（MOV / MP4 / CR3） ----------

#[derive(Debug, Clone, Copy)]
pub(super) struct BoxHeader {
    pub kind: [u8; 4],
    /// 盒内容（不含头）的范围。
    pub body: u64,
    pub end: u64,
}

/// 列出 `[start, end)` 里的盒。只读盒头；遇到明显不合法的大小就停下。
pub(super) fn boxes<R: Read + Seek>(
    r: &mut BoundedReader<R>,
    start: u64,
    end: u64,
) -> Vec<BoxHeader> {
    let mut out = Vec::new();
    let mut pos = start;
    while out.len() < MAX_BOXES && pos.checked_add(8).is_some_and(|p| p <= end) {
        let Some(h) = r.read(pos, 8) else { break };
        let Some(small) = be32(&h) else { break };
        let kind = [h[4], h[5], h[6], h[7]];
        let (size, header) = match small {
            0 => (end - pos, 8),
            1 => match r.read(pos + 8, 8).and_then(|b| be64(&b)) {
                Some(s) => (s, 16),
                None => break,
            },
            s => (u64::from(s), 8),
        };
        if size < header {
            break;
        }
        // 最后一个盒可能被截断：内容范围收到容器末尾。
        let box_end = pos.checked_add(size).map_or(end, |e| e.min(end));
        out.push(BoxHeader {
            kind,
            body: (pos + header).min(box_end),
            end: box_end,
        });
        pos = box_end;
    }
    out
}

fn parse_bmff<R: Read + Seek>(r: &mut BoundedReader<R>, info: &mut MediaInfo) -> bool {
    let canon_raw = r.head().get(4..12) == Some(b"ftypcrx ");
    let len = r.len();
    let Some(moov) = boxes(r, 0, len).into_iter().find(|b| &b.kind == b"moov") else {
        return true;
    };
    for child in boxes(r, moov.body, moov.end) {
        match &child.kind {
            // CR3 是照片：拍摄时间只认 CMT 里的 EXIF。
            b"mvhd" if !canon_raw => parse_mvhd(r, child, info),
            b"udta" if !canon_raw => parse_udta(r, child, info),
            b"trak" if !canon_raw => parse_track_size(r, child, info),
            b"uuid" if canon_raw => parse_canon_uuid(r, child, info),
            _ => {}
        }
    }
    true
}

/// 画面轨道的显示尺寸：`tkhd` 末尾是 16.16 定点的宽和高（音频轨道是 0）。手机和相机竖拍时
/// 用变换矩阵表示旋转，这里按矩阵把宽高对调。
fn parse_track_size<R: Read + Seek>(r: &mut BoundedReader<R>, b: BoxHeader, info: &mut MediaInfo) {
    let Some(tkhd) = boxes(r, b.body, b.end)
        .into_iter()
        .find(|c| &c.kind == b"tkhd")
    else {
        return;
    };
    let n = (tkhd.end - tkhd.body).min(104) as usize;
    let Some(body) = r.read(tkhd.body, n) else {
        return;
    };
    // 版本 0 的时间字段是 32 位，版本 1 是 64 位。
    let matrix = match body.first() {
        Some(0) => 40,
        Some(1) => 52,
        _ => return,
    };
    let size = matrix + 36;
    let fixed = |at: usize| body.get(at..).and_then(be32).map(|v| v >> 16);
    let (Some(width), Some(height)) = (fixed(size), fixed(size + 4)) else {
        return;
    };
    if width == 0 || height == 0 || info.width.is_some() {
        return;
    }
    // 矩阵第一项为 0 表示转了 90 或 270 度。
    let turned = body.get(matrix..).and_then(be32) == Some(0);
    let (width, height) = if turned {
        (height, width)
    } else {
        (width, height)
    };
    info.width = Some(width);
    info.height = Some(height);
}

fn parse_mvhd<R: Read + Seek>(r: &mut BoundedReader<R>, b: BoxHeader, info: &mut MediaInfo) {
    let n = (b.end - b.body).min(32) as usize;
    let Some(body) = r.read(b.body, n) else {
        return;
    };
    // 版本 0：时间和时长是 32 位；版本 1：64 位。
    let fields = match body.first() {
        Some(0) => (|| {
            Some((
                u64::from(be32(body.get(4..)?)?),
                be32(body.get(12..)?)?,
                u64::from(be32(body.get(16..)?)?),
            ))
        })(),
        Some(1) => (|| {
            Some((
                be64(body.get(4..)?)?,
                be32(body.get(20..)?)?,
                be64(body.get(24..)?)?,
            ))
        })(),
        _ => None,
    };
    let Some((created, timescale, duration)) = fields else {
        return;
    };
    if timescale > 0 {
        info.duration_ms = Some((u128::from(duration) * 1000 / u128::from(timescale)) as u64);
    }
    let unix = i64::try_from(created).unwrap_or(0) - QUICKTIME_EPOCH_OFFSET;
    if unix < EARLIEST_VIDEO_UNIX {
        return;
    }
    // QuickTime 规范：creation_time 是 UTC。个别品牌写的是本地时间，靠按相机校正兜底。
    if let Some(utc) = DateTime::<Utc>::from_timestamp(unix, 0) {
        info.capture = Some(CaptureTime {
            naive: utc.naive_utc(),
            offset: chrono::FixedOffset::east_opt(0),
            subsec: None,
            source: TimeSource::VideoHeader,
        });
    }
}

/// 相机厂商和型号：`©mak` / `©mod`，或富士写在 `©inf` 里的「厂商 DIGITAL CAMERA 型号」。
fn parse_udta<R: Read + Seek>(r: &mut BoundedReader<R>, b: BoxHeader, info: &mut MediaInfo) {
    let mut comment = None;
    for child in boxes(r, b.body, b.end) {
        if !matches!(&child.kind, b"\xA9mak" | b"\xA9mod" | b"\xA9inf") {
            continue;
        }
        let n = (child.end - child.body).min(256) as usize;
        let Some(body) = r.read(child.body, n) else {
            continue;
        };
        // 内容：u16 长度、u16 语言代码、文字。
        let Some(len) = body.get(..2).map(|l| u16::from_be_bytes([l[0], l[1]])) else {
            continue;
        };
        let text = body.get(4..).and_then(|t| {
            let end = usize::from(len).min(t.len());
            clean_text(&t[..end])
        });
        match &child.kind {
            b"\xA9mak" => info.camera.make = text,
            b"\xA9mod" => info.camera.model = text,
            _ => comment = text,
        }
    }
    if info.camera.model.is_none()
        && let Some(comment) = comment
        && let Some((make, model)) = comment.split_once(" DIGITAL CAMERA ")
    {
        info.camera.make = Some(make.trim().to_string());
        info.camera.model = Some(model.trim().to_string());
    }
}

fn parse_canon_uuid<R: Read + Seek>(r: &mut BoundedReader<R>, b: BoxHeader, info: &mut MediaInfo) {
    if r.read(b.body, 16).as_deref() != Some(&CANON_UUID[..]) {
        return;
    }
    let mut tags = ExifTags::default();
    for child in boxes(r, b.body + 16, b.end) {
        match &child.kind {
            // CMT1 是 IFD0，CMT2 是 Exif IFD，各自带 TIFF 头。
            b"CMT1" | b"CMT2" => {
                if let Some((t, first)) = Tiff::open(r, child.body)
                    && let Some(ifd) = t.ifd(r, first)
                {
                    read_main_tags(r, &t, &ifd, &mut tags);
                }
            }
            b"THMB" => {
                // 内容开头是版本和尺寸等字段，随后是一张 JPEG。
                let n = (child.end - child.body).min(32) as usize;
                if let Some(h) = r.read(child.body, n)
                    && let Some(at) = h.windows(2).position(|w| w == [0xFF, 0xD8])
                {
                    let offset = child.body + at as u64;
                    if let Ok(len) = u32::try_from(child.end - offset)
                        && len <= MAX_THUMB_BYTES
                    {
                        info.thumbnail = Some(ThumbRef { offset, len });
                    }
                }
            }
            _ => {}
        }
    }
    tags.apply(info);
}
