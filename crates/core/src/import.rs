//! 拷贝 + 校验引擎：按拷贝计划（[`crate::plan`]）执行
//! 续传规划 → 空间检查 → 同名处理 → 拷贝 → 校验 → 保存清单。
//! 一个计划可以写多个项目文件夹，进度、空间预检、续传、重试和报告都覆盖整个计划。
//!
//! 安全约定：
//! - 对卡只读：源文件只用只读方式打开，绝不写入或删除。
//! - 绝不覆盖目标位置已有的文件：先写 `.cardcopy-part` 临时文件，刷盘后用「目标存在即失败」的
//!   重命名转正；同名不同内容的文件自动加后缀。
//! - 校验绕过系统缓存重新读取目标文件，与拷贝时边读边算的源文件哈希比对。
//! - 单个文件失败不影响其它文件，但会明确列出；卡被拔出、目标盘写满则整体中止。
//! - **弱身份卡**（见 [`crate::identity`]，如序列号 `0000-0000`）按序列号认不出换卡，另外要求：
//!   每次打开卡上文件时大小和修改时间与扫描结果一致、介质变化计数和卡会话没变，读完后再查
//!   一次；任何一项不符整体中止（不会有换上来那张卡的内容被转正）。续传时，日志里记为
//!   「已拷完」的文件要重新读卡算哈希，与日志一致才复用，否则按新文件处理，不覆盖已有文件。
//!   强身份卡维持原有行为。
//! - **项目文件夹里只放素材**：清单、续传日志、隔离的坏文件都在数据目录；目标位置只在拷贝
//!   过程中短暂出现 `.cardcopy-part`（原子重命名要求同一个卷）。
//! - **一套文件同一个后缀**：同一次拍摄的 RAW、JPG、sidecar（见 [`crate::plan::ShotKey`]）
//!   重名时整组用同一个序号 n（0 表示不加）：n 从 0 递增，任一成员与已有文件内容不同
//!   （或本次已占用）就整组换下一个 n；内容相同的成员跳过，空缺的拷贝。续传时沿用这组
//!   已经用过的序号。
//! - **不同的拍摄不共用主文件名**：不同目录里编号相同的两次拍摄放进同一个文件夹时，后一次
//!   加后缀，哪怕扩展名不同（否则一次的 RAW 会和另一次的 JPG 凑成一对）。
//! - **子文件夹**：计划里要求的（[`CopyPlan::folders`]）在空间检查之后、拷第一个文件之前
//!   建好，和拷贝途中建的一样记进续传日志；取消时空了就删，本来就有的不动。
//! - **暂停、取消**：见 [`crate::control`]。取消并删除时只删这个任务自己写的文件（见
//!   [`crate::discard`]）；归属记在续传日志里，拷完一个记一个，任务做完就清掉。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use cardcopy_platform::{
    Platform, VolumeInfo, file_stat, format_serial, open_uncached, rename_no_replace,
};
use chrono::{DateTime, Datelike, Local};

use crate::card::{Card, CardKind, human_bytes};
use crate::config::{Config, HashAlgorithm, Layout};
use crate::control::{CopyControl, Written};
use crate::diag::describe_io;
use crate::discard::{Discard, DiscardReport, OwnFile};
use crate::fs_util::comparable_path;
use crate::hash::Hasher;
use crate::identity::media_changed;
use crate::journal::{Journal, JournalRecord, JournalState, WrittenAs, journal_path, mtime_ns};
use crate::localcopy::{LocalCopy, hosted_on_card};
use crate::manifest::{
    self, CardRecord, ExcludedRecord, FailureRecord, FileRecord, Session, Summary, TargetRecord,
};
use crate::plan::{CopyItem, CopyPlan, ShotKey, UnknownPolicy};
use crate::quarantine;
use crate::records::{CopyRecorder, VerifiedFile};
use crate::scan::{ExcludedItem, ScanRules, SourceFile, join_rel, shot_stem, with_suffix};
use crate::{CoreError, Result};

/// 临时文件后缀。
pub const PART_SUFFIX: &str = ".cardcopy-part";
/// 空间检查时额外预留的余量。
pub const SPACE_MARGIN: u64 = 64 * 1024 * 1024;
const BUF_SIZE: usize = 4 * 1024 * 1024;
/// 出错信息里说明是哪一步出的错（语言文件里的键，显示时翻译）。
const STAGE_OPEN_SOURCE: &str = "import.stage.open_source";
const STAGE_READ_SOURCE: &str = "import.stage.read_source";
const STAGE_READ_DEST: &str = "import.stage.read_dest";
const STAGE_CREATE_DIRS: &str = "import.stage.create_dirs";
const STAGE_CLEAN_TMP: &str = "import.stage.clean_tmp";
/// 临时文件转正：没有权限时只算这个文件失败（多是杀毒软件占用），不整体中止。
const STAGE_PROMOTE: &str = "import.stage.promote";
const STAGE_CREATE_TMP: &str = "import.stage.create_tmp";
const STAGE_WRITE: &str = "import.stage.write";
const STAGE_SET_MTIME: &str = "import.stage.set_mtime";
const STAGE_FLUSH: &str = "import.stage.flush";
const MAX_SUFFIX: u32 = 9999;
/// 开始拷贝时日志里最多逐条列出多少个不拷贝的项（完整清单在报告和清单文件里）。
const EXCLUDED_LOG_LIMIT: usize = 200;

/// 读取卡上文件出错时的最多尝试次数（读卡器接触不良时重试常常就能读出来）。
const READ_ATTEMPTS: u32 = 3;
/// 临时文件转正被拒绝时的重试次数（杀毒软件扫描新文件时会短暂占用）。
const RENAME_ATTEMPTS: u32 = 5;
/// 暂停期间隔多久确认一次卡还在。
const PAUSE_CHECK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub layout: Layout,
    pub hash_algorithm: HashAlgorithm,
    /// 扫描与分类规则（生成计划时用）。
    pub rules: ScanRules,
    /// 「不认识的文件」怎么处理（生成计划时用）。
    pub unknown_policy: UnknownPolicy,
    /// 软件的数据目录：清单、续传日志、隔离的坏文件、拷贝记录都放这里。
    pub data_dir: PathBuf,
    /// 当前的存储根目录（拷贝记录按它记本地文件的位置）。
    pub storage_root: Option<PathBuf>,
    /// 目标里哪些是调用方刚为这个任务新建的（取消时空了就删掉）。
    pub new_targets: Vec<PathBuf>,
    /// 故障注入，仅供自动化测试模拟坏道、满盘等；正常使用为 `None`。
    #[doc(hidden)]
    pub faults: Option<Arc<FaultInjection>>,
}

impl ImportOptions {
    pub fn from_config(cfg: &Config, data_dir: impl Into<PathBuf>) -> Self {
        ImportOptions {
            layout: cfg.layout,
            hash_algorithm: cfg.hash_algorithm,
            rules: ScanRules::from_config(cfg),
            unknown_policy: UnknownPolicy::default(),
            data_dir: data_dir.into(),
            // 用预设时调用方要换成当场解析出来的路径。
            storage_root: cfg.copy_root_hint(),
            new_targets: Vec::new(),
            faults: None,
        }
    }
}

/// 测试用故障注入。所有错误都用真实的 Windows 错误码构造，走和真实故障相同的处理路径。
#[doc(hidden)]
#[derive(Debug)]
pub struct FaultInjection {
    /// 卡上相对路径 → 还要失败几次读取（模拟坏道 / 接触不良，错误码 23）。
    pub read_errors: Mutex<HashMap<String, u32>>,
    /// 累计写入超过这个字节数后报「磁盘已满」（错误码 112）。
    pub disk_full_after: AtomicU64,
    written: AtomicU64,
    /// 处理到这个文件时 panic（模拟程序缺陷）。
    pub panic_on: Mutex<Option<String>>,
}

impl Default for FaultInjection {
    fn default() -> Self {
        FaultInjection {
            read_errors: Mutex::new(HashMap::new()),
            disk_full_after: AtomicU64::new(u64::MAX),
            written: AtomicU64::new(0),
            panic_on: Mutex::new(None),
        }
    }
}

impl FaultInjection {
    fn read_error(&self, rel: &str) -> Option<io::Error> {
        let mut m = self.read_errors.lock().unwrap();
        let left = m.get_mut(rel)?;
        if *left == 0 {
            return None;
        }
        *left -= 1;
        Some(io::Error::from_raw_os_error(23))
    }

    fn write(&self, n: u64) -> Option<io::Error> {
        let total = self.written.fetch_add(n, Ordering::Relaxed) + n;
        (total > self.disk_full_after.load(Ordering::Relaxed))
            .then(|| io::Error::from_raw_os_error(112))
    }

