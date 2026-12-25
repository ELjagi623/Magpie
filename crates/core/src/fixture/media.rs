//! 合成带拍摄信息的照片和视频：自动化测试、界面走查和命令行开发工具共用。
//!
//! 生成的文件结构上和真实相机文件一致（够本软件解析），内容是填充字节，不是可编辑的
//! 照片；JPEG 的图像部分是一张 160×120 的纯色图，能在界面上显示。

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;

use crate::scan::join_rel;
use crate::{CoreError, Result};

/// 几张不同颜色的 160×120 JPEG。
pub const THUMBS: [&[u8]; 4] = [
    include_bytes!("thumbs/t0.jpg"),
    include_bytes!("thumbs/t1.jpg"),
    include_bytes!("thumbs/t2.jpg"),
    include_bytes!("thumbs/t3.jpg"),
];

/// 一张照片的拍摄信息。
#[derive(Debug, Clone, Default)]
pub struct ExifSpec {
    pub make: &'static str,
    pub model: &'static str,
    pub serial: Option<&'static str>,
    /// `2026:11:27 10:00:00`；`None` 表示不写拍摄时间。
    pub time: Option<String>,
    /// `+08:00`。
    pub offset: Option<&'static str>,
    pub subsec: Option<&'static str>,
    pub thumb: usize,
}

impl ExifSpec {
    /// 带时区的富士相机。
    pub fn fuji(time: &str) -> Self {
        ExifSpec {
            make: "FUJIFILM",
            model: "X-Pro3",
            serial: Some("9A000001"),
            time: Some(time.to_string()),
            offset: Some("+08:00"),
            ..Default::default()
        }
    }

    /// 不带时区、带亚秒的尼康相机。
    pub fn nikon(time: &str) -> Self {
        ExifSpec {
            make: "NIKON CORPORATION",
            model: "NIKON D7200",
            time: Some(time.to_string()),
            subsec: Some("40"),
            thumb: 1,
            ..Default::default()
        }
    }
}

/// TIFF 结构的排布方式。
#[derive(Debug, Clone, Copy, Default)]
pub struct TiffLayout {
    pub big_endian: bool,
    /// 佳能 CR2：头部多出 `CR` 标记，IFD0 在 16。
    pub cr2: bool,
    /// 拍摄时间直接放在 IFD0（一些 DNG 这样写）。
    pub time_in_ifd0: bool,
    /// 把 Exif IFD 放到离开头这么远的地方（要靠 seek 才读得到）。
    pub exif_at: Option<usize>,
}

struct Writer {
    big: bool,
    out: Vec<u8>,
}

enum Value {
    Ascii(String),
    Short(u16),
    Long(u32),
}

impl Writer {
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

    fn patch_u32(&mut self, at: usize, v: u32) {
        let b = self.u32(v);
        self.out[at..at + 4].copy_from_slice(&b);
    }

    /// 写一个 IFD（放在当前末尾），返回每个条目值字段的位置和「下一个 IFD」字段的位置。
    fn ifd(&mut self, mut entries: Vec<(u16, Value)>) -> (Vec<(u16, usize)>, usize) {
        entries.sort_by_key(|(tag, _)| *tag);
        let start = self.out.len();
        let table = 2 + entries.len() * 12 + 4;
        let mut data_at = start + table;
        let mut data = Vec::new();
        let mut slots = Vec::new();
        let count = self.u16(entries.len() as u16);
        self.out.extend(count);
        for (tag, value) in entries {
            let (kind, n, bytes): (u16, u32, Vec<u8>) = match value {
                Value::Ascii(s) => {
                    let mut b = s.into_bytes();
                    b.push(0);
                    (2, b.len() as u32, b)
                }
                Value::Short(v) => (3, 1, self.u16(v).to_vec()),
                Value::Long(v) => (4, 1, self.u32(v).to_vec()),
            };
            let (t, k, c) = (self.u16(tag), self.u16(kind), self.u32(n));
            self.out.extend(t);
            self.out.extend(k);
            self.out.extend(c);
            slots.push((tag, self.out.len()));
            if bytes.len() <= 4 {
                let mut inline = bytes;
                inline.resize(4, 0);
                self.out.extend(inline);
            } else {
                let at = self.u32(data_at as u32);
                self.out.extend(at);
                data_at += bytes.len();
                data.extend(bytes);
            }
        }
        let next = self.out.len();
        self.out.extend([0; 4]);
        self.out.extend(data);
        (slots, next)
    }
}

