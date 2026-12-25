//! 标记同步（第二轮 P10，R13）给界面的数据。

use serde::{Deserialize, Serialize};

use super::marks::MarkValueDto;

/// 同步哪些文件（`preview_sync` / `apply_sync` 的参数）。
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SyncRequestInput {
    /// `jpeg_to_raw` / `raw_to_jpeg`。
    pub direction: String,
    /// `selected`（选中的）/ `filtered`（当前筛选结果）/ `folder`（当前文件夹）。
    /// 前两种的文件由 `ids` 给出。
    pub scope: String,
    #[serde(default)]
    pub ids: Vec<u64>,
    /// `folder` 范围时是否含子文件夹。
    #[serde(default)]
    pub include_sub: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SyncPairDto {
    /// 相对打开的文件夹。
    pub source: String,
    pub target: String,
    pub source_marks: MarkValueDto,
    /// 目标现在的标记。
    pub target_marks: MarkValueDto,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SyncSkipDto {
    pub path: String,
    pub code: &'static str,
    pub message: String,
}

/// 同步前的预览（R13.5）。只读。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SyncPreviewDto {
    /// 预览内容的指纹：执行时现算的结果不一样就拒绝。
    pub token: String,
    pub will_sync: Vec<SyncPairDto>,
    /// 目标已有不同标记：默认不覆盖。
    pub conflicts: Vec<SyncPairDto>,
    /// 来源有标记但没配上对。
    pub unpaired: Vec<SyncSkipDto>,
    /// 配上了但目标现在不能改（写保护）。
    pub locked: Vec<SyncSkipDto>,
    /// 来源没有任何标记、跳过的个数。
    pub no_marks: usize,
    /// 目标已经一样的个数。
    pub same: usize,
}
