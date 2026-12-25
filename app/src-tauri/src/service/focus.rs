//! 失焦照片筛查在界面层的部分（第二轮 P11，R15，**试验性**）：后台分析、保留标记、一键
//! 删除疑似失焦。算法见 [`cardcopy_core::focus`]。
//!
//! # 不变量
//!
//! - 只在用户发起时分析，只分析**打开着的文件夹**里、界面按号给出的 JPEG / RAW（视频不
//!   参与）。分析只读文件，结果存数据目录的缓存；取消后已分析完的保留，下次只做剩下的
//!   （R15.16）。
//! - 同一时间只有一次分析。换文件夹、换根目录、要弹出或清卡时（[`AppService::stop_focus`]，
//!   在 `release_folder` 里）先取消并**等它停下**，不占着盘。
//! - 拷贝 / 核实进行中分析只用一个后台优先级的线程（R16.5，[`AppService::throttle_focus`]）。
//! - 严格程度不在后端：界面拿分数自己分类，调节不重新分析（R15.4）。只有一键删除时由界面
//!   把严格程度带过来，后端**用自己现读的结果和标记重算**要删哪些。
//! - 一键删除只删「疑似失焦 ∧ 没标保留 ∧ 没打星或颜色标签」的（R15.13、R15.14）；同一
//!   次拍摄（同目录同主文件名）的另一个文件标了保留或打过星的也不删；无法判断、没分析的
//!   永远不删。删除本身走第二轮 P10 的回收站流程（[`AppService::delete_files`]），不另写
//!   删除代码。保留标记读不出来时整批拒绝。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use cardcopy_core::browse::Entry;
use cardcopy_core::browse::catalog::Catalog;
use cardcopy_core::focus::keep::{self, KeepCache, KeepMarks, Shot};
use cardcopy_core::focus::runner::{self, Control, Task};
use cardcopy_core::focus::{self, Outcome, Pick};
use cardcopy_core::media::MediaKind;
use cardcopy_core::pairing;
use cardcopy_core::thumbs::service::ThumbSource;
use cardcopy_core::{i18n, t};

use super::{AppService, JobKind, emit, events, lock};
use crate::dto::focus::{
    FocusDeletePreviewDto, FocusFailureDto, FocusFinishedEvent, FocusKeepDto, FocusProgressDto,
    FocusProgressEvent, FocusResultDto, FocusStartDto, FocusStartInput, FocusStateDto,
    FocusThresholdsDto,
};
use crate::dto::removal::{DeleteExpectation, DeletePreviewDto, DeleteRefusalDto, DeleteResultDto};

/// 结束事件里最多列出这么多个没分析成的。
const MAX_FAILURES: usize = 50;

pub mod code {
    pub const BUSY: &str = "focus.refused.busy";
    pub const FOLDER_CHANGED: &str = "focus.refused.folder_changed";
    pub const BAD_REQUEST: &str = "focus.refused.bad_request";
    pub const LOADING: &str = "focus.refused.loading";
    pub const KEEP_UNREADABLE: &str = "focus.refused.keep_unreadable";
    pub const NOTHING: &str = "focus.refused.nothing";
    pub const CHANGED_SINCE_PREVIEW: &str = "focus.refused.changed_since_preview";
}

fn refusal(code: &'static str) -> DeleteRefusalDto {
    DeleteRefusalDto {
        code,
        message: i18n::tr(code, &[]),
    }
}

fn is_photo(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Jpeg | MediaKind::Raw)
}

struct Running {
    run: u64,
    generation: u64,
    control: Arc<Control>,
    progress: FocusProgressDto,
    /// 取消的原因（取消时记下）。
    reason: Option<&'static str>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub(super) struct FocusState {
    catalog: OnceLock<Arc<Catalog>>,
    keep: KeepCache,
    /// 写保留标记、一键删除互斥（删的时候标记不能变）。
    keep_write: Mutex<()>,
    running: Mutex<Option<Running>>,
    next_run: AtomicU64,
}

/// 一键删除算出来的结果。
struct FocusPlan {
    candidates: Vec<u64>,
    counts: HashMap<Pick, usize>,
}

fn result_dto(id: u64, path: &str, outcome: &Outcome) -> FocusResultDto {
    FocusResultDto {
        id,
        path: path.to_string(),
        score: outcome.score,
        sharpness: outcome.score.map(focus::sharpness),
        unsure: outcome.unsure.clone(),
        unsure_text: outcome.unsure.as_deref().map(|c| i18n::tr(c, &[])),
        source: outcome.source.clone(),
    }
}

