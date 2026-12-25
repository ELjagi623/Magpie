//! P3 验收 1：用真实相机素材（realcard-full，只读）验证拍摄信息读取。
//!
//! 照片字段另用 `kamadak-exif`（独立实现）逐个交叉核对。

mod p3_common;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use cardcopy_core::media::{MediaInfo, MediaKind, READ_BUDGET, read_info, read_thumbnail};
use exif::{In, Tag, Value};

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_under(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn reference_text(exif: &exif::Exif, tag: Tag) -> Option<String> {
    match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(v) => {
            let s = String::from_utf8_lossy(v.first()?)
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_string();
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

/// 用独立的库读同一张 JPEG（只给它开头一段），逐项对比。
fn cross_check(path: &Path, skip: u64, info: &MediaInfo) {
    let mut head = Vec::new();
    let mut file = File::open(path).unwrap();
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(skip)).unwrap();
    file.take(256 * 1024).read_to_end(&mut head).unwrap();
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(&head))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let at = path.display();
    let capture = info.capture.as_ref().unwrap();
    assert_eq!(
        reference_text(&exif, Tag::DateTimeOriginal),
        Some(capture.naive.format("%Y:%m:%d %H:%M:%S").to_string()),
        "{at}"
    );
    assert_eq!(reference_text(&exif, Tag::Make), info.camera.make, "{at}");
    assert_eq!(reference_text(&exif, Tag::Model), info.camera.model, "{at}");
    assert_eq!(
        reference_text(&exif, Tag::OffsetTimeOriginal),
        capture.offset.map(cardcopy_core::timeline::format_offset),
        "{at}"
    );
    assert_eq!(
        reference_text(&exif, Tag::SubSecTimeOriginal),
        capture.subsec,
        "{at}"
    );
    let width = exif
        .get_field(Tag::PixelXDimension, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0));
    assert_eq!(width, info.width, "{at}");
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_card_capture_info() {
    let dcim = p3_common::fixtures_dir().join("realcard-full").join("DCIM");
    let mut files = Vec::new();
    files_under(&dcim, &mut files);
    files.sort();
    assert_eq!(files.len(), 1137, "DCIM 里的素材数");

    let mut infos = BTreeMap::new();
    let mut total_read = 0;
    for path in &files {
        let info = read_info(path).unwrap();
        assert!(info.bytes_read <= READ_BUDGET, "{}", path.display());
        total_read += info.bytes_read;
        assert!(
            info.capture.is_some(),
            "没读到拍摄时间：{}（{:?}）",
            path.display(),
            info.missing
        );
        infos.insert(path.clone(), info);
    }
    assert!(total_read <= files.len() as u64 * READ_BUDGET);
    println!(
        "读取 {total_read} 字节 / {} 个文件（平均 {} 字节）",
        files.len(),
        total_read / files.len() as u64
    );

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut checked = 0;
    for (path, info) in &infos {
        let folder = path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        *counts
            .entry(format!("{folder} {}", info.kind.as_str()))
            .or_default() += 1;
        let capture = info.capture.as_ref().unwrap();
        let at = path.display();
        if folder == "104_FUJI" {
            assert_eq!(info.camera.model.as_deref(), Some("X-Pro3"), "{at}");
            assert_eq!(info.camera.make.as_deref(), Some("FUJIFILM"), "{at}");
        } else {
            assert_eq!(info.camera.model.as_deref(), Some("NIKON D7200"), "{at}");
        }
        match info.kind {
            MediaKind::Jpeg => {
                if folder == "104_FUJI" {
                    assert_eq!(capture.offset.unwrap().local_minus_utc(), 8 * 3600, "{at}");
                } else {
                    assert!(capture.offset.is_none(), "尼康没有时区信息：{at}");
                    assert!(capture.subsec.is_some(), "尼康有亚秒：{at}");
                }
                cross_check(path, 0, info);
                checked += 1;
            }
            MediaKind::Raw => {
                let jpeg = &infos[&path.with_extension("JPG")];
                assert_eq!(info.capture, jpeg.capture, "RAF 时间与 JPG 一致：{at}");
                cross_check(path, 148, info);
                checked += 1;
            }
            MediaKind::Video => {
                assert_eq!(capture.offset.unwrap().local_minus_utc(), 0, "{at}");
                assert!(info.duration_ms.unwrap() > 0, "{at}");
            }
            _ => panic!("意外的文件：{at}"),
        }
        if matches!(info.kind, MediaKind::Jpeg | MediaKind::Raw) {
            let thumb = info.thumbnail.unwrap_or_else(|| panic!("没有缩略图：{at}"));
            let data = read_thumbnail(path, thumb).unwrap().unwrap();
            assert!(
                data.ends_with(&[0xFF, 0xD9]) || data.len() == thumb.len as usize,
                "{at}"
            );
        }
    }
    assert_eq!(
        counts.into_iter().collect::<Vec<_>>(),
        [
            ("104_FUJI jpeg".to_string(), 431),
            ("104_FUJI raw".to_string(), 431),
            ("104_FUJI video".to_string(), 5),
            ("111D7200 jpeg".to_string(), 270),
        ]
    );
    let video = &infos[&dcim.join("104_FUJI").join("DSCF4347.MOV")];
    assert_eq!(
        video.capture.as_ref().unwrap().naive.to_string(),
        "2026-11-28 00:30:14"
    );
    println!("与 kamadak-exif 交叉核对一致：{checked} 个照片文件");
}
