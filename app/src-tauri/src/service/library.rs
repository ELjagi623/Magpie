//! 备份索引与已备份识别在界面层的部分（第二轮 P4）。
//!
//! - 当前存储根目录有一个后台索引（[`IndexService`]）；根目录变了就换一个，旧的分类结果
//!   立即丢掉（不能拿着别的目录的结论显示）。「根目录」指当场解析出来、现在能写入的
//!   位置（第二轮 P6）：路径或所在的盘变了都算换。盘不在时不建索引，旧索引立即关掉，
//!   释放对那块盘的目录监视。同一块盘换盘符后索引库标识不变，沿用原库只做增量对账。
//! - 卡分析完成后自动分类；索引状态变化、索引内容变化、拷贝结束后对已分析的卡重新分类。
//!   同一张卡同时只跑一个分类任务，期间又有变化就跑完再来一次。
//! - 分类结果按「卡 + 这次插卡」保存；拔卡、换卡、重新分析后作废。
//! - 分类结果**只用于显示和决定拷什么**，不影响清卡资格（见 [`cardcopy_core::classify`]）。
//!   给界面看的结果叠加了本次插卡的核实结果；每变一次换一个更大的版本号。「只拷新素材」
//!   开始时版本号必须对得上（用户看到的就是要执行的）。
//!
//! 加锁约定：索引的事件回调在索引线程上执行并会用到这里的锁，所以**不能在持有
//! `index` 锁时丢弃索引**（丢弃要等索引线程结束）。

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use cardcopy_core::card::{Card, human_bytes};
use cardcopy_core::classify::{Category, Classification, ClassifyInput, classify, incomplete};
use cardcopy_core::library::{IndexEvent, IndexOptions, IndexService, IndexState};
use cardcopy_core::records::RecordCache;
use cardcopy_core::selection::{CopyScope, Selection};
use cardcopy_core::t;
use serde::Serialize;

use super::{AppService, emit, events, lock};
use crate::dto;
use crate::dto::clearing::ScopeInput;
use crate::dto::library::{
    ClassFilesDto, ClassificationDto, IndexStatusDto, class_files_dto, classification_dto,
    index_status_dto,
};

#[derive(Default)]
pub(super) struct LibraryState {
    /// 应用启动后才建索引（测试里按需启动）。
    enabled: AtomicBool,
    /// 索引和它建立时根目录所在卷的标识。
    index: Mutex<Option<(Arc<IndexService>, String)>>,
    /// 让「解析现在的位置 + 换索引」整体串行，后解析的结果不会被先解析的盖掉。
    sync: Mutex<()>,
    /// 每换一个索引加一。
    generation: AtomicU64,
    /// 卡 key → 分类任务和结果。
    classes: Mutex<HashMap<String, CardClass>>,
    records: RecordCache,
    /// 索引内容在拷贝进行中变过，拷贝结束后要重新分类。
    stale: AtomicBool,
}

/// 全程递增：重新分类后旧版本号不会碰巧对上。
static NEXT_CLASS_REVISION: AtomicU64 = AtomicU64::new(1);

struct CardClass {
    session: Option<u64>,
    /// 分类算出来的原样结果。
    raw: Option<Arc<Classification>>,
    /// 给界面看的结果（叠加了本次插卡的核实结果）。
    result: Option<Arc<Classification>>,
    revision: u64,
    /// 正在跑的分类任务的取消标记。
    running: Option<Arc<AtomicBool>>,
    /// 跑的过程中又有变化。
    again: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ClassificationChangedEvent {
    card_key: String,
}

impl AppService {
    // ---------- 索引 ----------

    /// 开始维护当前存储根目录的备份索引。立即返回。
    pub fn start_library(self: &Arc<Self>) {
        self.library.enabled.store(true, Ordering::SeqCst);
        self.sync_library();
    }

