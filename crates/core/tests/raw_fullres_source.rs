//! P8 验收 7（R12.4）：RAW 100% 查看的清晰度来源。
//!
//! - 合成 RAW（TIFF 结构，传感器 3000×2000）走完整条链：内嵌预览 → 同名 JPEG → 系统解码
//!   → 「分辨率有限」。系统解码器用模拟平台代替。
//! - 真实富士 RAF（`CARDCOPY_FIXTURES\realcard-small`）：用 4416×2944 的内嵌预览。跑法：
//!   `cargo test -p cardcopy-core --release --test raw_fullres_source -- --include-ignored --nocapture`。

mod p8_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::media::{self, MediaKind, preview};
use cardcopy_core::thumbs::{code, raster};
use cardcopy_core::viewer::{self, FullImage, FullKind};
use cardcopy_platform::ShellImage;
use cardcopy_platform::mock::MockPlatform;
use p8_common::fixtures_dir;

const SENSOR: (u32, u32) = (3000, 2000);
const SHOT: &str = "2026:11:27 14:30:11";

fn pixels(width: u32, height: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let red = x < width / 2 && y < height / 2;
            data.extend(if red { [220, 20, 20] } else { [128, 128, 128] });
        }
    }
    data
}

fn plain_jpeg(width: u32, height: u32) -> Vec<u8> {
    raster::encode(
        &raster::Rgb {
            width,
            height,
            data: pixels(width, height),
        },
        80,
    )
    .unwrap()
}

/// 带 EXIF 拍摄时间的 JPEG。
fn jpeg_taken(width: u32, height: u32, taken: &str) -> Vec<u8> {
    let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
    // IFD0（偏移 8）只有指向 Exif IFD 的一项；Exif IFD 在 26，字符串在 44。
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(0x8769u16.to_le_bytes());
    tiff.extend(4u16.to_le_bytes());
    tiff.extend(1u32.to_le_bytes());
    tiff.extend(26u32.to_le_bytes());
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(0x9003u16.to_le_bytes());
    tiff.extend(2u16.to_le_bytes());
    tiff.extend(20u32.to_le_bytes());
    tiff.extend(44u32.to_le_bytes());
    tiff.extend(0u32.to_le_bytes());
    assert_eq!(tiff.len(), 44);
    tiff.extend(taken.as_bytes());
    tiff.push(0);
    let mut out = plain_jpeg(width, height);
    let mut segment = vec![0xFF, 0xE1];
    segment.extend((tiff.len() as u16 + 8).to_be_bytes());
    segment.extend(b"Exif\0\0");
    segment.extend(tiff);
    out.splice(2..2, segment);
    out
}

/// 合成 RAW：IFD0 记拍摄时间和方向，SubIFD 是传感器图（尺寸 [`SENSOR`]），IFD1 指向一张
/// 内嵌预览。
fn synthetic_raw(preview: Option<(u32, u32)>, orientation: u16) -> Vec<u8> {
    let mut out = b"II\x2a\0\0\0\0\0".to_vec();
    let blob = |out: &mut Vec<u8>, data: &[u8]| {
        let at = out.len() as u32;
        out.extend(data);
        if out.len() % 2 == 1 {
            out.push(0);
        }
        at
    };
    let ifd = |out: &mut Vec<u8>, entries: &[(u16, u16, u32, u32)], next: u32| {
        let at = out.len() as u32;
        out.extend((entries.len() as u16).to_le_bytes());
        for &(tag, kind, count, value) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
        out.extend(next.to_le_bytes());
        at
    };
    let next = match preview {
        Some((w, h)) => {
            let data = plain_jpeg(w, h);
            let at = blob(&mut out, &data);
            ifd(
                &mut out,
                &[(0x0201, 4, 1, at), (0x0202, 4, 1, data.len() as u32)],
                0,
            )
        }
        None => 0,
    };
    let sensor = ifd(
        &mut out,
        &[(0x0100, 4, 1, SENSOR.0), (0x0101, 4, 1, SENSOR.1)],
        0,
    );
    let taken = blob(&mut out, format!("{SHOT}\0").as_bytes());
    let exif = ifd(&mut out, &[(0x9003, 2, 20, taken)], 0);
    let first = ifd(
        &mut out,
        &[
            (0x0100, 4, 1, 160),
            (0x0101, 4, 1, 120),
            (0x0112, 3, 1, u32::from(orientation)),
            (0x014A, 4, 1, sensor),
            (0x8769, 4, 1, exif),
        ],
        next,
    );
    out[4..8].copy_from_slice(&first.to_le_bytes());
    out
}

struct Case {
    dir: tempfile::TempDir,
    platform: MockPlatform,
}

