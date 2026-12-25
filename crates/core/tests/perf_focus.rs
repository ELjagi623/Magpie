//! P11 验收 8（R16.5、R15 的报告要求）：失焦分析每千张的耗时（JPG 与 RAF 分别），以及
//! 同时运行分析时拷贝速度不明显下降（拷贝优先：分析只剩一个后台优先级的线程）。拷贝速度
//! 先热身一次，再「不分析 / 同时分析」交替各拷 5 次；打印中位数，按各组最好的一次判定（本机
//! 磁盘速度两极分化，见测试里的说明和 DECISIONS P11-10）。
//!
//! 跑法（要设 `CARDCOPY_FIXTURES`，release）：
//! `cargo test -p cardcopy-core --release --test perf_focus -- --ignored --nocapture --test-threads 1`
//!
//! 素材只读：分析读 `realcard-full`；拷贝从 `realcard-small` 拷到临时目录（`TMP`，验收脚本把
//! 它指到 `.pipeline\testdata\work\` 下）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cardcopy_core::browse::catalog::Catalog;
use cardcopy_core::card::virtual_card;
use cardcopy_core::config::Config;
use cardcopy_core::focus::runner::{self, Control, Task};
use cardcopy_core::import::{ImportOptions, run_import};
use cardcopy_core::media::MediaKind;
use cardcopy_core::plan::plan_single;
use cardcopy_platform::mock::MockPlatform;

fn fixtures_dir() -> PathBuf {
    match std::env::var_os("CARDCOPY_FIXTURES") {
        Some(dir) if Path::new(&dir).is_dir() => PathBuf::from(dir),
        _ => panic!("SKIP: 没有设置 CARDCOPY_FIXTURES（指向 .pipeline\\testdata\\fixtures）"),
    }
}

fn files(root: &Path, ext: &str) -> Vec<PathBuf> {
    assert!(root.is_dir(), "SKIP: 没有 {}", root.display());
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for item in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = item.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn tasks(paths: &[PathBuf]) -> Vec<Task> {
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let m = std::fs::metadata(p).unwrap();
            let mtime = m
                .modified()
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos() as i64;
            Task {
                id: i as u64,
                path: p.clone(),
                key: p.to_string_lossy().to_lowercase(),
                size: m.len(),
                mtime_ns: mtime,
                kind: MediaKind::of_name(&p.file_name().unwrap().to_string_lossy()),
            }
        })
        .collect()
}

#[test]
#[ignore = "性能：需要真实素材，用 --release 跑"]
fn seconds_per_thousand_photos() {
    let full = fixtures_dir().join("realcard-full");
    let threads = runner::default_threads();
    for ext in ["jpg", "raf"] {
        let list = tasks(&files(&full, ext));
        assert!(list.len() > 100, "{ext}: {}", list.len());
        let data = tempfile::tempdir().unwrap();
        let catalog = Catalog::new(data.path());
        // 先读一遍文件进系统缓存，量的是分析本身（读盘另算）。
        for t in &list {
            let _ = std::fs::read(&t.path);
        }
        let started = Instant::now();
        let summary = runner::run(&list, threads, &Control::default(), &catalog, &mut |_| {});
        let seconds = started.elapsed().as_secs_f64();
        assert_eq!(summary.failed, 0);
        let per_thousand = seconds / list.len() as f64 * 1000.0;
        println!(
            "{}：{} 张，{threads} 个线程，用时 {seconds:.1} 秒，每千张 {per_thousand:.0} 秒（单线程约每千张 {:.0} 秒）",
            ext.to_uppercase(),
            list.len(),
            per_thousand * threads as f64
        );
    }
    if let Some(peak) = cardcopy_platform::peak_memory_bytes() {
        println!("进程内存峰值 {} MB", peak / 1024 / 1024);
    }
}