    /// 让索引跟上配置里的存储根目录。
    pub(super) fn sync_library(self: &Arc<Self>) {
        if !self.library.enabled.load(Ordering::SeqCst) {
            return;
        }
        let syncing = lock(&self.library.sync);
        let target = self
            .resolve_copy_root()
            .and_then(|(_, r)| r.path.zip(r.volume_key));
        let old = {
            let mut index = lock(&self.library.index);
            let current = index.as_ref().map(|(i, key)| (i.root(), key));
            if current == target.as_ref().map(|(root, key)| (root.as_path(), key)) {
                return;
            }
            let old = index.take();
            // 旧索引可能还被分类任务拿着、线程没停：它之后的事件一律不理。
            let generation = self.library.generation.fetch_add(1, Ordering::SeqCst) + 1;
            self.drop_classifications();
            if let Some((root, volume_key)) = target {
                let weak = Arc::downgrade(self);
                let last_state = Mutex::new(None::<IndexState>);
                let service = IndexService::start(
                    &self.paths.data_dir,
                    root,
                    Arc::clone(&self.platform),
                    IndexOptions::default(),
                    move |event| {
                        let Some(this) = weak.upgrade() else { return };
                        if this.library.generation.load(Ordering::SeqCst) != generation {
                            return;
                        }
                        match event {
                            IndexEvent::Status(status) => {
                                emit(
                                    this.sink.as_ref(),
                                    events::INDEX_STATUS,
                                    &index_status_dto(Some(&status)),
                                );
                                // 只有状态种类变了才影响分类结果（进度数字变化不算）。
                                let changed =
                                    lock(&last_state).replace(status.state) != Some(status.state);
                                if changed && status.state != IndexState::Opening {
                                    this.reclassify_all();
                                }
                            }
                            IndexEvent::Changed => {
                                if this.job_running() {
                                    this.library.stale.store(true, Ordering::SeqCst);
                                } else {
                                    this.reclassify_all();
                                }
                            }
                        }
                    },
                );
                *index = Some((Arc::new(service), volume_key));
            }
            old
        };
        drop(syncing);
        // 分类任务可能还拿着旧索引：明确关掉，让它马上放开对旧根目录的监视。
        if let Some((old, _)) = old {
            old.close();
        }
        emit(
            self.sink.as_ref(),
            events::INDEX_STATUS,
            &self.index_status(),
        );
        self.reclassify_all();
    }

    fn current_index(&self) -> Option<Arc<IndexService>> {
        lock(&self.library.index)
            .as_ref()
            .map(|(i, _)| Arc::clone(i))
    }

    pub fn index_status(&self) -> IndexStatusDto {
        let dto = index_status_dto(self.current_index().map(|i| i.status()).as_ref());
        match lock(&self.config).copy_root_hint() {
            // 选了位置但现在接不上：不是「还没设置」。
            Some(root) if dto.state == "none" && self.library.enabled.load(Ordering::SeqCst) => {
                IndexStatusDto {
                    state: IndexState::Unavailable.code(),
                    root: Some(root.display().to_string()),
                    ..dto
                }
            }
            _ => dto,
        }
    }

    pub fn cancel_index(&self) {
        if let Some(index) = self.current_index() {
            tracing::info!("{}", t!("library.log.user_cancel"));
            index.cancel();
        }
    }

    pub fn resume_index(&self) {
        if let Some(index) = self.current_index() {
            tracing::info!("{}", t!("library.log.user_resume"));
            index.resume();
        }
    }

    /// 任务结束后处理期间攒下的索引变化。
    pub(super) fn reclassify_if_stale(self: &Arc<Self>) {
        if self.library.stale.swap(false, Ordering::SeqCst) {
            self.reclassify_all();
        }
    }

    /// 拷贝结束：软件自己刚写过这些文件夹和拷贝记录。
    pub(super) fn after_copy(self: &Arc<Self>, targets: &[std::path::PathBuf]) {
        if let Some(index) = self.current_index() {
            let mut dirs = targets.to_vec();
            // 项目文件夹是新建的，根目录也要重列。
            dirs.push(index.root().to_path_buf());
            index.refresh(&dirs);
        }
        self.library.stale.store(false, Ordering::SeqCst);
        self.reclassify_all();
    }

    /// 本软件刚改写（打标）或删除（删废片）过这些文件夹里的文件：让索引重看，再重新
    /// 对比（删除记录要马上反映到分类和清卡判断上）。
    pub(super) fn after_file_changes(self: &Arc<Self>, dirs: &[std::path::PathBuf]) {
        if let Some(index) = self.current_index() {
            index.refresh(dirs);
        }
        self.reclassify_all();
    }

    /// 拷贝记录和打标记录；读不出来时返回错误。
    pub(super) fn load_records(&self) -> std::io::Result<Arc<cardcopy_core::records::RecordSet>> {
        self.library.records.load(&self.paths.data_dir)
    }

    /// 拷贝记录里出现过的哈希算法（打标记录要带上同样的）。
    pub(super) fn copy_algorithms(&self) -> std::collections::BTreeSet<String> {
        self.load_records()
            .map(|r| r.copy_algorithms())
            .unwrap_or_default()
    }

    // ---------- 分类 ----------

