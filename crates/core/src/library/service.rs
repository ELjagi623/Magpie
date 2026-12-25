//! 索引的后台维护：一个线程负责首次遍历、监视变化和对账。
//!
//! - **首次准备**：从根目录开始按队列逐个列目录，分批提交。可取消；中断后队列还在库里，
//!   下次接着做。
//! - **对账**：启动或根目录重新可用时，NTFS 卷只重列修改时间变了的目录（目录里增删、
//!   改名会改它的修改时间；只改文件内容不会，由分类时当场 stat 兜底）；其它文件系统
//!   把目录全部重列一遍。都只读目录项。
//! - **运行期间**：用系统的目录变化通知重列受影响的目录；通知缓冲区溢出时做一次对账。
//! - 插卡分类时不遍历。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_platform::Platform;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::db::{Db, is_damage, set_aside};
use super::walk::{Listing, data_dir_rel, dir_metadata, is_skipped_name, list_dir, time_ns};
use super::{LibraryError, RootInfo, db_path, root_info};

/// 目录变化停下这么久才处理（复制一批文件时合并成一次重列）。
const QUIET: Duration = Duration::from_millis(300);
/// 变化一直不停时，最多攒这么久。
const MAX_DIRTY_AGE: Duration = Duration::from_secs(2);
const BATCH_DIRS: usize = 32;
const BATCH_FILES: usize = 4000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
const IDLE: Duration = Duration::from_millis(1000);
const REOPEN_DELAY: Duration = Duration::from_secs(10);
/// 运行中一次变化超过这么多个目录时，按「正在准备」对待（结果标为不完整）。
const LARGE_UPDATE: u64 = 64;
const INITIAL_COMPLETE: &str = "initial_complete";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexState {
    /// 正在打开索引库。
    Opening,
    /// 首次准备或对账进行中。
    Preparing,
    Ready,
    /// 用户取消了准备。
    Cancelled,
    /// 根目录现在访问不到。
    Unavailable,
    /// 索引库打不开或读写出错。
    Error,
}

