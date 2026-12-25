//! 拷贝计划：先扫描、分类，再决定每个文件拷到哪个目标文件夹。
//!
//! 一个任务可以写多个项目文件夹（第二轮 P3 的分组用它）；单文件夹拷贝就是只有一个目标的计划。
//! 计划只描述「想拷什么、基础文件名是什么」，重名时用哪个后缀由拷贝引擎
//! （[`crate::import`]）按「一套文件同一个后缀」决定。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use cardcopy_platform::Platform;

use crate::card::{Card, human_bytes};
use crate::import::{ImportOptions, check_same_card};
use crate::scan::{
    Category, ExcludeCategory, ExcludedItem, ScanResult, ScanRules, SourceFile, dest_rel,
    exclude_code, scan_card, shot_stem,
};
use crate::{CoreError, Result};

/// 怎么处理「不认识的文件」。默认全部拷贝：宁可多拷不漏拷。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UnknownPolicy {
    #[default]
    Copy,
    /// 本次不拷。`reviewed` 是用户做决定时看到的清单（相对路径）：不在清单里的文件照常拷贝，
    /// 避免用户没看到的文件被跳过。`None` 表示跳过全部（命令行，清单在拷贝前打印出来）。
    Skip { reviewed: Option<HashSet<String>> },
}

impl UnknownPolicy {
    pub(crate) fn skips(&self, rel: &str) -> bool {
        match self {
            UnknownPolicy::Copy => false,
            UnknownPolicy::Skip { reviewed } => {
                reviewed.as_ref().is_none_or(|seen| seen.contains(rel))
            }
        }
    }
}

/// 「同一次拍摄」的键：卡上所在目录 + 主文件名（小写）。见 [`shot_stem`]。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShotKey {
    pub dir: String,
    pub stem: String,
}

impl ShotKey {
    pub fn of(src_rel: &str) -> Self {
        let (dir, name) = src_rel.rsplit_once('/').unwrap_or(("", src_rel));
        ShotKey {
            dir: dir.to_lowercase(),
            stem: shot_stem(name).to_lowercase(),
        }
    }
}

/// 一个要拷的文件去哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assign {
    /// [`CopyPlan::targets`] 的下标。
    Target(usize),
    /// 用户让它本次不拷（分组时设为「本次不拷」）。记进 [`CopyPlan::excluded`]；清卡时按
    /// 素材对待（卡上有、清单里没有 → 阻止格式化）。
    Skip,
    /// 不在这次的拷贝范围里（见 [`crate::selection`]），附原因的稳定代码。
    OutOfScope(&'static str),
}

/// 计划里的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyItem {
    pub src: SourceFile,
    /// [`CopyPlan::targets`] 的下标。
    pub target: usize,
    /// 不加后缀时相对目标文件夹的路径。
    pub dest_rel: String,
    pub shot: ShotKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPlan {
    /// 目标项目文件夹（须在执行前创建好）。
    pub targets: Vec<PathBuf>,
    pub items: Vec<CopyItem>,
    /// 本次不拷贝的项及原因。
    pub excluded: Vec<ExcludedItem>,
    /// 分类时用的规则（清卡前重新扫描时复用）。
    pub rules: ScanRules,
    /// 每个目标里都要建的子文件夹，没有文件进去的也建（见 [`crate::structure`]）。
    pub folders: Vec<String>,
    /// 目标路径按项目文件夹结构定过，不是 [`ImportOptions::layout`] 的布局。
    pub custom_structure: bool,
}

impl CopyPlan {
    pub fn total_bytes(&self) -> u64 {
        self.items.iter().map(|i| i.src.size).sum()
    }
}

/// 扫描结果加上本次分类用的规则。
#[derive(Debug, Clone)]
pub struct CardScan {
    pub result: ScanResult,
    pub rules: ScanRules,
}

/// 扫描一张卡（只读）。读不全文件列表时，先判断是不是卡被拔了 / 换了，给出更准确的原因。
pub fn scan_for_copy(card: &Card, base: &ScanRules, platform: &dyn Platform) -> Result<CardScan> {
    check_same_card(card, platform)?;
    let rules = base.resolved_for(card);
    let result = scan_card(&card.root, &rules)
        .map_err(|e| check_same_card(card, platform).err().unwrap_or(e))?;
    tracing::info!(
        "{}",
        crate::t!(
            "scan.log.done",
            copy = result.copyable_count(),
            size = human_bytes(result.copyable_bytes()),
            management = result.files.len() - result.copyable_count(),
            system = result.system.len(),
            unknown = result.unknown().count(),
        )
    );
    Ok(CardScan { result, rules })
}

