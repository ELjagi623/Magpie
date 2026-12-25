//! 清卡：安全检查（护栏）、删除卡内素材文件、快速格式化。
//!
//! 护栏（全部满足才允许，见需求 4.5 与第二轮 R6 / R7）：
//! 1. 删除模式：本次插卡里最近一次拷贝任务（如果有）跑完且校验 100% 通过；
//! 2. 盘符上仍是同一张卡（序列号、卷标、文件系统、容量一致），执行前再查一次；
//! 3. 不是系统盘、不含页面文件、不是目标文件夹所在盘，也不是网络盘 / 光驱 / 内存盘；
//! 4. 系统报告为可移动介质，或总线为 SD / MMC；显示为「本地磁盘」的卷只有在用户手动登记过
//!    这张卡后才允许，且需要额外确认；弱身份卡走到这条路径一律拒绝；
//! 5. 虚拟卡（文件夹）只能删除素材文件，不能格式化；位于系统盘上的文件夹不允许清除。
//!
//! # 快速格式化：备份状态只提示，不阻止（用户决定，R7.2）
//!
//! 没有拷贝、没核实、拷贝失败或没跑完、副本已不在等**备份状态**不阻止格式化：全部计入
//! [`Breakdown::unbacked`]，确认框写清数量，用户明确勾选（[`ClearPlan::acknowledge_unbacked`]）
//! 后才能执行，没勾选时 [`quick_format`] 拒绝。会格式化错对象或做不到的情况（上面第 2–5 条、
//! 会话、存储位置在卡上、弱身份内容不符）仍然阻止，勾选也不放行。
//!
//! # 哪些文件可以清除（第二轮 P5）
//!
//! 定义和不变量见 [`basis`]：只有**本次插卡里实际读出卡和本地两侧完整内容、哈希一致**的
//! 文件（拷贝并校验，或完整核实），加上用户为这次清卡单独勾选的「选片里删掉的」。
//! 「已备份」的分类显示、拷贝记录、快速指纹单独都不能放行。「选片里删掉的」电脑上已经
//! 没有副本，只有删除记录带着拷贝时校验过的完整哈希、卡指纹和会话号、并对得上一条拷贝
//! 记录时才在可选范围（[`crate::records::RecordSet::culled_proof`]）。判断按**整张卡**做：
//! - 删除模式只删可清除的，其余原样保留并列出；
//! - 快速格式化把其余的（含「选片里删掉的」）都算作没有确认备份，提示数量。
//!
//! # 「清的就是刚才确认过的那张卡、那批内容」的不变量
//!
//! 只凭序列号和卷标认不出卡（两张卡可以都是 `0000-0000`），所以另外要求：
//! - **同一次插卡**：清卡依据所属的卡会话没有结束（没拔过卡、没换过介质），且介质变化计数
//!   与当时一致。生成计划、执行前、删除每个文件前都检查。
//! - **整卡核对**：生成计划和执行前各重新扫描一次卡（拷贝、核实时和现在的分类规则取更严的，
//!   见 [`ScanRules`]；相机管理文件和系统项不参与核对，用户选择不拷的不认识文件按素材
//!   对待），按路径、大小、修改时间比对。快速格式化要求和用户确认时的整卡清单完全一致，
//!   不一致就要求重新确认。
//! - **本地副本还在**：执行前（删除模式是删每个文件之前）再确认至少一份本地副本仍然存在、
//!   和确认时一样、且不是卡上的东西；否则格式化要求重新确认（没有备份的数量变了），删除
//!   模式跳过该文件并列出。
//! - **选片删掉的**：删除模式删每个这样的文件之前把卡上文件**完整读出来**，哈希和删除记录
//!   里拷贝时校验过的一致才清（快速指纹只读首尾，单独不能放行）。
//! - **弱身份抽样核对**：执行前从已确认的清单里挑最多 [`SAMPLE_MAX_FILES`] 个文件重新读卡
//!   算哈希，任何一个不同就拒绝（介质变化计数读不到、元数据又恰好相同时的最后一道防线）。
//!   强身份卡不做抽样；没有确认过任何文件时没有可抽的，靠会话和整卡清单把关。
//! - **弱身份内容不符**：本次确认过的文件在卡上一个都对不上、卡上却有别的素材时，按换了卡
//!   拒绝格式化。
//!
//! 程序判断拒绝种类看 [`code`] 里的稳定代码，不看文字。

pub mod basis;

pub use basis::{
    AssessedFile, Assessment, ConfirmSource, Confirmation, CopyState, FileHint, Hints,
    SessionBasis, Verdict, assess, pending_verification,
};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cardcopy_platform::{BusType, DriveKind, FormatRequest, Platform, VolumeInfo, format_serial};

use crate::card::{Card, CardKind, human_bytes};
use crate::config::{Config, KnownCard};
use crate::fs_util::comparable_path;
use crate::hash::hash_reader;
use crate::identity::{media_changed, serial_is_duplicated, weak_reason};
use crate::import::ImportReport;
use crate::localcopy::{CardGuard, NotACopy, hosted_on_card};
use crate::quickkey::{QuickKey, quick_key_of_file};
use crate::records::CulledProof;
use crate::scan::{ScanRules, join_rel, scan_card};
use crate::{CoreError, Result};

/// FAT32 在 Windows 上能格式化的最大卷容量。
pub const FAT32_FORMAT_LIMIT: u64 = 32 * 1024 * 1024 * 1024;

/// 弱身份抽样核对最多读多少个文件。
pub const SAMPLE_MAX_FILES: usize = 8;
/// 弱身份抽样核对合计最多读多少字节（最小的那个文件无论多大都要读）。
pub const SAMPLE_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// 拒绝原因里最多列出多少个对不上的文件。
pub const UNCONFIRMED_LIST_LIMIT: usize = 20;