impl Case {
    fn new(preview: Option<(u32, u32)>, orientation: u16) -> Case {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("A.NEF"),
            synthetic_raw(preview, orientation),
        )
        .unwrap();
        Case {
            dir,
            platform: MockPlatform::new(),
        }
    }

    fn raw(&self) -> PathBuf {
        self.dir.path().join("A.NEF")
    }

    fn pair(&self, width: u32, height: u32, taken: &str) -> PathBuf {
        let path = self.dir.path().join("A.JPG");
        fs::write(&path, jpeg_taken(width, height, taken)).unwrap();
        path
    }

    fn system_decoder(&self, width: u32, height: u32) {
        self.platform.set_decodable(
            &self.raw(),
            ShellImage {
                width,
                height,
                rgb: pixels(width, height),
            },
        );
    }

    fn full(&self, pair: Option<&Path>) -> FullImage {
        viewer::full_image(&self.raw(), MediaKind::Raw, pair, &self.platform).unwrap()
    }

    fn decoder_calls(&self) -> usize {
        self.platform.decode_calls.lock().unwrap().len()
    }
}

/// 结果里 JPEG 的实际像素尺寸要和报告的一致。
fn checked(image: &FullImage, kind: FullKind, size: (u32, u32)) {
    assert_eq!(image.kind, kind);
    assert_eq!((image.width, image.height), size, "{kind:?}");
    let decoded = raster::decode_scaled(&image.jpeg, 100_000).unwrap();
    let orientation = media::read_info_from(
        &mut std::io::Cursor::new(&image.jpeg),
        image.jpeg.len() as u64,
        "a.jpg",
    )
    .unwrap()
    .orientation
    .unwrap_or(1);
    let shown = if orientation >= 5 {
        (decoded.height, decoded.width)
    } else {
        (decoded.width, decoded.height)
    };
    assert_eq!(shown, size, "浏览器按 EXIF 方向显示出来的尺寸");
}

#[test]
fn sensor_size_comes_from_the_largest_image_directory() {
    let case = Case::new(Some((1000, 667)), 1);
    assert_eq!(preview::sensor_size(&case.raw()).unwrap(), Some(SENSOR));
}

#[test]
fn a_large_enough_embedded_preview_is_used_first() {
    // 1800 是 3000 的 60%，正好够。
    let case = Case::new(Some((1800, 1200)), 1);
    let pair = case.pair(3000, 2000, SHOT);
    case.system_decoder(3000, 2000);
    checked(&case.full(Some(&pair)), FullKind::Embedded, (1800, 1200));
    assert_eq!(case.decoder_calls(), 0);
    assert_eq!(FullKind::Embedded.note_code(), None);
}

#[test]
fn a_small_preview_falls_back_to_the_paired_jpeg() {
    let case = Case::new(Some((1799, 1199)), 1);
    let pair = case.pair(3000, 2000, SHOT);
    case.system_decoder(3000, 2000);
    let image = case.full(Some(&pair));
    checked(&image, FullKind::PairedJpeg, (3000, 2000));
    assert_eq!(image.paired.as_deref(), Some("A.JPG"));
    assert_eq!(image.jpeg, fs::read(&pair).unwrap(), "直接给原文件字节");
    assert_eq!(
        FullKind::PairedJpeg.note_code(),
        Some("viewer.note.paired_jpeg")
    );
    assert_eq!(case.decoder_calls(), 0);
}

#[test]
fn a_jpeg_from_another_shot_is_not_a_pair() {
    let case = Case::new(Some((1000, 667)), 1);
    // 相机编号撞车：同名但拍摄时间不同。
    let pair = case.pair(3000, 2000, "2026:11:28 09:00:00");
    case.system_decoder(3000, 2000);
    checked(&case.full(Some(&pair)), FullKind::Wic, (3000, 2000));
    assert_eq!(case.decoder_calls(), 1);
}

#[test]
fn without_a_pair_the_system_decoder_is_used() {
    let case = Case::new(Some((1000, 667)), 1);
    case.system_decoder(3000, 2000);
    checked(&case.full(None), FullKind::Wic, (3000, 2000));
}

#[test]
fn when_nothing_is_sharp_enough_the_result_says_so() {
    // 没有同名 JPEG，也没有解码器。
    let case = Case::new(Some((1000, 667)), 1);
    let image = case.full(None);
    checked(&image, FullKind::Limited, (1000, 667));
    assert_eq!(image.kind.note_code(), Some("viewer.note.limited"));
    assert_eq!(case.decoder_calls(), 1);

    // 同名 JPEG 比内嵌预览大、但仍不到 60%：用它，仍然标注。
    let case = Case::new(Some((1000, 667)), 1);
    let pair = case.pair(1500, 1000, SHOT);
    checked(&case.full(Some(&pair)), FullKind::Limited, (1500, 1000));

    // 解码器只给出小图：不算数。
    let case = Case::new(Some((1000, 667)), 1);
    case.system_decoder(160, 120);
    checked(&case.full(None), FullKind::Limited, (1000, 667));

    // 什么都没有。
    let case = Case::new(None, 1);
    let error = viewer::full_image(&case.raw(), MediaKind::Raw, None, &case.platform).unwrap_err();
    assert_eq!(error.code, code::NO_PREVIEW);
}

