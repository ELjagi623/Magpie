//! 选片栏目的浏览部分（第二轮 P7）：列目录和文件夹内容（本模块）、拍摄信息缓存
//! （[`catalog`]）、打开着的文件夹及其后台读取与目录监视（[`session`]）、界面状态记忆
//! （[`ui_state`]）、写保护查询（[`write_lock`]）。
//!
//! # 不变量
//!
//! - 浏览**只读**：不在被浏览的文件夹里创建、修改、删除任何东西。
//! - 磁盘上除 `.xmp` sidecar 和本软件的临时文件以外的每个文件都出现在列表里，打不开的
//!   带原因代码（R10.8），不能从列表里消失。
//! - 只读目录项拿名称、大小、修改时间；读文件内容（拍摄信息）放在后台。

pub mod catalog;
pub mod session;
pub mod sort;
pub mod ui_state;
pub mod write_lock;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{FixedOffset, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::import::PART_SUFFIX;
use crate::library::walk::is_skipped_name;
use crate::marks::{self, Marks};
use crate::media::{CameraTags, CaptureTime, MediaInfo, MediaKind, MissingTime, TimeSource};
use crate::scan::join_rel;
use crate::tagging::BACKUP_SUFFIX;
use crate::timeline::{DisplayTz, Placed, camera_key, place};

/// 本软件改写文件时用的临时文件后缀（第二轮 P9 起写标记时使用）。浏览时不显示。
pub const TEMP_SUFFIX: &str = ".cardcopy-tmp";

/// 打不开或认不出的原因代码（同时是语言文件里的键）。缩略图生成失败的代码见
/// [`crate::thumbs::code`]。
pub mod problem {
    pub const EMPTY: &str = "cull.problem.empty";
    pub const UNSUPPORTED: &str = "cull.problem.unsupported";
    /// 内容和扩展名对不上，或开头就是坏的。
    pub const BAD_HEADER: &str = "cull.problem.bad_header";
    pub const UNREADABLE: &str = "cull.problem.unreadable";
}

/// 挂在某个文件上的 `.xmp`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    pub name: String,
    pub size: u64,
    pub mtime_ns: i64,
}

/// 从文件里读到、界面和排序筛选要用的信息。存进 [`catalog`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaSummary {
    /// 相机记录的钟面时间，`%Y-%m-%dT%H:%M:%S%.f`。
    pub capture: Option<String>,
    /// 记录的时区偏移（秒）。
    pub offset_secs: Option<i32>,
    /// 时间取自视频文件头。
    #[serde(default)]
    pub from_video: bool,
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<f64>,
    pub f_number: Option<f64>,
    pub exposure: Option<(u32, u32)>,
    pub iso: Option<u32>,
    pub orientation: Option<u16>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    /// 星级、标签、拒绝（第二轮 P8）。
    #[serde(default)]
    pub marks: Marks,
    /// 读标记时挂着的 `.xmp`（[`sidecar_stamp`]）：它变了标记要重读。
    #[serde(default)]
    pub sidecar_stamp: String,
}

const CAPTURE_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.f";

impl MediaSummary {
    pub fn from_info(info: &MediaInfo) -> MediaSummary {
        let capture = info.capture.as_ref();
        MediaSummary {
            capture: capture.map(|c| c.naive.format(CAPTURE_FORMAT).to_string()),
            offset_secs: capture.and_then(|c| c.offset).map(|o| o.local_minus_utc()),
            from_video: capture.is_some_and(|c| c.source == TimeSource::VideoHeader),
            make: info.camera.make.clone(),
            model: info.camera.model.clone(),
            serial: info.camera.serial.clone(),
            lens: info.lens.clone(),
            focal_length: info.focal_length,
            f_number: info.f_number,
            exposure: info.exposure,
            iso: info.iso,
            orientation: info.orientation,
            width: info.width,
            height: info.height,
            duration_ms: info.duration_ms,
            marks: Marks::default(),
            sidecar_stamp: String::new(),
        }
    }

    /// 换算显示时间用（见 [`crate::timeline::place`]）。
    pub fn capture_time(&self) -> Option<CaptureTime> {
        let naive = NaiveDateTime::parse_from_str(self.capture.as_deref()?, CAPTURE_FORMAT).ok()?;
        Some(CaptureTime {
            naive,
            offset: self.offset_secs.and_then(FixedOffset::east_opt),
            subsec: None,
            source: if self.from_video {
                TimeSource::VideoHeader
            } else {
                TimeSource::ExifOriginal
            },
        })
    }

