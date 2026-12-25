//! 缩略图的后台调度：可见的优先，再预取前后几屏；换文件夹时取消没做完的请求。
//!
//! # 线程
//!
//! - **快车道**（2 个线程）：查缓存、取内嵌小图占位。这些很快，不能排在解码后面。
//! - **解码线程**（`min(4, 逻辑核数 / 2)` 个）：按优先级生成缩略图。拷贝 / 核实进行中
//!   用 [`ThumbService::set_throttled`] 限成 1 个，让出读盘和处理器。
//!
//! # 滚过去的请求
//!
//! 页面同时在途的缩略图请求数是有限的（和同一网站的连接数一样）。滚过去的请求如果还
//! 排着队等解码，就会占着名额，眼前格子的请求反而发不出来。所以收到新的可见范围时，
//! 已经不在可见和预取范围里、而且早于上一次上报的请求立即回「已取消」腾出名额（刚发的
//! 不动：请求可能比对应的可见范围上报先到）。快车道后来的先处理，同样是为了眼前优先。
//!
//! # 不变量
//!
//! - 每个请求的回调**恰好调用一次**（图片、失败原因或「已取消」）；回调在锁外调用。
//! - [`ThumbService::cancel_all`] 之后，之前的请求一律回「已取消」；
//!   [`ThumbService::wait_idle`] 返回 `true` 时没有线程还开着源文件（弹出 / 清卡前用）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_platform::Platform;

use super::cache::{self, ThumbCache};
use super::{Options, ThumbError, Tier};
use crate::media::MediaKind;

const FAST_THREADS: usize = 2;
const MAX_DECODERS: usize = 4;

/// 要做缩略图的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbSource {
    pub id: u64,
    pub path: PathBuf,
    /// 缓存键用的规范化绝对路径（小写）。
    pub path_key: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub kind: MediaKind,
}