impl IndexState {
    pub fn code(self) -> &'static str {
        match self {
            IndexState::Opening => "opening",
            IndexState::Preparing => "preparing",
            IndexState::Ready => "ready",
            IndexState::Cancelled => "cancelled",
            IndexState::Unavailable => "unavailable",
            IndexState::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStatus {
    pub state: IndexState,
    pub root: PathBuf,
    /// 索引里现在的文件数。
    pub files: u64,
    /// 还在排队等着列的目录数。
    pub pending_dirs: u64,
    /// 首次准备还没有完整做完过。
    pub first_run: bool,
    /// 列不出来的目录数（权限等）。
    pub unreadable_dirs: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexEvent {
    Status(IndexStatus),
    /// 索引内容有变化，且这一批变化处理完了。
    Changed,
}

#[derive(Debug, Clone)]
pub struct IndexOptions {
    /// 是否监视目录变化。
    pub watch: bool,
    /// 测试用：每列一个目录停一下。调试构建默认读 `CARDCOPY_DEBUG_INDEX_DELAY_MS`。
    #[doc(hidden)]
    pub dir_delay: Duration,
    /// 测试用：本次列完这么多个目录后停住，直到 [`IndexService::release`]。
    #[doc(hidden)]
    pub hold_after_dirs: Option<usize>,
}

impl Default for IndexOptions {
    fn default() -> Self {
        IndexOptions {
            watch: true,
            dir_delay: debug_dir_delay(),
            hold_after_dirs: None,
        }
    }
}

#[cfg(debug_assertions)]
fn debug_dir_delay() -> Duration {
    std::env::var("CARDCOPY_DEBUG_INDEX_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(Duration::ZERO, Duration::from_millis)
}

#[cfg(not(debug_assertions))]
fn debug_dir_delay() -> Duration {
    Duration::ZERO
}

enum Msg {
    Wake,
    /// 这些目录（相对路径）可能变了。
    Dirty(Vec<String>),
    Rescan,
    Damaged,
    Stop,
}

struct Open {
    db: Db,
    info: RootInfo,
}

struct Shared {
    root: PathBuf,
    data_dir: PathBuf,
    platform: Arc<dyn Platform>,
    status: Mutex<IndexStatus>,
    status_changed: Condvar,
    index: Mutex<Option<Open>>,
    cancel: AtomicBool,
    stop: AtomicBool,
    released: AtomicBool,
    /// 还有没处理完的变化。
    pending: AtomicBool,
    /// 本次运行列过的目录数。
    listed: AtomicUsize,
}

/// 锁中毒时继续使用数据。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct IndexService {
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl IndexService {
    /// 开始维护 `root` 的索引。立即返回，打开库和遍历都在后台线程里。
    /// `on_event` 在后台线程上调用。
    pub fn start(
        data_dir: impl Into<PathBuf>,
        root: impl Into<PathBuf>,
        platform: Arc<dyn Platform>,
        options: IndexOptions,
        on_event: impl Fn(IndexEvent) + Send + 'static,
    ) -> IndexService {
        let root = root.into();
        let shared = Arc::new(Shared {
            status: Mutex::new(IndexStatus {
                state: IndexState::Opening,
                root: root.clone(),
                files: 0,
                pending_dirs: 0,
                first_run: true,
                unreadable_dirs: 0,
                error: None,
            }),
            root,
            data_dir: data_dir.into(),
            platform,
            status_changed: Condvar::new(),
            index: Mutex::new(None),
            cancel: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            released: AtomicBool::new(false),
            pending: AtomicBool::new(true),
            listed: AtomicUsize::new(0),
        });
        let (tx, rx) = channel();
        let worker = Worker {
            shared: Arc::clone(&shared),
            options,
            tx: tx.clone(),
            rx,
            on_event: Box::new(on_event),
            watcher: None,
            dirty: BTreeSet::new(),
            dirty_since: None,
            last_dirty: Instant::now(),
            reconcile: false,
            preparing: true,
            changed: false,
            retry_at: None,
            last_progress: None,
        };
        let worker = thread::Builder::new()
            .name("library".into())
            .spawn(move || worker.run())
            .map_err(|e| tracing::error!("{}", crate::t!("library.log.error", error = e)))
            .ok();
        IndexService {
            shared,
            tx,
            worker: Mutex::new(worker),
        }
    }

    /// 本次运行里到现在列过多少个目录（首次准备、对账和变化重列都算）。测试用来确认
    /// 重新接入的盘只做了增量对账。
    #[doc(hidden)]
    pub fn dirs_listed(&self) -> usize {
        self.shared.listed.load(Ordering::SeqCst)
    }

    /// 停掉后台线程，放开对根目录的监视和索引库，返回时已经放开。之后这个对象查不出
    /// 任何东西。还有别处拿着它时也能立即释放（换存储位置、盘断开时用——监视占着
    /// 目录句柄会让系统「安全删除硬件」提示占用）。
    pub fn close(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Stop);
        let worker = lock(&self.worker).take();
        if let Some(worker) = worker
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }

    pub fn root(&self) -> &Path {
        &self.shared.root
    }

    pub fn status(&self) -> IndexStatus {
        lock(&self.shared.status).clone()
    }

    /// 取消正在进行的准备。已经列过的保留，之后可以接着做。
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Wake);
    }

    /// 取消之后接着做。
    pub fn resume(&self) {
        self.shared.cancel.store(false, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Rescan);
    }

    #[doc(hidden)]
    pub fn release(&self) {
        self.shared.released.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Wake);
    }

    /// 软件自己刚在这些目录里写过东西：马上重列，不等系统通知。
    pub fn refresh(&self, dirs: &[PathBuf]) {
        let rels: Vec<String> = dirs
            .iter()
            .filter_map(|d| relative(&self.shared.root, d))
            .collect();
        self.refresh_rel(rels);
    }

