//! 项目文件夹结构：每个文件放进项目文件夹里的哪个子文件夹。纯逻辑，不写任何文件。
//!
//! # 不变量
//!
//! - **一次拍摄用一台相机。** 相机按拍摄信息里的厂商、型号、机身序列号识别，不看文件夹名；
//!   同一次拍摄（[`Shot`]）里读不出相机的成员（XMP、录音……）跟着读得出的那个走。整套都
//!   读不出时归「未知相机」（[`UNKNOWN_CAMERA`]）。
//! - **附属文件跟着主文件。** `DSCF1.JPG.xmp` 跟着 `DSCF1.JPG`；其余附属文件（包括照片的录音
//!   备注）依次跟着这套里的 RAW、JPEG、HEIF、视频。单独的录音才算音频。
//! - **每个要拷的文件都必须有去处。** 对不上任何规则的，[`Placement::apply`] 拒绝整个计划
//!   （界面和卡上内容不一致），绝不悄悄放到别处。
//! - 放进子文件夹时只留文件名。同名由拷贝引擎加后缀，一套文件用同一个后缀（见
//!   [`crate::import`]），所以绝不会丢文件或互相覆盖。
//! - 子文件夹路径只由正常的文件夹名组成，跑不出项目文件夹。

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::config::Layout;
use crate::grouping::{Camera, Grouping, Shot, UNKNOWN_CAMERA};
use crate::naming::sanitize_project_name;
use crate::plan::CopyPlan;
use crate::scan::dest_rel;
use crate::{CoreError, Result};

/// 子文件夹最多几层、一次最多建多少个。
pub const MAX_DEPTH: usize = 4;
pub const MAX_FOLDERS: usize = 200;
const MAX_NAME_CHARS: usize = 100;

/// 归入文件夹时的素材类型。比 [`crate::media::MediaKind`] 宽：只决定放哪里，不要求能读出内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileType {
    Raw,
    Jpeg,
    Heif,
    Mov,
    /// MP4、M4V。
    Mp4,
    /// MOV、MP4 以外的视频格式。
    Video,
    Audio,
    Other,
}

impl FileType {
    pub const ALL: [FileType; 8] = [
        FileType::Raw,
        FileType::Jpeg,
        FileType::Heif,
        FileType::Mov,
        FileType::Mp4,
        FileType::Video,
        FileType::Audio,
        FileType::Other,
    ];

    /// 扩展名清单和界面上写的一致（`structure-rules.js` 的 `EXTENSIONS`，单元测试核对）。
    pub fn of_name(name: &str) -> FileType {
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        match ext.to_ascii_lowercase().as_str() {
            "raf" | "nef" | "nrw" | "arw" | "sr2" | "cr2" | "cr3" | "crw" | "dng" | "rw2"
            | "orf" | "pef" | "srw" | "rwl" | "3fr" | "fff" | "iiq" | "x3f" | "gpr" => {
                FileType::Raw
            }
            "jpg" | "jpeg" => FileType::Jpeg,
            "heic" | "heif" | "hif" => FileType::Heif,
            "mov" => FileType::Mov,
            "mp4" | "m4v" => FileType::Mp4,
            "avi" | "mts" | "m2ts" | "mxf" | "crm" | "mkv" | "insv" | "360" => FileType::Video,
            "wav" | "mp3" | "m4a" | "aac" | "aif" | "aiff" | "flac" => FileType::Audio,
            _ => FileType::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FileType::Raw => "raw",
            FileType::Jpeg => "jpeg",
            FileType::Heif => "heif",
            FileType::Mov => "mov",
            FileType::Mp4 => "mp4",
            FileType::Video => "video",
            FileType::Audio => "audio",
            FileType::Other => "other",
        }
    }

    /// [`Self::as_str`] 的反向。
    pub fn parse(value: &str) -> Option<FileType> {
        Self::ALL.into_iter().find(|t| t.as_str() == value)
    }

    /// 附属文件跟着走的主文件类型。
    fn is_main(self) -> bool {
        !matches!(self, FileType::Audio | FileType::Other)
    }
}

/// 有多台相机时，模板里的类型文件夹怎么按相机再分。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraSplit {
    #[default]
    None,
    /// `Fuji/RAW`。
    Outer,
    /// `RAW/Fuji`。
    Inner,
}

