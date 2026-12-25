//! TIFF / EXIF 解析（只取用得到的字段）。EXIF 段、TIFF 系 RAW（NEF / ARW / CR2 / DNG）、
//! CR3 里的 CMT1 / CMT2 都是 TIFF 结构。
//!
//! 输入不可信：所有偏移和长度都经过 [`BoundedReader`] 检查，损坏的数据只会让字段缺失。

use std::io::{Read, Seek};

use super::reader::BoundedReader;

const MAX_ENTRIES: u16 = 1000;
/// 单个字段值最多读这么多字节（需要的字段都是短字符串或数值）。
const MAX_VALUE_BYTES: u64 = 512;

pub(crate) mod tag {
    pub const IMAGE_WIDTH: u16 = 0x0100;
    pub const IMAGE_HEIGHT: u16 = 0x0101;
    pub const MAKE: u16 = 0x010F;
    pub const MODEL: u16 = 0x0110;
    pub const ORIENTATION: u16 = 0x0112;
    pub const COMPRESSION: u16 = 0x0103;
    pub const STRIP_OFFSETS: u16 = 0x0111;
    pub const STRIP_BYTE_COUNTS: u16 = 0x0117;
    pub const SUB_IFDS: u16 = 0x014A;
    pub const THUMB_OFFSET: u16 = 0x0201;
    pub const THUMB_LENGTH: u16 = 0x0202;
    pub const EXPOSURE_TIME: u16 = 0x829A;
    pub const F_NUMBER: u16 = 0x829D;
    pub const EXIF_IFD: u16 = 0x8769;
    pub const ISO: u16 = 0x8827;
    pub const DATE_TIME_ORIGINAL: u16 = 0x9003;
    pub const DATE_TIME_DIGITIZED: u16 = 0x9004;
    pub const OFFSET_TIME_ORIGINAL: u16 = 0x9011;
    pub const OFFSET_TIME_DIGITIZED: u16 = 0x9012;
    pub const FOCAL_LENGTH: u16 = 0x920A;
    pub const SUBSEC_ORIGINAL: u16 = 0x9291;
    pub const SUBSEC_DIGITIZED: u16 = 0x9292;
    pub const PIXEL_X: u16 = 0xA002;
    pub const PIXEL_Y: u16 = 0xA003;
    pub const BODY_SERIAL: u16 = 0xA431;
    pub const LENS_MODEL: u16 = 0xA434;
    pub const DNG_CAMERA_SERIAL: u16 = 0xC62F;
    /// Windows / 相机写的评级（0–5）。
    pub const RATING: u16 = 0x4746;
    pub const XMP: u16 = 0x02BC;
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Tiff {
    /// TIFF 头在文件里的位置；内部偏移都相对它。
    pub base: u64,
    le: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    value: [u8; 4],
}

#[derive(Debug, Default)]
pub(crate) struct Ifd {
    entries: Vec<Entry>,
    /// 下一个 IFD 的偏移（0 表示没有）。
    pub next: u32,
}

impl Entry {
    /// 字段里值的个数。
    pub fn count(&self) -> u32 {
        self.count
    }
}

impl Ifd {
    pub fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tag == tag)
    }
}

impl Tiff {
    /// 返回解析器和第一个 IFD 的偏移。
    pub fn open<R: Read + Seek>(r: &mut BoundedReader<R>, base: u64) -> Option<(Tiff, u32)> {
        let h = r.read(base, 8)?;
        let le = match &h[..4] {
            [b'I', b'I', 42, 0] => true,
            [b'M', b'M', 0, 42] => false,
            _ => return None,
        };
        let tiff = Tiff { base, le };
        let first = tiff.u32_at(&h[4..8])?;
        Some((tiff, first))
    }

