//! 找 RAW 里内嵌的 JPEG 预览（第二轮 P7，缩略图和以后的全屏预览用）。
//!
//! # 不变量
//!
//! - 只读结构信息和每个候选开头的几段，仍受 [`super::READ_BUDGET`] 限制；图像数据由
//!   调用方按返回的位置另行读取。
//! - 只返回**能当照片显示**的候选：文件头是 JPEG、帧类型是基线 / 扩展 / 渐进式。TIFF 系
//!   RAW 里的原始传感器数据常常是「无损 JPEG」，会被排除。
//! - 输入不可信：偏移和长度越过文件末尾的候选直接丢弃。
//!
//! 各容器的位置：富士 RAF 头部 `0x54` / `0x58`；TIFF 系（NEF / ARW / CR2 / DNG）遍历
//! IFD 链和 SubIFDs；佳能 CR3 的 `PRVW`、`THMB` 盒和第一个轨道的第一个样本。

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;

use super::containers::{BoxHeader, CANON_UUID, boxes};
use super::reader::BoundedReader;
use super::tiff::{Ifd, Tiff, tag};

/// 佳能 CR3 里放 `PRVW` 的顶层 uuid 盒。
pub(crate) const CANON_PREVIEW_UUID: [u8; 16] = [
    0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16,
];

const MAX_IFDS: usize = 24;
const MAX_SEGMENTS: usize = 64;

/// 一张内嵌 JPEG。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preview {
    pub offset: u64,
    pub len: u64,
    pub width: u32,
    pub height: u32,
}

impl Preview {
    pub fn long_edge(&self) -> u32 {
        self.width.max(self.height)
    }
}

/// 找出全部可显示的内嵌 JPEG，按像素数从大到小。找不到返回空列表。
pub fn read_previews_from<R: Read + Seek>(source: &mut R, len: u64) -> io::Result<Vec<Preview>> {
    let mut r = BoundedReader::new(source, len)?;
    let mut candidates = Vec::new();
    let head = r.head();
    if head.starts_with(b"FUJIFILMCCD-RAW") {
        raf(&mut r, &mut candidates);
    } else if head.starts_with(&[b'I', b'I', 42, 0]) || head.starts_with(&[b'M', b'M', 0, 42]) {
        tiff(&mut r, &mut candidates);
    } else if head.get(4..12) == Some(b"ftypcrx ") {
        cr3(&mut r, &mut candidates);
    }
    candidates.sort_unstable();
    candidates.dedup();
    let mut out = Vec::new();
    for (offset, bytes) in candidates {
        if bytes < 4 || offset.checked_add(bytes).is_none_or(|end| end > len) {
            continue;
        }
        if let Some((width, height)) = frame_size(&mut r, offset, offset + bytes) {
            out.push(Preview {
                offset,
                len: bytes,
                width,
                height,
            });
        }
    }
    if let Some(e) = r.take_error() {
        return Err(e);
    }
    out.sort_by_key(|p| std::cmp::Reverse((u64::from(p.width) * u64::from(p.height), p.len)));
    Ok(out)
}

/// 打开一个文件并找内嵌预览（只读）。
pub fn read_previews(path: &Path) -> io::Result<Vec<Preview>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    read_previews_from(&mut file, len)
}

/// 打开一张 JPEG 读它的像素宽高（没转正的）。
pub fn jpeg_size(path: &Path) -> io::Result<Option<(u32, u32)>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut r = BoundedReader::new(&mut file, len)?;
    let size = frame_size(&mut r, 0, len);
    match r.take_error() {
        Some(e) => Err(e),
        None => Ok(size),
    }
}

/// RAW 传感器图像的像素宽高（没转正的）。富士 RAF 看元数据区的裁切 / 完整尺寸，TIFF 系
/// 取各个 IFD 和 Exif 里写的最大尺寸。认不出返回 `None`（CR3 用 [`super::MediaInfo`] 里的）。
pub fn sensor_size_from<R: Read + Seek>(
    source: &mut R,
    len: u64,
) -> io::Result<Option<(u32, u32)>> {
    let mut r = BoundedReader::new(source, len)?;
    let head = r.head();
    let size = if head.starts_with(b"FUJIFILMCCD-RAW") {
        raf_sensor(&mut r)
    } else if head.starts_with(&[b'I', b'I', 42, 0]) || head.starts_with(&[b'M', b'M', 0, 42]) {
        tiff_sensor(&mut r)
    } else {
        None
    };
    match r.take_error() {
        Some(e) => Err(e),
        None => Ok(size),
    }
}

pub fn sensor_size(path: &Path) -> io::Result<Option<(u32, u32)>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    sensor_size_from(&mut file, len)
}