/// 用户在设置里定的一套固定结构。文件夹是相对项目文件夹的路径，空串是项目文件夹本身。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "StoredTemplate")]
pub struct FolderTemplate {
    pub id: String,
    pub name: String,
    /// 每次都建的子文件夹（没有文件的也建）。
    pub folders: Vec<String>,
    pub raw: String,
    pub jpeg: String,
    pub heif: String,
    pub mov: String,
    pub mp4: String,
    /// 其他视频格式。
    pub video: String,
    pub audio: String,
    pub other: String,
    pub by_camera: CameraSplit,
}

/// 配置文件里的模板。旧版只分四类（`jpeg` 含 HEIF，`video` 是全部视频，`other` 含音频）：
/// 没写的细分类型沿用原来那一类的文件夹，去处不变。
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredTemplate {
    id: String,
    name: String,
    folders: Vec<String>,
    raw: String,
    jpeg: String,
    heif: Option<String>,
    mov: Option<String>,
    mp4: Option<String>,
    video: String,
    audio: Option<String>,
    other: String,
    by_camera: CameraSplit,
}

impl From<StoredTemplate> for FolderTemplate {
    fn from(t: StoredTemplate) -> Self {
        FolderTemplate {
            id: t.id,
            name: t.name,
            folders: t.folders,
            raw: t.raw,
            heif: t.heif.unwrap_or_else(|| t.jpeg.clone()),
            jpeg: t.jpeg,
            mov: t.mov.unwrap_or_else(|| t.video.clone()),
            mp4: t.mp4.unwrap_or_else(|| t.video.clone()),
            video: t.video,
            audio: t.audio.unwrap_or_else(|| t.other.clone()),
            other: t.other,
            by_camera: t.by_camera,
        }
    }
}

impl FolderTemplate {
    /// 整理并检查：路径写法、名称；归入规则用到的文件夹都在清单里。
    pub fn cleaned(&self) -> Result<FolderTemplate> {
        let name = self.name.trim();
        if self.id.trim().is_empty() || name.is_empty() {
            return Err(bad(crate::t!("structure.error.template_name")));
        }
        let mut tree = Tree::default();
        for f in &self.folders {
            tree.add(f)?;
        }
        Ok(FolderTemplate {
            id: self.id.trim().to_string(),
            name: name.to_string(),
            raw: tree.add(&self.raw)?,
            jpeg: tree.add(&self.jpeg)?,
            heif: tree.add(&self.heif)?,
            mov: tree.add(&self.mov)?,
            mp4: tree.add(&self.mp4)?,
            video: tree.add(&self.video)?,
            audio: tree.add(&self.audio)?,
            other: tree.add(&self.other)?,
            by_camera: self.by_camera,
            folders: tree.folders,
        })
    }
}

fn bad(message: String) -> CoreError {
    CoreError::InvalidPlan(message)
}

/// Windows 保留的设备名，不能当文件夹名。
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let lower = stem.to_ascii_lowercase();
    matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
        || matches!(lower.as_bytes(), [b'c', b'o', b'm', d] | [b'l', b'p', b't', d] if d.is_ascii_digit())
}

/// 检查并整理一个子文件夹路径。空串是项目文件夹本身。
pub fn clean_folder(path: &str) -> Result<String> {
    let mut parts = Vec::new();
    for raw in path.split(['/', '\\']).filter(|p| !p.trim().is_empty()) {
        let invalid = || bad(crate::t!("structure.error.folder_name", name = raw));
        let name = sanitize_project_name(raw).map_err(|_| invalid())?;
        if is_device_name(&name) || name.chars().count() > MAX_NAME_CHARS {
            return Err(invalid());
        }
        parts.push(name);
    }
    if parts.len() > MAX_DEPTH {
        return Err(bad(crate::t!(
            "structure.error.too_deep",
            path = path,
            max = MAX_DEPTH
        )));
    }
    Ok(parts.join("/"))
}

/// 一组文件夹：上级排在前面，不分大小写去重（沿用先出现的写法）。
#[derive(Debug, Default)]
struct Tree {
    folders: Vec<String>,
    known: HashMap<String, String>,
}

