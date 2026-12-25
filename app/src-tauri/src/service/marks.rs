//! 打标在界面层的部分（第二轮 P9）：写入队列、撤销与重做、DNG 同意、写保护、残留清理。
//! 怎么落盘见 [`cardcopy_core::tagging`]。
//!
//! # 不变量
//!
//! - 界面只能给**打开着的文件夹**里的文件打标（按号取路径）。
//! - 写入在一个后台线程上**按下指令的顺序一个一个**做；撤销、重做也排在同一个队列里。
//! - 每个文件写之前都查写保护（R8.4、R8.5）：下指令时查一次，真正动手前再查一次。
//! - 只有磁盘上确实是想要的样子才报 `saved`；失败时带上文件里现在真正的值（R12.14）。
//! - 用户没同意过之前不给 DNG 写任何东西（DS4）：Lightroom Classic 读不到 DNG 的 sidecar。
//! - 撤销按**写之前文件里 XMP 的原文**恢复，只动那次操作改过的项。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_core::browse::write_lock;
use cardcopy_core::card::Card;
use cardcopy_core::marks::{self, Marks};
use cardcopy_core::media::MediaKind;
use cardcopy_core::tagging::{self, Fault, Tagger, WriteFailure, Written, recover, video};
use cardcopy_core::xmp::{Change, MarkEdit};
use cardcopy_core::{i18n, t};

use super::{AppService, emit, events, lock};
use crate::dto::marks::{MarkAckDto, MarkItemInput, MarkSkipDto, MarkStatusEvent};

/// 撤销记录最多留这么多步。
const HISTORY: usize = 200;
/// `xmp:Label` 只写这五个英文名（和 Lightroom、Bridge 的默认标签集一致）。
const LABELS: [&str; 5] = ["Red", "Yellow", "Green", "Blue", "Purple"];

/// DNG 打标被拒绝时的原因代码。
const DNG_DECLINED: &str = "mark.error.dng_declined";
const BAD_REQUEST: &str = "mark.error.bad_request";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Apply,
    Undo,
    Redo,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Action::Apply => "apply",
            Action::Undo => "undo",
            Action::Redo => "redo",
        }
    }
}

#[derive(Debug, Clone)]
struct Item {
    path: PathBuf,
    /// 相对下指令时打开的文件夹。
    rel: String,
    name: String,
    kind: MediaKind,
    generation: u64,
    change: MarkEdit,
    /// 第一次写成功且确实改了东西之后才有：撤销、重做用。
    written: Option<Written>,
}

#[derive(Default)]
struct Inner {
    next_op: u64,
    ops: HashMap<u64, Vec<Item>>,
    undo: Vec<u64>,
    redo: Vec<u64>,
    /// 排着队和正在写的文件数。
    pending: usize,
}

/// 要排进打标队列的一个文件。
pub(super) struct QueuedMark {
    pub path: PathBuf,
    /// 相对下指令时打开的文件夹。
    pub rel: String,
    pub name: String,
    pub kind: MediaKind,
    pub change: MarkEdit,
}

#[derive(Default)]
pub(super) struct MarkState {
    /// 同一时刻只有一个操作在动照片文件：打标写入（每个文件）和删除（整批）。
    pub(super) files: Mutex<()>,
    inner: Mutex<Inner>,
    idle: Condvar,
    queue: OnceLock<Mutex<Sender<(u64, Action)>>>,
    fault: Mutex<Option<Fault>>,
    /// 每个文件动手之前调用（测试里用来在这一刻改变现场）。
    #[cfg(test)]
    before_write: Mutex<Option<BeforeWrite>>,
}

#[cfg(test)]
type BeforeWrite = Arc<dyn Fn(&Path) + Send + Sync>;

fn is_dng(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dng"))
}