    pub(crate) fn refresh_rel(&self, rels: Vec<String>) {
        if !rels.is_empty() {
            self.shared.pending.store(true, Ordering::SeqCst);
            let _ = self.tx.send(Msg::Dirty(rels));
        }
    }

    /// 索引库的标识信息；索引没打开时为 `None`。
    pub fn info(&self) -> Option<RootInfo> {
        lock(&self.shared.index).as_ref().map(|o| o.info.clone())
    }

    /// 在索引库上做一次读写。索引没打开返回错误；发现库损坏时安排重建。
    pub fn with_db<T>(
        &self,
        f: impl FnOnce(&mut Db) -> Result<T, LibraryError>,
    ) -> Result<T, LibraryError> {
        let result = match lock(&self.shared.index).as_mut() {
            Some(open) => f(&mut open.db),
            None => Err(LibraryError::Unavailable(
                self.status()
                    .error
                    .unwrap_or_else(|| crate::t!("library.not_open")),
            )),
        };
        if let Err(LibraryError::Db(e)) = &result
            && is_damage(e)
        {
            let _ = self.tx.send(Msg::Damaged);
        }
        result
    }

    /// 等到状态满足条件；超时返回 false。
    pub fn wait_for(&self, timeout: Duration, mut ok: impl FnMut(&IndexStatus) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut status = lock(&self.shared.status);
        loop {
            if ok(&status) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            status = self
                .shared
                .status_changed
                .wait_timeout(status, left.min(Duration::from_millis(100)))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// 等到索引准备好，而且一段时间内没有待处理的变化。
    pub fn wait_settled(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut since: Option<Instant> = None;
        while Instant::now() < deadline {
            let settled = self.status().state == IndexState::Ready
                && !self.shared.pending.load(Ordering::SeqCst);
            match (settled, since) {
                (true, Some(t)) if t.elapsed() >= QUIET * 3 => return true,
                (true, None) => since = Some(Instant::now()),
                (false, _) => since = None,
                _ => {}
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        self.close();
    }
}

/// `path` 相对 `root` 的 `/` 分隔路径；不在里面返回 `None`。
fn relative(root: &Path, path: &Path) -> Option<String> {
    let parts: Vec<String> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(parts.join("/"))
}

struct Worker {
    shared: Arc<Shared>,
    options: IndexOptions,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    on_event: Box<dyn Fn(IndexEvent) + Send>,
    watcher: Option<RecommendedWatcher>,
    dirty: BTreeSet<String>,
    dirty_since: Option<Instant>,
    last_dirty: Instant,
    reconcile: bool,
    /// 首次准备或对账还没做完。
    preparing: bool,
    changed: bool,
    retry_at: Option<Instant>,
    last_progress: Option<Instant>,
}

impl Worker {
    fn run(mut self) {
        while !self.shared.stop.load(Ordering::SeqCst) {
            while let Ok(msg) = self.rx.try_recv() {
                self.handle(msg);
            }
            if self.shared.stop.load(Ordering::SeqCst) {
                break;
            }
            if let Err(e) = self.step() {
                self.fail(e);
            }
        }
        self.watcher = None;
        *lock(&self.shared.index) = None;
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Dirty(rels) => {
                self.dirty.extend(rels);
                self.last_dirty = Instant::now();
                self.dirty_since.get_or_insert(self.last_dirty);
            }
            Msg::Rescan => {
                self.reconcile = true;
                self.retry_at = None;
            }
            Msg::Damaged => self.rebuild(crate::t!("library.log.damaged_in_use")),
            Msg::Wake | Msg::Stop => {}
        }
    }

    /// 等下一条消息或超时。
    fn idle(&mut self, timeout: Duration) {
        match self.rx.recv_timeout(timeout) {
            Ok(msg) => self.handle(msg),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => thread::sleep(timeout),
        }
    }

    fn step(&mut self) -> Result<(), LibraryError> {
        if !self.shared.root.is_dir() {
            if lock(&self.shared.index).take().is_some() {
                tracing::warn!(
                    "{}",
                    crate::t!("library.log.unavailable", root = self.shared.root.display())
                );
                self.changed = true;
            }
            self.watcher = None;
            self.dirty.clear();
            self.dirty_since = None;
            self.retry_at = None;
            self.set_state(IndexState::Unavailable, None);
            self.settle();
            self.idle(IDLE);
            return Ok(());
        }
        if lock(&self.shared.index).is_none() {
            if self.retry_at.is_some_and(|t| t > Instant::now()) {
                self.idle(IDLE);
                return Ok(());
            }
            self.open()?;
        }
        if self.shared.cancel.load(Ordering::SeqCst) {
            if self.status().state != IndexState::Cancelled {
                tracing::info!("{}", crate::t!("library.log.cancelled"));
                self.refresh_counts()?;
                self.set_state(IndexState::Cancelled, None);
                self.settle();
            }
            self.idle(IDLE);
            return Ok(());
        }
        if self.reconcile {
            self.reconcile = false;
            self.enqueue_reconcile()?;
        }
        if !self.dirty.is_empty()
            && (self.last_dirty.elapsed() >= QUIET
                || self
                    .dirty_since
                    .is_some_and(|t| t.elapsed() >= MAX_DIRTY_AGE))
        {
            let rels: Vec<String> = std::mem::take(&mut self.dirty).into_iter().collect();
            self.dirty_since = None;
            self.db(|db| db.enqueue(&rels))?;
        }
        let queued = self.db(|db| db.queued(BATCH_DIRS))?;
        if !queued.is_empty() {
            return self.list_batch(queued);
        }
        if self.preparing {
            self.preparing = false;
            let first = self.status().first_run;
            self.db(|db| db.set_meta(INITIAL_COMPLETE, "1"))?;
            self.refresh_counts()?;
            let status = self.status();
            tracing::info!(
                "{}",
                crate::t!(
                    if first {
                        "library.log.prepared"
                    } else {
                        "library.log.reconciled"
                    },
                    files = status.files,
                    root = status.root.display(),
                )
            );
        }
        if self.status().state != IndexState::Ready {
            self.refresh_counts()?;
            self.set_state(IndexState::Ready, None);
        }
        if self.dirty.is_empty() {
            if self.changed {
                self.refresh_counts()?;
                self.publish();
            }
            self.settle();
            self.idle(IDLE);
        } else {
            self.idle(Duration::from_millis(50));
        }
        Ok(())
    }

    /// 没有待处理的东西了：通知内容变化。
    fn settle(&mut self) {
        if self.changed {
            self.changed = false;
            (self.on_event)(IndexEvent::Changed);
        }
        self.shared.pending.store(false, Ordering::SeqCst);
    }

    fn open(&mut self) -> Result<(), LibraryError> {
        self.set_state(IndexState::Opening, None);
        let info = root_info(&self.shared.root, self.shared.platform.as_ref())
            .map_err(|e| LibraryError::Unavailable(e.to_string()))?;
        let path = db_path(&self.shared.data_dir, &info.key);
        let (db, rebuilt) = Db::open(&path)?;
        if let Some(reason) = rebuilt {
            tracing::warn!(
                "{}",
                crate::t!(
                    "library.log.rebuilt",
                    path = path.display(),
                    reason = reason
                )
            );
        }
        let first_run = db.meta(INITIAL_COMPLETE)?.is_none();
        lock(&self.shared.status).first_run = first_run;
        // 先开始监视再对账，中间发生的变化不会漏掉。
        self.watcher = self.options.watch.then(|| self.watch()).flatten();
        *lock(&self.shared.index) = Some(Open { db, info });
        self.retry_at = None;
        self.reconcile = true;
        self.preparing = true;
        self.changed = true;
        self.refresh_counts()?;
        let status = self.status();
        tracing::info!(
            "{}",
            crate::t!(
                "library.log.opened",
                root = status.root.display(),
                files = status.files,
                pending = status.pending_dirs,
            )
        );
        Ok(())
    }

    fn watch(&self) -> Option<RecommendedWatcher> {
        let tx = self.tx.clone();
        let shared = Arc::clone(&self.shared);
        let skip = data_dir_rel(&self.shared.root, &self.shared.data_dir);
        let handler = move |result: notify::Result<notify::Event>| {
            let event = match result {
                Ok(e) if !e.need_rescan() => e,
                // 通知丢了或出错：对一遍账。
                _ => {
                    shared.pending.store(true, Ordering::SeqCst);
                    let _ = tx.send(Msg::Rescan);
                    return;
                }
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let mut rels = Vec::new();
            for path in &event.paths {
                let Some(rel) = relative(&shared.root, path) else {
                    continue;
                };
                if ignored(&rel, skip.as_deref()) {
                    continue;
                }
                let parent = rel.rsplit_once('/').map_or("", |(p, _)| p);
                rels.push(parent.to_string());
                if path.is_dir() {
                    rels.push(rel);
                }
            }
            if !rels.is_empty() {
                shared.pending.store(true, Ordering::SeqCst);
                let _ = tx.send(Msg::Dirty(rels));
            }
        };
        let started = notify::recommended_watcher(handler).and_then(|mut w| {
            w.watch(&self.shared.root, RecursiveMode::Recursive)?;
            Ok(w)
        });
        match started {
            Ok(w) => Some(w),
            Err(e) => {
                tracing::warn!("{}", crate::t!("library.log.watch_failed", error = e));
                None
            }
        }
    }

    /// 把需要重新列一遍的目录排进队列。
    fn enqueue_reconcile(&mut self) -> Result<(), LibraryError> {
        let (dirs, ntfs) = {
            let mut index = lock(&self.shared.index);
            let open = index.as_mut().ok_or_else(not_open)?;
            (open.db.listed_dirs()?, open.info.ntfs)
        };
        if dirs.is_empty() {
            return Ok(());
        }
        self.preparing = true;
        self.set_state(IndexState::Preparing, None);
        let mut stale = Vec::new();
        for (rel, recorded) in dirs {
            if self.shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let unchanged = ntfs
                && recorded.is_some()
                && matches!(
                    dir_metadata(&self.shared.root, &rel),
                    Ok(Some(m)) if m.modified().ok().map(time_ns) == recorded
                );
            if !unchanged {
                stale.push(rel);
            }
        }
        self.db(|db| db.enqueue(&stale))
    }

    fn list_batch(&mut self, queued: Vec<String>) -> Result<(), LibraryError> {
        if !self.preparing && self.db(|db| db.queue_len())? > LARGE_UPDATE {
            self.preparing = true;
        }
        if self.preparing {
            self.set_state(IndexState::Preparing, None);
        }
        let skip = data_dir_rel(&self.shared.root, &self.shared.data_dir);
        let mut listings = Vec::new();
        let mut files = 0;
        for rel in queued {
            if self.shared.stop.load(Ordering::SeqCst)
                || self.shared.cancel.load(Ordering::SeqCst)
                || files >= BATCH_FILES
                || self.held()
            {
                break;
            }
            let listing = list_dir(&self.shared.root, &rel, skip.as_deref());
            // 根目录列不出来：什么都不提交，按根目录不可用或出错处理。
            if rel.is_empty() && !matches!(listing, Listing::Dir { .. }) {
                return Err(LibraryError::Unavailable(crate::t!(
                    "library.root_unreadable",
                    root = self.shared.root.display(),
                )));
            }
            if let Listing::Dir { files: f, .. } = &listing {
                files += f.len();
            }
            listings.push(listing);
            self.shared.listed.fetch_add(1, Ordering::SeqCst);
            if !self.options.dir_delay.is_zero() {
                thread::sleep(self.options.dir_delay);
            }
        }
        if listings.is_empty() {
            if self.held() {
                self.idle(Duration::from_millis(50));
            }
            return Ok(());
        }
        self.changed |= self.db(|db| db.apply_listings(&listings))?;
        if self
            .last_progress
            .is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL)
            || self.held()
        {
            self.last_progress = Some(Instant::now());
            self.refresh_counts()?;
            self.publish();
        }
        Ok(())
    }

    fn held(&self) -> bool {
        !self.shared.released.load(Ordering::SeqCst)
            && self
                .options
                .hold_after_dirs
                .is_some_and(|n| self.shared.listed.load(Ordering::SeqCst) >= n)
    }

    fn db<T>(&self, f: impl FnOnce(&mut Db) -> Result<T, LibraryError>) -> Result<T, LibraryError> {
        let mut index = lock(&self.shared.index);
        f(&mut index.as_mut().ok_or_else(not_open)?.db)
    }

    fn status(&self) -> IndexStatus {
        lock(&self.shared.status).clone()
    }

    fn refresh_counts(&self) -> Result<(), LibraryError> {
        let (files, pending, unreadable, first_run) = self.db(|db| {
            Ok((
                db.file_count()?,
                db.queue_len()?,
                db.unreadable_dirs()?,
                db.meta(INITIAL_COMPLETE)?.is_none(),
            ))
        })?;
        let mut status = lock(&self.shared.status);
        status.files = files;
        status.pending_dirs = pending;
        status.unreadable_dirs = unreadable;
        status.first_run = first_run;
        Ok(())
    }

    /// 状态变了就通知。
    fn set_state(&self, state: IndexState, error: Option<String>) {
        {
            let mut status = lock(&self.shared.status);
            if status.state == state && status.error == error {
                return;
            }
            status.state = state;
            status.error = error;
        }
        self.publish();
    }

    fn publish(&self) {
        let status = self.status();
        self.shared.status_changed.notify_all();
        (self.on_event)(IndexEvent::Status(status));
    }

    fn rebuild(&mut self, reason: String) {
        let Some(open) = lock(&self.shared.index).take() else {
            return;
        };
        let path = db_path(&self.shared.data_dir, &open.info.key);
        drop(open);
        self.watcher = None;
        tracing::warn!(
            "{}",
            crate::t!(
                "library.log.rebuilt",
                path = path.display(),
                reason = reason
            )
        );
        if let Err(e) = set_aside(&path) {
            tracing::error!("{}", crate::t!("library.log.error", error = e));
            self.retry_at = Some(Instant::now() + REOPEN_DELAY);
        }
        self.shared.pending.store(true, Ordering::SeqCst);
    }

    fn fail(&mut self, e: LibraryError) {
        if let LibraryError::Db(db) = &e
            && is_damage(db)
        {
            self.rebuild(e.to_string());
            return;
        }
        tracing::error!("{}", crate::t!("library.log.error", error = e));
        *lock(&self.shared.index) = None;
        self.watcher = None;
        self.retry_at = Some(Instant::now() + REOPEN_DELAY);
        self.set_state(IndexState::Error, Some(e.to_string()));
        self.changed = true;
        self.settle();
    }
}

fn not_open() -> LibraryError {
    LibraryError::Unavailable(crate::t!("library.not_open"))
}

/// 这个变化与索引无关。
fn ignored(rel: &str, data_rel: Option<&str>) -> bool {
    let mut segments = rel.split('/').peekable();
    while let Some(seg) = segments.next() {
        let is_dir = segments.peek().is_some();
        if is_skipped_name(seg, is_dir) {
            return true;
        }
    }
    data_rel.is_some_and(|d| {
        let lower = rel.to_lowercase();
        lower == d || lower.starts_with(&format!("{d}/"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_to_temp_files_and_skipped_dirs_are_ignored() {
        assert!(ignored("A/B/x.jpg.cardcopy-part", None));
        assert!(ignored("$RECYCLE.BIN/S-1/x.jpg", None));
        assert!(ignored("P/.cardcopy/quarantine/x.jpg", None));
        assert!(ignored("home/data/quarantine/x.jpg", Some("home/data")));
        assert!(!ignored("home/database.jpg", Some("home/data")));
        assert!(!ignored("P/x.jpg", Some("home/data")));
    }
}