impl Tree {
    fn add(&mut self, path: &str) -> Result<String> {
        let clean = clean_folder(path)?;
        let mut at = String::new();
        for part in clean.split('/').filter(|p| !p.is_empty()) {
            let next = if at.is_empty() {
                part.to_string()
            } else {
                format!("{at}/{part}")
            };
            at = match self.known.get(&next.to_lowercase()) {
                Some(known) => known.clone(),
                None => {
                    self.known.insert(next.to_lowercase(), next.clone());
                    self.folders.push(next.clone());
                    next
                }
            };
        }
        if self.folders.len() > MAX_FOLDERS {
            return Err(bad(crate::t!(
                "structure.error.too_many",
                max = MAX_FOLDERS
            )));
        }
        Ok(at)
    }
}

// ---------- 来源 ----------

/// 一个文件的来源：哪台相机、哪天、哪种类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Origin {
    /// [`Grouping::cameras`] 的下标。
    pub camera: usize,
    pub date: NaiveDate,
    pub kind: FileType,
}

fn base_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// 这次拍摄用的相机：信息最全的成员说了算。
fn shot_camera(g: &Grouping, shot: &Shot) -> usize {
    let rank = |f: usize| {
        let c = &g.cameras()[g.camera_of(f)];
        (c.key == UNKNOWN_CAMERA, c.serial.is_none())
    };
    shot.files
        .iter()
        .copied()
        .min_by_key(|&f| rank(f))
        .map_or(0, |f| g.camera_of(f))
}

/// 一套文件里每个成员的类型，附属文件跟着主文件。
fn shot_types(names: &[&str]) -> Vec<FileType> {
    let own: Vec<FileType> = names.iter().map(|n| FileType::of_name(n)).collect();
    // `ALL` 的顺序就是主文件的先后：RAW 最先，只有录音时才轮到音频。
    let main = FileType::ALL
        .into_iter()
        .find(|t| own.contains(t))
        .unwrap_or(FileType::Other);
    names
        .iter()
        .zip(&own)
        .map(|(name, &kind)| {
            if kind.is_main() {
                return kind;
            }
            let name = name.to_lowercase();
            names
                .iter()
                .zip(&own)
                .find(|(host, k)| {
                    k.is_main() && name.starts_with(&format!("{}.", host.to_lowercase()))
                })
                .map_or(main, |(_, &k)| k)
        })
        .collect()
}

/// 每个文件的来源，与 [`Grouping::files`] 对应。
pub fn origins(g: &Grouping) -> Vec<Origin> {
    let mut out: Vec<Option<Origin>> = vec![None; g.files().len()];
    for (i, shot) in g.shots().iter().enumerate() {
        let camera = shot_camera(g, shot);
        let date = g.shot_day(i);
        let names: Vec<&str> = shot
            .files
            .iter()
            .map(|&f| base_name(&g.files()[f].rel))
            .collect();
        for (&f, kind) in shot.files.iter().zip(shot_types(&names)) {
            out[f] = Some(Origin { camera, date, kind });
        }
    }
    // 每个文件恰好属于一个拍摄组。
    out.into_iter().flatten().collect()
}

// ---------- 相机文件夹名 ----------

/// 常见厂商在拍摄信息里的写法（小写开头）→ 文件夹里用的简称。
const BRANDS: [(&str, &str); 18] = [
    ("fuji", "Fuji"),
    ("nikon", "Nikon"),
    ("canon", "Canon"),
    ("sony", "Sony"),
    ("panasonic", "Panasonic"),
    ("olympus", "Olympus"),
    ("om digital", "OM System"),
    ("leica", "Leica"),
    ("ricoh", "Ricoh"),
    ("pentax", "Pentax"),
    ("hasselblad", "Hasselblad"),
    ("sigma", "Sigma"),
    ("gopro", "GoPro"),
    ("dji", "DJI"),
    ("apple", "Apple"),
    ("samsung", "Samsung"),
    ("blackmagic", "Blackmagic"),
    ("insta360", "Insta360"),
];

fn brand(c: &Camera) -> String {
    let make = c.make.as_deref().unwrap_or_default().trim();
    let lower = make.to_lowercase();
    BRANDS
        .iter()
        .find(|(prefix, _)| lower.starts_with(prefix))
        .map(|(_, name)| name.to_string())
        .unwrap_or_else(|| {
            let word = make.split_whitespace().next();
            word.unwrap_or(&c.label).to_string()
        })
}

/// 厂商简称 + 型号，型号里已经带厂商名时不重复。
fn brand_and_model(c: &Camera) -> String {
    let brand = brand(c);
    let model = c.model.as_deref().unwrap_or_default().trim();
    let rest = match model.get(..brand.len()) {
        Some(head) if head.eq_ignore_ascii_case(&brand) => model[brand.len()..].trim(),
        _ => model,
    };
    format!("{brand} {rest}").trim().to_string()
}

