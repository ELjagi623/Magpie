//! P3 测试共用：建虚拟卡、分析、按分组拷贝。时区一律显式传入，不依赖本机设置。
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use cardcopy_core::card::{Card, virtual_card};
use cardcopy_core::config::Config;
use cardcopy_core::grouping::{AnalyzedFile, GroupOp, Grouping, TimeSettings, analyze_files};
use cardcopy_core::import::{ImportOptions, ImportReport, run_import};
use cardcopy_core::plan::scan_for_copy;
use cardcopy_core::target::create_target;
use cardcopy_core::timeline::DisplayTz;
use cardcopy_platform::mock::MockPlatform;
use chrono::NaiveDate;

pub struct Env {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub cfg: Config,
    pub platform: MockPlatform,
}

impl Env {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let env = Env {
            root: tmp.path().to_path_buf(),
            _tmp: tmp,
            cfg: Config {
                // 这些测试看的是卡内目录结构下的位置。
                layout: cardcopy_core::config::Layout::PreserveStructure,
                ..Config::default()
            },
            platform: MockPlatform::new(),
        };
        fs::create_dir_all(env.card_dir()).unwrap();
        fs::create_dir_all(env.storage()).unwrap();
        env
    }

    pub fn card_dir(&self) -> PathBuf {
        self.root.join("card")
    }

    pub fn storage(&self) -> PathBuf {
        self.root.join("Photos")
    }

    pub fn card(&self) -> Card {
        virtual_card(&self.card_dir(), &self.cfg).unwrap()
    }

    pub fn opts(&self) -> ImportOptions {
        ImportOptions::from_config(&self.cfg, self.root.join("data"))
    }

    pub fn analyze(&self) -> Vec<AnalyzedFile> {
        analyze_card(&self.card(), &self.cfg, &self.platform)
    }

    pub fn grouping(&self, tz: &str) -> Grouping {
        Grouping::new(self.analyze(), settings(tz))
    }

    /// 按分组结果建文件夹、生成多目标计划并拷贝。
    pub fn copy(&self, grouping: &Grouping) -> ImportReport {
        self.copy_card(&self.card(), grouping)
    }

    pub fn copy_card(&self, card: &Card, grouping: &Grouping) -> ImportReport {
        let opts = self.opts();
        let layout = grouping.layout(&self.storage(), &|_| false).unwrap();
        let scan = scan_for_copy(card, &opts.rules, &self.platform).unwrap();
        grouping.matches_card(scan.result.copyable()).unwrap();
        for folder in &layout.folders {
            create_target(&folder.target, false).unwrap();
        }
        let targets = layout
            .folders
            .iter()
            .map(|f| f.target.path.clone())
            .collect();
        let plan = scan
            .into_plan(targets, &opts, |f| layout.assign(&f.rel).unwrap())
            .unwrap();
        run_import(
            card,
            &plan,
            &opts,
            &self.platform,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap()
    }
}

pub fn analyze_card(card: &Card, cfg: &Config, platform: &MockPlatform) -> Vec<AnalyzedFile> {
    let rules = cardcopy_core::scan::ScanRules::from_config(cfg);
    let scan = scan_for_copy(card, &rules, platform).unwrap();
    analyze_files(
        card,
        &scan,
        platform,
        &mut |_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap()
}

pub fn settings(tz: &str) -> TimeSettings {
    TimeSettings {
        tz: DisplayTz::parse(Some(tz)).unwrap(),
        ..Default::default()
    }
}

pub fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

/// 按时间顺序的各组 id。
pub fn ids(g: &Grouping) -> Vec<u32> {
    g.ordered_groups()
}

/// 各组的（实际日期, 文件名列表）。
pub fn contents(g: &Grouping) -> Vec<(NaiveDate, Vec<String>)> {
    g.ordered_groups()
        .into_iter()
        .map(|id| (g.effective_date(id).unwrap(), names(g, &g.group_shots(id))))
        .collect()
}

pub fn names(g: &Grouping, shots: &[usize]) -> Vec<String> {
    let mut out: Vec<String> = shots
        .iter()
        .flat_map(|&s| g.shots()[s].files.iter())
        .map(|&f| file_name(&g.files()[f].rel))
        .collect();
    out.sort();
    out
}

pub fn file_name(rel: &str) -> String {
    rel.rsplit('/').next().unwrap().to_string()
}

pub fn shot_of(g: &Grouping, name: &str) -> usize {
    (0..g.shots().len())
        .find(|&s| {
            g.shots()[s]
                .files
                .iter()
                .any(|&f| file_name(&g.files()[f].rel) == name)
        })
        .unwrap_or_else(|| panic!("没有 {name}"))
}

pub fn rename(g: &mut Grouping, group: u32, name: &str) {
    g.apply(GroupOp::Rename {
        group,
        name: name.to_string(),
    })
    .unwrap();
}

/// 目录下每个文件的内容与修改时间。
pub fn snapshot(dir: &Path) -> BTreeMap<String, (Vec<u8>, SystemTime)> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, (Vec<u8>, SystemTime)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let modified = entry.metadata().unwrap().modified().unwrap();
                out.insert(rel, (fs::read(&path).unwrap(), modified));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

pub fn fixtures_dir() -> PathBuf {
    let Some(dir) = std::env::var_os("CARDCOPY_FIXTURES").map(PathBuf::from) else {
        panic!("SKIP: 没有设置 CARDCOPY_FIXTURES（先运行 scripts\\make-fixtures.ps1）");
    };
    assert!(
        dir.join("realcard-full").join("DCIM").is_dir(),
        "SKIP: {} 里没有 realcard-full（先运行 scripts\\make-fixtures.ps1）",
        dir.display()
    );
    dir
}