/// 清卡拒绝原因的稳定代码。
pub mod code {
    /// 还没有任何可以清除的文件（没拷过、没核实过，也没勾选删过的）。
    pub const NOTHING_COPIED: &str = "clear.refused.nothing_copied";
    /// 最近一次拷贝有文件没通过校验。
    pub const NOT_VERIFIED: &str = "clear.refused.not_verified";
    /// 最近一次拷贝没有跑完（取消或出错）。
    pub const COPY_INCOMPLETE: &str = "clear.refused.copy_incomplete";
    /// 清单和用户在确认框里看到的不一样了。
    pub const CHANGED_SINCE_PREVIEW: &str = "clear.refused.changed_since_preview";
    /// 清卡依据所属的那次插卡已经结束（拔过卡、换过介质）。
    pub const SESSION_ENDED: &str = "clear.refused.session_ended";
    pub const CARD_REMOVED: &str = "clear.refused.card_removed";
    pub const DIFFERENT_CARD: &str = "clear.refused.different_card";
    pub const SYSTEM_DISK: &str = "clear.refused.system_disk";
    pub const PAGEFILE: &str = "clear.refused.pagefile";
    pub const DRIVE_KIND: &str = "clear.refused.drive_kind";
    pub const DEST_ON_CARD: &str = "clear.refused.dest_on_card";
    pub const LOCAL_DISK_UNREGISTERED: &str = "clear.refused.local_disk_unregistered";
    pub const WEAK_LOCAL_DISK: &str = "clear.refused.weak_local_disk";
    pub const VIRTUAL_FORMAT: &str = "clear.refused.virtual_format";
    pub const FOLDER_MISSING: &str = "clear.refused.folder_missing";
    pub const FOLDER_OVERLAP: &str = "clear.refused.folder_overlap";
    pub const FORMAT_FILESYSTEM: &str = "clear.refused.format_filesystem";
    pub const FAT32_TOO_LARGE: &str = "clear.refused.fat32_too_large";
    /// 抽样重读的内容与校验记录不同。
    pub const CONTENT_MISMATCH: &str = "clear.refused.content_mismatch";
    pub const SAMPLE_UNREADABLE: &str = "clear.refused.sample_unreadable";
    pub const SCAN_FAILED: &str = "clear.refused.scan_failed";
    pub const VOLUME_QUERY: &str = "clear.refused.volume_query";
    pub const WRONG_PLAN: &str = "clear.refused.wrong_plan";
    /// 本地磁盘型读卡器需要先勾选确认。
    pub const ACK_REQUIRED: &str = "clear.refused.ack_required";
    /// 格式化会清掉没有确认备份的素材，需要先勾选确认。
    pub const UNBACKED_ACK_REQUIRED: &str = "clear.refused.unbacked_ack_required";
    /// 单独确认「选片里删掉的」时必须给用户看的说明（不是拒绝原因）。
    pub const CULLED_NOTE: &str = "clear.culled.no_local_copy";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearMode {
    /// 删除卡内已拷贝且校验通过的文件，保留文件系统和目录结构。
    DeleteFiles,
    /// 快速格式化，保留原文件系统类型和卷标。
    QuickFormat,
}

/// 一个可清除的卡上文件和放行它的理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearFile {
    /// 卡上相对路径。
    pub rel: String,
    pub size: u64,
    pub modified: SystemTime,
    pub ground: ClearGround,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClearGround {
    /// 本次插卡里确认过两侧内容一致；这些是生成计划时还在的本地副本（至少一个）。
    Backup {
        source: ConfirmSource,
        copies: Vec<Confirmation>,
    },
    /// 选片里删掉的，用户单独勾选。记着当时的快速指纹和删除记录里拷贝时校验过的完整
    /// 哈希：电脑上已经没有副本，执行时（格式化前 / 删除这个文件前）必须把卡上文件
    /// **完整读出来**对上这个哈希。
    Culled { quick: QuickKey, proof: CulledProof },
}

/// 卡上一个文件为什么不能清除（或和确认过的内容怎么对不上）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnconfirmedKind {
    /// 卡上有、本次确认过的清单里没有。
    Added,
    /// 大小或修改时间和确认时不同。
    Changed,
    /// 本次确认过、卡上现在找不到。
    Missing,
    /// 确认过，但本地副本已经不在或改动过。
    LocalGone,
    /// 最近一次拷贝里失败了。
    CopyFailed,
    /// 新素材，没有拷贝。
    NewNotCopied,
    /// 疑似已备份（内容未核实）。
    SuspectUnverified,
    /// 疑似已备份（内容不一致）。
    SuspectDiffers,
    /// 像是备份过，但本次还没有完整核实。
    NotVerified,
    /// 完整核实没有通过。
    VerifyFailed,
    /// 分组时设为本次不拷。
    GroupSkipped,
    /// 不认识的文件，用户选择本次不拷。
    UnknownSkipped,
    /// 选片里删掉的，还没有单独勾选。
    Culled,
}

impl UnconfirmedKind {
    pub fn code(self) -> &'static str {
        match self {
            UnconfirmedKind::Added => "added",
            UnconfirmedKind::Changed => "changed",
            UnconfirmedKind::Missing => "missing",
            UnconfirmedKind::LocalGone => "local_gone",
            UnconfirmedKind::CopyFailed => "copy_failed",
            UnconfirmedKind::NewNotCopied => "new",
            UnconfirmedKind::SuspectUnverified => "suspect_unverified",
            UnconfirmedKind::SuspectDiffers => "suspect_differs",
            UnconfirmedKind::NotVerified => "not_verified",
            UnconfirmedKind::VerifyFailed => "verify_failed",
            UnconfirmedKind::GroupSkipped => "group_skipped",
            UnconfirmedKind::UnknownSkipped => "unknown_skipped",
            UnconfirmedKind::Culled => "culled",
        }
    }

    /// 给用户看的说明（当前语言）。语言文件里的键是 `clear.unconfirmed.<代码>`。
    pub fn describe(self) -> String {
        crate::i18n::tr(&format!("clear.unconfirmed.{}", self.code()), &[])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unconfirmed {
    pub rel: String,
    pub kind: UnconfirmedKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub files: usize,
    pub bytes: u64,
}

impl Count {
    fn add(&mut self, bytes: u64) {
        self.files += 1;
        self.bytes += bytes;
    }
}

/// 确认框要写清的各类数量（R7.5）。只统计需要确认的文件（素材和不认识的）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Breakdown {
    /// 本次清卡会清除的素材（下面前两项，加上勾选时的第三项）。
    pub clear: Count,
    /// 其中本次插卡里拷贝并校验过的。
    pub copied: Count,
    /// 其中以前备份、本次插卡里完整核实过的。
    pub verified: Count,
    /// 卡上「选片里删掉的」；`culled_included` 为真才在清除范围里。
    pub culled: Count,
    pub culled_included: bool,
    /// 没有确认备份的，按原因分类（删除模式保留在卡上，格式化一并清掉）；没勾选的
    /// 「删掉的」也在这里。
    pub kept: Vec<(UnconfirmedKind, Count)>,
    /// 格式化会清掉、但没有确认备份的素材合计（`kept` 之和）；删除模式为 0。
    pub unbacked: Count,
    /// 本次确认过、现在卡上找不到的文件数。
    pub missing: usize,
    /// 相机管理文件：不算素材，删除模式留在卡上，格式化一并清掉。
    pub management: Count,
}

/// 清卡被拒绝：稳定代码 + 给用户看的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearRefusal {
    pub code: &'static str,
    /// 完整原因（写日志、直接展示用；对不上清单时含前几个文件路径）。
    pub message: String,
    /// 不含文件列表的原因，给「另外单独列出文件」的界面用；其它情况与 `message` 相同。
    pub summary: String,
    /// 对不上的文件（全部；展示时只取前 [`UNCONFIRMED_LIST_LIMIT`] 个）。
    pub unconfirmed: Vec<Unconfirmed>,
}

impl std::fmt::Display for ClearRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// 通过安全检查后的清卡计划（给确认对话框展示，也是执行的依据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearPlan {
    pub mode: ClearMode,
    pub card: Card,
    /// 检查时读到的最新卷信息（虚拟卡为文件夹所在卷）。
    pub volume: VolumeInfo,
    /// 删除模式：删除的范围（执行时逐个复核）；格式化模式：为空（整卷清除）。
    pub files: Vec<ClearFile>,
    /// 将要清除的文件数与字节数（格式化模式为卡上全部文件）。
    pub file_count: usize,
    pub total_bytes: u64,
    /// 需要用户额外确认的警告（显示为「本地磁盘」的已登记卡）。
    pub extra_warning: Option<String>,
    /// 全部可清除的素材。
    pub clearable: Vec<ClearFile>,
    /// 扫描和分类卡时用的规则（取更严的并集）。
    pub rule_sets: Vec<ScanRules>,
    /// 生成计划时没有确认备份的素材（删除模式下会保留；格式化模式下一并清掉）。
    pub unconfirmed: Vec<Unconfirmed>,
    pub breakdown: Breakdown,
    /// 弱身份：执行前要做抽样核对。
    pub weak: bool,
    /// 生成计划时卡上的全部素材（路径 → 大小、修改时间）；格式化执行前必须原样还在。
    snapshot: BTreeMap<String, (u64, SystemTime)>,
    /// 用户已确认「没有备份的素材也清掉」。
    unbacked_acknowledged: bool,
}

