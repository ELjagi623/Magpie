//! 全屏预览图片的后台调度（第二轮 P8）。
//!
//! 界面先用 [`ViewerService::set_focus`] 说明现在要看哪几张（第一张是正在看的，后面是
//! 预取的前后几张，按重要性排），再用图片请求来取。生成按这个顺序做。
//!
//! 屏幕档预览写进缩略图那个有上限的磁盘缓存（键里带屏幕长边和同名 JPEG 的大小、时间）。
//! 100% 图不写磁盘，内存里只留最近的 [`FULL_KEPT`] 张。
//!
//! # 不变量
//!
//! - 每个请求的回调**恰好调用一次**；回调在锁外调用。
//! - 换了关注范围时，范围外、还没开始做的请求回「已取消」。
//! - [`ViewerService::cancel_all`] 之后之前的请求一律回「已取消」，内存里的 100% 图丢掉；
//!   [`ViewerService::wait_idle`] 返回 `true` 时没有线程还开着源文件。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_platform::Platform;

use super::{FullImage, full_image, screen_image};
use crate::thumbs::ThumbError;
use crate::thumbs::cache::{self, ThumbCache};
use crate::thumbs::service::ThumbSource;

/// 内存里保留的 100% 图张数。
pub const FULL_KEPT: usize = 2;
const WORKERS: usize = 3;

/// 要看的一个文件。
#[derive(Debug, Clone, PartialEq)]
pub struct ViewSource {
    pub file: ThumbSource,
    /// 同目录、同主文件名的 JPEG（只对 RAW 有）。
    pub pair: Option<ThumbSource>,
}

impl ViewSource {
    /// 屏幕档预览在缓存里的键。
    pub fn screen_key(&self, edge: u32) -> String {
        let mut path = self.file.path_key.clone();
        if let Some(pair) = &self.pair {
            path.push_str(&format!("|{}:{}", pair.size, pair.mtime_ns));
        }
        cache::screen_key(&path, self.file.size, self.file.mtime_ns, edge)
    }

    fn full_key(&self) -> (u64, u64) {
        (self.file.id, self.pair.as_ref().map_or(0, |p| p.id))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Want {
    /// 适应屏幕：长边不超过给定像素。
    Screen(u32),
    /// 100%。
    Full,
}

#[derive(Debug, Clone)]
pub enum ViewReply {
    Screen(Arc<Vec<u8>>),
    Full(Arc<FullImage>),
    Failed(ThumbError),
    Cancelled,
}

pub type ViewCallback = Box<dyn FnOnce(ViewReply) + Send>;

type Key = (u64, Want);

struct Job {
    source: ViewSource,
    waiters: Vec<ViewCallback>,
    /// 越大越新。
    seq: u64,
}

#[derive(Default)]
struct Queue {
    pending: HashMap<Key, Job>,
    active: HashMap<Key, Vec<ViewCallback>>,
    /// 现在关注的文件号 → 在列表里的位次（0 是正在看的）。
    focus: HashMap<u64, usize>,
    full: VecDeque<((u64, u64), Arc<FullImage>)>,
    epoch: u64,
    next_seq: u64,
    stop: bool,
}

impl Queue {
    /// 下一个要做的：正在看的最先（它的 100% 排在屏幕档之后），然后按位次；不在关注范围里
    /// 的最后，其中后要的先做。
    fn pick(&self) -> Option<Key> {
        self.pending
            .iter()
            .min_by_key(|((id, want), job)| {
                let rank = self.focus.get(id).copied().unwrap_or(usize::MAX);
                (rank, matches!(want, Want::Full), u64::MAX - job.seq)
            })
            .map(|(key, _)| *key)
    }

    fn add(&mut self, source: ViewSource, want: Want, waiter: Option<ViewCallback>) {
        let key = (source.file.id, want);
        if let Some(waiters) = self.active.get_mut(&key) {
            waiters.extend(waiter);
            return;
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        let job = self.pending.entry(key).or_insert(Job {
            source,
            waiters: Vec::new(),
            seq,
        });
        job.seq = seq;
        job.waiters.extend(waiter);
    }

    fn full_of(&self, key: (u64, u64)) -> Option<Arc<FullImage>> {
        self.full
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, image)| Arc::clone(image))
    }

    fn keep_full(&mut self, key: (u64, u64), image: Arc<FullImage>) {
        self.full.retain(|(k, _)| *k != key);
        self.full.push_back((key, image));
        while self.full.len() > FULL_KEPT {
            self.full.pop_front();
        }
    }
}

struct Shared {
    cache: Arc<ThumbCache>,
    platform: Arc<dyn Platform>,
    queue: Mutex<Queue>,
    work: Condvar,
    idle: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn run(&self) {
        let mut queue = self.lock();
        loop {
            if queue.stop {
                return;
            }
            let Some(key) = queue.pick() else {
                queue = self.work.wait(queue).unwrap_or_else(|p| p.into_inner());
                continue;
            };
            let Some(job) = queue.pending.remove(&key) else {
                continue;
            };
            queue.active.insert(key, job.waiters);
            let epoch = queue.epoch;
            drop(queue);
            let reply = self.produce(&job.source, key.1);
            queue = self.lock();
            let waiters = queue.active.remove(&key).unwrap_or_default();
            if let ViewReply::Full(image) = &reply
                && queue.epoch == epoch
            {
                queue.keep_full(job.source.full_key(), Arc::clone(image));
            }
            self.idle.notify_all();
            drop(queue);
            for done in waiters {
                done(reply.clone());
            }
            queue = self.lock();
        }
    }