fn thresholds() -> FocusThresholdsDto {
    FocusThresholdsDto {
        loose: focus::LOOSE,
        standard: focus::STANDARD,
        strict: focus::STRICT,
    }
}

/// 认保留标记用的身份。
fn shot(entry: &Entry, source: &ThumbSource) -> Shot {
    let info = entry.info.as_ref();
    Shot {
        path: source.path.display().to_string(),
        name: entry.name.clone(),
        capture: info.and_then(|i| i.capture.clone()),
        model: info.and_then(|i| i.model.clone()),
    }
}

fn marked(entry: &Entry) -> bool {
    entry
        .info
        .as_ref()
        .is_some_and(|i| focus::user_marked(&i.marks))
}

impl AppService {
    fn focus_catalog(&self) -> Arc<Catalog> {
        Arc::clone(
            self.focus
                .catalog
                .get_or_init(|| Arc::new(Catalog::new(&self.paths.data_dir))),
        )
    }

    fn keep_marks(&self) -> std::io::Result<Arc<KeepMarks>> {
        self.focus.keep.load(&self.paths.data_dir)
    }

    /// 现有的分析结果（按号）。
    fn stored_outcomes(&self, sources: &[ThumbSource]) -> HashMap<u64, Outcome> {
        let wanted: Vec<(String, u64, i64)> = sources
            .iter()
            .map(|s| (s.path_key.clone(), s.size, s.mtime_ns))
            .collect();
        let found = self.focus_catalog().focus_get(&wanted);
        sources
            .iter()
            .filter_map(|s| Some((s.id, found.get(&s.path_key)?.clone())))
            .collect()
    }

    /// 打开着的文件夹里已有的分析结果和保留标记。
    pub fn focus_state(self: &Arc<Self>, generation: u64) -> Result<FocusStateDto, String> {
        let (_, entries, _) = self
            .opened_listing(generation)
            .ok_or_else(|| t!(code::FOLDER_CHANGED))?;
        let photos: Vec<&Entry> = entries.iter().filter(|e| is_photo(e.kind)).collect();
        let ids: Vec<u64> = photos.iter().map(|e| e.id).collect();
        let sources = self
            .opened_sources(generation, &ids)
            .ok_or_else(|| t!(code::FOLDER_CHANGED))?;
        let by_id: HashMap<u64, &Entry> = photos.iter().map(|e| (e.id, *e)).collect();
        let outcomes = self.stored_outcomes(&sources);
        let mut results: Vec<FocusResultDto> = sources
            .iter()
            .filter_map(|s| {
                let entry = by_id.get(&s.id)?;
                Some(result_dto(s.id, &entry.rel, outcomes.get(&s.id)?))
            })
            .collect();
        results.sort_by(|a, b| a.path.cmp(&b.path));
        let (kept, keep_error) = match self.keep_marks() {
            Ok(marks) => (
                sources
                    .iter()
                    .filter_map(|s| {
                        let entry = by_id.get(&s.id)?;
                        marks.is_kept(&shot(entry, s)).then(|| entry.rel.clone())
                    })
                    .collect(),
                None,
            ),
            Err(e) => (Vec::new(), Some(t!(code::KEEP_UNREADABLE, error = e))),
        };
        let running = lock(&self.focus.running)
            .as_ref()
            .filter(|r| r.generation == generation)
            .map(|r| r.progress.clone());
        Ok(FocusStateDto {
            generation,
            results,
            kept,
            thresholds: thresholds(),
            running,
            keep_error,
        })
    }