impl ClearPlan {
    /// 用户在确认框里勾选了「没有备份的素材也清掉，无法恢复」。只能在用户勾选后调用。
    pub fn acknowledge_unbacked(&mut self) {
        self.unbacked_acknowledged = true;
    }

    /// 格式化前是否还差用户对没有备份的素材的确认。
    pub fn needs_unbacked_ack(&self) -> bool {
        self.breakdown.unbacked.files > 0 && !self.unbacked_acknowledged
    }
}

impl ClearRefusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        ClearRefusal {
            code,
            summary: message.clone(),
            message,
            unconfirmed: Vec::new(),
        }
    }
}

fn rejected(refusal: ClearRefusal) -> CoreError {
    tracing::warn!(
        "{}",
        crate::t!("clear.log.refused", reason = refusal.message)
    );
    CoreError::ClearRefused(refusal)
}

fn refuse(code: &'static str, msg: impl Into<String>) -> CoreError {
    rejected(ClearRefusal::new(code, msg))
}

/// 拷贝所在的那次插卡是否还在。`media_now` 为现在读到的介质变化计数。
fn check_session(card: &Card, media_now: Option<u32>) -> Result<()> {
    let ended = card.session.as_ref().is_some_and(|s| !s.is_live());
    let media_then = card.volume.as_ref().and_then(|v| v.media_change_count);
    if ended || media_changed(media_then, media_now) {
        return Err(refuse(
            code::SESSION_ENDED,
            crate::t!("clear.refused.session_ended"),
        ));
    }
    Ok(())
}

/// 生成清卡计划需要的东西。
pub struct ClearRequest<'a> {
    pub basis: &'a SessionBasis,
    /// 分类结果提供的原因和「选片里删掉的」；没有就传空的（更保守）。
    pub hints: &'a Hints,
    /// 现在设置里的扫描规则，和拷贝、核实时的取并集。
    pub current_rules: Option<&'a ScanRules>,
    pub mode: ClearMode,
    /// 用户单独勾选了「选片里删掉的也清掉」。只对删除模式有意义；格式化时它们算没有备份。
    pub include_culled: bool,
}

/// 整卡判断的结果。即使不能清卡，数量和原因也在这里（给确认框）。
#[derive(Debug, Clone)]
pub struct Evaluation {
    pub breakdown: Breakdown,
    /// 不能清除的素材和找不到的文件，按种类、路径排序。
    pub unconfirmed: Vec<Unconfirmed>,
    pub decision: std::result::Result<ClearPlan, ClearRefusal>,
}

/// 只凭一次拷贝报告生成清卡计划（命令行和测试用；界面走 [`evaluate`]）。
pub fn plan_clear(
    report: &ImportReport,
    mode: ClearMode,
    platform: &dyn Platform,
    cfg: &Config,
) -> Result<ClearPlan> {
    let basis = SessionBasis::from_report(report);
    plan_session_clear(
        &ClearRequest {
            basis: &basis,
            hints: &Hints::default(),
            current_rules: None,
            mode,
            include_culled: false,
        },
        platform,
        cfg,
    )
}

/// 安全检查并生成清卡计划。不修改任何东西。
pub fn plan_session_clear(
    request: &ClearRequest<'_>,
    platform: &dyn Platform,
    cfg: &Config,
) -> Result<ClearPlan> {
    evaluate(request, platform, cfg)?.decision.map_err(rejected)
}

/// 做全部护栏检查，并按整张卡逐个判断文件。`Err` 表示护栏不通过（不用看文件）；文件
/// 层面的拒绝在 [`Evaluation::decision`] 里。不修改任何东西。
pub fn evaluate(
    request: &ClearRequest<'_>,
    platform: &dyn Platform,
    cfg: &Config,
) -> Result<Evaluation> {
    let basis = request.basis;
    let mode = request.mode;
    let format = mode == ClearMode::QuickFormat;
    // 格式化不看拷贝任务的结果：没拷成的素材在下面算作没有备份。
    match basis.copy_state() {
        _ if format => {}
        CopyState::Unfinished => {
            return Err(refuse(
                code::COPY_INCOMPLETE,
                crate::t!("clear.refused.copy_incomplete"),
            ));
        }
        CopyState::Finished(report) if !report.all_verified() => {
            return Err(refuse(
                code::NOT_VERIFIED,
                crate::t!("clear.guard.not_verified"),
            ));
        }
        CopyState::None | CopyState::Finished(_) => {}
    }
    let card = basis.card();
    let targets: &[PathBuf] = basis.report().map_or(&[], |r| &r.targets);
    let (volume, extra_warning, weak) = match card.kind {
        CardKind::Virtual => (check_virtual(card, mode, targets, platform)?, None, false),
        CardKind::Volume => check_volume(card, mode, targets, platform, cfg)?,
    };
    // 放在上面的护栏之后：能给出更具体的原因（系统盘、已换成别的卡等）时先给具体原因。
    let media_now = match card.kind {
        CardKind::Virtual => None,
        CardKind::Volume => volume.media_change_count,
    };
    check_session(card, media_now)?;

    let mut rule_sets = basis.rule_sets().to_vec();
    if let Some(current) = request.current_rules
        && !rule_sets.contains(current)
    {
        rule_sets.push(current.clone());
    }
    if rule_sets.is_empty() {
        rule_sets.push(ScanRules::everything());
    }
    let assessment = assess(basis, request.hints, &rule_sets, platform).map_err(scan_refusal)?;

    if format && weak && looks_like_another_card(basis, &assessment) {
        return Err(refuse(
            code::DIFFERENT_CARD,
            crate::t!("clear.guard.different_content", root = card.root.display()),
        ));
    }
    let snapshot = assessment
        .files
        .iter()
        .map(|f| (f.rel.clone(), (f.size, f.modified)))
        .collect();

    let include_culled = request.include_culled && !format;
    let mut breakdown = Breakdown {
        culled_included: include_culled,
        missing: assessment.missing.len(),
        management: Count {
            files: assessment.management_files,
            bytes: assessment.management_bytes,
        },
        ..Default::default()
    };
    let mut clearable = Vec::new();
    let mut unconfirmed = Vec::new();
    let mut kept: HashMap<UnconfirmedKind, Count> = HashMap::new();
    for file in assessment.files {
        let ground = match file.verdict {
            Verdict::Confirmed { source, copies } => {
                match source {
                    ConfirmSource::Copied => breakdown.copied.add(file.size),
                    ConfirmSource::Verified => breakdown.verified.add(file.size),
                }
                Ok(ClearGround::Backup { source, copies })
            }
            Verdict::Culled { quick, proof } => {
                breakdown.culled.add(file.size);
                if include_culled {
                    Ok(ClearGround::Culled { quick, proof })
                } else {
                    Err(UnconfirmedKind::Culled)
                }
            }
            Verdict::Blocked(kind) => Err(kind),
        };
        match ground {
            Ok(ground) => {
                breakdown.clear.add(file.size);
                clearable.push(ClearFile {
                    rel: file.rel,
                    size: file.size,
                    modified: file.modified,
                    ground,
                });
            }
            Err(kind) => {
                kept.entry(kind).or_default().add(file.size);
                if format {
                    breakdown.unbacked.add(file.size);
                }
                unconfirmed.push(Unconfirmed {
                    rel: file.rel,
                    kind,
                });
            }
        }
    }
    unconfirmed.extend(assessment.missing.into_iter().map(|rel| Unconfirmed {
        rel,
        kind: UnconfirmedKind::Missing,
    }));
    sort_unconfirmed(&mut unconfirmed);
    breakdown.kept = kept.into_iter().collect();
    breakdown.kept.sort_by_key(|(kind, _)| *kind);

    let decision = (|| {
        if clearable.is_empty() && !format {
            return Err(ClearRefusal {
                unconfirmed: unconfirmed.clone(),
                ..ClearRefusal::new(
                    code::NOTHING_COPIED,
                    crate::t!("clear.refused.nothing_confirmed"),
                )
            });
        }
        let (files, file_count, total_bytes) = match mode {
            ClearMode::DeleteFiles => (
                clearable.clone(),
                breakdown.clear.files,
                breakdown.clear.bytes,
            ),
            ClearMode::QuickFormat => {
                // 「将要清除的文件数」：卡上现有的全部文件（含系统文件和相机管理文件）。
                let s = scan_card(&card.root, &ScanRules::everything()).map_err(|e| {
                    ClearRefusal::new(
                        code::SCAN_FAILED,
                        crate::t!("clear.refused.scan_failed", error = e),
                    )
                })?;
                (Vec::new(), s.files.len(), s.total_bytes())
            }
        };
        Ok(ClearPlan {
            mode,
            card: card.clone(),
            volume,
            files,
            file_count,
            total_bytes,
            extra_warning,
            clearable,
            rule_sets,
            unconfirmed: unconfirmed.clone(),
            breakdown: breakdown.clone(),
            weak,
            snapshot,
            unbacked_acknowledged: false,
        })
    })();

    Ok(Evaluation {
        breakdown,
        unconfirmed,
        decision,
    })
}

