//! 标记同步（第二轮 P10，R13）：把一边（默认 JPEG）的星级、颜色标签和拒绝标记复制给同一次
//! 拍摄的另一边（默认 RAW）。这里只算「要改什么」；**写入一律走
//! [`crate::tagging::Tagger`]**（界面里排进打标队列，整次同步是一步撤销）。
//!
//! # 不变量
//!
//! - 只在 [`crate::pairing`] 认定的配对之间同步，没配上的列出原因，不猜。
//! - 目标上已经有**不同**的值是冲突，默认不覆盖（R13.6）。
//! - 只复制来源**有**的项：来源没打星就不动目标的星级，没有标签就不动目标的标签。来源
//!   什么标记都没有时整个跳过。
//! - 预览用的标记是刚从磁盘读的（[`collect`] 或调用方现读），不用缓存里的旧值。

use std::path::{Path, PathBuf};

use crate::browse::{self, Entry, MediaSummary};
use crate::marks::Marks;
use crate::media::MediaKind;
use crate::pairing::{self, Candidate, Pairing};
use crate::xmp::{Change, MarkEdit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    JpegToRaw,
    RawToJpeg,
}

impl Direction {
    pub fn parse(text: &str) -> Option<Direction> {
        match text {
            "jpeg_to_raw" => Some(Direction::JpegToRaw),
            "raw_to_jpeg" => Some(Direction::RawToJpeg),
            _ => None,
        }
    }

    pub fn source_kind(self) -> MediaKind {
        match self {
            Direction::JpegToRaw => MediaKind::Jpeg,
            Direction::RawToJpeg => MediaKind::Raw,
        }
    }
}

/// 参与同步的一个文件。
#[derive(Debug, Clone)]
pub struct SyncFile {
    pub path: PathBuf,
    /// 相对打开的文件夹，`/` 分隔。
    pub rel: String,
    pub name: String,
    pub kind: MediaKind,
    pub size: u64,
    /// 刚从磁盘读的拍摄信息和标记。
    pub info: Option<MediaSummary>,
    pub problem: Option<String>,
}

impl SyncFile {
    fn candidate(&self) -> Candidate<'_> {
        Candidate {
            rel: &self.rel,
            kind: self.kind,
            size: self.size,
            info: self.info.as_ref(),
            problem: self.problem.as_deref(),
        }
    }

    pub fn marks(&self) -> Marks {
        self.info
            .as_ref()
            .map(|i| i.marks.clone())
            .unwrap_or_default()
    }

    /// 按列表里的一项和它的完整路径建一个，拍摄信息和标记现读。
    pub fn read(entry: &Entry, path: PathBuf) -> SyncFile {
        let (summary, problem, complete) = browse::read_summary(&path, &entry.sidecars);
        SyncFile {
            path,
            rel: entry.rel.clone(),
            name: entry.name.clone(),
            kind: entry.kind,
            size: entry.size,
            // 有内容没读出来（比如 sidecar 正被占着）时不能拿它的标记做判断。
            info: complete.then_some(summary),
            problem: entry
                .problem
                .clone()
                .or(problem.map(str::to_string))
                .or_else(|| (!complete).then(|| browse::problem::UNREADABLE.to_string())),
        }
    }
}

/// 列出 `folder` 里的 JPEG 和 RAW 并读出拍摄信息和标记。读不了的子文件夹跳过。
pub fn collect(folder: &Path, include_sub: bool) -> std::io::Result<Vec<SyncFile>> {
    let entries = browse::list_media(folder, include_sub)?;
    Ok(entries
        .iter()
        .filter(|e| matches!(e.kind, MediaKind::Jpeg | MediaKind::Raw))
        .map(|e| SyncFile::read(e, crate::scan::join_rel(folder, &e.rel)))
        .collect())
}

/// 一对要处理的文件；`source`、`target` 是 `files` 里的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncItem {
    pub source: usize,
    pub target: usize,
    /// 要对目标做的修改。
    pub change: MarkEdit,
    pub source_marks: Marks,
    pub target_marks: Marks,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncPlan {
    /// 目标缺这些标记，直接同步。
    pub will_sync: Vec<SyncItem>,
    /// 目标已有不同的值：默认不动，用户选了覆盖才同步。
    pub conflicts: Vec<SyncItem>,
    /// 来源有标记但没配上对：`(来源位置, 原因代码)`。
    pub unpaired: Vec<(usize, &'static str)>,
    /// 来源没有任何标记，跳过。
    pub no_marks: Vec<usize>,
    /// 目标已经是这样，不用写。
    pub same: Vec<usize>,
}

fn rating_text(marks: &Marks) -> Option<String> {
    if marks.rejected {
        Some("-1".to_string())
    } else {
        marks.rating.map(|r| r.to_string())
    }
}

/// 把来源的标记复制过去要做的修改；来源没有任何标记时为 `None`。
fn change_for(source: &Marks) -> Option<MarkEdit> {
    let set = |v: Option<String>| v.map_or(Change::Keep, Change::Set);
    let change = MarkEdit {
        rating: set(rating_text(source)),
        label: set(source.label.clone()),
    };
    (change != MarkEdit::default()).then_some(change)
}

/// 算同步计划。`sources` 是范围里的文件在 `files` 里的位置（类型不是来源方向的忽略）；
/// 配对在整个 `files` 里找，范围外（比如被筛选藏起来的）配对文件也能找到。
pub fn plan(files: &[SyncFile], sources: &[usize], direction: Direction) -> SyncPlan {
    let candidates: Vec<Candidate<'_>> = files.iter().map(SyncFile::candidate).collect();
    let pairs = pairing::pair(&candidates);
    let mut out = SyncPlan::default();
    for &i in sources {
        let file = &files[i];
        if file.kind != direction.source_kind() {
            continue;
        }
        // 来源读不出来时不能说它「没有标记」。
        if file.info.is_none() {
            out.unpaired.push((i, pairing::reason::UNREADABLE));
            continue;
        }
        let source_marks = file.marks();
        let Some(change) = change_for(&source_marks) else {
            out.no_marks.push(i);
            continue;
        };
        let target = match pairs[i] {
            Some(Pairing::With(j)) => j,
            Some(Pairing::Unpaired(why)) => {
                out.unpaired.push((i, why));
                continue;
            }
            None => continue,
        };
        let target_marks = files[target].marks();
        let (want_rating, have_rating) = (rating_text(&source_marks), rating_text(&target_marks));
        let rating_differs = want_rating.is_some() && have_rating != want_rating;
        let label_differs =
            source_marks.label.is_some() && target_marks.label != source_marks.label;
        if !rating_differs && !label_differs {
            out.same.push(i);
            continue;
        }
        let clash = (rating_differs && have_rating.is_some())
            || (label_differs && target_marks.label.is_some());
        let item = SyncItem {
            source: i,
            target,
            change,
            source_marks,
            target_marks,
        };
        if clash {
            out.conflicts.push(item);
        } else {
            out.will_sync.push(item);
        }
    }
    out
}
