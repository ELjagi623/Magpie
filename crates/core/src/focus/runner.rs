//! 失焦分析的后台批量执行（R15.16、R16.5）。
//!
//! # 不变量
//!
//! - 只读文件；结果一批批存进缓存（[`Catalog::save_focus`]），**取消后已经分析完的照样
//!   留着**，下次只分析剩下的。
//! - 分析的这段时间里文件变了（大小或修改时间前后不一样）就不记这次的结果。
//! - [`Control::set_throttled`] 打开时（拷贝 / 核实进行中）只剩一个线程干活，并且降到
//!   后台优先级，让出读盘和处理器（R16.5）。
//! - 进度回调在调用 [`run`] 的线程上调用。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::{Outcome, analyze_file};
use crate::browse::catalog::{Catalog, FocusRow};
use crate::media::MediaKind;

/// 攒够这么多或隔这么久报一次进度。
const BATCH: usize = 24;
const INTERVAL: Duration = Duration::from_millis(250);
/// 减速时其余线程多久看一次能不能继续。
const NAP: Duration = Duration::from_millis(100);
const MAX_THREADS: usize = 4;

/// 要分析的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// 调用方用来认文件的号（选片列表里的号）。
    pub id: u64,
    pub path: PathBuf,
    /// 缓存键：规范化绝对路径（小写），和选片缓存同一写法。
    pub key: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub kind: MediaKind,
}

/// 取消和减速。
#[derive(Debug, Default)]
pub struct Control {
    cancelled: AtomicBool,
    throttled: AtomicBool,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn set_throttled(&self, on: bool) {
        self.throttled.store(on, Ordering::SeqCst);
    }

    pub fn is_throttled(&self) -> bool {
        self.throttled.load(Ordering::SeqCst)
    }
}

/// 一个文件分析完了。
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub id: u64,
    pub key: String,
    /// 分析时文件的大小和修改时间（结果按它们存）。
    pub size: u64,
    pub mtime_ns: i64,
    /// 分析结果；`None` 时看 `failure`。
    pub outcome: Option<Outcome>,
    /// 这次没分析成（读不了、分析时文件变了）的原因代码和细节。不记结果。
    pub failure: Option<(&'static str, String)>,
}

/// 一次进度报告。
pub struct Progress<'a> {
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    /// 预计还要多久（做完一个之后才有）。
    pub eta: Option<Duration>,
    /// 这一批刚分析完的。
    pub batch: &'a [Finished],
}

/// 整次的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    pub cancelled: bool,
    pub elapsed: Duration,
}

/// 本机上用几个线程分析。
pub fn default_threads() -> usize {
    thread::available_parallelism()
        .map_or(2, |n| n.get() / 2)
        .clamp(1, MAX_THREADS)
}

/// 文件现在的大小和修改时间（与选片列表同一写法）。
fn stamp(path: &Path) -> Option<(u64, i64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = match m.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(d)) => d.as_nanos() as i64,
        Ok(Err(e)) => -(e.duration().as_nanos() as i64),
        Err(_) => 0,
    };
    Some((m.len(), mtime))
}

pub const CHANGED: &str = "focus.error.changed";

fn analyze(task: &Task) -> Finished {
    let mut done = Finished {
        id: task.id,
        key: task.key.clone(),
        size: task.size,
        mtime_ns: task.mtime_ns,
        outcome: None,
        failure: None,
    };
    if stamp(&task.path) != Some((task.size, task.mtime_ns)) {
        done.failure = Some((CHANGED, task.path.display().to_string()));
        return done;
    }
    match analyze_file(&task.path, task.kind) {
        Ok(outcome) if stamp(&task.path) == Some((task.size, task.mtime_ns)) => {
            done.outcome = Some(outcome);
        }
        Ok(_) => done.failure = Some((CHANGED, task.path.display().to_string())),
        Err(e) => done.failure = Some(e),
    }
    done
}

fn worker(
    index: usize,
    tasks: &[Task],
    next: &AtomicUsize,
    control: &Control,
    tx: &mpsc::Sender<Finished>,
) {
    let mut background = false;
    loop {
        if control.is_cancelled() || next.load(Ordering::SeqCst) >= tasks.len() {
            break;
        }
        let throttled = control.is_throttled();
        if index > 0 && throttled {
            thread::sleep(NAP);
            continue;
        }
        if throttled != background {
            cardcopy_platform::set_thread_background(throttled);
            background = throttled;
        }
        let at = next.fetch_add(1, Ordering::SeqCst);
        let Some(task) = tasks.get(at) else {
            break;
        };
        if tx.send(analyze(task)).is_err() {
            break;
        }
    }
    if background {
        cardcopy_platform::set_thread_background(false);
    }
}

/// 分析这些文件，直到做完或取消。结果随时存进 `catalog`。
pub fn run(
    tasks: &[Task],
    threads: usize,
    control: &Control,
    catalog: &Catalog,
    on_progress: &mut dyn FnMut(Progress<'_>),
) -> Summary {
    let started = Instant::now();
    let total = tasks.len();
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<Finished>();
    let mut done = 0;
    let mut failed = 0;
    thread::scope(|scope| {
        for index in 0..threads.clamp(1, MAX_THREADS).min(total.max(1)) {
            let (tx, next) = (tx.clone(), &next);
            thread::Builder::new()
                .name(format!("focus-{index}"))
                .spawn_scoped(scope, move || worker(index, tasks, next, control, &tx))
                .expect("start focus worker");
        }
        drop(tx);
        let mut batch: Vec<Finished> = Vec::new();
        let mut last = Instant::now();
        let mut flush = |batch: &mut Vec<Finished>, done: usize, failed: usize| {
            let rows: Vec<FocusRow> = batch
                .iter()
                .filter_map(|f| {
                    Some(FocusRow {
                        key: f.key.clone(),
                        size: f.size,
                        mtime_ns: f.mtime_ns,
                        outcome: f.outcome.clone()?,
                    })
                })
                .collect();
            catalog.save_focus(&rows);
            let elapsed = started.elapsed();
            let eta = (done > 0).then(|| elapsed.mul_f64((total - done) as f64 / done as f64));
            on_progress(Progress {
                done,
                total,
                failed,
                eta,
                batch,
            });
            batch.clear();
        };
        loop {
            match rx.recv_timeout(INTERVAL) {
                Ok(finished) => {
                    done += 1;
                    if finished.failure.is_some() {
                        failed += 1;
                    }
                    batch.push(finished);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // 第一张做完马上报一次（有了预计剩余时间），之后攒一批或隔一会儿报一次。
            if !batch.is_empty()
                && (done == 1 || batch.len() >= BATCH || last.elapsed() >= INTERVAL)
            {
                flush(&mut batch, done, failed);
                last = Instant::now();
            }
        }
        if !batch.is_empty() {
            flush(&mut batch, done, failed);
        }
    });
    Summary {
        done,
        total,
        failed,
        cancelled: control.is_cancelled() && done < total,
        elapsed: started.elapsed(),
    }
}