fn edit_of(input: &MarkItemInput) -> Option<MarkEdit> {
    let rating = match input.rating {
        None => Change::Keep,
        Some(r) if (-1..=5).contains(&r) => Change::Set(r.to_string()),
        Some(_) => return None,
    };
    let label = match input.label.as_deref() {
        None => Change::Keep,
        Some("") => Change::Remove,
        Some(name) if LABELS.contains(&name) => Change::Set(name.to_string()),
        Some(_) => return None,
    };
    let edit = MarkEdit { rating, label };
    (edit != MarkEdit::default()).then_some(edit)
}

/// 撤销（`undo`）或重做一个已经写过的文件要做的修改：只动那次改过的项。
fn replay(item: &Item, undo: bool) -> Option<MarkEdit> {
    let written = item.written.as_ref()?;
    let to = if undo {
        &written.before
    } else {
        &written.after
    };
    Some(item.change.replaying(to))
}

fn skipped(rel: &str, name: &str, code: &'static str) -> MarkSkipDto {
    MarkSkipDto {
        path: rel.to_string(),
        name: name.to_string(),
        code,
        message: i18n::tr(code, &[]),
    }
}

/// 每个目录查一次卷（一次给几百个文件打标时不能每个都查）。
pub(super) struct Locks<'a> {
    job: Vec<PathBuf>,
    cards: Vec<Card>,
    service: &'a AppService,
    on_card: HashMap<PathBuf, Option<&'static str>>,
}

impl Locks<'_> {
    pub(super) fn check(&mut self, path: &Path) -> Option<&'static str> {
        if write_lock::overlaps(path, &self.job) {
            return Some(write_lock::code::JOB);
        }
        let dir = path.parent().unwrap_or(path).to_path_buf();
        let (cards, platform) = (&self.cards, self.service.platform.as_ref());
        *self
            .on_card
            .entry(dir.clone())
            .or_insert_with(|| write_lock::on_card(&dir, cards, platform))
    }
}

