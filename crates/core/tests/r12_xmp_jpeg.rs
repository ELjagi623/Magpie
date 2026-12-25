//! P9 验收 1（R12.13）：给 JPEG 打标后，除标准 XMP 段以外逐字节不变。

mod p9_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::marks::parse_xmp;
use cardcopy_core::media::xmp_packets;
use cardcopy_core::xmp::jpeg::{self, XMP_ID};
use cardcopy_core::xmp::{MAX_PACKET, MarkEdit, Refusal};
use cardcopy_platform::mock::MockPlatform;
use p9_common::*;

const DATE: &str = "2026-12-01T10:00:00-07:00";

fn rewrite(data: &[u8], edit: &MarkEdit) -> Vec<u8> {
    jpeg::rewrite(data, edit, DATE).unwrap().bytes
}

fn rating_of(data: &[u8]) -> Option<i8> {
    let mut cursor = std::io::Cursor::new(data);
    let packets = xmp_packets(&mut cursor, data.len() as u64).unwrap();
    assert_eq!(packets.len(), 1);
    parse_xmp(&packets[0]).rating
}

fn xmp_len(data: &[u8]) -> Option<usize> {
    segments(data).iter().find(|s| is_xmp(s)).map(|s| s.1.len())
}

#[test]
fn padded_segment_is_rewritten_in_place() {
    let original = with_second_image(&[
        exif_segment(),
        xmp_segment(&camera_packet(3000)),
        mpf_segment(),
    ]);
    let second = second_image_at(&original);
    let mut data = original.clone();
    for edit in [rate(3), label(Some("Red")), rate(-1), label(None), rate(0)] {
        data = rewrite(&data, &edit);
        // 有填充空间：文件大小、段长、每个字节的位置都不变。
        assert_eq!(data.len(), original.len());
        assert_eq!(xmp_len(&data), xmp_len(&original));
        assert_only_xmp_differs(&original, &data);
        assert_eq!(second_image_at(&data), second);
        assert_eq!(&data[second..second + 2], &[0xFF, 0xD8]);
        assert!(decodes(&data) && decodes(&data[second..]));
    }
    assert_eq!(rating_of(&data), Some(0));
    let text = String::from_utf8_lossy(&data);
    assert!(text.contains("xmp:CreatorTool=\"Cam 1.0\"") && text.contains("tiff:Model=\"X\""));
    assert!(!text.contains("xmp:Label"));
    assert!(text.contains(&format!("xmp:MetadataDate=\"{DATE}\"")));
}

#[test]
fn segment_grows_only_when_it_precedes_every_mpf_segment() {
    // 没有填充：必须扩大。XMP 在 MPF 之前时允许，偏移仍然指向第二张图。
    let original = with_second_image(&[
        exif_segment(),
        xmp_segment(&camera_packet(0)),
        mpf_segment(),
    ]);
    let data = rewrite(&original, &rate(5));
    assert!(data.len() > original.len() + 1500, "扩大时应留约 2 KB 填充");
    assert_only_xmp_differs(&original, &data);
    assert_eq!(rating_of(&data), Some(5));
    let second = second_image_at(&data);
    assert_eq!(&data[second..second + 2], &[0xFF, 0xD8]);
    assert!(decodes(&data[second..]));
    // 扩过一次以后再改就放得进去了。
    assert_eq!(rewrite(&data, &label(Some("Green"))).len(), data.len());

    // MPF 在 XMP 之前：挪动会让偏移失效，拒绝。
    let after_mpf = with_second_image(&[
        exif_segment(),
        mpf_segment(),
        xmp_segment(&camera_packet(0)),
    ]);
    assert_eq!(
        jpeg::rewrite(&after_mpf, &rate(5), DATE).unwrap_err(),
        Refusal::AfterMpf
    );
    // 但放得进原段时与 MPF 的先后无关。
    let padded = with_second_image(&[
        exif_segment(),
        mpf_segment(),
        xmp_segment(&camera_packet(2000)),
    ]);
    let data = rewrite(&padded, &rate(2));
    assert_eq!(data.len(), padded.len());
    assert_only_xmp_differs(&padded, &data);
}

