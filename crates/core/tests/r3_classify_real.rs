//! P4：真实素材（`CARDCOPY_FIXTURES` 下的 `realcard-full` 当素材卡，`campus-copy` 当手动
//! 导出的已有备份）。慢测，默认忽略：
//! `cargo test -p cardcopy-core --release --test r3_classify_real -- --ignored`。
//!
//! 对素材只读：索引库写在临时目录里。要删文件的用例先用硬链接做一份测试根（同一个卷，
//! 不占空间），只删链接，绝不改内容。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use cardcopy_core::card::{Card, virtual_card};
use cardcopy_core::classify::{Category, Classification, ClassifyInput, classify};
use cardcopy_core::config::Config;
use cardcopy_core::grouping::{AnalyzedFile, analyze_files};
use cardcopy_core::library::{IndexOptions, IndexService};
use cardcopy_core::plan::scan_for_copy;
use cardcopy_core::records::RecordCache;
use cardcopy_core::scan::{ScanRules, join_rel};
use cardcopy_platform::Platform;

const MEDIA: usize = 1137;
const REWRITTEN: usize = 108;
const WAIT: Duration = Duration::from_secs(120);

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

struct Run {
    data: tempfile::TempDir,
    platform: Arc<dyn Platform>,
    card: Card,
    files: Vec<AnalyzedFile>,
    records: RecordCache,
}

impl Run {
    fn new(fixtures: &Path) -> Run {
        let platform: Arc<dyn Platform> = Arc::from(cardcopy_platform::system());
        let cfg = Config::default();
        let card = virtual_card(&fixtures.join("realcard-full"), &cfg).unwrap();
        let scan = scan_for_copy(&card, &ScanRules::from_config(&cfg), platform.as_ref()).unwrap();
        let started = Instant::now();
        let files = analyze_files(
            &card,
            &scan,
            platform.as_ref(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        println!(
            "读卡分析：{} 个文件，{:.1?}",
            files.len(),
            started.elapsed()
        );
        assert_eq!(files.len(), MEDIA);
        Run {
            data: tempfile::tempdir().unwrap(),
            platform,
            card,
            files,
            records: RecordCache::default(),
        }
    }

    fn index(&self, root: &Path) -> IndexService {
        let index = IndexService::start(
            self.data.path(),
            root,
            Arc::clone(&self.platform),
            IndexOptions::default(),
            |_| {},
        );
        assert!(index.wait_settled(WAIT), "{:?}", index.status());
        index
    }

    fn classify(&self, index: &IndexService) -> Classification {
        let c = classify(&ClassifyInput {
            card: &self.card,
            files: &self.files,
            index: Some(index),
            data_dir: self.data.path(),
            records: &self.records,
            platform: self.platform.as_ref(),
            cancel: &AtomicBool::new(false),
        })
        .unwrap();
        println!(
            "分类：{}；核对候选 {}，读 {} 个 {} 字节，缓存 {}，用时 {:.1?}",
            Category::ALL
                .map(|x| format!("{} {}", x.code(), c.total(x).0))
                .join("，"),
            c.stats.candidates,
            c.stats.files_read,
            c.stats.bytes_read,
            c.stats.cache_hits,
            c.stats.elapsed
        );
        assert!(c.complete(), "{:?}", c.incomplete);
        c
    }
}

/// 目录下全部文件（相对路径 → 大小）。
fn files_under(dir: &Path) -> BTreeMap<String, u64> {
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
                out.insert(rel.to_string_lossy().replace('\\', "/"), meta.len());
            }
        }
    }
    out
}

