//! 选片栏目（第二轮 P7）给界面的数据。

use cardcopy_core::browse::session::BrowseEvent;
use cardcopy_core::browse::ui_state::CullUiState;
use cardcopy_core::browse::{Entry, ListSummary};
use cardcopy_core::config::Config;
use cardcopy_core::marks::label_color;
use cardcopy_core::thumbs::cache::CacheStatus;
use cardcopy_core::timeline::DisplayTz;
use cardcopy_core::viewer::FullImage;
use serde::{Deserialize, Serialize};

use super::storage::RootStatusDto;

/// 选片的根目录。放在 [`super::storage::StorageDto::cull`] 里。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CullRootDto {
    /// 还没选过任何根目录时为空。
    pub current: Option<RootStatusDto>,
    /// 没单独选过，跟着拷卡的根目录走。
    pub follows_copy: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SubDirDto {
    pub name: String,
    /// 相对选片根目录，`/` 分隔。
    pub path: String,
    pub has_children: bool,
}

/// 内容区里的一个文件。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CullEntryDto {
    /// 取缩略图用的号；内容变了换新号。
    pub id: u64,
    /// 相对打开的文件夹，`/` 分隔。在这个文件夹里认一个文件以它为准。
    pub path: String,
    pub name: String,
    /// `jpeg` / `raw` / `video` / `other`。
    pub kind: &'static str,
    pub size: u64,
    pub mtime_ms: i64,
    pub sidecars: Vec<String>,
    /// 拍摄信息读过了（读过但没有时间时 `taken` 仍为空）。
    pub info_ready: bool,
    /// 换算到显示时区的拍摄时间，`YYYY-MM-DD HH:MM:SS`。
    pub taken: Option<String>,
    /// 拍摄时刻（UTC 毫秒），排序用。
    pub taken_ms: Option<i64>,
    pub camera: Option<String>,
    /// 转正后看到的像素宽高（RAW 是传感器尺寸）。
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// `landscape` / `portrait` / `square`。
    pub shape: Option<&'static str>,
    pub lens: Option<String>,
    /// 焦距（毫米）。
    pub focal_length: Option<f64>,
    pub f_number: Option<f64>,
    /// 快门时间（秒），`1/150` 或 `2.5` 这样的写法。
    pub exposure: Option<String>,
    pub iso: Option<u32>,
    /// 星级 1–5；未打星为空。
    pub rating: Option<u8>,
    pub rejected: bool,
    /// 颜色标签原文。
    pub label: Option<String>,
    /// 认得出颜色时是 `red` / `yellow` / `green` / `blue` / `purple`。
    pub label_color: Option<&'static str>,
    pub duration_ms: Option<u64>,
    /// 打不开或认不出的原因代码（界面用语言文件里的同名键显示）。
    pub problem: Option<String>,
    /// 缩略图已经在缓存里（不用先显示占位小图）。
    pub thumb_cached: bool,
    /// 同一次拍摄的 RAW / JPEG（R13.9）：配对文件的 `path`；没有可靠配对时为空。
    pub pair: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CullFolderDto {
    /// 这次打开的代号；后续事件带着它。
    pub generation: u64,
    /// 打开的文件夹（相对选片根目录）。
    pub path: String,
    /// 打开的文件夹的完整路径（显示用）。
    pub full_path: String,
    pub entries: Vec<CullEntryDto>,
    /// `false` 表示还有内容在后台列，随 `cull-listing` 事件到达。
    pub complete: bool,
    /// 找不到对应照片的 `.xmp` 个数。
    pub orphan_sidecars: u64,
    /// 打不开的子文件夹。
    pub unreadable_dirs: Vec<String>,
    /// 在素材卡上（只能看，不能改）。
    pub on_card: bool,
}

