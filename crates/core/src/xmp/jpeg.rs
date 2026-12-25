//! JPEG 里的标准 XMP 段（Adobe XMP Specification Part 3）。
//!
//! # 本质
//!
//! 「本质」= 整个文件去掉标准 XMP 段（从它的 `FF E1` 到段尾）。改写前后本质逐字节一致：
//! EXIF、量化表、压缩数据、EOI 之后的附加内容全在里面。原来没有 XMP 段的文件，本质就是
//! 整个原文件。清卡时「打过标的本地文件还算原片的备份」靠它核实（[`crate::verify`]）。
//!
//! # 什么时候可以挪动后面的内容
//!
//! 新数据包放得进原段时段长不变，别的字节位置都不动。放不进、或原来没有 XMP 段时要让
//! 后面的内容后移：只有全部 MPF 段都在改动位置之后才行（MPF 的偏移相对它自己所在位置，
//! 一起后移不受影响；MPF 在前面的话它指向的第二张图就错位了）。

use std::ops::Range;

use super::{
    MarkEdit, PACKET_BEGIN, PACKET_END, RawMarks, Refusal, assemble, edit_xmp, new_document,
    split_packet,
};

pub const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
pub const EXTENDED_ID: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const EXIF_ID: &[u8] = b"Exif\0\0";
const MPF_ID: &[u8] = b"MPF\0";

const APP0: u8 = 0xE0;
const APP1: u8 = 0xE1;
const APP2: u8 = 0xE2;
const SOS: u8 = 0xDA;
/// 流式计算本质时，开头这么多字节里还没到压缩数据就放弃。
const MAX_HEADER: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub marker: u8,
    /// 标记的 `FF` 所在位置。
    pub start: usize,
    pub end: usize,
}

impl Segment {
    pub fn payload<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.start + 4..self.end]
    }

    fn holds(&self, data: &[u8], marker: u8, id: &[u8]) -> bool {
        self.marker == marker && self.payload(data).starts_with(id)
    }
}

/// SOS 之前的各段。
#[derive(Debug, Clone)]
pub struct Layout {
    pub segments: Vec<Segment>,
    /// SOS 标记的位置。
    pub sos: usize,
}

impl Layout {
    /// 唯一的标准 XMP 段。有两个以上时说不清哪个算数。
    pub fn xmp(&self, data: &[u8]) -> Result<Option<Segment>, Refusal> {
        let mut found = self.segments.iter().filter(|s| s.holds(data, APP1, XMP_ID));
        let first = found.next().copied();
        if found.next().is_some() {
            return Err(Refusal::MultipleXmp);
        }
        Ok(first)
    }
}

enum Scan {
    /// 数据还不够。
    NeedMore,
    Bad(Refusal),
    Done(Layout),
}

fn scan(data: &[u8]) -> Scan {
    if data.len() < 2 {
        return Scan::NeedMore;
    }
    if data[..2] != [0xFF, 0xD8] {
        return Scan::Bad(Refusal::NotJpeg);
    }
    let mut segments = Vec::new();
    let mut pos = 2;
    loop {
        let Some(&[ff, marker]) = data.get(pos..pos + 2) else {
            return Scan::NeedMore;
        };
        if ff != 0xFF {
            return Scan::Bad(Refusal::BadSegment);
        }
        match marker {
            // 填充字节。
            0xFF => pos += 1,
            0x01 | 0xD0..=0xD7 => pos += 2,
            0x00 | 0xD8 | 0xD9 => return Scan::Bad(Refusal::BadSegment),
            SOS => return Scan::Done(Layout { segments, sos: pos }),
            _ => {
                let Some(&[a, b]) = data.get(pos + 2..pos + 4) else {
                    return Scan::NeedMore;
                };
                let len = usize::from(u16::from_be_bytes([a, b]));
                if len < 2 {
                    return Scan::Bad(Refusal::BadSegment);
                }
                let end = pos + 2 + len;
                if end > data.len() {
                    return Scan::NeedMore;
                }
                segments.push(Segment {
                    marker,
                    start: pos,
                    end,
                });
                pos = end;
            }
        }
    }
}

