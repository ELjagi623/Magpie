//! P4 性能（R4 指标，Q9 建议值）：10 万个文件的历史库 + 2000 个文件的卡。慢测，默认忽略：
//! `cargo test -p cardcopy-core --release --test r4_perf -- --ignored --nocapture`。
//!
//! 素材在 `CARDCOPY_FIXTURES` 下：`lib100k`（`cardcopy dev make-library`）和 `card2000`
//! （`cardcopy dev make-card --files 2000`）。对两者只读。刚生成完的素材大多还在系统
//! 缓存里，冷盘上的首次准备会更慢。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use cardcopy_core::card::virtual_card;
use cardcopy_core::classify::{Category, Classification, ClassifyInput, classify};
use cardcopy_core::config::Config;
use cardcopy_core::grouping::analyze_files;
use cardcopy_core::library::{IndexOptions, IndexService, IndexState};
use cardcopy_core::plan::scan_for_copy;
use cardcopy_core::records::RecordCache;
use cardcopy_core::scan::ScanRules;
use cardcopy_platform::{Platform, peak_memory_bytes};

const LIBRARY_FILES: u64 = 100_000;
const CARD_FILES: usize = 2000;
const LIMIT: Duration = Duration::from_secs(10);
const WAIT: Duration = Duration::from_secs(900);
/// 每个候选最多读：快速指纹两段 + 解析拍摄信息的上限。
const PER_CANDIDATE: u64 = 128 * 1024 + cardcopy_core::media::READ_BUDGET;

fn fixtures() -> PathBuf {
    let Some(dir) = std::env::var_os("CARDCOPY_FIXTURES").map(PathBuf::from) else {
        panic!("SKIP：没有设置 CARDCOPY_FIXTURES");
    };
    for need in ["lib100k", "card2000/DCIM"] {
        assert!(
            dir.join(need).is_dir(),
            "SKIP：缺少性能素材 {need}（cardcopy dev make-library / make-card --files 2000）"
        );
    }
    dir
}

fn start(
    data: &Path,
    root: &Path,
    platform: &Arc<dyn Platform>,
    hold: Option<usize>,
) -> IndexService {
    IndexService::start(
        data,
        root,
        Arc::clone(platform),
        IndexOptions {
            hold_after_dirs: hold,
            ..Default::default()
        },
        |_| {},
    )
}

/// 插卡到分类结果：识别、扫描、读拍摄信息和指纹、分类。
fn insert_card(
    card_dir: &Path,
    data: &Path,
    index: &IndexService,
    records: &RecordCache,
    platform: &Arc<dyn Platform>,
) -> (Duration, Duration, Classification) {
    let cfg = Config::default();
    let started = Instant::now();
    let card = virtual_card(card_dir, &cfg).unwrap();
    let scan = scan_for_copy(&card, &ScanRules::from_config(&cfg), platform.as_ref()).unwrap();
    let cancel = AtomicBool::new(false);
    let files = analyze_files(&card, &scan, platform.as_ref(), &mut |_, _| {}, &cancel).unwrap();
    assert_eq!(files.len(), CARD_FILES);
    let analyzed = started.elapsed();
    let result = classify(&ClassifyInput {
        card: &card,
        files: &files,
        index: Some(index),
        data_dir: data,
        records,
        platform: platform.as_ref(),
        cancel: &cancel,
    })
    .unwrap();
    (started.elapsed(), analyzed, result)
}

#[test]
#[ignore = "需要 CARDCOPY_FIXTURES"]
fn hundred_thousand_file_library() {
    let fixtures = fixtures();
    let library = fixtures.join("lib100k");
    let card = fixtures.join("card2000");
    let platform: Arc<dyn Platform> = Arc::from(cardcopy_platform::system());

    // ---- 首次准备：中途取消，重启后接着做 ----
    let interrupted = tempfile::tempdir().unwrap();
    let index = start(interrupted.path(), &library, &platform, Some(60));
    // 根目录加 59 个项目文件夹。
    assert!(
        index.wait_for(WAIT, |s| s.files >= 29_000),
        "{:?}",
        index.status()
    );
    index.cancel();
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Cancelled));
    let done = index.status().files;
    drop(index);
    let index = start(interrupted.path(), &library, &platform, Some(0));
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Preparing));
    let resumed = index.status();
    assert_eq!(resumed.files, done, "重启后已处理数不归零：{resumed:?}");
    assert!(done > 0 && done < LIBRARY_FILES);
    index.release();
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert_eq!(index.status().files, LIBRARY_FILES);
    println!(
        "取消时已处理 {done} 个文件，重启后从 {} 接着做到 {LIBRARY_FILES}",
        resumed.files
    );
    drop(index);

    // ---- 首次准备耗时与内存 ----
    let data = tempfile::tempdir().unwrap();
    let memory_before = peak_memory_bytes();
    let started = Instant::now();
    let index = start(data.path(), &library, &platform, None);
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Ready));
    let prepare = started.elapsed();
    assert_eq!(index.status().files, LIBRARY_FILES);
    let mb = |b: Option<u64>| b.map_or(0, |b| b / (1024 * 1024));
    println!(
        "首次准备（{LIBRARY_FILES} 个文件）：{prepare:.1?}；进程峰值内存 {} MB（开始前峰值 {} MB）",
        mb(peak_memory_bytes()),
        mb(memory_before)
    );
    drop(index);

    // ---- 重启对账 ----
    let started = Instant::now();
    let index = start(data.path(), &library, &platform, None);
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Ready));
    println!("已准备过的库重启对账：{:.1?}", started.elapsed());
    assert!(index.wait_settled(WAIT));

    // ---- 插卡到分类结果 ----
    let records = RecordCache::default();
    let mut times = Vec::new();
    let mut results = Vec::new();
    for round in 1..=3 {
        let (total, analyzed, c) = insert_card(&card, data.path(), &index, &records, &platform);
        println!(
            "第 {round} 次插卡：{total:.2?}（其中读卡 {analyzed:.2?}，对比 {:.2?}）；候选 {}，读本地 {} 个 {} 字节，缓存 {}",
            c.stats.elapsed,
            c.stats.candidates,
            c.stats.files_read,
            c.stats.bytes_read,
            c.stats.cache_hits
        );
        assert!(c.complete(), "{:?}", c.incomplete);
        assert_eq!(c.total(Category::SuspectUnverified).0, 1000);
        assert_eq!(c.total(Category::New).0, CARD_FILES - 1000);
        assert!(c.stats.candidates > 0);
        assert!(c.stats.bytes_read <= c.stats.candidates as u64 * PER_CANDIDATE);
        times.push(total);
        results.push(c);
    }
    assert!(results[0].stats.bytes_read > 0);
    assert!(
        results[1].stats.bytes_read <= results[1].stats.candidates as u64 * PER_CANDIDATE,
        "第二次插卡读取量超过上限"
    );
    assert_eq!(results[1].stats.bytes_read, 0, "没有变化的候选不用重读");
    assert!(
        times[0] <= LIMIT,
        "第一次插卡（指纹没有缓存）{:?}",
        times[0]
    );
    let mut sorted = times.clone();
    sorted.sort();
    println!(
        "插卡到分类结果中位数：{:.2?}（上限 {LIMIT:?}）；三次插卡后进程峰值内存 {} MB",
        sorted[1],
        mb(peak_memory_bytes())
    );
    assert!(sorted[1] <= LIMIT, "{times:?}");
}