/// 弱身份卡：本次确认过的文件在卡上一个都对不上，卡上却有别的素材——多半换过卡而系统
/// 没有报告。
fn looks_like_another_card(basis: &SessionBasis, assessment: &Assessment) -> bool {
    basis.has_confirmations()
        && !assessment.files.is_empty()
        && !assessment.files.iter().any(|f| {
            basis
                .confirmations(&f.rel)
                .iter()
                .any(|c| (c.size, c.modified) == (f.size, f.modified))
        })
}

/// 拷贝的存储位置就在这张卡上（或在放在这张卡里的虚拟磁盘上）时拒绝：格式化会连同备份
/// 一起清掉。查不到所在卷的位置（例如备份盘已拔掉）不可能在这张还插着的卡上，跳过。
pub fn refuse_storage_on_card(
    card: &Card,
    locations: &[PathBuf],
    platform: &dyn Platform,
) -> Result<()> {
    let root = comparable_path(&card.root);
    for location in locations {
        let volume = match platform.volume_of(location) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    "{}",
                    crate::t!("clear.guard.target_volume_query", error = e)
                );
                continue;
            }
        };
        if comparable_path(&volume.root) == root
            || hosted_on_card(card, platform, &volume.root) == Ok(true)
        {
            return Err(refuse(
                code::DEST_ON_CARD,
                crate::t!("clear.guard.dest_on_card"),
            ));
        }
    }
    Ok(())
}

fn check_virtual(
    card: &Card,
    mode: ClearMode,
    targets: &[PathBuf],
    platform: &dyn Platform,
) -> Result<VolumeInfo> {
    if mode == ClearMode::QuickFormat {
        return Err(refuse(
            code::VIRTUAL_FORMAT,
            crate::t!("clear.guard.virtual_format"),
        ));
    }
    if !card.root.is_dir() {
        return Err(refuse(
            code::FOLDER_MISSING,
            crate::t!("clear.guard.folder_missing", path = card.root.display()),
        ));
    }
    let vol = platform.volume_of(&card.root).map_err(|e| {
        refuse(
            code::VOLUME_QUERY,
            crate::t!("clear.guard.folder_volume_query", error = e),
        )
    })?;
    if vol.is_system {
        return Err(refuse(
            code::SYSTEM_DISK,
            crate::t!("clear.guard.folder_on_system", path = card.root.display()),
        ));
    }
    let root = comparable_path(&card.root);
    for target in targets {
        let dest = comparable_path(target);
        if dest.starts_with(&root) || root.starts_with(&dest) {
            return Err(refuse(
                code::FOLDER_OVERLAP,
                crate::t!("clear.guard.folder_overlap"),
            ));
        }
    }
    Ok(vol)
}

/// 返回（最新卷信息, 需要额外确认的警告, 是否弱身份）。
fn check_volume(
    card: &Card,
    mode: ClearMode,
    targets: &[PathBuf],
    platform: &dyn Platform,
    cfg: &Config,
) -> Result<(VolumeInfo, Option<String>, bool)> {
    let root = comparable_path(&card.root);
    let vols = platform.list_volumes().map_err(|e| {
        refuse(
            code::VOLUME_QUERY,
            crate::t!("clear.guard.list_volumes", error = e),
        )
    })?;
    let vol = vols
        .iter()
        .find(|v| comparable_path(&v.root) == root)
        .cloned()
        .ok_or_else(|| {
            refuse(
                code::CARD_REMOVED,
                crate::t!("clear.guard.card_removed", root = card.root.display()),
            )
        })?;
    if !same_identity(card, &vol) {
        return Err(refuse(
            code::DIFFERENT_CARD,
            crate::t!(
                "clear.guard.different_card",
                root = card.root.display(),
                label = vol.label,
                serial = format_serial(vol.serial),
            ),
        ));
    }
    if vol.is_system {
        return Err(refuse(
            code::SYSTEM_DISK,
            crate::t!("clear.guard.system_disk", root = vol.root.display()),
        ));
    }
    if vol.has_pagefile {
        return Err(refuse(
            code::PAGEFILE,
            crate::t!("clear.guard.pagefile", root = vol.root.display()),
        ));
    }
    if matches!(
        vol.kind,
        DriveKind::Remote | DriveKind::CdRom | DriveKind::RamDisk | DriveKind::Unknown
    ) {
        return Err(refuse(
            code::DRIVE_KIND,
            crate::t!(
                "clear.guard.drive_kind",
                root = vol.root.display(),
                kind = format!("{:?}", vol.kind),
            ),
        ));
    }
    if mode == ClearMode::QuickFormat {
        refuse_storage_on_card(card, targets, platform)?;
    } else {
        for target in targets {
            let dest_vol = platform.volume_of(target).map_err(|e| {
                refuse(
                    code::VOLUME_QUERY,
                    crate::t!("clear.guard.target_volume_query", error = e),
                )
            })?;
            if comparable_path(&dest_vol.root) == root {
                return Err(refuse(
                    code::DEST_ON_CARD,
                    crate::t!("clear.guard.dest_on_card"),
                ));
            }
        }
    }

    // 拷贝时是弱身份、或现在是弱身份，都按弱身份处理。
    let weak = card.identity_weak() || weak_reason(&vol, &vols, cfg).is_some();
    let card_like =
        vol.kind == DriveKind::Removable || matches!(vol.bus, BusType::Sd | BusType::Mmc);
    let extra_warning = if card_like {
        None
    } else if weak {
        // 「本地磁盘」只能靠登记记录放行，而弱身份的登记记录认不准是哪个盘。
        return Err(refuse(
            code::WEAK_LOCAL_DISK,
            crate::t!("clear.refused.weak_local_disk", root = vol.root.display()),
        ));
    } else if is_known(cfg, &vol) {
        Some(crate::t!(
            "clear.guard.local_disk_warning",
            root = vol.root.display(),
            bus = format!("{:?}", vol.bus),
        ))
    } else {
        return Err(refuse(
            code::LOCAL_DISK_UNREGISTERED,
            crate::t!(
                "clear.guard.local_disk_unregistered",
                root = vol.root.display()
            ),
        ));
    };

    if mode == ClearMode::QuickFormat {
        check_format_fs(&vol)?;
    }
    Ok((vol, extra_warning, weak))
}

