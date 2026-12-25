//! 打开着的一个文件夹：马上给出列表，拍摄信息在后台补，目录有变化时更新（R10.9、
//! R16.1、R16.2）。同一时间只打开一个。
//!
//! # 线程和不变量
//!
//! - [`Browser::open`] 只列目录，最多花 [`BrowseOptions::list_budget`]；没列完的在后台
//!   继续，分批发 [`BrowseEvent::Added`]。
//! - 后台读取线程：补没列完的部分，然后读拍摄信息（看得见的优先），分批发
//!   [`BrowseEvent::Info`] 并写进缓存。
//! - 监视线程：监视整个选片根目录（文件夹树要跟着变），把变化攒一小会儿再处理。
//! - 每次打开有一个递增的「代」。事件带着代号，旧代的线程发现换代就退出。
//! - [`Browser::close`] 返回时：目录监视已经放掉，后台线程已经退出，没有任何源文件还
//!   开着。切换存储位置、盘断开、弹出或清卡之前靠它放开盘上的句柄。
//! - 事件回调在后台线程上、列表锁外调用。回调里**不能**调用 `open` / `close`。
//! - **事件按它讲的内容的先后到达**：改列表并发事件的地方都先拿「发事件锁」，一直拿到
//!   回调返回；`Info` 事件带的是**发出那一刻**的内容。否则读取线程的 `Info` 会跑到监视
//!   线程的 `Changed` 前面，界面拿旧内容盖掉新内容，或把新文件的信息当成不认识的丢掉。
//!   拿锁顺序固定为先发事件锁、后列表锁。
//! - **本软件自己改写的文件沿用原来的号**（第二轮 P9 打标）：画面没变，缩略图和全屏不
//!   该跟着换。改写前后用 [`Browser::begin_rewrite`] / [`Browser::end_rewrite`] 括起来：
//!   期间监视线程不动这个文件，结束时重读它一个并发 `Info`。
//! - 视频的标记只存在本软件的记录里（[`crate::tagging::video`]），发给界面前叠上去；
//!   元数据缓存里存的是没叠加的。

use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cardcopy_platform::file_stat;
use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::catalog::{Catalog, Row};
use super::{Entry, ListSummary, Sidecar, read_summary, scan_dir, sidecar_stamp};
use crate::fs_util::comparable_path;
use crate::media::MediaKind;
use crate::pairing;
use crate::scan::join_rel;
use crate::tagging::video::{self, VideoMarkCache};
use crate::thumbs::Tier;
use crate::thumbs::cache::ThumbCache;
use crate::thumbs::service::ThumbSource;
use crate::viewer::service::ViewSource;

/// 拍摄信息攒够这么多或隔这么久发一批。
const INFO_BATCH: usize = 200;
const INFO_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy)]
pub struct BrowseOptions {
    /// `open` 里最多花多久列目录。
    pub list_budget: Duration,
    /// 变化停下这么久才处理。
    pub quiet: Duration,
    /// 变化一直不停时最多攒这么久。
    pub max_delay: Duration,
}

impl Default for BrowseOptions {
    fn default() -> Self {
        BrowseOptions {
            list_budget: Duration::from_millis(250),
            quiet: Duration::from_millis(150),
            max_delay: Duration::from_millis(700),
        }
    }
}

#[derive(Debug, Clone)]
pub struct OpenRequest {
    pub folder: PathBuf,
    pub include_sub: bool,
    /// 要监视的目录（通常是选片根目录）。`None` 表示不监视、不占任何目录句柄（素材卡）。
    pub watch_root: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Opened {
    pub generation: u64,
    pub entries: Vec<Entry>,
    /// `false` 表示还有内容在后台列。
    pub complete: bool,
    pub summary: ListSummary,
}

#[derive(Debug, Clone)]
pub enum BrowseEvent {
    /// 大文件夹后台列出来的下一批。
    Added {
        generation: u64,
        entries: Vec<Entry>,
        complete: bool,
        summary: ListSummary,
    },
    /// 磁盘上有变化。`removed` 是相对路径；内容变了的文件在 `updated` 里，号是新的。
    Changed {
        generation: u64,
        added: Vec<Entry>,
        updated: Vec<Entry>,
        removed: Vec<String>,
        summary: ListSummary,
    },
    /// 拍摄信息或问题原因补上了。
    Info {
        generation: u64,
        entries: Vec<Entry>,
    },
    /// 这些目录里可能多了或少了文件夹。
    Tree { dirs: Vec<PathBuf> },
    /// 打开的文件夹不在了（删除、改名、盘断开）。
    Gone { generation: u64 },
}

pub type OnBrowse = Arc<dyn Fn(BrowseEvent) + Send + Sync>;

struct Live {
    generation: u64,
    folder: PathBuf,
    /// 缓存键的前缀：规范化文件夹路径加分隔符（小写）。
    prefix: String,
    include_sub: bool,
    /// 相对路径（小写）→ 文件。
    entries: HashMap<String, Entry>,
    ids: HashMap<u64, String>,
    summary: ListSummary,
    complete: bool,
    /// 等着读拍摄信息的。
    queue: VecDeque<u64>,
    /// 看得见的，优先读。
    wanted: VecDeque<u64>,
    /// 本软件正在改写的文件（相对路径小写 → 嵌套层数）。
    rewriting: HashMap<String, u32>,
    /// 每开始或结束一次改写加一：这期间列过的目录结果不能用。
    rewrites: u64,
}

impl Live {
    fn path_key(&self, rel: &str) -> String {
        format!("{}{}", self.prefix, rel.to_lowercase().replace('/', "\\"))
    }