    /// 丢掉全部分类结果（换了根目录、改了分类规则）。
    pub(super) fn drop_classifications(&self) {
        for (_, class) in lock(&self.library.classes).drain() {
            if let Some(cancel) = class.running {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// 丢掉一张卡的分类结果。
    pub(super) fn drop_classification(&self, card_key: &str) {
        if let Some(cancel) = lock(&self.library.classes)
            .remove(card_key)
            .and_then(|c| c.running)
        {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 拔掉或换掉的卡的分类结果作废。
    pub(super) fn prune_classifications(&self) {
        let live: HashMap<String, Option<u64>> = lock(&self.cards)
            .all()
            .map(|e| (dto::card_key(&e.card), e.card.session_id()))
            .collect();
        lock(&self.library.classes).retain(|key, class| {
            let keep = live.get(key) == Some(&class.session);
            if !keep && let Some(cancel) = &class.running {
                cancel.store(true, Ordering::Relaxed);
            }
            keep
        });
    }

    /// 对所有分析完成的卡重新分类。
    pub(super) fn reclassify_all(self: &Arc<Self>) {
        for key in self.analyzed_cards() {
            self.request_classify(&key);
        }
    }

    /// 在后台给这张卡分类。已经在跑就让它跑完后再来一次。
    pub(super) fn request_classify(self: &Arc<Self>, card_key: &str) {
        if !self.library.enabled.load(Ordering::SeqCst) {
            return;
        }
        let Some(card) = lock(&self.cards).find(card_key).map(|e| e.card.clone()) else {
            return;
        };
        let session = card.session_id();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut classes = lock(&self.library.classes);
            let class = classes
                .entry(card_key.to_string())
                .or_insert_with(|| CardClass::new(session));
            if class.session != session {
                if let Some(old) = class.running.take() {
                    old.store(true, Ordering::Relaxed);
                }
                *class = CardClass::new(session);
            }
            if class.running.is_some() {
                class.again = true;
                return;
            }
            class.running = Some(Arc::clone(&cancel));
        }
        let this = Arc::clone(self);
        let key = card_key.to_string();
        let spawned = thread::Builder::new()
            .name("classify".into())
            .spawn(move || this.run_classification(&card, &key, &cancel));
        if let Err(e) = spawned {
            tracing::error!("{}", t!("class.log.index_error", error = e));
            self.drop_classification(card_key);
        }
    }

    fn run_classification(&self, card: &Card, key: &str, cancel: &Arc<AtomicBool>) {
        // 这个任务仍然是这张卡当前的分类任务。
        let still_mine = |class: &CardClass| {
            class
                .running
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, cancel))
        };
        loop {
            let Some(files) = self.analyzed_files(key, card.session_id()) else {
                let mut classes = lock(&self.library.classes);
                if classes.get(key).is_some_and(still_mine) {
                    classes.remove(key);
                }
                return;
            };
            let index = self.current_index();
            let result = catch_unwind(AssertUnwindSafe(|| {
                classify(&ClassifyInput {
                    card,
                    files: &files,
                    index: index.as_deref(),
                    data_dir: &self.paths.data_dir,
                    records: &self.library.records,
                    platform: self.platform.as_ref(),
                    cancel,
                })
            }));
            let no_index = index.is_none();
            drop(index);
            let configured = lock(&self.config).copy_choice().is_some();
            let result = result.map(|r| {
                r.map(|mut r| {
                    // 选了存储位置但现在接不上：原因是它不可用，不是「还没设置」。
                    if no_index && configured {
                        for i in &mut r.incomplete {
                            if i.code == incomplete::NO_ROOT {
                                i.code = incomplete::ROOT_UNAVAILABLE;
                            }
                        }
                    }
                    r
                })
            });
            // 取依据时不能持有分类的锁；叠加核实结果要查本地文件，也不在锁里做。
            let basis = self.basis_of(card);
            let result = result.map(|r| {
                r.map(|r| {
                    let shown = basis.annotate(&r, self.platform.as_ref());
                    (r, shown)
                })
            });
            let again = {
                let mut classes = lock(&self.library.classes);
                let Some(class) = classes.get_mut(key).filter(|c| still_mine(c)) else {
                    return;
                };
                match result {
                    Ok(Ok((result, shown))) => {
                        // 状态和内容变化可能各触发一次：结论没变就不重复记日志。
                        if class.present(shown) {
                            log_result(&result);
                        }
                        class.raw = Some(Arc::new(result));
                    }
                    // 取消或程序缺陷：不能留着旧结论。
                    Ok(Err(_)) | Err(_) => {
                        class.raw = None;
                        class.result = None;
                    }
                }
                let again = std::mem::take(&mut class.again);
                if !again {
                    class.running = None;
                }
                again
            };
            emit(
                self.sink.as_ref(),
                events::CLASSIFICATION_CHANGED,
                &ClassificationChangedEvent {
                    card_key: key.to_string(),
                },
            );
            if !again {
                return;
            }
        }
    }

    /// 分类状态、结果和版本号。
    fn class_snapshot(&self, card_key: &str) -> (bool, Option<Arc<Classification>>, u64) {
        lock(&self.library.classes)
            .get(card_key)
            .map_or((false, None, 0), |c| {
                (c.running.is_some(), c.result.clone(), c.revision)
            })
    }

    pub(super) fn library_enabled(&self) -> bool {
        self.library.enabled.load(Ordering::SeqCst)
    }

    /// 这次插卡现在的分类结果。
    pub(super) fn classification_of(
        &self,
        card_key: &str,
        session: Option<u64>,
    ) -> Option<Arc<Classification>> {
        lock(&self.library.classes)
            .get(card_key)
            .filter(|c| c.session == session)
            .and_then(|c| c.result.clone())
    }

    /// 把本次插卡的核实结果重新叠加到分类上（同时复查那些本地文件还在不在、动没动过），
    /// 有变化就换版本号并通知界面。核实结束时和开始「只拷新素材」之前调用。
    pub(super) fn refresh_presentation(&self, card_key: &str) {
        let Some(card) = lock(&self.cards).find(card_key).map(|e| e.card.clone()) else {
            return;
        };
        let basis = self.basis_of(&card);
        let current = |classes: &HashMap<String, CardClass>| {
            classes
                .get(card_key)
                .filter(|c| c.session == card.session_id())
                .and_then(|c| c.raw.clone())
        };
        let Some(raw) = current(&lock(&self.library.classes)) else {
            return;
        };
        let shown = basis.annotate(&raw, self.platform.as_ref());
        let changed = {
            let mut classes = lock(&self.library.classes);
            // 期间换了一版分类结果的话，那一版自己叠加过了。
            current(&classes).is_some_and(|now| Arc::ptr_eq(&now, &raw))
                && classes
                    .get_mut(card_key)
                    .is_some_and(|class| class.present(shown))
        };
        if changed {
            emit(
                self.sink.as_ref(),
                events::CLASSIFICATION_CHANGED,
                &ClassificationChangedEvent {
                    card_key: card_key.to_string(),
                },
            );
        }
    }

    pub fn get_classification(&self, card_key: &str) -> ClassificationDto {
        let (running, result, revision) = self.class_snapshot(card_key);
        classification_dto(card_key, running, result.as_deref(), revision)
    }

    // ---------- 拷贝范围 ----------

    /// 界面显示用的范围：分类还没出来时按全部拷贝显示，版本号为 `None`。
    pub(super) fn selection_for_view(
        &self,
        card_key: &str,
        session: Option<u64>,
        scope: Option<&ScopeInput>,
    ) -> Result<(Selection, Option<u64>), String> {
        let kind = scope
            .map(ScopeInput::scope)
            .transpose()?
            .unwrap_or_default();
        let days = scope.map(ScopeInput::days).transpose()?.flatten();
        let (_, result, revision) = self.class_snapshot(card_key);
        let (selection, revision) = match (result, self.analyzed_files(card_key, session)) {
            (Some(result), Some(files)) => (Selection::new(&result, &files, kind), Some(revision)),
            _ => (Selection::all(), None),
        };
        Ok((
            match days.zip(self.analyzed_grouping(card_key, session)) {
                Some((days, grouping)) => selection.only_days(&grouping, &days),
                None => selection,
            },
            revision,
        ))
    }

    /// 开始拷贝用的范围。全部拷贝（全部日期）返回 `None`。选了日期时，每一天都必须是
    /// 现在日期列表里有的（时区、相机校正变过就会对不上）。只拷新素材要求分类结果就是用户看到的
    /// 那一版，并且因为「备份过」而排除的文件，匹配到的本地文件现在还在。
    pub(super) fn selection_to_copy(
        self: &Arc<Self>,
        card_key: &str,
        session: Option<u64>,
        input: Option<&ScopeInput>,
    ) -> Result<Option<Selection>, String> {
        let Some(input) = input else { return Ok(None) };
        let scope = input.scope()?;
        let Some(days) = input.days()? else {
            return self.scope_to_copy(card_key, session, input, scope);
        };
        if days.is_empty() {
            return Err(t!("copy.scope.no_dates"));
        }
        let grouping = self
            .analyzed_grouping(card_key, session)
            .ok_or_else(|| t!("copy.scope.dates_not_ready"))?;
        let known: std::collections::BTreeSet<_> = (0..grouping.shots().len())
            .map(|s| grouping.shot_day(s))
            .collect();
        if !days.is_subset(&known) {
            return Err(t!("copy.scope.dates_stale"));
        }
        let selection = self
            .scope_to_copy(card_key, session, input, scope)?
            .unwrap_or_default();
        Ok(Some(selection.only_days(&grouping, &days)))
    }

    fn scope_to_copy(
        self: &Arc<Self>,
        card_key: &str,
        session: Option<u64>,
        input: &ScopeInput,
        scope: CopyScope,
    ) -> Result<Option<Selection>, String> {
        if scope == CopyScope::All {
            return Ok(None);
        }
        // 靠本次核实显示成「已备份」的文件，开始前再看一眼那些本地文件还在没动过（R3.6）；
        // 有变化会换版本号，下面就按过期处理，让用户看到新结果再开始。
        self.refresh_presentation(card_key);
        let (running, result, revision) = self.class_snapshot(card_key);
        let (Some(result), Some(files)) = (result, self.analyzed_files(card_key, session)) else {
            return Err(t!("copy.scope.not_ready"));
        };
        if input.revision != Some(revision) {
            return Err(t!(if running {
                "copy.scope.not_ready"
            } else {
                "copy.scope.stale"
            }));
        }
        let gone = result.files.iter().any(|f| {
            scope.excludes(f.category).is_some()
                // 这两类说的就是「本地没有」，没有匹配可查。
                && !matches!(f.category, Category::Culled | Category::CopiedBefore)
                && !f.matches.iter().any(|m| {
                    std::fs::metadata(&m.path).is_ok_and(|meta| {
                        // 打过标的本地文件大小可能和卡上不一样，按认出它时的大小比。
                        let expected = m.marked.map_or(f.size, |(size, _)| size);
                        meta.is_file()
                            && (f.category == Category::SuspectDiffers || meta.len() == expected)
                    })
                })
        });
        if gone {
            // 本地文件在对比之后变了：让后台重新对账，用户看到新结果再开始。
            if let Some(index) = self.current_index() {
                let dirs = result
                    .files
                    .iter()
                    .flat_map(|f| &f.matches)
                    .filter_map(|m| m.path.parent().map(std::path::Path::to_path_buf))
                    .collect::<std::collections::BTreeSet<_>>();
                index.refresh(&dirs.into_iter().collect::<Vec<_>>());
            }
            self.request_classify(card_key);
            return Err(t!("copy.scope.stale"));
        }
        Ok(Some(Selection::new(&result, &files, scope)))
    }

    /// 某一类里的文件（分页）。
    pub fn get_class_files(
        &self,
        card_key: &str,
        category: &str,
        offset: usize,
        limit: usize,
    ) -> Result<ClassFilesDto, String> {
        let category = Category::parse(category).ok_or_else(|| t!("class.unknown_category"))?;
        let (_, result, _) = self.class_snapshot(card_key);
        let result = result.ok_or_else(|| t!("class.not_ready"))?;
        Ok(class_files_dto(&result, category, offset, limit))
    }
}

impl CardClass {
    fn new(session: Option<u64>) -> Self {
        CardClass {
            session,
            raw: None,
            result: None,
            revision: 0,
            running: None,
            again: false,
        }
    }

    /// 换上新的显示结果；结论有变化时换版本号并返回 `true`。
    fn present(&mut self, next: Classification) -> bool {
        let same = self
            .result
            .as_ref()
            .is_some_and(|old| old.files == next.files && old.incomplete == next.incomplete);
        if !same {
            self.revision = NEXT_CLASS_REVISION.fetch_add(1, Ordering::Relaxed);
        }
        self.result = Some(Arc::new(next));
        !same
    }
}

fn log_result(c: &Classification) {
    let Some(root) = &c.root else { return };
    let count = |category| c.total(category).0;
    let reasons: Vec<String> = c
        .incomplete
        .iter()
        .map(|i| cardcopy_core::i18n::tr(i.code, &[]))
        .collect();
    tracing::info!(
        "{}",
        t!(
            "class.log.done",
            root = root.display(),
            backed = count(Category::BackedUp),
            suspect = count(Category::SuspectUnverified) + count(Category::SuspectDiffers),
            culled = count(Category::Culled),
            gone = count(Category::CopiedBefore),
            fresh = count(Category::New),
            candidates = c.stats.candidates,
            bytes = human_bytes(c.stats.bytes_read),
            seconds = format!("{:.1}", c.stats.elapsed.as_secs_f64()),
            partial = if reasons.is_empty() {
                String::new()
            } else {
                t!("class.log.partial", reasons = reasons.join("; "))
            },
        )
    );
}