    fn maybe_panic(&self, rel: &str) {
        if self.panic_on.lock().unwrap().as_deref() == Some(rel) {
            panic!("fault injection: simulated bug while handling {rel}");
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Scanning,
    Copying,
    Verifying,
    Finishing,
    /// 取消：正在删掉这次任务写进电脑的文件。
    Discarding,
}

/// 进度快照。拷贝阶段的字节总数只计需要实际拷贝的文件。
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub phase: Phase,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: String,
    /// 当前文件写到哪里（完整路径）；还没定或不涉及写入时为 `None`。
    pub current_dest: Option<PathBuf>,
    pub bytes_per_sec: f64,
    pub eta_secs: Option<f64>,
    /// 整个任务到现在用了多久，不含暂停的时间。
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ImportEvent {
    PhaseStarted(Phase),
    Progress(Progress),
    FileFailed {
        source: String,
        reason: String,
    },
    /// 真的停下来了 / 又开始了。
    Paused(bool),
}

/// [`run_import_controlled`] 的结果。
#[derive(Debug)]
pub enum CopyOutcome {
    Finished(Box<ImportReport>),
    /// 用户取消，写下的文件按 [`crate::discard`] 的规则删掉了。
    Discarded(DiscardReport),
}

/// 从哪里知道要停。
#[derive(Clone, Copy)]
enum Signal<'a> {
    /// 停下，保留已拷的（命令行 Ctrl+C）。
    Stop(&'a AtomicBool),
    Control(&'a CopyControl),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    /// 本次拷贝。
    Copied,
    /// 目标已有内容完全相同的文件，跳过。
    SkippedIdentical,
    /// 上次中断前已拷完（续传日志记录），跳过拷贝，本次校验。
    Resumed,
    /// 之前已拷贝并校验通过，本次只核对存在与大小。
    AlreadyVerified,
    Failed,
}

impl FileAction {
    pub fn as_str(self) -> &'static str {
        match self {
            FileAction::Copied => "copied",
            FileAction::SkippedIdentical => "skipped_identical",
            FileAction::Resumed => "resumed",
            FileAction::AlreadyVerified => "already_verified",
            FileAction::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileEntry {
    /// 在 [`ImportReport::targets`] 中的下标。
    pub target: usize,
    pub source: String,
    pub dest: Option<String>,
    pub size: u64,
    pub modified: SystemTime,
    /// 源文件哈希。
    pub hash: Option<String>,
    pub action: FileAction,
    pub verified: bool,
    /// **本次任务**里卡上文件和本地文件两侧都实际读过（本地绕过缓存）、哈希一致时，记下
    /// 本地文件那一刻的样子。清卡只认它（见 [`crate::clear`]）。`verified` 为真但这里是
    /// `None` 的情况：靠续传日志沿用的结果、本地位置不支持绕过缓存读取等。
    pub confirmed: Option<LocalCopy>,
    /// 本次任务里读过卡上的这个文件。
    source_read: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub target: usize,
    pub source: String,
    pub dest: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct ImportReport {
    pub session_id: String,
    /// 本次写入的项目文件夹（与拷贝计划一致，至少一个）。
    pub targets: Vec<PathBuf>,
    pub card: Card,
    pub entries: Vec<FileEntry>,
    pub failures: Vec<Failure>,
    /// 本次没有拷贝的项及原因。
    pub excluded: Vec<ExcludedItem>,
    /// 计划要拷贝的文件数与字节数。
    pub source_files: usize,
    pub source_bytes: u64,
    pub verified_files: usize,
    pub verified_bytes: u64,
    /// 这次拷贝属于哪一次插卡（卡会话号）。清卡只对仍然有效的同一个会话放行。
    pub card_session_id: Option<u64>,
    /// 扫描和分类卡时用的规则（清卡前重新扫描时原样复用）。
    pub scan_rules: ScanRules,
    /// `entries` 里哈希使用的算法。
    pub hash_algorithm: HashAlgorithm,
    /// 这次拷贝的校验清单文件。
    pub manifest_path: PathBuf,
}

/// 一个目标文件夹的小结。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetSummary {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub verified_files: usize,
    pub failed: usize,
}

impl ImportReport {
    /// 第一个目标文件夹（单文件夹拷贝时就是项目文件夹）。
    pub fn project_dir(&self) -> &Path {
        self.targets.first().map_or(Path::new(""), PathBuf::as_path)
    }

    /// 按目标文件夹汇总。
    pub fn target_summaries(&self) -> Vec<TargetSummary> {
        let mut out: Vec<TargetSummary> = self
            .targets
            .iter()
            .map(|path| TargetSummary {
                path: path.clone(),
                files: 0,
                bytes: 0,
                verified_files: 0,
                failed: 0,
            })
            .collect();
        for e in &self.entries {
            if let Some(t) = out.get_mut(e.target) {
                t.files += 1;
                t.bytes += e.size;
                t.verified_files += usize::from(e.verified);
            }
        }
        for f in &self.failures {
            if let Some(t) = out.get_mut(f.target) {
                t.failed += 1;
            }
        }
        out
    }

    /// 校验 100% 通过：文件数、总字节数一致，且每个文件哈希一致。
    pub fn all_verified(&self) -> bool {
        self.failures.is_empty()
            && self.verified_files == self.source_files
            && self.verified_bytes == self.source_bytes
            && self.entries.iter().all(|e| e.verified)
    }

    pub fn count(&self, action: FileAction) -> usize {
        self.entries.iter().filter(|e| e.action == action).count()
    }
}

/// 目标文件夹所在卷的身份。
#[derive(Debug, Clone, PartialEq, Eq)]
struct TargetVolume {
    guid: Option<String>,
    serial: u32,
    total_bytes: u64,
}

impl TargetVolume {
    fn of(dir: &Path, platform: &dyn Platform) -> Result<Self> {
        let v = platform.volume_of(dir).map_err(|e| CoreError::io(dir, e))?;
        Ok(TargetVolume {
            guid: v.volume_guid,
            serial: v.serial,
            total_bytes: v.total_bytes,
        })
    }
}

/// `dir` 还在，而且还在 `volume` 那块盘上。
fn on_volume(dir: &Path, volume: &TargetVolume, platform: &dyn Platform) -> bool {
    dir.is_dir() && TargetVolume::of(dir, platform).is_ok_and(|now| now == *volume)
}

/// 在已经存在的 `base` 里面逐层建到 `dir`，新建的记进 `created`。`base` 自己不存在时返回
/// 错误，不创建它。
fn create_dirs_below(base: &Path, dir: &Path, created: &mut Vec<PathBuf>) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let parent = match dir.parent() {
        Some(parent) if dir != base && dir.starts_with(base) => parent,
        _ => return Err(io::ErrorKind::NotFound.into()),
    };
    create_dirs_below(base, parent, created)?;
    match fs::create_dir(dir) {
        Ok(()) => {
            created.push(dir.to_path_buf());
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
        Err(e) => Err(e),
    }
}

/// 检查目标位置不在源卡上。
pub fn check_destination(card: &Card, project_dir: &Path, platform: &dyn Platform) -> Result<()> {
    let reject = || CoreError::DestinationOnCard {
        dest: project_dir.to_path_buf(),
        card: card.root.clone(),
    };
    let card_root = comparable_path(&card.root);
    let dest = comparable_path(project_dir);
    match card.kind {
        CardKind::Virtual => {
            if dest.starts_with(&card_root) || card_root.starts_with(&dest) {
                return Err(reject());
            }
        }
        CardKind::Volume => {
            let vol = platform
                .volume_of(project_dir)
                .map_err(|e| CoreError::io(project_dir, e))?;
            if comparable_path(&vol.root) == card_root || dest.starts_with(&card_root) {
                return Err(reject());
            }
            // 目标卷其实是卡上的一个磁盘文件：往里写就是往卡上写。查不清时照常拷贝，
            // 清卡时按查不清拒绝（见 [`crate::localcopy`]）。
            if hosted_on_card(card, platform, &vol.root) == Ok(true) {
                return Err(reject());
            }
        }
    }
    Ok(())
}

/// 数据目录不能在素材卡上（对卡只读）。
fn check_data_dir(card: &Card, data_dir: &Path, platform: &dyn Platform) -> Result<()> {
    let card_root = comparable_path(&card.root);
    let data = comparable_path(data_dir);
    let on_card_volume = card.kind == CardKind::Volume
        && platform
            .volume_of(data_dir)
            .is_ok_and(|v| comparable_path(&v.root) == card_root);
    if on_card_volume || data.starts_with(&card_root) {
        return Err(CoreError::DestinationOnCard {
            dest: data_dir.to_path_buf(),
            card: card.root.clone(),
        });
    }
    Ok(())
}

/// 按计划执行一次完整的「拷贝 + 校验」，目标项目文件夹须已创建。
///
/// `on_event` 在调用线程上同步回调；`cancel` 置为 true 后会在当前数据块结束时停止，
/// 已完成的文件保留在续传日志中，下次可继续。
pub fn run_import(
    card: &Card,
    plan: &CopyPlan,
    opts: &ImportOptions,
    platform: &dyn Platform,
    on_event: &mut dyn FnMut(&ImportEvent),
    cancel: &AtomicBool,
) -> Result<ImportReport> {
    match run(card, plan, opts, platform, on_event, Signal::Stop(cancel))? {
        CopyOutcome::Finished(report) => Ok(*report),
        CopyOutcome::Discarded(_) => Err(CoreError::Cancelled),
    }
}

/// 同 [`run_import`]，可以暂停、继续；取消时删掉这个任务写进电脑的文件。
pub fn run_import_controlled(
    card: &Card,
    plan: &CopyPlan,
    opts: &ImportOptions,
    platform: &dyn Platform,
    on_event: &mut dyn FnMut(&ImportEvent),
    control: &CopyControl,
) -> Result<CopyOutcome> {
    run(
        card,
        plan,
        opts,
        platform,
        on_event,
        Signal::Control(control),
    )
}

fn run(
    card: &Card,
    plan: &CopyPlan,
    opts: &ImportOptions,
    platform: &dyn Platform,
    on_event: &mut dyn FnMut(&ImportEvent),
    signal: Signal<'_>,
) -> Result<CopyOutcome> {
    let started_at = Local::now();
    let session_id = format!(
        "{}-{}",
        started_at.format("%Y%m%d-%H%M%S-%3f"),
        card.fingerprint()
    );
    tracing::info!(
        "{}",
        crate::t!(
            "import.run.start",
            card = card.describe(),
            targets = plan
                .targets
                .iter()
                .map(|t| t.display().to_string())
                .collect::<Vec<_>>()
                .join(" , "),
            layout = crate::t!(match opts.layout {
                _ if plan.custom_structure => "import.layout_name.custom",
                Layout::PreserveStructure => "import.layout_name.preserve_structure",
                Layout::Flat => "import.layout_name.flat",
            }),
            hash = opts.hash_algorithm.display_name(),
        )
    );

    if plan.targets.is_empty() || plan.items.iter().any(|i| i.target >= plan.targets.len()) {
        return Err(CoreError::InvalidPlan(crate::t!("plan.no_target")));
    }
    for target in &plan.targets {
        if !target.is_dir() {
            return Err(CoreError::DestinationRemoved(target.clone()));
        }
        check_destination(card, target, platform)?;
    }
    // 开始时每个目标在哪块盘上：拷贝途中同一个路径换了盘就停下，不往别的盘上写。
    let target_volumes = plan
        .targets
        .iter()
        .map(|t| TargetVolume::of(t, platform))
        .collect::<Result<Vec<_>>>()?;
    check_data_dir(card, &opts.data_dir, platform)?;
    check_same_card(card, platform)?;
    if let Some(reason) = card.weak_reason() {
        tracing::warn!(
            "{}",
            crate::t!(
                "card.log.weak",
                root = card.root.display(),
                reason = reason.describe(),
            )
        );
    }

    on_event(&ImportEvent::PhaseStarted(Phase::Scanning));
    log_excluded(&plan.excluded);
    if plan.items.is_empty() {
        let message = crate::t!("plan.nothing_to_copy");
        tracing::warn!("{message}");
        return Err(CoreError::NothingToCopy(message));
    }

    let mut journals = Vec::with_capacity(plan.targets.len());
    let mut states = Vec::with_capacity(plan.targets.len());
    for target in &plan.targets {
        let path = journal_path(&opts.data_dir, target, &card.fingerprint());
        let (mut journal, mut state) = Journal::open(path)?;
        let session = session_id.clone();
        state.sessions.push(session.clone());
        journal.append(&JournalRecord::Run { session })?;
        if opts.new_targets.contains(target) && state.dirs.insert(String::new()) {
            journal.append(&JournalRecord::Dir { rel: String::new() })?;
        }
        journals.push(journal);
        states.push(state);
    }
    remove_stale_parts(plan);

    let total_files = plan.items.len();
    let mut engine = Engine {
        card,
        plan,
        data_dir: &opts.data_dir,
        alg: opts.hash_algorithm,
        on_event,
        signal,
        platform,
        target_volumes,
        journals,
        buf: vec![0u8; BUF_SIZE],
        claimed: HashSet::new(),
        stems: HashMap::new(),
        progress: Tracker::new(Phase::Copying, total_files, 0),
        session_id: session_id.clone(),
        entries: Vec::with_capacity(total_files),
        failures: Vec::new(),
        faults: opts.faults.clone(),
        current_target: 0,
        recorder: CopyRecorder::new(
            &opts.data_dir,
            opts.storage_root.as_deref(),
            &plan.targets,
            platform,
        ),
        decisions: HashMap::new(),
        source_hashes: HashMap::new(),
        reread: HashSet::new(),
        own: own_files(plan, &states),
        own_dirs: states
            .iter()
            .enumerate()
            .flat_map(|(t, s)| s.dirs.iter().map(move |d| (t, d.clone())))
            .collect(),
        sessions: states.iter().map(|s| s.sessions.clone()).collect(),
        leftover: None,
        clock: Instant::now(),
        paused: Duration::ZERO,
    };
    engine.report_written();
    let result = engine.execute(&states, opts, started_at);
    if let Signal::Control(control) = signal
        && control.is_cancelled()
    {
        // 停下来的直接原因可能是别的（取消的同时拔了卡）：照样逐个核对，核对不了的保留。
        if let Err(e) = &result
            && !matches!(e, CoreError::Cancelled)
        {
            tracing::warn!("{}", crate::t!("discard.log.stopped_by", error = e));
        }
        return Ok(CopyOutcome::Discarded(engine.discard()));
    }
    if result.is_err() {
        engine.remove_unused_folders();
    }
    result.map(|report| CopyOutcome::Finished(Box::new(report)))
}

/// 续传日志里，这个还没做完的任务以前写下、并且在这次计划里的文件。
fn own_files(plan: &CopyPlan, states: &[JournalState]) -> Vec<OwnFile> {
    plan.items
        .iter()
        .filter_map(|item| {
            let e = states[item.target].by_src.get(&item.src.rel)?;
            Some(OwnFile {
                target: item.target,
                src: item.src.clone(),
                dest: e.dest.clone(),
                size: e.size,
                card_mtime_ns: e.mtime_ns,
                alg: e.alg.clone(),
                hash: e.hash.clone(),
                written: Some(e.written.clone()?),
                earlier: true,
            })
        })
        .collect()
}

/// 把不拷贝的项及原因写进日志（第二轮 R1.5）。
fn log_excluded(excluded: &[ExcludedItem]) {
    if excluded.is_empty() {
        return;
    }
    tracing::info!(
        "{}",
        crate::t!("import.log.excluded_total", count = excluded.len())
    );
    for item in excluded.iter().take(EXCLUDED_LOG_LIMIT) {
        tracing::info!(
            "{}",
            crate::t!(
                "import.log.excluded",
                file = item.rel,
                reason = item.reason(),
                code = item.reason_code,
            )
        );
    }
    if excluded.len() > EXCLUDED_LOG_LIMIT {
        tracing::info!(
            "{}",
            crate::t!(
                "import.log.excluded_more",
                count = excluded.len() - EXCLUDED_LOG_LIMIT,
            )
        );
    }
}

/// `name` 是不是 `base` 本身或它加了后缀的写法。
fn is_name_or_suffixed(name: &str, base: &str) -> bool {
    let (name, base) = (name.to_lowercase(), base.to_lowercase());
    if name == base {
        return true;
    }
    let stem = shot_stem(&base);
    name.strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix('_'))
        .and_then(|rest| rest.strip_suffix(&base[stem.len()..]))
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// 任务开始时清掉上次中断（进程被杀、断电）留下、且属于本次计划里这些文件的临时文件。
fn remove_stale_parts(plan: &CopyPlan) {
    let mut dirs: BTreeMap<(usize, &str), Vec<&str>> = BTreeMap::new();
    for item in &plan.items {
        let (dir, name) = item
            .dest_rel
            .rsplit_once('/')
            .unwrap_or(("", &item.dest_rel));
        dirs.entry((item.target, dir)).or_default().push(name);
    }
    for ((target, dir), names) in dirs {
        let path = if dir.is_empty() {
            plan.targets[target].clone()
        } else {
            join_rel(&plan.targets[target], dir)
        };
        // 目录还不存在就没有残留。
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let stale = file_name
                .strip_suffix(PART_SUFFIX)
                .is_some_and(|f| names.iter().any(|base| is_name_or_suffixed(f, base)));
            if stale && entry.file_type().is_ok_and(|t| t.is_file()) {
                let part = entry.path();
                tracing::info!(
                    "{}",
                    crate::t!("import.run.clean_tmp", path = part.display())
                );
                if let Err(e) = fs::remove_file(&part) {
                    tracing::warn!("{}", describe_io(&e));
                }
            }
        }
    }
}

/// 目标路径的「目录/主文件名」，小写。
fn dest_stem(dest: &str) -> String {
    let name = dest.rsplit('/').next().unwrap_or(dest);
    let dir = &dest[..dest.len() - name.len()];
    format!("{dir}{}", shot_stem(name)).to_lowercase()
}

/// 按「目标文件夹 + 同一次拍摄」分组，组的顺序是各组第一个成员在计划里的顺序。
fn shot_groups(items: &[CopyItem]) -> Vec<Vec<usize>> {
    let mut index: HashMap<(usize, &ShotKey), usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let g = *index.entry((item.target, &item.shot)).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }
    groups
}

/// 续传规划：续传日志对这个源文件怎么说。
enum Resume {
    /// 续传日志表明已拷完（`verified` 表示也已校验过且目标之后没有被改过）。
    Reuse {
        dest: String,
        hash: String,
        suffix: u32,
        verified: bool,
    },
    /// 上次校验失败：先把坏的目标文件隔离，再重新拷到同一位置。
    Requarantine { dest: String, suffix: u32 },
    /// 全新处理。
    Fresh,
}

impl Resume {
    /// 已经定下来的位置和后缀。
    fn placed(&self) -> Option<(&str, u32)> {
        match self {
            Resume::Reuse { dest, suffix, .. } | Resume::Requarantine { dest, suffix } => {
                Some((dest, *suffix))
            }
            Resume::Fresh => None,
        }
    }
}

/// 同名处理对一个全新文件的决定。
enum Decision {
    Copy {
        dest: String,
        suffix: u32,
    },
    /// 目标位置已有内容相同的文件。
    Identical {
        dest: String,
        hash: String,
        suffix: u32,
    },
    Fail {
        dest: Option<String>,
        reason: String,
    },
}

/// 单个文件的错误：`Fatal` 中止整个任务，`File` 只记该文件失败，
/// `Retry` 是读取卡上文件时的错误（可重试，用尽次数后按 `File` 处理）。
enum FileError {
    Fatal(CoreError),
    File(String),
    Retry(String),
}

impl From<CoreError> for FileError {
    fn from(e: CoreError) -> Self {
        FileError::Fatal(e)
    }
}

struct Engine<'a> {
    card: &'a Card,
    plan: &'a CopyPlan,
    data_dir: &'a Path,
    alg: HashAlgorithm,
    on_event: &'a mut dyn FnMut(&ImportEvent),
    signal: Signal<'a>,
    platform: &'a dyn Platform,
    /// 开始时各目标文件夹所在的卷。
    target_volumes: Vec<TargetVolume>,
    /// 每个目标文件夹一份续传日志。
    journals: Vec<Journal>,
    buf: Vec<u8>,
    /// 本次已占用的（目标下标, 小写相对路径）；Windows 不区分大小写。
    claimed: HashSet<(usize, String)>,
    /// 本次已占用的（目标下标, 小写的「目录/主文件名」）→ 哪次拍摄占的。
    stems: HashMap<(usize, String), &'a ShotKey>,
    progress: Tracker,
    session_id: String,
    entries: Vec<FileEntry>,
    failures: Vec<Failure>,
    faults: Option<Arc<FaultInjection>>,
    /// 正在写入或校验的目标文件夹（判断目标盘故障用）。
    current_target: usize,
    /// 每个校验通过的文件追加一条拷贝记录。
    recorder: CopyRecorder,
    /// 计划下标 → 同名处理的决定。
    decisions: HashMap<usize, Decision>,
    /// 计划下标 → 为比对已有文件而读出的源哈希（拷贝时交叉核对）。
    source_hashes: HashMap<usize, String>,
    /// 按续传日志处理、但本次重新读过卡并与日志一致的计划下标。
    reread: HashSet<usize>,
    /// 这个任务写进电脑的文件（含上次中断前写的）；取消时只会删这里面的。
    own: Vec<OwnFile>,
    /// 这个任务新建的文件夹：（目标下标, 相对路径）。
    own_dirs: Vec<(usize, String)>,
    /// 每个目标：这个任务的各次运行（含这一次）。
    sessions: Vec<Vec<String>>,
    /// 正在写的临时文件；转正或删掉后清空。
    leftover: Option<PathBuf>,
    clock: Instant,
    /// 一共暂停了多久。
    paused: Duration,
}

impl<'a> Engine<'a> {
    fn item(&self, i: usize) -> &'a CopyItem {
        &self.plan.items[i]
    }

    fn target_dir(&self, target: usize) -> &'a Path {
        &self.plan.targets[target]
    }

