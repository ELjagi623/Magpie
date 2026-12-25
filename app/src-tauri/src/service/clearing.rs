//! 完整核实与整卡清卡在界面层的部分（第二轮 P5）。规则本身在 [`cardcopy_core::clear`] 和
//! [`cardcopy_core::verify`]，这里只管「依据属于哪次插卡」和任务调度。
//!
//! # 清卡依据与卡会话
//!
//! - 清卡依据（[`SessionBasis`]）**按卡会话号保存**。卡列表里这张卡的当前会话号才取得到
//!   它；拔卡、换介质、移除文件夹来源后插回来是新会话号，核实结果和清卡资格都从零开始。
//!   结束了的会话只为「最近一次拷贝」保留一份，用来说明为什么不能清（它过不了 core 的
//!   会话检查）。
//! - 往依据里写东西只有两处：拷贝任务结束、完整核实结束。两处都按任务开始时那次插卡的
//!   会话号写，换过卡就写到旧会话上，影响不到新插的卡。
//! - 拷贝任务一开始，这次插卡就进入「未完成」，跑完并全部通过之前不能用「删除素材文件」。
//!   快速格式化不看拷贝结果：没拷成的素材算没有备份，提示数量、用户勾选确认后执行（R7.2）；
//!   拷贝进行中则两种方式都不行。
//! - 所有清卡计划都经过 [`AppService::evaluate_clear`]：core 的护栏加上会话号比对。
//! - 拷贝、核实、清卡共用一个任务位置，互不重叠。清卡预检和开始清卡都要扫描整张卡，只
//!   **占住任务位置、不持锁**。

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;

use cardcopy_core::card::{Card, human_bytes};
use cardcopy_core::clear::{
    self, ClearMode, ClearPlan, ClearRefusal, ClearRequest, CopyState, Evaluation, Hints,
    SessionBasis,
};
use cardcopy_core::config::{Config, RootChoice};
use cardcopy_core::import::ImportReport;
use cardcopy_core::presets;
use cardcopy_core::scan::ScanRules;
use cardcopy_core::verify::{VerifyItem, VerifyProgress, attach_mark_proofs, verify_backup};
use cardcopy_core::{CoreError, t};
use cardcopy_platform::KeepAwake;

use super::{AppService, JobKind, emit, events, internal_error, lock, nothing_copied};
use crate::dto::clearing::{ClearExpectation, ClearVerifyDto, VerifyDto, verify_failure_dto};
use crate::dto::{self, ClearErrorDto, ClearFinishedDto, ClearPreviewDto, ClearProgressDto};

#[derive(Default)]
pub(super) struct ClearingState {
    /// 卡会话号 → 这次插卡的清卡依据。
    bases: Mutex<HashMap<u64, SessionBasis>>,
    /// 卡 key → （卡会话号, 最近一次核实任务的状态）。
    verifies: Mutex<HashMap<String, (Option<u64>, VerifyDto)>>,
}

/// 预检和开始清卡共用的结果。
struct Assessed {
    basis: SessionBasis,
    evaluation: Evaluation,
}

impl AppService {
    // ---------- 清卡依据 ----------

    /// 这次插卡的清卡依据（副本）；还什么都没做过就是空的。
    pub(super) fn basis_of(&self, card: &Card) -> SessionBasis {
        card.session_id()
            .and_then(|s| lock(&self.clearing.bases).get(&s).cloned())
            .unwrap_or_else(|| SessionBasis::new(card.clone()))
    }

    fn with_basis<T>(&self, card: &Card, f: impl FnOnce(&mut SessionBasis) -> T) -> Option<T> {
        let session = card.session_id()?;
        let mut bases = lock(&self.clearing.bases);
        Some(f(bases
            .entry(session)
            .or_insert_with(|| SessionBasis::new(card.clone()))))
    }

    /// 拷贝任务开始：返回原来的状态，任务什么都没做时放回去。
    pub(super) fn basis_copy_started(&self, card: &Card) -> Option<CopyState> {
        self.with_basis(card, SessionBasis::begin_copy)
    }

