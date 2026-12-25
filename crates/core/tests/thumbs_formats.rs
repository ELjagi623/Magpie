//! 缩略图的格式覆盖（第二轮 P7）。
//!
//! - 合成样本（NEF / ARW / DNG / CR2 / CR3）：结构按各格式放内嵌预览的方式拼出来，
//!   **没有用这些品牌的真实相机文件验证过**。
//! - 真实素材（富士 JPG / RAF / MOV、尼康 JPG）：读 `CARDCOPY_FIXTURES\realcard-small`，
//!   慢测，`cargo test -p cardcopy-core --release --test thumbs_formats -- --ignored`。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use cardcopy_core::media::{self, MediaKind, preview};
use cardcopy_core::thumbs::raster::{self, Rgb};
use cardcopy_core::thumbs::{self, Options, Origin, ThumbSet, code};

/// 600×400 起的测试图：左上四分之一红色，其余灰色。
fn marked(width: u32, height: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let red = x < width / 2 && y < height / 2;
            data.extend(if red { [220, 20, 20] } else { [128, 128, 128] });
        }
    }
    raster::encode(
        &Rgb {
            width,
            height,
            data,
        },
        90,
    )
    .unwrap()
}

/// 开头是「无损 JPEG」帧标记的假传感器数据，尺寸写得很大：被当成预览的话会最先选中。
fn lossless_sensor_data() -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xC3, 0x00, 0x0B, 14];
    out.extend(4000u16.to_be_bytes());
    out.extend(6000u16.to_be_bytes());
    out.extend([1, 1, 0x11, 0]);
    out.resize(5000, 0x5A);
    out
}

// ---------- 极简 TIFF 拼装：先放数据块，再从里到外放 IFD ----------

struct Tiff {
    big: bool,
    out: Vec<u8>,
}

impl Tiff {
    fn new(big: bool, extra_header: &[u8]) -> Tiff {
        let mut out = if big {
            b"MM\0\x2a".to_vec()
        } else {
            b"II\x2a\0".to_vec()
        };
        out.extend([0; 4]); // IFD0 偏移，最后回填
        out.extend(extra_header);
        Tiff { big, out }
    }

    fn u16(&self, v: u16) -> [u8; 2] {
        if self.big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    }

    fn u32(&self, v: u32) -> [u8; 4] {
        if self.big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    }

    fn blob(&mut self, data: &[u8]) -> (u32, u32) {
        let at = self.out.len() as u32;
        self.out.extend_from_slice(data);
        (at, data.len() as u32)
    }

    /// 条目：(标签, 类型 3=SHORT 4=LONG, 值)。返回 IFD 的偏移。
    fn ifd(&mut self, mut entries: Vec<(u16, u16, Vec<u32>)>, next: u32) -> u32 {
        entries.sort_by_key(|e| e.0);
        let mut external = Vec::new();
        for (_, kind, values) in &entries {
            if values.len() * if *kind == 3 { 2 } else { 4 } > 4 {
                let mut bytes = Vec::new();
                for &v in values {
                    if *kind == 3 {
                        bytes.extend(self.u16(v as u16));
                    } else {
                        bytes.extend(self.u32(v));
                    }
                }
                external.push(Some(self.blob(&bytes).0));
            } else {
                external.push(None);
            }
        }
        let at = self.out.len() as u32;
        let count = self.u16(entries.len() as u16);
        self.out.extend(count);
        for ((tag, kind, values), outside) in entries.into_iter().zip(external) {
            let (t, k, c) = (self.u16(tag), self.u16(kind), self.u32(values.len() as u32));
            self.out.extend(t);
            self.out.extend(k);
            self.out.extend(c);
            let mut inline = Vec::new();
            match outside {
                Some(offset) => inline.extend(self.u32(offset)),
                None => {
                    for v in values {
                        if kind == 3 {
                            inline.extend(self.u16(v as u16));
                        } else {
                            inline.extend(self.u32(v));
                        }
                    }
                }
            }
            inline.resize(4, 0);
            self.out.extend(inline);
        }
        let next = self.u32(next);
        self.out.extend(next);
        at
    }

    fn finish(mut self, first: u32) -> Vec<u8> {
        let bytes = self.u32(first);
        self.out[4..8].copy_from_slice(&bytes);
        self.out
    }
}