    fn claim(&mut self, i: usize, dest: &str) {
        let item = self.item(i);
        self.claimed.insert((item.target, dest.to_lowercase()));
        self.stems
            .entry((item.target, dest_stem(dest)))
            .or_insert(&item.shot);
    }

    /// 建好计划要求的子文件夹（见 [`CopyPlan::folders`]）。
    fn create_folders(&mut self) -> Result<()> {
        let plan = self.plan;
        for target in 0..plan.targets.len() {
            self.current_target = target;
            for folder in &plan.folders {
                let dir = join_rel(self.target_dir(target), folder);
                self.check_target_volume(target)?;
                match self.make_dirs(&dir) {
                    Ok(()) => {}
                    Err(FileError::Fatal(e)) => return Err(e),
                    // 那个位置有个同名文件之类：空文件夹建不出来不影响拷贝。
                    Err(FileError::File(e) | FileError::Retry(e)) => {
                        tracing::warn!("{}: {e}", dir.display());
                    }
                }
            }
        }
        Ok(())
    }

    /// 在当前目标里逐层建到 `dir`，新建的记进续传日志。项目文件夹自己没了（盘拔了）时返回
    /// 错误，绝不重建整条路径。
    fn make_dirs(&mut self, dir: &Path) -> std::result::Result<(), FileError> {
        let base = self.target_dir(self.current_target);
        let mut created = Vec::new();
        let result = create_dirs_below(base, dir, &mut created);
        for dir in created {
            let Ok(rel) = dir.strip_prefix(base) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            self.journals[self.current_target].append(&JournalRecord::Dir { rel: rel.clone() })?;
            self.own_dirs.push((self.current_target, rel));
        }
        result.map_err(|e| self.classify_dest(e, STAGE_CREATE_DIRS))
    }