fn raf_sensor<R: Read + Seek>(r: &mut BoundedReader<R>) -> Option<(u32, u32)> {
    // 头部 0x5C 是元数据区的偏移；里面是个数和若干 (标记, 长度, 内容)。
    let mut pos = u64::from(be32(&r.read(0x5C, 4)?)?);
    if pos == 0 {
        return None;
    }
    let count = be32(&r.read(pos, 4)?)?.min(256);
    pos += 4;
    let mut full = None;
    for _ in 0..count {
        let h = r.read(pos, 4)?;
        let tag = u16::from_be_bytes([h[0], h[1]]);
        let size = u16::from_be_bytes([h[2], h[3]]);
        if matches!(tag, 0x100 | 0x111) && size >= 4 {
            // 先高后宽。
            let b = r.read(pos + 4, 4)?;
            let height = u32::from(u16::from_be_bytes([b[0], b[1]]));
            let width = u32::from(u16::from_be_bytes([b[2], b[3]]));
            if width > 0 && height > 0 {
                // 0x111 是裁切后的成像尺寸，优先。
                if tag == 0x111 {
                    return Some((width, height));
                }
                full = Some((width, height));
            }
        }
        pos += 4 + u64::from(size);
    }
    full
}

fn tiff_sensor<R: Read + Seek>(r: &mut BoundedReader<R>) -> Option<(u32, u32)> {
    let (t, first) = Tiff::open(r, 0)?;
    let mut pending = vec![first];
    let mut seen = Vec::new();
    let mut best: Option<(u32, u32)> = None;
    while let Some(offset) = pending.pop() {
        if seen.len() >= MAX_IFDS || offset == 0 || seen.contains(&offset) {
            continue;
        }
        seen.push(offset);
        let Some(ifd) = t.ifd(r, offset) else {
            continue;
        };
        pending.push(ifd.next);
        if let Some(sub) = ifd.get(tag::SUB_IFDS).copied() {
            pending.extend(t.uints(r, &sub, 8));
        }
        if let Some(exif) = ifd.get(tag::EXIF_IFD).copied() {
            pending.extend(t.uint(r, &exif));
        }
        for (w, h) in [
            (tag::IMAGE_WIDTH, tag::IMAGE_HEIGHT),
            (tag::PIXEL_X, tag::PIXEL_Y),
        ] {
            let (Some(w), Some(h)) = (ifd.get(w).copied(), ifd.get(h).copied()) else {
                continue;
            };
            let (Some(w), Some(h)) = (t.uint(r, &w), t.uint(r, &h)) else {
                continue;
            };
            let area = |(a, b): (u32, u32)| u64::from(a) * u64::from(b);
            if w > 0 && h > 0 && best.is_none_or(|s| area((w, h)) > area(s)) {
                best = Some((w, h));
            }
        }
    }
    best
}