    pub(super) fn basis_copy_ended(
        &self,
        card: &Card,
        previous: Option<CopyState>,
        result: &cardcopy_core::Result<ImportReport>,
    ) {
        self.with_basis(card, |basis| match result {
            Ok(report) => basis.finish_copy(report.clone()),
            // 一个要拷的文件都没有：不算一次拷贝任务。
            Err(CoreError::NothingToCopy(_)) => {
                basis.set_copy_state(previous.unwrap_or_default());
            }
            Err(_) => {}
        });
    }

    fn live_sessions(&self) -> Vec<u64> {
        lock(&self.cards)
            .all()
            .filter_map(|e| e.card.session_id())
            .collect()
    }

    /// 丢掉已经结束的插卡留下的清卡依据和核实状态。
    pub(super) fn prune_clearing(&self) {
        let live = self.live_sessions();
        let last = lock(&self.last_copy)
            .as_ref()
            .and_then(|r| r.card_session_id);
        lock(&self.clearing.bases)
            .retain(|session, _| live.contains(session) || last == Some(*session));
        lock(&self.clearing.verifies)
            .retain(|_, (session, _)| session.is_some_and(|s| live.contains(&s)));
    }

    fn card_by_key(&self, key: &str) -> Option<Card> {
        lock(&self.cards).find(key).map(|e| e.card.clone())
    }

    fn current_session(&self, key: &str) -> Option<u64> {
        lock(&self.cards)
            .find(key)
            .and_then(|e| e.card.session_id())
    }

    /// 要清的是哪份依据。给了卡就用这张卡当前这次插卡的；没给就用最近一次拷贝的。
    fn clear_basis(&self, card_key: Option<&str>) -> Result<SessionBasis, ClearErrorDto> {
        match card_key {
            Some(key) => {
                let card = self.card_by_key(key).ok_or_else(|| {
                    ClearErrorDto::new(clear::code::CARD_REMOVED, t!("clear.refused.card_gone"))
                })?;
                Ok(self.basis_of(&card))
            }
            None => {
                let report = lock(&self.last_copy).clone().ok_or_else(nothing_copied)?;
                let mut basis = self.basis_of(&report.card);
                basis.set_copy_state(CopyState::Finished(Arc::new(report)));
                Ok(basis)
            }
        }
    }

    /// 这次插卡的分类结果，换成清卡判断要用的形式。
    fn clear_hints(&self, card: &Card) -> Hints {
        let key = dto::card_key(card);
        let session = card.session_id();
        match (
            self.classification_of(&key, session),
            self.analyzed_files(&key, session),
        ) {
            (Some(classification), Some(files)) => Hints::new(&classification, &files),
            _ => Hints::default(),
        }
    }

    /// 现在连着的存储位置：当前存储根目录和全部预设。格式化不能动它们所在的盘。
    fn storage_locations(&self, cfg: &Config) -> Vec<PathBuf> {
        let presets = cfg.storage_presets.iter().map(|p| RootChoice::Preset {
            preset: p.id.clone(),
        });
        cfg.copy_choice()
            .into_iter()
            .chain(presets)
            .filter_map(|choice| presets::resolve_choice(cfg, &choice, self.platform.as_ref()))
            .filter_map(|(_, resolved)| resolved.path)
            .collect()
    }