    /// 出错停下、而且一个文件都还没写时，把这个任务建的空子文件夹删掉（项目文件夹由调用方
    /// 处理）。已经写过文件的留着，续传时接着用。
    fn remove_unused_folders(&mut self) {
        if !self.own.is_empty() || self.own_dirs.iter().all(|(_, rel)| rel.is_empty()) {
            return;
        }
        let (roots, mut dirs): (Vec<_>, Vec<_>) = std::mem::take(&mut self.own_dirs)
            .into_iter()
            .partition(|(_, rel)| rel.is_empty());
        dirs.sort_by_key(|(_, rel)| std::cmp::Reverse(rel.split('/').count()));
        for (target, rel) in dirs {
            if on_volume(
                self.target_dir(target),
                &self.target_volumes[target],
                self.platform,
            ) {
                let _ = fs::remove_dir(join_rel(self.target_dir(target), &rel));
            }
        }
        // 记录也清掉：以后同名的文件夹不再当作这个任务建的。项目文件夹还在，仍算它建的。
        for (target, journal) in self.journals.iter_mut().enumerate() {
            let done = JournalRecord::Finished {
                session: self.session_id.clone(),
            };
            let root = roots.iter().find(|(t, _)| *t == target);
            let result = journal.append(&done).and_then(|()| match root {
                Some((_, rel)) => journal.append(&JournalRecord::Dir { rel: rel.clone() }),
                None => Ok(()),
            });
            if let Err(e) = result {
                tracing::warn!("{}", crate::t!("discard.log.journal_failed", error = e));
            }
        }
    }

    /// 续传规划 → 拷贝 → 校验 → 保存清单。
    fn execute(
        &mut self,
        states: &[JournalState],
        opts: &ImportOptions,
        started_at: DateTime<Local>,
    ) -> Result<ImportReport> {
        let (card, plan, platform) = (self.card, self.plan, self.platform);
        let total_files = plan.items.len();
        let total_bytes = plan.total_bytes();
        let mut resume = self.plan_resume(states)?;
        let to_copy: Vec<(usize, u64)> = plan
            .items
            .iter()
            .zip(&resume)
            .filter(|(_, p)| !matches!(p, Resume::Reuse { .. }))
            .map(|(item, _)| (item.target, item.src.size))
            .collect();
        let needed: u64 = to_copy.iter().map(|(_, size)| size).sum();
        self.check_space(&to_copy)?;
        let reused = total_files - to_copy.len();
        if reused > 0 {
            tracing::info!("{}", crate::t!("import.run.resumed", count = reused));
        }
        self.create_folders()?;

        // ---- 拷贝 ----
        (self.on_event)(&ImportEvent::PhaseStarted(Phase::Copying));
        self.progress = Tracker::new(Phase::Copying, total_files, needed);
        // 同一套文件放在一起处理：处理第一个成员前，整组一起定好后缀。
        for group in shot_groups(&plan.items) {
            self.check_cancel()?;
            self.name_group(&group, &mut resume)?;
            for i in group {
                self.check_cancel()?;
                self.process(i, &resume[i])?;
                self.progress.files_done += 1;
                self.emit(true);
            }
        }
        tracing::info!(
            "{}",
            crate::t!(
                "import.run.copy_done",
                copied = self.count(FileAction::Copied),
                identical = self.count(FileAction::SkippedIdentical),
                resumed = self.count(FileAction::Resumed) + self.count(FileAction::AlreadyVerified),
                failed = self.failures.len(),
            )
        );

        // ---- 校验 ----
        (self.on_event)(&ImportEvent::PhaseStarted(Phase::Verifying));
        debug_verify_delay();
        let verified = self.verify_all();
        // 中途取消时，已经校验通过的文件的记录也要落盘。
        self.recorder.sync();
        let (verified_files, verified_bytes) = verified?;

        // ---- 收尾 ----
        if let Signal::Control(control) = self.signal
            && !control.commit()
        {
            return Err(CoreError::Cancelled);
        }
        (self.on_event)(&ImportEvent::PhaseStarted(Phase::Finishing));
        for journal in &mut self.journals {
            journal.sync()?;
        }
        let mut report = ImportReport {
            session_id: self.session_id.clone(),
            targets: plan.targets.clone(),
            card: card.clone(),
            source_files: total_files,
            source_bytes: total_bytes,
            verified_files,
            verified_bytes,
            entries: std::mem::take(&mut self.entries),
            failures: std::mem::take(&mut self.failures),
            excluded: plan.excluded.clone(),
            card_session_id: card.session_id(),
            scan_rules: plan.rules.clone(),
            hash_algorithm: opts.hash_algorithm,
            manifest_path: PathBuf::new(),
        };
        let ok = report.all_verified();
        report.manifest_path = manifest::save(
            &opts.data_dir,
            started_at.year(),
            to_session(
                &report,
                if plan.custom_structure {
                    "custom"
                } else {
                    layout_str(opts.layout)
                },
                opts,
                platform,
                started_at,
                Local::now(),
            ),
        )?;
        // 任务做完了：写下的文件从此归用户，以后取消别的拷贝不会碰它们。
        for journal in &mut self.journals {
            journal.append(&JournalRecord::Finished {
                session: self.session_id.clone(),
            })?;
            journal.sync()?;
        }
        if let Some(stem) = report.manifest_path.file_stem() {
            report.session_id = stem.to_string_lossy().into_owned();
        }
        tracing::info!(
            "{}",
            crate::t!(
                "import.manifest_saved",
                path = report.manifest_path.display(),
            )
        );
        if ok {
            tracing::info!(
                "{}",
                crate::t!(
                    "import.run.verify_ok",
                    count = report.verified_files,
                    size = human_bytes(report.verified_bytes),
                )
            );
        } else {
            tracing::error!(
                "{}",
                crate::t!(
                    "import.run.verify_failed",
                    failed = report.failures.len(),
                    total = report.source_files,
                )
            );
            for f in &report.failures {
                tracing::error!("  {}：{}", f.source, f.reason);
            }
        }
        Ok(report)
    }

    fn plan_resume(&mut self, states: &[JournalState]) -> Result<Vec<Resume>> {
        let alg = self.alg.as_str();
        let plan = self.plan;
        let mut resume = Vec::with_capacity(plan.items.len());
        for item in &plan.items {
            let f = &item.src;
            let dest_meta = |rel: &str| {
                fs::metadata(join_rel(&plan.targets[item.target], rel))
                    .ok()
                    .filter(|m| m.is_file())
            };
            let one = match states[item.target].by_src.get(&f.rel) {
                Some(e)
                    if !e.invalid
                        && e.alg == alg
                        && e.size == f.size
                        && e.mtime_ns == mtime_ns(f.modified)
                        && dest_meta(&e.dest).is_some_and(|m| m.len() == f.size) =>
                {
                    // 校验之后目标文件被改过（修改时间变了）就要重新读一遍。
                    let unchanged = e.dest_mtime_ns.is_some()
                        && dest_meta(&e.dest)
                            .and_then(|m| m.modified().ok())
                            .map(mtime_ns)
                            == e.dest_mtime_ns;
                    Resume::Reuse {
                        dest: e.dest.clone(),
                        hash: e.hash.clone(),
                        suffix: e.suffix,
                        verified: e.verified && unchanged,
                    }
                }
                Some(e) if e.invalid && dest_meta(&e.dest).is_some() => Resume::Requarantine {
                    dest: e.dest.clone(),
                    suffix: e.suffix,
                },
                _ => Resume::Fresh,
            };
            resume.push(one);
        }
        if self.card.identity_weak() {
            self.confirm_journal_matches_card(states, &mut resume)?;
        }
        for (i, one) in resume.iter().enumerate() {
            if let Some((dest, _)) = one.placed() {
                self.claim(i, dest);
            }
        }
        Ok(resume)
    }

    /// 弱身份卡：续传日志可能是另一张一模一样的卡留下的。凡是要按日志处理的文件，
    /// 都重新读卡算哈希，与日志一致才算数；否则改为按新文件处理（不碰日志指向的目标文件）。
    fn confirm_journal_matches_card(
        &mut self,
        states: &[JournalState],
        resume: &mut [Resume],
    ) -> Result<()> {
        let from_journal: Vec<usize> = (0..resume.len())
            .filter(|&i| !matches!(resume[i], Resume::Fresh))
            .collect();
        if from_journal.is_empty() {
            return Ok(());
        }
        let bytes: u64 = from_journal.iter().map(|&i| self.item(i).src.size).sum();
        tracing::info!(
            "{}",
            crate::t!(
                "import.weak_resume_check",
                count = from_journal.len(),
                size = human_bytes(bytes),
            )
        );
        self.progress = Tracker::new(Phase::Scanning, from_journal.len(), bytes);
        for i in from_journal {
            self.check_cancel()?;
            let item = self.item(i);
            let file = &item.src;
            self.progress.current_file = file.rel.clone();
            let expected = states[item.target]
                .by_src
                .get(&file.rel)
                .map(|e| e.hash.as_str());
            let same = match self.hash_source(file, true) {
                Ok(hash) => Some(hash.as_str()) == expected,
                Err(FileError::Fatal(e)) => return Err(e),
                // 读不出来就当作对不上：拷贝阶段会重试并如实报告这个文件。
                Err(FileError::File(_) | FileError::Retry(_)) => false,
            };
            if same {
                self.reread.insert(i);
            } else {
                tracing::warn!(
                    "{}",
                    crate::t!("import.weak_resume_mismatch", file = file.rel)
                );
                resume[i] = Resume::Fresh;
            }
            self.progress.files_done += 1;
            self.emit(true);
        }
        Ok(())
    }