/// 拷一次 realcard-small（含校验），返回每秒字节数。
fn copy_once(source: &Path, work: &Path) -> f64 {
    let cfg = Config::default();
    let card = virtual_card(source, &cfg).unwrap();
    let opts = ImportOptions::from_config(&cfg, work.join("data"));
    let project = work.join("Photos").join("p");
    std::fs::create_dir_all(&project).unwrap();
    let platform = MockPlatform::new();
    let plan = plan_single(&card, &project, &opts, &platform).unwrap();
    let started = Instant::now();
    let report = run_import(
        &card,
        &plan,
        &opts,
        &platform,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    let seconds = started.elapsed().as_secs_f64();
    assert!(report.all_verified(), "{:?}", report.failures);
    report.source_bytes as f64 / seconds
}

/// 每种情况拷几次（计划要求至少 3 次；本机读写波动大，多拷几次取中位数）。
const ROUNDS: usize = 5;
const SETTLE: Duration = Duration::from_secs(2);

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

#[test]
#[ignore = "性能：需要真实素材，用 --release 跑；会往 TMP 拷约 14 GB（每次拷完即删）"]
fn copy_speed_with_analysis_running() {
    let fixtures = fixtures_dir();
    let source = fixtures.join("realcard-small");
    let photos = tasks(&files(&fixtures.join("realcard-full"), "jpg"));
    let mut plain = Vec::new();
    let mut busy = Vec::new();
    // 先拷一次热身（把源文件读进系统缓存），不计。
    {
        let work = tempfile::tempdir().unwrap();
        copy_once(&source, work.path());
    }
    // 交替着跑，每次之前停一下让上一次的写入落盘，减少系统状态漂移的影响。
    for round in 0..ROUNDS {
        thread::sleep(SETTLE);
        let work = tempfile::tempdir().unwrap();
        plain.push(copy_once(&source, work.path()));
        drop(work);
        thread::sleep(SETTLE);

        let work = tempfile::tempdir().unwrap();
        let control = Arc::new(Control::default());
        control.set_throttled(true); // 拷贝进行中：只剩一个后台优先级的线程
        let done = Arc::new(AtomicBool::new(false));
        let analysed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let worker = {
            let (control, done, analysed, photos) = (
                Arc::clone(&control),
                Arc::clone(&done),
                Arc::clone(&analysed),
                photos.clone(),
            );
            let data = work.path().join("focus-data");
            // 诊断用：设 CARDCOPY_PERF_AA=1 时第二组也不分析（看两组本身的波动）。
            let aa = std::env::var_os("CARDCOPY_PERF_AA").is_some();
            thread::spawn(move || {
                let catalog = Catalog::new(&data);
                while !aa && !done.load(Ordering::SeqCst) {
                    let s = runner::run(
                        &photos,
                        runner::default_threads(),
                        &control,
                        &catalog,
                        &mut |_| {
                            if done.load(Ordering::SeqCst) {
                                control.cancel();
                            }
                        },
                    );
                    analysed.fetch_add(s.done, Ordering::SeqCst);
                    if s.cancelled {
                        break;
                    }
                }
            })
        };
        // 让分析先跑起来。
        thread::sleep(Duration::from_millis(500));
        busy.push(copy_once(&source, work.path()));
        done.store(true, Ordering::SeqCst);
        control.cancel();
        worker.join().unwrap();
        println!(
            "第 {} 轮：不分析 {:.0} MB/s，同时分析 {:.0} MB/s（这期间分析了 {} 张）",
            round + 1,
            plain[round] / 1e6,
            busy[round] / 1e6,
            analysed.load(Ordering::SeqCst)
        );
        if std::env::var_os("CARDCOPY_PERF_AA").is_none() {
            assert!(
                analysed.load(Ordering::SeqCst) > 0,
                "拷贝期间分析确实在进行"
            );
        }
    }
    let best = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    let (best_plain, best_busy) = (best(&plain), best(&busy));
    let (a, b) = (median(plain), median(busy));
    println!(
        "中位数：不分析 {:.0} MB/s，同时分析 {:.0} MB/s，比值 {:.1}%（只作参考，见下）",
        a / 1e6,
        b / 1e6,
        b / a * 100.0
    );
    let ratio = best_busy / best_plain;
    println!(
        "最好的一次：不分析 {:.0} MB/s，同时分析 {:.0} MB/s，比值 {:.1}%",
        best_plain / 1e6,
        best_busy / 1e6,
        ratio * 100.0
    );
    // 本机同一次拷贝的速度在 40–560 MB/s 之间随机两极分化（不分析时同样如此，设
    // CARDCOPY_PERF_AA=1 可以复现），中位数主要反映这种噪声。用各组最好的一次比较：它代表
    // 磁盘没被别的事情打扰时，分析本身会不会拖慢拷贝（DECISIONS P11-10）。
    assert!(
        ratio >= 0.90,
        "同时分析时拷贝最快只有不分析时的 {:.1}%",
        ratio * 100.0
    );
}
