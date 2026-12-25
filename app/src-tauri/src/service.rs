//! 界面层的应用服务：持有配置、卡列表、拷贝任务和日志缓冲，把 core 的能力包装成
//! 「命令 + 事件」。本模块不依赖 Tauri（事件通过 [`EventSink`] 发出），可以直接做自动化测试。
//!
//! # 清卡资格与卡会话
//!
//! - 卡列表里每张卡都属于一个卡会话（真实卡由检测器分配，文件夹来源在加入列表时分配）。
//!   拔卡、换介质、移除文件夹来源都会结束会话，结束的会话不会复活。
//! - 清卡依据按卡会话保存（见 [`clearing`]）；`last_copy` 只用来记「最近一次拷贝的是
//!   哪张卡」和它的报告。
//! - 开始拷贝、核实、清卡预检、开始清卡、执行清卡之前都先刷新一次卷列表，不依赖后台
//!   轮询的时机。
//!
//! # 存储位置
//!
//! 开始拷贝前一律当场解析当前选的位置并核对盘的身份（见 [`storage`]）。
//!
//! # 不认识的文件
//!
//! `scan_preview` 记下用户看到的不认识文件清单（按卡和卡会话）。用户选「本次不拷」时，只跳过
//! 清单里的；之后才出现的照常拷贝。

mod analysis;
mod clearing;
mod copying;
mod cull;
mod focus;
mod library;
mod marks;
mod removal;
mod storage;
mod syncing;

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use cardcopy_core::card::{self, Card, CardSession, Detector, ManualSource};
use cardcopy_core::clear;
use cardcopy_core::config::{Config, ConfigStore, DetectionRule, ManagementRule};
use cardcopy_core::control::CopyControl;
use cardcopy_core::import::{
    CopyOutcome, FaultInjection, ImportEvent, ImportOptions, ImportReport, check_destination,
    run_import_controlled,
};
use cardcopy_core::logging::LogHub;
use cardcopy_core::paths::AppPaths;
use cardcopy_core::plan::{self, Assign, UnknownPolicy};
use cardcopy_core::presets::{self, refusal};
use cardcopy_core::scan::ScanRules;
use cardcopy_core::{CoreError, i18n, manifest, naming, scan, t, target};
use cardcopy_platform::{KeepAwake, Platform, format_serial};
use serde::Serialize;

use crate::dto::clearing::ScopeInput;
use crate::dto::structure::{FolderTemplateDto, StructureInput};
use crate::dto::{
    self, CardDto, CardStats, ClearErrorDto, FinishedDto, InitDto, LogDto, ManualAddDto,
    PreviewDto, ScanPreviewDto, SessionSummaryDto, SettingsDto, SettingsInput,
};

/// 前端事件名。
pub mod events {
    pub const CARDS_CHANGED: &str = "cards-changed";
    pub const LOG: &str = "log";
    pub const IMPORT_EVENT: &str = "import-event";
    pub const IMPORT_FINISHED: &str = "import-finished";
    pub const CLEAR_PROGRESS: &str = "clear-progress";
    pub const CLEAR_FINISHED: &str = "clear-finished";
    pub const ANALYSIS_PROGRESS: &str = "analysis-progress";
    pub const ANALYSIS_FINISHED: &str = "analysis-finished";
    pub const CLASSIFICATION_CHANGED: &str = "classification-changed";
    pub const INDEX_STATUS: &str = "index-status";
    pub const VERIFY_PROGRESS: &str = "verify-progress";
    pub const VERIFY_FINISHED: &str = "verify-finished";
    pub const STORAGE_CHANGED: &str = "storage-changed";
    pub const CULL_LISTING: &str = "cull-listing";
    pub const CULL_TREE_CHANGED: &str = "cull-tree-changed";
    pub const CULL_CLOSED: &str = "cull-closed";
    pub const MARK_STATUS: &str = "mark-status";
    pub const FOCUS_PROGRESS: &str = "focus-progress";
    pub const FOCUS_FINISHED: &str = "focus-finished";
}

/// 日志缓冲保留的条数（前端晚打开时补显）。
const LOG_BUFFER: usize = 1000;

/// 事件出口：Tauri 中为向窗口广播，测试中为记录下来。
pub trait EventSink: Send + Sync + 'static {
    fn emit_json(&self, event: &str, payload: serde_json::Value);
}

fn emit<T: Serialize>(sink: &dyn EventSink, event: &str, payload: &T) {
    match serde_json::to_value(payload) {
        Ok(v) => sink.emit_json(event, v),
        Err(e) => tracing::error!(
            "{}",
            t!("app.text.event_serialize_failed", event = event, error = e)
        ),
    }
}

struct CardEntry {
    card: Card,
    stats: CardStats,
    /// 上次发给前端时的弱身份标记（同一次插卡里可能从强变弱，需要通知界面）。
    sent_weak: bool,
}

impl CardEntry {
    fn new(card: Card, stats: CardStats) -> Self {
        CardEntry {
            sent_weak: card.identity_weak(),
            card,
            stats,
        }
    }
}

#[derive(Default)]
struct CardsState {
    detector: Detector,
    /// 自动识别出的卡，按根目录排序。
    detected: Vec<CardEntry>,
    /// 用户添加的虚拟卡。
    virtual_cards: Vec<CardEntry>,
}