/// 盘符上现在报告的身份字段是否仍是拷贝时那张卡的（一致不代表一定是同一张）。
fn same_identity(card: &Card, vol: &VolumeInfo) -> bool {
    match &card.identity {
        Some(id) => id.matches(vol),
        None => Some(vol.serial) == card.serial && vol.label == card.label,
    }
}

fn is_known(cfg: &Config, vol: &VolumeInfo) -> bool {
    cfg.known_cards
        .iter()
        .any(|k| k.volume_serial == vol.serial && k.label == vol.label)
}

fn check_format_fs(vol: &VolumeInfo) -> Result<()> {
    let fs = vol.fs_type.to_ascii_uppercase();
    if !["FAT32", "EXFAT", "FAT", "NTFS"].contains(&fs.as_str()) {
        return Err(refuse(
            code::FORMAT_FILESYSTEM,
            crate::t!("clear.guard.format_filesystem", fs = vol.fs_type),
        ));
    }
    if fs == "FAT32" && vol.total_bytes > FAT32_FORMAT_LIMIT {
        return Err(refuse(
            code::FAT32_TOO_LARGE,
            crate::t!(
                "clear.guard.fat32_too_large",
                size = human_bytes(vol.total_bytes)
            ),
        ));
    }
    Ok(())
}

// ---------- 整卡核对 ----------

fn scan_refusal(e: CoreError) -> CoreError {
    refuse(
        code::SCAN_FAILED,
        crate::t!("clear.refused.scan_failed", error = e),
    )
}

fn sort_unconfirmed(list: &mut [Unconfirmed]) {
    list.sort_by(|a, b| (a.kind, &a.rel).cmp(&(b.kind, &b.rel)));
}

/// 格式化执行前重新扫描卡：素材必须和用户确认时的整卡清单完全一致，否则要求重新确认。
fn require_same_content(plan: &ClearPlan) -> Result<()> {
    let (current, _, _) =
        basis::scan_required(&plan.card, &plan.rule_sets).map_err(scan_refusal)?;
    let mut diff: Vec<Unconfirmed> = current
        .iter()
        .filter_map(|(rel, f)| {
            let kind = match plan.snapshot.get(rel) {
                None => UnconfirmedKind::Added,
                Some(then) if *then != (f.size, f.modified) => UnconfirmedKind::Changed,
                Some(_) => return None,
            };
            Some(Unconfirmed {
                rel: rel.clone(),
                kind,
            })
        })
        .collect();
    diff.extend(
        plan.snapshot
            .keys()
            .filter(|rel| !current.contains_key(*rel))
            .map(|rel| Unconfirmed {
                rel: rel.clone(),
                kind: UnconfirmedKind::Missing,
            }),
    );
    require_unchanged(diff)
}

/// 删除模式执行前重新扫描卡，返回现在不在清除范围里、或和计划对不上的文件（按种类、路径
/// 排序）。
fn compare_card(plan: &ClearPlan) -> Result<Vec<Unconfirmed>> {
    let (current, _, _) =
        basis::scan_required(&plan.card, &plan.rule_sets).map_err(scan_refusal)?;
    let mut expected: HashMap<&str, &ClearFile> =
        plan.clearable.iter().map(|f| (f.rel.as_str(), f)).collect();
    let known: HashMap<&str, UnconfirmedKind> = plan
        .unconfirmed
        .iter()
        .map(|u| (u.rel.as_str(), u.kind))
        .collect();
    let mut out = Vec::new();
    for (rel, f) in &current {
        let kind = match expected.remove(rel.as_str()) {
            None => match known.get(rel.as_str()) {
                Some(UnconfirmedKind::Missing) | None => UnconfirmedKind::Added,
                Some(kind) => *kind,
            },
            Some(v) if v.size != f.size || v.modified != f.modified => UnconfirmedKind::Changed,
            Some(_) => continue,
        };
        out.push(Unconfirmed {
            rel: rel.clone(),
            kind,
        });
    }
    let gone = expected.into_keys().chain(
        known
            .iter()
            .filter(|(rel, kind)| {
                **kind == UnconfirmedKind::Missing && !current.contains_key(**rel)
            })
            .map(|(rel, _)| *rel),
    );
    out.extend(gone.map(|rel| Unconfirmed {
        rel: rel.to_string(),
        kind: UnconfirmedKind::Missing,
    }));
    sort_unconfirmed(&mut out);
    Ok(out)
}

/// 清单里「现在卡上对不上」的可清除文件（改过或找不到）。
fn stale_files(unconfirmed: &[Unconfirmed]) -> HashSet<&str> {
    unconfirmed
        .iter()
        .filter(|u| u.kind != UnconfirmedKind::Added)
        .map(|u| u.rel.as_str())
        .collect()
}

/// 用户确认之后情况变了（`changed` 非空）：什么都不清，要求重新确认，并列出变了的文件。
fn require_unchanged(mut changed: Vec<Unconfirmed>) -> Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    sort_unconfirmed(&mut changed);
    let items = changed
        .iter()
        .take(UNCONFIRMED_LIST_LIMIT)
        .map(|u| {
            crate::t!(
                "clear.unconfirmed.item",
                file = u.rel,
                kind = u.kind.describe(),
            )
        })
        .collect::<Vec<_>>()
        .join(&crate::t!("clear.unconfirmed.separator"));
    let list = if changed.len() > UNCONFIRMED_LIST_LIMIT {
        crate::t!(
            "clear.unconfirmed.list_more",
            shown = UNCONFIRMED_LIST_LIMIT,
            total = changed.len(),
            items = items,
        )
    } else {
        crate::t!("clear.unconfirmed.list", items = items)
    };
    let summary = crate::t!("clear.refused.changed_since_preview");
    Err(rejected(ClearRefusal {
        code: code::CHANGED_SINCE_PREVIEW,
        message: format!("{summary} {list}"),
        summary,
        unconfirmed: changed,
    }))
}

