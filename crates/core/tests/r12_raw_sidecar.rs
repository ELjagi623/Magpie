//! P9 验收 3（R12.11、R12.13）：RAW 文件一个字节都不改，标记写在旁边的 `.xmp`。

mod p9_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::marks::{self, Marks};
use cardcopy_core::media::MediaKind;
use cardcopy_core::tagging::{Tagger, code};
use cardcopy_platform::mock::MockPlatform;
use p9_common::*;

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn snapshot(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    (
        fs::read(path).unwrap(),
        fs::metadata(path).unwrap().modified().unwrap(),
    )
}

/// 独立解析 sidecar：Rating 必须在 XMP 命名空间下。
fn independent_rating(sidecar: &Path) -> Option<String> {
    let text = fs::read_to_string(sidecar).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    doc.descendants()
        .filter(|n| {
            n.tag_name().namespace() == Some(NS_RDF) && n.tag_name().name() == "Description"
        })
        .find_map(|n| n.attribute((NS_XMP, "Rating")).map(str::to_string))
}

fn shown(raw: &Path, sidecar: &PathBuf) -> Marks {
    let info = cardcopy_core::media::read_info(raw).ok();
    marks::read_marks(raw, MediaKind::Raw, Some(sidecar), info.as_ref()).unwrap()
}

/// 打星、颜色、拒绝、清除，每一步 RAW 都逐字节不变。
fn exercise(platform: &MockPlatform, data_dir: &Path, raw: &Path) {
    let t: Tagger<'_> = tagger(platform, data_dir, &[], None);
    let original = snapshot(raw);
    let sidecar = raw.with_extension("xmp");
    let existed = sidecar.exists();
    for (edit, rating) in [
        (rate(3), Some("3")),
        (label(Some("Red")), Some("3")),
        (rate(-1), Some("-1")),
        (label(None), Some("-1")),
        (rate(0), Some("0")),
    ] {
        let written = t
            .write(raw, MediaKind::Raw, &edit)
            .unwrap_or_else(|e| panic!("{}: {}", raw.display(), e.message()));
        assert!(snapshot(raw) == original, "RAW 被改了：{}", raw.display());
        assert!(written.changed);
        assert_eq!(independent_rating(&written.target).as_deref(), rating);
    }
    let now = shown(raw, &sidecar);
    assert_eq!((now.rating, now.rejected, now.label), (None, false, None));
    assert!(existed || sidecar.exists());
    // RAW 的改写不进打标记录（原文件没变，备份识别走普通路径）。
    assert!(!data_dir.join("records").join("marked.jsonl").exists());
}

#[test]
fn every_raw_format_gets_a_sidecar_and_stays_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let platform = MockPlatform::new();
    for (i, ext) in ["NEF", "ARW", "CR2", "CR3", "DNG", "RAF"]
        .iter()
        .enumerate()
    {
        let dir = tmp.path().join(ext);
        fs::create_dir_all(&dir).unwrap();
        let raw = dir.join(format!("IMG_{i:04}.{ext}"));
        let content: Vec<u8> = (0..4096u32).map(|n| (n * 31 + i as u32) as u8).collect();
        fs::write(&raw, content).unwrap();
        exercise(&platform, &data_dir, &raw);
        assert_eq!(
            listing(&dir),
            [format!("IMG_{i:04}.{ext}"), format!("IMG_{i:04}.xmp")]
        );
    }
}

#[test]
fn a_new_sidecar_looks_like_the_adobe_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = tmp.path().join("DSCF0001.RAF");
    fs::write(&raw, b"raw").unwrap();
    let platform = MockPlatform::new();
    let data = tmp.path().join("data");
    tagger(&platform, &data, &[], None)
        .write(&raw, MediaKind::Raw, &rate(3))
        .unwrap();
    let text = fs::read_to_string(tmp.path().join("DSCF0001.xmp")).unwrap();
    assert!(!text.contains("xpacket"));
    assert!(text.starts_with("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Magpie "));
    assert!(text.contains("xmp:Rating=\"3\""));
    let doc = roxmltree::Document::parse(&text).unwrap();
    let date = doc
        .descendants()
        .find_map(|n| n.attribute((NS_XMP, "MetadataDate")))
        .unwrap();
    // 带时区偏移的 ISO 8601。
    assert!(chrono::DateTime::parse_from_rfc3339(date).is_ok(), "{date}");
}