/// 一段 TIFF / EXIF 数据：IFD0、Exif IFD、IFD1（带一张缩略图）。
pub fn tiff(spec: &ExifSpec, layout: TiffLayout) -> Vec<u8> {
    let mut w = Writer {
        big: layout.big_endian,
        out: Vec::new(),
    };
    w.out.extend(if layout.big_endian { b"MM" } else { b"II" });
    let magic = w.u16(42);
    w.out.extend(magic);
    let first: u32 = if layout.cr2 { 16 } else { 8 };
    let f = w.u32(first);
    w.out.extend(f);
    if layout.cr2 {
        w.out.extend(b"CR\x02\x00\0\0\0\0");
    }

    let mut times = Vec::new();
    if let Some(time) = &spec.time {
        times.push((0x9003, Value::Ascii(time.clone())));
        if let Some(offset) = spec.offset {
            times.push((0x9011, Value::Ascii(offset.to_string())));
        }
        if let Some(subsec) = spec.subsec {
            times.push((0x9291, Value::Ascii(subsec.to_string())));
        }
    }
    let mut ifd0 = vec![
        (0x010F, Value::Ascii(spec.make.to_string())),
        (0x0110, Value::Ascii(spec.model.to_string())),
        (0x0112, Value::Short(1)),
        (0x8769, Value::Long(0)),
    ];
    let mut exif = vec![
        (0x8827, Value::Short(400)),
        (0xA002, Value::Long(6000)),
        (0xA003, Value::Long(4000)),
    ];
    if let Some(serial) = spec.serial {
        exif.push((0xA431, Value::Ascii(serial.to_string())));
    }
    if layout.time_in_ifd0 {
        ifd0.extend(times);
    } else {
        exif.extend(times);
    }
    let (slots, next0) = w.ifd(ifd0);
    let exif_slot = slots
        .iter()
        .find(|(tag, _)| *tag == 0x8769)
        .map_or(0, |(_, at)| *at);

    if let Some(at) = layout.exif_at
        && at > w.out.len()
    {
        w.out.resize(at, 0xAB);
    }
    let exif_pos = w.out.len() as u32;
    w.ifd(exif);
    w.patch_u32(exif_slot, exif_pos);

    let thumb = THUMBS[spec.thumb % THUMBS.len()];
    let ifd1_pos = w.out.len() as u32;
    let (slots, _) = w.ifd(vec![
        (0x0201, Value::Long(0)),
        (0x0202, Value::Long(thumb.len() as u32)),
    ]);
    w.patch_u32(next0, ifd1_pos);
    let thumb_pos = w.out.len() as u32;
    let slot = slots
        .iter()
        .find(|(tag, _)| *tag == 0x0201)
        .map_or(0, |(_, at)| *at);
    w.patch_u32(slot, thumb_pos);
    w.out.extend_from_slice(thumb);
    w.out
}

/// 带 EXIF 的 JPEG。
pub fn jpeg(spec: &ExifSpec) -> Vec<u8> {
    let tiff = tiff(spec, TiffLayout::default());
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend(((tiff.len() + 8) as u16).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(tiff);
    out.extend_from_slice(&THUMBS[spec.thumb % THUMBS.len()][2..]);
    out
}

/// 富士 RAF：固定头部 + 内嵌 JPEG。
pub fn raf(spec: &ExifSpec) -> Vec<u8> {
    let preview = jpeg(spec);
    let mut out = b"FUJIFILMCCD-RAW 0201FF393103".to_vec();
    out.resize(148, 0);
    out[0x54..0x58].copy_from_slice(&148u32.to_be_bytes());
    out[0x58..0x5C].copy_from_slice(&(preview.len() as u32).to_be_bytes());
    out.extend(preview);
    out
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend(kind);
    out.extend(body);
    out
}

fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
    let mut body = brand.to_vec();
    body.extend([0, 0, 0, 1]);
    body.extend(brand);
    bx(b"ftyp", &body)
}