/// 一段 JPEG 的宽高。不是可显示的 JPEG（含无损 JPEG）返回 `None`。
fn frame_size<R: Read + Seek>(
    r: &mut BoundedReader<R>,
    start: u64,
    end: u64,
) -> Option<(u32, u32)> {
    if r.read(start, 2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = start + 2;
    for _ in 0..MAX_SEGMENTS {
        if pos + 4 > end {
            return None;
        }
        let h = r.read(pos, 4)?;
        if h[0] != 0xFF {
            return None;
        }
        let marker = h[1];
        if marker == 0xFF {
            pos += 1;
            continue;
        }
        match marker {
            // SOF0 / SOF1 / SOF2：基线、扩展、渐进式。
            0xC0..=0xC2 => {
                let b = r.read(pos + 4, 5)?;
                let height = u32::from(u16::from_be_bytes([b[1], b[2]]));
                let width = u32::from(u16::from_be_bytes([b[3], b[4]]));
                // 8 位以外的是传感器数据，普通解码器显示不了。
                return (b[0] == 8 && width > 0 && height > 0).then_some((width, height));
            }
            // 其它帧类型（无损、分层、算术编码）和图像数据开始：放弃。
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xD9 | 0xDA => return None,
            _ => {}
        }
        let len = u64::from(u16::from_be_bytes([h[2], h[3]]));
        if len < 2 {
            return None;
        }
        pos += 2 + len;
    }
    None
}

fn be32(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

fn raf<R: Read + Seek>(r: &mut BoundedReader<R>, out: &mut Vec<(u64, u64)>) {
    let Some(h) = r.read(0x54, 8) else { return };
    if let (Some(offset), Some(len)) = (be32(&h), be32(&h[4..])) {
        out.push((u64::from(offset), u64::from(len)));
    }
}

fn tiff<R: Read + Seek>(r: &mut BoundedReader<R>, out: &mut Vec<(u64, u64)>) {
    let Some((t, first)) = Tiff::open(r, 0) else {
        return;
    };
    let mut pending = vec![first];
    let mut seen = Vec::new();
    while let Some(offset) = pending.pop() {
        if seen.len() >= MAX_IFDS || offset == 0 || seen.contains(&offset) {
            continue;
        }
        seen.push(offset);
        let Some(ifd) = t.ifd(r, offset) else {
            continue;
        };
        pending.push(ifd.next);
        if let Some(sub) = ifd.get(tag::SUB_IFDS).copied() {
            pending.extend(t.uints(r, &sub, 8));
        }
        candidates_in(r, &t, &ifd, out);
    }
}

fn candidates_in<R: Read + Seek>(
    r: &mut BoundedReader<R>,
    t: &Tiff,
    ifd: &Ifd,
    out: &mut Vec<(u64, u64)>,
) {
    let number = |r: &mut BoundedReader<R>, tag: u16| {
        let e = ifd.get(tag).copied()?;
        t.uint(r, &e)
    };
    if let (Some(offset), Some(len)) = (number(r, tag::THUMB_OFFSET), number(r, tag::THUMB_LENGTH))
    {
        out.push((t.base + u64::from(offset), u64::from(len)));
    }
    // 单条带的 JPEG 压缩图像（CR2 的 IFD0、部分 DNG 的预览）。
    let jpeg = matches!(number(r, tag::COMPRESSION), Some(6 | 7));
    let single = ifd.get(tag::STRIP_OFFSETS).is_some_and(|e| e.count() == 1);
    if jpeg
        && single
        && let (Some(offset), Some(len)) = (
            number(r, tag::STRIP_OFFSETS),
            number(r, tag::STRIP_BYTE_COUNTS),
        )
    {
        out.push((t.base + u64::from(offset), u64::from(len)));
    }
}

fn find_box(list: &[BoxHeader], kind: &[u8; 4]) -> Option<BoxHeader> {
    list.iter().find(|b| &b.kind == kind).copied()
}

/// `PRVW` / `THMB` 内容开头是版本、尺寸等字段，随后是一张 JPEG。
fn embedded_after_header<R: Read + Seek>(
    r: &mut BoundedReader<R>,
    body: u64,
    end: u64,
    out: &mut Vec<(u64, u64)>,
) {
    let n = end.saturating_sub(body).min(48) as usize;
    if let Some(h) = r.read(body, n)
        && let Some(at) = h.windows(3).position(|w| w == [0xFF, 0xD8, 0xFF])
    {
        let offset = body + at as u64;
        out.push((offset, end - offset));
    }
}

fn cr3<R: Read + Seek>(r: &mut BoundedReader<R>, out: &mut Vec<(u64, u64)>) {
    let len = r.len();
    let top = boxes(r, 0, len);
    for b in &top {
        if &b.kind != b"uuid" || r.read(b.body, 16).as_deref() != Some(&CANON_PREVIEW_UUID[..]) {
            continue;
        }
        // uuid 之后先有 8 字节，再是 `PRVW` 盒。
        for child in boxes(r, b.body + 24, b.end) {
            if &child.kind == b"PRVW" {
                embedded_after_header(r, child.body, child.end, out);
            }
        }
    }
    let Some(moov) = find_box(&top, b"moov") else {
        return;
    };
    let children = boxes(r, moov.body, moov.end);
    for child in &children {
        if &child.kind == b"uuid" && r.read(child.body, 16).as_deref() == Some(&CANON_UUID[..]) {
            for inner in boxes(r, child.body + 16, child.end) {
                if &inner.kind == b"THMB" {
                    embedded_after_header(r, inner.body, inner.end, out);
                }
            }
        }
    }
    if let Some(track) = find_box(&children, b"trak") {
        first_sample(r, track, out);
    }
}

/// 第一个轨道的第一个样本（CR3 里是全尺寸 JPEG）。
fn first_sample<R: Read + Seek>(
    r: &mut BoundedReader<R>,
    track: BoxHeader,
    out: &mut Vec<(u64, u64)>,
) {
    let mut current = track;
    for kind in [b"mdia", b"minf", b"stbl"] {
        let list = boxes(r, current.body, current.end);
        match find_box(&list, kind) {
            Some(next) => current = next,
            None => return,
        }
    }
    let table = boxes(r, current.body, current.end);
    let size = find_box(&table, b"stsz").and_then(|b| {
        let h = r.read(b.body, 16)?;
        match be32(&h[4..])? {
            // 样本大小不统一时，第一个大小跟在个数后面。
            0 => be32(&h[12..]),
            fixed => Some(fixed),
        }
    });
    let offset = find_box(&table, b"co64")
        .and_then(|b| {
            let h = r.read(b.body, 16)?;
            Some(u64::from_be_bytes(h.get(8..16)?.try_into().ok()?))
        })
        .or_else(|| {
            let b = find_box(&table, b"stco")?;
            let h = r.read(b.body, 12)?;
            be32(&h[8..]).map(u64::from)
        });
    if let (Some(offset), Some(size)) = (offset, size) {
        out.push((offset, u64::from(size)));
    }
}