    /// 换算到显示时区、加过按相机校正后的拍摄时间（R5.5，规则见 [`crate::timeline`]）。
    /// `corrections` 是「相机身份 → 校正分钟数」。
    pub fn placed(&self, tz: DisplayTz, corrections: &[(String, i64)]) -> Option<Placed> {
        let correction = camera_key(&self.camera())
            .and_then(|k| corrections.iter().find(|(c, _)| *c == k))
            .map_or(0, |(_, m)| *m);
        place(&self.capture_time()?, tz, correction)
    }

    pub fn camera(&self) -> CameraTags {
        CameraTags {
            make: self.make.clone(),
            model: self.model.clone(),
            serial: self.serial.clone(),
        }
    }
}

/// 会影响这类文件标记的 `.xmp` 的名字、大小和修改时间；这类文件不看 `.xmp` 时是空串。
pub fn sidecar_stamp(kind: MediaKind, sidecars: &[Sidecar]) -> String {
    if !marks::uses_sidecar(kind) {
        return String::new();
    }
    sidecars
        .iter()
        .map(|s| format!("{}:{}:{}", s.name.to_lowercase(), s.size, s.mtime_ns))
        .collect::<Vec<_>>()
        .join("|")
}

/// 读一个文件要显示、排序、筛选用的全部信息。`sidecars` 是挂在它上面的 `.xmp`（和它在
/// 同一个目录）。第二个值是读不了时的原因代码。第三个值为 `false` 表示有内容这次没读出来
/// （比如 `.xmp` 正被别的程序占着），结果不要缓存。
pub fn read_summary(
    path: &Path,
    sidecars: &[Sidecar],
) -> (MediaSummary, Option<&'static str>, bool) {
    let info = match crate::media::read_info(path) {
        Ok(info) => info,
        Err(_) => return (MediaSummary::default(), Some(problem::UNREADABLE), false),
    };
    let bad = info.missing == Some(MissingTime::BadHeader);
    let mut summary = MediaSummary::from_info(&info);
    let mut complete = true;
    match info.kind {
        // 修图软件导出的 JPEG 可能没有 EXIF 尺寸。
        MediaKind::Jpeg if summary.width.is_none() || summary.height.is_none() => {
            if let Ok(Some((w, h))) = crate::media::preview::jpeg_size(path) {
                (summary.width, summary.height) = (Some(w), Some(h));
            }
        }
        // RAW 容器里记的尺寸常常是缩略图或内嵌预览的，要传感器的。
        MediaKind::Raw => {
            if let Ok(Some((w, h))) = crate::media::preview::sensor_size(path) {
                let known =
                    u64::from(summary.width.unwrap_or(0)) * u64::from(summary.height.unwrap_or(0));
                if u64::from(w) * u64::from(h) >= known {
                    (summary.width, summary.height) = (Some(w), Some(h));
                }
            }
        }
        _ => {}
    }
    summary.sidecar_stamp = sidecar_stamp(info.kind, sidecars);
    let names: Vec<String> = sidecars.iter().map(|s| s.name.clone()).collect();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let sidecar = marks::preferred_sidecar(&name, &names).map(|s| path.with_file_name(s));
    match marks::read_marks(path, info.kind, sidecar.as_ref(), Some(&info)) {
        Ok(found) => summary.marks = found,
        Err(e) => {
            tracing::debug!("cannot read marks: {}: {e}", path.display());
            complete = false;
        }
    }
    (summary, bad.then_some(problem::BAD_HEADER), complete)
}

/// 列表里的一个文件。
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// 本次运行里唯一；文件内容变了（大小或修改时间不同）换新号。缩略图按它取。
    pub id: u64,
    /// 相对打开的文件夹，用 `/` 分隔。
    pub rel: String,
    pub name: String,
    pub kind: MediaKind,
    pub size: u64,
    pub mtime_ns: i64,
    pub sidecars: Vec<Sidecar>,
    /// 还没读到时为 `None`。
    pub info: Option<MediaSummary>,
    pub problem: Option<String>,
    /// 缓存里已经有缩略图。
    pub thumb_cached: bool,
    /// `info` 里的内容过时了（`.xmp` 变了），要重读；读完之前先显示旧的。
    pub stale: bool,
}

impl Entry {
    /// 还要读文件内容。
    pub fn needs_read(&self) -> bool {
        self.is_media() && (self.info.is_none() || self.stale)
    }
}