#[test]
fn portrait_shots_are_upright_from_every_source() {
    // 内嵌预览的像素没转过：按 RAW 记的方向显示。
    let case = Case::new(Some((1800, 1200)), 6);
    checked(&case.full(None), FullKind::Embedded, (1200, 1800));
    // 系统解码器给出没转过的横图：转正。
    let case = Case::new(Some((900, 600)), 6);
    case.system_decoder(3000, 2000);
    checked(&case.full(None), FullKind::Wic, (2000, 3000));
    // 系统解码器已经转过：不再转。
    let case = Case::new(Some((900, 600)), 6);
    case.system_decoder(2000, 3000);
    checked(&case.full(None), FullKind::Wic, (2000, 3000));
}

#[test]
fn screen_previews_follow_the_same_sources() {
    let size = |data: &[u8]| {
        let image = raster::decode_scaled(data, 100_000).unwrap();
        (image.width, image.height)
    };
    let platform_free = MockPlatform::new();
    // 内嵌预览够铺满屏幕。
    let case = Case::new(Some((1800, 1200)), 1);
    let data =
        viewer::screen_image(&case.raw(), MediaKind::Raw, None, &platform_free, 900).unwrap();
    assert_eq!(size(&data), (900, 600));
    // 内嵌预览很小：屏幕档也走同名 JPEG。
    let case = Case::new(Some((320, 213)), 1);
    let pair = case.pair(3000, 2000, SHOT);
    let data = viewer::screen_image(
        &case.raw(),
        MediaKind::Raw,
        Some(&pair),
        &case.platform,
        900,
    )
    .unwrap();
    assert_eq!(size(&data), (900, 600));
    // 竖拍转正后长边仍是屏幕长边。
    let case = Case::new(Some((1800, 1200)), 8);
    let data =
        viewer::screen_image(&case.raw(), MediaKind::Raw, None, &platform_free, 900).unwrap();
    assert_eq!(size(&data), (600, 900));
    // 损坏的输入只是失败。
    let bad = case.dir.path().join("bad.JPG");
    fs::write(&bad, b"\xFF\xD8 broken").unwrap();
    assert!(viewer::screen_image(&bad, MediaKind::Jpeg, None, &platform_free, 900).is_err());
    assert!(viewer::full_image(&bad, MediaKind::Jpeg, None, &platform_free).is_err());
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_raf_uses_its_large_embedded_preview() {
    let dir = fixtures_dir()
        .join("realcard-small")
        .join("DCIM")
        .join("104_FUJI");
    let platform = MockPlatform::new();
    let mut checked_files = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("RAF") {
            continue;
        }
        assert_eq!(preview::sensor_size(&path).unwrap(), Some((6240, 4160)));
        let pair = viewer::sibling_jpeg(&path).unwrap();
        let image = viewer::full_image(&path, MediaKind::Raw, pair.as_deref(), &platform).unwrap();
        checked(&image, FullKind::Embedded, (4416, 2944));
        assert_eq!(image.kind.note_code(), None);
        checked_files += 1;
    }
    assert_eq!(checked_files, 20);
    assert!(platform.decode_calls.lock().unwrap().is_empty());
}

/// 记录这台电脑的系统解码器能不能解真实 RAF（装没装 RAW 图像扩展因电脑而异，所以解不了
/// 不算失败）。能解时核对尺寸，并看它自己按不按方向标记转正。
#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_system_decoder_probe() {
    let source = fixtures_dir()
        .join("realcard-small")
        .join("DCIM")
        .join("104_FUJI")
        .join("DSCF4307.RAF");
    let platform = cardcopy_platform::system();
    let image = match platform.decode_image(&source) {
        Ok(image) => image,
        Err(e) => {
            println!("本机系统解码器解不了 RAF：{e}");
            return;
        }
    };
    println!("本机系统解码器解 RAF：{}x{}", image.width, image.height);
    assert!(image.width.max(image.height) * 100 >= 6240 * 60);
    assert_eq!(
        image.rgb.len(),
        image.width as usize * image.height as usize * 3
    );

    // 把临时副本里内嵌 JPEG 的方向标记改成 6，看系统解码器转不转。
    let tmp = tempfile::tempdir().unwrap();
    let copy = tmp.path().join("turned.RAF");
    let mut data = fs::read(&source).unwrap();
    let jpeg_at = u32::from_be_bytes(data[0x54..0x58].try_into().unwrap()) as usize;
    let head = &data[jpeg_at..jpeg_at + 4096];
    let tiff = jpeg_at + head.windows(6).position(|w| w == b"Exif\0\0").unwrap() + 6;
    let little = &data[tiff..tiff + 2] == b"II";
    let pattern: [u8; 4] = if little {
        [0x12, 0x01, 3, 0]
    } else {
        [0x01, 0x12, 0, 3]
    };
    let entry = tiff
        + data[tiff..tiff + 4096]
            .windows(4)
            .position(|w| w == pattern)
            .unwrap();
    data[entry + 8..entry + 10].copy_from_slice(&if little { [6, 0] } else { [0, 6] });
    fs::write(&copy, &data).unwrap();
    assert_eq!(media::read_info(&copy).unwrap().orientation, Some(6));
    match platform.decode_image(&copy) {
        Ok(turned) => println!("方向标记改成 6 后：{}x{}", turned.width, turned.height),
        Err(e) => println!("方向标记改成 6 后解不了：{e}"),
    }
}
