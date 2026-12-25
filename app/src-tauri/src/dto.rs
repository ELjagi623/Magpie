//! 发给前端的数据结构（JSON）。core 的类型不依赖 serde 的具体形状，这里做一层转换，
//! 以后替换界面时只需要对照这些结构。

pub mod clearing;
pub mod copying;
pub mod cull;
pub mod focus;
pub mod grouping;
pub mod library;
pub mod marks;
pub mod removal;
pub mod storage;
pub mod structure;
pub mod sync;

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, CardKind};
use cardcopy_core::clear::{
    ClearMode, ClearPlan, DeleteReport, Evaluation, FormatReport, UNCONFIRMED_LIST_LIMIT,
    Unconfirmed,
};
use cardcopy_core::config::{
    Config, HashAlgorithm, Layout, ManagementRule, default_detection_rules,
    default_management_rules, management_rule_verified,
};
use cardcopy_core::import::{FileAction, ImportEvent, ImportReport, Phase, Progress};
use cardcopy_core::logging::LogRecord;
use cardcopy_core::manifest::Session;
use cardcopy_core::plan::CardScan;
use cardcopy_core::scan::{Category, ExcludedItem, SourceFile, management_code, reason_text};
use cardcopy_platform::{DriveKind, format_serial};
use serde::{Deserialize, Serialize};

use self::clearing::{ClearBreakdownDto, ClearVerifyDto, breakdown_dto};
use self::structure::FolderTemplateDto;

pub fn layout_str(l: Layout) -> &'static str {
    match l {
        Layout::PreserveStructure => "preserve_structure",
        Layout::Flat => "flat",
    }
}

pub fn parse_layout(s: &str) -> Result<Layout, String> {
    match s {
        "preserve_structure" => Ok(Layout::PreserveStructure),
        "flat" => Ok(Layout::Flat),
        _ => Err(cardcopy_core::t!("app.input.bad_layout", value = s)),
    }
}

pub fn hash_str(h: HashAlgorithm) -> &'static str {
    match h {
        HashAlgorithm::Blake3 => "blake3",
        HashAlgorithm::Xxh3 => "xxh3",
        HashAlgorithm::Sha256 => "sha256",
    }
}

pub fn parse_hash(s: &str) -> Result<HashAlgorithm, String> {
    match s {
        "blake3" => Ok(HashAlgorithm::Blake3),
        "xxh3" => Ok(HashAlgorithm::Xxh3),
        "sha256" => Ok(HashAlgorithm::Sha256),
        _ => Err(cardcopy_core::t!("app.input.bad_hash", value = s)),
    }
}