/// 每台相机建议的文件夹名：厂商简称；同厂商的加型号；同型号的再加序列号末四位。认不出的
/// 相机为 `None`。
pub fn camera_folders(cameras: &[Camera]) -> Vec<Option<String>> {
    let serial_tail = |c: &Camera| {
        let s: Vec<char> = c.serial.as_deref().unwrap_or_default().chars().collect();
        s[s.len().saturating_sub(4)..].iter().collect::<String>()
    };
    let with_serial = |c: &Camera| {
        format!("{} {}", brand_and_model(c), serial_tail(c))
            .trim()
            .to_string()
    };
    let known = || cameras.iter().filter(|c| c.key != UNKNOWN_CAMERA);
    let unique = |name: &str, of: &dyn Fn(&Camera) -> String| {
        known().filter(|c| of(c).eq_ignore_ascii_case(name)).count() == 1
    };
    let mut used: HashSet<String> = HashSet::new();
    cameras
        .iter()
        .map(|c| {
            if c.key == UNKNOWN_CAMERA {
                return None;
            }
            let steps: [&dyn Fn(&Camera) -> String; 2] = [&brand, &brand_and_model];
            let name = steps
                .iter()
                .map(|of| (of(c), of))
                .find(|(name, of)| unique(name, *of))
                .map_or_else(|| with_serial(c), |(name, _)| name);
            let name = clean_folder(&name.replace(['/', '\\'], " "))
                .ok()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Camera".to_string());
            let mut candidate = name.clone();
            let mut n = 2;
            while !used.insert(candidate.to_lowercase()) {
                candidate = format!("{name} {n}");
                n += 1;
            }
            Some(candidate)
        })
        .collect()
}

// ---------- 去处 ----------

/// 一条归入规则：没写的条件表示不限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// 相机键（[`Camera::key`]）。
    pub camera: Option<String>,
    pub date: Option<NaiveDate>,
    pub kind: Option<FileType>,
    pub folder: String,
}

/// 这次拷贝用的结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Structure {
    folders: Vec<String>,
    routes: Vec<Route>,
}

impl Structure {
    /// `folders`：不管有没有文件都要建的子文件夹。
    pub fn new(folders: &[String], routes: Vec<Route>) -> Result<Self> {
        let mut tree = Tree::default();
        for f in folders {
            tree.add(f)?;
        }
        let always = tree.folders.clone();
        let mut clean = Vec::with_capacity(routes.len());
        for r in routes {
            let folder = tree.add(&r.folder)?;
            clean.push(Route { folder, ..r });
        }
        Ok(Structure {
            folders: always,
            routes: clean,
        })
    }

    /// 条件写得最细的那条规则。
    fn folder_of(&self, camera: &str, origin: &Origin) -> Option<&str> {
        let fits = |r: &&Route| {
            r.camera.as_deref().is_none_or(|c| c == camera)
                && r.date.is_none_or(|d| d == origin.date)
                && r.kind.is_none_or(|k| k == origin.kind)
        };
        let detail = |r: &&Route| {
            (
                usize::from(r.camera.is_some())
                    + usize::from(r.date.is_some())
                    + usize::from(r.kind.is_some()),
                r.camera.is_some(),
                r.kind.is_some(),
            )
        };
        self.routes
            .iter()
            .filter(fits)
            .max_by_key(detail)
            .map(|r| r.folder.as_str())
    }

    /// 定下分析过的每个文件的去处。
    pub fn place(&self, g: &Grouping) -> Placement {
        let by_file = g
            .files()
            .iter()
            .zip(origins(g))
            .filter_map(|(file, origin)| {
                let camera = &g.cameras()[origin.camera].key;
                let folder = self.folder_of(camera, &origin)?;
                Some((file.rel.clone(), folder.to_string()))
            })
            .collect();
        Placement {
            folders: self.folders.clone(),
            by_file,
        }
    }
}

/// 每个文件进哪个子文件夹。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    folders: Vec<String>,
    /// 卡上相对路径 → 子文件夹。
    by_file: HashMap<String, String>,
}