    fn source(&self, entry: &Entry) -> ThumbSource {
        ThumbSource {
            id: entry.id,
            path: join_rel(&self.folder, &entry.rel),
            path_key: self.path_key(&entry.rel),
            size: entry.size,
            mtime_ns: entry.mtime_ns,
            kind: entry.kind,
        }
    }

    fn insert(&mut self, entry: Entry) {
        let key = entry.rel.to_lowercase();
        if entry.needs_read() {
            self.queue.push_back(entry.id);
        }
        let id = entry.id;
        // 先撤旧号再登记新号：只有 `.xmp` 变了的文件沿用原来的号，反过来做会把它撤掉。
        if let Some(old) = self.entries.insert(key.clone(), entry) {
            self.ids.remove(&old.id);
        }
        self.ids.insert(id, key);
    }

    fn by_id(&mut self, id: u64) -> Option<&mut Entry> {
        let key = self.ids.get(&id)?;
        self.entries.get_mut(key)
    }

    /// 下一个要读拍摄信息的。
    fn next_unread(&mut self) -> Option<(u64, PathBuf, Vec<Sidecar>)> {
        loop {
            let id = self.wanted.pop_front().or_else(|| self.queue.pop_front())?;
            let folder = self.folder.clone();
            if let Some(e) = self.by_id(id)
                && e.needs_read()
            {
                return Some((id, join_rel(&folder, &e.rel), e.sidecars.clone()));
            }
        }
    }
}

struct Shared {
    data_dir: PathBuf,
    video: VideoMarkCache,
    catalog: Catalog,
    cache: Arc<ThumbCache>,
    live: Mutex<Option<Live>>,
    /// 发事件锁，见模块注释。
    emitting: Mutex<()>,
    work: Condvar,
    on_event: OnBrowse,
    next_id: AtomicU64,
    next_generation: AtomicU64,
    options: BrowseOptions,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Option<Live>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn event_order(&self) -> MutexGuard<'_, ()> {
        self.emitting.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 把这些号现在的内容作为 `Info` 发出去。这一代已经结束返回 `false`。
    fn emit_info(&self, generation: u64, ids: &[u64]) -> bool {
        let _order = self.event_order();
        let entries: Vec<Entry> = {
            let mut slot = self.lock();
            let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                return false;
            };
            ids.iter()
                .filter_map(|&id| live.by_id(id).map(|e| e.clone()))
                .collect()
        };
        if !entries.is_empty() {
            (self.on_event)(BrowseEvent::Info {
                generation,
                entries,
            });
        }
        true
    }

    fn is_current(&self, generation: u64) -> bool {
        self.lock()
            .as_ref()
            .is_some_and(|l| l.generation == generation)
    }

    /// 视频记过标记的话，用记过的盖掉文件旁边读到的。
    fn overlay(&self, folder: &Path, entry: &mut Entry) {
        if entry.kind != MediaKind::Video {
            return;
        }
        let Some(info) = &mut entry.info else {
            return;
        };
        let path = join_rel(folder, &entry.rel);
        let marks = self.video.load(&self.data_dir);
        let stored = marks.get(&path, entry.size, entry.mtime_ns.max(0) as u64, || {
            file_stat(&path).ok().and_then(|s| s.file_id)
        });
        if let Some(raw) = stored {
            info.marks = video::shown(&raw);
        }
    }