    /// 开始分析。马上返回；进度和结果随 `focus-progress`、`focus-finished` 到达。
    pub fn start_focus(
        self: &Arc<Self>,
        generation: u64,
        input: &FocusStartInput,
    ) -> Result<FocusStartDto, String> {
        let wanted = |kind: MediaKind| match input.kinds.as_str() {
            "all" => Some(is_photo(kind)),
            "jpeg" => Some(kind == MediaKind::Jpeg),
            "raw" => Some(kind == MediaKind::Raw),
            _ => None,
        };
        wanted(MediaKind::Jpeg).ok_or_else(|| t!(code::BAD_REQUEST))?;
        let mut slot = lock(&self.focus.running);
        if slot.is_some() {
            return Err(t!(code::BUSY));
        }
        let (_, entries, _) = self
            .opened_listing(generation)
            .ok_or_else(|| t!(code::FOLDER_CHANGED))?;
        let rels: HashMap<u64, String> = entries.iter().map(|e| (e.id, e.rel.clone())).collect();
        let mut ids: Vec<u64> = input.ids.clone();
        ids.sort_unstable();
        ids.dedup();
        let sources = self
            .opened_sources(generation, &ids)
            .ok_or_else(|| t!(code::FOLDER_CHANGED))?;
        let mut skipped = ids.len() - sources.len();
        let mut chosen = Vec::new();
        for s in sources {
            if s.size > 0 && wanted(s.kind) == Some(true) {
                chosen.push(s);
            } else {
                skipped += 1;
            }
        }
        let mut already = 0;
        if !input.force {
            let done = self.stored_outcomes(&chosen);
            let before = chosen.len();
            chosen.retain(|s| !done.contains_key(&s.id));
            already = before - chosen.len();
        }
        let queued = chosen.len();
        if queued == 0 {
            return Ok(FocusStartDto {
                queued,
                already,
                skipped,
            });
        }
        let tasks: Vec<Task> = chosen
            .into_iter()
            .map(|s| Task {
                id: s.id,
                path: s.path,
                key: s.path_key,
                size: s.size,
                mtime_ns: s.mtime_ns,
                kind: s.kind,
            })
            .collect();
        let control = Arc::new(Control::default());
        control.set_throttled(
            lock(&self.job)
                .as_ref()
                .is_some_and(|j| j.kind != JobKind::Clear),
        );
        let run = self.focus.next_run.fetch_add(1, Ordering::Relaxed) + 1;
        let this = Arc::clone(self);
        let worker = Arc::clone(&control);
        tracing::info!("{}", t!("focus.log.start", count = queued));
        let thread = thread::Builder::new()
            .name("focus-runner".into())
            .spawn(move || this.run_focus(run, generation, &tasks, &rels, &worker))
            .map_err(|e| e.to_string())?;
        *slot = Some(Running {
            run,
            generation,
            control,
            progress: FocusProgressDto {
                done: 0,
                total: queued,
                failed: 0,
                eta_ms: None,
            },
            reason: None,
            thread: Some(thread),
        });
        Ok(FocusStartDto {
            queued,
            already,
            skipped,
        })
    }

    fn run_focus(
        self: &Arc<Self>,
        run: u64,
        generation: u64,
        tasks: &[Task],
        rels: &HashMap<u64, String>,
        control: &Control,
    ) {
        let catalog = self.focus_catalog();
        let mut failures: Vec<FocusFailureDto> = Vec::new();
        let summary = runner::run(
            tasks,
            runner::default_threads(),
            control,
            &catalog,
            &mut |p| {
                let progress = FocusProgressDto {
                    done: p.done,
                    total: p.total,
                    failed: p.failed,
                    eta_ms: p.eta.map(|d| d.as_millis() as u64),
                };
                let mut results = Vec::new();
                for f in p.batch {
                    let path = rels.get(&f.id).cloned().unwrap_or_default();
                    match (&f.outcome, &f.failure) {
                        (Some(o), _) => results.push(result_dto(f.id, &path, o)),
                        (None, Some((code, detail))) => {
                            tracing::warn!(
                                "{}",
                                t!(
                                    "focus.log.failed",
                                    path = path,
                                    reason = i18n::tr(code, &[])
                                )
                            );
                            tracing::debug!("focus failure detail: {detail}");
                            if failures.len() < MAX_FAILURES {
                                failures.push(FocusFailureDto {
                                    path,
                                    code,
                                    message: i18n::tr(code, &[]),
                                });
                            }
                        }
                        (None, None) => {}
                    }
                }
                if let Some(r) = lock(&self.focus.running).as_mut().filter(|r| r.run == run) {
                    r.progress = progress.clone();
                }
                emit(
                    self.sink.as_ref(),
                    events::FOCUS_PROGRESS,
                    &FocusProgressEvent {
                        generation,
                        progress,
                        results,
                    },
                );
            },
        );
        let reason = {
            let mut slot = lock(&self.focus.running);
            let mine = slot.as_ref().is_some_and(|r| r.run == run);
            let reason = slot
                .as_ref()
                .filter(|r| r.run == run)
                .and_then(|r| r.reason);
            if mine {
                *slot = None;
            }
            reason
        };
        let seconds = summary.elapsed.as_secs_f64();
        if summary.cancelled {
            tracing::info!(
                "{}",
                t!(
                    "focus.log.cancelled",
                    done = summary.done,
                    total = summary.total
                )
            );
        } else {
            tracing::info!(
                "{}",
                t!(
                    "focus.log.finished",
                    done = summary.done,
                    failed = summary.failed,
                    seconds = format!("{seconds:.1}")
                )
            );
        }
        emit(
            self.sink.as_ref(),
            events::FOCUS_FINISHED,
            &FocusFinishedEvent {
                generation,
                done: summary.done,
                total: summary.total,
                failed: summary.failed,
                cancelled: summary.cancelled,
                reason: if summary.cancelled { reason } else { None },
                elapsed_ms: summary.elapsed.as_millis() as u64,
                failures,
            },
        );
    }