    /// 拷贝前检查各目标盘的空间。每个文件按目标盘的簇大小向上取整：
    /// 大量小文件时，实际占用可能比文件大小之和多出很多。
    /// `to_copy` 是（目标下标, 字节数）；同一个卷上的多个目标合在一起算。
    fn check_space(&self, to_copy: &[(usize, u64)]) -> Result<()> {
        let mut by_volume: BTreeMap<PathBuf, (VolumeInfo, Vec<u64>)> = BTreeMap::new();
        for (target, dir) in self.plan.targets.iter().enumerate() {
            let sizes = to_copy
                .iter()
                .filter(|(t, _)| *t == target)
                .map(|(_, s)| *s);
            match self.platform.volume_of(dir) {
                Ok(vol) => by_volume
                    .entry(vol.root.clone())
                    .or_insert_with(|| (vol, Vec::new()))
                    .1
                    .extend(sizes),
                Err(e) => tracing::warn!("{}", crate::t!("import.run.space_unknown", error = e)),
            }
        }
        for (vol, sizes) in by_volume.values() {
            let free = vol.free_bytes;
            let needed = estimate_usage(sizes, vol.cluster_size);
            let raw: u64 = sizes.iter().sum();
            tracing::info!(
                "{}",
                crate::t!(
                    "import.run.space_check",
                    needed = human_bytes(needed),
                    raw = human_bytes(raw),
                    cluster = if vol.cluster_size > 0 {
                        human_bytes(vol.cluster_size)
                    } else {
                        crate::t!("import.run.unknown")
                    },
                    free = human_bytes(free),
                )
            );
            if needed > 0 && free < needed.saturating_add(SPACE_MARGIN) {
                return Err(CoreError::InsufficientSpace {
                    needed: crate::t!(
                        "import.run.needed_with_margin",
                        size = human_bytes(needed + SPACE_MARGIN),
                        margin = human_bytes(SPACE_MARGIN),
                    ),
                    available: human_bytes(free),
                });
            }
        }
        Ok(())
    }

    fn count(&self, action: FileAction) -> usize {
        self.entries.iter().filter(|e| e.action == action).count()
    }

    /// 检查点：该停就返回 [`CoreError::Cancelled`]；暂停时在这里等。等的时候定期确认卡还
    /// 在，拔了或换了就中止（已拷完的留着，插回来能续传）。
    fn check_cancel(&mut self) -> Result<()> {
        let control = match self.signal {
            Signal::Stop(cancel) => {
                if cancel.load(Ordering::Relaxed) {
                    tracing::warn!("{}", crate::t!("import.run.cancelled"));
                    return Err(CoreError::Cancelled);
                }
                return Ok(());
            }
            Signal::Control(control) => control,
        };
        if control.is_paused() {
            tracing::info!("{}", crate::t!("import.run.paused"));
            self.emit(true);
            let since = Instant::now();
            (self.on_event)(&ImportEvent::Paused(true));
            let mut card = Ok(());
            while card.is_ok() && control.hold(PAUSE_CHECK) {
                card = check_same_card(self.card, self.platform);
            }
            // 速度、剩余时间和已用时间都不算停着的这段。
            let waited = since.elapsed();
            self.paused += waited;
            self.progress.started += waited;
            (self.on_event)(&ImportEvent::Paused(false));
            card?;
            if !control.is_cancelled() {
                tracing::info!("{}", crate::t!("import.run.continued"));
            }
        }
        if control.is_cancelled() {
            tracing::warn!("{}", crate::t!("import.run.cancel_discard"));
            return Err(CoreError::Cancelled);
        }
        Ok(())
    }

    fn emit(&mut self, force: bool) {
        if let Some(mut p) = self.progress.snapshot(force) {
            p.elapsed_secs = self
                .clock
                .elapsed()
                .saturating_sub(self.paused)
                .as_secs_f64();
            (self.on_event)(&ImportEvent::Progress(p));
        }
    }

    // ---------- 取消并删除 ----------

    /// 让界面知道取消的话会删多少。
    fn report_written(&self) {
        if let Signal::Control(control) = self.signal {
            control.set_written(Written {
                files: self.own.len(),
                bytes: self.own.iter().map(|f| f.size).sum(),
                earlier_files: self.own.iter().filter(|f| f.earlier).count(),
            });
        }
    }

    fn discard(mut self) -> DiscardReport {
        // 已经校验通过的那些文件的拷贝记录要先落盘，作废记录才不会排到它们前面丢了对象。
        self.recorder.sync();
        let files = std::mem::take(&mut self.own);
        let mut journals = std::mem::take(&mut self.journals);
        (self.on_event)(&ImportEvent::PhaseStarted(Phase::Discarding));
        self.progress = Tracker::new(
            Phase::Discarding,
            files.len(),
            files.iter().map(|f| f.size).sum(),
        );
        self.emit(true);
        let volumes = std::mem::take(&mut self.target_volumes);
        let plan = self.plan;
        let (targets, platform) = (&plan.targets, self.platform);
        let same_volume = |t: usize| on_volume(&targets[t], &volumes[t], platform);
        let work = Discard {
            card: self.card,
            platform,
            data_dir: self.data_dir,
            targets,
            files,
            dirs: std::mem::take(&mut self.own_dirs),
            sessions: std::mem::take(&mut self.sessions),
            leftover: self.leftover.take().filter(|p| p.exists()),
            same_volume: &same_volume,
        };
        let report = work.run(&mut journals, &mut |f| {
            self.progress.current_file = f.src.rel.clone();
            self.progress.files_done += 1;
            self.progress.add(f.size);
            self.emit(false);
        });
        self.emit(true);
        report
    }

    fn entry(
        &self,
        i: usize,
        dest: Option<String>,
        hash: Option<String>,
        action: FileAction,
    ) -> FileEntry {
        let item = self.item(i);
        FileEntry {
            target: item.target,
            source: item.src.rel.clone(),
            dest,
            size: item.src.size,
            modified: item.src.modified,
            hash,
            action,
            verified: false,
            confirmed: None,
            // 拷贝、以及和已有文件比对出的「内容相同」，卡上文件都是本次读的；沿用续传
            // 日志的只有重新读过（弱身份卡）才算。
            source_read: matches!(action, FileAction::Copied | FileAction::SkippedIdentical)
                || (matches!(action, FileAction::Resumed | FileAction::AlreadyVerified)
                    && self.reread.contains(&i)),
        }
    }

    fn fail(&mut self, i: usize, dest: Option<String>, reason: String) {
        let item = self.item(i);
        tracing::error!(
            "{}",
            crate::t!(
                "import.run.file_failed",
                file = item.src.rel,
                reason = reason
            )
        );
        (self.on_event)(&ImportEvent::FileFailed {
            source: item.src.rel.clone(),
            reason: reason.clone(),
        });
        self.entries
            .push(self.entry(i, dest.clone(), None, FileAction::Failed));
        self.failures.push(Failure {
            target: item.target,
            source: item.src.rel.clone(),
            dest,
            reason,
        });
    }

    // ---------- 同名处理 ----------

    /// 给一套文件里还没定位置的成员一起选后缀。已经按续传日志定位的成员，其余成员沿用它的
    /// 后缀；沿用不了（那个名字被别的内容占了）时整组重新选，保证配对。
    fn name_group(&mut self, group: &[usize], resume: &mut [Resume]) -> Result<()> {
        let fresh: Vec<usize> = group
            .iter()
            .copied()
            .filter(|&i| matches!(resume[i], Resume::Fresh))
            .collect();
        if fresh.is_empty() {
            return Ok(());
        }
        self.current_target = self.item(group[0]).target;
        let mut failed = HashMap::new();
        if let Some(n) = group
            .iter()
            .find_map(|&i| resume[i].placed().map(|(_, n)| n))
        {
            if let Some(chosen) = self.try_suffix(&fresh, n, &mut failed)? {
                self.apply_names(n, chosen, failed);
                return Ok(());
            }
            // 整组重新选名字。已经定位的成员按新文件处理，原来的副本保留不动；
            // 校验失败过的坏文件仍要先隔离。
            for &i in group {
                let Some((dest, _)) = resume[i].placed() else {
                    continue;
                };
                let dest = dest.to_string();
                let target = self.item(i).target;
                if matches!(resume[i], Resume::Requarantine { .. }) {
                    // 隔离失败就让它按原计划处理（那里会如实报告失败）。
                    if self.quarantine(target, &dest).is_err() {
                        continue;
                    }
                } else {
                    tracing::warn!(
                        "{}",
                        crate::t!("import.log.group_renamed", file = self.item(i).src.rel)
                    );
                }
                self.claimed.remove(&(target, dest.to_lowercase()));
                self.stems.remove(&(target, dest_stem(&dest)));
                resume[i] = Resume::Fresh;
            }
        }
        let members: Vec<usize> = group
            .iter()
            .copied()
            .filter(|&i| matches!(resume[i], Resume::Fresh))
            .collect();
        for n in 0..=MAX_SUFFIX {
            self.check_cancel()?;
            if let Some(chosen) = self.try_suffix(&members, n, &mut failed)? {
                self.apply_names(n, chosen, failed);
                return Ok(());
            }
        }
        for i in members {
            let reason = failed.remove(&i).map_or_else(
                || crate::t!("import.run.no_free_name", file = self.item(i).dest_rel),
                |(_, reason)| reason,
            );
            self.decisions
                .insert(i, Decision::Fail { dest: None, reason });
        }
        Ok(())
    }