impl CardsState {
    fn all(&self) -> impl Iterator<Item = &CardEntry> {
        self.detected.iter().chain(self.virtual_cards.iter())
    }

    fn find(&self, key: &str) -> Option<&CardEntry> {
        self.all().find(|e| dto::card_key(&e.card) == key)
    }

    fn find_mut(&mut self, key: &str) -> Option<&mut CardEntry> {
        self.detected
            .iter_mut()
            .chain(self.virtual_cards.iter_mut())
            .find(|e| dto::card_key(&e.card) == key)
    }
}

/// 同一时间只做一件要读写卡的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Copy,
    Verify,
    Clear,
}

struct Job {
    /// 这个任务正在写或正在读来核对的本地位置：任务期间不许改（R8.4）。
    folders: Vec<PathBuf>,
    kind: JobKind,
    /// 核实和清卡用；拷贝用 `control`。
    cancel: Arc<AtomicBool>,
    control: Arc<CopyControl>,
    /// 拷贝的概况，计划定下来后才有（见 [`copying`]）。
    copy: Option<dto::copying::CopyJobDto>,
}

/// 占住的任务位置。准备工作出错提前返回时自动释放；交给拷贝线程后由线程释放。
struct JobClaim {
    service: Arc<AppService>,
    cancel: Arc<AtomicBool>,
    control: Arc<CopyControl>,
    armed: bool,
}

impl JobClaim {
    /// 任务位置交给后台线程，由它用 [`AppService::release_job`] 释放。
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for JobClaim {
    fn drop(&mut self) {
        if self.armed {
            self.service.release_job();
            self.service.reclassify_if_stale();
        }
    }
}

pub struct AppService {
    paths: AppPaths,
    store: ConfigStore,
    config: Mutex<Config>,
    platform: Arc<dyn Platform>,
    sink: Arc<dyn EventSink>,
    cards: Mutex<CardsState>,
    /// 让「读卷列表 + 更新检测器」整体串行：后台轮询和各命令都会刷新，过期的卷列表
    /// 后写进检测器会误结束刚开始的卡会话。
    poll: Mutex<()>,
    job: Mutex<Option<Job>>,
    logs: Mutex<VecDeque<LogDto>>,
    /// 最近一次跑完的拷贝结果（新任务一开始就清掉）。
    last_copy: Mutex<Option<ImportReport>>,
    /// 各次插卡的清卡依据和核实状态（见 [`clearing`]）。
    clearing: clearing::ClearingState,
    /// 测试用故障注入（正常运行时始终为 `None`）。
    faults: Mutex<Option<Arc<FaultInjection>>>,
    /// 卡 key → （卡会话号, 用户在预览里看到的不认识文件）。
    reviewed_unknown: Mutex<HashMap<String, ReviewedUnknown>>,
    /// 卡 key → 拍摄信息分析与分组（见 [`analysis`]）。
    analyses: Mutex<HashMap<String, analysis::CardAnalysis>>,
    /// 备份索引和每张卡的分类结果（见 [`library`]）。
    library: library::LibraryState,
    /// 存储位置状态（见 [`storage`]）。
    /// 选片栏目（见 [`cull`]）。
    cull: cull::CullState,
    /// 打标队列和撤销记录（见 [`marks`]）。
    marks: marks::MarkState,
    /// 失焦筛查（见 [`focus`]）。
    focus: focus::FocusState,
    storage: storage::StorageState,
}

struct ReviewedUnknown {
    session: Option<u64>,
    files: HashSet<String>,
}

/// 锁中毒（某线程 panic）时继续使用数据，避免整个界面失效。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl AppService {
    pub fn new(
        paths: AppPaths,
        config: Config,
        platform: Arc<dyn Platform>,
        sink: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        // 进程语言由启动代码（main.rs）按配置设好，之后只由 [`Self::set_language`] 切换；
        // 构造服务不改它（测试里会并行构造很多服务）。
        let store = ConfigStore::new(&paths.config_file);
        let mut config = config;
        // 旧版本的 default_root 迁移成「直接选的文件夹」。存不下来时内存里照样生效。
        if config.migrate_root()
            && let Err(e) = store.save(&config)
        {
            tracing::warn!("{}", t!("app.text.config_save_failed", error = e));
        }
        Arc::new(AppService {
            store,
            paths,
            config: Mutex::new(config),
            platform,
            sink,
            cards: Mutex::new(CardsState::default()),
            poll: Mutex::new(()),
            job: Mutex::new(None),
            logs: Mutex::new(VecDeque::new()),
            last_copy: Mutex::new(None),
            clearing: Default::default(),
            marks: Default::default(),
            focus: Default::default(),
            faults: Mutex::new(None),
            reviewed_unknown: Mutex::new(HashMap::new()),
            analyses: Mutex::new(HashMap::new()),
            library: Default::default(),
            storage: Default::default(),
            cull: Default::default(),
        })
    }

    // ---------- 日志 ----------

    /// 后台线程：把日志中心的记录编号、缓存并转发给前端。
    pub fn start_log_forwarder(self: &Arc<Self>, hub: &LogHub) {
        let rx = hub.subscribe();
        let backlog = hub.recent();
        let this = Arc::clone(self);
        thread::Builder::new()
            .name("log-forwarder".into())
            .spawn(move || {
                let mut seq = 0u64;
                // 先补上订阅前已产生的日志（只入缓冲），再实时转发。
                for rec in backlog {
                    seq += 1;
                    this.push_log(dto::log_dto(seq, &rec), false);
                }
                for rec in rx {
                    seq += 1;
                    this.push_log(dto::log_dto(seq, &rec), true);
                }
            })
            .expect("spawn the log forwarder thread");
    }