impl CardScan {
    /// 生成拷贝计划。`assign` 决定每个要拷的文件进哪个目标文件夹，或本次不拷。
    pub fn into_plan(
        self,
        targets: Vec<PathBuf>,
        opts: &ImportOptions,
        mut assign: impl FnMut(&SourceFile) -> Assign,
    ) -> Result<CopyPlan> {
        if targets.is_empty() {
            return Err(CoreError::InvalidPlan(crate::t!("plan.no_target")));
        }
        let mut excluded = self.result.always_excluded();
        let mut items = Vec::new();
        for file in self.result.files {
            match file.category {
                Category::Management(_) => continue,
                Category::Unknown if opts.unknown_policy.skips(&file.rel) => {
                    excluded.push(ExcludedItem {
                        rel: file.rel,
                        category: ExcludeCategory::UnknownSkipped,
                        reason_code: exclude_code::USER_SKIPPED,
                        size: file.size,
                    });
                    continue;
                }
                Category::Unknown if opts.unknown_policy != UnknownPolicy::Copy => {
                    tracing::warn!(
                        "{}",
                        crate::t!("plan.log.unreviewed_copied", file = file.rel)
                    );
                }
                Category::Unknown | Category::Media => {}
            }
            let target = match assign(&file) {
                Assign::Target(target) => target,
                Assign::OutOfScope(reason_code) => {
                    excluded.push(ExcludedItem {
                        rel: file.rel,
                        category: ExcludeCategory::OutOfScope,
                        reason_code,
                        size: file.size,
                    });
                    continue;
                }
                Assign::Skip => {
                    excluded.push(ExcludedItem {
                        rel: file.rel,
                        category: ExcludeCategory::GroupSkipped,
                        reason_code: exclude_code::GROUP_SKIPPED,
                        size: file.size,
                    });
                    continue;
                }
            };
            if target >= targets.len() {
                return Err(CoreError::InvalidPlan(crate::t!(
                    "plan.bad_target",
                    file = file.rel,
                )));
            }
            items.push(CopyItem {
                target,
                dest_rel: dest_rel(&file.rel, opts.layout),
                shot: ShotKey::of(&file.rel),
                src: file,
            });
        }
        excluded.sort_by(|a, b| a.rel.cmp(&b.rel));
        Ok(CopyPlan {
            targets,
            items,
            excluded,
            rules: self.rules,
            folders: Vec::new(),
            custom_structure: false,
        })
    }
}

/// 整张卡拷进一个项目文件夹的计划。
pub fn plan_single(
    card: &Card,
    project_dir: &Path,
    opts: &ImportOptions,
    platform: &dyn Platform,
) -> Result<CopyPlan> {
    scan_for_copy(card, &opts.rules, platform)?.into_plan(
        vec![project_dir.to_path_buf()],
        opts,
        |_| Assign::Target(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shot_keys_group_same_dir_same_stem() {
        assert_eq!(
            ShotKey::of("DCIM/100A/DSC1.JPG"),
            ShotKey::of("dcim/100a/dsc1.raf")
        );
        assert_ne!(
            ShotKey::of("DCIM/100A/DSC1.JPG"),
            ShotKey::of("DCIM/101A/DSC1.JPG")
        );
        assert_ne!(
            ShotKey::of("DCIM/100A/DSC1.JPG"),
            ShotKey::of("DCIM/100A/DSC10.JPG")
        );
        assert_eq!(ShotKey::of("README.TXT").dir, "");
    }

    #[test]
    fn skip_policy_only_skips_what_the_user_has_seen() {
        let seen = UnknownPolicy::Skip {
            reviewed: Some(["a.txt".to_string()].into()),
        };
        assert!(seen.skips("a.txt"));
        assert!(!seen.skips("b.txt"), "没看到过的文件照常拷贝");
        assert!(UnknownPolicy::Skip { reviewed: None }.skips("b.txt"));
        assert!(!UnknownPolicy::Copy.skips("a.txt"));
    }
}