#[test]
#[ignore = "需要 CARDCOPY_FIXTURES"]
fn manual_export() {
    let fixtures = fixtures();
    let run = Run::new(&fixtures);
    let root = fixtures.join("campus-copy");
    let index = run.index(&root);
    let c = run.classify(&index);

    assert_eq!(
        c.of(Category::New)
            .map(|f| f.rel.as_str())
            .collect::<Vec<_>>(),
        Vec::<&str>::new(),
        "没有一个素材被判为新素材"
    );
    assert_eq!(c.total(Category::Culled).0, 0);

    // 被改写过的那批：同名但大小与卡上原片不同。
    let local = files_under(&root);
    let by_name: BTreeMap<&str, u64> = local
        .iter()
        .map(|(rel, size)| (rel.rsplit('/').next().unwrap(), *size))
        .collect();
    let rewritten: BTreeSet<&str> = run
        .files
        .iter()
        .filter(|f| {
            let name = f.rel.rsplit('/').next().unwrap();
            by_name.get(name).is_some_and(|size| *size != f.size)
        })
        .map(|f| f.rel.as_str())
        .collect();
    assert_eq!(rewritten.len(), REWRITTEN);
    assert!(rewritten.iter().all(|r| r.ends_with(".JPG")));

    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    for f in &c.files {
        if rewritten.contains(f.rel.as_str()) {
            assert_eq!(f.category, Category::SuspectDiffers, "{}", f.rel);
        } else {
            assert!(
                matches!(f.category, Category::SuspectUnverified | Category::BackedUp),
                "{} → {:?}",
                f.rel,
                f.category
            );
        }
        assert!(!f.matches.is_empty(), "{} 没有给出匹配的本地文件", f.rel);
        for m in &f.matches {
            assert!(m.path.is_file(), "{}", m.path.display());
        }
        *folders
            .entry(f.matches[0].folder().to_string())
            .or_default() += 1;
    }
    println!("匹配到的本地文件夹：{folders:?}");
    println!(
        "改写过的 {} 张：全部为疑似（内容不一致）；其余 {} 个为疑似或已备份",
        rewritten.len(),
        MEDIA - rewritten.len()
    );
}

/// 用硬链接做一份测试根。
fn link_tree(from: &Path, to: &Path) {
    for rel in files_under(from).keys() {
        let dest = join_rel(to, rel);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::hard_link(join_rel(from, rel), dest).unwrap();
    }
}

/// 在测试根里挑 5 组 JPG+RAF 和 1 个 MOV 删掉，返回删掉的文件名。
fn delete_some(root: &Path) -> BTreeSet<String> {
    let all = files_under(root);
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
        fs::remove_file(join_rel(root, rel)).unwrap();
    }
    doomed
        .iter()
        .map(|rel| rel.rsplit('/').next().unwrap().to_string())
        .collect()
}

fn new_names(c: &Classification) -> BTreeSet<String> {
    c.of(Category::New)
        .map(|f| f.rel.rsplit('/').next().unwrap().to_string())
        .collect()
}

#[test]
#[ignore = "需要 CARDCOPY_FIXTURES"]
fn deleted_locally() {
    let fixtures = fixtures();
    let work = fixtures.parent().unwrap().join("work");
    fs::create_dir_all(&work).unwrap();
    let source = fixtures.join("campus-copy");
    let source_before = files_under(&source);

    for running in [true, false] {
        let run = Run::new(&fixtures);
        // 离开作用域时只删掉这里建的硬链接。
        let tmp = tempfile::Builder::new()
            .prefix("p4-deleted-")
            .tempdir_in(&work)
            .unwrap();
        let root = tmp.path().join("root");
        link_tree(&source, &root);
        let index = run.index(&root);
        assert_eq!(run.classify(&index).total(Category::New).0, 0);

        let (deleted, index) = if running {
            let deleted = delete_some(&root);
            assert!(index.wait_settled(WAIT));
            (deleted, index)
        } else {
            drop(index);
            let deleted = delete_some(&root);
            (deleted, run.index(&root))
        };
        let c = run.classify(&index);
        assert_eq!(
            new_names(&c),
            deleted,
            "运行中删除 = {running}：恰好删掉的文件是新素材"
        );
        println!(
            "{}删除 11 个文件后，新素材恰好是这 11 个：{}",
            if running { "运行中" } else { "关闭时" },
            deleted.into_iter().collect::<Vec<_>>().join(" ")
        );
        drop(index);
    }
    assert_eq!(files_under(&source), source_before, "原素材没有被改动");
}