fn long(tag: u16, v: u32) -> (u16, u16, Vec<u32>) {
    (tag, 4, vec![v])
}

fn short(tag: u16, v: u32) -> (u16, u16, Vec<u32>) {
    (tag, 3, vec![v])
}

const COMPRESSION: u16 = 0x0103;
const PHOTOMETRIC: u16 = 0x0106;
const STRIP_OFFSETS: u16 = 0x0111;
const ORIENTATION: u16 = 0x0112;
const STRIP_BYTES: u16 = 0x0117;
const SUB_IFDS: u16 = 0x014A;
const JPEG_OFFSET: u16 = 0x0201;
const JPEG_LENGTH: u16 = 0x0202;

fn strip(compression: u32, (offset, len): (u32, u32)) -> Vec<(u16, u16, Vec<u32>)> {
    vec![
        short(COMPRESSION, compression),
        long(STRIP_OFFSETS, offset),
        long(STRIP_BYTES, len),
    ]
}

fn jif((offset, len): (u32, u32)) -> Vec<(u16, u16, Vec<u32>)> {
    vec![long(JPEG_OFFSET, offset), long(JPEG_LENGTH, len)]
}

/// NEF 的排法：预览在 SubIFD 里（JPEGInterchangeFormat），另一个 SubIFD 是传感器数据。
fn nef(preview: &[u8], small: &[u8]) -> Vec<u8> {
    let mut t = Tiff::new(true, &[]);
    let big = t.blob(preview);
    let tiny = t.blob(small);
    let sensor = t.blob(&lossless_sensor_data());
    let raw = t.ifd(strip(34713, sensor), 0);
    let jpg = t.ifd(jif(big), 0);
    let mut first = jif(tiny);
    first.push((SUB_IFDS, 4, vec![raw, jpg]));
    first.push(short(ORIENTATION, 6));
    let at = t.ifd(first, 0);
    t.finish(at)
}

/// ARW 的排法：IFD0 里是较大的预览，IFD1 里是小缩略图。
fn arw(preview: &[u8], small: &[u8]) -> Vec<u8> {
    let mut t = Tiff::new(false, &[]);
    let big = t.blob(preview);
    let tiny = t.blob(small);
    let ifd1 = t.ifd(jif(tiny), 0);
    let mut first = jif(big);
    first.push(short(ORIENTATION, 6));
    let at = t.ifd(first, ifd1);
    t.finish(at)
}

/// DNG 的排法：传感器数据（无损 JPEG，CFA）和预览（基线 JPEG）都在 SubIFD 里，按条带存。
fn dng(preview: &[u8], small: &[u8]) -> Vec<u8> {
    let mut t = Tiff::new(false, &[]);
    let big = t.blob(preview);
    let sensor = t.blob(&lossless_sensor_data());
    let tiny = t.blob(small);
    let mut raw = strip(7, sensor);
    raw.push(short(PHOTOMETRIC, 32803));
    let raw = t.ifd(raw, 0);
    let jpg = t.ifd(strip(7, big), 0);
    let mut first = jif(tiny);
    first.push((SUB_IFDS, 4, vec![raw, jpg]));
    first.push(short(ORIENTATION, 6));
    let at = t.ifd(first, 0);
    t.finish(at)
}

/// CR2 的排法：IFD0 是条带存的大预览，IFD3 是无损 JPEG 的传感器数据。
fn cr2(preview: &[u8], small: &[u8]) -> Vec<u8> {
    let mut t = Tiff::new(false, b"CR\x02\0\0\0\0\0");
    let big = t.blob(preview);
    let tiny = t.blob(small);
    let sensor = t.blob(&lossless_sensor_data());
    let ifd3 = t.ifd(strip(6, sensor), 0);
    let ifd1 = t.ifd(jif(tiny), ifd3);
    let mut first = strip(6, big);
    first.push(short(ORIENTATION, 6));
    let at = t.ifd(first, ifd1);
    t.finish(at)
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend(kind);
    out.extend(body);
    out
}

const CANON_UUID: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];
const PREVIEW_UUID: [u8; 16] = [
    0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16,
];

