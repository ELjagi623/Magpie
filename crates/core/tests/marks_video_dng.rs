//! P9 验收 11（R12.15、R12.17）：视频打标只进软件记录、文件逐字节不变；DNG 写 sidecar、
//! DNG 本身不变。

mod p9_common;

use std::fs;

use cardcopy_core::media::MediaKind;
use cardcopy_core::tagging::{code, video};
use cardcopy_platform::mock::MockPlatform;
use p9_common::*;

#[test]
fn video_marks_live_only_in_our_records() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let dir = tmp.path().join("clips");
    fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("C0001.MOV");
    let content: Vec<u8> = (0..10_000u32).map(|n| (n % 251) as u8).collect();
    fs::write(&clip, &content).unwrap();
    let modified = fs::metadata(&clip).unwrap().modified().unwrap();

    let written = video::write(&data, &clip, &rate(4)).unwrap();
    assert!(written.changed);
    video::write(&data, &clip, &label(Some("Green"))).unwrap();
    assert!(fs::read(&clip).unwrap() == content);
    assert_eq!(fs::metadata(&clip).unwrap().modified().unwrap(), modified);
    // 文件夹里什么都没多出来。
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    let size = content.len() as u64;
    let stamp = |path: &std::path::Path| {
        cardcopy_core::journal::mtime_ns(fs::metadata(path).unwrap().modified().unwrap())
    };
    let read = |path: &std::path::Path| {
        let marks = video::VideoMarks::load(&data).unwrap();
        marks
            .get(path, size, stamp(path), || {
                cardcopy_platform::file_stat(path).unwrap().file_id
            })
            .map(|raw| video::shown(&raw))
    };
    let now = read(&clip).unwrap();
    assert_eq!((now.rating, now.label.as_deref()), (Some(4), Some("Green")));
    // 改名后按文件编号认得回来。
    let renamed = dir.join("best.MOV");
    fs::rename(&clip, &renamed).unwrap();
    assert_eq!(read(&renamed).unwrap().rating, Some(4));
    // 同一个路径换了别的内容：不能把旧标记安到它头上。
    fs::write(&clip, b"different").unwrap();
    let marks = video::VideoMarks::load(&data).unwrap();
    assert_eq!(marks.get(&clip, 9, stamp(&clip), || None), None);

    // 撤销回到没打过的样子。
    let back = video::write(
        &data,
        &renamed,
        &cardcopy_core::xmp::MarkEdit {
            rating: cardcopy_core::xmp::Change::restore(&written.before.rating),
            label: cardcopy_core::xmp::Change::Remove,
        },
    )
    .unwrap();
    assert_eq!(video::shown(&back.after).rating, None);
    assert_eq!(read(&renamed).unwrap().label, None);
}

#[test]
fn the_photo_writer_refuses_video_and_other_files() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let platform = MockPlatform::new();
    for (name, kind) in [("a.MOV", MediaKind::Video), ("b.HEIC", MediaKind::Other)] {
        let path = tmp.path().join(name);
        fs::write(&path, b"x").unwrap();
        let failure = tagger(&platform, &data, &[], None)
            .write(&path, kind, &rate(1))
            .unwrap_err();
        assert_eq!(failure.code, code::UNSUPPORTED);
        assert_eq!(fs::read(&path).unwrap(), b"x");
    }
}

#[test]
fn dng_goes_to_a_sidecar() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let platform = MockPlatform::new();
    let dng = tmp.path().join("L1000001.DNG");
    let content = b"II*\0 pretend DNG".to_vec();
    fs::write(&dng, &content).unwrap();
    let written = tagger(&platform, &data, &[], None)
        .write(&dng, MediaKind::Raw, &rate(5))
        .unwrap();
    assert_eq!(written.target, tmp.path().join("L1000001.xmp"));
    assert!(fs::read(&dng).unwrap() == content);
}

/// 兼容性文档存在，并覆盖各格式、颜色标签、拒绝和「未经实测」说明。
#[test]
fn lightroom_compatibility_document() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/lightroom-compat.md");
    let text = fs::read_to_string(&path).expect("docs/lightroom-compat.md");
    for needed in [
        "JPEG",
        "RAF",
        "NEF",
        "ARW",
        "CR2",
        "CR3",
        "DNG",
        "视频",
        "sidecar",
        "颜色标签",
        "拒绝",
        "将 RAW 旁的 JPEG 视为单独照片",
        "未经 Lightroom 实测",
    ] {
        assert!(text.contains(needed), "文档里缺少「{needed}」");
    }
}