/// 解析一个完整文件的各段。
pub fn layout(data: &[u8]) -> Result<Layout, Refusal> {
    match scan(data) {
        Scan::Done(layout) => Ok(layout),
        Scan::Bad(why) => Err(why),
        Scan::NeedMore => Err(Refusal::Truncated),
    }
}

/// 标准 XMP 段占的区间；没有时是空区间。
fn xmp_range(data: &[u8], layout: &Layout) -> Result<Range<usize>, Refusal> {
    Ok(layout.xmp(data)?.map_or(0..0, |s| s.start..s.end))
}

/// 本质的两部分（XMP 段之前和之后）。
pub fn essence(data: &[u8]) -> Result<[&[u8]; 2], Refusal> {
    let range = xmp_range(data, &layout(data)?)?;
    Ok([&data[..range.start], &data[range.end..]])
}

/// 本质的 BLAKE3。
pub fn essence_hash(data: &[u8]) -> Result<String, Refusal> {
    let [a, b] = essence(data)?;
    let mut h = blake3::Hasher::new();
    h.update(a);
    h.update(b);
    Ok(h.finalize().to_hex().to_string())
}

/// 边读边算本质的哈希（完整核实时文件只读一遍）。
#[derive(Default)]
pub struct EssenceHasher {
    /// 还没找到压缩数据开头时攒着的内容。
    head: Vec<u8>,
    passed: bool,
    failed: bool,
    hash: blake3::Hasher,
}

impl EssenceHasher {
    pub fn update(&mut self, chunk: &[u8]) {
        if self.failed {
            return;
        }
        if self.passed {
            self.hash.update(chunk);
            return;
        }
        self.head.extend_from_slice(chunk);
        match scan(&self.head) {
            Scan::NeedMore => self.failed = self.head.len() > MAX_HEADER,
            Scan::Bad(_) => self.failed = true,
            Scan::Done(layout) => match xmp_range(&self.head, &layout) {
                Ok(range) => {
                    self.hash.update(&self.head[..range.start]);
                    self.hash.update(&self.head[range.end..]);
                    self.head = Vec::new();
                    self.passed = true;
                }
                Err(_) => self.failed = true,
            },
        }
        if self.failed {
            self.head = Vec::new();
        }
    }

    /// 不是看得懂的 JPEG 时返回 `None`。
    pub fn finish(self) -> Option<String> {
        (self.passed && !self.failed).then(|| self.hash.finalize().to_hex().to_string())
    }
}

/// 现在标准 XMP 数据包里的内容（没有 XMP 段时是空的标记）。看不懂时返回拒绝原因。
pub fn read_raw(data: &[u8]) -> Result<RawMarks, Refusal> {
    let layout = layout(data)?;
    match layout.xmp(data)? {
        Some(segment) => {
            let packet = split_packet(&segment.payload(data)[XMP_ID.len()..])?;
            super::read_raw(&packet.body)
        }
        None => Ok(RawMarks::default()),
    }
}

/// 改好的整个文件。
#[derive(Debug)]
pub struct Rewritten {
    pub bytes: Vec<u8>,
    pub before: RawMarks,
    pub after: RawMarks,
}

fn segment_bytes(packet: &[u8]) -> Result<Vec<u8>, Refusal> {
    let length = u16::try_from(2 + XMP_ID.len() + packet.len()).map_err(|_| Refusal::TooLarge)?;
    let mut out = vec![0xFF, APP1];
    out.extend(length.to_be_bytes());
    out.extend_from_slice(XMP_ID);
    out.extend_from_slice(packet);
    Ok(out)
}

/// 没有 XMP 段时插在哪里：EXIF 段之后；没有 EXIF 就在开头的 APP0 之后；再没有就在
/// SOI 之后。
fn insert_point(data: &[u8], layout: &Layout) -> usize {
    if let Some(exif) = layout
        .segments
        .iter()
        .find(|s| s.holds(data, APP1, EXIF_ID))
    {
        return exif.end;
    }
    layout
        .segments
        .iter()
        .take_while(|s| s.marker == APP0)
        .last()
        .map_or(2, |s| s.end)
}