/// 佳能 CR3 的盒结构：`moov/uuid/{CMT1, CMT2, THMB}`。
pub fn cr3(spec: &ExifSpec) -> Vec<u8> {
    // CMT1 = 只有 IFD0 的 TIFF；CMT2 = 以 Exif IFD 开头的 TIFF。
    let cmt = |entries: Vec<(u16, Value)>| {
        let mut w = Writer {
            big: false,
            out: b"II\x2a\x00\x08\x00\x00\x00".to_vec(),
        };
        w.ifd(entries);
        w.out
    };
    let cmt1 = cmt(vec![
        (0x010F, Value::Ascii(spec.make.to_string())),
        (0x0110, Value::Ascii(spec.model.to_string())),
    ]);
    let mut exif = Vec::new();
    if let Some(time) = &spec.time {
        exif.push((0x9003, Value::Ascii(time.clone())));
    }
    if let Some(offset) = spec.offset {
        exif.push((0x9011, Value::Ascii(offset.to_string())));
    }
    let cmt2 = cmt(exif);
    let thumb = THUMBS[spec.thumb % THUMBS.len()];
    let mut thmb = vec![0, 0, 0, 0, 0, 160, 0, 120];
    thmb.extend((thumb.len() as u32).to_be_bytes());
    thmb.extend([0, 1, 0, 0]);
    thmb.extend_from_slice(thumb);
    let mut uuid = crate::media::CANON_UUID.to_vec();
    uuid.extend(bx(b"CMT1", &cmt1));
    uuid.extend(bx(b"CMT2", &cmt2));
    uuid.extend(bx(b"THMB", &thmb));
    let mut out = ftyp(b"crx ");
    out.extend(bx(b"moov", &bx(b"uuid", &uuid)));
    out.extend(bx(b"mdat", &[0x5A; 2048]));
    out
}

/// 一段 MOV / MP4。
#[derive(Debug, Clone)]
pub struct VideoSpec {
    /// `mvhd` 的创建时间（Unix 秒，UTC）。
    pub created_unix: i64,
    pub make: Option<&'static str>,
    pub model: Option<&'static str>,
    pub moov_at_end: bool,
    pub data_bytes: usize,
}

pub fn video(spec: &VideoSpec) -> Vec<u8> {
    let mut mvhd = vec![0u8; 100];
    let created = (spec.created_unix + 2_082_844_800).clamp(0, i64::from(u32::MAX)) as u32;
    mvhd[4..8].copy_from_slice(&created.to_be_bytes());
    mvhd[8..12].copy_from_slice(&created.to_be_bytes());
    mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd[16..20].copy_from_slice(&24_000u32.to_be_bytes());
    let mut moov = bx(b"mvhd", &mvhd);
    let text = |kind: &[u8; 4], s: &str| {
        let mut body = (s.len() as u16).to_be_bytes().to_vec();
        body.extend([0, 0]);
        body.extend(s.as_bytes());
        bx(kind, &body)
    };
    let mut udta = Vec::new();
    if let Some(make) = spec.make {
        udta.extend(text(b"\xA9mak", make));
    }
    if let Some(model) = spec.model {
        udta.extend(text(b"\xA9mod", model));
    }
    moov.extend(bx(b"udta", &udta));
    let moov = bx(b"moov", &moov);
    let mdat = bx(b"mdat", &vec![0x11; spec.data_bytes]);
    let mut out = ftyp(b"qt  ");
    if spec.moov_at_end {
        out.extend(mdat);
        out.extend(moov);
    } else {
        out.extend(moov);
        out.extend(mdat);
    }
    out
}