/// CR3 的排法：全尺寸 JPEG 是第一个轨道的样本（在 `mdat` 里），`PRVW` 是中等预览，
/// `THMB` 是小缩略图；方向写在 `CMT1`。
fn cr3(full: &[u8], medium: Option<&[u8]>, small: &[u8]) -> Vec<u8> {
    let mut cmt1 = Tiff::new(false, &[]);
    let at = cmt1.ifd(vec![short(ORIENTATION, 6)], 0);
    let cmt1 = cmt1.finish(at);
    let image_box = |kind: &[u8; 4], jpeg: &[u8]| {
        let mut body = vec![0u8; 8];
        body.extend((jpeg.len() as u32).to_be_bytes());
        body.extend([0, 1, 0, 0]);
        body.extend_from_slice(jpeg);
        bx(kind, &body)
    };
    let build = |sample_at: u64| {
        let mut uuid = CANON_UUID.to_vec();
        uuid.extend(bx(b"CMT1", &cmt1));
        uuid.extend(image_box(b"THMB", small));
        let mut stsz = vec![0u8; 4];
        stsz.extend((full.len() as u32).to_be_bytes());
        stsz.extend(1u32.to_be_bytes());
        stsz.extend([0; 4]);
        let mut co64 = vec![0u8; 4];
        co64.extend(1u32.to_be_bytes());
        co64.extend(sample_at.to_be_bytes());
        let stbl = [bx(b"stsz", &stsz), bx(b"co64", &co64)].concat();
        let trak = bx(b"mdia", &bx(b"minf", &bx(b"stbl", &stbl)));
        let moov = [bx(b"uuid", &uuid), bx(b"trak", &trak)].concat();
        let mut out = bx(b"ftyp", b"crx \0\0\0\x01crx ");
        out.extend(bx(b"moov", &moov));
        if let Some(medium) = medium {
            let mut body = PREVIEW_UUID.to_vec();
            body.extend([0; 8]);
            body.extend(image_box(b"PRVW", medium));
            out.extend(bx(b"uuid", &body));
        }
        out
    };
    // 样本偏移要等前面的长度定了才知道（长度和偏移的值无关）。
    let sample_at = build(0).len() as u64 + 8;
    let mut out = build(sample_at);
    out.extend(bx(b"mdat", full));
    out
}

fn mean_rgb(jpeg: &[u8], x: f32, y: f32) -> [u8; 3] {
    let image = raster::decode_scaled(jpeg, 4000).unwrap();
    let (px, py) = (
        (image.width as f32 * x) as usize,
        (image.height as f32 * y) as usize,
    );
    let i = (py * image.width as usize + px) * 3;
    [image.data[i], image.data[i + 1], image.data[i + 2]]
}

fn is_red(p: [u8; 3]) -> bool {
    p[0] > 150 && p[1] < 90 && p[2] < 90
}

fn dimensions(jpeg: &[u8]) -> (u32, u32) {
    let image = raster::decode_scaled(jpeg, 100_000).unwrap();
    (image.width, image.height)
}

fn make(path: &Path) -> Result<ThumbSet, thumbs::ThumbError> {
    let platform = cardcopy_platform::system();
    thumbs::generate(
        path,
        MediaKind::of_name(&path.to_string_lossy()),
        platform.as_ref(),
        Options::default(),
    )
}