    /// 用户点了取消。
    pub fn cancel_focus(&self) {
        self.stop_focus("user", false);
    }

    /// 取消正在进行的分析；`wait` 时等它停下（放开盘上的文件）。
    pub(super) fn stop_focus(&self, reason: &'static str, wait: bool) {
        let thread = {
            let mut slot = lock(&self.focus.running);
            let Some(r) = slot.as_mut() else {
                return;
            };
            r.reason.get_or_insert(reason);
            r.control.cancel();
            if wait { r.thread.take() } else { None }
        };
        if let Some(thread) = thread
            && thread.join().is_err()
        {
            tracing::warn!("focus runner panicked");
        }
    }

    /// 拷贝 / 核实开始或结束：分析让路。
    pub(super) fn throttle_focus(&self, on: bool) {
        if let Some(r) = lock(&self.focus.running).as_ref() {
            r.control.set_throttled(on);
        }
    }

    /// 给这些文件标上或去掉「保留」（只记在数据目录，不改照片）。
    pub fn set_focus_keep(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        keep: bool,
    ) -> Result<FocusKeepDto, String> {
        let (_, entries, _) = self
            .opened_listing(generation)
            .ok_or_else(|| t!(code::FOLDER_CHANGED))?;
        let by_id: HashMap<u64, &Entry> = entries
            .iter()
            .filter(|e| is_photo(e.kind))
            .map(|e| (e.id, e))
            .collect();
        let wanted: Vec<u64> = ids
            .iter()
            .copied()
            .filter(|id| by_id.contains_key(id))
            .collect();
        let sources = self
            .opened_sources(generation, &wanted)
            .ok_or_else(|| t!(code::FOLDER_CHANGED))?;
        let shots: Vec<(String, Shot)> = sources
            .iter()
            .filter_map(|s| {
                let entry = by_id.get(&s.id)?;
                Some((entry.rel.clone(), shot(entry, s)))
            })
            .collect();
        {
            let _write = lock(&self.focus.keep_write);
            let list: Vec<Shot> = shots.iter().map(|(_, s)| s.clone()).collect();
            keep::set(&self.paths.data_dir, &list, keep)
                .map_err(|e| t!("focus.keep.failed", error = e))?;
            self.focus.keep.forget();
        }
        tracing::info!(
            "{}",
            t!(
                if keep {
                    "focus.log.kept"
                } else {
                    "focus.log.unkept"
                },
                count = shots.len()
            )
        );
        let marks = self
            .keep_marks()
            .map_err(|e| t!(code::KEEP_UNREADABLE, error = e))?;
        let mut out = FocusKeepDto {
            kept: Vec::new(),
            unkept: Vec::new(),
        };
        for (rel, s) in &shots {
            if marks.is_kept(s) {
                out.kept.push(rel.clone());
            } else {
                out.unkept.push(rel.clone());
            }
        }
        Ok(out)
    }