    /// 给新列出来的文件编号，补上缓存里已有的信息。
    fn dress(
        &self,
        files: &mut [Entry],
        folder: &Path,
        prefix: &str,
        cached: &HashMap<String, Row>,
    ) {
        for entry in files {
            entry.id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let path_key = format!("{prefix}{}", entry.rel.to_lowercase().replace('/', "\\"));
            if let Some(row) = cached.get(&path_key)
                && row.size == entry.size
                && row.mtime_ns == entry.mtime_ns
            {
                entry.info = Some(row.summary.clone());
                entry.stale =
                    row.summary.sidecar_stamp != sidecar_stamp(entry.kind, &entry.sidecars);
                if entry.problem.is_none() {
                    entry.problem.clone_from(&row.problem);
                }
                self.overlay(folder, entry);
            }
            if entry.is_media() {
                let key =
                    crate::thumbs::cache::key(&path_key, entry.size, entry.mtime_ns, Tier::Small);
                entry.thumb_cached = self.cache.contains(&key);
            }
        }
    }
}

/// 还没列的子目录。
struct Walk {
    folder: PathBuf,
    include_sub: bool,
    pending: VecDeque<String>,
}

impl Walk {
    fn new(folder: PathBuf, include_sub: bool) -> Walk {
        Walk {
            folder,
            include_sub,
            pending: VecDeque::new(),
        }
    }

    /// 列一个目录，把子目录排进队里。打不开的记进 `summary`。
    fn step(&mut self, rel: &str, summary: &mut ListSummary) -> io::Result<Vec<Entry>> {
        let content = scan_dir(&self.folder, rel)?;
        summary.orphan_sidecars += content.orphan_sidecars;
        if self.include_sub {
            for name in content.subdirs {
                self.pending.push_back(if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                });
            }
        }
        Ok(content.files)
    }

    /// 继续列，直到列完或过了 `until`。
    fn run(
        &mut self,
        summary: &mut ListSummary,
        until: Instant,
        out: &mut Vec<Entry>,
        mut stop: impl FnMut() -> bool,
    ) {
        while let Some(rel) = self.pending.pop_front() {
            match self.step(&rel, summary) {
                Ok(files) => out.extend(files),
                Err(_) => summary.unreadable_dirs.push(rel),
            }
            if Instant::now() >= until || stop() {
                break;
            }
        }
    }

    /// 从头完整列一遍。打开的文件夹本身列不出来时返回错误。
    fn all(folder: &Path, include_sub: bool) -> io::Result<(Vec<Entry>, ListSummary)> {
        let mut walk = Walk::new(folder.to_path_buf(), include_sub);
        let mut summary = ListSummary::default();
        let mut files = walk.step("", &mut summary)?;
        while !walk.pending.is_empty() {
            let far = Instant::now() + Duration::from_secs(3600);
            walk.run(&mut summary, far, &mut files, || false);
        }
        Ok((files, summary))
    }
}

struct Handles {
    watcher: Option<RecommendedWatcher>,
    threads: Vec<JoinHandle<()>>,
}

/// 一次正在进行的改写，见 [`Browser::begin_rewrite`]。
pub struct Rewrite {
    generation: u64,
    key: String,
}

pub struct Browser {
    shared: Arc<Shared>,
    /// 打开 / 关闭整体串行。
    handles: Mutex<Handles>,
}