fn check_synthetic_raws() {
    let tmp = tempfile::tempdir().unwrap();
    let (large, small) = (marked(1620, 1080), marked(160, 120));
    let full = marked(3000, 2000);
    let cases: [(&str, Vec<u8>, usize); 6] = [
        // （文件名, 内容, 应找到的可显示预览数）
        ("a.nef", nef(&large, &small), 2),
        ("a.arw", arw(&large, &small), 2),
        ("a.dng", dng(&large, &small), 2),
        ("a.cr2", cr2(&large, &small), 2),
        ("a.cr3", cr3(&full, Some(&large), &small), 3),
        ("only-full.cr3", cr3(&full, None, &small), 2),
    ];
    for (name, data, expected) in cases {
        let path = tmp.path().join(name);
        fs::write(&path, &data).unwrap();
        let previews = preview::read_previews(&path).unwrap();
        assert_eq!(previews.len(), expected, "{name}: {previews:?}");
        assert!(
            previews.iter().all(|p| p.width <= 3000),
            "{name}: 无损传感器数据不能算预览"
        );
        let set = make(&path).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(set.origin, Origin::RawPreview, "{name}");
        // 方向 6：顺时针转 90 度后变成竖的，原来左上的红块到了右上。
        assert_eq!((set.width, set.height), (341, 512), "{name}");
        assert_eq!(dimensions(&set.large), (341, 512), "{name}");
        assert_eq!(dimensions(&set.small).1, 256, "{name}");
        assert!(is_red(mean_rgb(&set.large, 0.75, 0.25)), "{name}");
        assert!(!is_red(mean_rgb(&set.large, 0.25, 0.25)), "{name}");
        println!("synthetic {name}: OK ({} previews)", previews.len());
    }

    // 没有预览、坏数据、空文件：给原因，不崩溃。
    let mut no_preview = Tiff::new(false, &[]);
    let at = no_preview.ifd(vec![short(ORIENTATION, 1)], 0);
    let mut truncated = nef(&large, &small);
    truncated.truncate(large.len() / 2);
    for (name, data, expected) in [
        ("none.nef", no_preview.finish(at), vec![code::NO_PREVIEW]),
        (
            "cut.nef",
            truncated,
            vec![code::NO_PREVIEW, code::DECODE_FAILED],
        ),
        (
            "junk.cr3",
            b"\0\0\0\x18ftypcrx junk".to_vec(),
            vec![code::NO_PREVIEW],
        ),
        (
            "junk.raf",
            b"FUJIFILMCCD-RAW ".to_vec(),
            vec![code::NO_PREVIEW],
        ),
        (
            "junk.jpg",
            b"\xFF\xD8garbage".to_vec(),
            vec![code::DECODE_FAILED],
        ),
        ("empty.arw", Vec::new(), vec![code::EMPTY]),
        ("empty.mov", Vec::new(), vec![code::EMPTY]),
        (
            "junk.mp4",
            b"not a video at all".to_vec(),
            vec![code::VIDEO_FAILED],
        ),
        ("a.xyz", b"x".to_vec(), vec![code::UNSUPPORTED]),
    ] {
        let path = tmp.path().join(name);
        fs::write(&path, data).unwrap();
        let err = make(&path).expect_err(name);
        assert!(expected.contains(&err.code), "{name}: {err:?}");
    }
    assert_eq!(
        make(&tmp.path().join("missing.jpg")).unwrap_err().code,
        code::READ_FAILED
    );
}

#[test]
fn synthetic_raw_formats() {
    check_synthetic_raws();
}

fn fixtures() -> PathBuf {
    let dir = std::env::var_os("CARDCOPY_FIXTURES").map(PathBuf::from);
    match dir {
        Some(d) if d.join("realcard-small").is_dir() => d,
        other => {
            println!(
                "SKIP: 需要环境变量 CARDCOPY_FIXTURES 指向含 realcard-small 的目录（现在是 {other:?}）"
            );
            panic!("fixtures missing");
        }
    }
}

fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
        .collect();
    out.sort();
    out
}

/// 两张同样大小缩略图的平均每分量差。
fn difference(a: &[u8], b: &[u8]) -> f64 {
    let a = raster::decode_scaled(a, 10_000).unwrap();
    let b = raster::decode_scaled(b, 10_000).unwrap();
    assert_eq!((a.width, a.height), (b.width, b.height));
    let sum: u64 = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    sum as f64 / a.data.len() as f64
}