    /// 服务层唯一做清卡判断的地方：core 的全部护栏，外加「卡的当前会话号 == 依据的
    /// 会话号」。
    fn evaluate_clear(
        &self,
        card_key: Option<&str>,
        mode: ClearMode,
        include_culled: bool,
        cfg: &Config,
    ) -> Result<Assessed, ClearErrorDto> {
        let basis = self.clear_basis(card_key)?;
        let card = basis.card();
        let hints = self.clear_hints(card);
        let rules = ScanRules::for_card(card, cfg);
        if mode == ClearMode::QuickFormat {
            clear::refuse_storage_on_card(
                card,
                &self.storage_locations(cfg),
                self.platform.as_ref(),
            )
            .map_err(|e| dto::clear_error_dto(&e))?;
        }
        let evaluation = clear::evaluate(
            &ClearRequest {
                basis: &basis,
                hints: &hints,
                current_rules: Some(&rules),
                mode,
                include_culled,
            },
            self.platform.as_ref(),
            cfg,
        )
        .map_err(|e| dto::clear_error_dto(&e))?;
        let current = self.current_session(&dto::card_key(card));
        if current.is_none() || current != card.session_id() {
            let message = t!("clear.refused.session_ended");
            tracing::warn!("{}", t!("clear.log.refused", reason = message));
            return Err(dto::clear_error_dto(&CoreError::ClearRefused(
                ClearRefusal::new(clear::code::SESSION_ENDED, message),
            )));
        }
        Ok(Assessed { basis, evaluation })
    }

    // ---------- 清卡 ----------

    #[cfg(test)]
    /// 清卡预检（最近一次拷贝的那张卡）。
    pub fn prepare_clear(self: &Arc<Self>, mode: &str) -> Result<ClearPreviewDto, String> {
        self.preview_clear(None, mode, false)
    }

    /// 清卡预检：给确认对话框展示卡信息、各类数量，或拒绝原因。不修改任何东西。
    pub fn preview_clear(
        self: &Arc<Self>,
        card_key: Option<&str>,
        mode: &str,
        include_culled: bool,
    ) -> Result<ClearPreviewDto, String> {
        let mode = dto::parse_clear_mode(mode)?;
        self.poll_cards();
        let cfg = lock(&self.config).clone();
        // 拷贝或清卡正在进行：现在算出来的数量没有意义，也不能执行。核实进行中可以预检。
        let busy = match lock(&self.job).as_ref().map(|j| j.kind) {
            Some(JobKind::Copy) if mode == ClearMode::QuickFormat => {
                Some(t!("app.text.copy_running"))
            }
            Some(JobKind::Clear) => Some(t!("app.busy.clear")),
            _ => None,
        };
        let evaluated = match busy {
            Some(message) => Err(ClearErrorDto::new("clear.busy", message)),
            None => self.evaluate_clear(card_key, mode, include_culled, &cfg),
        };
        let assessed = match evaluated {
            Ok(a) => a,
            Err(e) => {
                let mut preview = ClearPreviewDto::refused(mode, e);
                preview.card_key = card_key.map(str::to_string);
                return Ok(preview);
            }
        };
        let mut preview = match &assessed.evaluation.decision {
            Ok(plan) => dto::clear_preview_dto(plan),
            Err(refusal) => {
                let error = dto::clear_error_dto(&CoreError::ClearRefused(refusal.clone()));
                dto::clear_refused_dto(mode, assessed.basis.card(), error, &assessed.evaluation)
            }
        };
        preview.card_key = Some(dto::card_key(assessed.basis.card()));
        preview.verify = Some(self.clear_verify_dto(&assessed.basis));
        Ok(preview)
    }

    #[cfg(test)]
    /// 执行清卡（最近一次拷贝的那张卡）。
    pub fn start_clear(
        self: &Arc<Self>,
        mode: &str,
        acknowledged: bool,
    ) -> Result<(), ClearErrorDto> {
        self.start_card_clear(None, mode, false, acknowledged, false, None)
    }