impl Browser {
    pub fn new(
        data_dir: &Path,
        cache: Arc<ThumbCache>,
        options: BrowseOptions,
        on_event: OnBrowse,
    ) -> Browser {
        // 号从启动时刻起算：重启后页面不会把旧号的图片缓存当成新文件的。
        let start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| (d.as_millis() as u64) & 0xFFFF_FFFF)
            * 1000;
        Browser {
            shared: Arc::new(Shared {
                data_dir: data_dir.to_path_buf(),
                video: VideoMarkCache::default(),
                catalog: Catalog::new(data_dir),
                cache,
                live: Mutex::new(None),
                emitting: Mutex::new(()),
                work: Condvar::new(),
                on_event,
                next_id: AtomicU64::new(start),
                next_generation: AtomicU64::new(1),
                options,
            }),
            handles: Mutex::new(Handles {
                watcher: None,
                threads: Vec::new(),
            }),
        }
    }

    fn handles(&self) -> MutexGuard<'_, Handles> {
        self.handles.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 打开一个文件夹（关掉之前打开的）。
    pub fn open(&self, request: OpenRequest) -> io::Result<Opened> {
        let mut handles = self.handles();
        self.close_locked(&mut handles);
        let shared = &self.shared;
        let generation = shared.next_generation.fetch_add(1, Ordering::Relaxed);

        // 先挂上监视再列目录：列的过程中发生的变化不会漏。
        let (tx, rx) = channel();
        let watcher = request.watch_root.as_ref().and_then(|root| {
            let started = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
                let _ = tx.send(r);
            })
            .and_then(|mut w| {
                w.watch(root, RecursiveMode::Recursive)?;
                Ok(w)
            });
            started
                .map_err(|e| tracing::warn!("cannot watch {}: {e}", root.display()))
                .ok()
        });

        let mut prefix = comparable_path(&request.folder)
            .to_string_lossy()
            .to_lowercase();
        if !prefix.ends_with('\\') {
            prefix.push('\\');
        }
        let cached = shared.catalog.under(&prefix);

        let until = Instant::now() + shared.options.list_budget;
        let mut walk = Walk::new(request.folder.clone(), request.include_sub);
        let mut summary = ListSummary::default();
        let mut files = walk.step("", &mut summary)?;
        if Instant::now() < until {
            walk.run(&mut summary, until, &mut files, || false);
        }
        let complete = walk.pending.is_empty();
        shared.dress(&mut files, &request.folder, &prefix, &cached);
        files.sort_by_cached_key(Entry::sort_key);

        let mut live = Live {
            generation,
            folder: request.folder.clone(),
            prefix,
            include_sub: request.include_sub,
            entries: HashMap::new(),
            ids: HashMap::new(),
            summary: summary.clone(),
            complete,
            queue: VecDeque::new(),
            wanted: VecDeque::new(),
            rewriting: HashMap::new(),
            rewrites: 0,
        };
        for entry in &files {
            live.insert(entry.clone());
        }
        *shared.lock() = Some(live);

        let reader = Arc::clone(shared);
        let rest = (!complete).then_some(walk);
        let thread = thread::Builder::new()
            .name("cull-reader".into())
            .spawn(move || read_loop(&reader, generation, rest, cached))?;
        handles.threads.push(thread);

        if let Some(watcher) = watcher {
            let worker = Arc::clone(shared);
            let watch_root = request.watch_root.unwrap_or_default();
            let thread = thread::Builder::new()
                .name("cull-watch".into())
                .spawn(move || watch_loop(&worker, generation, &watch_root, &rx))?;
            handles.watcher = Some(watcher);
            handles.threads.push(thread);
        }
        Ok(Opened {
            generation,
            entries: files,
            complete,
            summary,
        })
    }

    fn close_locked(&self, handles: &mut Handles) {
        *self.shared.lock() = None;
        self.shared.work.notify_all();
        // 丢掉监视器：监视线程那边的通道随之断开。
        handles.watcher = None;
        for thread in handles.threads.drain(..) {
            let _ = thread.join();
        }
    }

    /// 关掉打开的文件夹并放开所有句柄。
    pub fn close(&self) {
        let mut handles = self.handles();
        self.close_locked(&mut handles);
    }

    /// 打开着的文件夹。
    pub fn folder(&self) -> Option<PathBuf> {
        self.shared.lock().as_ref().map(|l| l.folder.clone())
    }

    pub fn generation(&self) -> Option<u64> {
        self.shared.lock().as_ref().map(|l| l.generation)
    }

    /// 第 `generation` 次打开的文件夹现在的内容：`(文件夹, 文件, 列完了没有)`。
    pub fn listing(&self, generation: u64) -> Option<(PathBuf, Vec<Entry>, bool)> {
        let slot = self.shared.lock();
        let live = slot.as_ref().filter(|l| l.generation == generation)?;
        let mut entries: Vec<Entry> = live.entries.values().cloned().collect();
        entries.sort_by_cached_key(Entry::sort_key);
        Some((live.folder.clone(), entries, live.complete))
    }

    /// 现在列表里互相配对的 RAW + JPEG（`相对路径 → 配对文件`，见 [`crate::pairing`]）。
    pub fn pairs(&self) -> std::collections::BTreeMap<String, String> {
        let slot = self.shared.lock();
        let Some(live) = slot.as_ref() else {
            return Default::default();
        };
        let files: Vec<&Entry> = live.entries.values().collect();
        let candidates: Vec<pairing::Candidate<'_>> =
            files.iter().map(|&e| pairing::Candidate::from(e)).collect();
        pairing::pair(&candidates)
            .into_iter()
            .enumerate()
            .filter_map(|(i, p)| match p {
                Some(pairing::Pairing::With(j)) => {
                    Some((files[i].rel.clone(), files[j].rel.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// 现在的完整列表（测试和重新同步用）。
    pub fn entries(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .shared
            .lock()
            .as_ref()
            .map(|l| l.entries.values().cloned().collect())
            .unwrap_or_default();
        out.sort_by_cached_key(Entry::sort_key);
        out
    }

    /// 某个号对应的文件。只认现在打开的这个文件夹里的号：界面拿不到别处的文件。
    pub fn source(&self, id: u64) -> Option<ThumbSource> {
        let mut slot = self.shared.lock();
        let live = slot.as_mut()?;
        let entry = live.by_id(id)?.clone();
        Some(live.source(&entry))
    }

    /// 全屏预览要的信息：文件本身，和 RAW 的同名 JPEG（同一目录、同一主文件名）。
    pub fn view_sources(&self, ids: &[u64]) -> Vec<ViewSource> {
        let mut slot = self.shared.lock();
        let Some(live) = slot.as_mut() else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|&id| {
                let entry = live.by_id(id)?.clone();
                let pair = (entry.kind == MediaKind::Raw)
                    .then(|| {
                        ["jpg", "jpeg"].iter().find_map(|ext| {
                            let stem = entry.rel.rsplit_once('.').map_or(&*entry.rel, |(s, _)| s);
                            let key = format!("{stem}.{ext}").to_lowercase();
                            live.entries.get(&key).filter(|e| {
                                e.size > 0 && crate::viewer::is_pair_path(&entry.rel, &e.rel)
                            })
                        })
                    })
                    .flatten()
                    .map(|e| live.source(e));
                Some(ViewSource {
                    file: live.source(&entry),
                    pair,
                })
            })
            .collect()
    }

    /// 某个号对应的列表项（只认现在打开的这个文件夹里的号）。
    pub fn entry(&self, id: u64) -> Option<Entry> {
        self.shared.lock().as_mut()?.by_id(id).cloned()
    }

    pub fn sources(&self, ids: &[u64]) -> Vec<ThumbSource> {
        let mut slot = self.shared.lock();
        let Some(live) = slot.as_mut() else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|&id| {
                let entry = live.by_id(id)?.clone();
                Some(live.source(&entry))
            })
            .collect()
    }

    /// 界面现在看得见这些：它们的拍摄信息先读。
    pub fn set_priority(&self, ids: &[u64]) {
        if let Some(live) = self.shared.lock().as_mut() {
            live.wanted = ids.iter().copied().collect();
        }
        self.shared.work.notify_all();
    }

    /// 把现在全部文件的内容作为 `Info` 事件重发一遍（显示时区等换算方式变了时用）。和别
    /// 的事件一样保持先后。不能在事件回调里调用。
    pub fn resend(&self) {
        let (generation, ids) = match self.shared.lock().as_ref() {
            Some(l) => (l.generation, l.ids.keys().copied().collect::<Vec<_>>()),
            None => return,
        };
        self.shared.emit_info(generation, &ids);
    }

    /// 本软件要改写打开着的文件夹里的这个文件了。别处的文件返回 `None`。
    pub fn begin_rewrite(&self, path: &Path) -> Option<Rewrite> {
        let mut slot = self.shared.lock();
        let live = slot.as_mut()?;
        let wanted = plain(path);
        let key = live
            .entries
            .iter()
            .find(|(_, e)| plain(&join_rel(&live.folder, &e.rel)) == wanted)
            .map(|(key, _)| key.clone())?;
        *live.rewriting.entry(key.clone()).or_default() += 1;
        live.rewrites += 1;
        Some(Rewrite {
            generation: live.generation,
            key,
        })
    }

    /// 改写结束（成不成都要调用）：重读这个文件，沿用原来的号发 `Info`。画面没有变，
    /// 缓存里的缩略图和失焦分析结果改挂到新的大小和修改时间上。不能在事件回调里调用。
    pub fn end_rewrite(&self, rewrite: Rewrite) {
        let shared = &self.shared;
        let _order = shared.event_order();
        // 「正在改写」的标记要等列表里的条目换成新的样子之后才去掉（P12 查清的偶发测试
        // 失败）：先去掉的话，这中间监视线程重列目录会看到大小 / 修改时间和列表里的旧条目
        // 对不上、又不再算「正在改写」，就把本软件自己刚打过标的照片当成新文件换了号。
        let finish = |live: &mut Live| {
            if let Some(n) = live.rewriting.get_mut(&rewrite.key) {
                *n -= 1;
                if *n == 0 {
                    live.rewriting.remove(&rewrite.key);
                }
            }
            live.rewrites += 1;
        };
        let (folder, prefix, old) = {
            let mut slot = shared.lock();
            let Some(live) = slot.as_mut().filter(|l| l.generation == rewrite.generation) else {
                return;
            };
            let Some(old) = live.entries.get(&rewrite.key).cloned() else {
                finish(live);
                return;
            };
            (live.folder.clone(), live.prefix.clone(), old)
        };
        let give_up = || {
            if let Some(live) = shared
                .lock()
                .as_mut()
                .filter(|l| l.generation == rewrite.generation)
            {
                finish(live);
            }
        };
        let rel_dir = old.rel.rsplit_once('/').map_or("", |(dir, _)| dir);
        let found = scan_dir(&folder, rel_dir)
            .ok()
            .and_then(|c| c.files.into_iter().find(|f| f.rel == old.rel));
        let Some(mut next) = found else {
            // 文件不在了（盘断开、被删）：交给监视线程；没有监视时下次打开再看。
            give_up();
            return;
        };
        next.id = old.id;
        let sidecars = next.sidecars.clone();
        let (summary, problem, complete) = read_summary(&join_rel(&folder, &next.rel), &sidecars);
        let path_key = format!("{prefix}{}", next.rel.to_lowercase().replace('/', "\\"));
        if next.problem.is_none() {
            next.problem = problem.map(str::to_string);
        }
        if complete && problem != Some(super::problem::UNREADABLE) {
            shared.catalog.save(&[Row {
                key: path_key.clone(),
                size: next.size,
                mtime_ns: next.mtime_ns,
                summary: summary.clone(),
                problem: next.problem.clone(),
            }]);
        }
        next.info = Some(summary);
        shared.overlay(&folder, &mut next);
        if (old.size, old.mtime_ns) != (next.size, next.mtime_ns) {
            for tier in [Tier::Small, Tier::Large] {
                let key = |size, mtime| crate::thumbs::cache::key(&path_key, size, mtime, tier);
                if let Some(data) = shared.cache.get(&key(old.size, old.mtime_ns))
                    && let Err(e) = shared.cache.put(&key(next.size, next.mtime_ns), &data)
                {
                    tracing::debug!("cannot keep a thumbnail: {e}");
                }
            }
            // 失焦分析的结果同理（第二轮 P11）：打标不改画面。
            shared.catalog.rekey_focus(
                &path_key,
                (old.size, old.mtime_ns),
                (next.size, next.mtime_ns),
            );
        }
        let small = crate::thumbs::cache::key(&path_key, next.size, next.mtime_ns, Tier::Small);
        next.thumb_cached = shared.cache.contains(&small);
        {
            let mut slot = shared.lock();
            let Some(live) = slot.as_mut().filter(|l| l.generation == rewrite.generation) else {
                return;
            };
            live.insert(next.clone());
            finish(live);
        }
        (shared.on_event)(BrowseEvent::Info {
            generation: rewrite.generation,
            entries: vec![next],
        });
    }

    /// 记下某个文件打不开的原因（缩略图生成失败时）。已经有原因的不覆盖。
    pub fn mark_problem(&self, id: u64, code: &str) {
        let generation = {
            let mut slot = self.shared.lock();
            let Some(live) = slot.as_mut() else { return };
            let generation = live.generation;
            match live.by_id(id) {
                Some(entry) if entry.problem.is_none() => {
                    entry.problem = Some(code.to_string());
                    generation
                }
                _ => return,
            }
        };
        self.shared.emit_info(generation, &[id]);
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.close();
    }
}

/// 列完剩下的目录，然后读拍摄信息，直到换代。
fn read_loop(shared: &Shared, generation: u64, rest: Option<Walk>, cached: HashMap<String, Row>) {
    if let Some(mut walk) = rest {
        let mut summary = match shared.lock().as_ref() {
            Some(l) if l.generation == generation => l.summary.clone(),
            _ => return,
        };
        loop {
            let mut files = Vec::new();
            walk.run(
                &mut summary,
                Instant::now() + shared.options.list_budget,
                &mut files,
                || !shared.is_current(generation),
            );
            let complete = walk.pending.is_empty();
            let (prefix, folder) = match shared.lock().as_ref() {
                Some(l) if l.generation == generation => (l.prefix.clone(), l.folder.clone()),
                _ => return,
            };
            shared.dress(&mut files, &folder, &prefix, &cached);
            files.sort_by_cached_key(Entry::sort_key);
            // 「列完了」之后监视线程就会开始处理变化：它的事件要排在这一批后面。
            let _order = shared.event_order();
            {
                let mut slot = shared.lock();
                let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                    return;
                };
                for entry in &files {
                    live.insert(entry.clone());
                }
                live.summary = summary.clone();
                live.complete = complete;
            }
            (shared.on_event)(BrowseEvent::Added {
                generation,
                entries: files,
                complete,
                summary: summary.clone(),
            });
            if complete {
                break;
            }
        }
    }
    drop(cached);

    let mut changed: Vec<u64> = Vec::new();
    let mut rows: Vec<Row> = Vec::new();
    let mut last = Instant::now();
    loop {
        let next = {
            let mut slot = shared.lock();
            match slot.as_mut() {
                Some(l) if l.generation == generation => l.next_unread(),
                _ => break,
            }
        };
        if let Some((id, path, sidecars)) = &next {
            let (summary, problem, complete) = read_summary(path, sidecars);
            let mut slot = shared.lock();
            let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                break;
            };
            let prefix = live.prefix.clone();
            let folder = live.folder.clone();
            // 读的这一会儿 `.xmp` 又变了的话，这次的结果过时了，队里还有下一次。
            if let Some(entry) = live.by_id(*id)
                && entry.sidecars == *sidecars
            {
                entry.info = Some(summary.clone());
                shared.overlay(&folder, entry);
                entry.stale = false;
                if entry.problem.is_none() {
                    entry.problem = problem.map(str::to_string);
                }
                // 读不出来（可能是盘刚断开）的不存。
                if complete && problem != Some(super::problem::UNREADABLE) {
                    rows.push(Row {
                        key: format!("{prefix}{}", entry.rel.to_lowercase().replace('/', "\\")),
                        size: entry.size,
                        mtime_ns: entry.mtime_ns,
                        summary,
                        problem: problem.map(str::to_string),
                    });
                }
                changed.push(*id);
            }
        }
        if !changed.is_empty()
            && (next.is_none() || changed.len() >= INFO_BATCH || last.elapsed() >= INFO_INTERVAL)
        {
            shared.catalog.save(&rows);
            rows.clear();
            if !shared.emit_info(generation, &std::mem::take(&mut changed)) {
                break;
            }
            last = Instant::now();
        }
        if next.is_none() {
            let slot = shared.lock();
            match slot.as_ref() {
                Some(l) if l.generation == generation => {
                    if l.queue.is_empty() && l.wanted.is_empty() {
                        drop(shared.work.wait(slot).unwrap_or_else(|p| p.into_inner()));
                    }
                }
                _ => break,
            }
        }
    }
    shared.catalog.save(&rows);
}

/// 比较路径用：小写、反斜杠、去掉结尾的分隔符。
fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().to_lowercase().replace('/', "\\");
    text.trim_end_matches('\\').to_string()
}