fn may_shift(data: &[u8], layout: &Layout, at: usize) -> Result<(), Refusal> {
    let blocked = layout
        .segments
        .iter()
        .any(|s| s.start < at && s.holds(data, APP2, MPF_ID));
    if blocked {
        return Err(Refusal::AfterMpf);
    }
    Ok(())
}

/// 按 `change` 改写整个 JPEG，只动标准 XMP 段。`date` 写进 `xmp:MetadataDate`。
pub fn rewrite(data: &[u8], change: &MarkEdit, date: &str) -> Result<Rewritten, Refusal> {
    let layout = layout(data)?;
    // 压缩数据后面连结束标记都没有：文件是坏的或没拷完。
    if !data[layout.sos..].windows(2).any(|w| w == [0xFF, 0xD9]) {
        return Err(Refusal::Truncated);
    }
    let (range, packet, before, after) = match layout.xmp(data)? {
        Some(segment) => {
            let old = &segment.payload(data)[XMP_ID.len()..];
            let parts = split_packet(old)?;
            let edited = edit_xmp(&parts.body, change, date)?;
            let packet =
                assemble(&edited.text, &parts.trailer, Some(old.len())).ok_or(Refusal::TooLarge)?;
            if packet.len() != old.len() {
                may_shift(data, &layout, segment.start)?;
            }
            (
                segment.start..segment.end,
                packet,
                edited.before,
                edited.after,
            )
        }
        None => {
            // 只有扩展部分没有主体：不是规范的状态，不去猜。
            if layout
                .segments
                .iter()
                .any(|s| s.holds(data, APP1, EXTENDED_ID))
            {
                return Err(Refusal::ExtendedWithoutStandard);
            }
            let at = insert_point(data, &layout);
            may_shift(data, &layout, at)?;
            let before = RawMarks::default();
            let after = before.after(change);
            let body = format!("{PACKET_BEGIN}\n{}", new_document(&after, date).trim_end());
            let packet =
                assemble(&format!("{body}\n"), PACKET_END, None).ok_or(Refusal::TooLarge)?;
            (at..at, packet, before, after)
        }
    };
    let segment = segment_bytes(&packet)?;
    let mut bytes = Vec::with_capacity(data.len() - range.len() + segment.len());
    bytes.extend_from_slice(&data[..range.start]);
    bytes.extend_from_slice(&segment);
    bytes.extend_from_slice(&data[range.end..]);
    check_result(data, &bytes, &after)?;
    Ok(Rewritten {
        bytes,
        before,
        after,
    })
}

/// 改好的内容和原来比：本质逐字节一致，XMP 读出来是想要的值。落盘前后各查一次。
pub fn check_result(old: &[u8], new: &[u8], expected: &RawMarks) -> Result<(), Refusal> {
    let before = essence(old)?;
    let after = essence(new).map_err(|_| Refusal::SelfCheck)?;
    if !same_bytes(before, after) || read_raw(new).map_err(|_| Refusal::SelfCheck)? != *expected {
        return Err(Refusal::SelfCheck);
    }
    Ok(())
}

/// 两段拼起来是否逐字节相同（分段的位置可以不一样）。
pub fn same_bytes(mut a: [&[u8]; 2], mut b: [&[u8]; 2]) -> bool {
    if a[0].len() + a[1].len() != b[0].len() + b[1].len() {
        return false;
    }
    loop {
        if a[0].is_empty() {
            a = [a[1], &[]];
        }
        if b[0].is_empty() {
            b = [b[1], &[]];
        }
        let n = a[0].len().min(b[0].len());
        if n == 0 {
            return true;
        }
        if a[0][..n] != b[0][..n] {
            return false;
        }
        a[0] = &a[0][n..];
        b[0] = &b[0][n..];
    }
}