/// `cull-listing` 事件。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CullListingEvent {
    pub generation: u64,
    /// `added`（后台续列）/ `changed`（磁盘变化）/ `info`（拍摄信息或问题原因）。
    pub kind: &'static str,
    pub added: Vec<CullEntryDto>,
    pub updated: Vec<CullEntryDto>,
    /// 删掉的文件的 `path`。
    pub removed: Vec<String>,
    /// `added` 时表示是否列完了；其它情况恒为 `true`。
    pub complete: bool,
    /// 配对关系变了时是整张对照表（`path → 配对文件的 path`，两个方向都有），界面整个
    /// 换掉；没变时为空。
    pub pairs: Option<std::collections::BTreeMap<String, String>>,
    /// 只在 `added` / `changed` 时有。
    pub orphan_sidecars: Option<u64>,
    pub unreadable_dirs: Option<Vec<String>>,
}

/// `cull-tree-changed` 事件：这些目录（相对选片根目录）里可能多了或少了文件夹。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CullTreeEvent {
    pub paths: Vec<String>,
}

/// `cull-closed` 事件：打开的文件夹被关掉了。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CullClosedEvent {
    pub generation: u64,
    /// `gone`（文件夹不在了）/ `root`（根目录换了或断开）/ `card`（要弹出或清这张卡）。
    pub reason: &'static str,
}

/// 记住的界面状态。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CullStateDto {
    pub folder: String,
    pub expanded: Vec<String>,
    pub include_sub: bool,
    pub view: String,
    pub sort: String,
    pub sort_desc: bool,
    pub thumb_size: u32,
    /// 保存时可以不给（按关着记）。
    #[serde(default)]
    pub info_panel: bool,
    #[serde(default)]
    pub filter_panel: bool,
}

/// 100% 查看用的图是从哪里来的（`full_source` 命令）。图本身用 `thumb` 协议取。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FullSourceDto {
    /// `original` / `embedded` / `paired_jpeg` / `wic` / `limited`。
    pub source: &'static str,
    /// 要在画面上说明的情况（语言文件里的键）。
    pub note_code: Option<&'static str>,
    /// 转正后的像素宽高。
    pub width: u32,
    pub height: u32,
    /// 用了同名 JPEG 时它的文件名。
    pub paired: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ThumbCacheDto {
    pub bytes: u64,
    pub files: u64,
    pub limit_mb: u64,
    /// 缓存所在的文件夹。
    pub path: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WriteLockDto {
    pub locked: bool,
    pub reason_code: Option<&'static str>,
    pub reason: Option<String>,
}

pub fn state_dto(s: &CullUiState) -> CullStateDto {
    CullStateDto {
        folder: s.folder.clone(),
        expanded: s.expanded.clone(),
        include_sub: s.include_sub,
        view: s.view.clone(),
        sort: s.sort.clone(),
        sort_desc: s.sort_desc,
        thumb_size: s.thumb_size,
        info_panel: s.info_panel,
        filter_panel: s.filter_panel,
    }
}

pub fn full_source_dto(image: &FullImage) -> FullSourceDto {
    FullSourceDto {
        source: image.kind.as_str(),
        note_code: image.kind.note_code(),
        width: image.width,
        height: image.height,
        paired: image.paired.clone(),
    }
}

/// 快门时间的常见写法。
fn exposure_text((num, den): (u32, u32)) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    if num < den {
        // 不是整分之一的（如 10/25）按最接近的整分之一写。
        let inverse = (f64::from(den) / f64::from(num)).round();
        if inverse >= 2.0 {
            return Some(format!("1/{inverse}"));
        }
    }
    let seconds = (f64::from(num) / f64::from(den) * 10.0).round() / 10.0;
    Some(format!("{seconds}"))
}

pub fn cache_dto(status: CacheStatus, path: String) -> ThumbCacheDto {
    ThumbCacheDto {
        bytes: status.bytes,
        files: status.files,
        limit_mb: status.limit / (1024 * 1024),
        path,
    }
}

/// 把拍摄时间换算到显示时区用的设置（一批事件取一次）。
pub struct TimeView {
    tz: DisplayTz,
    corrections: Vec<(String, i64)>,
}