    fn push_log(&self, log: LogDto, live: bool) {
        {
            let mut logs = lock(&self.logs);
            if logs.len() == LOG_BUFFER {
                logs.pop_front();
            }
            logs.push_back(log.clone());
        }
        if live {
            emit(self.sink.as_ref(), events::LOG, &log);
        }
    }

    /// 缓冲中的日志（前端先订阅事件再调用此函数，按 `seq` 去重）。
    pub fn recent_logs(&self) -> Vec<LogDto> {
        lock(&self.logs).iter().cloned().collect()
    }

    // ---------- 状态与配置 ----------

    pub fn init_state(&self) -> InitDto {
        let cfg = lock(&self.config).clone();
        // 先各自取完再组装：结构体字面量里的锁要到整句结束才放开，写在一起会锁住自己。
        // 界面据此显示拷贝 / 清卡的进度区；核实有自己的状态（`get_verify`）。
        let job_running = lock(&self.job)
            .as_ref()
            .is_some_and(|j| j.kind != JobKind::Verify);
        let copy = self.copy_job();
        InitDto {
            version: cardcopy_core::VERSION,
            default_root: cfg.copy_root_hint().map(|p| p.display().to_string()),
            storage: self.storage_snapshot(),
            layout: dto::layout_str(cfg.layout),
            hash_algorithm: dto::hash_str(cfg.hash_algorithm),
            today: naming::today().format("%Y-%m-%d").to_string(),
            cards: self.card_list(),
            job_running,
            copy,
            language: cfg.language,
            config_file: self.paths.config_file.display().to_string(),
            log_dir: self.paths.log_dir.display().to_string(),
        }
    }

    // ---------- 卡 ----------

    pub fn card_list(&self) -> Vec<CardDto> {
        lock(&self.cards)
            .all()
            .map(|e| dto::card_dto(&e.card, &e.stats))
            .collect()
    }

    fn emit_cards(&self) {
        emit(self.sink.as_ref(), events::CARDS_CHANGED, &self.card_list());
    }