/// 一个可清除文件现在是否仍然有理由清除；不行时给出跳过原因。
fn ground_holds(
    plan: &ClearPlan,
    file: &ClearFile,
    guard: &CardGuard<'_>,
    platform: &dyn Platform,
) -> std::result::Result<(), String> {
    let card_path = join_rel(&plan.card.root, &file.rel);
    match &file.ground {
        ClearGround::Backup { copies, .. } => {
            let mut why = None;
            for c in copies {
                match guard.still_there(&c.local, &card_path) {
                    Ok(()) => return Ok(()),
                    Err(e) => why = Some((c.local.path.display().to_string(), e)),
                }
            }
            let (path, why) = why.unwrap_or((String::new(), NotACopy::Gone));
            let key = match why {
                NotACopy::Gone => "clear.skip.local_gone",
                NotACopy::Changed => "clear.skip.local_changed",
                NotACopy::OnCard | NotACopy::Unidentifiable(_) => "clear.skip.local_unsure",
            };
            Err(crate::i18n::tr(key, &[("path", &path)]))
        }
        ClearGround::Culled { quick, proof } => {
            if culled_content_holds(&card_path, file, quick, proof, platform) {
                Ok(())
            } else {
                Err(crate::t!("clear.skip.culled_mismatch"))
            }
        }
    }
}

/// 卡上这个文件此刻是不是正是当初拷过、校验过的那份内容：快速指纹一致，**完整读卡**
/// 算出的哈希和长度一致，读完以后大小和修改时间没变。读不出来按不一致。
fn culled_content_holds(
    card_path: &Path,
    file: &ClearFile,
    quick: &QuickKey,
    proof: &CulledProof,
    platform: &dyn Platform,
) -> bool {
    if !quick_key_of_file(card_path).is_ok_and(|(now, _)| now == *quick) {
        return false;
    }
    let mut buf = vec![0u8; 1024 * 1024];
    let read = platform
        .open_card_file(card_path)
        .and_then(|r| hash_reader(r, proof.alg, &mut buf, |_| Ok(())));
    let same = matches!(&read, Ok((hash, len)) if *len == file.size && *hash == proof.full_hash);
    same && fs::metadata(card_path)
        .is_ok_and(|m| m.len() == file.size && m.modified().ok() == Some(file.modified))
}

/// 快速格式化前：确认框里算作有备份的文件，备份现在都还在。
fn require_grounds(plan: &ClearPlan, platform: &dyn Platform) -> Result<()> {
    let guard = CardGuard::new(&plan.card, platform);
    let mut gone = Vec::new();
    for f in &plan.clearable {
        if let Err(why) = ground_holds(plan, f, &guard, platform) {
            tracing::warn!(
                "{}",
                crate::t!("clear.log.ground_lost", file = f.rel, reason = why)
            );
            gone.push(Unconfirmed {
                rel: f.rel.clone(),
                kind: match f.ground {
                    ClearGround::Backup { .. } => UnconfirmedKind::LocalGone,
                    ClearGround::Culled { .. } => UnconfirmedKind::Changed,
                },
            });
        }
    }
    require_unchanged(gone)
}

// ---------- 弱身份抽样核对 ----------

/// 挑抽样文件：一定包含最小的和（预算内）最大的非空文件，其余在清单里均匀取，
/// 最多 [`SAMPLE_MAX_FILES`] 个、合计不超过 [`SAMPLE_MAX_BYTES`]。空文件不能说明内容，不取。
/// 即使最小的文件也超过预算，仍然读它：宁可慢，不能一个都不核对。
fn pick_sample<'a>(candidates: &[&'a ClearFile]) -> Vec<&'a ClearFile> {
    let mut by_size: Vec<&ClearFile> = candidates.iter().copied().filter(|f| f.size > 0).collect();
    by_size.sort_by(|a, b| (a.size, &a.rel).cmp(&(b.size, &b.rel)));
    if by_size.is_empty() {
        return by_size;
    }
    let mut picked = vec![by_size.remove(0)];
    let mut total = picked[0].size;
    if let Some(i) = by_size
        .iter()
        .rposition(|f| total.saturating_add(f.size) <= SAMPLE_MAX_BYTES)
    {
        total += by_size[i].size;
        picked.push(by_size.remove(i));
    }
    // 其余按路径顺序均匀地取（路径相邻的多是同一时段拍的，分散开覆盖面更大）。
    let mut rest = by_size;
    rest.sort_by(|a, b| a.rel.cmp(&b.rel));
    let slots = (SAMPLE_MAX_FILES - picked.len()).min(rest.len());
    let spread: Vec<usize> = (0..slots)
        .map(|k| (2 * k + 1) * rest.len() / (2 * slots))
        .collect();
    let order = spread
        .iter()
        .copied()
        .chain((0..rest.len()).filter(|i| !spread.contains(i)));
    for i in order {
        if picked.len() == SAMPLE_MAX_FILES {
            break;
        }
        if total.saturating_add(rest[i].size) <= SAMPLE_MAX_BYTES {
            total += rest[i].size;
            picked.push(rest[i]);
        }
    }
    picked
}

/// 重新读卡算抽样文件的哈希，任何一个和校验记录不同（或读不出来）就拒绝。
fn sample_check(plan: &ClearPlan, current: &[Unconfirmed], platform: &dyn Platform) -> Result<()> {
    // 只在「看起来没变」的文件里抽：改过和找不到的本来就不会被删。
    let stale = stale_files(current);
    let candidates: Vec<&ClearFile> = plan
        .clearable
        .iter()
        .filter(|f| {
            matches!(f.ground, ClearGround::Backup { .. }) && !stale.contains(f.rel.as_str())
        })
        .collect();
    let picked = pick_sample(&candidates);
    if picked.is_empty() {
        // 没有确认过内容的文件可抽：删除模式不会删任何带内容的「有备份」文件；格式化时
        // 卡上的素材都已作为「没有备份」由用户确认，整卡清单也刚核对过。
        return Ok(());
    }
    tracing::info!(
        "{}",
        crate::t!(
            "clear.log.sampling",
            count = picked.len(),
            size = human_bytes(picked.iter().map(|f| f.size).sum()),
        )
    );
    let mut buf = vec![0u8; 1024 * 1024];
    for f in picked {
        let ClearGround::Backup { copies, .. } = &f.ground else {
            continue;
        };
        let Some(expected) = copies.first() else {
            continue;
        };
        let read = platform
            .open_card_file(&join_rel(&plan.card.root, &f.rel))
            .and_then(|r| hash_reader(r, expected.alg, &mut buf, |_| Ok(())));
        match read {
            Ok((hash, len)) if len == f.size && hash == expected.hash => {}
            Ok(_) => {
                return Err(refuse(
                    code::CONTENT_MISMATCH,
                    crate::t!("clear.refused.content_mismatch", file = f.rel),
                ));
            }
            Err(e) => {
                return Err(refuse(
                    code::SAMPLE_UNREADABLE,
                    crate::t!(
                        "clear.refused.sample_unreadable",
                        file = f.rel,
                        error = crate::diag::describe_io(&e),
                    ),
                ));
            }
        }
    }
    tracing::info!("{}", crate::t!("clear.log.sampling_ok"));
    Ok(())
}

