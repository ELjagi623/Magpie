//! P10-2（R13.4、R13.9）：不误配对。同主文件名但拍摄时间相差超过 1 秒、相机不同、同目录
//! 两个 RAW 候选、不在同一个文件夹、读不出拍摄信息，一律不配对、不同步。

mod p10_common;

use std::fs;

use cardcopy_core::browse::list_media;
use cardcopy_core::fixture::media::ExifSpec;
use cardcopy_core::marksync::{Direction, plan};
use cardcopy_core::pairing::{self, reason};

use p10_common::*;

#[test]
fn same_name_alone_is_not_a_pair() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let writer = Writer::new();
    // A：真正的一对（RAW 晚 1 秒也算）。
    put_jpeg(root, "A/DSCF0001.JPG", &spec(0, 1));
    put_raf(root, "A/DSCF0001.RAF", &spec(0, 2));
    // B：时间差 5 秒。
    put_jpeg(root, "A/DSCF0002.JPG", &spec(1, 0));
    put_raf(root, "A/DSCF0002.RAF", &spec(1, 5));
    // C：相机型号不同。
    put_jpeg(root, "A/DSCF0003.JPG", &spec(2, 0));
    put_raf(
        root,
        "A/DSCF0003.RAF",
        &ExifSpec {
            model: "X-T5",
            ..spec(2, 0)
        },
    );
    // D：机身序列号不同。
    put_jpeg(root, "A/DSCF0004.JPG", &spec(3, 0));
    put_raf(
        root,
        "A/DSCF0004.RAF",
        &ExifSpec {
            serial: Some("OTHER002"),
            ..spec(3, 0)
        },
    );
    // E：同目录两个 RAW 候选。
    put_pair(root, "A/DSCF0005", &spec(4, 0));
    put_raf(root, "A/DSCF0005.DNG", &spec(4, 0));
    // F：同名但在别的文件夹。
    put_jpeg(root, "A/DSCF0006.JPG", &spec(5, 0));
    put_raf(root, "B/DSCF0006.RAF", &spec(5, 0));
    // G：RAW 是坏的（读不出拍摄信息）。
    put_jpeg(root, "A/DSCF0007.JPG", &spec(6, 0));
    fs::write(root.join("A/DSCF0007.RAF"), b"not a raw file at all").unwrap();
    // H：空文件。
    put_jpeg(root, "A/DSCF0008.JPG", &spec(7, 0));
    fs::write(root.join("A/DSCF0008.RAF"), b"").unwrap();
    // I：主文件名大小写不同仍是一对。
    put_jpeg(root, "A/dscf0009.jpg", &spec(8, 0));
    put_raf(root, "A/DSCF0009.RAF", &spec(8, 0));

    for n in 1..=9 {
        let name = if n == 9 {
            "A/dscf0009.jpg".to_string()
        } else {
            format!("A/DSCF000{n}.JPG")
        };
        writer.write(&cardcopy_core::scan::join_rel(root, &name), &rating(3));
    }
    let files = collect(root);
    let result = plan(&files, &sources(&files), Direction::JpegToRaw);
    assert_eq!(
        targets(&files, &result.will_sync),
        ["A/DSCF0001.RAF", "A/DSCF0009.RAF"]
    );
    assert!(result.conflicts.is_empty());
    let why: Vec<(String, &str)> = unpaired(&files, &result);
    let expect = [
        ("A/DSCF0002.JPG", reason::TIME),
        ("A/DSCF0003.JPG", reason::CAMERA),
        ("A/DSCF0004.JPG", reason::CAMERA),
        ("A/DSCF0005.JPG", reason::MULTIPLE),
        ("A/DSCF0006.JPG", reason::NO_PARTNER),
        ("A/DSCF0007.JPG", reason::UNREADABLE),
        ("A/DSCF0008.JPG", reason::UNREADABLE),
    ];
    assert_eq!(why.len(), expect.len(), "{why:?}");
    for (got, want) in why.iter().zip(expect) {
        assert_eq!((got.0.as_str(), got.1), want);
        assert!(!cardcopy_core::i18n::tr(got.1, &[]).starts_with("pair."));
    }

    // 执行同步：只有真正的配对多了 sidecar。
    writer.apply(&files, &result.will_sync);
    let mut sidecars: Vec<String> = list_media(root, true)
        .unwrap()
        .iter()
        .flat_map(|e| e.sidecars.iter().map(|s| s.name.clone()))
        .collect();
    sidecars.sort();
    assert_eq!(sidecars, ["DSCF0001.xmp", "DSCF0009.xmp"]);
}

/// 拍摄信息还没读出来时不下结论（界面里后台还在读的时候）。
#[test]
fn nothing_pairs_before_the_capture_information_is_read() {
    let tmp = tempfile::tempdir().unwrap();
    put_pair(tmp.path(), "DSCF0001", &spec(0, 0));
    let mut entries = list_media(tmp.path(), false).unwrap();
    assert!(pairing::pair_map(&entries).is_empty());
    for e in &mut entries {
        let (summary, _, _) =
            cardcopy_core::browse::read_summary(&tmp.path().join(&e.name), &e.sidecars);
        e.info = Some(summary);
    }
    let map = pairing::pair_map(&entries);
    assert_eq!(map["DSCF0001.JPG"], "DSCF0001.RAF");
    assert_eq!(map["DSCF0001.RAF"], "DSCF0001.JPG");
}