    /// 看看整组用后缀 `n` 行不行：任何一个成员与已有内容冲突就返回 `None`。
    /// 读不了源文件、查不了目标位置的成员记进 `failed`，不参与也不连累其它成员。
    fn try_suffix(
        &mut self,
        members: &[usize],
        n: u32,
        failed: &mut HashMap<usize, (Option<String>, String)>,
    ) -> Result<Option<Vec<(usize, Decision)>>> {
        let mut chosen = Vec::with_capacity(members.len());
        let mut same_size = Vec::new();
        let mut taken = HashSet::new();
        for &i in members {
            if failed.contains_key(&i) {
                continue;
            }
            let item = self.item(i);
            let dest = if n == 0 {
                item.dest_rel.clone()
            } else {
                with_suffix(&item.dest_rel, n)
            };
            let key = (item.target, dest.to_lowercase());
            let other_shot = self
                .stems
                .get(&(item.target, dest_stem(&dest)))
                .is_some_and(|owner| **owner != item.shot);
            if other_shot || self.claimed.contains(&key) || !taken.insert(key) {
                return Ok(None);
            }
            let path = join_rel(self.target_dir(item.target), &dest);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    chosen.push((i, Decision::Copy { dest, suffix: n }));
                }
                Err(e) => {
                    failed.insert(
                        i,
                        (
                            Some(dest),
                            crate::t!("import.run.check_dest_failed", error = e),
                        ),
                    );
                }
                Ok(m) if m.is_file() && m.len() == item.src.size => {
                    same_size.push((i, dest, path));
                }
                Ok(_) => return Ok(None),
            }
        }
        // 大小相同的要比对哈希才知道是不是同一个文件。放在最后：先用不用读文件就能发现的冲突。
        for (i, dest, path) in same_size {
            let source = match self.source_hashes.get(&i) {
                Some(hash) => hash.clone(),
                None => match self.hash_source(&self.item(i).src, false) {
                    Ok(hash) => {
                        self.source_hashes.insert(i, hash.clone());
                        hash
                    }
                    Err(FileError::Fatal(e)) => return Err(e),
                    Err(FileError::File(msg) | FileError::Retry(msg)) => {
                        failed.insert(i, (None, msg));
                        continue;
                    }
                },
            };
            match self.hash_dest(&path, false, false) {
                Ok((existing, _, _)) if existing == source => chosen.push((
                    i,
                    Decision::Identical {
                        dest,
                        hash: source,
                        suffix: n,
                    },
                )),
                Err(FileError::Fatal(e)) => return Err(e),
                // 内容不同，或已有文件读不了：不碰它，整组换名字。
                Ok(_) | Err(FileError::File(_) | FileError::Retry(_)) => return Ok(None),
            }
        }
        Ok(Some(chosen))
    }

    fn apply_names(
        &mut self,
        n: u32,
        chosen: Vec<(usize, Decision)>,
        failed: HashMap<usize, (Option<String>, String)>,
    ) {
        if n > 0
            && let Some((i, dest)) = chosen.iter().find_map(|(i, d)| match d {
                Decision::Copy { dest, .. } => Some((*i, dest)),
                _ => None,
            })
        {
            tracing::warn!(
                "{}",
                crate::t!(
                    "import.log.suffix_used",
                    base = self.item(i).dest_rel,
                    suffix = n,
                    target = dest,
                )
            );
        }
        for (i, decision) in chosen {
            if let Decision::Copy { dest, .. } | Decision::Identical { dest, .. } = &decision {
                self.claim(i, dest);
            }
            self.decisions.insert(i, decision);
        }
        for (i, (dest, reason)) in failed {
            self.decisions.insert(i, Decision::Fail { dest, reason });
        }
    }

    // ---------- 拷贝 ----------

    /// 处理一个文件；只有致命错误才返回 `Err`。
    fn process(&mut self, i: usize, resume: &Resume) -> Result<()> {
        let item = self.item(i);
        self.current_target = item.target;
        self.progress.current_file = item.src.rel.clone();
        self.progress.current_dest = None;
        match resume {
            Resume::Reuse {
                dest,
                hash,
                verified,
                ..
            } => {
                let action = if *verified {
                    FileAction::AlreadyVerified
                } else {
                    FileAction::Resumed
                };
                self.entries
                    .push(self.entry(i, Some(dest.clone()), Some(hash.clone()), action));
                Ok(())
            }
            Resume::Requarantine { dest, suffix } => {
                match self.quarantine(item.target, dest) {
                    Ok(moved) => tracing::warn!(
                        "{}",
                        crate::t!(
                            "import.run.requarantined",
                            path = moved.display(),
                            file = item.src.rel,
                        )
                    ),
                    Err(e) => {
                        self.fail(
                            i,
                            Some(dest.clone()),
                            crate::t!("import.run.quarantine_failed", error = e),
                        );
                        return Ok(());
                    }
                }
                self.copy_into(i, dest.clone(), *suffix)
            }
            Resume::Fresh => match self.decisions.remove(&i) {
                Some(Decision::Copy { dest, suffix }) => self.copy_into(i, dest, suffix),
                Some(Decision::Identical { dest, hash, suffix }) => {
                    tracing::info!("{}", crate::t!("import.run.identical", file = dest));
                    let record = self.copied_record(i, &dest, &hash, suffix, None);
                    self.journals[item.target].append(&record)?;
                    self.entries.push(self.entry(
                        i,
                        Some(dest),
                        Some(hash),
                        FileAction::SkippedIdentical,
                    ));
                    Ok(())
                }
                Some(Decision::Fail { dest, reason }) => {
                    self.fail(i, dest, reason);
                    Ok(())
                }
                None => unreachable!("every fresh item was named with its group"),
            },
        }
    }

    /// 把计划里的第 `i` 个文件拷到 `dest`（相对路径）。
    fn copy_into(&mut self, i: usize, dest: String, suffix: u32) -> Result<()> {
        let item = self.item(i);
        self.claim(i, &dest);
        let dest_path = join_rel(self.target_dir(item.target), &dest);
        self.progress.current_dest = Some(dest_path.clone());
        // 同名处理时读过源哈希的话，用来交叉核对两次读卡的结果。
        let expected = self.source_hashes.get(&i).cloned();
        let hash = match self.copy_file(&item.src, &dest_path) {
            Ok(h) => h,
            Err(FileError::Fatal(e)) => return Err(e),
            Err(FileError::File(msg) | FileError::Retry(msg)) => {
                self.fail(i, Some(dest), msg);
                return Ok(());
            }
        };
        if let Some(exp) = expected
            && exp != hash
        {
            let _ = fs::remove_file(&dest_path);
            self.fail(i, Some(dest), crate::t!("import.run.unstable_read"));
            return Ok(());
        }
        let written = local_snapshot(&dest_path).map(|now| WrittenAs {
            mtime_ns: mtime_ns(now.modified),
            change_time: now.change_time,
            file_id: now.file_id,
        });
        self.own
            .retain(|o| !(o.target == item.target && o.dest.to_lowercase() == dest.to_lowercase()));
        self.own.push(OwnFile {
            target: item.target,
            src: item.src.clone(),
            dest: dest.clone(),
            size: item.src.size,
            card_mtime_ns: mtime_ns(item.src.modified),
            alg: self.alg.as_str().into(),
            hash: hash.clone(),
            written: written.clone(),
            earlier: false,
        });
        self.report_written();
        let record = self.copied_record(i, &dest, &hash, suffix, written);
        self.journals[item.target].append(&record)?;
        self.entries
            .push(self.entry(i, Some(dest), Some(hash), FileAction::Copied));
        Ok(())
    }

    fn copied_record(
        &self,
        i: usize,
        dest: &str,
        hash: &str,
        suffix: u32,
        written: Option<WrittenAs>,
    ) -> JournalRecord {
        let f = &self.item(i).src;
        JournalRecord::Copied {
            src: f.rel.clone(),
            dest: dest.to_string(),
            size: f.size,
            mtime_ns: mtime_ns(f.modified),
            alg: self.alg.as_str().into(),
            hash: hash.to_string(),
            suffix,
            written,
        }
    }

    /// 拷贝一个文件到 `dest`（先写临时文件，转正时不覆盖）。读取卡上文件出错时整文件重试。
    fn copy_file(&mut self, f: &SourceFile, dest: &Path) -> std::result::Result<String, FileError> {
        self.check_target_volume(self.current_target)
            .map_err(FileError::Fatal)?;
        if let Some(parent) = dest.parent() {
            self.make_dirs(parent)?;
        }
        let tmp = part_path(dest);
        let mut attempt = 1;
        let hash = loop {
            if tmp.exists() {
                tracing::info!(
                    "{}",
                    crate::t!("import.run.clean_tmp", path = tmp.display())
                );
                fs::remove_file(&tmp).map_err(|e| self.classify_dest(e, STAGE_CLEAN_TMP))?;
            }
            let bytes_before = self.progress.bytes_done;
            self.leftover = Some(tmp.clone());
            match self.copy_to_tmp(f, &tmp) {
                Ok(h) => break h,
                Err(FileError::Retry(msg)) if attempt < READ_ATTEMPTS => {
                    let _ = fs::remove_file(&tmp);
                    // 重试的字节不重复计入进度。
                    self.progress.bytes_done = bytes_before;
                    tracing::warn!(
                        "{}",
                        crate::t!(
                            "import.run.retry",
                            file = f.rel,
                            error = msg,
                            attempt = attempt,
                            max = READ_ATTEMPTS,
                        )
                    );
                    std::thread::sleep(Duration::from_millis(500));
                    attempt += 1;
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(match e {
                        FileError::Retry(msg) => FileError::File(crate::t!(
                            "import.run.retried",
                            error = msg,
                            max = READ_ATTEMPTS
                        )),
                        other => other,
                    });
                }
            }
        };
        if attempt > 1 {
            tracing::info!(
                "{}",
                crate::t!("import.run.retry_ok", file = f.rel, attempt = attempt)
            );
        }
        // 弱身份卡：读完整个文件后再查一次，读取期间换过卡就不能让它转正。
        if let Err(e) = self.recheck_weak_card() {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // 转正时遇到短暂占用（杀毒软件扫描新文件）就稍等重试；目标已存在则绝不覆盖。
        let mut tries = 1;
        loop {
            match rename_no_replace(&tmp, dest) {
                Ok(()) => {
                    self.leftover = None;
                    return Ok(hash);
                }
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists && tries < RENAME_ATTEMPTS => {
                    tracing::debug!(
                        "{}",
                        crate::t!("import.run.promote_retry", path = dest.display(), error = e)
                    );
                    std::thread::sleep(Duration::from_millis(200 * tries as u64));
                    tries += 1;
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(self.classify_dest(e, STAGE_PROMOTE));
                }
            }
        }
    }

    fn copy_to_tmp(
        &mut self,
        f: &SourceFile,
        tmp: &Path,
    ) -> std::result::Result<String, FileError> {
        let mut input = self.open_source(f)?;
        if let Some(fi) = &self.faults {
            fi.maybe_panic(&f.rel);
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp)
            .map_err(|e| self.classify_dest(e, STAGE_CREATE_TMP))?;
        let mut hasher = Hasher::new(self.alg);
        let mut total = 0u64;
        loop {
            self.check_cancel()?;
            let injected = self.faults.as_ref().and_then(|fi| fi.read_error(&f.rel));
            let read = match injected {
                Some(e) => Err(e),
                None => input.read(&mut self.buf),
            };
            let n = match read {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.classify_src(e, STAGE_READ_SOURCE)),
            };
            hasher.update(&self.buf[..n]);
            let write = match self.faults.as_ref().and_then(|fi| fi.write(n as u64)) {
                Some(e) => Err(e),
                None => out.write_all(&self.buf[..n]),
            };
            write.map_err(|e| self.classify_dest(e, STAGE_WRITE))?;
            total += n as u64;
            self.progress.add(n as u64);
            self.emit(false);
            debug_delay();
        }
        if total != f.size {
            return Err(FileError::File(crate::t!(
                "import.run.size_changed",
                expected = f.size,
                actual = total
            )));
        }
        out.set_modified(f.modified)
            .map_err(|e| self.classify_dest(e, STAGE_SET_MTIME))?;
        out.sync_all()
            .map_err(|e| self.classify_dest(e, STAGE_FLUSH))?;
        Ok(hasher.finish_hex())
    }

    /// 打开卡上文件（只读），打开后立即核对卡没被换掉：
    /// 换卡发生在打开之前会在这里被发现；发生在打开之后，旧句柄的读取会直接出错。
    ///
    /// 弱身份卡的序列号分不出两张卡，还要求打开到的文件大小、修改时间与扫描时一致；
    /// 文件找不到或对不上说明卡上内容变了，整体中止。
    fn open_source(&self, f: &SourceFile) -> std::result::Result<File, FileError> {
        let weak = self.card.identity_weak();
        let file = match File::open(&f.path) {
            Ok(file) => file,
            Err(e) if weak && e.kind() == io::ErrorKind::NotFound => {
                // 先区分「卡被拔了」和「卡还在但内容不是原来那些了」。
                check_same_card(self.card, self.platform).map_err(FileError::Fatal)?;
                return Err(FileError::Fatal(content_changed(
                    self.card,
                    crate::t!("import.detail_missing", file = f.rel),
                )));
            }
            Err(e) => return Err(self.classify_src(e, STAGE_OPEN_SOURCE)),
        };
        check_same_card(self.card, self.platform).map_err(FileError::Fatal)?;
        if weak {
            let meta = file
                .metadata()
                .map_err(|e| self.classify_src(e, STAGE_OPEN_SOURCE))?;
            if meta.len() != f.size || meta.modified().ok() != Some(f.modified) {
                return Err(FileError::Fatal(content_changed(
                    self.card,
                    crate::t!("import.detail_changed", file = f.rel),
                )));
            }
        }
        Ok(file)
    }

    fn recheck_weak_card(&self) -> std::result::Result<(), FileError> {
        if self.card.identity_weak() {
            check_same_card(self.card, self.platform).map_err(FileError::Fatal)?;
        }
        Ok(())
    }

    /// 计算卡上文件的哈希；`count_progress` 为 true 时计入进度。
    fn hash_source(
        &mut self,
        f: &SourceFile,
        count_progress: bool,
    ) -> std::result::Result<String, FileError> {
        let reader = Box::new(self.open_source(f)?);
        let (hash, _) = self.hash_stream(reader, true, count_progress)?;
        self.recheck_weak_card()?;
        Ok(hash)
    }

    /// 计算目标文件的哈希，返回（哈希, 字节数, 是否真的绕过了缓存）。`uncached` 为 true
    /// 时请求绕过系统缓存读取。
    fn hash_dest(
        &mut self,
        path: &Path,
        uncached: bool,
        count_progress: bool,
    ) -> std::result::Result<(String, u64, bool), FileError> {
        let mut bypassed = false;
        let reader: Box<dyn Read + Send> = if uncached {
            let (r, really) =
                open_uncached(path).map_err(|e| self.classify_dest(e, STAGE_READ_DEST))?;
            if !really {
                self.warn_cached_once();
            }
            bypassed = really;
            r
        } else {
            Box::new(File::open(path).map_err(|e| self.classify_dest(e, STAGE_READ_DEST))?)
        };
        let (hash, len) = self.hash_stream(reader, false, count_progress)?;
        Ok((hash, len, bypassed))
    }

    fn hash_stream(
        &mut self,
        mut reader: Box<dyn Read + Send>,
        is_source: bool,
        count_progress: bool,
    ) -> std::result::Result<(String, u64), FileError> {
        let mut hasher = Hasher::new(self.alg);
        let mut total = 0u64;
        loop {
            self.check_cancel()?;
            let n = match reader.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(if is_source {
                        self.classify_src(e, STAGE_READ_SOURCE)
                    } else {
                        self.classify_dest(e, STAGE_READ_DEST)
                    });
                }
            };
            hasher.update(&self.buf[..n]);
            total += n as u64;
            if count_progress {
                self.progress.add(n as u64);
                self.emit(false);
            }
        }
        Ok((hasher.finish_hex(), total))
    }

    fn warn_cached_once(&mut self) {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!("{}", crate::t!("import.run.cached_read"));
        }
    }

    /// 卡这一侧的 I/O 错误：卡被拔出 / 换掉为致命错误；坏道、接触不良等可重试；
    /// 文件不存在、没权限这类重试也没用的，只记该文件失败。
    fn classify_src(&self, e: io::Error, stage: &str) -> FileError {
        if let Err(fatal) = check_same_card(self.card, self.platform) {
            return FileError::Fatal(fatal);
        }
        let msg = stage_failed(stage, &e);
        match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => FileError::File(msg),
            _ => FileError::Retry(msg),
        }
    }

    /// 目标这一侧的 I/O 错误：写满、没有写权限、目标盘断开都会让后续每个文件失败，
    /// 直接整体中止并说明原因；其余只记该文件失败。
    fn classify_dest(&self, e: io::Error, stage: &str) -> FileError {
        let target = self.target_dir(self.current_target);
        let dir = target.to_path_buf();
        let fatal = if e.kind() == io::ErrorKind::StorageFull {
            Some(CoreError::DestinationFull(dir))
        } else if !target.is_dir() {
            Some(CoreError::DestinationRemoved(dir))
        } else if e.kind() == io::ErrorKind::PermissionDenied && stage != STAGE_PROMOTE {
            Some(CoreError::DestinationNotWritable(dir))
        } else {
            None
        };
        match fatal {
            Some(err) => {
                tracing::error!(
                    "{}",
                    crate::t!(
                        "import.run.stage_fatal",
                        stage = crate::i18n::tr(stage, &[]),
                        error = describe_io(&e),
                    )
                );
                FileError::Fatal(err)
            }
            None => FileError::File(stage_failed(stage, &e)),
        }
    }

    /// 目标文件夹还在开始时的那块盘上。
    fn check_target_volume(&self, target: usize) -> Result<()> {
        let dir = self.target_dir(target);
        if on_volume(dir, &self.target_volumes[target], self.platform) {
            Ok(())
        } else {
            Err(CoreError::DestinationRemoved(dir.to_path_buf()))
        }
    }

    /// 把目标文件夹里校验失败的文件移到数据目录的隔离区。
    fn quarantine(&self, target: usize, dest: &str) -> io::Result<PathBuf> {
        // 盘换过的话，那个路径上的文件不是我们的，不能动。
        self.check_target_volume(target)
            .map_err(|e| io::Error::other(e.to_string()))?;
        let from = join_rel(self.target_dir(target), dest);
        quarantine::quarantine(&from, self.data_dir, &self.session_id, dest)
    }

    /// 校验全部条目，返回（通过的文件数，通过的字节数）。
    fn verify_all(&mut self) -> Result<(usize, u64)> {
        let to_hash: u64 = self
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.action,
                    FileAction::Copied | FileAction::SkippedIdentical | FileAction::Resumed
                )
            })
            .map(|e| e.size)
            .sum();
        self.progress = Tracker::new(Phase::Verifying, self.entries.len(), to_hash);
        tracing::info!(
            "{}",
            crate::t!("import.run.verify_start", size = human_bytes(to_hash))
        );

        let mut ok_files = 0usize;
        let mut ok_bytes = 0u64;
        for i in 0..self.entries.len() {
            self.check_cancel()?;
            let e = self.entries[i].clone();
            self.progress.current_file = e.source.clone();
            let (Some(dest), Some(expected)) = (e.dest.clone(), e.hash.clone()) else {
                self.progress.files_done += 1;
                continue; // 拷贝失败的，已在 failures 中
            };
            self.current_target = e.target;
            let dest_path = join_rel(self.target_dir(e.target), &dest);
            self.progress.current_dest = Some(dest_path.clone());
            // 读之前和读之后目标文件必须是同一个样子，读到的内容才能代表它。
            let before = local_snapshot(&dest_path);
            let mut bypassed = false;
            let problem = if e.action == FileAction::AlreadyVerified {
                match fs::metadata(&dest_path) {
                    Ok(m) if m.is_file() && m.len() == e.size => None,
                    Ok(m) => Some(crate::t!(
                        "import.run.dest_size_changed",
                        expected = e.size,
                        actual = m.len(),
                    )),
                    Err(err) => Some(crate::t!("import.run.dest_gone", error = err)),
                }
            } else {
                match self.hash_dest(&dest_path, true, true) {
                    Ok((h, len, really)) if len == e.size && h == expected => {
                        bypassed = really;
                        None
                    }
                    Ok((_, len, _)) if len != e.size => Some(crate::t!(
                        "import.run.verify_size_mismatch",
                        actual = len,
                        expected = e.size,
                    )),
                    Ok(_) => Some(crate::t!("import.run.verify_hash_mismatch")),
                    Err(FileError::Fatal(err)) => return Err(err),
                    Err(FileError::File(msg) | FileError::Retry(msg)) => {
                        Some(crate::t!("import.run.while_verifying", error = msg))
                    }
                }
            };
            match problem {
                None => {
                    self.recorder.record(
                        &self.session_id,
                        &self.card.fingerprint(),
                        self.alg.as_str(),
                        VerifiedFile {
                            target: e.target,
                            target_dir: &self.plan.targets[e.target],
                            dest: &dest,
                            card_rel: &e.source,
                            size: e.size,
                            card_mtime_ns: mtime_ns(e.modified),
                            full_hash: &expected,
                        },
                    );
                    if e.action != FileAction::AlreadyVerified {
                        let dest_mtime_ns = fs::metadata(&dest_path)
                            .and_then(|m| m.modified())
                            .ok()
                            .map(mtime_ns);
                        self.journals[e.target].append(&JournalRecord::Verified {
                            src: e.source.clone(),
                            dest: dest.clone(),
                            hash: expected,
                            dest_mtime_ns,
                        })?;
                    }
                    self.entries[i].verified = true;
                    if bypassed && e.source_read {
                        self.entries[i].confirmed =
                            before.filter(|b| b.size == e.size).filter(|b| {
                                local_snapshot(&dest_path).is_some_and(|a| b.unchanged(&a))
                            });
                    }
                    ok_files += 1;
                    ok_bytes += e.size;
                }
                Some(reason) => {
                    tracing::error!(
                        "{}",
                        crate::t!(
                            "import.run.verify_file_failed",
                            source = e.source,
                            dest = dest,
                            reason = reason,
                        )
                    );
                    self.journals[e.target].append(&JournalRecord::Invalid {
                        src: e.source.clone(),
                        dest: dest.clone(),
                        reason: reason.clone(),
                    })?;
                    (self.on_event)(&ImportEvent::FileFailed {
                        source: e.source.clone(),
                        reason: reason.clone(),
                    });
                    self.failures.push(Failure {
                        target: e.target,
                        source: e.source,
                        dest: Some(dest),
                        reason,
                    });
                }
            }
            self.progress.files_done += 1;
            self.emit(true);
        }
        Ok((ok_files, ok_bytes))
    }
}

