//! 拷贝范围（第二轮 P5，R3.3 / R3.8 / R3.10）：只拷新素材，还是全部拷贝；以及只拷某几个
//! 拍摄日期的素材（两者叠加，都满足才拷）。
//!
//! # 不变量
//!
//! - 范围只决定**拷什么**，来源是分类结果（[`crate::classify`]）。分类拿不准时给的是
//!   「新素材」，所以出错的方向是多拷。
//! - 一个卡上文件只有在**还是分类时看到的那个样子**（路径、大小、修改时间都一致）时才会
//!   被排除在外；之后新增的、改过的一律照常拷贝。
//! - 按日期选时以**一套文件**（[`Grouping::shot_day`]）为单位，RAW+JPG 不会被拆开。
//! - 被范围排除的文件**不因此变得可清除**：能不能清卡只看 [`crate::clear`]。

use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

use chrono::NaiveDate;

use crate::classify::{Category, Classification};
use crate::grouping::{AnalyzedFile, Grouping};
use crate::plan::{CardScan, UnknownPolicy};
use crate::scan::{self, SourceFile, exclude_code};
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CopyScope {
    #[default]
    All,
    /// 只拷新素材。疑似、「选片里删过的」和「以前拷过、现在找不到的」默认不拷，用户可以
    /// 分别加进来。
    NewOnly {
        include_suspect: bool,
        include_culled: bool,
        include_copied_before: bool,
    },
}

impl CopyScope {
    /// 这一类要不要排除；排除时返回原因的稳定代码。
    pub fn excludes(self, category: Category) -> Option<&'static str> {
        let CopyScope::NewOnly {
            include_suspect,
            include_culled,
            include_copied_before,
        } = self
        else {
            return None;
        };
        match category {
            Category::New => None,
            Category::BackedUp => Some(exclude_code::SCOPE_BACKED_UP),
            Category::SuspectUnverified => {
                (!include_suspect).then_some(exclude_code::SCOPE_SUSPECT_UNVERIFIED)
            }
            Category::SuspectDiffers => {
                (!include_suspect).then_some(exclude_code::SCOPE_SUSPECT_DIFFERS)
            }
            Category::Culled => (!include_culled).then_some(exclude_code::SCOPE_CULLED),
            Category::CopiedBefore => {
                (!include_copied_before).then_some(exclude_code::SCOPE_COPIED_BEFORE)
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Excluded {
    size: u64,
    modified: SystemTime,
    reason: &'static str,
}

/// 这次拷贝不在范围里的文件。
#[derive(Debug, Clone, Default)]
pub struct Selection {
    excluded: HashMap<String, Excluded>,
    /// 用户只选了部分拍摄日期。
    by_day: bool,
}

impl Selection {
    /// 全部拷贝。
    pub fn all() -> Selection {
        Selection::default()
    }

    /// `files` 是分类时用的分析结果。
    pub fn new(
        classification: &Classification,
        files: &[AnalyzedFile],
        scope: CopyScope,
    ) -> Selection {
        let analyzed: HashMap<&str, &AnalyzedFile> =
            files.iter().map(|f| (f.rel.as_str(), f)).collect();
        Selection {
            excluded: classification
                .files
                .iter()
                .filter_map(|class| {
                    let reason = scope.excludes(class.category)?;
                    let file = analyzed.get(class.rel.as_str())?;
                    Some((
                        class.rel.clone(),
                        Excluded {
                            size: file.size,
                            modified: file.modified,
                            reason,
                        },
                    ))
                })
                .collect(),
            by_day: false,
        }
    }

    /// 再加一个条件：只要这几个拍摄日期的。已经因为别的原因排除的保留原来的原因。
    pub fn only_days(mut self, grouping: &Grouping, days: &BTreeSet<NaiveDate>) -> Selection {
        self.by_day = true;
        for shot in 0..grouping.shots().len() {
            if days.contains(&grouping.shot_day(shot)) {
                continue;
            }
            for &f in &grouping.shots()[shot].files {
                let file = &grouping.files()[f];
                self.excluded
                    .entry(file.rel.clone())
                    .or_insert_with(|| Excluded {
                        size: file.size,
                        modified: file.modified,
                        reason: exclude_code::SCOPE_DATE,
                    });
            }
        }
        self
    }

    /// 范围外时返回原因代码。
    pub fn reason(&self, rel: &str, size: u64, modified: SystemTime) -> Option<&'static str> {
        self.excluded
            .get(rel)
            .filter(|x| x.size == size && x.modified == modified)
            .map(|x| x.reason)
    }

    pub fn excludes_source(&self, file: &SourceFile) -> Option<&'static str> {
        self.reason(&file.rel, file.size, file.modified)
    }

    pub fn excludes_analyzed(&self, file: &AnalyzedFile) -> bool {
        self.reason(&file.rel, file.size, file.modified).is_some()
    }

    /// 范围里一个要拷的都没有时返回 [`CoreError::NoNewFiles`]。**要在创建任何文件夹之前
    /// 调用**（R3.8）。卡上本来就没有可拷的文件时不在这里报。
    pub fn require_any(&self, scan: &CardScan, unknown: &UnknownPolicy) -> Result<()> {
        let mut out_of_scope = false;
        for file in &scan.result.files {
            if matches!(file.category, scan::Category::Management(_))
                || (file.category == scan::Category::Unknown && unknown.skips(&file.rel))
            {
                continue;
            }
            if self.excludes_source(file).is_none() {
                return Ok(());
            }
            out_of_scope = true;
        }
        if out_of_scope {
            let message = crate::t!(if self.by_day {
                "copy.no_files_on_days"
            } else {
                "copy.no_new_files"
            });
            tracing::info!("{message}");
            return Err(CoreError::NoNewFiles(message));
        }
        Ok(())
    }
}
