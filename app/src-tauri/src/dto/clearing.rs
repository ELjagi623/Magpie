//! 拷贝范围、完整核实和整卡清卡的接口结构（第二轮 P5）。字段含义见 docs/ui-contract.md。

use std::collections::BTreeSet;

use cardcopy_core::clear::{Breakdown, ClearPlan, Count, code};
use cardcopy_core::i18n::tr;
use cardcopy_core::naming;
use cardcopy_core::selection::CopyScope;
use cardcopy_core::t;
use cardcopy_core::verify::VerifyFailure;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// `start_copy`、`get_grouping` 等的拷贝范围参数。
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ScopeInput {
    /// `new_only` / `all`。
    pub mode: String,
    #[serde(default)]
    pub include_suspect: bool,
    #[serde(default)]
    pub include_culled: bool,
    #[serde(default)]
    pub include_copied_before: bool,
    /// 只拷这些拍摄日期（`YYYY-MM-DD`，见 `GroupingViewDto.days`）；`null` 为全部日期。
    /// 和 `mode` 叠加生效。
    #[serde(default)]
    pub dates: Option<Vec<String>>,
    /// 用户看到的分类结果版本号；开始拷贝时只拷新素材必须带，对不上就拒绝。
    #[serde(default)]
    pub revision: Option<u64>,
}

impl ScopeInput {
    pub fn scope(&self) -> Result<CopyScope, String> {
        match self.mode.as_str() {
            "all" => Ok(CopyScope::All),
            "new_only" => Ok(CopyScope::NewOnly {
                include_suspect: self.include_suspect,
                include_culled: self.include_culled,
                include_copied_before: self.include_copied_before,
            }),
            other => Err(t!("copy.scope.unknown", mode = other)),
        }
    }

    /// 选了哪几天；没限制日期为 `None`。
    pub fn days(&self) -> Result<Option<BTreeSet<NaiveDate>>, String> {
        self.dates
            .as_ref()
            .map(|dates| {
                dates
                    .iter()
                    .map(|d| naming::parse_date(d).map_err(|e| e.to_string()))
                    .collect()
            })
            .transpose()
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct CountDto {
    pub files: usize,
    pub bytes: u64,
}

fn count(c: Count) -> CountDto {
    CountDto {
        files: c.files,
        bytes: c.bytes,
    }
}

/// 不清除的素材按原因分的一类。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KeptDto {
    /// 与 `UnconfirmedDto.kind` 相同。
    pub kind: &'static str,
    pub reason: String,
    pub files: usize,
    pub bytes: u64,
}

/// 清卡确认框的各类数量（R7.5）。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClearBreakdownDto {
    /// 本次会清除的素材。
    pub clear: CountDto,
    /// 其中本次插卡里拷贝并校验过的。
    pub copied: CountDto,
    /// 其中之前备份、本次完整核实过的。
    pub verified: CountDto,
    /// 卡上「选片里删掉的」。
    pub culled: CountDto,
    pub culled_included: bool,
    /// 单独确认时必须显示的说明和它的稳定代码。
    pub culled_note_code: &'static str,
    pub culled_note: String,
    /// 没有确认备份的，按原因：删除模式保留，格式化一并清掉。
    pub kept: Vec<KeptDto>,
    /// 格式化会清掉、但没有确认备份的素材合计；大于 0 时要用户勾选确认。删除模式为 0。
    pub unbacked: CountDto,
    /// 本次确认过、卡上找不到的。
    pub missing: usize,
    /// 相机管理文件。
    pub management: CountDto,
}

pub fn breakdown_dto(b: &Breakdown) -> ClearBreakdownDto {
    ClearBreakdownDto {
        clear: count(b.clear),
        copied: count(b.copied),
        verified: count(b.verified),
        culled: count(b.culled),
        culled_included: b.culled_included,
        culled_note_code: code::CULLED_NOTE,
        culled_note: tr(code::CULLED_NOTE, &[]),
        kept: b
            .kept
            .iter()
            .map(|(kind, c)| KeptDto {
                kind: kind.code(),
                reason: kind.describe(),
                files: c.files,
                bytes: c.bytes,
            })
            .collect(),
        unbacked: count(b.unbacked),
        missing: b.missing,
        management: count(b.management),
    }
}

/// 确认框打开时还能做多少核实。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClearVerifyDto {
    /// 素材信息和备份对比已经读完，可以开始核实。
    pub ready: bool,
    /// 还没试过的、可以核实的文件。大于 0 时确认框应自动开始核实。
    pub pending_files: usize,
    pub pending_bytes: u64,
    /// 试过没通过、可以手动重试的文件数。
    pub retry_files: usize,
}

/// 用户在确认框里看到的数量，开始清卡时原样带回。
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct ClearExpectation {
    pub clear_files: usize,
    pub clear_bytes: u64,
    pub copied_files: usize,
    pub verified_files: usize,
    /// 勾选了才非 0。
    pub culled_files: usize,
    /// 格式化会清掉、但没有确认备份的（`breakdown.unbacked`）。
    pub unbacked_files: usize,
    pub unbacked_bytes: u64,
}

impl ClearExpectation {
    pub fn of(plan: &ClearPlan) -> Self {
        let b = &plan.breakdown;
        ClearExpectation {
            clear_files: b.clear.files,
            clear_bytes: b.clear.bytes,
            copied_files: b.copied.files,
            verified_files: b.verified.files,
            culled_files: if b.culled_included { b.culled.files } else { 0 },
            unbacked_files: b.unbacked.files,
            unbacked_bytes: b.unbacked.bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VerifyFailureDto {
    pub source: String,
    pub reason_code: &'static str,
    pub reason: String,
    /// 有关的本地路径或系统错误。
    pub detail: Option<String>,
}

pub fn verify_failure_dto(f: &VerifyFailure) -> VerifyFailureDto {
    VerifyFailureDto {
        source: f.rel.clone(),
        reason_code: f.code,
        reason: tr(f.code, &[]),
        detail: f.detail.clone(),
    }
}

/// 一张卡这次插卡里最近一次完整核实任务。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VerifyDto {
    pub card_key: String,
    /// `none` / `running` / `done` / `cancelled` / `failed`。
    pub status: &'static str,
    pub error: Option<String>,
    pub files_done: usize,
    pub files_total: usize,
    /// 卡和本地两侧合计。
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: String,
    /// 这次通过的文件数。
    pub confirmed: usize,
    pub failed: Vec<VerifyFailureDto>,
    /// 实际从卡上、从本地读到的字节数。
    pub card_bytes_read: u64,
    pub local_bytes_read: u64,
}

impl VerifyDto {
    pub fn none(card_key: &str) -> Self {
        VerifyDto {
            card_key: card_key.to_string(),
            status: "none",
            error: None,
            files_done: 0,
            files_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            current_file: String::new(),
            confirmed: 0,
            failed: Vec::new(),
            card_bytes_read: 0,
            local_bytes_read: 0,
        }
    }
}
