//! P9 测试共用：合成 JPEG（带 EXIF、XMP、MPF 等段）、段列表、写标记用的 Tagger。
//! **所有写入都在临时目录里**；真实素材先 `fs::copy` 成独立的文件再写，并核对复制件没有
//! 和原件共用数据。
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::tagging::{Fault, Tagger};
use cardcopy_core::xmp::jpeg::{EXTENDED_ID, XMP_ID};
use cardcopy_core::xmp::{Change, MarkEdit};
use cardcopy_platform::file_stat;
use cardcopy_platform::mock::MockPlatform;

pub const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

pub fn fixtures_dir() -> PathBuf {
    match std::env::var_os("CARDCOPY_FIXTURES") {
        Some(dir) if Path::new(&dir).is_dir() => PathBuf::from(dir),
        _ => panic!("SKIP: 没有设置 CARDCOPY_FIXTURES（指向 .pipeline\\testdata\\fixtures）"),
    }
}

/// 把一个真实素材复制成**独立的**文件（写入测试只能写它）。
pub fn private_copy(source: &Path, dir: &Path) -> PathBuf {
    let target = dir.join(source.file_name().unwrap());
    fs::copy(source, &target).unwrap();
    let a = file_stat(source).unwrap().file_id;
    let b = file_stat(&target).unwrap().file_id;
    assert!(a.is_some() && b.is_some() && a != b, "不是独立的复制件");
    target
}

pub fn rate(stars: i8) -> MarkEdit {
    MarkEdit {
        rating: Change::Set(stars.to_string()),
        label: Change::Keep,
    }
}

pub fn label(name: Option<&str>) -> MarkEdit {
    MarkEdit {
        rating: Change::Keep,
        label: name.map_or(Change::Remove, |n| Change::Set(n.to_string())),
    }
}

pub fn tagger<'a>(
    platform: &'a MockPlatform,
    data_dir: &'a Path,
    roots: &'a [PathBuf],
    fault: Option<Fault>,
) -> Tagger<'a> {
    Tagger {
        platform,
        data_dir,
        storage_roots: roots,
        copy_algorithms: BTreeSet::new(),
        fault,
    }
}

pub fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, marker];
    out.extend(u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// 一段能解码的小图（SOI … EOI）。
pub fn picture(seed: u8) -> Vec<u8> {
    let (w, h) = (48u16, 32u16);
    let pixels: Vec<u8> = (0..usize::from(w) * usize::from(h) * 3)
        .map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed))
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 85)
        .encode(&pixels, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

pub fn decodes(data: &[u8]) -> bool {
    jpeg_decoder::Decoder::new(data).decode().is_ok()
}

pub fn exif_segment() -> Vec<u8> {
    // 小端 TIFF：一个 Make 项。
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(0x010Fu16.to_le_bytes());
    tiff.extend(2u16.to_le_bytes());
    tiff.extend(4u32.to_le_bytes());
    tiff.extend(b"Cam\0");
    tiff.extend(0u32.to_le_bytes());
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend(tiff);
    segment(0xE1, &payload)
}

/// 一个带 xpacket 包装的数据包：`description` 放进 `rdf:RDF`，后面填 `pad` 个空格。
pub fn packet(description: &str, pad: usize) -> Vec<u8> {
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\n  \
         {description}\n </rdf:RDF>\n</x:xmpmeta>\n{}<?xpacket end=\"w\"?>",
        " ".repeat(pad)
    )
    .into_bytes()
}

pub fn camera_packet(pad: usize) -> Vec<u8> {
    packet(
        &format!(
            "<rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" \
             xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\" xmp:CreatorTool=\"Cam 1.0\" \
             tiff:Model=\"X\"/>"
        ),
        pad,
    )
}

pub fn xmp_segment(packet: &[u8]) -> Vec<u8> {
    let mut payload = XMP_ID.to_vec();
    payload.extend_from_slice(packet);
    segment(0xE1, &payload)
}

pub fn extended_segment() -> Vec<u8> {
    let mut payload = EXTENDED_ID.to_vec();
    payload.extend([b'A'; 32]);
    payload.extend(10u32.to_be_bytes());
    payload.extend(0u32.to_be_bytes());
    payload.extend(b"<extended>");
    segment(0xE1, &payload)
}