impl Entry {
    /// 这个类型能做缩略图、能读拍摄信息。
    pub fn is_media(&self) -> bool {
        self.size > 0
            && matches!(
                self.kind,
                MediaKind::Jpeg | MediaKind::Raw | MediaKind::Video
            )
    }

    /// 磁盘上的内容和 `other` 看起来一样（大小、修改时间、sidecar）。
    fn same_on_disk(&self, other: &Entry) -> bool {
        self.size == other.size && self.mtime_ns == other.mtime_ns
    }

    /// 列表顺序：先按所在子文件夹，再按名称，不分大小写。
    pub fn sort_key(&self) -> (String, String) {
        let dir = self.rel.rsplit_once('/').map_or("", |(d, _)| d);
        (dir.to_lowercase(), self.name.to_lowercase())
    }
}

/// 列表之外需要告诉用户的情况。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListSummary {
    /// 找不到对应照片的 `.xmp` 个数。
    pub orphan_sidecars: u64,
    /// 打不开的子文件夹（相对打开的文件夹）。
    pub unreadable_dirs: Vec<String>,
}

fn mtime_ns(t: io::Result<SystemTime>) -> i64 {
    match t.map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(d)) => d.as_nanos() as i64,
        Ok(Err(e)) => -(e.duration().as_nanos() as i64),
        Err(_) => 0,
    }
}

fn is_hidden_by_us(name: &str, is_dir: bool) -> bool {
    is_skipped_name(name, is_dir)
        || (!is_dir && {
            let lower = name.to_lowercase();
            lower.ends_with(TEMP_SUFFIX)
                || lower.ends_with(BACKUP_SUFFIX)
                || lower.ends_with(PART_SUFFIX)
        })
}

/// 一个目录里的内容：文件（sidecar 已经挂好）和子目录名。链接和联接点不跟进。
pub(crate) struct DirContent {
    pub files: Vec<Entry>,
    pub subdirs: Vec<String>,
    pub orphan_sidecars: u64,
}

pub(crate) fn scan_dir(folder: &Path, rel_dir: &str) -> io::Result<DirContent> {
    let dir = if rel_dir.is_empty() {
        folder.to_path_buf()
    } else {
        join_rel(folder, rel_dir)
    };
    let mut files = Vec::new();
    let mut sidecars = Vec::new();
    let mut subdirs = Vec::new();
    for item in fs::read_dir(&dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(kind) = item.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if is_hidden_by_us(&name, kind.is_dir()) {
            continue;
        }
        if kind.is_dir() {
            subdirs.push(name);
            continue;
        }
        // 大小读不到的文件也要列出来。
        let (size, mtime, readable) = match item.metadata() {
            Ok(m) => (m.len(), mtime_ns(m.modified()), true),
            Err(_) => (0, 0, false),
        };
        let media = MediaKind::of_name(&name);
        if media == MediaKind::Sidecar {
            sidecars.push(Sidecar {
                name,
                size,
                mtime_ns: mtime,
            });
            continue;
        }
        let rel = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        let problem = if !readable {
            Some(problem::UNREADABLE)
        } else if size == 0 {
            Some(problem::EMPTY)
        } else if media == MediaKind::Other {
            Some(problem::UNSUPPORTED)
        } else {
            None
        };
        files.push(Entry {
            id: 0,
            rel,
            name,
            kind: media,
            size,
            mtime_ns: mtime,
            sidecars: Vec::new(),
            info: None,
            problem: problem.map(str::to_string),
            thumb_cached: false,
            stale: false,
        });
    }
    subdirs.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|f| f.name.to_lowercase());
    let orphan_sidecars = attach_sidecars(&mut files, sidecars);
    Ok(DirContent {
        files,
        subdirs,
        orphan_sidecars,
    })
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// 把同一目录里的 `.xmp` 挂到对应文件上，返回没有对应文件的个数。
///
/// 对应关系：`照片.扩展名.xmp` 挂在那个文件上；`照片.xmp` 挂在同名的 RAW 上（Adobe 的
/// 约定：JPEG 的标记写在文件里面），没有 RAW 时依次考虑 JPEG、视频、其它。
fn attach_sidecars(files: &mut [Entry], sidecars: Vec<Sidecar>) -> u64 {
    if sidecars.is_empty() {
        return 0;
    }
    let mut by_name = HashMap::new();
    let mut by_stem: HashMap<String, usize> = HashMap::new();
    let rank = |kind: MediaKind| match kind {
        MediaKind::Raw => 0,
        MediaKind::Jpeg => 1,
        MediaKind::Video => 2,
        MediaKind::Sidecar | MediaKind::Other => 3,
    };
    for (i, f) in files.iter().enumerate() {
        let lower = f.name.to_lowercase();
        let slot = by_stem.entry(stem(&lower).to_string()).or_insert(i);
        if rank(f.kind) < rank(files[*slot].kind) {
            *slot = i;
        }
        by_name.insert(lower, i);
    }
    let mut orphans = 0;
    for sidecar in sidecars {
        let lower = sidecar.name.to_lowercase();
        let base = stem(&lower);
        match by_name.get(base).or_else(|| by_stem.get(base)) {
            Some(&i) => files[i].sidecars.push(sidecar),
            None => orphans += 1,
        }
    }
    for f in files {
        f.sidecars.sort_by_key(|s| s.name.to_lowercase());
    }
    orphans
}

