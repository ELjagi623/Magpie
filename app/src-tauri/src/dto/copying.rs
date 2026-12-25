//! 拷贝进行中的概况、取消确认和取消结果的接口结构。字段含义见 docs/ui-contract.md。

use cardcopy_core::discard::{DiscardReport, reason_text};
use serde::Serialize;

use super::ImportEventDto;

/// 正在进行的拷贝。`import-event` 的 `started` 带它；界面重新加载时从 `InitDto.copy` 拿。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CopyJobDto {
    pub card_key: String,
    pub card_root: String,
    pub card_label: String,
    /// 拷到哪些文件夹，各有多少。
    pub targets: Vec<CopyTargetDto>,
    pub files: usize,
    pub bytes: u64,
    pub paused: bool,
    /// 用户已经确认取消，正在停下或删除。
    pub cancelling: bool,
    pub failed_files: usize,
    /// 最近一个 `phase` 事件的阶段。
    pub phase: Option<&'static str>,
    /// 最近一个 `progress` 事件。
    pub progress: Option<Box<ImportEventDto>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CopyTargetDto {
    pub path: String,
    pub files: usize,
    pub bytes: u64,
}

/// 取消的话会从电脑上删掉多少。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CancelPreviewDto {
    pub files: usize,
    pub bytes: u64,
    /// 其中有多少个是同一个任务上次中断前拷的。
    pub earlier_files: usize,
}

/// 取消并删除的结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DiscardDto {
    pub deleted_files: usize,
    pub deleted_bytes: u64,
    /// 已经不在了、不用删的。
    pub already_gone: usize,
    pub removed_folders: usize,
    /// 没有删的文件和原因。
    pub kept: Vec<KeptCopyDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KeptCopyDto {
    pub path: String,
    /// 卡上相对路径；半截临时文件为空串。
    pub source: String,
    pub size: u64,
    /// `discard.kept.*`。
    pub code: &'static str,
    pub reason: String,
}

pub fn discard_dto(r: &DiscardReport) -> DiscardDto {
    DiscardDto {
        deleted_files: r.deleted_files,
        deleted_bytes: r.deleted_bytes,
        already_gone: r.already_gone,
        removed_folders: r.removed_folders,
        kept: r
            .kept
            .iter()
            .map(|k| KeptCopyDto {
                path: k.path.display().to_string(),
                source: k.source.clone(),
                size: k.size,
                code: k.code,
                reason: reason_text(k.code, k.detail.as_deref()),
            })
            .collect(),
    }
}
