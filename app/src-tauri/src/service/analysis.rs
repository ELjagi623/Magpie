//! 卡分析、分组与分组拷贝（第二轮 P3）。
//!
//! - 分析在后台线程读每个素材的拍摄信息，结果按「卡 + 这次插卡」缓存；拔卡、换卡后作废。
//! - 分组状态只存在后端：界面发操作、取视图。每次变化换一个版本号，开始拷贝时版本号
//!   对不上就拒绝（用户看到的必须就是要执行的）。
//! - 开始分组拷贝时重新扫描卡，卡上要拷的文件必须恰好还是分析时的那批，否则拒绝；生成
//!   拷贝计划用的就是核对过的这一次扫描结果。

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_core::card::Card;
use cardcopy_core::config::{CameraCorrection, Config};
use cardcopy_core::grouping::{
    AnalyzedFile, Grouping, TimeSettings, UNKNOWN_CAMERA, analyze_files,
};
use cardcopy_core::import::{ImportOptions, check_destination, run_import_controlled};
use cardcopy_core::media::{jpeg_data_uri, read_thumbnail};
use cardcopy_core::plan::{self, Assign, UnknownPolicy};
use cardcopy_core::scan::ScanRules;
use cardcopy_core::selection::CopyScope;
use cardcopy_core::target::create_target;
use cardcopy_core::timeline::{DisplayTz, MAX_CORRECTION_MINUTES, format_offset};
use cardcopy_core::{CoreError, t};
use serde::Serialize;

use super::{AppService, JobKind, emit, events, lock};
use crate::dto;
use crate::dto::clearing::ScopeInput;
use crate::dto::grouping::{
    GroupOpInput, GroupedCopyInput, GroupingDto, ShotDto, ThumbSource, ViewFilter, grouping_view,
    shot_dto,
};
use crate::dto::structure::StructureInput;

/// 分析进度事件的最小间隔。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Serialize)]
struct AnalysisProgressEvent {
    card_key: String,
    done: usize,
    total: usize,
}

#[derive(Debug, Clone, Serialize)]
struct AnalysisFinishedEvent {
    card_key: String,
    /// `ready` / `failed` / `cancelled`。
    status: &'static str,
    error: Option<String>,
}

pub(super) struct CardAnalysis {
    session: Option<u64>,
    /// 区分同一张卡的先后两次分析，过期的结果丢掉。
    run: u64,
    state: State,
}

enum State {
    Running {
        cancel: Arc<AtomicBool>,
        done: usize,
        total: usize,
    },
    Ready(Box<Ready>),
    Failed(String),
    Cancelled,
}

struct Ready {
    grouping: Grouping,
    revision: u64,
    /// 拍摄组 → 缩略图 data URI。
    thumbs: HashMap<usize, Option<String>>,
}

impl CardAnalysis {
    fn cancel(&self) {
        if let State::Running { cancel, .. } = &self.state {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

static NEXT_RUN: AtomicU64 = AtomicU64::new(1);
/// 版本号全程递增：重新分析后旧版本号不会碰巧对上。
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// 配置里的时间设置；`keep` 里认不出相机的那一项只在本次分析内有效，原样保留。
fn time_settings(cfg: &Config, keep: Option<&TimeSettings>) -> TimeSettings {
    let mut corrections: HashMap<String, i64> = cfg
        .camera_corrections
        .iter()
        .map(|c| (c.camera.clone(), c.minutes))
        .collect();
    if let Some(minutes) = keep.and_then(|k| k.corrections.get(UNKNOWN_CAMERA)) {
        corrections.insert(UNKNOWN_CAMERA.to_string(), *minutes);
    }
    TimeSettings {
        tz: DisplayTz::parse(cfg.display_timezone.as_deref()).unwrap_or_default(),
        corrections,
    }
}

struct CachedThumbs<'a>(&'a mut HashMap<usize, Option<String>>);

impl ThumbSource for CachedThumbs<'_> {
    fn data_uri(&mut self, grouping: &Grouping, shot: usize) -> Option<String> {
        self.0
            .entry(shot)
            .or_insert_with(|| {
                let (file, thumb) = grouping.shot_thumbnail(shot)?;
                let data = read_thumbnail(&grouping.files()[file].path, thumb).ok()??;
                Some(jpeg_data_uri(&data))
            })
            .clone()
    }
}

impl AppService {
    // ---------- 分析 ----------

