//! P8 验收 3（R12.12）：读出照片上已有的星级。
//!
//! - 真实素材：`CARDCOPY_FIXTURES\campus-copy`（手动导出、用 Bridge 选过片的副本）。跑法：
//!   `cargo test -p cardcopy-core --release --test read_marks_real -- --include-ignored`。
//!   结束时把每个文件的类型和标记写到 `target\tmp\p8\campus.json`，前端筛选单测用它核对
//!   「3 星及以上」得 107。
//! - 合成部分：各种存放位置和优先级。

mod p8_common;

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cardcopy_core::browse::Entry;
use cardcopy_core::browse::session::{BrowseOptions, Browser, OpenRequest};
use cardcopy_core::marks::Marks;
use cardcopy_core::media::MediaKind;
use cardcopy_core::thumbs::cache::ThumbCache;
use p8_common::*;
use serde_json::json;

fn xmp(attrs: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" {attrs}/>\
         </rdf:RDF></x:xmpmeta>"
    )
}

/// 只有结构的小 JPEG：可选的 EXIF 评级和内嵌 XMP。
fn jpeg(exif_rating: Option<u16>, packet: Option<&str>) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    let segment = |out: &mut Vec<u8>, body: &[u8]| {
        out.extend([0xFF, 0xE1]);
        out.extend((body.len() as u16 + 2).to_be_bytes());
        out.extend(body);
    };
    if let Some(rating) = exif_rating {
        let mut body = b"Exif\0\0II\x2a\0\x08\0\0\0".to_vec();
        body.extend(1u16.to_le_bytes());
        body.extend(0x4746u16.to_le_bytes());
        body.extend(3u16.to_le_bytes());
        body.extend(1u32.to_le_bytes());
        body.extend(u32::from(rating).to_le_bytes());
        body.extend(0u32.to_le_bytes());
        segment(&mut out, &body);
    }
    if let Some(packet) = packet {
        let mut body = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        body.extend(packet.as_bytes());
        segment(&mut out, &body);
    }
    out.extend([0xFF, 0xDA, 0, 2, 0xFF, 0xD9]);
    out
}

/// 富士 RAF 的壳：内嵌 JPEG 的位置写在 `0x54`。
fn raf(inner: &[u8]) -> Vec<u8> {
    let mut out = b"FUJIFILMCCD-RAW ".to_vec();
    out.resize(0x100, 0);
    out[0x54..0x58].copy_from_slice(&0x100u32.to_be_bytes());
    out[0x58..0x5C].copy_from_slice(&(inner.len() as u32).to_be_bytes());
    out.extend(inner);
    out
}

fn marks_of<'a>(entries: &'a [Entry], name: &str) -> &'a Marks {
    &entries
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("没有 {name}"))
        .info
        .as_ref()
        .unwrap()
        .marks
}

#[test]
fn where_marks_are_read_from() {
    let tmp = tempfile::tempdir().unwrap();
    let write = |name: &str, data: &[u8]| fs::write(tmp.path().join(name), data).unwrap();
    // JPEG：内嵌 XMP 优先于 EXIF；没有 XMP 评级才看 EXIF（只认大于 0）。
    write(
        "a.jpg",
        &jpeg(Some(2), Some(&xmp("xmp:Rating=\"4\" xmp:Label=\"Red\""))),
    );
    write("b.jpg", &jpeg(Some(2), None));
    write("c.jpg", &jpeg(Some(0), None));
    write("d.jpg", &jpeg(Some(5), Some(&xmp("xmp:Rating=\"0\""))));
    write("e.jpg", &jpeg(None, Some(&xmp("xmp:Rating=\"-1\""))));
    // JPEG 旁边的 .xmp 不算。
    write("f.jpg", &jpeg(None, None));
    write("f.xmp", xmp("xmp:Rating=\"5\"").as_bytes());
    // RAW：sidecar（扩展名不分大小写）优先于里面写的。
    write(
        "g.RAF",
        &raf(&jpeg(
            None,
            Some(&xmp("xmp:Rating=\"1\" xmp:Label=\"Blue\"")),
        )),
    );
    write("g.XMP", xmp("xmp:Rating=\"3\"").as_bytes());
    write("h.RAF", &raf(&jpeg(Some(2), None)));
    write(
        "i.RAF",
        &raf(&jpeg(
            None,
            Some(&xmp("xmp:Rating=\"2\" xmp:Label=\"Green\"")),
        )),
    );
    // sidecar 里没有评级时退回相机写在里面的。
    write("j.RAF", &raf(&jpeg(Some(4), None)));
    write("j.xmp", xmp("xmp:Label=\"Yellow\"").as_bytes());
    // 视频只看 sidecar。
    write("k.MOV", b"\0\0\0\x14ftypqt  \0\0\0\0qt  ");
    write("k.xmp", xmp("xmp:Rating=\"5\"").as_bytes());
    // 坏的 sidecar 当没有。
    write("l.RAF", &raf(&jpeg(None, None)));
    write("l.xmp", b"<x:xmpmeta broken");

    let entries = read_folder(tmp.path());
    let expect = |name: &str, rating: Option<u8>, rejected: bool, label: Option<&str>| {
        assert_eq!(
            *marks_of(&entries, name),
            Marks {
                rating,
                rejected,
                label: label.map(str::to_string)
            },
            "{name}"
        );
    };
    expect("a.jpg", Some(4), false, Some("Red"));
    expect("b.jpg", Some(2), false, None);
    expect("c.jpg", None, false, None);
    expect("d.jpg", None, false, None);
    expect("e.jpg", None, true, None);
    expect("f.jpg", None, false, None);
    expect("g.RAF", Some(3), false, None);
    expect("h.RAF", Some(2), false, None);
    expect("i.RAF", Some(2), false, Some("Green"));
    expect("j.RAF", Some(4), false, Some("Yellow"));
    expect("k.MOV", Some(5), false, None);
    expect("l.RAF", None, false, None);
}

