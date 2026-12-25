//! P5-1：真实素材上的「只拷新素材」。`realcard-full` 当素材卡（只读），用硬链接把
//! `campus-copy` 做成一份测试存储根，从里面删掉 11 个文件：只拷新素材恰好拷这 11 个，
//! 其余本地文件的内容和修改时间都不变。慢测，默认忽略：
//! `cargo test -p cardcopy-core --release --test r3_copy_new_real -- --ignored --nocapture`。
//!
//! `campus-copy` 本身不写入：新拷的文件进测试根里新建的项目文件夹，删掉的只是硬链接。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use cardcopy_core::card::virtual_card;
use cardcopy_core::classify::{Category, ClassifyInput, classify};
use cardcopy_core::config::Config;
use cardcopy_core::grouping::analyze_files;
use cardcopy_core::import::{ImportOptions, run_import};
use cardcopy_core::library::{IndexOptions, IndexService};
use cardcopy_core::plan::{Assign, scan_for_copy};
use cardcopy_core::records::RecordCache;
use cardcopy_core::scan::{ScanRules, join_rel};
use cardcopy_core::selection::{CopyScope, Selection};
use cardcopy_platform::Platform;

const MEDIA: usize = 1137;

fn fixtures() -> PathBuf {
    let Some(dir) = std::env::var_os("CARDCOPY_FIXTURES").map(PathBuf::from) else {
        panic!("SKIP：没有设置 CARDCOPY_FIXTURES（见 scripts\\make-fixtures.ps1）");
    };
    for need in ["realcard-full/DCIM", "campus-copy"] {
        assert!(
            dir.join(need).is_dir(),
            "SKIP：缺少测试素材 {need}，先运行 scripts\\make-fixtures.ps1"
        );
    }
    dir
}

fn files_under(dir: &Path) -> BTreeMap<String, (u64, SystemTime)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                let rel = entry.path().strip_prefix(dir).unwrap().to_path_buf();
                out.insert(
                    rel.to_string_lossy().replace('\\', "/"),
                    (meta.len(), meta.modified().unwrap()),
                );
            }
        }
    }
    out
}

fn hash_file(path: &Path) -> String {
    let mut file = fs::File::open(path).unwrap();
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            return hasher.finalize().to_hex().to_string();
        }
        hasher.update(&buf[..n]);
    }
}

/// 相对路径 → (大小, 修改时间, 内容哈希)。
fn snapshot(dir: &Path, rels: &[String]) -> BTreeMap<String, (u64, SystemTime, String)> {
    let next = AtomicUsize::new(0);
    let out = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while let Some(rel) = rels.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let path = join_rel(dir, rel);
                    let meta = fs::metadata(&path).unwrap();
                    let hash = hash_file(&path);
                    out.lock()
                        .unwrap()
                        .insert(rel.clone(), (meta.len(), meta.modified().unwrap(), hash));
                }
            });
        }
    });
    out.into_inner().unwrap()
}

fn base(rel: &str) -> String {
    rel.rsplit('/').next().unwrap().to_string()
}