impl AppService {
    pub(super) fn locks(&self) -> Locks<'_> {
        Locks {
            job: lock(&self.job)
                .as_ref()
                .map(|j| j.folders.clone())
                .unwrap_or_default(),
            cards: lock(&self.cards).all().map(|e| e.card.clone()).collect(),
            service: self,
            on_card: HashMap::new(),
        }
    }

    /// 给打开着的文件夹里的文件打标。马上返回；每个文件写完发一个 `mark-status`。
    pub fn set_marks(
        self: &Arc<Self>,
        generation: u64,
        items: &[MarkItemInput],
    ) -> Result<MarkAckDto, String> {
        // 刚插上的卡也要认得。
        self.poll_cards();
        let folder = self
            .opened_folder(generation)
            .ok_or_else(|| t!("mark.error.folder_changed"))?;
        let mut ack = MarkAckDto::default();
        let mut wanted = Vec::new();
        for input in items {
            let Some((entry, path)) = self.opened_file(input.id) else {
                continue;
            };
            debug_assert!(path.starts_with(&folder));
            let Some(change) = edit_of(input) else {
                ack.skipped
                    .push(skipped(&entry.rel, &entry.name, BAD_REQUEST));
                continue;
            };
            wanted.push(QueuedMark {
                path,
                rel: entry.rel,
                name: entry.name,
                kind: entry.kind,
                change,
            });
        }
        Ok(self.queue_marks(generation, wanted, ack))
    }

    /// 把一批修改作为**一步**排进打标队列（打标和标记同步共用）：类型、写保护、DNG
    /// 同意都在这里查。
    pub(super) fn queue_marks(
        self: &Arc<Self>,
        generation: u64,
        wanted: Vec<QueuedMark>,
        mut ack: MarkAckDto,
    ) -> MarkAckDto {
        let consent = lock(&self.config).dng_sidecar;
        let mut queued = Vec::new();
        let mut locks = self.locks();
        let mut unanswered = 0;
        for want in wanted {
            let mut skip = |code: &'static str| {
                ack.skipped.push(skipped(&want.rel, &want.name, code));
            };
            if !matches!(
                want.kind,
                MediaKind::Jpeg | MediaKind::Raw | MediaKind::Video
            ) {
                skip(tagging::code::UNSUPPORTED);
                continue;
            }
            if let Some(code) = locks.check(&want.path) {
                skip(code);
                continue;
            }
            if want.kind == MediaKind::Raw && is_dng(&want.path) {
                match consent {
                    Some(true) => {}
                    Some(false) => {
                        skip(DNG_DECLINED);
                        continue;
                    }
                    None => unanswered += 1,
                }
            }
            queued.push(Item {
                path: want.path,
                rel: want.rel,
                name: want.name,
                kind: want.kind,
                generation,
                change: want.change,
                written: None,
            });
        }
        if unanswered > 0 {
            // 整批都先不写：用户回答完再发一次，撤销时仍是一步。
            return MarkAckDto {
                needs_dng_consent: true,
                dng_count: unanswered,
                ..MarkAckDto::default()
            };
        }
        if queued.is_empty() {
            return ack;
        }
        ack.accepted = queued.iter().map(|i| i.rel.clone()).collect();
        let mut inner = lock(&self.marks.inner);
        inner.next_op += 1;
        let op = inner.next_op;
        inner.pending += queued.len();
        inner.ops.insert(op, queued);
        inner.undo.push(op);
        // 新的操作之后不能再重做以前撤销掉的。
        for old in std::mem::take(&mut inner.redo) {
            inner.ops.remove(&old);
        }
        if inner.undo.len() > HISTORY {
            let old = inner.undo.remove(0);
            inner.ops.remove(&old);
        }
        self.enqueue(op, Action::Apply);
        ack.op = Some(op);
        ack
    }

    /// 撤销最近一次打标。没有可撤销的时返回 `op` 为空的回执。
    pub fn undo_marks(self: &Arc<Self>) -> MarkAckDto {
        self.step_history(Action::Undo)
    }

    pub fn redo_marks(self: &Arc<Self>) -> MarkAckDto {
        self.step_history(Action::Redo)
    }

    fn step_history(self: &Arc<Self>, action: Action) -> MarkAckDto {
        let mut inner = lock(&self.marks.inner);
        loop {
            let op = match action {
                Action::Undo => inner.undo.pop(),
                _ => inner.redo.pop(),
            };
            let Some(op) = op else {
                return MarkAckDto::default();
            };
            let Some(items) = inner.ops.get(&op) else {
                continue;
            };
            let accepted: Vec<String> = items.iter().map(|i| i.rel.clone()).collect();
            let count = items.len();
            match action {
                Action::Undo => inner.redo.push(op),
                _ => inner.undo.push(op),
            }
            inner.pending += count;
            self.enqueue(op, action);
            return MarkAckDto {
                op: Some(op),
                accepted,
                ..MarkAckDto::default()
            };
        }
    }

    /// 调用方持有 `marks.inner`，保证排队顺序和记账顺序一致。
    fn enqueue(self: &Arc<Self>, op: u64, action: Action) {
        let queue = self.marks.queue.get_or_init(|| {
            let (tx, rx) = channel::<(u64, Action)>();
            let weak = Arc::downgrade(self);
            thread::Builder::new()
                .name("mark-writer".into())
                .spawn(move || {
                    while let Ok((op, action)) = rx.recv() {
                        let Some(this) = weak.upgrade() else { break };
                        this.run_marks(op, action);
                    }
                })
                .expect("cannot start the mark writer thread");
            Mutex::new(tx)
        });
        let _ = lock(queue).send((op, action));
    }

    fn run_marks(self: &Arc<Self>, op: u64, action: Action) {
        // 让界面能稳定看到「正在保存」（走查用，发布构建里没有）。
        debug_delay();
        let items = lock(&self.marks.inner).ops.get(&op).cloned();
        let count = items.as_ref().map_or(0, Vec::len);
        let mut dirs = BTreeSet::new();
        self.poll_cards();
        let mut results = Vec::new();
        for (at, item) in items.into_iter().flatten().enumerate() {
            let change = match action {
                Action::Apply => Some(item.change.clone()),
                Action::Undo => replay(&item, true),
                Action::Redo => replay(&item, false),
            };
            // 当初没写成（或本来就不用改）的文件没有可撤销、可重做的。
            let (failure, written) = match change {
                None => (None, None),
                Some(change) => match self.write_one(&item, &change) {
                    Ok(written) => {
                        if written.changed
                            && let Some(dir) = written.target.parent()
                        {
                            dirs.insert(dir.to_path_buf());
                        }
                        (None, Some(written))
                    }
                    Err(e) => (Some(e), None),
                },
            };
            if action == Action::Apply {
                results.push((at, written.filter(|w| w.changed)));
                // 撤销可能已经排在后面了：马上记下这个文件写之前的样子。
                if let Some((at, written)) = results.last()
                    && let Some(items) = lock(&self.marks.inner).ops.get_mut(&op)
                {
                    items[*at].written.clone_from(written);
                }
            }
            let remaining = {
                let mut inner = lock(&self.marks.inner);
                inner.pending = inner.pending.saturating_sub(1);
                inner.pending
            };
            self.report(op, action, &item, failure, remaining);
        }
        {
            let mut inner = lock(&self.marks.inner);
            // 一个字节都没改的操作不占一步撤销。
            if action == Action::Apply && count > 0 && results.iter().all(|(_, w)| w.is_none()) {
                inner.undo.retain(|o| *o != op);
                inner.redo.retain(|o| *o != op);
                inner.ops.remove(&op);
            }
            if inner.pending == 0 {
                self.marks.idle.notify_all();
            }
        }
        if !dirs.is_empty() {
            // 备份对比要重新看这些文件。
            self.after_file_changes(&dirs.into_iter().collect::<Vec<_>>());
        }
    }

    fn write_one(
        self: &Arc<Self>,
        item: &Item,
        change: &MarkEdit,
    ) -> Result<Written, WriteFailure> {
        // 和删除互斥。
        let _files = lock(&self.marks.files);
        #[cfg(test)]
        {
            let hook = lock(&self.marks.before_write).clone();
            if let Some(hook) = hook {
                hook(&item.path);
            }
        }
        // 动手前再查一次：排队的时候可能开始了拷贝或插上了卡。
        if let Some(code) = self.locks().check(&item.path) {
            return Err(WriteFailure::new(code));
        }
        if item.kind == MediaKind::Raw
            && is_dng(&item.path)
            && lock(&self.config).dng_sidecar != Some(true)
        {
            return Err(WriteFailure::new(DNG_DECLINED));
        }
        let fault = *lock(&self.marks.fault);
        let rewrite = self.begin_rewrite(&item.path);
        let result = if item.kind == MediaKind::Video {
            video::write(&self.paths.data_dir, &item.path, change)
        } else {
            let roots = self.mark_roots();
            Tagger {
                platform: self.platform.as_ref(),
                data_dir: &self.paths.data_dir,
                storage_roots: &roots,
                copy_algorithms: self.copy_algorithms(),
                fault,
            }
            .write(&item.path, item.kind, change)
        };
        if let Some(rewrite) = rewrite {
            self.end_rewrite(rewrite);
        }
        match &result {
            Ok(w) if w.changed => {
                tracing::info!("{}", t!("mark.log.saved", path = w.target.display()))
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(
                "{}",
                t!(
                    "mark.log.failed",
                    path = item.path.display(),
                    reason = e.message()
                )
            ),
        }
        result
    }

    fn report(
        &self,
        op: u64,
        action: Action,
        item: &Item,
        failure: Option<WriteFailure>,
        remaining: usize,
    ) {
        let event = MarkStatusEvent {
            op,
            action: action.as_str(),
            generation: item.generation,
            path: item.rel.clone(),
            name: item.name.clone(),
            status: if failure.is_none() { "saved" } else { "failed" },
            code: failure.as_ref().map(|f| f.code),
            message: failure.as_ref().map(WriteFailure::message),
            marks: self.marks_on_disk(&item.path, item.kind).map(Into::into),
            remaining,
        };
        emit(self.sink.as_ref(), events::MARK_STATUS, &event);
    }

    /// 文件里现在真正的标记；文件读不到时返回 `None`。
    fn marks_on_disk(&self, path: &Path, kind: MediaKind) -> Option<Marks> {
        let meta = std::fs::metadata(path).ok()?;
        if kind == MediaKind::Video {
            let stored = video::VideoMarks::load(&self.paths.data_dir).ok()?.get(
                path,
                meta.len(),
                cardcopy_core::journal::mtime_ns(meta.modified().ok()?),
                || cardcopy_platform::file_stat(path).ok()?.file_id,
            );
            if let Some(raw) = stored {
                return Some(video::shown(&raw));
            }
        }
        let sidecar = marks::uses_sidecar(kind)
            .then(|| match tagging::sidecar_target(path) {
                Ok((target, true)) => Some(target),
                _ => None,
            })
            .flatten();
        let info = cardcopy_core::media::read_info(path).ok();
        marks::read_marks(path, kind, sidecar.as_ref(), info.as_ref()).ok()
    }

    /// 记下用户对 DNG 的回答（`ask` / `allow` / `deny`）。
    pub fn set_dng_choice(&self, choice: &str) -> Result<(), String> {
        let value = crate::dto::parse_dng_choice(choice)?;
        self.update_config(|c| {
            c.dng_sidecar = value;
            Ok(())
        })?;
        tracing::info!("{}", t!("mark.log.dng_choice", choice = choice));
        Ok(())
    }

    /// 还有多少个文件没写完。
    pub fn marks_pending(&self) -> usize {
        lock(&self.marks.inner).pending
    }

    /// 等队列写完（关窗口前、测试里用）。超时返回 `false`。
    pub fn wait_marks_idle(&self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        let mut inner = lock(&self.marks.inner);
        while inner.pending > 0 {
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                return false;
            };
            inner = self
                .marks
                .idle
                .wait_timeout(inner, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        true
    }

    #[cfg(test)]
    pub(super) fn set_mark_fault(&self, fault: Option<Fault>) {
        *lock(&self.marks.fault) = fault;
    }

    #[cfg(test)]
    pub(super) fn set_before_write(&self, hook: Option<BeforeWrite>) {
        *lock(&self.marks.before_write) = hook;
    }

    // ---------- 残留清理 ----------

    /// 启动时在后台清理上次没写完留下的临时文件（锁着的位置不动）。
    pub fn start_marks(self: &Arc<Self>) {
        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("mark-recover".into())
            .spawn(move || this.recover_pending_marks());
    }

    pub fn recover_pending_marks(self: &Arc<Self>) {
        let targets = recover::pending_targets(&self.paths.data_dir);
        if targets.is_empty() {
            return;
        }
        self.poll_cards();
        let mut locks = self.locks();
        for target in targets {
            if locks.check(&target).is_none() {
                recover::recover_pending(&self.paths.data_dir, &target);
            }
        }
    }

    /// 打开一个文件夹时清理里面本软件留下的临时文件和备份。素材卡和锁着的位置不动。
    pub fn clean_mark_leftovers(&self, folder: &Path, include_sub: bool) {
        let mut locks = self.locks();
        let mut dirs = vec![folder.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for target in recover::leftovers_in(&dir) {
                if locks.check(&target).is_none() {
                    recover::recover(&target);
                }
            }
            if !include_sub {
                continue;
            }
            let Ok(list) = std::fs::read_dir(&dir) else {
                continue;
            };
            dirs.extend(
                list.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.path()),
            );
        }
    }
}

#[cfg(debug_assertions)]
fn debug_delay() {
    if let Some(ms) = std::env::var("CARDCOPY_DEBUG_MARK_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        thread::sleep(Duration::from_millis(ms));
    }
}

#[cfg(not(debug_assertions))]
fn debug_delay() {}