// ---------- 执行 ----------

/// 执行前再确认一次：盘符上仍是同一张卡、同一次插卡。
fn recheck(plan: &ClearPlan, platform: &dyn Platform) -> Result<()> {
    let media_now = match plan.card.kind {
        CardKind::Virtual => {
            if !plan.card.root.is_dir() {
                return Err(refuse(
                    code::FOLDER_MISSING,
                    crate::t!(
                        "clear.guard.folder_missing",
                        path = plan.card.root.display()
                    ),
                ));
            }
            None
        }
        CardKind::Volume => {
            let root = comparable_path(&plan.card.root);
            let now = platform
                .list_volumes()
                .map_err(|e| {
                    refuse(
                        code::VOLUME_QUERY,
                        crate::t!("clear.guard.list_volumes", error = e),
                    )
                })?
                .into_iter()
                .find(|v| comparable_path(&v.root) == root);
            match now {
                Some(v)
                    if v.serial == plan.volume.serial
                        && v.label == plan.volume.label
                        && v.fs_type == plan.volume.fs_type
                        && v.total_bytes == plan.volume.total_bytes
                        && same_identity(&plan.card, &v) =>
                {
                    v.media_change_count
                }
                Some(_) => {
                    return Err(refuse(
                        code::DIFFERENT_CARD,
                        crate::t!("clear.guard.swapped_before_execute"),
                    ));
                }
                None => {
                    return Err(refuse(
                        code::CARD_REMOVED,
                        crate::t!("clear.guard.removed_before_execute"),
                    ));
                }
            }
        }
    };
    check_session(&plan.card, media_now)
}

/// 执行清除前的全部复核：身份与会话 → 整卡核对 → 弱身份抽样 → 再查一次身份与会话
/// （扫描和抽样需要时间，期间也可能换卡）。返回此刻不在清除范围里的文件。
fn verify_before_execute(plan: &ClearPlan, platform: &dyn Platform) -> Result<Vec<Unconfirmed>> {
    recheck(plan, platform)?;
    let current = match plan.mode {
        ClearMode::DeleteFiles => compare_card(plan)?,
        ClearMode::QuickFormat => {
            require_same_content(plan)?;
            Vec::new()
        }
    };
    // 拷贝时、生成计划时、现在，任何一个时刻是弱身份都要抽样。
    let weak = plan.card.kind == CardKind::Volume
        && (plan.weak
            || plan.card.identity_weak()
            || platform
                .list_volumes()
                .map_or(true, |vols| serial_is_duplicated(&plan.volume, &vols)));
    if weak {
        sample_check(plan, &current, platform)?;
    }
    // 整卷清除没有逐个文件复核的机会：现在把每个文件的本地副本再查一遍。
    if plan.mode == ClearMode::QuickFormat {
        require_grounds(plan, platform)?;
    }
    recheck(plan, platform)?;
    Ok(current)
}

/// 删除过程中的轻量复核（每个文件删除前调用）。
fn still_same_card(plan: &ClearPlan, platform: &dyn Platform) -> Result<()> {
    if !plan.card.root.is_dir() {
        return Err(CoreError::CardRemoved(plan.card.root.clone()));
    }
    if plan.card.kind == CardKind::Virtual {
        return check_session(&plan.card, None);
    }
    match platform.volume_serial(&plan.card.root) {
        Ok(serial) if serial == plan.volume.serial => {
            check_session(&plan.card, platform.media_change_count(&plan.card.root))
        }
        Ok(_) => Err(refuse(
            code::DIFFERENT_CARD,
            crate::t!("clear.guard.swapped_before_execute"),
        )),
        Err(_) => Err(CoreError::CardRemoved(plan.card.root.clone())),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteReport {
    pub deleted: usize,
    pub deleted_bytes: u64,
    /// 出于安全原因跳过的文件（相对路径, 原因）。
    pub skipped: Vec<(String, String)>,
    /// 删除失败的文件（相对路径, 原因）。
    pub failed: Vec<(String, String)>,
    /// 卡上有、但不在清除范围里，因此保留的素材（相对路径, 原因）。
    pub kept: Vec<(String, String)>,
}

/// 删除卡内素材文件。只删计划中的文件；每个文件删除前核对大小和修改时间，
/// 不一致、只读（相机里设置了保护）的文件跳过。目录结构保留。
pub fn delete_files(
    plan: &ClearPlan,
    platform: &dyn Platform,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Result<DeleteReport> {
    if plan.mode != ClearMode::DeleteFiles {
        return Err(refuse(
            code::WRONG_PLAN,
            crate::t!("clear.guard.wrong_plan_delete"),
        ));
    }
    let current = verify_before_execute(plan, platform)?;
    tracing::info!(
        "{}",
        crate::t!(
            "clear.run.delete_start",
            card = plan.card.describe(),
            count = plan.files.len(),
            size = human_bytes(plan.total_bytes),
        )
    );
    let mut rep = DeleteReport::default();
    let in_range: HashSet<&str> = plan.files.iter().map(|f| f.rel.as_str()).collect();
    for u in current
        .iter()
        .filter(|u| u.kind != UnconfirmedKind::Missing && !in_range.contains(u.rel.as_str()))
    {
        rep.kept.push((u.rel.clone(), u.kind.describe()));
    }
    let guard = CardGuard::new(&plan.card, platform);
    let total = plan.files.len();
    for (i, f) in plan.files.iter().enumerate() {
        on_progress(i, total);
        if let Err(e) = still_same_card(plan, platform) {
            tracing::error!(
                "{}",
                crate::t!("clear.log.aborted", deleted = rep.deleted, reason = e)
            );
            return Err(e);
        }
        if f.rel
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            rep.skipped
                .push((f.rel.clone(), crate::t!("clear.delete.bad_path")));
            continue;
        }
        let path = join_rel(&plan.card.root, &f.rel);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !plan.card.root.exists() {
                    return Err(CoreError::CardRemoved(plan.card.root.clone()));
                }
                rep.skipped
                    .push((f.rel.clone(), crate::t!("clear.delete.gone")));
                continue;
            }
            Err(e) => {
                rep.failed.push((
                    f.rel.clone(),
                    crate::t!("clear.delete.metadata_failed", error = e),
                ));
                continue;
            }
        };
        if !meta.is_file() {
            rep.skipped
                .push((f.rel.clone(), crate::t!("clear.delete.not_a_file")));
            continue;
        }
        if meta.len() != f.size || meta.modified().ok() != Some(f.modified) {
            rep.skipped
                .push((f.rel.clone(), crate::t!("clear.delete.changed")));
            continue;
        }
        if meta.permissions().readonly() {
            rep.skipped
                .push((f.rel.clone(), crate::t!("clear.delete.read_only")));
            continue;
        }
        // 删之前最后确认：本地副本还在、没动过（删过的：卡上还是那个内容）。
        if let Err(why) = ground_holds(plan, f, &guard, platform) {
            rep.skipped.push((f.rel.clone(), why));
            continue;
        }
        // 删过的文件刚才是完整读出来核对的，花了时间：期间可能换过卡。
        if matches!(f.ground, ClearGround::Culled { .. }) {
            still_same_card(plan, platform)?;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                rep.deleted += 1;
                rep.deleted_bytes += f.size;
            }
            Err(e) => {
                if !plan.card.root.exists() {
                    return Err(CoreError::CardRemoved(plan.card.root.clone()));
                }
                rep.failed
                    .push((f.rel.clone(), crate::t!("clear.delete.failed", error = e)));
            }
        }
    }
    on_progress(total, total);
    for (rel, why) in &rep.skipped {
        tracing::warn!(
            "{}",
            crate::t!("clear.run.skipped", file = rel, reason = why)
        );
    }
    for (rel, why) in &rep.failed {
        tracing::error!(
            "{}",
            crate::t!("clear.run.failed", file = rel, reason = why)
        );
    }
    for (rel, _) in rep.kept.iter().take(UNCONFIRMED_LIST_LIMIT) {
        tracing::warn!("{}", crate::t!("clear.log.kept", file = rel));
    }
    tracing::info!(
        "{}",
        crate::t!(
            "clear.run.delete_done",
            deleted = rep.deleted,
            size = human_bytes(rep.deleted_bytes),
            skipped = rep.skipped.len(),
            failed = rep.failed.len(),
        )
    );
    Ok(rep)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatReport {
    pub new_serial: u32,
    /// 已记住的卡指纹是否随之更新。
    pub fingerprint_updated: bool,
}