    /// 执行清卡（后台线程）。会重新做一遍全部安全检查；有额外警告时必须 `acknowledged`，
    /// 格式化会清掉没有备份的素材时必须 `unbacked_acknowledged` 并带 `expected`。
    /// `expected` 是确认框里显示的数量：现在算出来的不一样就拒绝（用户确认的必须就是要
    /// 执行的）。调用方应放在后台线程：要扫描整张卡。
    pub fn start_card_clear(
        self: &Arc<Self>,
        card_key: Option<&str>,
        mode: &str,
        include_culled: bool,
        acknowledged: bool,
        unbacked_acknowledged: bool,
        expected: Option<ClearExpectation>,
    ) -> Result<(), ClearErrorDto> {
        let mode =
            dto::parse_clear_mode(mode).map_err(|e| ClearErrorDto::new("clear.invalid_mode", e))?;
        self.poll_cards();
        let mut claim = self
            .claim_job(JobKind::Clear)
            .map_err(|e| ClearErrorDto::new("clear.busy", e))?;
        let cfg = lock(&self.config).clone();
        let mut plan = self
            .evaluate_clear(card_key, mode, include_culled, &cfg)?
            .evaluation
            .decision
            .map_err(|refusal| {
                tracing::warn!("{}", t!("clear.log.refused", reason = refusal.message));
                dto::clear_error_dto(&CoreError::ClearRefused(refusal))
            })?;
        if let Some(expected) = expected
            && expected != ClearExpectation::of(&plan)
        {
            return Err(ClearErrorDto::new(
                clear::code::CHANGED_SINCE_PREVIEW,
                t!("clear.refused.changed_since_preview"),
            ));
        }
        if plan.extra_warning.is_some() && !acknowledged {
            return Err(ClearErrorDto::new(
                clear::code::ACK_REQUIRED,
                t!("clear.refused.ack_required"),
            ));
        }
        // 没带回数量就说不清用户确认的是哪些文件，同样不算确认过。
        if unbacked_acknowledged && expected.is_some() {
            plan.acknowledge_unbacked();
        }
        if plan.needs_unbacked_ack() {
            return Err(ClearErrorDto::new(
                clear::code::UNBACKED_ACK_REQUIRED,
                t!("clear.refused.unbacked_ack_required"),
            ));
        }
        tracing::info!(
            "{}",
            t!(
                "clear.log.confirmed",
                card = plan.card.describe(),
                mode = dto::clear_mode_label(mode),
                count = plan.file_count,
            )
        );
        tracing::info!(
            "{}",
            t!(
                "clear.log.breakdown",
                copied = plan.breakdown.copied.files,
                verified = plan.breakdown.verified.files,
                culled = if plan.breakdown.culled_included {
                    plan.breakdown.culled.files
                } else {
                    0
                },
                kept = plan.unconfirmed.len(),
            )
        );

        if plan.breakdown.unbacked.files > 0 {
            tracing::warn!(
                "{}",
                t!(
                    "clear.log.unbacked",
                    count = plan.breakdown.unbacked.files,
                    size = human_bytes(plan.breakdown.unbacked.bytes),
                )
            );
        }

        let this = Arc::clone(self);
        thread::Builder::new()
            .name("clear".into())
            .spawn(move || {
                let _awake = KeepAwake::new();
                let finished = catch_unwind(AssertUnwindSafe(|| {
                    // 确认到执行之间的拔插、换介质在这里结束会话，core 执行前会拒绝。
                    this.poll_cards();
                    // 选片里正开着这张卡上的文件夹：先放开（格式化要独占整个卷）。
                    this.cull_release_card(&plan.card);
                    this.run_clear(&plan, cfg)
                }))
                .unwrap_or_else(|_| {
                    let mut f = ClearFinishedDto::new(&plan);
                    f.apply_error(&internal_error());
                    f
                });
                if finished.ok {
                    // 卡已清空，同一份依据不能再用于清卡。
                    this.forget_basis(&plan.card);
                }
                this.release_job();
                this.reclassify_if_stale();
                emit(this.sink.as_ref(), events::CLEAR_FINISHED, &finished);
                this.poll_cards();
                // 卡上文件变了：重新统计文件数（格式化后序列号变化、成了新卡时，
                // poll_cards 已经为它统计过，这里找不到旧卡会直接跳过）。
                this.spawn_stats(finished.card_key.clone());
            })
            .map_err(|e| {
                ClearErrorDto::new("app.thread_spawn", t!("app.thread_spawn", error = e))
            })?;
        // 任务位置交给清卡线程释放（启动失败时上面提前返回，claim 释放它）。
        claim.disarm();
        Ok(())
    }