#[test]
fn a_missing_segment_is_inserted_after_exif() {
    let original = with_second_image(&[
        segment(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0"),
        exif_segment(),
        mpf_segment(),
    ]);
    let data = rewrite(&original, &rate(4));
    let list = segments(&data);
    assert_eq!(
        list[..4].iter().map(|s| s.0).collect::<Vec<_>>(),
        [0xE0, 0xE1, 0xE1, 0xE2]
    );
    assert!(is_xmp(&list[2]), "插在 EXIF 之后、MPF 之前");
    assert_only_xmp_differs(&original, &data);
    assert_eq!(rating_of(&data), Some(4));
    let second = second_image_at(&data);
    assert!(decodes(&data[second..]));
    let packet = &list[2].1[4 + XMP_ID.len()..];
    assert!(packet.starts_with("<?xpacket begin=\"\u{feff}\"".as_bytes()));
    assert!(packet.ends_with(b"<?xpacket end=\"w\"?>"));
    assert!(packet.len() > 2000, "留有填充");

    // 没有 EXIF：插在 APP0 之后；连 APP0 都没有：紧跟 SOI。
    let plain = vec![segment(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0")];
    assert!(is_xmp(&segments(&rewrite(&jpeg_with(&plain), &rate(1)))[1]));
    assert!(is_xmp(&segments(&rewrite(&jpeg_with(&[]), &rate(1)))[0]));
    // MPF 排在插入点之前：拒绝。
    let weird = with_second_image(&[mpf_segment(), exif_segment()]);
    assert_eq!(
        jpeg::rewrite(&weird, &rate(1), DATE).unwrap_err(),
        Refusal::AfterMpf
    );
}

#[test]
fn extended_xmp_is_left_alone() {
    let original = jpeg_with(&[
        exif_segment(),
        xmp_segment(&camera_packet(0)),
        extended_segment(),
    ]);
    let data = rewrite(&original, &rate(3));
    assert_only_xmp_differs(&original, &data);
    assert!(segments(&data).iter().any(|s| s.1 == extended_segment()));
    // 只有扩展部分、没有主体：不猜。
    let lonely = jpeg_with(&[exif_segment(), extended_segment()]);
    assert_eq!(
        jpeg::rewrite(&lonely, &rate(3), DATE).unwrap_err(),
        Refusal::ExtendedWithoutStandard
    );
}

#[test]
fn anything_doubtful_is_refused() {
    let refuse = |data: &[u8]| jpeg::rewrite(data, &rate(3), DATE).unwrap_err();
    let good = camera_packet(100);

    assert_eq!(refuse(b"not a jpeg"), Refusal::NotJpeg);
    let whole = jpeg_with(&[xmp_segment(&good)]);
    // 没拷完的文件。
    assert_eq!(refuse(&whole[..whole.len() - 2]), Refusal::Truncated);
    assert_eq!(refuse(&whole[..40]), Refusal::Truncated);
    assert_eq!(
        refuse(&jpeg_with(&[xmp_segment(&good), xmp_segment(&good)])),
        Refusal::MultipleXmp
    );
    // UTF-16。
    let utf16: Vec<u8> = "<x/>".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(refuse(&jpeg_with(&[xmp_segment(&utf16)])), Refusal::NotUtf8);
    assert_eq!(
        refuse(&jpeg_with(&[xmp_segment(b"<x/>\xff\xfe")])),
        Refusal::NotUtf8
    );
    for broken in [
        &b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><unclosed>"[..],
        b"<x:xmpmeta><rdf:RDF/></x:xmpmeta>",
        b"<!DOCTYPE x [<!ENTITY e \"y\">]><x/>",
    ] {
        assert_eq!(refuse(&jpeg_with(&[xmp_segment(broken)])), Refusal::BadXml);
    }
    assert_eq!(
        refuse(&jpeg_with(&[xmp_segment(b"<root/>")])),
        Refusal::Structure
    );
    let read_only = String::from_utf8(good.clone())
        .unwrap()
        .replace("end=\"w\"", "end=\"r\"");
    assert_eq!(
        refuse(&jpeg_with(&[xmp_segment(read_only.as_bytes())])),
        Refusal::ReadOnlyPacket
    );
    // 加上属性以后超过一个段能装下的大小。
    let filled = |n: usize| {
        packet(
            &format!(
                "<rdf:Description rdf:about=\"\" xmlns:d=\"urn:d\" d:v=\"{}\"/>",
                "v".repeat(n)
            ),
            0,
        )
    };
    let huge = filled(MAX_PACKET - filled(0).len() - 20);
    assert_eq!(huge.len(), MAX_PACKET - 20);
    assert_eq!(refuse(&jpeg_with(&[xmp_segment(&huge)])), Refusal::TooLarge);
}

#[test]
fn written_through_the_tagger_the_file_matches_byte_for_byte_outside_xmp() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let path = tmp.path().join("A.JPG");
    let original = with_second_image(&[
        exif_segment(),
        xmp_segment(&camera_packet(3000)),
        mpf_segment(),
    ]);
    fs::write(&path, &original).unwrap();
    let platform = MockPlatform::new();
    let written = tagger(&platform, &data_dir, &[], None)
        .write(&path, cardcopy_core::media::MediaKind::Jpeg, &rate(3))
        .unwrap();
    assert!(written.changed);
    let now = fs::read(&path).unwrap();
    assert_eq!(now.len(), original.len());
    assert_only_xmp_differs(&original, &now);
    assert_eq!(rating_of(&now), Some(3));
    let names: Vec<String> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "data")
        .collect();
    assert_eq!(names, ["A.JPG"], "不能留下临时文件或备份");

    // 再打同样的星级：一个字节都不写。
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let again = tagger(&platform, &data_dir, &[], None)
        .write(&path, cardcopy_core::media::MediaKind::Jpeg, &rate(3))
        .unwrap();
    assert!(!again.changed);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);

    // 本来没有任何评级的照片按「清除星级」：也不写。
    let unrated = tmp.path().join("B.JPG");
    fs::write(&unrated, &original).unwrap();
    let cleared = tagger(&platform, &data_dir, &[], None)
        .write(&unrated, cardcopy_core::media::MediaKind::Jpeg, &rate(0))
        .unwrap();
    assert!(!cleared.changed);
    assert!(fs::read(&unrated).unwrap() == original);
}