/// 本地文件现在的样子；拿不到文件编号等信息时为 `None`（那就不能作清卡依据）。
fn local_snapshot(path: &Path) -> Option<LocalCopy> {
    let stat = file_stat(path).ok().filter(|s| !s.is_dir)?;
    Some(LocalCopy {
        path: path.to_path_buf(),
        size: stat.size,
        modified: stat.modified,
        change_time: stat.change_time,
        file_id: stat.file_id?,
    })
}

/// 估算一批文件在簇大小为 `cluster` 的卷上实际占用的空间（`cluster` 为 0 表示未知，不取整）。
pub fn estimate_usage(sizes: &[u64], cluster: u64) -> u64 {
    if cluster == 0 {
        return sizes.iter().sum();
    }
    sizes
        .iter()
        .map(|s| s.div_ceil(cluster).saturating_mul(cluster))
        .fold(0u64, u64::saturating_add)
}

/// 「某一步失败：原因」（当前语言）。`stage` 是 `import.stage.*` 键。
fn stage_failed(stage: &str, e: &io::Error) -> String {
    crate::t!(
        "import.run.stage_failed",
        stage = crate::i18n::tr(stage, &[]),
        error = describe_io(e),
    )
}

/// 确认卡仍在原来的盘符上且是同一张（序列号一致）。虚拟卡只检查文件夹还在。
pub(crate) fn check_same_card(card: &Card, platform: &dyn Platform) -> Result<()> {
    let Some(expected) = card.serial else {
        return if card.root.is_dir() {
            Ok(())
        } else {
            Err(CoreError::CardRemoved(card.root.clone()))
        };
    };
    match platform.volume_serial(&card.root) {
        Ok(s) if s == expected => check_weak_card_unchanged(card, platform),
        Ok(found) => {
            tracing::error!(
                "{}",
                crate::t!(
                    "import.run.card_swapped",
                    root = card.root.display(),
                    expected = format_serial(expected),
                    found = format_serial(found),
                )
            );
            Err(CoreError::CardSwapped {
                root: card.root.clone(),
                expected: format_serial(expected),
                found: format_serial(found),
            })
        }
        Err(e) => {
            tracing::error!(
                "{}",
                crate::t!(
                    "import.run.card_removed",
                    root = card.root.display(),
                    error = e
                )
            );
            Err(CoreError::CardRemoved(card.root.clone()))
        }
    }
}