#[test]
#[ignore = "需要 CARDCOPY_FIXTURES"]
fn copies_exactly_the_deleted_files() {
    let fixtures = fixtures();
    let source = fixtures.join("campus-copy");
    let source_before = files_under(&source);
    let card_before = files_under(&fixtures.join("realcard-full"));

    let work = fixtures.parent().unwrap().join("work");
    fs::create_dir_all(&work).unwrap();
    // 离开作用域时删掉这里建的硬链接和本次拷出的文件。
    let tmp = tempfile::Builder::new()
        .prefix("p5-new-only-")
        .tempdir_in(&work)
        .unwrap();
    let root = tmp.path().join("root");
    for rel in source_before.keys() {
        let dest = join_rel(&root, rel);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::hard_link(join_rel(&source, rel), dest).unwrap();
    }
    // 删 5 对 JPG+RAF 和 1 个视频（只删链接）。
    let all = files_under(&root);
    let mut doomed: Vec<String> = all
        .keys()
        .filter(|rel| rel.ends_with(".RAF"))
        .filter(|rel| all.contains_key(&rel.replace(".RAF", ".JPG")))
        .step_by(37)
        .take(5)
        .flat_map(|raf| [raf.clone(), raf.replace(".RAF", ".JPG")])
        .collect();
    doomed.push(
        all.keys()
            .find(|rel| rel.ends_with(".MOV"))
            .unwrap()
            .clone(),
    );
    assert_eq!(doomed.len(), 11);
    for rel in &doomed {
        fs::remove_file(join_rel(&root, rel)).unwrap();
    }
    let deleted: BTreeSet<String> = doomed.iter().map(|r| base(r)).collect();

    let kept: Vec<String> = files_under(&root).into_keys().collect();
    let started = Instant::now();
    let local_before = snapshot(&root, &kept);
    println!(
        "本地 {} 个文件取哈希用时 {:.1?}",
        kept.len(),
        started.elapsed()
    );

    let data = tempfile::tempdir().unwrap();
    let platform: Arc<dyn Platform> = Arc::from(cardcopy_platform::system());
    let cfg = Config {
        default_root: Some(root.clone()),
        ..Default::default()
    };
    let card = virtual_card(&fixtures.join("realcard-full"), &cfg).unwrap();
    let scan = scan_for_copy(&card, &ScanRules::from_config(&cfg), platform.as_ref()).unwrap();
    let never = AtomicBool::new(false);
    let files = analyze_files(&card, &scan, platform.as_ref(), &mut |_, _| {}, &never).unwrap();
    assert_eq!(files.len(), MEDIA);
    let index = IndexService::start(
        data.path(),
        &root,
        Arc::clone(&platform),
        IndexOptions::default(),
        |_| {},
    );
    assert!(index.wait_settled(Duration::from_secs(120)));
    let classes = classify(&ClassifyInput {
        card: &card,
        files: &files,
        index: Some(&index),
        data_dir: data.path(),
        records: &RecordCache::default(),
        platform: platform.as_ref(),
        cancel: &never,
    })
    .unwrap();
    assert!(classes.complete(), "{:?}", classes.incomplete);
    drop(index);
    println!(
        "分类：{}",
        Category::ALL
            .map(|c| format!("{} {}", c.code(), classes.total(c).0))
            .join("，")
    );

    let scope = CopyScope::NewOnly {
        include_suspect: false,
        include_culled: false,
        include_copied_before: false,
    };
    let selection = Selection::new(&classes, &files, scope);
    let opts = ImportOptions::from_config(&cfg, data.path());
    let scan = scan_for_copy(&card, &opts.rules, platform.as_ref()).unwrap();
    selection.require_any(&scan, &opts.unknown_policy).unwrap();
    let project = root.join("2026.12.1 - New only");
    fs::create_dir(&project).unwrap();
    let plan = scan
        .into_plan(vec![project.clone()], &opts, |f| {
            selection
                .excludes_source(f)
                .map_or(Assign::Target(0), Assign::OutOfScope)
        })
        .unwrap();
    let report = run_import(&card, &plan, &opts, platform.as_ref(), &mut |_| {}, &never).unwrap();
    assert!(report.all_verified(), "{:?}", report.failures);
    let copied: BTreeSet<String> = report.entries.iter().map(|e| base(&e.source)).collect();
    assert_eq!(copied, deleted, "恰好拷删掉的 11 个");
    assert_eq!(report.entries.len(), 11);
    assert_eq!(
        files_under(&project)
            .keys()
            .map(|r| base(r))
            .collect::<BTreeSet<_>>(),
        deleted
    );
    println!(
        "只拷新素材拷了 {} 个：{}",
        copied.len(),
        copied.into_iter().collect::<Vec<_>>().join(" ")
    );

    let local_after = snapshot(&root, &kept);
    assert_eq!(local_after, local_before, "其余本地文件内容和修改时间不变");
    println!("其余 {} 个本地文件的哈希和修改时间不变", kept.len());
    assert_eq!(
        files_under(&source),
        source_before,
        "campus-copy 没有被改动"
    );
    assert_eq!(files_under(&fixtures.join("realcard-full")), card_before);
}