/// 快速格式化（保留原文件系统类型和卷标）。成功后若这张卡已被记住，更新 `cfg` 中的指纹
/// （调用方负责保存配置）。有没有备份的素材而用户没有确认过（[`ClearPlan::acknowledge_unbacked`]）
/// 时拒绝。
pub fn quick_format(
    plan: &ClearPlan,
    platform: &dyn Platform,
    cfg: &mut Config,
) -> Result<FormatReport> {
    if plan.mode != ClearMode::QuickFormat || plan.card.kind != CardKind::Volume {
        return Err(refuse(
            code::WRONG_PLAN,
            crate::t!("clear.guard.wrong_plan_format"),
        ));
    }
    if plan.needs_unbacked_ack() {
        return Err(refuse(
            code::UNBACKED_ACK_REQUIRED,
            crate::t!("clear.refused.unbacked_ack_required"),
        ));
    }
    verify_before_execute(plan, platform)?;
    check_format_fs(&plan.volume)?;
    let vol = &plan.volume;
    tracing::info!(
        "{}",
        crate::t!(
            "clear.run.format_start",
            card = plan.card.describe(),
            fs = vol.fs_type,
            label = vol.label,
        )
    );
    platform
        .format_volume(&FormatRequest {
            root: vol.root.clone(),
            fs_type: vol.fs_type.clone(),
            label: vol.label.clone(),
            expected_serial: vol.serial,
        })
        .map_err(|e| {
            let message = crate::t!("clear.run.format_failed", error = e);
            tracing::error!("{message}");
            CoreError::Platform(message)
        })?;

    let root = comparable_path(&vol.root);
    let new_vol = platform
        .list_volumes()
        .ok()
        .and_then(|vs| vs.into_iter().find(|v| comparable_path(&v.root) == root));
    let new_serial = new_vol.as_ref().map(|v| v.serial).unwrap_or(0);
    let new_label = new_vol
        .map(|v| v.label)
        .unwrap_or_else(|| vol.label.clone());
    // 弱身份的登记记录可能同时代表别的卡，保留它，只补记新指纹。
    let was_known = if plan.weak {
        is_known(cfg, vol)
    } else {
        cfg.forget_card(vol.serial, &vol.label)
    };
    let fingerprint_updated = was_known && {
        cfg.remember_card(KnownCard {
            volume_serial: new_serial,
            label: new_label,
            added_at: chrono::Local::now().to_rfc3339(),
        });
        true
    };
    tracing::info!(
        "{}",
        if fingerprint_updated {
            crate::t!(
                "clear.run.format_done_fingerprint",
                serial = format_serial(new_serial)
            )
        } else {
            crate::t!("clear.run.format_done", serial = format_serial(new_serial))
        }
    );
    Ok(FormatReport {
        new_serial,
        fingerprint_updated,
    })
}

/// 安全弹出卡。只允许真实卷。
pub fn eject(card: &Card, platform: &dyn Platform) -> Result<()> {
    if card.kind != CardKind::Volume {
        return Err(CoreError::InvalidCard(crate::t!("clear.run.eject_folder")));
    }
    platform.eject(&card.root).map_err(|e| {
        tracing::warn!(
            "{}",
            crate::t!(
                "clear.run.eject_failed_log",
                root = card.root.display(),
                error = e
            )
        );
        CoreError::Platform(crate::t!("clear.run.eject_failed", error = e))
    })?;
    tracing::info!(
        "{}",
        crate::t!("clear.run.ejected", root = card.root.display())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rel: &str, size: u64) -> ClearFile {
        ClearFile {
            rel: rel.into(),
            size,
            modified: SystemTime::UNIX_EPOCH,
            ground: ClearGround::Culled {
                quick: QuickKey::new(size, b"", b""),
                proof: CulledProof {
                    alg: crate::config::HashAlgorithm::Blake3,
                    full_hash: String::new(),
                },
            },
        }
    }

    fn sample_of(files: &[ClearFile]) -> Vec<(String, u64)> {
        pick_sample(&files.iter().collect::<Vec<_>>())
            .into_iter()
            .map(|f| (f.rel.clone(), f.size))
            .collect()
    }

    #[test]
    fn sample_has_smallest_largest_and_at_most_eight_distinct_files() {
        let mut files: Vec<ClearFile> = (0..100)
            .map(|i| file(&format!("f{i:03}"), 100 + i))
            .collect();
        files.push(file("empty", 0));
        let picked = sample_of(&files);
        assert_eq!(picked.len(), SAMPLE_MAX_FILES);
        assert!(picked.contains(&("f000".into(), 100)), "最小的非空文件");
        assert!(picked.contains(&("f099".into(), 199)), "最大的文件");
        assert!(!picked.iter().any(|p| p.1 == 0));
        let names: HashSet<_> = picked.iter().map(|p| &p.0).collect();
        assert_eq!(names.len(), picked.len(), "不重复读同一个文件");
        // 不足 8 个时全部读。
        assert_eq!(sample_of(&files[..5]).len(), 5);
        assert!(sample_of(&[file("empty", 0)]).is_empty());
    }

    #[test]
    fn sample_respects_byte_budget_but_always_reads_something() {
        const MB: u64 = 1 << 20;
        let files = [
            file("small", 10 * MB),
            file("mid", 600 * MB),
            file("big", 900 * MB),
            file("huge", 4000 * MB),
        ];
        let picked = sample_of(&files);
        assert_eq!(
            picked,
            [
                ("small".to_string(), 10 * MB),
                ("big".to_string(), 900 * MB)
            ],
            "放不下 4 GB 的就取预算内最大的"
        );
        assert!(picked.iter().map(|p| p.1).sum::<u64>() <= SAMPLE_MAX_BYTES);
        // 全是超大视频：仍然读最小的那个。
        let videos = [file("a", 3000 * MB), file("b", 2000 * MB)];
        assert_eq!(sample_of(&videos), [("b".to_string(), 2000 * MB)]);
    }
}