impl Placement {
    /// 按结构改写计划里每个文件的目标路径。有文件没有去处时返回错误，计划不变。
    pub fn apply(&self, plan: &mut CopyPlan) -> Result<()> {
        let mut dests = Vec::with_capacity(plan.items.len());
        for item in &plan.items {
            let Some(folder) = self.by_file.get(&item.src.rel) else {
                return Err(bad(crate::t!(
                    "structure.error.unrouted",
                    file = item.src.rel
                )));
            };
            let name = dest_rel(&item.src.rel, Layout::Flat);
            dests.push(if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            });
        }
        for (item, dest) in plan.items.iter_mut().zip(dests) {
            item.dest_rel = dest;
        }
        plan.folders.clone_from(&self.folders);
        plan.custom_structure = true;
        Ok(())
    }
}

/// 一类来源有多少文件。`grouped_*` 只数「分成多个项目」时会拷的分组里的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceCount {
    pub files: usize,
    pub bytes: u64,
    pub grouped_files: usize,
    pub grouped_bytes: u64,
}

/// 按来源汇总要拷的文件。`ignore` 指出不参与的，`grouped` 指出在会拷的分组里的。
pub fn count_sources(
    g: &Grouping,
    ignore: &dyn Fn(usize) -> bool,
    grouped: &dyn Fn(usize) -> bool,
) -> BTreeMap<Origin, SourceCount> {
    let mut out: BTreeMap<Origin, SourceCount> = BTreeMap::new();
    for (i, origin) in origins(g).into_iter().enumerate() {
        if ignore(i) {
            continue;
        }
        let size = g.files()[i].size;
        let c = out.entry(origin).or_default();
        c.files += 1;
        c.bytes += size;
        if grouped(i) {
            c.grouped_files += 1;
            c.grouped_bytes += size;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(make: &str, model: &str, serial: Option<&str>) -> Camera {
        Camera {
            key: format!("{make}|{model}|{}", serial.unwrap_or_default()),
            make: Some(make.into()),
            model: Some(model.into()),
            serial: serial.map(Into::into),
            label: format!("{make} {model}"),
        }
    }

    fn names(cameras: &[Camera]) -> Vec<String> {
        camera_folders(cameras).into_iter().flatten().collect()
    }

    #[test]
    fn camera_folder_names_are_short_and_distinct() {
        let fuji = camera("FUJIFILM", "X-T5", Some("21A01234"));
        let nikon = camera("NIKON CORPORATION", "NIKON Z 6", Some("7001"));
        assert_eq!(names(&[fuji.clone(), nikon.clone()]), ["Fuji", "Nikon"]);
        let pro = camera("FUJIFILM", "X-Pro3", None);
        assert_eq!(
            names(&[fuji.clone(), pro, nikon.clone()]),
            ["Fuji X-T5", "Fuji X-Pro3", "Nikon"]
        );
        let twin = camera("FUJIFILM", "X-T5", Some("21A05678"));
        assert_eq!(names(&[fuji, twin]), ["Fuji X-T5 1234", "Fuji X-T5 5678"]);
        let z8 = camera("NIKON CORPORATION", "NIKON Z 8", None);
        assert_eq!(names(&[nikon, z8]), ["Nikon Z 6", "Nikon Z 8"]);
    }

    #[test]
    fn sidecars_follow_their_main_file() {
        use FileType::*;
        assert_eq!(
            shot_types(&["A.JPG", "A.RAF", "A.xmp", "A.JPG.xmp", "A.WAV"]),
            [Jpeg, Raw, Raw, Jpeg, Raw]
        );
        assert_eq!(shot_types(&["C1.MP4", "C1M01.XML"]), [Mp4, Mp4]);
        assert_eq!(shot_types(&["README.TXT"]), [Other]);
        assert_eq!(shot_types(&["A.HIF", "A.ARW"]), [Heif, Raw]);
        assert_eq!(shot_types(&["A.JPG", "A.WAV"]), [Jpeg, Jpeg], "录音备注");
        assert_eq!(
            shot_types(&["A.WAV", "A.XML"]),
            [Audio, Audio],
            "单独的录音"
        );
        assert_eq!(shot_types(&["A.HEIC", "A.MOV"]), [Heif, Mov]);
    }

    #[test]
    fn every_extension_has_a_type() {
        use FileType::*;
        for (name, kind) in [
            ("a.CR3", Raw),
            ("a.jpeg", Jpeg),
            ("a.HEIC", Heif),
            ("a.hif", Heif),
            ("a.MOV", Mov),
            ("a.mp4", Mp4),
            ("a.M4V", Mp4),
            ("a.MTS", Video),
            ("a.mxf", Video),
            ("a.wav", Audio),
            ("a.xyz", Other),
            ("noext", Other),
        ] {
            assert_eq!(FileType::of_name(name), kind, "{name}");
        }
        for t in FileType::ALL {
            assert_eq!(FileType::parse(t.as_str()), Some(t));
        }
        assert_eq!(FileType::parse("photo"), None);
    }

    /// 旧版四类的模板：每种文件去的地方和以前一样；存回去再读不变。
    #[test]
    fn old_templates_keep_every_destination() {
        let old = r#"{"id":"t1","name":"Standard","folders":["RAW","Photos","Video","Misc","Export"],
            "raw":"RAW","jpeg":"Photos","video":"Video","other":"Misc","by_camera":"inner"}"#;
        let t: FolderTemplate = serde_json::from_str(old).unwrap();
        assert_eq!((t.raw.as_str(), t.by_camera), ("RAW", CameraSplit::Inner));
        assert_eq!([&t.jpeg, &t.heif], ["Photos"; 2]);
        assert_eq!([&t.mov, &t.mp4, &t.video], ["Video"; 3]);
        assert_eq!([&t.audio, &t.other], ["Misc"; 2]);
        assert_eq!(t.folders, ["RAW", "Photos", "Video", "Misc", "Export"]);
        assert_eq!(t.cleaned().unwrap(), t);

        // 新版写下的每一类都算数，包括特意留在项目文件夹里的（空串）。
        let new = FolderTemplate {
            heif: String::new(),
            mov: "Clips".into(),
            ..t
        };
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<FolderTemplate>(&text).unwrap(), new);
    }

    #[test]
    fn folder_paths_stay_inside_the_project() {
        assert_eq!(clean_folder(" RAW \\ Day 1/ ").unwrap(), "RAW/Day 1");
        assert_eq!(clean_folder("").unwrap(), "");
        for path in [
            "..",
            "a/../b",
            "a/./b",
            "CON",
            "x/nul.txt",
            "COM1",
            "a/b/c/d/e",
            "???",
        ] {
            assert!(clean_folder(path).is_err(), "{path}");
        }
        assert_eq!(clean_folder("C:/x").unwrap(), "C/x", "盘符变成普通文件夹名");
    }

    #[test]
    fn templates_are_cleaned_and_complete() {
        let t = FolderTemplate {
            id: "a".into(),
            name: " Standard ".into(),
            folders: vec!["RAW".into(), "raw".into(), "Export/Web".into()],
            raw: "Raw".into(),
            jpeg: "JPEG".into(),
            ..Default::default()
        };
        let clean = t.cleaned().unwrap();
        assert_eq!(clean.name, "Standard");
        assert_eq!(clean.raw, "RAW", "沿用先出现的写法");
        assert_eq!(clean.folders, ["RAW", "Export", "Export/Web", "JPEG"]);
        assert_eq!(clean.video, "");
        let unnamed = FolderTemplate {
            name: "  ".into(),
            ..t
        };
        assert!(unnamed.cleaned().is_err());
    }

    #[test]
    fn the_most_specific_route_wins() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let route = |camera: Option<&str>, date, kind, folder: &str| Route {
            camera: camera.map(Into::into),
            date,
            kind,
            folder: folder.into(),
        };
        let s = Structure::new(
            &["Selects".into()],
            vec![
                route(None, None, None, ""),
                route(Some("a"), None, None, "A"),
                route(Some("a"), None, Some(FileType::Raw), "A/RAW"),
                route(Some("a"), Some(day), Some(FileType::Raw), "A/Day 1"),
            ],
        )
        .unwrap();
        let at = |camera, date, kind| {
            s.folder_of(
                camera,
                &Origin {
                    camera: 0,
                    date,
                    kind,
                },
            )
        };
        let next = day.succ_opt().unwrap();
        assert_eq!(at("b", day, FileType::Raw), Some(""));
        assert_eq!(at("a", day, FileType::Jpeg), Some("A"));
        assert_eq!(at("a", next, FileType::Raw), Some("A/RAW"));
        assert_eq!(at("a", day, FileType::Raw), Some("A/Day 1"));
        assert_eq!(s.folders, ["Selects"], "规则用到的文件夹写文件时才建");
    }
}
