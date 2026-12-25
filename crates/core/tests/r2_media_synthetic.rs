//! P3 验收 2：合成样本（TIFF 系 RAW、CR3、moov 在末尾的 MP4）与容错。

use std::io::Cursor;

use cardcopy_core::fixture::media::{
    ExifSpec, THUMBS, TiffLayout, VideoSpec, cr3, jpeg, raf, tiff, video,
};
use cardcopy_core::media::{
    MediaInfo, MissingTime, READ_BUDGET, TimeSource, read_info, read_info_from, read_thumbnail,
};

fn info(name: &str, data: &[u8]) -> MediaInfo {
    read_info_from(&mut Cursor::new(data), data.len() as u64, name).unwrap()
}

fn spec() -> ExifSpec {
    ExifSpec {
        make: "SONY",
        model: "ILCE-7M4",
        serial: Some("00123456"),
        time: Some("2026:11:27 18:05:09".into()),
        offset: Some("-06:00"),
        subsec: Some("250"),
        thumb: 2,
    }
}

fn padded(mut data: Vec<u8>, to: usize) -> Vec<u8> {
    if data.len() < to {
        data.resize(to, 0xC3);
    }
    data
}

/// (文件名, 内容)
fn samples() -> Vec<(&'static str, Vec<u8>)> {
    let layout = |f: fn(&mut TiffLayout)| {
        let mut l = TiffLayout::default();
        f(&mut l);
        padded(tiff(&spec(), l), 600 * 1024)
    };
    vec![
        ("a.JPG", padded(jpeg(&spec()), 200 * 1024)),
        ("a.RAF", padded(raf(&spec()), 400 * 1024)),
        ("a.NEF", layout(|l| l.big_endian = true)),
        ("a.ARW", layout(|_| {})),
        ("a.DNG", layout(|l| l.time_in_ifd0 = true)),
        ("a.CR2", layout(|l| l.cr2 = true)),
        // Exif IFD 在离开头 1 MB 的地方：只能靠定位读取。
        ("far.NEF", layout(|l| l.exif_at = Some(1024 * 1024))),
        ("a.CR3", padded(cr3(&spec()), 300 * 1024)),
    ]
}

#[test]
fn raw_structures_are_read_within_budget() {
    let dir = tempfile::tempdir().unwrap();
    for (name, data) in samples() {
        let got = info(name, &data);
        let capture = got
            .capture
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: {:?}", got.missing));
        assert_eq!(
            capture.naive.format("%F %T").to_string(),
            "2026-11-27 18:05:09",
            "{name}"
        );
        assert_eq!(
            capture.offset.unwrap().local_minus_utc(),
            -6 * 3600,
            "{name}"
        );
        assert_eq!(capture.source, TimeSource::ExifOriginal, "{name}");
        assert_eq!(got.camera.make.as_deref(), Some("SONY"), "{name}");
        assert_eq!(got.camera.model.as_deref(), Some("ILCE-7M4"), "{name}");
        assert!(got.bytes_read <= READ_BUDGET, "{name}: {}", got.bytes_read);
        assert!(got.bytes_read < data.len() as u64, "{name} 不能读整个文件");
        assert!(got.head_hash.is_some(), "{name}");
        if name != "a.CR3" {
            assert_eq!(capture.subsec.as_deref(), Some("250"), "{name}");
            assert_eq!(got.camera.serial.as_deref(), Some("00123456"), "{name}");
            assert_eq!((got.width, got.height), (Some(6000), Some(4000)), "{name}");
        }
        let path = dir.path().join(name);
        std::fs::write(&path, &data).unwrap();
        assert_eq!(read_info(&path).unwrap(), got, "{name}");
        let thumb = got.thumbnail.unwrap_or_else(|| panic!("{name} 没有缩略图"));
        assert_eq!(
            read_thumbnail(&path, thumb).unwrap().unwrap(),
            THUMBS[2],
            "{name}"
        );
    }
}