    fn forget_basis(&self, card: &Card) {
        let Some(session) = card.session_id() else {
            return;
        };
        {
            let mut last = lock(&self.last_copy);
            if last
                .as_ref()
                .is_some_and(|r| r.card_session_id == Some(session))
            {
                *last = None;
            }
        }
        lock(&self.clearing.bases).remove(&session);
        lock(&self.clearing.verifies).remove(&dto::card_key(card));
    }

    fn run_clear(self: &Arc<Self>, plan: &ClearPlan, mut cfg: Config) -> ClearFinishedDto {
        let mut out = ClearFinishedDto::new(plan);
        match plan.mode {
            ClearMode::DeleteFiles => {
                let sink = Arc::clone(&self.sink);
                let mut last = std::time::Instant::now();
                let mut on_progress = |done: usize, total: usize| {
                    if done == total || last.elapsed().as_millis() >= 100 {
                        last = std::time::Instant::now();
                        emit(
                            sink.as_ref(),
                            events::CLEAR_PROGRESS,
                            &ClearProgressDto { done, total },
                        );
                    }
                };
                match clear::delete_files(plan, self.platform.as_ref(), &mut on_progress) {
                    Ok(r) => out.apply_delete(&r),
                    Err(e) => out.apply_error(&e),
                }
            }
            ClearMode::QuickFormat => {
                match clear::quick_format(plan, self.platform.as_ref(), &mut cfg) {
                    Ok(r) => {
                        if r.fingerprint_updated {
                            let known = cfg.known_cards.clone();
                            if let Err(e) = self.update_config(|c| {
                                c.known_cards = known;
                                Ok(())
                            }) {
                                tracing::error!(
                                    "{}",
                                    t!("clear.log.fingerprint_failed", error = e)
                                );
                            }
                        }
                        out.apply_format(&r);
                    }
                    Err(e) => out.apply_error(&e),
                }
            }
        }
        out
    }

    // ---------- 完整核实 ----------

    /// 还有多少文件可以核实。
    fn pending_items(&self, basis: &SessionBasis, retry: bool) -> Vec<VerifyItem> {
        let card = basis.card();
        let key = dto::card_key(card);
        let session = card.session_id();
        let files = self.analyzed_files(&key, session).unwrap_or_default();
        let classification = self.classification_of(&key, session);
        let mut items = clear::pending_verification(
            basis,
            classification.as_deref(),
            &files,
            self.platform.as_ref(),
            retry,
        );
        // 本软件打过标的本地文件和卡上内容本来就不同：按记录说明该怎么比（R3.9）。
        // 记录读不出来就不补，那些文件核实不通过。
        match self.load_records() {
            Ok(records) => attach_mark_proofs(&mut items, &files, &records),
            Err(e) => tracing::warn!("{}", t!("class.log.records_unreadable", error = e)),
        }
        items
    }

    /// 素材信息和备份对比读完了没有（没开备份对比时只能靠拷贝报告）。
    fn can_list_candidates(&self, card: &Card) -> bool {
        let key = dto::card_key(card);
        let session = card.session_id();
        !self.library_enabled()
            || (self.analyzed_files(&key, session).is_some()
                && self.classification_of(&key, session).is_some())
    }

    fn clear_verify_dto(&self, basis: &SessionBasis) -> ClearVerifyDto {
        let pending = self.pending_items(basis, false);
        let retry = self.pending_items(basis, true);
        ClearVerifyDto {
            ready: self.can_list_candidates(basis.card()),
            pending_files: pending.len(),
            pending_bytes: pending.iter().map(|i| i.size).sum(),
            retry_files: retry.len() - pending.len().min(retry.len()),
        }
    }

    pub fn get_verify(&self, card_key: &str) -> VerifyDto {
        let session = self.current_session(card_key);
        lock(&self.clearing.verifies)
            .get(card_key)
            .filter(|(s, _)| *s == session)
            .map_or_else(|| VerifyDto::none(card_key), |(_, v)| v.clone())
    }