/// 前端传入的「不认识的文件」处理方式：省略或 `copy`（默认，一起拷贝）/ `skip`（本次不拷）。
/// 返回是否跳过。
pub fn parse_unknown_policy(s: Option<&str>) -> Result<bool, String> {
    match s {
        None | Some("copy") => Ok(false),
        Some("skip") => Ok(true),
        Some(other) => Err(cardcopy_core::t!("scan.preview.bad_policy", value = other)),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuleDto {
    pub name: String,
    pub path: String,
    pub enabled: bool,
}

/// 一条相机管理文件规则。提交设置时只需要 `pattern`、`reason_key`、`enabled`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManagementRuleDto {
    pub pattern: String,
    pub reason_key: String,
    pub enabled: bool,
    /// 原因说明（当前语言）。
    #[serde(default)]
    pub reason: String,
    /// 内置规则有没有在真实卡上见过；用户自定义的为 `null`。
    #[serde(default)]
    pub verified: Option<bool>,
}

fn management_rule_dto(r: &ManagementRule) -> ManagementRuleDto {
    ManagementRuleDto {
        pattern: r.pattern.clone(),
        reason_key: r.reason_key.clone(),
        enabled: r.enabled,
        reason: reason_text(management_code(&r.reason_key)),
        verified: management_rule_verified(r),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KnownCardDto {
    /// 显示用，`XXXX-XXXX`。
    pub serial: String,
    /// 移除时传回后端。
    pub serial_raw: u32,
    pub label: String,
    pub added_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SettingsDto {
    pub default_root: Option<String>,
    pub layout: &'static str,
    pub hash_algorithm: &'static str,
    pub detection_rules: Vec<RuleDto>,
    /// 「恢复默认规则」用。
    pub default_rules: Vec<RuleDto>,
    /// 不拷贝的相机管理文件规则。
    pub management_rules: Vec<ManagementRuleDto>,
    pub default_management_rules: Vec<ManagementRuleDto>,
    pub known_cards: Vec<KnownCardDto>,
    /// 给 DNG 打标：`ask`（第一次时问）/ `allow` / `deny`。
    pub dng_sidecar: &'static str,
    /// 界面语言：`en`（默认）或 `zh`。用 `set_language` 修改。
    pub language: String,
    /// 项目文件夹的结构模板。
    pub folder_templates: Vec<FolderTemplateDto>,
    /// 新建项目默认用的模板 id；空串表示按 `layout`。
    pub default_template: String,
}

/// 设置页提交的内容。
#[derive(Debug, Clone, Deserialize)]
pub struct SettingsInput {
    pub default_root: Option<String>,
    pub layout: String,
    pub hash_algorithm: String,
    pub detection_rules: Vec<RuleDto>,
    /// 省略时保持原有的相机管理文件规则不变。
    #[serde(default)]
    pub management_rules: Option<Vec<ManagementRuleDto>>,
    /// 省略时保持原有选择不变。
    #[serde(default)]
    pub dng_sidecar: Option<String>,
    /// 省略时保持原有的结构模板不变。
    #[serde(default)]
    pub folder_templates: Option<Vec<FolderTemplateDto>>,
    /// 省略时保持不变；空串表示不用模板。
    #[serde(default)]
    pub default_template: Option<String>,
}

pub fn parse_dng_choice(value: &str) -> Result<Option<bool>, String> {
    match value {
        "ask" => Ok(None),
        "allow" => Ok(Some(true)),
        "deny" => Ok(Some(false)),
        _ => Err(cardcopy_core::t!("mark.error.bad_request")),
    }
}

fn dng_choice_str(value: Option<bool>) -> &'static str {
    match value {
        None => "ask",
        Some(true) => "allow",
        Some(false) => "deny",
    }
}

pub fn settings_dto(cfg: &Config) -> SettingsDto {
    // 内置规则没改过的默认名称按当前语言显示；用户起的名字原样显示。
    let rule = |r: &cardcopy_core::config::DetectionRule| RuleDto {
        name: cardcopy_core::config::display_rule_name(&r.name),
        path: r.path.clone(),
        enabled: r.enabled,
    };
    SettingsDto {
        language: cfg.language.clone(),
        folder_templates: cfg.folder_templates.iter().map(Into::into).collect(),
        default_template: cfg.default_template.clone().unwrap_or_default(),
        dng_sidecar: dng_choice_str(cfg.dng_sidecar),
        default_root: cfg.copy_root_hint().map(|p| p.display().to_string()),
        layout: layout_str(cfg.layout),
        hash_algorithm: hash_str(cfg.hash_algorithm),
        detection_rules: cfg.detection_rules.iter().map(rule).collect(),
        default_rules: default_detection_rules().iter().map(rule).collect(),
        management_rules: cfg
            .management_rules
            .iter()
            .map(management_rule_dto)
            .collect(),
        default_management_rules: default_management_rules()
            .iter()
            .map(management_rule_dto)
            .collect(),
        known_cards: cfg
            .known_cards
            .iter()
            .map(|k| KnownCardDto {
                serial: format_serial(k.volume_serial),
                serial_raw: k.volume_serial,
                label: k.label.clone(),
                added_at: k.added_at.clone(),
            })
            .collect(),
    }
}

/// 手动添加素材卡的结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ManualAddDto {
    /// 列表中这张卡的 key（界面据此选中它）。
    pub card_key: String,
    /// 是否作为整张卡记住了指纹（否则为一次性来源）。
    pub remembered: bool,
    /// 本次新登记（之前没记住过）。
    pub newly_remembered: bool,
    /// 系统报告为固定磁盘，界面需额外提醒。
    pub fixed_disk: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CardDto {
    /// 卡在本次运行中的唯一标识（盘符/路径 + 指纹）。
    pub key: String,
    /// `volume` 或 `virtual`。
    pub kind: &'static str,
    pub root: String,
    pub label: String,
    pub serial: Option<String>,
    pub fs_type: Option<String>,
    /// `removable` / `fixed` / …；虚拟卡为空。
    pub drive_kind: Option<&'static str>,
    pub total_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
    pub matched_by: Vec<String>,
    /// 这张卡没有唯一序列号，可能与其它卡混淆。
    pub identity_weak: bool,
    /// 弱身份原因代码：`zero_serial` / `duplicate_serial` / `ambiguous_known`。
    pub identity_weak_reason: Option<&'static str>,
    /// 本次插卡的卡会话号。
    pub card_session_id: Option<u64>,
    /// 卡内素材文件数；`None` 表示还在统计。
    pub file_count: Option<usize>,
    pub files_bytes: Option<u64>,
    pub stats_error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CardStats {
    pub file_count: Option<usize>,
    pub files_bytes: Option<u64>,
    pub error: Option<String>,
}

pub fn card_key(card: &Card) -> String {
    format!("{}|{}", card.root.display(), card.fingerprint())
}

pub fn card_dto(card: &Card, stats: &CardStats) -> CardDto {
    let v = card.volume.as_ref();
    CardDto {
        key: card_key(card),
        kind: match card.kind {
            CardKind::Volume => "volume",
            CardKind::Virtual => "virtual",
        },
        root: card.root.display().to_string(),
        label: card.label.clone(),
        serial: card.serial.map(format_serial),
        fs_type: v.map(|v| v.fs_type.clone()),
        drive_kind: v.map(|v| match v.kind {
            DriveKind::Removable => "removable",
            DriveKind::Fixed => "fixed",
            DriveKind::Remote => "remote",
            DriveKind::CdRom => "cdrom",
            DriveKind::RamDisk => "ramdisk",
            DriveKind::Unknown => "unknown",
        }),
        total_bytes: v.map(|v| v.total_bytes),
        used_bytes: v.map(|v| v.used_bytes()),
        matched_by: card.basis_texts(),
        identity_weak: card.identity_weak(),
        identity_weak_reason: card.weak_reason().map(|r| r.code()),
        card_session_id: card.session_id(),
        file_count: stats.file_count,
        files_bytes: stats.files_bytes,
        stats_error: stats.error.clone(),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LogDto {
    pub seq: u64,
    /// `HH:MM:SS`
    pub time: String,
    /// `DEBUG` / `INFO` / `WARN` / `ERROR`
    pub level: &'static str,
    pub message: String,
}

pub fn log_dto(seq: u64, r: &LogRecord) -> LogDto {
    LogDto {
        seq,
        time: r.time.format("%H:%M:%S").to_string(),
        level: r.level.as_str(),
        message: r.message.clone(),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct InitDto {
    pub version: &'static str,
    pub default_root: Option<String>,
    /// 当前存储位置和预设的状态。
    pub storage: storage::StorageDto,
    pub layout: &'static str,
    pub hash_algorithm: &'static str,
    /// 今天，`YYYY-MM-DD`（日期选择器的默认值）。
    pub today: String,
    pub cards: Vec<CardDto>,
    pub job_running: bool,
    /// 正在进行的拷贝（界面重新加载后据此恢复）；没有或还在准备时为 `null`。
    pub copy: Option<copying::CopyJobDto>,
    /// 界面语言：`zh` 或 `en`。
    pub language: String,
    pub config_file: String,
    pub log_dir: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PreviewDto {
    pub ok: bool,
    pub path: Option<String>,
    pub folder_name: Option<String>,
    /// 同名文件夹已存在。
    pub exists: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportEventDto {
    /// 计划定下来了，马上开始拷。
    Started {
        job: copying::CopyJobDto,
    },
    Phase {
        phase: &'static str,
    },
    Progress {
        phase: &'static str,
        files_done: usize,
        files_total: usize,
        bytes_done: u64,
        bytes_total: u64,
        current_file: String,
        /// 当前文件写到哪里（完整路径）；还没定时为 `null`。
        current_dest: Option<String>,
        bytes_per_sec: f64,
        eta_secs: Option<f64>,
        /// 整个任务用了多久，不含暂停的时间。
        elapsed_secs: f64,
    },
    /// 真的停下来了 / 又开始了。
    Paused {
        paused: bool,
    },
    FileFailed {
        source: String,
        reason: String,
    },
}

fn phase_str(p: Phase) -> &'static str {
    match p {
        Phase::Scanning => "scanning",
        Phase::Copying => "copying",
        Phase::Verifying => "verifying",
        Phase::Finishing => "finishing",
        Phase::Discarding => "discarding",
    }
}

pub fn import_event_dto(e: &ImportEvent) -> ImportEventDto {
    match e {
        ImportEvent::PhaseStarted(p) => ImportEventDto::Phase {
            phase: phase_str(*p),
        },
        ImportEvent::Progress(Progress {
            phase,
            files_done,
            files_total,
            bytes_done,
            bytes_total,
            current_file,
            current_dest,
            bytes_per_sec,
            eta_secs,
            elapsed_secs,
        }) => ImportEventDto::Progress {
            phase: phase_str(*phase),
            files_done: *files_done,
            files_total: *files_total,
            bytes_done: *bytes_done,
            bytes_total: *bytes_total,
            current_file: current_file.clone(),
            bytes_per_sec: *bytes_per_sec,
            eta_secs: *eta_secs,
            current_dest: current_dest.as_ref().map(|p| p.display().to_string()),
            elapsed_secs: *elapsed_secs,
        },
        ImportEvent::Paused(paused) => ImportEventDto::Paused { paused: *paused },
        ImportEvent::FileFailed { source, reason } => ImportEventDto::FileFailed {
            source: source.clone(),
            reason: reason.clone(),
        },
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FailureDto {
    /// 在 `ReportDto.targets` 中的下标。
    pub target: usize,
    pub source: String,
    pub dest: Option<String>,
    pub reason: String,
}

/// 本次没有拷贝的一项。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ExcludedDto {
    /// 卡上相对路径；目录以 `/` 结尾。
    pub source: String,
    /// `management` / `system` / `unknown_skipped`。
    pub category: &'static str,
    /// 稳定代码，如 `exclude.management.fuji_database`。
    pub reason_code: &'static str,
    pub reason: String,
    pub size: u64,
}

fn excluded_dto(x: &ExcludedItem) -> ExcludedDto {
    ExcludedDto {
        source: x.rel.clone(),
        category: x.category.as_str(),
        reason_code: x.reason_code,
        reason: x.reason(),
        size: x.size,
    }
}

/// 扫描预览里的一个文件。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ScanFileDto {
    pub source: String,
    pub size: u64,
    /// 不拷贝的原因代码；素材和不认识的文件为 `null`。
    pub reason_code: Option<&'static str>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ScanCategoryDto {
    pub count: usize,
    pub bytes: u64,
    pub files: Vec<ScanFileDto>,
}

impl ScanCategoryDto {
    fn push(&mut self, source: &str, size: u64, reason_code: Option<&'static str>) {
        self.count += 1;
        self.bytes += size;
        self.files.push(ScanFileDto {
            source: source.to_string(),
            size,
            reason_code,
            reason: reason_code.map(reason_text),
        });
    }
}

/// 开始拷贝前的扫描结果：卡上的文件分成四类。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ScanPreviewDto {
    pub card_key: String,
    pub card_session_id: Option<u64>,
    /// 素材：一定拷贝。
    pub media: ScanCategoryDto,
    /// 相机管理文件：不拷贝。
    pub management: ScanCategoryDto,
    /// 系统项和符号链接：不拷贝。
    pub system: ScanCategoryDto,
    /// 不认识的文件：默认拷贝，用户可选不拷。
    pub unknown: ScanCategoryDto,
}

pub fn scan_preview_dto(card: &Card, scan: &CardScan) -> ScanPreviewDto {
    let mut out = ScanPreviewDto {
        card_key: card_key(card),
        card_session_id: card.session_id(),
        media: ScanCategoryDto::default(),
        management: ScanCategoryDto::default(),
        system: ScanCategoryDto::default(),
        unknown: ScanCategoryDto::default(),
    };
    for SourceFile {
        rel,
        size,
        category,
        ..
    } in &scan.result.files
    {
        match category {
            Category::Media => out.media.push(rel, *size, None),
            Category::Unknown => out.unknown.push(rel, *size, None),
            Category::Management(code) => out.management.push(rel, *size, Some(code)),
        }
    }
    for s in &scan.result.system {
        out.system.push(&s.rel, s.size, Some(s.reason_code));
    }
    out
}

/// 一个目标文件夹的结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TargetReportDto {
    pub path: String,
    pub files: usize,
    pub bytes: u64,
    pub verified_files: usize,
    pub failed: usize,
    /// 进了这个文件夹的文件（相对该文件夹），按路径排序。
    pub file_list: Vec<String>,
}

/// 一次拷贝的记录（校验清单）摘要。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionSummaryDto {
    pub session_id: String,
    /// RFC 3339。
    pub started_at: String,
    /// `verified` / `verify_failed`。
    pub status: String,
    /// 项目文件夹（拷贝时的路径）。
    pub targets: Vec<String>,
    pub files: usize,
    pub bytes: u64,
    pub card_root: String,
    pub card_label: String,
    pub card_serial: Option<String>,
}

pub fn session_summary_dto(s: &Session) -> SessionSummaryDto {
    SessionSummaryDto {
        session_id: s.session_id.clone(),
        started_at: s.started_at.clone(),
        status: s.status.clone(),
        targets: s.targets.iter().map(|t| t.path.clone()).collect(),
        files: s.summary.source_files,
        bytes: s.summary.source_bytes,
        card_root: s.card.root.clone(),
        card_label: s.card.label.clone(),
        card_serial: s.card.serial.clone(),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReportDto {
    /// 这次拷贝的记录号，用于定位校验清单。
    pub session_id: String,
    /// 第一个项目文件夹。
    pub project_dir: String,
    /// 本次写入的全部项目文件夹及各自的结果。
    pub targets: Vec<TargetReportDto>,
    /// 本次没有拷贝的项及原因。
    pub excluded: Vec<ExcludedDto>,
    /// 校验清单文件（在软件数据目录里）。
    pub manifest_path: String,
    pub all_verified: bool,
    pub source_files: usize,
    pub source_bytes: u64,
    pub verified_files: usize,
    pub verified_bytes: u64,
    pub copied: usize,
    pub skipped_identical: usize,
    pub resumed: usize,
    pub already_verified: usize,
    pub failures: Vec<FailureDto>,
    /// 这次拷贝属于哪一次插卡。
    pub card_session_id: Option<u64>,
}

pub fn report_dto(r: &ImportReport) -> ReportDto {
    ReportDto {
        session_id: r.session_id.clone(),
        project_dir: r.project_dir().display().to_string(),
        targets: r
            .target_summaries()
            .into_iter()
            .enumerate()
            .map(|(index, t)| TargetReportDto {
                file_list: {
                    let mut files: Vec<String> = r
                        .entries
                        .iter()
                        .filter(|e| e.target == index)
                        .filter_map(|e| e.dest.clone())
                        .collect();
                    files.sort();
                    files
                },
                path: t.path.display().to_string(),
                files: t.files,
                bytes: t.bytes,
                verified_files: t.verified_files,
                failed: t.failed,
            })
            .collect(),
        excluded: r.excluded.iter().map(excluded_dto).collect(),
        manifest_path: r.manifest_path.display().to_string(),
        all_verified: r.all_verified(),
        source_files: r.source_files,
        source_bytes: r.source_bytes,
        verified_files: r.verified_files,
        verified_bytes: r.verified_bytes,
        copied: r.count(FileAction::Copied),
        skipped_identical: r.count(FileAction::SkippedIdentical),
        resumed: r.count(FileAction::Resumed),
        already_verified: r.count(FileAction::AlreadyVerified),
        card_session_id: r.card_session_id,
        failures: r
            .failures
            .iter()
            .map(|f| FailureDto {
                target: f.target,
                source: f.source.clone(),
                dest: f.dest.clone(),
                reason: f.reason.clone(),
            })
            .collect(),
    }
}

/// 一次拷贝任务结束。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FinishedDto {
    /// 拷贝流程正常走完（校验是否通过看 `report.all_verified`）。
    pub completed: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    /// 中止原因的稳定代码，如 `import.card_removed`。
    pub error_code: Option<&'static str>,
    pub report: Option<ReportDto>,
    /// 用户取消时：删了多少、哪些没删。
    pub discard: Option<copying::DiscardDto>,
}

// ---------- 清卡 ----------

/// 前端传入：`delete`（删除素材文件）或 `format`（快速格式化）。
pub fn parse_clear_mode(s: &str) -> Result<ClearMode, String> {
    match s {
        "delete" => Ok(ClearMode::DeleteFiles),
        "format" => Ok(ClearMode::QuickFormat),
        _ => Err(cardcopy_core::t!("app.input.bad_clear_mode", value = s)),
    }
}

pub fn clear_mode_str(m: ClearMode) -> &'static str {
    match m {
        ClearMode::DeleteFiles => "delete",
        ClearMode::QuickFormat => "format",
    }
}

/// 清卡方式的名称（当前语言，写日志用）。
pub fn clear_mode_label(m: ClearMode) -> String {
    match m {
        ClearMode::DeleteFiles => cardcopy_core::t!("app.clear_mode.delete"),
        ClearMode::QuickFormat => cardcopy_core::t!("app.clear_mode.format"),
    }
}

/// 卡上一个和校验清单对不上的文件。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UnconfirmedDto {
    pub source: String,
    /// `added`（没校验过）/ `changed`（校验后改动过）/ `missing`（卡上找不到）。
    pub kind: &'static str,
    /// 给用户看的说明。
    pub reason: String,
}

fn unconfirmed_dtos(list: &[Unconfirmed]) -> Vec<UnconfirmedDto> {
    list.iter()
        .take(UNCONFIRMED_LIST_LIMIT)
        .map(|u| UnconfirmedDto {
            source: u.rel.clone(),
            kind: u.kind.code(),
            reason: u.kind.describe(),
        })
        .collect()
}

/// 清卡被拒绝或中止的原因（`start_clear` 的错误值）。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClearErrorDto {
    /// 稳定代码，如 `clear.refused.session_ended`。
    pub code: &'static str,
    pub message: String,
    /// 不含文件列表的原因（界面另外用 `unconfirmed` 列出文件时显示它）。
    pub summary: String,
    /// 对不上清单的文件总数。
    pub unconfirmed_count: usize,
    /// 其中前 20 个。
    pub unconfirmed: Vec<UnconfirmedDto>,
}

impl ClearErrorDto {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        ClearErrorDto {
            code,
            summary: message.clone(),
            message,
            unconfirmed_count: 0,
            unconfirmed: Vec::new(),
        }
    }
}

/// 护栏拒绝时只取原因（界面自己加「不能清卡」标题），其它错误取完整说明。
pub fn clear_error_dto(e: &CoreError) -> ClearErrorDto {
    match e {
        CoreError::ClearRefused(r) => ClearErrorDto {
            code: r.code,
            message: r.message.clone(),
            summary: r.summary.clone(),
            unconfirmed_count: r.unconfirmed.len(),
            unconfirmed: unconfirmed_dtos(&r.unconfirmed),
        },
        other => ClearErrorDto::new(other.code(), other.to_string()),
    }
}

/// 清卡确认对话框的内容。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClearPreviewDto {
    pub mode: &'static str,
    /// 安全检查通过。
    pub allowed: bool,
    /// 不允许时的原因。
    pub reason: Option<String>,
    /// 不含文件列表的原因（另外用 `unconfirmed` 列出文件时显示它）。
    pub reason_summary: Option<String>,
    /// 不允许时的稳定代码。
    pub reason_code: Option<&'static str>,
    /// 卡上没有确认备份的文件总数：删除模式保留，格式化一并清掉。
    pub unconfirmed_count: usize,
    /// 其中前 20 个。
    pub unconfirmed: Vec<UnconfirmedDto>,
    /// `volume` / `virtual`
    pub kind: Option<&'static str>,
    pub root: Option<String>,
    pub label: Option<String>,
    pub serial: Option<String>,
    pub fs_type: Option<String>,
    pub capacity: Option<u64>,
    pub file_count: usize,
    pub total_bytes: u64,
    /// 需要勾选确认的额外警告。
    pub extra_warning: Option<String>,
    /// 弱身份卡：执行前会抽样重读卡上文件。
    pub identity_weak: bool,
    /// 这份预检说的是哪张卡。
    pub card_key: Option<String>,
    /// 各类数量（护栏就没通过时为 `null`）。
    pub breakdown: Option<ClearBreakdownDto>,
    /// 还能做多少完整核实。
    pub verify: Option<ClearVerifyDto>,
}

impl ClearPreviewDto {
    pub fn refused(mode: ClearMode, error: ClearErrorDto) -> Self {
        ClearPreviewDto {
            mode: clear_mode_str(mode),
            allowed: false,
            reason: Some(error.message),
            reason_summary: Some(error.summary),
            reason_code: Some(error.code),
            unconfirmed_count: error.unconfirmed_count,
            unconfirmed: error.unconfirmed,
            kind: None,
            root: None,
            label: None,
            serial: None,
            fs_type: None,
            capacity: None,
            file_count: 0,
            total_bytes: 0,
            extra_warning: None,
            identity_weak: false,
            card_key: None,
            breakdown: None,
            verify: None,
        }
    }
}

/// 护栏通过、但按文件判断没有可清的（删除模式）：带上卡信息和各类数量。
pub fn clear_refused_dto(
    mode: ClearMode,
    card: &Card,
    error: ClearErrorDto,
    evaluation: &Evaluation,
) -> ClearPreviewDto {
    let volume = card
        .volume
        .as_ref()
        .filter(|_| card.kind == CardKind::Volume);
    ClearPreviewDto {
        kind: Some(if card.kind == CardKind::Volume {
            "volume"
        } else {
            "virtual"
        }),
        root: Some(card.root.display().to_string()),
        label: Some(card.label.clone()),
        serial: volume.map(|v| format_serial(v.serial)),
        fs_type: volume.map(|v| v.fs_type.clone()),
        capacity: volume.map(|v| v.total_bytes),
        breakdown: Some(breakdown_dto(&evaluation.breakdown)),
        ..ClearPreviewDto::refused(mode, error)
    }
}

pub fn clear_preview_dto(plan: &ClearPlan) -> ClearPreviewDto {
    let is_volume = plan.card.kind == CardKind::Volume;
    ClearPreviewDto {
        mode: clear_mode_str(plan.mode),
        allowed: true,
        reason: None,
        reason_summary: None,
        reason_code: None,
        unconfirmed_count: plan.unconfirmed.len(),
        unconfirmed: unconfirmed_dtos(&plan.unconfirmed),
        kind: Some(if is_volume { "volume" } else { "virtual" }),
        root: Some(plan.card.root.display().to_string()),
        label: Some(plan.card.label.clone()),
        serial: is_volume.then(|| format_serial(plan.volume.serial)),
        fs_type: is_volume.then(|| plan.volume.fs_type.clone()),
        capacity: is_volume.then_some(plan.volume.total_bytes),
        file_count: plan.file_count,
        total_bytes: plan.total_bytes,
        extra_warning: plan.extra_warning.clone(),
        identity_weak: plan.weak,
        card_key: Some(card_key(&plan.card)),
        breakdown: Some(breakdown_dto(&plan.breakdown)),
        verify: None,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClearProgressDto {
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SkippedDto {
    pub source: String,
    pub reason: String,
}

/// 清卡结束。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClearFinishedDto {
    pub mode: &'static str,
    /// 全部成功（删除模式：没有失败项；跳过的文件不算失败）。
    pub ok: bool,
    pub error: Option<String>,
    /// 不含文件列表的出错原因。
    pub error_summary: Option<String>,
    /// 出错时的稳定代码。
    pub error_code: Option<&'static str>,
    /// 被拒绝时对不上清单的文件总数与前 20 个。
    pub unconfirmed_count: usize,
    pub unconfirmed: Vec<UnconfirmedDto>,
    /// 删除模式：卡上有、但不在本次校验清单里而保留的文件。
    pub kept: Vec<SkippedDto>,
    pub card_key: String,
    pub root: String,
    pub deleted: usize,
    pub deleted_bytes: u64,
    pub skipped: Vec<SkippedDto>,
    pub failed: Vec<SkippedDto>,
    pub new_serial: Option<String>,
    pub fingerprint_updated: bool,
    /// 真实卡可以安全弹出。
    pub can_eject: bool,
    #[serde(skip)]
    is_volume: bool,
}

impl ClearFinishedDto {
    pub fn new(plan: &ClearPlan) -> Self {
        ClearFinishedDto {
            mode: clear_mode_str(plan.mode),
            ok: false,
            error: None,
            error_summary: None,
            error_code: None,
            unconfirmed_count: 0,
            unconfirmed: Vec::new(),
            kept: Vec::new(),
            card_key: card_key(&plan.card),
            root: plan.card.root.display().to_string(),
            deleted: 0,
            deleted_bytes: 0,
            skipped: Vec::new(),
            failed: Vec::new(),
            new_serial: None,
            fingerprint_updated: false,
            can_eject: false,
            is_volume: plan.card.kind == CardKind::Volume,
        }
    }

    pub fn apply_error(&mut self, e: &CoreError) {
        let error = clear_error_dto(e);
        self.ok = false;
        self.error = Some(error.message);
        self.error_summary = Some(error.summary);
        self.error_code = Some(error.code);
        self.unconfirmed_count = error.unconfirmed_count;
        self.unconfirmed = error.unconfirmed;
    }

    pub fn apply_delete(&mut self, r: &DeleteReport) {
        let conv = |v: &[(String, String)]| {
            v.iter()
                .map(|(s, r)| SkippedDto {
                    source: s.clone(),
                    reason: r.clone(),
                })
                .collect()
        };
        self.ok = r.failed.is_empty();
        self.deleted = r.deleted;
        self.deleted_bytes = r.deleted_bytes;
        self.skipped = conv(&r.skipped);
        self.failed = conv(&r.failed);
        self.kept = conv(&r.kept);
        self.can_eject = self.is_volume;
    }

    pub fn apply_format(&mut self, r: &FormatReport) {
        self.ok = true;
        self.new_serial = Some(format_serial(r.new_serial));
        self.fingerprint_updated = r.fingerprint_updated;
        self.can_eject = true;
    }
}