impl ThumbSource {
    pub fn cache_key(&self, tier: Tier) -> String {
        cache::key(&self.path_key, self.size, self.mtime_ns, tier)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThumbReply {
    Image(Vec<u8>),
    Failed(ThumbError),
    Cancelled,
}

pub type Callback = Box<dyn FnOnce(ThumbReply) + Send>;
/// 一个文件生成失败（只对有人在等或在看的文件报一次）。
pub type OnFailed = Box<dyn Fn(u64, &ThumbError) + Send + Sync>;

enum Fast {
    Lookup(ThumbSource, Tier, Callback),
    Placeholder(ThumbSource, Callback),
}

impl Fast {
    fn id(&self) -> u64 {
        match self {
            Fast::Lookup(source, ..) | Fast::Placeholder(source, _) => source.id,
        }
    }

    fn cancel(self) {
        match self {
            Fast::Lookup(_, _, done) | Fast::Placeholder(_, done) => done(ThumbReply::Cancelled),
        }
    }
}

/// 一个在等结果的页面请求。
struct Waiter {
    tier: Tier,
    /// 发出时已经收到过几次可见范围。
    round: u64,
    done: Callback,
}

struct Job {
    source: ThumbSource,
    waiters: Vec<Waiter>,
    /// 最近一次被要的先后。
    seq: u64,
}

/// 把过时的请求从 `waiters` 里挪进 `out`。
fn take_stale(waiters: &mut Vec<Waiter>, round: u64, out: &mut Vec<Callback>) {
    let mut keep = Vec::with_capacity(waiters.len());
    for w in waiters.drain(..) {
        if w.round + 1 < round {
            out.push(w.done);
        } else {
            keep.push(w);
        }
    }
    *waiters = keep;
}

#[derive(Default)]
struct Queue {
    /// （发出时的 epoch、可见范围次数、任务）。从尾部取。
    fast: VecDeque<(u64, u64, Fast)>,
    /// [`ThumbService::set_wanted`] 的次数。
    round: u64,
    pending: HashMap<u64, Job>,
    /// 正在解码的文件和等它的请求。
    active: HashMap<u64, Vec<Waiter>>,
    /// 界面现在看得见的（值是从上到下的顺序）。
    visible: HashMap<u64, usize>,
    /// 前后几屏。
    prefetch: HashMap<u64, usize>,
    /// 生成过、肯定还会失败的（按缓存键）。
    failed: HashMap<String, ThumbError>,
    /// [`ThumbService::cancel_all`] 的次数。
    epoch: u64,
    next_seq: u64,
    fast_busy: usize,
    throttled: bool,
    stop: bool,
}

impl Queue {
    /// 下一个要解码的：看得见的 → 页面已经在等的（后要的先做）→ 预取的。
    fn pick(&self) -> Option<u64> {
        self.pending
            .iter()
            .min_by_key(|(id, job)| {
                if let Some(order) = self.visible.get(*id) {
                    (0, *order as u64)
                } else if !job.waiters.is_empty() {
                    (1, u64::MAX - job.seq)
                } else {
                    (2, self.prefetch.get(*id).map_or(job.seq, |o| *o as u64))
                }
            })
            .map(|(id, _)| *id)
    }

    /// 在现在的可见或预取范围里。
    fn wants(&self, id: u64) -> bool {
        self.visible.contains_key(&id) || self.prefetch.contains_key(&id)
    }

    fn add_job(&mut self, source: ThumbSource, waiter: Option<Waiter>) {
        if let Some(waiters) = self.active.get_mut(&source.id) {
            waiters.extend(waiter);
            return;
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        let job = self.pending.entry(source.id).or_insert(Job {
            source,
            waiters: Vec::new(),
            seq,
        });
        if waiter.is_some() {
            job.seq = seq;
        }
        job.waiters.extend(waiter);
    }
}

struct Shared {
    cache: Arc<ThumbCache>,
    platform: Arc<dyn Platform>,
    options: Options,
    queue: Mutex<Queue>,
    work: Condvar,
    idle: Condvar,
    on_failed: OnFailed,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn fast_loop(&self) {
        let mut queue = self.lock();
        loop {
            if queue.stop {
                return;
            }
            let Some((epoch, round, task)) = queue.fast.pop_back() else {
                queue = self.work.wait(queue).unwrap_or_else(|p| p.into_inner());
                continue;
            };
            queue.fast_busy += 1;
            drop(queue);
            self.run_fast(epoch, round, task);
            queue = self.lock();
            queue.fast_busy -= 1;
            self.idle.notify_all();
        }
    }

    fn run_fast(&self, epoch: u64, round: u64, task: Fast) {
        match task {
            Fast::Lookup(source, tier, done) => {
                let key = source.cache_key(tier);
                if let Some(data) = self.cache.get(&key) {
                    done(ThumbReply::Image(data));
                    return;
                }
                let mut queue = self.lock();
                if queue.epoch != epoch {
                    drop(queue);
                    done(ThumbReply::Cancelled);
                } else if let Some(e) = queue.failed.get(&key).cloned() {
                    drop(queue);
                    // 记得上次失败过：这次打开的列表里同样要标上原因。
                    (self.on_failed)(source.id, &e);
                    done(ThumbReply::Failed(e));
                } else if round + 1 < queue.round && !queue.wants(source.id) {
                    // 查缓存的这一会儿它已经滚过去了（查磁盘可能比上报慢）。
                    drop(queue);
                    done(ThumbReply::Cancelled);
                } else {
                    queue.add_job(source, Some(Waiter { tier, round, done }));
                    drop(queue);
                    self.work.notify_all();
                }
            }
            Fast::Placeholder(source, done) => {
                if self.lock().epoch != epoch {
                    done(ThumbReply::Cancelled);
                    return;
                }
                match super::placeholder(&source.path, source.kind) {
                    Some(data) => done(ThumbReply::Image(data)),
                    None => done(ThumbReply::Failed(ThumbError {
                        code: super::code::NO_PREVIEW,
                        detail: String::new(),
                    })),
                }
            }
        }
    }

    fn decode_loop(&self, index: usize) {
        let mut queue = self.lock();
        // 拷贝 / 核实进行中留下的那一个线程降到后台优先级（R16.5，第二轮 P11）。
        let mut background = false;
        loop {
            if queue.stop {
                return;
            }
            let allowed = index == 0 || !queue.throttled;
            let Some(id) = allowed.then(|| queue.pick()).flatten() else {
                queue = self.work.wait(queue).unwrap_or_else(|p| p.into_inner());
                continue;
            };
            let Some(job) = queue.pending.remove(&id) else {
                continue;
            };
            queue.active.insert(id, job.waiters);
            let epoch = queue.epoch;
            let throttled = queue.throttled;
            drop(queue);
            if throttled != background {
                cardcopy_platform::set_thread_background(throttled);
                background = throttled;
            }
            self.decode(&job.source, epoch);
            queue = self.lock();
            self.idle.notify_all();
        }
    }

    fn decode(&self, source: &ThumbSource, epoch: u64) {
        // 另一个请求可能刚生成过（两档一起生成）。
        let result = super::generate(
            &source.path,
            source.kind,
            self.platform.as_ref(),
            self.options,
        );
        if let Ok(set) = &result {
            for tier in [Tier::Small, Tier::Large] {
                if let Err(e) = self.cache.put(&source.cache_key(tier), set.tier(tier)) {
                    tracing::warn!("thumbnail cache write failed: {e}");
                    break;
                }
            }
        }
        let mut queue = self.lock();
        let waiters = queue.active.remove(&source.id).unwrap_or_default();
        let current = queue.epoch == epoch;
        if let Err(e) = &result
            && e.is_permanent()
        {
            for tier in [Tier::Small, Tier::Large] {
                queue.failed.insert(source.cache_key(tier), e.clone());
            }
        }
        drop(queue);
        match &result {
            Ok(set) => {
                for w in waiters {
                    (w.done)(ThumbReply::Image(set.tier(w.tier).to_vec()));
                }
            }
            Err(e) => {
                if current {
                    tracing::debug!(
                        "thumbnail failed: {}: {} {}",
                        source.path.display(),
                        e.code,
                        e.detail
                    );
                    (self.on_failed)(source.id, e);
                }
                for w in waiters {
                    (w.done)(ThumbReply::Failed(e.clone()));
                }
            }
        }
    }
}

pub struct ThumbService {
    shared: Arc<Shared>,
}

/// 解码线程数：`min(4, 逻辑核数 / 2)`，至少 1。
pub fn decoder_threads() -> usize {
    let cores = thread::available_parallelism().map_or(2, |n| n.get());
    (cores / 2).clamp(1, MAX_DECODERS)
}

impl ThumbService {
    pub fn new(
        cache: Arc<ThumbCache>,
        platform: Arc<dyn Platform>,
        options: Options,
        on_failed: OnFailed,
    ) -> ThumbService {
        let shared = Arc::new(Shared {
            cache,
            platform,
            options,
            queue: Mutex::new(Queue::default()),
            work: Condvar::new(),
            idle: Condvar::new(),
            on_failed,
        });
        for i in 0..FAST_THREADS {
            let s = Arc::clone(&shared);
            // 起不来的情况只在资源耗尽时出现，此时请求得不到回应但不影响其它功能。
            let _ = thread::Builder::new()
                .name(format!("thumb-fast-{i}"))
                .spawn(move || s.fast_loop());
        }
        for i in 0..decoder_threads() {
            let s = Arc::clone(&shared);
            let _ = thread::Builder::new()
                .name(format!("thumb-decode-{i}"))
                .spawn(move || s.decode_loop(i));
        }
        ThumbService { shared }
    }

    pub fn cache(&self) -> &Arc<ThumbCache> {
        &self.shared.cache
    }

    fn push_fast(&self, task: Fast) {
        let mut queue = self.shared.lock();
        let (epoch, round) = (queue.epoch, queue.round);
        queue.fast.push_back((epoch, round, task));
        drop(queue);
        self.shared.work.notify_all();
    }

    /// 要一张缩略图。缓存里有就很快回来，没有就排队生成。
    pub fn request(&self, source: ThumbSource, tier: Tier, done: Callback) {
        self.push_fast(Fast::Lookup(source, tier, done));
    }

    /// 要内嵌小图占位。
    pub fn placeholder(&self, source: ThumbSource, done: Callback) {
        self.push_fast(Fast::Placeholder(source, done));
    }

    /// 界面报告现在看得见的和接下来可能看到的。没缓存的都会生成，不等页面来要。
    pub fn set_wanted(&self, visible: &[ThumbSource], prefetch: &[ThumbSource]) {
        // 查缓存可能要访问磁盘，在锁外做。
        let missing: Vec<&ThumbSource> = visible
            .iter()
            .chain(prefetch)
            .filter(|s| matches!(s.kind, MediaKind::Jpeg | MediaKind::Raw | MediaKind::Video))
            .filter(|s| s.size > 0 && !self.shared.cache.contains(&s.cache_key(Tier::Small)))
            .collect();
        let order =
            |list: &[ThumbSource]| list.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
        let mut stale = Vec::new();
        let mut queue = self.shared.lock();
        queue.round += 1;
        let round = queue.round;
        queue.visible = order(visible);
        queue.prefetch = order(prefetch);
        for source in missing {
            if !queue.failed.contains_key(&source.cache_key(Tier::Small)) {
                queue.add_job(source.clone(), None);
            }
        }
        // 滚过去的：页面请求回「已取消」，没有人等的任务丢掉。
        let keep: HashSet<u64> = queue
            .visible
            .keys()
            .chain(queue.prefetch.keys())
            .copied()
            .collect();
        let q = &mut *queue;
        q.pending.retain(|id, job| {
            if keep.contains(id) {
                return true;
            }
            take_stale(&mut job.waiters, round, &mut stale);
            !job.waiters.is_empty()
        });
        for (id, waiters) in &mut q.active {
            if !keep.contains(id) {
                take_stale(waiters, round, &mut stale);
            }
        }
        let mut rest = VecDeque::with_capacity(q.fast.len());
        for (epoch, asked, task) in q.fast.drain(..) {
            if asked + 1 < round && !keep.contains(&task.id()) {
                let (Fast::Lookup(_, _, done) | Fast::Placeholder(_, done)) = task;
                stale.push(done);
            } else {
                rest.push_back((epoch, asked, task));
            }
        }
        q.fast = rest;
        drop(queue);
        self.shared.work.notify_all();
        for done in stale {
            done(ThumbReply::Cancelled);
        }
    }

    /// 取消全部没完成的请求（换文件夹、关闭时）。正在解码的做完后结果仍进缓存。
    pub fn cancel_all(&self) {
        let (fast, waiters) = {
            let mut queue = self.shared.lock();
            queue.epoch += 1;
            queue.visible.clear();
            queue.prefetch.clear();
            let fast: Vec<Fast> = queue.fast.drain(..).map(|(_, _, t)| t).collect();
            let mut waiters: Vec<Waiter> =
                queue.pending.drain().flat_map(|(_, j)| j.waiters).collect();
            for list in queue.active.values_mut() {
                waiters.append(list);
            }
            (fast, waiters)
        };
        for task in fast {
            task.cancel();
        }
        for w in waiters {
            (w.done)(ThumbReply::Cancelled);
        }
    }

    /// 等正在处理的任务结束。超时返回 `false`。
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut queue = self.shared.lock();
        while queue.fast_busy > 0 || !queue.active.is_empty() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            queue = self
                .shared
                .idle
                .wait_timeout(queue, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        true
    }

    /// 拷贝 / 核实进行中只留一个解码线程。
    pub fn set_throttled(&self, on: bool) {
        self.shared.lock().throttled = on;
        self.shared.work.notify_all();
    }

    /// 正在解码的文件数。
    pub fn decoding(&self) -> usize {
        self.shared.lock().active.len()
    }

    /// 还没做完的生成任务数。
    pub fn backlog(&self) -> usize {
        let queue = self.shared.lock();
        queue.pending.len() + queue.active.len() + queue.fast.len() + queue.fast_busy
    }
}

impl Drop for ThumbService {
    fn drop(&mut self) {
        self.cancel_all();
        self.shared.lock().stop = true;
        self.shared.work.notify_all();
    }
}