/// 同一套真实素材上的完整核实（只读，不拷也不清）：手动导出的那份备份里，内容没被改过
/// 的 1029 个全部核实通过且两侧都读满；被改写过的 108 张不去核实、清卡判断里保留。
#[test]
#[ignore = "需要 CARDCOPY_FIXTURES"]
fn verifies_the_manual_export() {
    use cardcopy_core::clear::{
        ClearMode, ClearRequest, Hints, SessionBasis, UnconfirmedKind, evaluate,
        pending_verification,
    };
    use cardcopy_core::config::HashAlgorithm;

    let fixtures = fixtures();
    let root = fixtures.join("campus-copy");
    let source_before = files_under(&root);
    let data = tempfile::tempdir().unwrap();
    let platform: Arc<dyn Platform> = Arc::from(cardcopy_platform::system());
    let cfg = Config {
        default_root: Some(root.clone()),
        ..Default::default()
    };
    let card = virtual_card(&fixtures.join("realcard-full"), &cfg).unwrap();
    let rules = ScanRules::for_card(&card, &cfg);
    let scan = scan_for_copy(&card, &ScanRules::from_config(&cfg), platform.as_ref()).unwrap();
    let never = AtomicBool::new(false);
    let files = analyze_files(&card, &scan, platform.as_ref(), &mut |_, _| {}, &never).unwrap();
    let index = IndexService::start(
        data.path(),
        &root,
        Arc::clone(&platform),
        IndexOptions::default(),
        |_| {},
    );
    assert!(index.wait_settled(Duration::from_secs(120)));
    let classes = classify(&ClassifyInput {
        card: &card,
        files: &files,
        index: Some(&index),
        data_dir: data.path(),
        records: &RecordCache::default(),
        platform: platform.as_ref(),
        cancel: &never,
    })
    .unwrap();
    drop(index);
    let mut basis = SessionBasis::new(card.clone());
    let items = pending_verification(&basis, Some(&classes), &files, platform.as_ref(), false);
    assert_eq!(items.len(), MEDIA - 108);
    let expected_bytes: u64 = items.iter().map(|i| i.size).sum();
    let started = Instant::now();
    let v = cardcopy_core::verify_backup(
        &card,
        &items,
        HashAlgorithm::Blake3,
        platform.as_ref(),
        &never,
        &mut |_| {},
    )
    .unwrap();
    println!(
        "完整核实 {} 个：通过 {}，没通过 {}；卡 {} 字节、本地 {} 字节，用时 {:.1?}",
        items.len(),
        v.confirmed.len(),
        v.failed.len(),
        v.card_bytes_read,
        v.local_bytes_read,
        started.elapsed()
    );
    assert_eq!(v.confirmed.len(), items.len(), "{:?}", v.failed);
    assert_eq!(
        (v.card_bytes_read, v.local_bytes_read),
        (expected_bytes, expected_bytes)
    );
    basis.record_verification(&v, &rules);

    // 只做判断，不执行任何清除。
    let hints = Hints::new(&classes, &files);
    let started = Instant::now();
    let e = evaluate(
        &ClearRequest {
            basis: &basis,
            hints: &hints,
            current_rules: Some(&rules),
            mode: ClearMode::DeleteFiles,
            include_culled: false,
        },
        platform.as_ref(),
        &cfg,
    );
    println!("整卡判断用时 {:.1?}", started.elapsed());
    match e {
        Ok(e) => {
            assert_eq!(e.breakdown.verified.files, MEDIA - 108);
            assert_eq!(
                e.breakdown
                    .kept
                    .iter()
                    .map(|(k, c)| (*k, c.files))
                    .collect::<Vec<_>>(),
                [(UnconfirmedKind::SuspectDiffers, 108)]
            );
        }
        // 项目目录在系统盘上时护栏会先拒绝。
        Err(err) => panic!("{err}"),
    }
    assert_eq!(files_under(&root), source_before);
}