// ---------- 真实素材（复制件） ----------

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for item in fs::read_dir(dir).unwrap().flatten() {
        let path = item.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg"))
        {
            out.push(path);
        }
    }
}

fn make_of(path: &Path) -> String {
    cardcopy_core::media::read_info(path)
        .ok()
        .and_then(|i| i.camera.make)
        .unwrap_or_default()
        .to_uppercase()
}

fn has_mpf(data: &[u8]) -> bool {
    segments(data)
        .iter()
        .any(|s| s.0 == 0xE2 && s.1[4..].starts_with(b"MPF\0"))
}

/// MPF 里列的每张附加图在文件里的绝对位置。
fn mpf_images(data: &[u8]) -> Vec<(usize, usize)> {
    let layout = jpeg::layout(data).unwrap();
    let segment = layout
        .segments
        .iter()
        .find(|s| s.marker == 0xE2 && s.payload(data).starts_with(b"MPF\0"))
        .unwrap();
    let base = segment.start + 8;
    let tiff = &data[base..segment.end];
    let little = &tiff[..2] == b"II";
    let u16_at = |at: usize| {
        let b = [tiff[at], tiff[at + 1]];
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |at: usize| {
        let b: [u8; 4] = tiff[at..at + 4].try_into().unwrap();
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = u32_at(4) as usize;
    let mut out = Vec::new();
    for n in 0..usize::from(u16_at(ifd)) {
        let entry = ifd + 2 + n * 12;
        if u16_at(entry) != 0xB002 {
            continue;
        }
        let (count, at) = (u32_at(entry + 4) as usize, u32_at(entry + 8) as usize);
        for image in 0..count / 16 {
            let record = at + image * 16;
            let (size, offset) = (u32_at(record + 4) as usize, u32_at(record + 8) as usize);
            if offset != 0 {
                out.push((base + offset, size));
            }
        }
    }
    out
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_fuji_and_nikon_jpegs() {
    let fixtures = fixtures_dir();
    let mut all = Vec::new();
    walk(&fixtures.join("campus-copy"), &mut all);
    walk(&fixtures.join("realcard-small"), &mut all);
    all.sort();
    // 每个来源挑几张：富士，和带 MPF 的尼康。
    let mut picked: Vec<PathBuf> = Vec::new();
    let (mut fuji, mut nikon_mpf) = (0, 0);
    for path in &all {
        let make = make_of(path);
        if make.contains("FUJI") && fuji < 6 {
            fuji += 1;
            picked.push(path.clone());
        } else if make.contains("NIKON") && nikon_mpf < 6 && has_mpf(&fs::read(path).unwrap()) {
            nikon_mpf += 1;
            picked.push(path.clone());
        }
    }
    assert!(fuji >= 2, "没找到富士原片");
    assert!(nikon_mpf >= 2, "没找到带 MPF 的尼康原片");

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let platform = MockPlatform::new();
    let mut same_size = 0;
    for (n, source) in picked.iter().enumerate() {
        let dir = tmp.path().join(n.to_string());
        fs::create_dir_all(&dir).unwrap();
        let path = private_copy(source, &dir);
        let original = fs::read(&path).unwrap();
        let images = if has_mpf(&original) {
            mpf_images(&original)
        } else {
            Vec::new()
        };
        for edit in [rate(3), label(Some("Blue")), rate(-1), label(None), rate(0)] {
            tagger(&platform, &data_dir, &[], None)
                .write(&path, cardcopy_core::media::MediaKind::Jpeg, &edit)
                .unwrap_or_else(|e| panic!("{}: {}", source.display(), e.message()));
            let now = fs::read(&path).unwrap();
            assert_only_xmp_differs(&original, &now);
            if !images.is_empty() {
                let moved = mpf_images(&now);
                assert_eq!(moved.len(), images.len());
                for (&(at, size), &(was, _)) in moved.iter().zip(&images) {
                    assert_eq!(&now[at..at + 2], &[0xFF, 0xD8], "{}", source.display());
                    assert!(now[at..at + size] == original[was..was + size]);
                    assert!(decodes(&now[at..at + size]));
                }
            }
        }
        assert!(decodes(&fs::read(&path).unwrap()));
        if fs::metadata(&path).unwrap().len() == original.len() as u64 {
            same_size += 1;
        }
        println!(
            "{}: {} 字节 -> {} 字节，MPF 附加图 {} 张",
            source.file_name().unwrap().to_string_lossy(),
            original.len(),
            fs::metadata(&path).unwrap().len(),
            images.len()
        );
    }
    // 原片自带的 XMP 段有十几 KB 填充：大小应当不变。
    assert_eq!(same_size, picked.len(), "有填充空间的原片大小变了");
}