    fn set_verify(&self, card: &Card, dto: &VerifyDto) {
        lock(&self.clearing.verifies)
            .insert(dto.card_key.clone(), (card.session_id(), dto.clone()));
    }

    pub fn cancel_verify(&self) {
        if let Some(job) = lock(&self.job).as_ref()
            && job.kind == JobKind::Verify
        {
            tracing::info!("{}", t!("verify.log.cancelled"));
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 在后台完整核实这张卡上「像是备份过但本次还没确认」的文件。`retry` 时连以前没通过
    /// 的也重新读。要查本地文件的元数据，调用方应放在后台线程。
    pub fn start_verify(self: &Arc<Self>, card_key: &str, retry: bool) -> Result<(), String> {
        self.poll_cards();
        let mut claim = self.claim_job(JobKind::Verify)?;
        let card = self
            .card_by_key(card_key)
            .ok_or_else(|| t!("analyze.card_gone"))?;
        if !self.can_list_candidates(&card) {
            return Err(t!("verify.not_ready"));
        }
        let cfg = lock(&self.config).clone();
        let basis = self.basis_of(&card);
        let items = self.pending_items(&basis, retry);
        // 核实期间要读的本地文件所在的文件夹不许改（直接放在根目录里的只锁那个文件）。
        let storage_root = self.connected_copy_root();
        let mut reading: Vec<std::path::PathBuf> = items
            .iter()
            .flat_map(|i| &i.candidates)
            .map(|file| match file.parent() {
                Some(dir) if Some(dir) != storage_root.as_deref() => dir.to_path_buf(),
                _ => file.clone(),
            })
            .collect();
        reading.sort();
        reading.dedup();
        self.protect_folders(reading);
        let mut status = VerifyDto {
            status: "running",
            files_total: items.len(),
            bytes_total: items.iter().map(|i| i.size).sum::<u64>() * 2,
            ..VerifyDto::none(card_key)
        };
        self.set_verify(&card, &status);

        let cancel = Arc::clone(&claim.cancel);
        let rules = ScanRules::for_card(&card, &cfg);
        let this = Arc::clone(self);
        thread::Builder::new()
            .name("verify".into())
            .spawn(move || {
                let _awake = KeepAwake::new();
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let mut progress = |p: &VerifyProgress| {
                        status.files_done = p.files_done;
                        status.bytes_done = p.bytes_done;
                        status.current_file = p.current_file.clone();
                        this.set_verify(&card, &status);
                        emit(this.sink.as_ref(), events::VERIFY_PROGRESS, &status);
                    };
                    verify_backup(
                        &card,
                        &items,
                        cfg.hash_algorithm,
                        this.platform.as_ref(),
                        &cancel,
                        &mut progress,
                    )
                }))
                .unwrap_or_else(|_| Err(internal_error()));
                // 期间拔过卡：结果属于旧会话，整个作废。
                this.poll_cards();
                let current = this.current_session(&status.card_key);
                match result {
                    Ok(v) if current.is_some() && current == card.session_id() => {
                        this.with_basis(&card, |b| b.record_verification(&v, &rules));
                        status.status = if v.cancelled { "cancelled" } else { "done" };
                        status.confirmed = v.confirmed.len();
                        status.failed = v.failed.iter().map(verify_failure_dto).collect();
                        status.card_bytes_read = v.card_bytes_read;
                        status.local_bytes_read = v.local_bytes_read;
                    }
                    Ok(_) => {
                        status.status = "failed";
                        status.error = Some(t!("verify.session_ended"));
                    }
                    Err(e) => {
                        tracing::warn!("{e}");
                        status.status = "failed";
                        status.error = Some(e.to_string());
                    }
                }
                status.current_file.clear();
                if current == card.session_id() {
                    this.set_verify(&card, &status);
                }
                this.release_job();
                this.refresh_presentation(&status.card_key);
                emit(this.sink.as_ref(), events::VERIFY_FINISHED, &status);
                this.reclassify_if_stale();
            })
            .map_err(|e| t!("app.thread_spawn", error = e))?;
        claim.disarm();
        Ok(())
    }
}