/// 把内容写到卡上的 `rel`，追加 `padding` 字节让每个文件内容不同、大小可调。
pub fn put(card: &Path, rel: &str, content: &[u8], padding: usize) -> Result<()> {
    let path = join_rel(card, rel);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
    }
    let mut file = File::create(&path).map_err(|e| CoreError::io(&path, e))?;
    // 用路径算一个种子：同样的场景每次生成同样的内容。
    let seed = blake3::hash(rel.as_bytes());
    let tail: Vec<u8> = seed
        .as_bytes()
        .iter()
        .copied()
        .cycle()
        .take(padding)
        .collect();
    file.write_all(content)
        .and_then(|_| file.write_all(&tail))
        .and_then(|_| file.set_modified(SystemTime::now()))
        .map_err(|e| CoreError::io(&path, e))
}

/// 写一对富士 `JPG` + `RAF`。
pub fn put_fuji_pair(card: &Path, number: u32, spec: &ExifSpec, padding: usize) -> Result<()> {
    let stem = format!("DCIM/104_FUJI/DSCF{number:04}");
    put(card, &format!("{stem}.JPG"), &jpeg(spec), padding)?;
    put(card, &format!("{stem}.RAF"), &raf(spec), padding * 2)
}

/// 场景名称（命令行和走查用）。
pub const SCENARIO_TWO_PROJECTS: &str = "two-projects";

/// 生成一张「两天、其中一天两场活动」的虚拟卡，返回素材文件数。
///
/// 按显示时区 +08:00 看：
/// - 11/27 上午（婚礼）：富士 4 组 JPG+RAF（10:00–10:30）、尼康 2 张 JPG；
/// - 11/27 下午（球赛，间隔 4 小时）：富士 3 组（14:30–14:50）、尼康 1 张、1 段视频；
/// - 11/28：富士 1 组；
/// - 时间未知：1 个没有 EXIF 的 JPG。
///
/// 另有一个相机管理文件。尼康没有时区信息，任何显示时区下都按钟面时间算。
pub fn make_two_projects_card(dir: &Path, padding: usize) -> Result<usize> {
    if dir.exists()
        && fs::read_dir(dir)
            .map_err(|e| CoreError::io(dir, e))?
            .next()
            .is_some()
    {
        return Err(CoreError::InvalidCard(crate::t!(
            "fixture.not_empty",
            path = dir.display(),
        )));
    }
    let morning = ["10:00:00", "10:10:00", "10:20:00", "10:30:00"];
    let afternoon = ["14:30:00", "14:40:00", "14:50:00"];
    for (i, t) in morning.iter().chain(&afternoon).enumerate() {
        let mut spec = ExifSpec::fuji(&format!("2026:11:27 {t}"));
        spec.thumb = if i < morning.len() { 0 } else { 2 };
        put_fuji_pair(dir, i as u32 + 1, &spec, padding)?;
    }
    put_fuji_pair(
        dir,
        9,
        &ExifSpec {
            thumb: 3,
            ..ExifSpec::fuji("2026:11:28 09:00:00")
        },
        padding,
    )?;
    for (i, t) in ["10:05:00", "10:15:00", "14:35:00"].iter().enumerate() {
        put(
            dir,
            &format!("DCIM/111D7200/_DSC{:04}.JPG", i + 1),
            &jpeg(&ExifSpec::nikon(&format!("2026:11:27 {t}"))),
            padding,
        )?;
    }
    // 14:55 +08:00 = 06:55 UTC。
    let created = chrono::NaiveDate::from_ymd_opt(2026, 11, 27)
        .and_then(|d| d.and_hms_opt(6, 55, 0))
        .map_or(0, |t| t.and_utc().timestamp());
    put(
        dir,
        "DCIM/104_FUJI/DSCF0008.MOV",
        &video(&VideoSpec {
            created_unix: created,
            make: Some("FUJIFILM"),
            model: Some("X-Pro3"),
            moov_at_end: false,
            data_bytes: padding * 4,
        }),
        0,
    )?;
    put(
        dir,
        "DCIM/104_FUJI/DSCF0100.JPG",
        &[0xFF, 0xD8, 0xFF, 0xD9],
        padding,
    )?;
    put(dir, "FFDB/FFXFER.DAT", b"fuji camera database", 0)?;
    // 7 + 1 组富士、3 张尼康、1 段视频、1 个时间未知。
    Ok(8 * 2 + 3 + 1 + 1)
}