/// 一个文件夹里的全部文件（带相对路径和挂好的 sidecar，不读内容），按浏览时同样的规则。
/// 打不开的子文件夹跳过。
pub fn list_media(folder: &Path, include_sub: bool) -> io::Result<Vec<Entry>> {
    let top = scan_dir(folder, "")?;
    let mut files = top.files;
    let mut pending = if include_sub { top.subdirs } else { Vec::new() };
    while let Some(rel) = pending.pop() {
        let Ok(content) = scan_dir(folder, &rel) else {
            continue;
        };
        files.extend(content.files);
        pending.extend(content.subdirs.into_iter().map(|s| format!("{rel}/{s}")));
    }
    files.sort_by_cached_key(Entry::sort_key);
    Ok(files)
}

/// 子文件夹树里的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubDir {
    pub name: String,
    pub has_children: bool,
}

/// 一个目录下直接的子文件夹（文件夹树按需展开时用）。
pub fn list_subdirs(dir: &Path) -> io::Result<Vec<SubDir>> {
    let mut out: Vec<SubDir> = subdir_names(dir)?
        .into_iter()
        .map(|name| {
            let has_children = has_subdir(&dir.join(&name));
            SubDir { name, has_children }
        })
        .collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    Ok(out)
}

fn subdir_names(dir: &Path) -> io::Result<Vec<String>> {
    Ok(fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !is_hidden_by_us(n, true))
        .collect())
}

/// 有没有子文件夹（找到第一个就停）。打不开按没有。
fn has_subdir(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|items| {
        items.flatten().any(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && !is_hidden_by_us(&e.file_name().to_string_lossy(), true)
        })
    })
}

/// 把界面给的相对路径（`/` 分隔，空串是根）接到根目录上。带 `..`、盘符、反斜杠的
/// 一律拒绝，界面拿不到根目录以外的东西。
pub fn resolve_rel(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() {
        return Some(root.to_path_buf());
    }
    let ok = rel
        .split('/')
        .all(|s| !s.is_empty() && s != "." && s != ".." && !s.contains(['\\', ':']));
    ok.then(|| join_rel(root, rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_cannot_escape_the_root() {
        let root = Path::new("D:\\Photos");
        assert_eq!(resolve_rel(root, "").unwrap(), root);
        assert_eq!(resolve_rel(root, "a/b").unwrap(), root.join("a").join("b"));
        for bad in ["..", "a/../..", "/a", "a//b", "C:", "a\\..\\b", "."] {
            assert!(resolve_rel(root, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn sidecars_go_to_the_raw_file_first() {
        let tmp = tempfile::tempdir().unwrap();
        for name in [
            "A.JPG",
            "A.RAF",
            "a.xmp",
            "B.JPG",
            "B.XMP",
            "C.RAF",
            "C.JPG",
            "C.jpg.xmp",
            "lonely.xmp",
            "x.mov.cardcopy-part",
            "y.xmp.cardcopy-tmp",
        ] {
            fs::write(tmp.path().join(name), b"1").unwrap();
        }
        let content = scan_dir(tmp.path(), "").unwrap();
        let attached: Vec<(String, Vec<String>)> = content
            .files
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    f.sidecars.iter().map(|s| s.name.clone()).collect(),
                )
            })
            .collect();
        let expect = |name: &str, list: &[&str]| {
            (
                name.to_string(),
                list.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            attached,
            [
                expect("A.JPG", &[]),
                expect("A.RAF", &["a.xmp"]),
                expect("B.JPG", &["B.XMP"]),
                expect("C.JPG", &["C.jpg.xmp"]),
                expect("C.RAF", &[]),
            ]
        );
        assert_eq!(content.orphan_sidecars, 1);
    }
}
