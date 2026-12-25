//! P4 测试共用：一张带拍摄信息的虚拟卡、一个存储根目录、索引与分类。
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use cardcopy_core::card::{Card, virtual_card};
use cardcopy_core::classify::{Category, Classification, ClassifyInput, classify};
use cardcopy_core::config::Config;
use cardcopy_core::fixture::media::{ExifSpec, jpeg, put, put_fuji_pair};
use cardcopy_core::grouping::{AnalyzedFile, analyze_files};
use cardcopy_core::import::{ImportOptions, ImportReport, run_import};
use cardcopy_core::library::{IndexOptions, IndexService};
use cardcopy_core::plan::{plan_single, scan_for_copy};
use cardcopy_core::records::RecordCache;
use cardcopy_core::scan::{ScanRules, join_rel};
use cardcopy_platform::mock::MockPlatform;

pub const WAIT: Duration = Duration::from_secs(60);
pub const PADDING: usize = 90_000;

pub struct Env {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub cfg: Config,
    pub platform: Arc<MockPlatform>,
    pub records: RecordCache,
}

impl Env {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            // 这些测试看的是卡内目录结构下的位置。
            layout: cardcopy_core::config::Layout::PreserveStructure,
            ..Config::default()
        };
        let root = tmp.path().to_path_buf();
        cfg.default_root = Some(root.join("Photos"));
        fs::create_dir_all(root.join("card")).unwrap();
        fs::create_dir_all(root.join("Photos")).unwrap();
        Env {
            _tmp: tmp,
            root,
            cfg,
            platform: Arc::new(MockPlatform::new()),
            records: RecordCache::default(),
        }
    }

    /// 常用场景：`pairs` 对富士 JPG+RAF（拍摄时间各不相同）。
    pub fn with_card(pairs: u32) -> Self {
        let env = Self::new();
        for n in 1..=pairs {
            put_fuji_pair(&env.card_dir(), n, &spec(n), PADDING).unwrap();
        }
        env
    }

    pub fn card_dir(&self) -> PathBuf {
        self.root.join("card")
    }

    pub fn storage(&self) -> PathBuf {
        self.root.join("Photos")
    }

    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn card(&self) -> Card {
        virtual_card(&self.card_dir(), &self.cfg).unwrap()
    }

    pub fn analyze(&self) -> Vec<AnalyzedFile> {
        analyze(&self.card(), &self.cfg, &self.platform)
    }

    pub fn start_index(&self, options: IndexOptions) -> IndexService {
        IndexService::start(
            self.data(),
            self.storage(),
            self.platform.clone(),
            options,
            |_| {},
        )
    }

    /// 启动索引并等它准备好。
    pub fn index(&self) -> IndexService {
        self.index_with(IndexOptions::default())
    }

    pub fn index_with(&self, options: IndexOptions) -> IndexService {
        let index = self.start_index(options);
        assert!(
            index.wait_settled(WAIT),
            "索引没有准备好：{:?}",
            index.status()
        );
        index
    }

    pub fn classify(&self, index: &IndexService) -> Classification {
        self.classify_card(&self.card(), &self.analyze(), Some(index))
    }

    pub fn classify_card(
        &self,
        card: &Card,
        files: &[AnalyzedFile],
        index: Option<&IndexService>,
    ) -> Classification {
        classify(&ClassifyInput {
            card,
            files,
            index,
            data_dir: &self.data(),
            records: &self.records,
            platform: self.platform.as_ref(),
            cancel: &AtomicBool::new(false),
        })
        .unwrap()
    }

    /// 用本软件把整张卡拷进存储根目录下的 `project`（会写拷贝记录）。
    pub fn copy_into(&self, project: &str) -> ImportReport {
        let dir = join_rel(&self.storage(), project);
        fs::create_dir_all(&dir).unwrap();
        let opts = ImportOptions::from_config(&self.cfg, self.data());
        let card = self.card();
        let plan = plan_single(&card, &dir, &opts, self.platform.as_ref()).unwrap();
        let report = run_import(
            &card,
            &plan,
            &opts,
            self.platform.as_ref(),
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(report.all_verified());
        report
    }

    /// 在软件之外把卡上的一个文件复制到存储根目录里（保留修改时间）。
    pub fn manual_copy(&self, card_rel: &str, to: &str) -> PathBuf {
        let dest = join_rel(&self.storage(), to);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(join_rel(&self.card_dir(), card_rel), &dest).unwrap();
        dest
    }

    pub fn card_file(&self, rel: &str) -> PathBuf {
        join_rel(&self.card_dir(), rel)
    }

    pub fn local(&self, rel: &str) -> PathBuf {
        join_rel(&self.storage(), rel)
    }
}