/// 打开着文件夹时别的程序改、删、新建 `.xmp`：标记重读，文件的号不变、仍能按号取到
/// （缩略图和全屏预览按号取图）。
#[test]
fn sidecar_changes_are_picked_up_while_the_folder_is_open() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("shoot");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("a.RAF"), raf(&jpeg(None, None))).unwrap();
    let data = tmp.path().join("data");
    let cache = Arc::new(ThumbCache::new(&data, 1 << 20));
    let browser = Browser::new(&data, cache, BrowseOptions::default(), Arc::new(|_| {}));
    browser
        .open(OpenRequest {
            folder: folder.clone(),
            include_sub: true,
            watch_root: Some(tmp.path().join("shoot")),
        })
        .unwrap();
    let wait = |expected: Option<u8>| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let entry = browser.entries().remove(0);
            if !entry.needs_read() && entry.info.as_ref().unwrap().marks.rating == expected {
                return entry;
            }
            assert!(Instant::now() < end, "等不到星级 {expected:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let first = wait(None);
    for (content, expected) in [
        (Some("xmp:Rating=\"3\""), Some(3)),
        (Some("xmp:Rating=\"5\" xmp:Label=\"Red\""), Some(5)),
        (None, None),
    ] {
        match content {
            Some(attrs) => fs::write(folder.join("a.xmp"), xmp(attrs)).unwrap(),
            None => fs::remove_file(folder.join("a.xmp")).unwrap(),
        }
        let entry = wait(expected);
        assert_eq!(entry.id, first.id, "文件本身没变，号不变");
        assert!(browser.source(entry.id).is_some(), "按号还能取到");
    }
    browser.close();
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn campus_copy_has_107_three_star_jpegs() {
    let entries = read_folder(&fixtures_dir().join("campus-copy"));
    let media: Vec<&Entry> = entries.iter().filter(|e| e.is_media()).collect();
    let three: Vec<&&Entry> = media
        .iter()
        .filter(|e| e.info.as_ref().unwrap().marks.rating == Some(3))
        .collect();
    assert_eq!(three.len(), 107);
    assert!(
        three.iter().all(|e| e.kind == MediaKind::Jpeg),
        "3 星的都是 JPG"
    );
    // 其余一律未打星，也没有拒绝。
    for e in &media {
        let m = &e.info.as_ref().unwrap().marks;
        assert!(!m.rejected, "{}", e.rel);
        assert!(
            matches!(m.rating, None | Some(3)),
            "{}: {:?}",
            e.rel,
            m.rating
        );
    }
    assert_eq!(
        media
            .iter()
            .filter(|e| e.info.as_ref().unwrap().marks.rank() >= 3)
            .count(),
        107
    );
    println!("campus-copy：{} 个照片和视频，3 星 107 个", media.len());
    let dump: Vec<_> = media
        .iter()
        .map(|e| {
            let m = &e.info.as_ref().unwrap().marks;
            json!({"name": e.name, "path": e.rel, "kind": e.kind.as_str(),
                   "rating": m.rating, "rejected": m.rejected, "label": m.label})
        })
        .collect();
    write_dump("campus.json", &json!({"entries": dump}));
}
