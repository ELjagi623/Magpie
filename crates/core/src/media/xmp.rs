//! 找文件里内嵌的 XMP 包（第二轮 P8 读星级和标签用）。只读结构和包本身。
//!
//! - JPEG：开头的 `APP1`（`http://ns.adobe.com/xap/1.0/`）。
//! - 富士 RAF：内嵌 JPEG 里的同一种段。
//! - TIFF 系 RAW（NEF / ARW / CR2 / DNG）：IFD0 的 `0x02BC`。
//! - 佳能 CR3：顶层的 XMP `uuid` 盒。

use std::io::{self, Read, Seek};

use super::containers::boxes;
use super::reader::BoundedReader;
use super::tiff::{Tiff, tag};

const JPEG_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const MAX_SEGMENTS: usize = 64;
/// Adobe 在 ISO BMFF 里放 XMP 的 uuid。
const BMFF_XMP_UUID: [u8; 16] = [
    0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac,
];

/// 返回找到的 XMP 包（通常 0 或 1 个）。不认识的格式返回空列表。
pub fn xmp_packets<R: Read + Seek>(source: &mut R, len: u64) -> io::Result<Vec<Vec<u8>>> {
    let mut r = BoundedReader::new(source, len)?;
    let mut out = Vec::new();
    let head = r.head();
    if head.starts_with(&[0xFF, 0xD8]) {
        jpeg(&mut r, 0, &mut out);
    } else if head.starts_with(b"FUJIFILMCCD-RAW") {
        if let Some(b) = r.read(0x54, 4) {
            let offset = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            jpeg(&mut r, u64::from(offset), &mut out);
        }
    } else if head.starts_with(&[b'I', b'I', 42, 0]) || head.starts_with(&[b'M', b'M', 0, 42]) {
        tiff(&mut r, &mut out);
    } else if head.get(4..12) == Some(b"ftypcrx ") {
        cr3(&mut r, &mut out);
    }
    match r.take_error() {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

fn jpeg<R: Read + Seek>(r: &mut BoundedReader<R>, start: u64, out: &mut Vec<Vec<u8>>) {
    if r.read(start, 2).as_deref() != Some(&[0xFF, 0xD8]) {
        return;
    }
    let mut pos = start + 2;
    for _ in 0..MAX_SEGMENTS {
        // 段头直接读（不计预算）：前面可能有几个很大的段。
        let Some(h) = r.read_packet(pos, 4) else {
            break;
        };
        if h[0] != 0xFF {
            break;
        }
        let marker = h[1];
        if marker == 0xFF {
            pos += 1;
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u64::from(u16::from_be_bytes([h[2], h[3]]));
        if len < 2 {
            break;
        }
        let prefix = JPEG_PREFIX.len() as u64;
        if marker == 0xE1
            && len > 2 + prefix
            && r.read_packet(pos + 4, prefix).as_deref() == Some(JPEG_PREFIX)
            && let Some(packet) = r.read_packet(pos + 4 + prefix, len - 2 - prefix)
        {
            out.push(packet);
        }
        pos += 2 + len;
    }
}

fn tiff<R: Read + Seek>(r: &mut BoundedReader<R>, out: &mut Vec<Vec<u8>>) {
    let Some((t, first)) = Tiff::open(r, 0) else {
        return;
    };
    if let Some(ifd) = t.ifd(r, first)
        && let Some(entry) = ifd.get(tag::XMP)
        && let Some((offset, len)) = t.blob(entry)
        && let Some(packet) = r.read_packet(offset, len)
    {
        out.push(packet);
    }
}

fn cr3<R: Read + Seek>(r: &mut BoundedReader<R>, out: &mut Vec<Vec<u8>>) {
    let len = r.len();
    for b in boxes(r, 0, len) {
        if &b.kind == b"uuid"
            && r.read(b.body, 16).as_deref() == Some(&BMFF_XMP_UUID[..])
            && let Some(packet) = r.read_packet(b.body + 16, b.end.saturating_sub(b.body + 16))
        {
            out.push(packet);
        }
    }
}