/// 序列号相同时，弱身份卡还要看卡会话和介质变化计数：序列号分不出两张卡。
fn check_weak_card_unchanged(card: &Card, platform: &dyn Platform) -> Result<()> {
    if !card.identity_weak() {
        return Ok(());
    }
    if card.session.as_ref().is_some_and(|s| !s.is_live()) {
        return Err(content_changed(card, crate::t!("import.detail_session")));
    }
    let before = card.volume.as_ref().and_then(|v| v.media_change_count);
    if media_changed(before, platform.media_change_count(&card.root)) {
        return Err(content_changed(card, crate::t!("import.detail_media")));
    }
    Ok(())
}

/// 弱身份卡内容变了：构造整体中止用的错误并记日志。
fn content_changed(card: &Card, detail: String) -> CoreError {
    let message = crate::t!(
        "import.card_content_changed",
        root = card.root.display(),
        detail = detail,
    );
    tracing::error!("{message}");
    CoreError::CardContentChanged(message)
}

/// 临时文件路径：`DSC1.ARW` → `DSC1.ARW.cardcopy-part`。
pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(PART_SUFFIX);
    dest.with_file_name(name)
}

/// 进度统计与节流（最多每 100ms 发一次，`force` 时立即发）。
struct Tracker {
    phase: Phase,
    files_done: usize,
    files_total: usize,
    bytes_done: u64,
    bytes_total: u64,
    current_file: String,
    current_dest: Option<PathBuf>,
    started: Instant,
    last_emit: Option<Instant>,
}

impl Tracker {
    fn new(phase: Phase, files_total: usize, bytes_total: u64) -> Self {
        Tracker {
            phase,
            files_done: 0,
            files_total,
            bytes_done: 0,
            bytes_total,
            current_file: String::new(),
            current_dest: None,
            started: Instant::now(),
            last_emit: None,
        }
    }

    fn add(&mut self, n: u64) {
        self.bytes_done += n;
    }

    fn snapshot(&mut self, force: bool) -> Option<Progress> {
        let now = Instant::now();
        if !force
            && self
                .last_emit
                .is_some_and(|t| now.duration_since(t).as_millis() < 100)
        {
            return None;
        }
        self.last_emit = Some(now);
        let secs = now.duration_since(self.started).as_secs_f64();
        let speed = if secs > 0.0 {
            self.bytes_done as f64 / secs
        } else {
            0.0
        };
        let remaining = self.bytes_total.saturating_sub(self.bytes_done);
        Some(Progress {
            phase: self.phase,
            files_done: self.files_done,
            files_total: self.files_total,
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total,
            current_file: self.current_file.clone(),
            current_dest: self.current_dest.clone(),
            bytes_per_sec: speed,
            eta_secs: (speed > 0.0).then(|| remaining as f64 / speed),
            elapsed_secs: 0.0,
        })
    }
}

fn layout_str(l: Layout) -> &'static str {
    match l {
        Layout::PreserveStructure => "preserve_structure",
        Layout::Flat => "flat",
    }
}

fn rfc3339(t: SystemTime) -> String {
    DateTime::<Local>::from(t).to_rfc3339()
}

fn to_session(
    r: &ImportReport,
    layout: &str,
    opts: &ImportOptions,
    platform: &dyn Platform,
    started: DateTime<Local>,
    finished: DateTime<Local>,
) -> Session {
    let card = &r.card;
    Session {
        session_id: r.session_id.clone(),
        app_version: crate::VERSION.into(),
        started_at: started.to_rfc3339(),
        finished_at: finished.to_rfc3339(),
        status: if r.all_verified() {
            "verified"
        } else {
            "verify_failed"
        }
        .into(),
        hash_algorithm: opts.hash_algorithm.as_str().into(),
        layout: layout.into(),
        card: CardRecord {
            kind: match card.kind {
                CardKind::Volume => "volume",
                CardKind::Virtual => "virtual",
            }
            .into(),
            fingerprint: card.fingerprint(),
            root: card.root.display().to_string(),
            label: card.label.clone(),
            serial: card.serial.map(format_serial),
            fs_type: card.volume.as_ref().map(|v| v.fs_type.clone()),
            total_bytes: card.volume.as_ref().map(|v| v.total_bytes),
        },
        targets: r
            .targets
            .iter()
            .map(|t| TargetRecord {
                path: t.display().to_string(),
                volume_guid: platform.volume_of(t).ok().and_then(|v| v.volume_guid),
            })
            .collect(),
        summary: Summary {
            source_files: r.source_files,
            source_bytes: r.source_bytes,
            copied: r.count(FileAction::Copied),
            skipped_identical: r.count(FileAction::SkippedIdentical),
            resumed: r.count(FileAction::Resumed),
            already_verified: r.count(FileAction::AlreadyVerified),
            failed: r.failures.len(),
            verified_files: r.verified_files,
            verified_bytes: r.verified_bytes,
        },
        files: r
            .entries
            .iter()
            .map(|e| FileRecord {
                source: e.source.clone(),
                target: e.target,
                dest: e.dest.clone(),
                size: e.size,
                modified: rfc3339(e.modified),
                hash: e.hash.clone(),
                action: e.action.as_str().into(),
                verified: e.verified,
            })
            .collect(),
        failures: r
            .failures
            .iter()
            .map(|f| FailureRecord {
                source: f.source.clone(),
                target: f.target,
                dest: f.dest.clone(),
                reason: f.reason.clone(),
            })
            .collect(),
        excluded: r
            .excluded
            .iter()
            .map(|x| ExcludedRecord {
                source: x.rel.clone(),
                category: x.category.as_str().into(),
                reason_code: x.reason_code.into(),
                size: x.size,
            })
            .collect(),
    }
}

/// 仅调试构建：环境变量 `CARDCOPY_DEBUG_CHUNK_DELAY_MS` 让每个数据块后暂停，
/// 用于「拷到一半杀进程」之类的自动化测试。发布构建中不存在。
#[cfg(debug_assertions)]
fn debug_delay() {
    use std::sync::OnceLock;
    static DELAY: OnceLock<u64> = OnceLock::new();
    let ms = *DELAY.get_or_init(|| {
        std::env::var("CARDCOPY_DEBUG_CHUNK_DELAY_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    });
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

#[cfg(not(debug_assertions))]
fn debug_delay() {}

/// 仅调试构建：环境变量 `CARDCOPY_DEBUG_VERIFY_DELAY_MS` 让校验阶段开始前停一会儿，
/// 界面走查靠它在「拷完、还没校验」的时刻改坏目标文件。发布构建中不存在。
#[cfg(debug_assertions)]
fn debug_verify_delay() {
    if let Some(ms) = std::env::var("CARDCOPY_DEBUG_VERIFY_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

#[cfg(not(debug_assertions))]
fn debug_verify_delay() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_part_names_cover_only_planned_files_and_their_suffixes() {
        for (name, base, expected) in [
            ("DSC1.ARW", "DSC1.ARW", true),
            ("dsc1_12.arw", "DSC1.ARW", true),
            ("DSC1_1.RAF.xmp", "DSC1.RAF.xmp", true),
            ("README_1", "README", true),
            ("DSC10.ARW", "DSC1.ARW", false),
            ("DSC1_a.ARW", "DSC1.ARW", false),
            ("DSC1_.ARW", "DSC1.ARW", false),
            ("DSC1_1.JPG", "DSC1.ARW", false),
        ] {
            assert_eq!(is_name_or_suffixed(name, base), expected, "{name} / {base}");
        }
    }
}