#[test]
fn an_existing_sidecar_keeps_its_name_and_content() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = tmp.path().join("DSCF0002.RAF");
    fs::write(&raw, b"raw").unwrap();
    let upper = tmp.path().join("dscf0002.XMP");
    fs::write(
        &upper,
        format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{NS_RDF}\">\
             <rdf:Description rdf:about=\"\" xmlns:crs=\"urn:crs\" crs:Exposure=\"+1\"/>\
             </rdf:RDF></x:xmpmeta>"
        ),
    )
    .unwrap();
    let platform = MockPlatform::new();
    let data = tmp.path().join("data");
    let written = tagger(&platform, &data, &[], None)
        .write(&raw, MediaKind::Raw, &rate(2))
        .unwrap();
    assert_eq!(written.target.file_name().unwrap(), "dscf0002.XMP");
    let names = listing(tmp.path());
    assert_eq!(
        names
            .iter()
            .filter(|n| n.to_lowercase().ends_with(".xmp"))
            .count(),
        1
    );
    assert!(
        names.contains(&"dscf0002.XMP".to_string()),
        "不能改大小写：{names:?}"
    );
    let text = fs::read_to_string(&upper).unwrap();
    assert!(text.contains("crs:Exposure=\"+1\"") && text.contains("xmp:Rating=\"2\""));
}

#[test]
fn two_raws_with_one_stem_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["X.NEF", "x.DNG", "X.JPG", "Y.NEF", "Y.MOV"] {
        fs::write(tmp.path().join(name), name.as_bytes()).unwrap();
    }
    let platform = MockPlatform::new();
    let data = tmp.path().join("data");
    let t = tagger(&platform, &data, &[], None);
    for name in ["X.NEF", "x.DNG"] {
        let failure = t
            .write(&tmp.path().join(name), MediaKind::Raw, &rate(1))
            .unwrap_err();
        assert_eq!(failure.code, code::SHARED_SIDECAR);
        assert!(failure.detail.unwrap().to_lowercase().contains("x."));
    }
    assert!(!tmp.path().join("X.xmp").exists());
    // 同主文件名的 JPEG、视频不算冲突。
    t.write(&tmp.path().join("Y.NEF"), MediaKind::Raw, &rate(1))
        .unwrap();
}

#[test]
fn unreadable_sidecars_are_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = tmp.path().join("A.CR3");
    fs::write(&raw, b"raw").unwrap();
    let platform = MockPlatform::new();
    let data = tmp.path().join("data");
    let t = tagger(&platform, &data, &[], None);
    let sidecar = tmp.path().join("A.xmp");
    let utf16: Vec<u8> = "\u{feff}<x/>"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for content in [&utf16[..], b"<x:xmpmeta", b"not xml"] {
        fs::write(&sidecar, content).unwrap();
        let failure = t.write(&raw, MediaKind::Raw, &rate(1)).unwrap_err();
        assert!(
            failure.code.starts_with("mark.refused."),
            "{}",
            failure.code
        );
        assert_eq!(fs::read(&sidecar).unwrap(), content);
        assert_eq!(listing(tmp.path()), ["A.CR3", "A.xmp"]);
    }
}

#[test]
fn clearing_an_unrated_raw_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = tmp.path().join("A.ARW");
    fs::write(&raw, b"raw").unwrap();
    let platform = MockPlatform::new();
    let data = tmp.path().join("data");
    let t = tagger(&platform, &data, &[], None);
    for edit in [rate(0), label(None)] {
        assert!(!t.write(&raw, MediaKind::Raw, &edit).unwrap().changed);
    }
    assert_eq!(listing(tmp.path()), ["A.ARW"]);
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_raf_files() {
    fn first_rafs(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut items: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        items.sort();
        for path in items {
            if path.is_dir() {
                first_rafs(&path, out);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("raf"))
                && out.len() < 3
            {
                out.push(path);
            }
        }
    }
    let mut rafs = Vec::new();
    first_rafs(&fixtures_dir().join("campus-copy"), &mut rafs);
    assert_eq!(rafs.len(), 3);
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let platform = MockPlatform::new();
    for (i, source) in rafs.iter().enumerate() {
        let dir = tmp.path().join(i.to_string());
        fs::create_dir_all(&dir).unwrap();
        let raw = private_copy(source, &dir);
        let acr = source.with_extension("xmp");
        if acr.is_file() {
            private_copy(&acr, &dir);
        }
        exercise(&platform, &data, &raw);
    }
}