impl TimeView {
    pub fn of(cfg: &Config) -> TimeView {
        TimeView {
            tz: DisplayTz::parse(cfg.display_timezone.as_deref()).unwrap_or_default(),
            corrections: cfg
                .camera_corrections
                .iter()
                .map(|c| (c.camera.clone(), c.minutes))
                .collect(),
        }
    }

    pub fn entry(&self, e: &Entry) -> CullEntryDto {
        let info = e.info.as_ref();
        let placed = info.and_then(|i| i.placed(self.tz, &self.corrections));
        let size = info.and_then(|i| {
            let (w, h) = (i.width?, i.height?);
            let swapped = i.orientation.is_some_and(|o| (5..=8).contains(&o));
            Some(if swapped { (h, w) } else { (w, h) })
        });
        let marks = info.map(|i| i.marks.clone()).unwrap_or_default();
        let label_color = marks.label.as_deref().and_then(label_color);
        CullEntryDto {
            id: e.id,
            path: e.rel.clone(),
            name: e.name.clone(),
            kind: e.kind.as_str(),
            size: e.size,
            mtime_ms: e.mtime_ns / 1_000_000,
            sidecars: e.sidecars.iter().map(|s| s.name.clone()).collect(),
            info_ready: info.is_some() || !e.is_media(),
            taken: placed.map(|p| p.local.format("%Y-%m-%d %H:%M:%S").to_string()),
            taken_ms: placed.map(|p| p.instant.and_utc().timestamp_millis()),
            camera: info.and_then(|i| i.model.clone()),
            width: size.map(|s| s.0),
            height: size.map(|s| s.1),
            shape: size.map(|(w, h)| match w.cmp(&h) {
                std::cmp::Ordering::Greater => "landscape",
                std::cmp::Ordering::Less => "portrait",
                std::cmp::Ordering::Equal => "square",
            }),
            lens: info.and_then(|i| i.lens.clone()),
            focal_length: info.and_then(|i| i.focal_length).filter(|v| *v > 0.0),
            f_number: info.and_then(|i| i.f_number).filter(|v| *v > 0.0),
            exposure: info.and_then(|i| i.exposure).and_then(exposure_text),
            iso: info.and_then(|i| i.iso).filter(|v| *v > 0),
            rating: marks.rating,
            rejected: marks.rejected,
            label: marks.label,
            label_color,
            duration_ms: info.and_then(|i| i.duration_ms),
            problem: e.problem.clone(),
            thumb_cached: e.thumb_cached,
            pair: None,
        }
    }

    pub fn entries(&self, list: &[Entry]) -> Vec<CullEntryDto> {
        list.iter().map(|e| self.entry(e)).collect()
    }

    /// 打开着的文件夹里的变化 → `cull-listing`。其它事件返回 `None`。
    pub fn listing_event(&self, event: &BrowseEvent) -> Option<CullListingEvent> {
        let summary = |s: &ListSummary| (Some(s.orphan_sidecars), Some(s.unreadable_dirs.clone()));
        let mut out = CullListingEvent {
            generation: 0,
            kind: "info",
            added: Vec::new(),
            updated: Vec::new(),
            removed: Vec::new(),
            complete: true,
            pairs: None,
            orphan_sidecars: None,
            unreadable_dirs: None,
        };
        match event {
            BrowseEvent::Added {
                generation,
                entries,
                complete,
                summary: s,
            } => {
                out.generation = *generation;
                out.kind = "added";
                out.added = self.entries(entries);
                out.complete = *complete;
                (out.orphan_sidecars, out.unreadable_dirs) = summary(s);
            }
            BrowseEvent::Changed {
                generation,
                added,
                updated,
                removed,
                summary: s,
            } => {
                out.generation = *generation;
                out.kind = "changed";
                out.added = self.entries(added);
                out.updated = self.entries(updated);
                out.removed = removed.clone();
                (out.orphan_sidecars, out.unreadable_dirs) = summary(s);
            }
            BrowseEvent::Info {
                generation,
                entries,
            } => {
                out.generation = *generation;
                out.updated = self.entries(entries);
            }
            BrowseEvent::Tree { .. } | BrowseEvent::Gone { .. } => return None,
        }
        Some(out)
    }
}
