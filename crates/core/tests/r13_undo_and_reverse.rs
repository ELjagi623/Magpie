//! P10-4（R13.1、R13.7）：撤销后目标标记回到前值（新建的 sidecar 不删）；RAW → JPEG
//! 写进 JPEG 且本质哈希不变。

mod p10_common;

use std::fs;

use cardcopy_core::marksync::{Direction, plan};
use cardcopy_core::xmp::jpeg::essence_hash;

use p10_common::*;

#[test]
fn undo_restores_every_target_and_keeps_new_sidecars() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let writer = Writer::new();
    for n in 1..=3 {
        put_pair(root, &format!("DSCF000{n}"), &spec(n, 0));
    }
    writer.write(&root.join("DSCF0001.JPG"), &rating(3));
    writer.write(&root.join("DSCF0002.JPG"), &rating(5));
    writer.write(&root.join("DSCF0002.JPG"), &label("Red"));
    writer.write(&root.join("DSCF0002.RAF"), &rating(1));
    writer.write(&root.join("DSCF0003.JPG"), &rating(-1));
    let raws: Vec<Vec<u8>> = (1..=3)
        .map(|n| fs::read(root.join(format!("DSCF000{n}.RAF"))).unwrap())
        .collect();
    let before: Vec<_> = (1..=3)
        .map(|n| marks_of(root, &format!("DSCF000{n}.RAF")))
        .collect();

    let files = collect(root);
    let result = plan(&files, &sources(&files), Direction::JpegToRaw);
    let done = writer.apply(&files, result.will_sync.iter().chain(&result.conflicts));
    assert_eq!(done.len(), 3);
    assert_eq!(marks_of(root, "DSCF0002.RAF").rating, Some(5));
    assert!(root.join("DSCF0001.xmp").is_file());

    // 撤销 = 按写之前的原文改回去。
    for (path, change, written) in &done {
        writer.write(path, &change.replaying(&written.before));
    }
    for n in 1..=3 {
        let rel = format!("DSCF000{n}.RAF");
        assert_eq!(marks_of(root, &rel), before[n - 1], "{rel}");
        assert_eq!(
            fs::read(root.join(&rel)).unwrap(),
            raws[n - 1],
            "RAW 不改写"
        );
    }
    assert!(
        root.join("DSCF0001.xmp").is_file(),
        "撤销不删新建的 sidecar"
    );
}

#[test]
fn raw_to_jpeg_writes_into_the_jpeg_without_touching_the_image() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let writer = Writer::new();
    put_pair(root, "DSCF0001", &spec(1, 0));
    writer.write(&root.join("DSCF0001.RAF"), &rating(4));
    writer.write(&root.join("DSCF0001.RAF"), &label("Purple"));
    let jpg = root.join("DSCF0001.JPG");
    let essence = essence_hash(&fs::read(&jpg).unwrap()).unwrap();
    let raw = fs::read(root.join("DSCF0001.RAF")).unwrap();

    let files = collect(root);
    let result = plan(&files, &sources(&files), Direction::RawToJpeg);
    assert_eq!(targets(&files, &result.will_sync), ["DSCF0001.JPG"]);
    let done = writer.apply(&files, &result.will_sync);
    assert_eq!(done[0].2.target, jpg);
    let marks = marks_of(root, "DSCF0001.JPG");
    assert_eq!(
        (marks.rating, marks.label.as_deref()),
        (Some(4), Some("Purple"))
    );
    assert_eq!(essence_hash(&fs::read(&jpg).unwrap()).unwrap(), essence);
    assert_eq!(fs::read(root.join("DSCF0001.RAF")).unwrap(), raw);
    assert!(!root.join("DSCF0001.JPG.xmp").exists());
}