#[test]
#[ignore = "needs CARDCOPY_FIXTURES"]
fn real_camera_files_and_synthetic_raws() {
    check_synthetic_raws();
    let small = fixtures().join("realcard-small").join("DCIM");
    let fuji = small.join("104_FUJI");
    let nikon = small.join("111D7200");

    let report = |label: &str, files: &[PathBuf], origin: Option<Origin>| -> Vec<ThumbSet> {
        assert!(!files.is_empty(), "{label}: 没有素材");
        let started = Instant::now();
        let sets: Vec<ThumbSet> = files
            .iter()
            .map(|f| {
                let set = make(f).unwrap_or_else(|e| panic!("{}: {e:?}", f.display()));
                if let Some(origin) = origin {
                    assert_eq!(set.origin, origin, "{}", f.display());
                }
                assert_eq!(set.width.max(set.height), 512, "{}", f.display());
                set
            })
            .collect();
        println!(
            "{label}: {} 个全部生成，平均每个 {:.0} ms",
            files.len(),
            started.elapsed().as_secs_f64() * 1000.0 / files.len() as f64
        );
        sets
    };

    let jpgs = files_with(&fuji, "jpg");
    let rafs = files_with(&fuji, "raf");
    let fuji_jpg = report("富士 JPG", &jpgs, Some(Origin::Jpeg));
    let fuji_raf = report("富士 RAF（内嵌预览）", &rafs, Some(Origin::RawPreview));
    report("尼康 JPG", &files_with(&nikon, "jpg"), Some(Origin::Jpeg));

    // RAF 的方向：和相机同时拍的 JPG 缩略图应当几乎一样。
    for (raf, set) in rafs.iter().zip(&fuji_raf) {
        let pair = jpgs
            .iter()
            .position(|j| j.file_stem() == raf.file_stem())
            .expect("RAF 有同名 JPG");
        assert_eq!(
            (set.width, set.height),
            (fuji_jpg[pair].width, fuji_jpg[pair].height),
            "{}",
            raf.display()
        );
        let diff = difference(&set.large, &fuji_jpg[pair].large);
        assert!(diff < 25.0, "{}: 和同名 JPG 差异 {diff:.1}", raf.display());
    }

    // 竖拍的方向（small 里可能没有，到 realcard-full 里找几张）。
    let full = fixtures()
        .join("realcard-full")
        .join("DCIM")
        .join("104_FUJI");
    let mut turned = 0;
    if full.is_dir() {
        for raf in files_with(&full, "raf") {
            let orientation = media::read_info(&raf).unwrap().orientation.unwrap_or(1);
            if orientation == 1 {
                continue;
            }
            let jpg = raf.with_extension("JPG");
            let (a, b) = (make(&raf).unwrap(), make(&jpg).unwrap());
            assert_eq!(
                (a.width, a.height),
                (b.width, b.height),
                "{}",
                raf.display()
            );
            if orientation >= 5 {
                assert!(a.height > a.width, "{}: 竖拍应当是竖的", raf.display());
            }
            // 占位小图也转正了。
            let placeholder = thumbs::placeholder(&raf, MediaKind::Raw).expect("RAF 有内嵌小图");
            let (w, h) = dimensions(&placeholder);
            assert_eq!(orientation >= 5, h > w, "{}", raf.display());
            let diff = difference(&a.large, &b.large);
            assert!(diff < 25.0, "{}: {diff:.1}", raf.display());
            println!(
                "竖拍 / 旋转样本 {} 方向 {orientation}：和同名 JPG 一致（差 {diff:.1}）",
                raf.display()
            );
            turned += 1;
            if turned == 3 {
                break;
            }
        }
    }
    println!("检查了 {turned} 张带旋转标记的真实 RAF");
    check_turned_copy_of_a_real_raf(&rafs[0]);

    // 占位小图：JPG 和 RAF 都能从文件头取到。
    for f in [&jpgs[0], &rafs[0], &files_with(&nikon, "jpg")[0]] {
        assert!(
            thumbs::placeholder(f, MediaKind::of_name(&f.to_string_lossy())).is_some(),
            "{}",
            f.display()
        );
    }

    // 视频：有缩略图，或者给出原因（界面显示视频占位图和视频标识）。
    for movie in files_with(&fuji, "mov") {
        assert_eq!(
            MediaKind::of_name(&movie.to_string_lossy()),
            MediaKind::Video
        );
        let info = media::read_info(&movie).unwrap();
        assert!(info.duration_ms.is_some_and(|d| d > 0), "读到时长");
        let started = Instant::now();
        match make(&movie) {
            Ok(set) => println!(
                "{}: 缩略图来自 {:?}，{}×{}，{:.0} ms",
                movie.display(),
                set.origin,
                set.width,
                set.height,
                started.elapsed().as_secs_f64() * 1000.0
            ),
            Err(e) => {
                assert_eq!(e.code, code::VIDEO_FAILED, "{e:?}");
                println!("{}: 用占位图（{}）", movie.display(), e.detail);
            }
        }
        // 只用系统接口（不靠 ffmpeg）能不能取到：只记录，不作要求。
        let platform = cardcopy_platform::system();
        let shell_only = thumbs::generate(
            &movie,
            MediaKind::Video,
            platform.as_ref(),
            Options {
                allow_ffmpeg: false,
            },
        );
        println!(
            "  仅系统缩略图接口：{}",
            shell_only.map_or_else(|e| e.detail, |s| format!("{:?}", s.origin))
        );
    }
}