    fn produce(&self, source: &ViewSource, want: Want) -> ViewReply {
        let pair = source.pair.as_ref().map(|p| p.path.as_path());
        let file = &source.file;
        match want {
            Want::Screen(edge) => {
                let key = source.screen_key(edge);
                if let Some(data) = self.cache.get(&key) {
                    return ViewReply::Screen(Arc::new(data));
                }
                match screen_image(&file.path, file.kind, pair, self.platform.as_ref(), edge) {
                    Ok(data) => {
                        if let Err(e) = self.cache.put(&key, &data) {
                            tracing::warn!("preview cache write failed: {e}");
                        }
                        ViewReply::Screen(Arc::new(data))
                    }
                    Err(e) => ViewReply::Failed(e),
                }
            }
            Want::Full => match full_image(&file.path, file.kind, pair, self.platform.as_ref()) {
                Ok(image) => ViewReply::Full(Arc::new(image)),
                Err(e) => ViewReply::Failed(e),
            },
        }
    }
}

pub struct ViewerService {
    shared: Arc<Shared>,
}

impl ViewerService {
    pub fn new(cache: Arc<ThumbCache>, platform: Arc<dyn Platform>) -> ViewerService {
        let shared = Arc::new(Shared {
            cache,
            platform,
            queue: Mutex::new(Queue::default()),
            work: Condvar::new(),
            idle: Condvar::new(),
        });
        for i in 0..WORKERS {
            let s = Arc::clone(&shared);
            let _ = thread::Builder::new()
                .name(format!("viewer-{i}"))
                .spawn(move || s.run());
        }
        ViewerService { shared }
    }

    /// 现在要看的文件，按重要性排（第一个是正在看的）。没缓存的屏幕档马上开始生成。
    pub fn set_focus(&self, sources: &[ViewSource], edge: u32) {
        // 查缓存要访问磁盘，在锁外做。
        let missing: Vec<&ViewSource> = sources
            .iter()
            .filter(|s| !self.shared.cache.contains(&s.screen_key(edge)))
            .collect();
        let mut stale = Vec::new();
        let mut queue = self.shared.lock();
        queue.focus = sources
            .iter()
            .enumerate()
            .map(|(i, s)| (s.file.id, i))
            .collect();
        let q = &mut *queue;
        q.pending.retain(|(id, _), job| {
            let keep = q.focus.contains_key(id);
            if !keep {
                stale.append(&mut job.waiters);
            }
            keep
        });
        for source in missing {
            queue.add(source.clone(), Want::Screen(edge), None);
        }
        drop(queue);
        self.shared.work.notify_all();
        for done in stale {
            done(ViewReply::Cancelled);
        }
    }

    /// 要一张图。
    pub fn request(&self, source: ViewSource, want: Want, done: ViewCallback) {
        match want {
            Want::Screen(edge) => {
                if let Some(data) = self.shared.cache.get(&source.screen_key(edge)) {
                    done(ViewReply::Screen(Arc::new(data)));
                    return;
                }
            }
            Want::Full => {
                let kept = self.shared.lock().full_of(source.full_key());
                if let Some(image) = kept {
                    done(ViewReply::Full(image));
                    return;
                }
            }
        }
        self.shared.lock().add(source, want, Some(done));
        self.shared.work.notify_all();
    }

    pub fn cancel_all(&self) {
        let waiters: Vec<ViewCallback> = {
            let mut queue = self.shared.lock();
            queue.epoch += 1;
            queue.focus.clear();
            queue.full.clear();
            let mut waiters: Vec<ViewCallback> =
                queue.pending.drain().flat_map(|(_, j)| j.waiters).collect();
            for list in queue.active.values_mut() {
                waiters.append(list);
            }
            waiters
        };
        for done in waiters {
            done(ViewReply::Cancelled);
        }
    }

    /// 等正在生成的做完。超时返回 `false`。
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut queue = self.shared.lock();
        while !queue.active.is_empty() {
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

    /// 还没做完的任务数。
    pub fn backlog(&self) -> usize {
        let queue = self.shared.lock();
        queue.pending.len() + queue.active.len()
    }
}

impl Drop for ViewerService {
    fn drop(&mut self) {
        self.cancel_all();
        self.shared.lock().stop = true;
        self.shared.work.notify_all();
    }
}