fn within(path: &str, dir: &str) -> bool {
    path.len() > dir.len() && path.starts_with(dir) && path.as_bytes()[dir.len()] == b'\\'
}

#[derive(Default)]
struct Batch {
    paths: Vec<PathBuf>,
    /// 其中可能让目录结构变化的（新建、删除、改名）。
    structural: Vec<PathBuf>,
    rescan: bool,
}

impl Batch {
    fn add(&mut self, result: notify::Result<notify::Event>) {
        match result {
            Ok(event) => {
                if event.need_rescan() {
                    self.rescan = true;
                }
                match event.kind {
                    EventKind::Access(_) => return,
                    EventKind::Create(_)
                    | EventKind::Remove(_)
                    | EventKind::Modify(ModifyKind::Name(_)) => {
                        self.structural.extend(event.paths.iter().cloned());
                    }
                    _ => {}
                }
                self.paths.extend(event.paths);
            }
            Err(e) => {
                tracing::debug!("watch error: {e}");
                self.rescan = true;
            }
        }
    }
}

fn watch_loop(
    shared: &Shared,
    generation: u64,
    watch_root: &Path,
    rx: &Receiver<notify::Result<notify::Event>>,
) {
    let options = shared.options;
    while let Ok(first) = rx.recv() {
        let mut batch = Batch::default();
        batch.add(first);
        let started = Instant::now();
        while started.elapsed() < options.max_delay {
            match rx.recv_timeout(options.quiet) {
                Ok(next) => batch.add(next),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        // 后台还在列目录时等它列完，不然会把没列到的当成新增。
        let (folder, include_sub) = loop {
            match shared.lock().as_ref() {
                Some(l) if l.generation == generation => {
                    if l.complete {
                        break (l.folder.clone(), l.include_sub);
                    }
                }
                _ => return,
            }
            thread::sleep(Duration::from_millis(20));
        };

        let mut dirs: Vec<PathBuf> = batch
            .structural
            .iter()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        if batch.rescan {
            dirs.push(watch_root.to_path_buf());
        }
        dirs.sort();
        dirs.dedup();
        if !dirs.is_empty() {
            (shared.on_event)(BrowseEvent::Tree { dirs });
        }

        let open = plain(&folder);
        let affected = batch.rescan
            || batch.paths.iter().any(|p| {
                let p = plain(p);
                // 打开的文件夹本身或它的上级变了，或里面的内容变了。
                p == open
                    || within(&open, &p)
                    || (within(&p, &open) && (include_sub || !p[open.len() + 1..].contains('\\')))
            });
        // 只有子文件夹里的内容变了而没有勾「包含子文件夹」时，列表不受影响。
        if affected && !refresh(shared, generation, &folder, include_sub) {
            return;
        }
    }
}

/// 重新列一遍并和现在的列表比较。返回 `false` 表示这一代该结束了。
fn refresh(shared: &Shared, generation: u64, folder: &Path, include_sub: bool) -> bool {
    let rewrites = match shared.lock().as_ref() {
        Some(l) if l.generation == generation => l.rewrites,
        _ => return false,
    };
    let (files, summary) = match Walk::all(folder, include_sub) {
        Ok(v) => v,
        Err(_) if !folder.is_dir() => {
            if shared.is_current(generation) {
                (shared.on_event)(BrowseEvent::Gone { generation });
            }
            return false;
        }
        Err(e) => {
            tracing::debug!("relist failed: {}: {e}", folder.display());
            return true;
        }
    };
    let prefix = match shared.lock().as_ref() {
        Some(l) if l.generation == generation => l.prefix.clone(),
        _ => return false,
    };
    let (mut added, mut updated) = (Vec::new(), Vec::new());
    let mut sidecar_only = Vec::new();
    // 只改了大小写的：界面按区分大小写的路径认文件，要报成「旧的删掉、新的加上」。
    let mut recased = Vec::new();
    let removed = {
        let slot = shared.lock();
        let Some(live) = slot.as_ref().filter(|l| l.generation == generation) else {
            return false;
        };
        let mut left: HashMap<&str, &Entry> =
            live.entries.iter().map(|(k, e)| (k.as_str(), e)).collect();
        for file in files {
            match left.remove(file.rel.to_lowercase().as_str()) {
                None => added.push(file),
                Some(old) if old.rel != file.rel => {
                    recased.push(old.rel.clone());
                    added.push(file);
                }
                Some(old) if !old.same_on_disk(&file) => {
                    updated.push(file);
                }
                Some(old) if old.sidecars != file.sidecars => {
                    sidecar_only.push((file.rel.to_lowercase(), file.sidecars));
                }
                Some(_) => {}
            }
        }
        left.values()
            .map(|e| e.rel.clone())
            .chain(recased)
            .collect::<Vec<_>>()
    };
    let none = HashMap::new();
    shared.dress(&mut added, folder, &prefix, &none);
    shared.dress(&mut updated, folder, &prefix, &none);
    // 从改列表到事件发出去整个拿着发事件锁。
    let order = shared.event_order();
    // 列目录的这会儿本软件开始或做完了一次改写：这份结果可能是改到一半的样子，重列。
    if shared
        .lock()
        .as_ref()
        .is_some_and(|l| l.generation == generation && l.rewrites != rewrites)
    {
        drop(order);
        return refresh(shared, generation, folder, include_sub);
    }
    let _order = order;
    let mut removed = removed;
    let summary_changed = {
        let mut slot = shared.lock();
        let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
            return false;
        };
        let busy = |rel: &str| live.rewriting.contains_key(&rel.to_lowercase());
        added.retain(|e| !busy(&e.rel));
        updated.retain(|e| !busy(&e.rel));
        removed.retain(|rel| !busy(rel));
        sidecar_only.retain(|(key, _)| !live.rewriting.contains_key(key));
        for (key, sidecars) in sidecar_only {
            // 内容没变，沿用原来的号和已读到的信息；`.xmp` 里的标记要重读。
            let Some(mut next) = live.entries.get(&key).cloned() else {
                continue;
            };
            next.sidecars = sidecars;
            next.stale = next
                .info
                .as_ref()
                .is_some_and(|i| i.sidecar_stamp != sidecar_stamp(next.kind, &next.sidecars));
            updated.push(next);
        }
        for rel in &removed {
            if let Some(old) = live.entries.remove(&rel.to_lowercase()) {
                live.ids.remove(&old.id);
            }
        }
        for entry in added.iter().chain(&updated) {
            live.insert(entry.clone());
        }
        let changed = live.summary != summary;
        live.summary = summary.clone();
        changed
    };
    shared.work.notify_all();
    if !added.is_empty() || !updated.is_empty() || !removed.is_empty() || summary_changed {
        (shared.on_event)(BrowseEvent::Changed {
            generation,
            added,
            updated,
            removed,
            summary,
        });
    }
    true
}