    /// 在后台读取这张卡上素材的拍摄信息。这次插卡已经分析过（或正在分析）时什么都不做，
    /// `force` 为真时重新来过。
    pub fn analyze_card(self: &Arc<Self>, card_key: &str, force: bool) -> Result<(), String> {
        let card = lock(&self.cards)
            .find(card_key)
            .map(|e| e.card.clone())
            .ok_or_else(|| t!("analyze.card_gone"))?;
        let session = card.session_id();
        let cancel = Arc::new(AtomicBool::new(false));
        let run = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
        {
            let mut all = lock(&self.analyses);
            if let Some(old) = all.get(card_key) {
                let usable = matches!(old.state, State::Running { .. } | State::Ready(_));
                if !force && old.session == session && usable {
                    return Ok(());
                }
                old.cancel();
            }
            self.drop_classification(card_key);
            all.insert(
                card_key.to_string(),
                CardAnalysis {
                    session,
                    run,
                    state: State::Running {
                        cancel: Arc::clone(&cancel),
                        done: 0,
                        total: 0,
                    },
                },
            );
        }
        let this = Arc::clone(self);
        let key = card_key.to_string();
        thread::Builder::new()
            .name("analyze".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    this.run_analysis(&card, &key, run, &cancel)
                }))
                .unwrap_or_else(|_| Err(CoreError::InvalidPlan(t!("analyze.internal"))));
                this.finish_analysis(&key, run, result);
            })
            .map_err(|e| {
                lock(&self.analyses).remove(card_key);
                t!("analyze.log.failed", error = e)
            })?;
        Ok(())
    }

    fn run_analysis(
        &self,
        card: &Card,
        key: &str,
        run: u64,
        cancel: &AtomicBool,
    ) -> cardcopy_core::Result<Vec<AnalyzedFile>> {
        let rules = ScanRules::from_config(&lock(&self.config));
        let scan = plan::scan_for_copy(card, &rules, self.platform.as_ref())?;
        tracing::info!(
            "{}",
            t!(
                "analyze.log.start",
                root = card.root.display(),
                count = scan.result.copyable_count(),
            )
        );
        let mut last: Option<Instant> = None;
        let mut progress = |done: usize, total: usize| {
            if let Some(a) = lock(&self.analyses).get_mut(key)
                && a.run == run
                && let State::Running {
                    done: d, total: n, ..
                } = &mut a.state
            {
                (*d, *n) = (done, total);
            }
            if done == total || last.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
                last = Some(Instant::now());
                emit(
                    self.sink.as_ref(),
                    events::ANALYSIS_PROGRESS,
                    &AnalysisProgressEvent {
                        card_key: key.to_string(),
                        done,
                        total,
                    },
                );
            }
        };
        analyze_files(card, &scan, self.platform.as_ref(), &mut progress, cancel)
    }

    fn finish_analysis(
        self: &Arc<Self>,
        key: &str,
        run: u64,
        result: cardcopy_core::Result<Vec<AnalyzedFile>>,
    ) {
        let (state, status, error) = match result {
            Ok(files) => {
                let settings = time_settings(&lock(&self.config), None);
                let ready = Ready {
                    grouping: Grouping::new(files, settings),
                    revision: next_revision(),
                    thumbs: HashMap::new(),
                };
                (State::Ready(Box::new(ready)), "ready", None)
            }
            Err(CoreError::Cancelled) => {
                tracing::info!("{}", t!("analyze.log.cancelled"));
                (State::Cancelled, "cancelled", None)
            }
            Err(e) => {
                tracing::warn!("{}", t!("analyze.log.failed", error = e));
                (State::Failed(e.to_string()), "failed", Some(e.to_string()))
            }
        };
        {
            let mut all = lock(&self.analyses);
            // 已经被新的分析取代，或卡被拔了：结果丢掉，也不通知。
            let Some(entry) = all.get_mut(key).filter(|a| a.run == run) else {
                return;
            };
            entry.state = state;
        }
        emit(
            self.sink.as_ref(),
            events::ANALYSIS_FINISHED,
            &AnalysisFinishedEvent {
                card_key: key.to_string(),
                status,
                error,
            },
        );
        if status == "ready" {
            self.request_classify(key);
        }
    }

    /// 分析完成的卡。
    pub(super) fn analyzed_cards(&self) -> Vec<String> {
        lock(&self.analyses)
            .iter()
            .filter(|(_, a)| matches!(a.state, State::Ready(_)))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// 这次插卡的分析结果（逐文件）；还没读完或已经作废为 `None`。
    pub(super) fn analyzed_files(
        &self,
        card_key: &str,
        session: Option<u64>,
    ) -> Option<Vec<AnalyzedFile>> {
        match lock(&self.analyses).get(card_key) {
            Some(CardAnalysis {
                session: s,
                state: State::Ready(ready),
                ..
            }) if *s == session => Some(ready.grouping.files().to_vec()),
            _ => None,
        }
    }

    /// 这次插卡现在的分组；还没读完或已经作废为 `None`。
    pub(super) fn analyzed_grouping(
        &self,
        card_key: &str,
        session: Option<u64>,
    ) -> Option<Grouping> {
        match lock(&self.analyses).get(card_key) {
            Some(CardAnalysis {
                session: s,
                state: State::Ready(ready),
                ..
            }) if *s == session => Some(ready.grouping.clone()),
            _ => None,
        }
    }

    pub fn cancel_analysis(&self, card_key: &str) {
        if let Some(a) = lock(&self.analyses).get(card_key) {
            a.cancel();
        }
    }

    /// 拔掉或换掉的卡的分析结果作废。
    pub(super) fn prune_analyses(&self) {
        let live: HashMap<String, Option<u64>> = lock(&self.cards)
            .all()
            .map(|e| (dto::card_key(&e.card), e.card.session_id()))
            .collect();
        lock(&self.analyses).retain(|key, a| {
            let keep = live.get(key) == Some(&a.session);
            if !keep {
                a.cancel();
            }
            keep
        });
        self.prune_classifications();
        self.prune_clearing();
    }

    /// 分类规则变了，旧的分析结果作废。
    pub(super) fn drop_analyses(&self) {
        for (_, a) in lock(&self.analyses).drain() {
            a.cancel();
        }
        self.drop_classifications();
    }

    // ---------- 分组 ----------

    /// 与拷贝引擎的 [`UnknownPolicy`] 同一套判断：选了「本次不拷」时只跳过用户看过的。
    fn ignored_unknown(
        &self,
        card_key: &str,
        session: Option<u64>,
        skip_unknown: bool,
    ) -> impl Fn(&AnalyzedFile) -> bool + use<> {
        let reviewed: HashSet<String> = if skip_unknown {
            self.reviewed_unknown_for(card_key, session)
        } else {
            HashSet::new()
        };
        move |f: &AnalyzedFile| f.unknown && reviewed.contains(&f.rel)
    }

    #[cfg(test)]
    pub fn get_grouping(
        &self,
        card_key: &str,
        unknown_policy: Option<&str>,
    ) -> Result<GroupingDto, String> {
        self.get_scoped_grouping(card_key, unknown_policy, None)
    }

    /// 分组视图。带拷贝范围时分组只包含要拷的文件。
    pub fn get_scoped_grouping(
        &self,
        card_key: &str,
        unknown_policy: Option<&str>,
        scope: Option<&ScopeInput>,
    ) -> Result<GroupingDto, String> {
        let skip = dto::parse_unknown_policy(unknown_policy)?;
        let kind = scope
            .map(ScopeInput::scope)
            .transpose()?
            .unwrap_or_default();
        // 现在写不进去的位置不给目标路径。
        let root = self.connected_copy_root();
        let session = lock(&self.analyses).get(card_key).and_then(|a| a.session);
        let ignore = self.ignored_unknown(card_key, session, skip);
        let (selection, class_revision) = self.selection_for_view(card_key, session, scope)?;
        let classes = self.classification_of(card_key, session);
        let mut all = lock(&self.analyses);
        let Some(entry) = all.get_mut(card_key) else {
            return Ok(GroupingDto::status(card_key, "none"));
        };
        Ok(match &mut entry.state {
            State::Running { done, total, .. } => GroupingDto {
                done: *done,
                total: *total,
                ..GroupingDto::status(card_key, "running")
            },
            State::Failed(e) => GroupingDto {
                error: Some(e.clone()),
                ..GroupingDto::status(card_key, "failed")
            },
            State::Cancelled => GroupingDto::status(card_key, "cancelled"),
            State::Ready(ready) => GroupingDto {
                view: Some(grouping_view(
                    &ready.grouping,
                    ready.revision,
                    root.as_deref(),
                    &ViewFilter {
                        unknown: &ignore,
                        out_of_scope: &|f| selection.excludes_analyzed(f),
                        class_revision: (kind != CopyScope::All)
                            .then_some(class_revision)
                            .flatten(),
                        scope_pending: kind != CopyScope::All && class_revision.is_none(),
                        classes: classes.as_deref(),
                    },
                    &mut CachedThumbs(&mut ready.thumbs),
                )),
                ..GroupingDto::status(card_key, "ready")
            },
        })
    }

    fn with_ready<T>(
        &self,
        card_key: &str,
        f: impl FnOnce(&mut Ready) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut all = lock(&self.analyses);
        match all.get_mut(card_key).map(|a| &mut a.state) {
            Some(State::Ready(ready)) => f(ready),
            _ => Err(t!("analyze.not_ready")),
        }
    }

    #[cfg(test)]
    pub fn grouping_op(
        &self,
        card_key: &str,
        op: GroupOpInput,
        unknown_policy: Option<&str>,
    ) -> Result<GroupingDto, String> {
        self.scoped_grouping_op(card_key, op, unknown_policy, None)
    }

    pub fn scoped_grouping_op(
        &self,
        card_key: &str,
        op: GroupOpInput,
        unknown_policy: Option<&str>,
        scope: Option<&ScopeInput>,
    ) -> Result<GroupingDto, String> {
        let op = op.into_op()?;
        self.with_ready(card_key, |ready| {
            ready.grouping.apply(op).map_err(|e| e.to_string())?;
            ready.revision = next_revision();
            Ok(())
        })?;
        self.get_scoped_grouping(card_key, unknown_policy, scope)
    }

    #[cfg(test)]
    /// 一个分组里的全部拍摄组（按时间），用来调整分界点。
    pub fn get_group_shots(&self, card_key: &str, group: u32) -> Result<Vec<ShotDto>, String> {
        self.get_scoped_group_shots(card_key, group, None)
    }

    /// 同上，只列有要拷文件的拍摄组。
    pub fn get_scoped_group_shots(
        &self,
        card_key: &str,
        group: u32,
        scope: Option<&ScopeInput>,
    ) -> Result<Vec<ShotDto>, String> {
        let session = lock(&self.analyses).get(card_key).and_then(|a| a.session);
        let (selection, _) = self.selection_for_view(card_key, session, scope)?;
        self.with_ready(card_key, |ready| {
            let g = &ready.grouping;
            Ok(g.visible_shots(group, &|f| selection.excludes_analyzed(f))
                .into_iter()
                .map(|s| shot_dto(g, s))
                .collect())
        })
    }

    /// 设置显示时区（`None` 跟随电脑），记进配置，全部分组按新时间重新建议。
    pub fn set_display_tz(&self, timezone: Option<&str>) -> Result<(), String> {
        let tz = DisplayTz::parse(timezone).map_err(|e| e.to_string())?;
        self.update_config(|c| {
            c.display_timezone = tz.setting();
            Ok(())
        })?;
        tracing::info!(
            "{}",
            t!(
                "timezone.log.set",
                value = tz.setting().unwrap_or_else(|| t!("timezone.system")),
            )
        );
        self.apply_time_settings();
        Ok(())
    }

    /// 按相机整体校正时间（分钟，0 为取消）。只影响分组、排序和默认日期。
    pub fn set_camera_offset(
        &self,
        card_key: &str,
        camera: &str,
        minutes: i64,
    ) -> Result<(), String> {
        if !(-MAX_CORRECTION_MINUTES..=MAX_CORRECTION_MINUTES).contains(&minutes) {
            return Err(t!("timezone.offset_too_large"));
        }
        let remembered = camera != UNKNOWN_CAMERA;
        self.with_ready(card_key, |ready| {
            if !ready.grouping.cameras().iter().any(|c| c.key == camera) {
                return Err(t!("timezone.no_camera"));
            }
            if !remembered {
                // 认不出的相机可能每张卡都不是同一台，不记进配置。
                let mut settings = ready.grouping.settings().clone();
                settings.corrections.insert(camera.to_string(), minutes);
                ready.grouping.set_settings(settings);
                ready.revision = next_revision();
            }
            Ok(())
        })?;
        if remembered {
            self.update_config(|c| {
                c.camera_corrections.retain(|x| x.camera != camera);
                if minutes != 0 {
                    c.camera_corrections.push(CameraCorrection {
                        camera: camera.to_string(),
                        minutes,
                    });
                }
                Ok(())
            })?;
            self.apply_time_settings();
        }
        tracing::info!(
            "{}",
            t!("timezone.log.offset", camera = camera, minutes = minutes)
        );
        Ok(())
    }

    fn apply_time_settings(&self) {
        // 选片里打开着的文件夹按新设置重算拍摄时间。
        self.cull_retime();
        let cfg = lock(&self.config).clone();
        for a in lock(&self.analyses).values_mut() {
            if let State::Ready(ready) = &mut a.state {
                let settings = time_settings(&cfg, Some(ready.grouping.settings()));
                if &settings != ready.grouping.settings() {
                    ready.grouping.set_settings(settings);
                    ready.revision = next_revision();
                }
            }
        }
    }

    // ---------- 分组拷贝 ----------

    #[cfg(test)]
    /// 按当前分组开始拷贝（全部拷贝）。要重新扫描卡，调用方应放在后台线程。
    pub fn start_grouped_copy(
        self: &Arc<Self>,
        card_key: &str,
        grouped: &GroupedCopyInput,
        unknown_policy: Option<&str>,
    ) -> Result<(), String> {
        self.start_scoped_grouped_copy(card_key, grouped, unknown_policy, None, None)
    }

    pub fn start_scoped_grouped_copy(
        self: &Arc<Self>,
        card_key: &str,
        grouped: &GroupedCopyInput,
        unknown_policy: Option<&str>,
        scope: Option<&ScopeInput>,
        structure: Option<&StructureInput>,
    ) -> Result<(), String> {
        let skip_unknown = dto::parse_unknown_policy(unknown_policy)?;
        let structure = structure.map(StructureInput::parse).transpose()?;
        // 拷贝结果要记在「现在这次插卡」上，开始前先刷新一次。
        self.poll_cards();
        // 先占住任务位置：准备期间不能开始另一个任务。出错返回时自动释放。
        let claim = self.claim_job(JobKind::Copy)?;
        let card = lock(&self.cards)
            .find(card_key)
            .map(|e| e.card.clone())
            .ok_or_else(|| t!("analyze.card_gone"))?;
        let root = self.require_copy_root()?;
        let cfg = lock(&self.config).clone();
        let session = card.session_id();
        let grouping = match lock(&self.analyses).get(card_key) {
            Some(CardAnalysis {
                session: s,
                state: State::Ready(ready),
                ..
            }) if *s == session => {
                if ready.revision != grouped.revision {
                    return Err(t!("grouping.start.stale"));
                }
                ready.grouping.clone()
            }
            _ => return Err(t!("analyze.not_ready")),
        };
        let ignore = self.ignored_unknown(card_key, session, skip_unknown);
        let selection = self
            .selection_to_copy(card_key, session, scope)?
            .unwrap_or_default();

        let mut opts = ImportOptions::from_config(&cfg, &self.paths.data_dir);
        opts.storage_root = Some(root.clone());
        opts.faults = lock(&self.faults).clone();
        // 每个项目文件夹里都用同一套结构。
        let placement = structure.and_then(|(layout, custom)| {
            opts.layout = layout;
            custom.map(|s| s.place(&grouping))
        });
        if skip_unknown {
            opts.unknown_policy = UnknownPolicy::Skip {
                reviewed: Some(self.reviewed_unknown_for(card_key, session)),
            };
        }
        let scan = plan::scan_for_copy(&card, &opts.rules, self.platform.as_ref())
            .map_err(|e| e.to_string())?;
        grouping
            .matches_card(scan.result.copyable())
            .map_err(|file| t!("grouping.start.card_changed", file = file))?;
        // 没有新素材时在这里结束，什么文件夹都不建。
        selection
            .require_any(&scan, &opts.unknown_policy)
            .map_err(|e| e.to_string())?;
        let layout = grouping
            .layout(&root, &|f| ignore(f) || selection.excludes_analyzed(f))
            .map_err(|e| e.to_string())?;

        let blocked: Vec<&str> = layout
            .folders
            .iter()
            .filter(|f| f.target.exists && !grouped.append.contains(&f.group))
            .map(|f| f.target.folder_name.as_str())
            .collect();
        if !blocked.is_empty() {
            return Err(t!(
                "grouping.start.target_exists",
                folders = blocked.join(", "),
            ));
        }
        tracing::info!(
            "{}",
            t!(
                "grouping.start.log",
                count = layout.folders.len(),
                timezone = format_offset(grouping.settings().tz.current_offset()),
            )
        );
        // 建任何文件夹之前先确认没有目标在素材卡上（对卡只读）。
        for folder in &layout.folders {
            check_destination(&card, &folder.target.path, self.platform.as_ref())
                .map_err(|e| e.to_string())?;
        }
        self.protect_folders(
            layout
                .folders
                .iter()
                .map(|f| f.target.path.clone())
                .collect(),
        );
        // 先把计划定下来：去处不全之类的问题要在建任何文件夹之前发现。
        let targets = layout
            .folders
            .iter()
            .map(|f| f.target.path.clone())
            .collect();
        let mut plan = scan
            .into_plan(targets, &opts, |f| {
                if let Some(reason) = selection.excludes_source(f) {
                    return Assign::OutOfScope(reason);
                }
                // 刚核对过：每个要拷的文件都在分组里。万一没有，宁可让计划生成失败。
                layout.assign(&f.rel).unwrap_or(Assign::Target(usize::MAX))
            })
            .map_err(|e| e.to_string())?;
        if let Some(placement) = placement {
            placement.apply(&mut plan).map_err(|e| e.to_string())?;
        }
        let mut created: Vec<PathBuf> = Vec::new();
        for folder in &layout.folders {
            tracing::info!(
                "{}",
                t!(
                    "grouping.start.log_folder",
                    folder = folder.target.path.display(),
                    files = folder.files,
                    append = if folder.target.exists {
                        t!("grouping.start.log_append")
                    } else {
                        String::new()
                    },
                )
            );
            if let Err(e) = create_target(&folder.target, folder.target.exists) {
                remove_empty(&created);
                return Err(e.to_string());
            }
            if !folder.target.exists {
                created.push(folder.target.path.clone());
            }
        }
        let this = Arc::clone(self);
        opts.new_targets.clone_from(&created);
        self.spawn_import(claim, card.clone(), move |on_event, control| {
            this.copy_planned(&card, &plan);
            let result = run_import_controlled(
                &card,
                &plan,
                &opts,
                this.platform.as_ref(),
                on_event,
                control,
            );
            // 没有拷完时不留下刚为这次任务新建的空文件夹（只删空目录）。
            if result.is_err() {
                remove_empty(&created);
            }
            result
        })
    }
}

/// 只删空目录：有任何内容都删不掉。
fn remove_empty(dirs: &[PathBuf]) {
    for dir in dirs {
        let _ = std::fs::remove_dir(dir);
    }
}