#[test]
fn videos_with_moov_at_either_end() {
    let created = chrono::DateTime::parse_from_rfc3339("2026-11-28T00:30:14Z")
        .unwrap()
        .timestamp();
    for (name, moov_at_end) in [("a.MP4", true), ("a.MOV", false)] {
        let data = video(&VideoSpec {
            created_unix: created,
            make: Some("Sony"),
            model: Some("ILCE-7M4"),
            moov_at_end,
            data_bytes: 5 * 1024 * 1024,
        });
        let got = info(name, &data);
        let capture = got.capture.unwrap();
        assert_eq!(capture.naive.to_string(), "2026-11-28 00:30:14", "{name}");
        assert_eq!(capture.offset.unwrap().local_minus_utc(), 0, "{name}");
        assert_eq!(capture.source, TimeSource::VideoHeader);
        assert_eq!(got.duration_ms, Some(24_000));
        assert_eq!(got.camera.model.as_deref(), Some("ILCE-7M4"));
        assert!(got.bytes_read <= READ_BUDGET, "{}", got.bytes_read);
    }
    // 很多软件把创建时间写成 0：当作没有时间。
    let zero = video(&VideoSpec {
        created_unix: -2_082_844_800,
        make: None,
        model: None,
        moov_at_end: false,
        data_bytes: 100,
    });
    let got = info("z.mp4", &zero);
    assert!(got.capture.is_none());
    assert_eq!(got.missing, Some(MissingTime::NoTime));
}

#[test]
fn missing_time_has_a_reason() {
    let mut none = spec();
    none.time = None;
    assert_eq!(
        info("n.jpg", &jpeg(&none)).missing,
        Some(MissingTime::NoTime)
    );
    let mut zeros = spec();
    zeros.time = Some("0000:00:00 00:00:00".into());
    assert!(info("z.jpg", &jpeg(&zeros)).capture.is_none());
    assert_eq!(
        info("x.jpg", b"not a jpeg at all").missing,
        Some(MissingTime::BadHeader)
    );
    assert_eq!(info("empty.raf", b"").missing, Some(MissingTime::BadHeader));
    assert_eq!(
        info("a.xmp", &jpeg(&spec())).missing,
        Some(MissingTime::Unsupported)
    );
    assert_eq!(
        info("a.heic", &jpeg(&spec())).missing,
        Some(MissingTime::Unsupported)
    );
    // 扩展名写错但内容认得出来，照样能读。
    assert!(info("wrong.jpg", &raf(&spec())).capture.is_some());
}

#[test]
fn truncated_and_corrupted_files_never_panic() {
    let mut list = samples();
    for (name, moov_at_end) in [("t.mp4", true), ("t.mov", false)] {
        list.push((
            name,
            video(&VideoSpec {
                created_unix: 1_795_000_000,
                make: Some("a"),
                model: Some("b"),
                moov_at_end,
                data_bytes: 4000,
            }),
        ));
    }
    let mut rng: u64 = 0x1234_5678_9abc_def1;
    let mut next = move |n: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % n as u64) as usize
    };
    for (name, data) in list {
        // 结构都在开头几千字节里。
        let meat = data.len().min(6000);
        for len in (0..meat)
            .step_by(7)
            .chain([meat, data.len() / 2, data.len() - 1])
        {
            let got = info(name, &data[..len]);
            assert!(got.bytes_read <= READ_BUDGET);
        }
        for _ in 0..1500 {
            let mut bad = data[..meat].to_vec();
            for _ in 0..=next(6) {
                let at = next(bad.len());
                bad[at] = match next(3) {
                    0 => 0xFF,
                    1 => 0,
                    _ => next(256) as u8,
                };
            }
            let got = info(name, &bad);
            assert!(got.bytes_read <= READ_BUDGET, "{name}");
        }
    }
    // 几乎什么都没有的开头。
    for tiny in [
        &b"II*\0"[..],
        b"MM\0*\xff\xff\xff\xff",
        b"\xff\xd8\xff",
        b"\0\0\0\x01ftyp",
    ] {
        assert!(info("t.nef", tiny).capture.is_none());
    }
}

#[test]
fn hostile_pointers_do_not_loop() {
    // IFD0 的 Exif 指针和「下一个 IFD」都指向自己。
    let mut data = b"II*\0\x08\0\0\0".to_vec();
    data.extend(1u16.to_le_bytes());
    data.extend(0x8769u16.to_le_bytes());
    data.extend(4u16.to_le_bytes());
    data.extend(1u32.to_le_bytes());
    data.extend(8u32.to_le_bytes());
    data.extend(8u32.to_le_bytes());
    assert!(info("loop.nef", &data).capture.is_none());
    // 大小为 0 / 小于头部 / 极大的盒。
    for size in [0u32, 3, 8, u32::MAX] {
        let mut data = b"\0\0\0\x10ftypqt  \0\0\0\0".to_vec();
        for _ in 0..2000 {
            data.extend(size.to_be_bytes());
            data.extend(b"free");
        }
        assert!(info("boxes.mp4", &data).capture.is_none());
    }
    let mut huge = b"\0\0\0\x10ftypqt  \0\0\0\0\0\0\0\x01moov".to_vec();
    huge.extend(u64::MAX.to_be_bytes());
    assert!(info("huge.mov", &huge).capture.is_none());
}