    /// 一键删除要删哪些（现读结果、标记和保留重算）。只读。
    fn plan_focus_delete(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        strictness: f64,
    ) -> Result<FocusPlan, DeleteRefusalDto> {
        if !strictness.is_finite() {
            return Err(refusal(code::BAD_REQUEST));
        }
        let (_, entries, complete) = self
            .opened_listing(generation)
            .ok_or_else(|| refusal(code::FOLDER_CHANGED))?;
        if !complete {
            return Err(refusal(code::LOADING));
        }
        let keep = self.keep_marks().map_err(|e| DeleteRefusalDto {
            code: code::KEEP_UNREADABLE,
            message: t!(code::KEEP_UNREADABLE, error = e),
        })?;
        let wanted: HashSet<u64> = ids.iter().copied().collect();
        let present: HashSet<u64> = entries.iter().map(|e| e.id).collect();
        if !wanted.is_subset(&present) {
            return Err(refusal(code::FOLDER_CHANGED));
        }
        let chosen: Vec<&Entry> = entries
            .iter()
            .filter(|e| wanted.contains(&e.id) && is_photo(e.kind))
            .collect();
        // 同一次拍摄（同目录同主文件名）里任何一个标了保留或打过星，整组都不删。
        let groups: HashSet<(String, String)> =
            chosen.iter().map(|e| pairing::group_key(&e.rel)).collect();
        let related: Vec<&Entry> = entries
            .iter()
            .filter(|e| is_photo(e.kind) && groups.contains(&pairing::group_key(&e.rel)))
            .collect();
        let related_ids: Vec<u64> = related.iter().map(|e| e.id).collect();
        let sources = self
            .opened_sources(generation, &related_ids)
            .ok_or_else(|| refusal(code::FOLDER_CHANGED))?;
        let source_of: HashMap<u64, &ThumbSource> = sources.iter().map(|s| (s.id, s)).collect();
        let mut group_kept: HashSet<(String, String)> = HashSet::new();
        let mut group_marked: HashSet<(String, String)> = HashSet::new();
        for e in &related {
            let group = pairing::group_key(&e.rel);
            if marked(e) {
                group_marked.insert(group.clone());
            }
            if let Some(s) = source_of.get(&e.id)
                && keep.is_kept(&shot(e, s))
            {
                group_kept.insert(group);
            }
        }
        let chosen_sources: Vec<ThumbSource> = chosen
            .iter()
            .filter_map(|e| source_of.get(&e.id).map(|s| (*s).clone()))
            .collect();
        let outcomes = self.stored_outcomes(&chosen_sources);
        let mut plan = FocusPlan {
            candidates: Vec::new(),
            counts: HashMap::new(),
        };
        for e in chosen {
            let group = pairing::group_key(&e.rel);
            let verdict = focus::pick(
                outcomes.get(&e.id),
                group_kept.contains(&group),
                group_marked.contains(&group),
                strictness,
            );
            *plan.counts.entry(verdict).or_default() += 1;
            if verdict == Pick::Delete {
                plan.candidates.push(e.id);
            }
        }
        Ok(plan)
    }

    /// 一键删除疑似失焦的确认框内容。不修改任何东西。
    pub fn preview_focus_delete(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        strictness: f64,
        include_pairs: bool,
    ) -> FocusDeletePreviewDto {
        let refused = |r: DeleteRefusalDto| FocusDeletePreviewDto {
            delete: DeletePreviewDto {
                refused: Some(r),
                include_pairs,
                ..Default::default()
            },
            candidates: Vec::new(),
            soft: 0,
            kept: 0,
            marked: 0,
            unsure: 0,
            unanalyzed: 0,
            sharp: 0,
            strictness,
        };
        let plan = match self.plan_focus_delete(generation, ids, strictness) {
            Ok(p) => p,
            Err(r) => return refused(r),
        };
        let count = |p: Pick| plan.counts.get(&p).copied().unwrap_or(0);
        let delete = if plan.candidates.is_empty() {
            DeletePreviewDto {
                refused: Some(refusal(code::NOTHING)),
                include_pairs,
                ..Default::default()
            }
        } else {
            self.preview_delete(generation, &plan.candidates, include_pairs)
        };
        FocusDeletePreviewDto {
            delete,
            soft: count(Pick::Delete) + count(Pick::Kept) + count(Pick::Marked),
            kept: count(Pick::Kept),
            marked: count(Pick::Marked),
            unsure: count(Pick::Unsure),
            unanalyzed: count(Pick::NotAnalyzed),
            sharp: count(Pick::Sharp),
            candidates: plan.candidates,
            strictness,
        }
    }

    /// 执行一键删除：现算的要删的必须和确认框里的一样，然后走普通删除（回收站）。
    pub fn delete_focus(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        strictness: f64,
        include_pairs: bool,
        candidates: &[u64],
        expected: DeleteExpectation,
    ) -> Result<DeleteResultDto, DeleteRefusalDto> {
        // 删的这段时间里保留标记不能变。
        let _keep = lock(&self.focus.keep_write);
        let plan = self.plan_focus_delete(generation, ids, strictness)?;
        let now: HashSet<u64> = plan.candidates.iter().copied().collect();
        let shown: HashSet<u64> = candidates.iter().copied().collect();
        if now != shown || now.is_empty() {
            let r = refusal(code::CHANGED_SINCE_PREVIEW);
            tracing::warn!("{}", t!("delete.log.refused", reason = r.message));
            return Err(r);
        }
        tracing::info!(
            "{}",
            t!(
                "focus.log.delete",
                count = plan.candidates.len(),
                strictness = format!("{strictness:.0}")
            )
        );
        self.delete_files(generation, &plan.candidates, include_pairs, expected)
    }
}