/// 往卡上放 `pairs` 对照片，指定填充大小（大于 140 KB 的文件才能只改中间）。
pub fn put_pairs(env: &Env, pairs: u32, padding: usize) {
    for n in 1..=pairs {
        put_fuji_pair(&env.card_dir(), n, &spec(n), padding).unwrap();
    }
}

/// 第 n 张照片的拍摄信息。
pub fn spec(n: u32) -> ExifSpec {
    ExifSpec::fuji(&format!("2026:11:27 10:{:02}:{:02}", n / 60 % 60, n % 60))
}

pub fn pair_rels(n: u32) -> [String; 2] {
    ["JPG", "RAF"].map(|ext| format!("DCIM/104_FUJI/DSCF{n:04}.{ext}"))
}

pub fn analyze(card: &Card, cfg: &Config, platform: &MockPlatform) -> Vec<AnalyzedFile> {
    let scan = scan_for_copy(card, &ScanRules::from_config(cfg), platform).unwrap();
    analyze_files(
        card,
        &scan,
        platform,
        &mut |_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap()
}

/// 写一个带拍摄信息的 JPG，填充内容由 `fill` 决定（长度由 `padding` 决定）。
pub fn write_jpeg(path: &Path, spec: &ExifSpec, fill: u8, padding: usize) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut data = jpeg(spec);
    data.extend(std::iter::repeat_n(fill, padding));
    fs::write(path, data).unwrap();
}

pub fn put_file(card: &Path, rel: &str, content: &[u8], padding: usize) {
    put(card, rel, content, padding).unwrap();
}

/// 改掉文件结尾几个字节（大小不变），修改时间设为现在或保持原样。
pub fn rewrite_tail(path: &Path, keep_mtime: bool) {
    let original = fs::metadata(path).unwrap().modified().unwrap();
    let mut data = fs::read(path).unwrap();
    let n = data.len();
    for b in &mut data[n - 8..] {
        *b ^= 0x5A;
    }
    fs::write(path, data).unwrap();
    let time = if keep_mtime {
        original
    } else {
        SystemTime::now() + Duration::from_secs(5)
    };
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// 卡上相对路径 → 分类。
pub fn categories(c: &Classification) -> BTreeMap<String, Category> {
    c.files
        .iter()
        .map(|f| (f.rel.clone(), f.category))
        .collect()
}

/// 某一类的卡上相对路径。
pub fn rels_in(c: &Classification, category: Category) -> Vec<String> {
    c.of(category).map(|f| f.rel.clone()).collect()
}

pub fn assert_all(c: &Classification, category: Category) {
    for f in &c.files {
        assert_eq!(f.category, category, "{}（{}）", f.rel, f.reason);
    }
}

/// 目录树快照：每个文件和目录的相对路径、大小、修改时间、内容哈希。
pub fn tree(dir: &Path) -> BTreeMap<String, (u64, Option<SystemTime>, String)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(dir).unwrap().display().to_string();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                out.insert(format!("{rel}/"), (0, None, String::new()));
                stack.push(path);
            } else {
                let hash = blake3::hash(&fs::read(&path).unwrap()).to_hex().to_string();
                out.insert(rel, (meta.len(), meta.modified().ok(), hash));
            }
        }
    }
    out
}