    fn u16_at(&self, b: &[u8]) -> Option<u16> {
        let a: [u8; 2] = b.get(..2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(a)
        } else {
            u16::from_be_bytes(a)
        })
    }

    fn u32_at(&self, b: &[u8]) -> Option<u32> {
        let a: [u8; 4] = b.get(..4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        })
    }

    /// 读一个 IFD。表被截断时返回读得到的那些条目。
    pub fn ifd<R: Read + Seek>(&self, r: &mut BoundedReader<R>, offset: u32) -> Option<Ifd> {
        if offset < 8 {
            return None;
        }
        let start = self.base.checked_add(u64::from(offset))?;
        let count = self.u16_at(&r.read(start, 2)?)?;
        if count > MAX_ENTRIES {
            return None;
        }
        let table_len = usize::from(count) * 12;
        let mut out = Ifd::default();
        let (table, complete) = match r.read(start + 2, table_len) {
            Some(t) => (t, true),
            None => {
                let mut partial = Vec::new();
                for i in 0..u64::from(count) {
                    match r.read(start + 2 + i * 12, 12) {
                        Some(e) => partial.extend(e),
                        None => break,
                    }
                }
                (partial, false)
            }
        };
        for e in table.as_chunks::<12>().0 {
            out.entries.push(Entry {
                tag: self.u16_at(e)?,
                kind: self.u16_at(&e[2..])?,
                count: self.u32_at(&e[4..])?,
                value: e[8..12].try_into().ok()?,
            });
        }
        if complete {
            out.next = r
                .read(start + 2 + table_len as u64, 4)
                .and_then(|b| self.u32_at(&b))
                .unwrap_or(0);
        }
        Some(out)
    }

    /// 字节型长字段（XMP 包）在文件里的位置和长度。
    pub fn blob(&self, e: &Entry) -> Option<(u64, u64)> {
        if !matches!(e.kind, 1 | 7) || e.count <= 4 {
            return None;
        }
        let off = self.u32_at(&e.value)?;
        Some((self.base.checked_add(u64::from(off))?, u64::from(e.count)))
    }

    fn bytes<R: Read + Seek>(&self, r: &mut BoundedReader<R>, e: &Entry) -> Option<Vec<u8>> {
        let unit: u64 = match e.kind {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let len = unit * u64::from(e.count);
        if len == 0 {
            return None;
        }
        if len <= 4 {
            return Some(e.value[..len as usize].to_vec());
        }
        let off = self.u32_at(&e.value)?;
        r.read(
            self.base.checked_add(u64::from(off))?,
            len.min(MAX_VALUE_BYTES) as usize,
        )
    }

    /// ASCII 字段：到第一个 NUL 为止，去掉首尾空白；空串视为没有。
    pub fn ascii<R: Read + Seek>(&self, r: &mut BoundedReader<R>, e: &Entry) -> Option<String> {
        if !matches!(e.kind, 2 | 7 | 1) {
            return None;
        }
        clean_text(&self.bytes(r, e)?)
    }

    /// SHORT / LONG 字段的第一个值。
    pub fn uint<R: Read + Seek>(&self, r: &mut BoundedReader<R>, e: &Entry) -> Option<u32> {
        match e.kind {
            3 => {
                let b = self.bytes(r, e)?;
                self.u16_at(&b).map(u32::from)
            }
            4 | 13 => {
                let b = self.bytes(r, e)?;
                self.u32_at(&b)
            }
            _ => None,
        }
    }

    /// SHORT / LONG 字段的全部值（最多 `max` 个）。
    pub fn uints<R: Read + Seek>(
        &self,
        r: &mut BoundedReader<R>,
        e: &Entry,
        max: usize,
    ) -> Vec<u32> {
        let Some(bytes) = self.bytes(r, e) else {
            return Vec::new();
        };
        match e.kind {
            3 => bytes
                .as_chunks::<2>()
                .0
                .iter()
                .take(max)
                .filter_map(|c| self.u16_at(c).map(u32::from))
                .collect(),
            4 | 13 => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .take(max)
                .filter_map(|c| self.u32_at(c))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// RATIONAL 字段的第一个值；分母为 0 视为没有。
    pub fn rational<R: Read + Seek>(
        &self,
        r: &mut BoundedReader<R>,
        e: &Entry,
    ) -> Option<(u32, u32)> {
        if !matches!(e.kind, 5 | 10) {
            return None;
        }
        let b = self.bytes(r, e)?;
        let den = self.u32_at(b.get(4..)?)?;
        (den != 0).then_some((self.u32_at(&b)?, den))
    }
}

/// 到第一个 NUL 为止、去掉首尾空白和控制字符的文本。
pub(crate) fn clean_text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    let text: String = String::from_utf8_lossy(&bytes[..end])
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}