/// MPF 段（两张图）。第二张图的偏移先填 0，拼好整个文件后用 [`fix_mpf`] 填。
pub fn mpf_segment() -> Vec<u8> {
    let mut mp = b"II*\0\x08\0\0\0".to_vec();
    mp.extend(1u16.to_le_bytes());
    mp.extend(0xB002u16.to_le_bytes()); // MPEntry
    mp.extend(7u16.to_le_bytes());
    mp.extend(32u32.to_le_bytes());
    mp.extend(26u32.to_le_bytes()); // 数据在偏移 26
    mp.extend(0u32.to_le_bytes());
    for _ in 0..2 {
        mp.extend([0u8; 16]);
    }
    let mut payload = b"MPF\0".to_vec();
    payload.extend(mp);
    segment(0xE2, &payload)
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).position(|w| w == needle)
}

/// MP 头（偏移的基准）在文件里的位置。
pub fn mp_base(data: &[u8]) -> usize {
    find(data, b"MPF\0II*\0").expect("MPF") + 4
}

/// 第二张图相对 MP 头的偏移项在文件里的位置。
fn mp_offset_field(data: &[u8]) -> usize {
    mp_base(data) + 26 + 16 + 8
}

/// MPF 里记的第二张图在文件里的绝对位置。
pub fn second_image_at(data: &[u8]) -> usize {
    let at = mp_offset_field(data);
    let offset = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    mp_base(data) + offset as usize
}

pub fn fix_mpf(data: &mut [u8], second: usize) {
    let offset = u32::try_from(second - mp_base(data)).unwrap();
    let at = mp_offset_field(data);
    data[at..at + 4].copy_from_slice(&offset.to_le_bytes());
}

/// SOI + `head` 各段 + 图像数据。
pub fn jpeg_with(head: &[Vec<u8>]) -> Vec<u8> {
    let base = picture(1);
    let mut out = vec![0xFF, 0xD8];
    for s in head {
        out.extend_from_slice(s);
    }
    // 去掉编码器自带的 APP0，开头有哪些段完全由 `head` 决定。
    let own = if base[2..4] == [0xFF, 0xE0] {
        4 + usize::from(u16::from_be_bytes([base[4], base[5]]))
    } else {
        2
    };
    out.extend_from_slice(&base[own..]);
    out
}

/// 带 MPF 和附在 EOI 后面的第二张图。
pub fn with_second_image(head: &[Vec<u8>]) -> Vec<u8> {
    let mut data = jpeg_with(head);
    let second = data.len();
    data.extend(picture(99));
    fix_mpf(&mut data, second);
    data
}

/// SOS 之前各段：`(标记, 整段字节)`；最后一项是从 SOS 到文件末尾。
pub fn segments(data: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let layout = cardcopy_core::xmp::jpeg::layout(data).unwrap();
    let mut out: Vec<(u8, Vec<u8>)> = layout
        .segments
        .iter()
        .map(|s| (s.marker, data[s.start..s.end].to_vec()))
        .collect();
    out.push((0xDA, data[layout.sos..].to_vec()));
    out
}

pub fn is_xmp(segment: &(u8, Vec<u8>)) -> bool {
    segment.0 == 0xE1 && segment.1[4..].starts_with(XMP_ID)
}

/// 除标准 XMP 段以外，各段和压缩数据逐字节相同（独立于被测代码的本质比较）。
pub fn assert_only_xmp_differs(old: &[u8], new: &[u8]) {
    let strip = |data: &[u8]| -> Vec<(u8, Vec<u8>)> {
        segments(data).into_iter().filter(|s| !is_xmp(s)).collect()
    };
    let (a, b) = (strip(old), strip(new));
    assert_eq!(
        a.iter().map(|s| s.0).collect::<Vec<_>>(),
        b.iter().map(|s| s.0).collect::<Vec<_>>(),
        "段的种类和顺序变了"
    );
    for (x, y) in a.iter().zip(&b) {
        assert!(x.1 == y.1, "标记 FF{:02X} 的段内容变了", x.0);
    }
}