/// 在一段 JPEG 的开头插入只带方向标记的 EXIF。
fn with_orientation(jpeg: &[u8], orientation: u32) -> Vec<u8> {
    let mut t = Tiff::new(false, &[]);
    let at = t.ifd(vec![short(ORIENTATION, orientation)], 0);
    let exif = t.finish(at);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend(((exif.len() + 8) as u16).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(exif);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// RAF 的方向记在内嵌 JPEG 的 EXIF 里。
#[test]
fn raf_orientation_comes_from_the_embedded_jpeg() {
    let tmp = tempfile::tempdir().unwrap();
    let preview = with_orientation(&marked(1620, 1080), 8);
    let mut data = b"FUJIFILMCCD-RAW 0201FF393103".to_vec();
    data.resize(148, 0);
    data[0x54..0x58].copy_from_slice(&148u32.to_be_bytes());
    data[0x58..0x5C].copy_from_slice(&(preview.len() as u32).to_be_bytes());
    data.extend(preview);
    let path = tmp.path().join("a.raf");
    fs::write(&path, data).unwrap();
    let set = make(&path).unwrap();
    assert_eq!((set.width, set.height), (341, 512));
    // 方向 8：逆时针转 90 度，左上的红块到了左下。
    assert!(is_red(mean_rgb(&set.large, 0.25, 0.75)));
    assert!(!is_red(mean_rgb(&set.large, 0.75, 0.25)));
}

/// 真实 RAF 的结构 + 改过方向标记的**副本**（现有真实素材的方向全是 1，没有竖拍样本）。
fn check_turned_copy_of_a_real_raf(raf: &Path) {
    let original = make(raf).unwrap();
    let mut data = fs::read(raf).unwrap();
    let start = u32::from_be_bytes(data[0x54..0x58].try_into().unwrap()) as usize;
    // 内嵌 JPEG 的 EXIF 里找 IFD0 的方向条目并改成 6。
    let exif = start
        + data[start..start + 65536]
            .windows(6)
            .position(|w| w == b"Exif\0\0")
            .unwrap()
        + 6;
    let little = data[exif] == b'I';
    let u16_at = |d: &[u8], o: usize| {
        let b = [d[o], d[o + 1]];
        if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |d: &[u8], o: usize| {
        let b: [u8; 4] = d[o..o + 4].try_into().unwrap();
        if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = exif + u32_at(&data, exif + 4) as usize;
    let entry = (0..usize::from(u16_at(&data, ifd)))
        .map(|i| ifd + 2 + i * 12)
        .find(|&e| u16_at(&data, e) == 0x0112)
        .expect("有方向条目");
    let six = if little {
        6u16.to_le_bytes()
    } else {
        6u16.to_be_bytes()
    };
    data[entry + 8..entry + 10].copy_from_slice(&six);
    let tmp = tempfile::tempdir().unwrap();
    let copy = tmp.path().join("turned.RAF");
    fs::write(&copy, data).unwrap();

    let turned = make(&copy).unwrap();
    assert_eq!(
        (turned.width, turned.height),
        (original.height, original.width)
    );
    // 和「把原缩略图顺时针转 90 度」几乎一样。
    let expected = raster::orient(raster::decode_scaled(&original.large, 10_000).unwrap(), 6);
    let expected = raster::encode(&expected, 95).unwrap();
    let diff = difference(&turned.large, &expected);
    assert!(diff < 8.0, "{diff:.1}");
    let placeholder = thumbs::placeholder(&copy, MediaKind::Raw).unwrap();
    let (w, h) = dimensions(&placeholder);
    assert!(h > w, "占位小图也要转正：{w}×{h}");
    println!("改方向标记的真实 RAF 副本：转正正确（差 {diff:.1}）");
}