    /// 轮询一次卷列表并更新卡列表；有变化时通知前端，并为新卡统计文件。
    pub fn poll_cards(self: &Arc<Self>) {
        let polling = lock(&self.poll);
        let vols = match self.platform.list_volumes() {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("{}", t!("app.text.list_volumes_failed", error = e));
                return;
            }
        };
        let cfg = lock(&self.config).clone();
        let cards = card::detect_cards(&vols, &cfg);
        let mut new_keys = Vec::new();
        {
            let mut st = lock(&self.cards);
            let changes = st.detector.update(cards);
            let weakness_changed = st
                .detected
                .iter()
                .any(|e| e.card.identity_weak() != e.sent_weak);
            if changes.is_empty() && !weakness_changed {
                return;
            }
            let mut old: HashMap<String, CardEntry> = std::mem::take(&mut st.detected)
                .into_iter()
                .map(|e| (dto::card_key(&e.card), e))
                .collect();
            st.detected = st
                .detector
                .cards()
                .into_iter()
                .map(|c| {
                    let key = dto::card_key(&c);
                    match old.remove(&key) {
                        // 同一次插卡才沿用统计结果；换过介质的要重新统计。
                        Some(e) if e.card.session == c.session => CardEntry::new(c, e.stats),
                        _ => {
                            new_keys.push(key);
                            CardEntry::new(c, CardStats::default())
                        }
                    }
                })
                .collect();
        }
        drop(polling);
        self.prune_analyses();
        self.emit_cards();
        for key in new_keys {
            self.spawn_stats(key);
        }
    }

    /// 后台线程按配置的间隔持续轮询插拔卡。
    pub fn start_card_watcher(self: &Arc<Self>) {
        let this = Arc::clone(self);
        thread::Builder::new()
            .name("card-watcher".into())
            .spawn(move || {
                loop {
                    // 某次检测出错（哪怕是程序缺陷）也不能让插拔检测从此停掉。
                    if catch_unwind(AssertUnwindSafe(|| this.poll_cards())).is_err() {
                        tracing::error!("{}", t!("app.text.watcher_panic"));
                    }
                    let ms = lock(&this.config).poll_interval_ms;
                    thread::sleep(Duration::from_millis(ms));
                }
            })
            .expect("spawn the card watcher thread");
    }

    /// 后台统计卡内文件数和总大小，完成后通知前端。
    fn spawn_stats(self: &Arc<Self>, key: String) {
        let Some(root) = lock(&self.cards).find(&key).map(|e| e.card.root.clone()) else {
            return;
        };
        let Some(card) = lock(&self.cards).find(&key).map(|e| e.card.clone()) else {
            return;
        };
        let rules = ScanRules::for_card(&card, &lock(&self.config));
        let this = Arc::clone(self);
        thread::spawn(move || {
            // 「素材文件数」：默认会拷贝的文件（素材和不认识的），不含相机管理文件和系统项。
            let stats = match scan::scan_card(&root, &rules) {
                Ok(s) => CardStats {
                    file_count: Some(s.copyable_count()),
                    files_bytes: Some(s.copyable_bytes()),
                    error: None,
                },
                Err(e) => {
                    tracing::warn!(
                        "{}",
                        t!("app.text.stats_failed", root = root.display(), error = e)
                    );
                    CardStats {
                        file_count: None,
                        files_bytes: None,
                        error: Some(e.to_string()),
                    }
                }
            };
            if let Some(entry) = lock(&this.cards).find_mut(&key) {
                entry.stats = stats;
            }
            this.emit_cards();
        });
    }

    /// 把文件夹作为虚拟卡加入列表（开发 / 测试用）。
    pub fn add_virtual_card(self: &Arc<Self>, path: &str) -> Result<CardDto, String> {
        let cfg = lock(&self.config).clone();
        let card = card::virtual_card(Path::new(path), &cfg).map_err(|e| e.to_string())?;
        tracing::info!(
            "{}",
            t!("app.text.virtual_added", path = card.root.display())
        );
        self.push_virtual(card)
    }

    /// 把一个文件夹来源加入列表并开始统计文件。
    fn push_virtual(self: &Arc<Self>, mut card: Card) -> Result<CardDto, String> {
        let key = dto::card_key(&card);
        // 文件夹来源从加入列表到移除算一次「插卡」。
        card.session = Some(CardSession::start());
        {
            let mut st = lock(&self.cards);
            if st.find(&key).is_some() {
                return Err(t!("app.text.folder_listed"));
            }
            st.virtual_cards
                .push(CardEntry::new(card, CardStats::default()));
        }
        self.emit_cards();
        self.spawn_stats(key.clone());
        lock(&self.cards)
            .find(&key)
            .map(|e| dto::card_dto(&e.card, &e.stats))
            .ok_or_else(|| t!("app.text.card_removed"))
    }

    /// 手动指定素材卡：整张卡会记住指纹（以后插入自动识别），固定盘上的文件夹只作一次性来源。
    pub fn add_manual_card(self: &Arc<Self>, path: &str) -> Result<ManualAddDto, String> {
        let path = Path::new(path.trim());
        let cfg = lock(&self.config).clone();
        let source = card::resolve_manual(path, self.platform.as_ref(), &cfg).map_err(|e| {
            tracing::warn!(
                "{}",
                t!("app.text.manual_failed", path = path.display(), error = e)
            );
            e.to_string()
        })?;
        match source {
            ManualSource::WholeCard {
                card,
                known,
                fixed_disk,
            } => {
                let serial = format_serial(known.volume_serial);
                let label = known.label.clone();
                let added = self.update_config(|c| Ok(c.remember_card(known)))?;
                if added {
                    tracing::info!(
                        "{}",
                        t!(
                            "app.text.manual_registered",
                            root = card.root.display(),
                            label = label,
                            serial = serial,
                        )
                    );
                } else {
                    tracing::info!(
                        "{}",
                        t!(
                            "app.text.manual_known",
                            root = card.root.display(),
                            label = label,
                            serial = serial,
                        )
                    );
                }
                if fixed_disk {
                    tracing::warn!(
                        "{}",
                        t!("app.text.manual_fixed_disk", root = card.root.display())
                    );
                }
                self.poll_cards();
                let message = if added {
                    t!(
                        "app.text.manual_message_new",
                        label = label,
                        serial = serial
                    )
                } else {
                    t!(
                        "app.text.manual_message_known",
                        label = label,
                        serial = serial
                    )
                };
                Ok(ManualAddDto {
                    card_key: dto::card_key(&card),
                    remembered: true,
                    newly_remembered: added,
                    fixed_disk,
                    message,
                })
            }
            ManualSource::OneTimeFolder(card) => {
                tracing::info!(
                    "{}",
                    t!("app.text.manual_one_time", path = card.root.display())
                );
                let dto = self.push_virtual(card)?;
                Ok(ManualAddDto {
                    card_key: dto.key,
                    remembered: false,
                    newly_remembered: false,
                    fixed_disk: false,
                    message: t!("app.text.manual_one_time_message"),
                })
            }
        }
    }

    // ---------- 设置 ----------

    pub fn get_settings(&self) -> SettingsDto {
        dto::settings_dto(&lock(&self.config))
    }

    /// 切换界面语言（`en` / `zh`）：先存进配置（重启后仍是这个语言），再让整个进程立即改用
    /// 新语言——之后后端新产生的文字（错误、日志行、清卡拒绝原因、识别依据等）都用新语言。
    /// 返回新的语言代码；不支持的值返回错误（文字也走 i18n），配置不变。
    pub fn set_language(&self, language: &str) -> Result<String, String> {
        let lang = i18n::Lang::from_code(language.trim())
            .ok_or_else(|| t!("app.language.unsupported", value = language))?;
        let code = lang.code();
        self.update_config(|c| {
            c.language = code.to_string();
            Ok(())
        })?;
        i18n::set_language(code);
        tracing::info!(
            "{}",
            t!(
                "app.language.changed",
                language = t!(&format!("app.language.name_{code}"))
            )
        );
        // 卡列表里的识别依据按新语言重新发一次。
        self.emit_cards();
        Ok(code.to_string())
    }

    /// 保存设置页的修改（不含已记住的卡，那部分用 [`Self::forget_known_card`]）。
    pub fn save_settings(self: &Arc<Self>, input: SettingsInput) -> Result<SettingsDto, String> {
        let layout = dto::parse_layout(&input.layout)?;
        let hash = dto::parse_hash(&input.hash_algorithm)?;
        let dng = input
            .dng_sidecar
            .as_deref()
            .map(dto::parse_dng_choice)
            .transpose()?;
        let templates = input
            .folder_templates
            .map(|list| {
                list.into_iter()
                    .map(FolderTemplateDto::into_template)
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let default_template = input.default_template;
        let root = input
            .default_root
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .map(PathBuf::from);
        // 和现在显示的一样表示没改位置（可能是个预设），保持原来的选择。
        let current = lock(&self.config).copy_root_hint();
        let new_root = (root != current)
            .then(|| root.map(|path| presets::custom_choice(&path, self.platform.as_ref())));
        self.update_config(|c| {
            if let Some(choice) = new_root {
                c.set_copy_root(choice);
            }
            c.layout = layout;
            c.hash_algorithm = hash;
            if let Some(choice) = dng {
                c.dng_sidecar = choice;
            }
            if let Some(templates) = templates {
                c.folder_templates = templates;
            }
            if let Some(id) = default_template {
                c.default_template = Some(id).filter(|id| !id.is_empty());
            }
            c.detection_rules = input
                .detection_rules
                .into_iter()
                .map(|r| DetectionRule {
                    name: r.name,
                    path: r.path,
                    enabled: r.enabled,
                })
                .collect();
            if let Some(rules) = input.management_rules {
                c.management_rules = rules
                    .into_iter()
                    .map(|r| ManagementRule {
                        pattern: r.pattern,
                        reason_key: r.reason_key,
                        enabled: r.enabled,
                    })
                    .collect();
            }
            c.normalize();
            c.validate().map_err(|errs| errs.join("\n"))
        })?;
        let cfg = lock(&self.config).clone();
        tracing::info!(
            "{}",
            t!(
                "app.text.settings_saved",
                root = cfg
                    .copy_root_hint()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| t!("app.text.not_set")),
                layout = dto::layout_str(cfg.layout),
                hash = dto::hash_str(cfg.hash_algorithm),
                rules = cfg.detection_rules.len(),
                enabled = cfg.detection_rules.iter().filter(|r| r.enabled).count(),
            )
        );
        self.poll_cards(); // 规则变了，立即重新识别
        // 分类规则变了：看过的清单和分析结果作废，已在列表里的卡重新统计。
        lock(&self.reviewed_unknown).clear();
        self.drop_analyses();
        self.poll_storage();
        let keys: Vec<String> = lock(&self.cards)
            .all()
            .map(|e| dto::card_key(&e.card))
            .collect();
        for key in keys {
            self.spawn_stats(key);
        }
        Ok(dto::settings_dto(&cfg))
    }

    /// 新增或替换一个结构模板（按 `id`），立即写进配置；其他设置不动，分析结果也不作废。
    pub fn save_folder_template(&self, template: FolderTemplateDto) -> Result<SettingsDto, String> {
        let template = template.into_template()?;
        let name = template.name.trim().to_string();
        let cfg = self.update_config(|c| {
            match c.folder_templates.iter_mut().find(|t| t.id == template.id) {
                Some(slot) => *slot = template,
                None => c.folder_templates.push(template),
            }
            c.normalize();
            c.validate().map_err(|errs| errs.join("\n"))?;
            Ok(c.clone())
        })?;
        tracing::info!("{}", t!("app.text.template_saved", name = name));
        Ok(dto::settings_dto(&cfg))
    }

    pub fn forget_known_card(
        self: &Arc<Self>,
        serial: u32,
        label: &str,
    ) -> Result<SettingsDto, String> {
        let removed = self.update_config(|c| Ok(c.forget_card(serial, label)))?;
        if removed {
            tracing::info!(
                "{}",
                t!(
                    "app.text.known_removed",
                    label = label,
                    serial = format_serial(serial)
                )
            );
            self.poll_cards();
        }
        Ok(self.get_settings())
    }

    /// 在配置副本上修改、校验通过后原子保存，再替换内存中的配置；任何一步失败都不改动原配置。
    fn update_config<T>(
        &self,
        f: impl FnOnce(&mut Config) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut cfg = lock(&self.config);
        let mut next = cfg.clone();
        let out = f(&mut next)?;
        if let Err(e) = self.store.save(&next) {
            let message = t!("app.text.config_save_failed", error = e);
            tracing::error!("{message}");
            return Err(message);
        }
        *cfg = next;
        Ok(out)
    }

    pub fn remove_virtual_card(&self, key: &str) {
        let removed = {
            let mut st = lock(&self.cards);
            let before = st.virtual_cards.len();
            st.virtual_cards.retain(|e| {
                let keep = dto::card_key(&e.card) != key;
                if !keep && let Some(session) = &e.card.session {
                    session.end();
                }
                keep
            });
            before != st.virtual_cards.len()
        };
        if removed {
            tracing::info!("{}", t!("app.text.virtual_removed", key = key));
            self.prune_analyses();
            self.emit_cards();
        }
    }

    // ---------- 目标文件夹 ----------

    pub fn preview_target(&self, project: &str, date: &str) -> PreviewDto {
        let fail = |msg: String| PreviewDto {
            ok: false,
            path: None,
            folder_name: None,
            exists: false,
            error: Some(msg),
        };
        let Some((name, resolved)) = self.resolve_copy_root() else {
            return fail(t!(refusal::NO_ROOT));
        };
        if let Some((_, message)) = resolved.refusal(&name) {
            return fail(message);
        }
        let Some(root) = resolved.path else {
            return fail(t!(refusal::NO_ROOT));
        };
        if project.trim().is_empty() {
            return fail(t!("app.text.project_required"));
        }
        let date = match naming::parse_date(date) {
            Ok(d) => d,
            Err(e) => return fail(e.to_string()),
        };
        match target::plan_target(&root, date, project) {
            Ok(p) => PreviewDto {
                ok: true,
                path: Some(p.path.display().to_string()),
                folder_name: Some(p.folder_name),
                exists: p.exists,
                error: None,
            },
            Err(e) => fail(e.to_string()),
        }
    }

    // ---------- 扫描预览 ----------

    /// 开始拷贝前看看卡上有什么：哪些会拷、哪些不拷及原因、哪些不认识。只读。
    pub fn scan_preview(self: &Arc<Self>, card_key: &str) -> Result<ScanPreviewDto, String> {
        let card = lock(&self.cards)
            .find(card_key)
            .map(|e| e.card.clone())
            .ok_or_else(|| t!("scan.preview.card_gone"))?;
        let rules = ScanRules::from_config(&lock(&self.config));
        let scan = plan::scan_for_copy(&card, &rules, self.platform.as_ref())
            .map_err(|e| e.to_string())?;
        let preview = dto::scan_preview_dto(&card, &scan);
        lock(&self.reviewed_unknown).insert(
            card_key.to_string(),
            ReviewedUnknown {
                session: card.session_id(),
                files: scan.result.unknown().map(|f| f.rel.clone()).collect(),
            },
        );
        Ok(preview)
    }

    /// 用户为这张卡、这次插卡看过的不认识文件（没看过就是空的，即一个也不跳过）。
    fn reviewed_unknown_for(&self, card_key: &str, session: Option<u64>) -> HashSet<String> {
        lock(&self.reviewed_unknown)
            .get(card_key)
            .filter(|r| r.session == session)
            .map(|r| r.files.clone())
            .unwrap_or_default()
    }

    // ---------- 拷贝记录 ----------

    /// 以往拷贝的记录，最新的在前。
    pub fn list_sessions(&self) -> Result<Vec<SessionSummaryDto>, String> {
        Ok(manifest::list(&self.paths.data_dir)
            .map_err(|e| e.to_string())?
            .iter()
            .map(|(_, s)| dto::session_summary_dto(s))
            .collect())
    }

    /// 在资源管理器里定位某次拷贝的校验清单文件。
    pub fn reveal_manifest(&self, session_id: &str) -> Result<(), String> {
        let path = manifest::find(&self.paths.data_dir, session_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| t!("records.not_found", id = session_id))?;
        self.platform
            .reveal_in_file_manager(&path)
            .map_err(|e| t!("records.reveal_failed", error = e))
    }

    /// 在资源管理器里定位某次拷贝写进的项目文件夹（分成多个时定位第一个）。只认拷贝记录里的
    /// 路径，不接受界面传来的任意路径。
    pub fn reveal_copy_folder(&self, session_id: &str) -> Result<(), String> {
        let not_found = || t!("records.not_found", id = session_id);
        let path = manifest::find(&self.paths.data_dir, session_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(not_found)?;
        let session = manifest::list(&self.paths.data_dir)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|(p, _)| *p == path)
            .map(|(_, s)| s)
            .ok_or_else(not_found)?;
        let folder = session.targets.first().ok_or_else(not_found)?;
        self.platform
            .reveal_in_file_manager(Path::new(&folder.path))
            .map_err(|e| t!("records.reveal_failed", error = e))
    }

    // ---------- 拷贝任务 ----------

    pub fn job_running(&self) -> bool {
        lock(&self.job).is_some()
    }

    #[cfg(test)]
    /// 在后台线程开始拷贝（整张卡）；进度通过事件推送，结束时发 `import-finished`。
    pub fn start_copy(
        self: &Arc<Self>,
        card_key: &str,
        project: &str,
        date: &str,
        append: bool,
        unknown_policy: Option<&str>,
    ) -> Result<(), String> {
        self.start_scoped_copy(card_key, project, date, append, unknown_policy, None)
    }

    #[cfg(test)]
    /// 同 [`Self::start_copy`]，带拷贝范围（`None` 为全部拷贝）。
    pub fn start_scoped_copy(
        self: &Arc<Self>,
        card_key: &str,
        project: &str,
        date: &str,
        append: bool,
        unknown_policy: Option<&str>,
        scope: Option<&ScopeInput>,
    ) -> Result<(), String> {
        self.start_structured_copy(card_key, project, date, append, unknown_policy, scope, None)
    }

    /// 整张卡（或 `scope` 指定的范围）拷进一个项目文件夹，按 `structure` 归入子文件夹
    /// （`None` 按设置里的布局）。只拷一部分或要归入子文件夹时要先扫描卡，调用方应放在后台
    /// 线程。
    #[allow(clippy::too_many_arguments)]
    pub fn start_structured_copy(
        self: &Arc<Self>,
        card_key: &str,
        project: &str,
        date: &str,
        append: bool,
        unknown_policy: Option<&str>,
        scope: Option<&ScopeInput>,
        structure: Option<&StructureInput>,
    ) -> Result<(), String> {
        let skip_unknown = dto::parse_unknown_policy(unknown_policy)?;
        let structure = structure.map(StructureInput::parse).transpose()?;
        // 拷贝结果要记在「现在这次插卡」上，开始前先刷新一次。
        self.poll_cards();
        let claim = self.claim_job(JobKind::Copy)?;
        let card = lock(&self.cards)
            .find(card_key)
            .map(|e| e.card.clone())
            .ok_or_else(|| t!("scan.preview.card_gone"))?;
        let root = self.require_copy_root()?;
        let cfg = lock(&self.config).clone();
        let date = naming::parse_date(date).map_err(|e| e.to_string())?;
        let plan = target::plan_target(&root, date, project).map_err(|e| e.to_string())?;
        let key = if plan.exists && append {
            "app.text.user_choice_append"
        } else {
            "app.text.user_choice"
        };
        tracing::info!(
            "{}",
            i18n::tr(
                key,
                &[
                    ("card", &card.root.display()),
                    ("project", &project.trim()),
                    ("date", &date),
                    ("path", &plan.path.display()),
                ]
            )
        );
        // 建文件夹之前先确认目标不在素材卡上（对卡只读）。
        check_destination(&card, &plan.path, self.platform.as_ref()).map_err(|e| e.to_string())?;

        let mut opts = ImportOptions::from_config(&cfg, &self.paths.data_dir);
        opts.storage_root = Some(root);
        opts.faults = lock(&self.faults).clone();
        if skip_unknown {
            opts.unknown_policy = UnknownPolicy::Skip {
                reviewed: Some(self.reviewed_unknown_for(card_key, card.session_id())),
            };
        }
        // 按相机、日期、类型归入子文件夹要用拍摄信息。
        let analyzed = match structure {
            None => None,
            Some((layout, custom)) => {
                opts.layout = layout;
                custom
                    .map(|s| {
                        self.analyzed_grouping(card_key, card.session_id())
                            .map(|g| (s.place(&g), g))
                            .ok_or_else(|| t!("structure.error.not_ready"))
                    })
                    .transpose()?
            }
        };
        let selection = self.selection_to_copy(card_key, card.session_id(), scope)?;
        // 只拷一部分、或要归入子文件夹：先扫描并定好计划，确认没有问题再建文件夹
        // （没有新素材、去处不全时什么都不创建）。
        let planned = if selection.is_some() || analyzed.is_some() {
            let scan = plan::scan_for_copy(&card, &opts.rules, self.platform.as_ref())
                .map_err(|e| e.to_string())?;
            let selection = selection.unwrap_or_default();
            selection
                .require_any(&scan, &opts.unknown_policy)
                .map_err(|e| e.to_string())?;
            if let Some((_, grouping)) = &analyzed {
                grouping
                    .matches_card(scan.result.copyable())
                    .map_err(|file| t!("grouping.start.card_changed", file = file))?;
            }
            let mut planned = scan
                .into_plan(vec![plan.path.clone()], &opts, |f| {
                    selection
                        .excludes_source(f)
                        .map_or(Assign::Target(0), Assign::OutOfScope)
                })
                .map_err(|e| e.to_string())?;
            if let Some((placement, _)) = &analyzed {
                placement.apply(&mut planned).map_err(|e| e.to_string())?;
            }
            Some(planned)
        } else {
            None
        };
        self.protect_folders(vec![plan.path.clone()]);
        target::create_target(&plan, append).map_err(|e| e.to_string())?;

        let this = Arc::clone(self);
        let created_folder = !plan.exists;
        let project_dir = plan.path;
        if created_folder {
            opts.new_targets.push(project_dir.clone());
        }
        self.spawn_import(claim, card.clone(), move |on_event, control| {
            let platform = this.platform.as_ref();
            let planned = match planned {
                Some(planned) => Ok(planned),
                None => plan::plan_single(&card, &project_dir, &opts, platform),
            };
            let result = planned.and_then(|plan| {
                this.copy_planned(&card, &plan);
                run_import_controlled(&card, &plan, &opts, platform, on_event, control)
            });
            // 什么都没得拷时，不留下刚为这次任务新建的空文件夹（只删空目录）。
            if created_folder && matches!(result, Err(CoreError::NothingToCopy(_))) {
                let _ = std::fs::remove_dir(&project_dir);
            }
            result
        })
    }

    fn claim_job(self: &Arc<Self>, kind: JobKind) -> Result<JobClaim, String> {
        let mut job = lock(&self.job);
        if let Some(running) = job.as_ref() {
            return Err(match running.kind {
                JobKind::Copy => t!("app.text.copy_running"),
                JobKind::Verify => t!("app.busy.verify"),
                JobKind::Clear => t!("app.busy.clear"),
            });
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let control = Arc::new(CopyControl::new());
        *job = Some(Job {
            kind,
            cancel: Arc::clone(&cancel),
            control: Arc::clone(&control),
            copy: None,
            folders: Vec::new(),
        });
        drop(job);
        // 拷贝和核实优先：缩略图生成让路。
        if kind != JobKind::Clear {
            self.cull_throttle(true);
        }
        Ok(JobClaim {
            service: Arc::clone(self),
            cancel,
            control,
            armed: true,
        })
    }

    /// 记下当前任务要写或要读来核对的本地位置；必须在动它们之前调用。任务结束自动放开。
    fn protect_folders(&self, folders: Vec<PathBuf>) {
        if let Some(job) = lock(&self.job).as_mut() {
            job.folders = folders;
        }
    }

    fn release_job(&self) {
        *lock(&self.job) = None;
        self.cull_throttle(false);
    }

    /// 在后台线程执行一次拷贝：转发进度事件，结束时记下结果并发 `import-finished`。
    fn spawn_import(
        self: &Arc<Self>,
        mut claim: JobClaim,
        card: Card,
        run: impl FnOnce(
            &mut dyn FnMut(&ImportEvent),
            &CopyControl,
        ) -> cardcopy_core::Result<CopyOutcome>
        + Send
        + 'static,
    ) -> Result<(), String> {
        // 新的拷贝开始后，旧的拷贝结果不再作为清卡依据（取消或出错时也不会留下）。
        // 这张卡在新任务跑完并全部通过之前不能清。
        let previous = self.basis_copy_started(&card);
        *lock(&self.last_copy) = None;
        let this = Arc::clone(self);
        let control = Arc::clone(&claim.control);
        thread::Builder::new()
            .name("import".into())
            .spawn(move || {
                // 长时间拷贝期间不让电脑自动睡眠（睡眠会让读卡器断电）。
                let _awake = KeepAwake::new();
                let sink = Arc::clone(&this.sink);
                let mut on_event = |e: &ImportEvent| {
                    let event = dto::import_event_dto(e);
                    this.note_copy_event(e, &event);
                    emit(sink.as_ref(), events::IMPORT_EVENT, &event);
                };
                // 程序缺陷导致 panic 时也要结束任务、通知界面，不能让界面永远停在「拷贝中」。
                let result = catch_unwind(AssertUnwindSafe(|| run(&mut on_event, &control)))
                    .unwrap_or_else(|_| Err(internal_error()));
                // 取消后电脑上少了文件，出错时也可能已经拷了一部分：都要让索引重看。
                let targets: Vec<PathBuf> = this
                    .copy_job()
                    .into_iter()
                    .flat_map(|j| j.targets)
                    .map(|t| PathBuf::from(t.path))
                    .collect();
                let mut discard = None;
                let result = result.and_then(|outcome| match outcome {
                    CopyOutcome::Finished(report) => Ok(*report),
                    CopyOutcome::Discarded(report) => {
                        discard = Some(dto::copying::discard_dto(&report));
                        Err(CoreError::Cancelled)
                    }
                });
                this.basis_copy_ended(&card, previous, &result);
                let finished = match result {
                    Ok(r) => {
                        let dto = dto::report_dto(&r);
                        // 能不能清卡由 core 按整张卡判断。
                        *lock(&this.last_copy) = Some(r);
                        FinishedDto {
                            completed: true,
                            cancelled: false,
                            error: None,
                            error_code: None,
                            report: Some(dto),
                            discard: None,
                        }
                    }
                    Err(CoreError::Cancelled) => FinishedDto {
                        completed: false,
                        cancelled: true,
                        error: None,
                        error_code: None,
                        report: None,
                        discard,
                    },
                    Err(e) => {
                        tracing::error!("{}", t!("app.text.copy_aborted", error = e));
                        FinishedDto {
                            completed: false,
                            cancelled: false,
                            error: Some(e.to_string()),
                            error_code: Some(e.code()),
                            report: None,
                            discard: None,
                        }
                    }
                };
                this.release_job();
                emit(this.sink.as_ref(), events::IMPORT_FINISHED, &finished);
                // 取消或出错时也可能已经拷完一部分，同样重新分类。
                this.after_copy(&targets);
            })
            // 启动失败时 claim 在函数返回时释放任务位置。
            .map_err(|e| t!("app.text.copy_thread_failed", error = e))?;
        claim.armed = false;
        Ok(())
    }

    /// 安全弹出列表中的一张卡。
    pub fn eject_card(self: &Arc<Self>, key: &str) -> Result<(), String> {
        if lock(&self.job).is_some() {
            return Err(t!("app.text.eject_busy"));
        }
        let card = lock(&self.cards)
            .find(key)
            .map(|e| e.card.clone())
            .ok_or_else(|| t!("scan.preview.card_gone"))?;
        tracing::info!(
            "{}",
            t!("app.text.eject_requested", root = card.root.display())
        );
        // 选片里正开着这张卡上的文件夹：先放开，否则弹不出来。
        self.cull_release_card(&card);
        clear::eject(&card, self.platform.as_ref()).map_err(|e| e.to_string())?;
        self.poll_cards();
        Ok(())
    }
}

/// 后台任务 panic 时报告给界面的错误（panic 详情已由日志的 panic 钩子记录）。
fn internal_error() -> CoreError {
    CoreError::Platform(t!("app.text.internal_error"))
}

fn nothing_copied() -> ClearErrorDto {
    ClearErrorDto::new(clear::code::NOTHING_COPIED, t!("app.text.nothing_to_clear"))
}

#[cfg(test)]
mod tests;
