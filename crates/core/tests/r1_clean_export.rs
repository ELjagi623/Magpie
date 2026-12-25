//! 第二轮 P2（R1）：项目文件夹里只有素材；相机管理文件不拷但可查；不认识的文件由用户决定；
//! 软件自己的文件全部在数据目录。
//!
//! 清卡相关的用例只用模拟平台和临时目录里的虚拟卡。
//!
//! 标 `#[ignore]` 的用例要用真实相机素材（先跑 `scripts/make-fixtures.ps1`）：
//! `cargo test -p cardcopy-core --release --test r1_clean_export -- --ignored real_card_full`

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, detect_cards, virtual_card};
use cardcopy_core::clear::{ClearMode, delete_files, plan_clear, quick_format};
use cardcopy_core::config::Config;
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::import::{
    FileAction, ImportEvent, ImportOptions, ImportReport, Phase, run_import,
};
use cardcopy_core::logging::{LogHub, LogLevel, LogOptions, LogRecord, build_layer};
use cardcopy_core::manifest;
use cardcopy_core::plan::{CopyPlan, UnknownPolicy, plan_single, scan_for_copy};
use cardcopy_core::scan::{Category, ExcludeCategory, ExcludedItem, exclude_code};
use cardcopy_platform::mock::MockPlatform;
use cardcopy_platform::{Platform, VolumeInfo};
use tracing_subscriber::prelude::*;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    platform: MockPlatform,
}

impl Env {
    fn new() -> Self {
        Self::within(tempfile::tempdir().unwrap())
    }

    fn within(tmp: tempfile::TempDir) -> Self {
        Env {
            root: tmp.path().to_path_buf(),
            _tmp: tmp,
            cfg: Config {
                // 这些测试看的是卡内目录结构下的位置。
                layout: cardcopy_core::config::Layout::PreserveStructure,
                ..Config::default()
            },
            platform: MockPlatform::new(),
        }
    }

    fn card_dir(&self) -> PathBuf {
        self.root.join("card")
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    fn project(&self) -> PathBuf {
        let p = self.root.join("Photos").join("p");
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn write_card(&self, files: &[(&str, &str)]) {
        for (rel, content) in files {
            write(&self.card_dir(), rel, content.as_bytes());
        }
    }

    fn virtual_card(&self) -> Card {
        virtual_card(&self.card_dir(), &self.cfg).unwrap()
    }

    fn opts(&self) -> ImportOptions {
        ImportOptions::from_config(&self.cfg, self.data())
    }

    fn plan(&self, card: &Card, opts: &ImportOptions) -> CopyPlan {
        plan_single(card, &self.project(), opts, &self.platform).unwrap()
    }

    fn run_with(
        &self,
        card: &Card,
        opts: &ImportOptions,
        on_event: &mut dyn FnMut(&ImportEvent),
        cancel: &AtomicBool,
    ) -> cardcopy_core::Result<ImportReport> {
        let plan = self.plan(card, opts);
        run_import(card, &plan, opts, &self.platform, on_event, cancel)
    }

    fn run(&self, card: &Card, opts: &ImportOptions) -> ImportReport {
        self.run_with(card, opts, &mut |_| {}, &AtomicBool::new(false))
            .unwrap()
    }
}

fn write(base: &Path, rel: &str, content: &[u8]) {
    let path = base.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 目录下的全部内容（含隐藏文件和空目录），相对路径用 `/`；目录以 `/` 结尾。
fn tree(dir: &Path) -> BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(format!("{rel}/"));
                walk(base, &path, out);
            } else {
                out.insert(rel);
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out);
    out
}

fn files_only(set: &BTreeSet<String>) -> BTreeSet<String> {
    set.iter().filter(|p| !p.ends_with('/')).cloned().collect()
}

/// 项目文件夹里不能出现任何软件自己的东西。
fn assert_no_software_files(project: &Path) {
    for path in tree(project) {
        let lower = path.to_lowercase();
        assert!(
            !lower.contains(".cardcopy")
                && !lower.contains("manifest")
                && !lower.contains("quarantine")
                && !lower.contains("journal"),
            "项目文件夹里出现了软件文件：{path}"
        );
    }
}

fn excluded_map(items: &[ExcludedItem]) -> BTreeMap<String, (&'static str, ExcludeCategory)> {
    items
        .iter()
        .map(|x| (x.rel.clone(), (x.reason_code, x.category)))
        .collect()
}

const CAMERA_CARD: [(&str, &str); 6] = [
    ("DCIM/104_FUJI/DSCF0001.JPG", "jpg"),
    ("DCIM/104_FUJI/DSCF0001.RAF", "raf data"),
    ("DCIM/111D7200/DSC_0001.JPG", "nikon"),
    ("FFDB/FFXFER.DAT", "fuji database"),
    ("NIKON001.DSC", "nikon dsc"),
    ("System Volume Information/IndexerVolumeGuid", "windows"),
];

// ---------- 验收 1、2：真实卡副本 ----------

fn fixtures_dir() -> PathBuf {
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

/// 订阅之后全部线程产生的日志。用进程级的日志中心：按线程临时安装订阅者在多个测试
/// 并行时会偶发漏记。别的测试的日志也会进来，所以核对日志的用例要用独有的文件名。
fn subscribe_logs() -> std::sync::mpsc::Receiver<LogRecord> {
    static HUB: OnceLock<Arc<LogHub>> = OnceLock::new();
    HUB.get_or_init(|| {
        let (layer, hub) = build_layer(&LogOptions {
            dir: None,
            console: false,
            min_level: LogLevel::Info,
        })
        .unwrap();
        tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))
            .unwrap();
        hub
    })
    .subscribe()
}

/// 日志里对每个不拷贝的项都有一条同时带路径和原因代码的记录。
fn assert_logged(
    logs: &std::sync::mpsc::Receiver<LogRecord>,
    expected: &BTreeMap<String, (&'static str, ExcludeCategory)>,
) {
    let messages: Vec<String> = logs.try_iter().map(|r| r.message).collect();
    for (file, (reason_code, _)) in expected {
        assert!(
            messages
                .iter()
                .any(|m| m.contains(file.as_str()) && m.contains(reason_code)),
            "日志里没有 {file} 不拷贝的记录"
        );
    }
}

fn blake3_file(path: &Path) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(fs::File::open(path).unwrap()).unwrap();
    hasher.finalize()
}

#[test]
#[ignore = "需要真实素材（约 20 GB），见文件头"]
fn real_card_full() {
    let fixtures = fixtures_dir();
    let source = fixtures.join("realcard-full");
    // 拷贝结果约 20 GB，放在素材旁边（同一个盘空间够），测试结束自动删除。
    let work = fixtures.parent().unwrap().join("work");
    fs::create_dir_all(&work).unwrap();
    let env = Env::within(
        tempfile::Builder::new()
            .prefix("r1-full-")
            .tempdir_in(&work)
            .unwrap(),
    );
    let card = virtual_card(&source, &env.cfg).unwrap();
    let opts = env.opts();
    let logs = subscribe_logs();

    // 开始前的预览。
    let scan = scan_for_copy(&card, &opts.rules, &env.platform).unwrap();
    assert_eq!(scan.result.copyable_count(), 1137);
    assert_eq!(scan.result.unknown().count(), 0);
    let before = excluded_map(&scan.result.always_excluded());
    let expected_excluded = BTreeMap::from([
        (
            "FFDB/FFXFER.DAT".to_string(),
            (exclude_code::FUJI_DATABASE, ExcludeCategory::Management),
        ),
        (
            "NIKON001.DSC".to_string(),
            (exclude_code::NIKON_DSC, ExcludeCategory::Management),
        ),
    ]);
    assert_eq!(before, expected_excluded);

    let started = std::time::Instant::now();
    let report = env.run(&card, &opts);
    println!(
        "拷贝并校验 {} 个文件、{} 字节，用时 {:.1} 秒",
        report.source_files,
        report.source_bytes,
        started.elapsed().as_secs_f64()
    );
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.source_files, 1137);
    assert_eq!(report.count(FileAction::Copied), 1137);
    assert_eq!(excluded_map(&report.excluded), expected_excluded);

    assert_logged(&logs, &expected_excluded);

    // 项目文件夹顶层恰好两个目录，没有任何其它东西（含隐藏）。
    let project = env.project();
    let top: BTreeSet<String> = fs::read_dir(&project)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        top,
        BTreeSet::from(["104_FUJI".to_string(), "111D7200".to_string()])
    );
    let dcim = tree(&source.join("DCIM"));
    let copied = tree(&project);
    assert_eq!(copied, dcim, "项目文件夹与卡上 DCIM 逐一对应");
    let files = files_only(&copied);
    assert_eq!(files.len(), 1137);

    // 独立于引擎再算一遍两边的 BLAKE3。
    let mut bytes = 0u64;
    for rel in &files {
        let from = source.join("DCIM").join(rel);
        let to = project.join(rel);
        assert_eq!(blake3_file(&from), blake3_file(&to), "{rel}");
        bytes += fs::metadata(&to).unwrap().len();
    }
    println!(
        "独立核对 {} 个文件、{bytes} 字节，BLAKE3 全部一致",
        files.len()
    );

    let sessions = manifest::list(&env.data()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].1.files.len(), 1137);
    assert_eq!(sessions[0].1.excluded.len(), 2);
}

#[test]
fn excluded_files_are_listed_before_and_after_and_logged() {
    let env = Env::new();
    env.write_card(&CAMERA_CARD);
    // 独有的名字：下面按名字核对日志。
    env.write_card(&[
        ("FFDB/PROBE424242.DAT", "x"),
        ("NIKON424242.DSC", "x"),
        ("probe424242/.Trashes/x", "x"),
    ]);
    let card = env.virtual_card();
    let opts = env.opts();
    let logs = subscribe_logs();

    let preview = env.plan(&card, &opts);
    let expected = BTreeMap::from([
        (
            "FFDB/FFXFER.DAT".to_string(),
            (exclude_code::FUJI_DATABASE, ExcludeCategory::Management),
        ),
        (
            "NIKON001.DSC".to_string(),
            (exclude_code::NIKON_DSC, ExcludeCategory::Management),
        ),
        (
            "System Volume Information/".to_string(),
            (exclude_code::OS_ITEM, ExcludeCategory::System),
        ),
        (
            "FFDB/PROBE424242.DAT".to_string(),
            (exclude_code::FUJI_DATABASE, ExcludeCategory::Management),
        ),
        (
            "NIKON424242.DSC".to_string(),
            (exclude_code::NIKON_DSC, ExcludeCategory::Management),
        ),
        (
            "probe424242/.Trashes/".to_string(),
            (exclude_code::OS_ITEM, ExcludeCategory::System),
        ),
    ]);
    assert_eq!(excluded_map(&preview.excluded), expected);
    for item in &preview.excluded {
        let reason = item.reason();
        assert!(reason != item.reason_code && !reason.is_empty(), "{reason}");
    }

    let report = env.run(&card, &opts);
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(excluded_map(&report.excluded), expected);
    assert_eq!(
        files_only(&tree(&env.project())),
        BTreeSet::from([
            "104_FUJI/DSCF0001.JPG".to_string(),
            "104_FUJI/DSCF0001.RAF".to_string(),
            "111D7200/DSC_0001.JPG".to_string(),
        ])
    );
    // 「System Volume Information/」别的用例也会记，这里只核对独有的名字。
    let probes = expected
        .into_iter()
        .filter(|(file, _)| file.contains("424242"))
        .collect();
    assert_logged(&logs, &probes);
    let recorded = &manifest::list(&env.data()).unwrap()[0].1.excluded;
    assert_eq!(recorded.len(), 6);
}

// ---------- 验收 3：防漏拷 ----------

#[test]
fn sony_and_unknown_ext() {
    let env = Env::new();
    let media = [
        "DCIM/100MSDCF/DSC00001.ARW",
        "DCIM/100MSDCF/DSC00001.XYZ",
        "DCIM/100MSDCF/noextension",
        "DCIM/100MSDCF/.hidden-by-name",
        "PRIVATE/M4ROOT/CLIP/C0001.MP4",
        "PRIVATE/M4ROOT/CLIP/C0001M01.XML",
        "PRIVATE/M4ROOT/THMBNL/C0001T01.JPG",
        "PRIVATE/M4ROOT/MEDIAPRO.XML",
        "PRIVATE/M4ROOT/STATUS.BIN",
        "PRIVATE/M4ROOT/GENERAL/LUT/look.cube",
        "PRIVATE/M4ROOT/SUB/whatever.qqq",
        "PRIVATE/AVCHD/BDMV/STREAM/00000.MTS",
        "XDROOT/Clip/A001.MXF",
        "CONTENTS/CLIPS001/CLIP0001.CRM",
    ];
    for (i, rel) in media.iter().enumerate() {
        write(&env.card_dir(), rel, format!("content {i}").as_bytes());
    }
    let card = env.virtual_card();
    let report = env.run(&card, &env.opts());
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.source_files, media.len());
    assert!(report.excluded.is_empty(), "{:?}", report.excluded);
    let project = env.project();
    for (i, rel) in media.iter().enumerate() {
        let dest = rel.strip_prefix("DCIM/").unwrap_or(rel);
        assert_eq!(
            fs::read_to_string(project.join(dest)).unwrap(),
            format!("content {i}"),
            "{rel} 没有被完整拷贝"
        );
    }
}

// ---------- 验收 4：不认识的文件 ----------

fn card_with_unknown(env: &Env) -> Card {
    env.write_card(&CAMERA_CARD);
    env.write_card(&[("README.TXT", "read me"), ("foo/bar.bin", "mystery")]);
    env.virtual_card()
}

#[test]
fn unknown_policy() {
    let unknown = BTreeSet::from(["README.TXT".to_string(), "foo/bar.bin".to_string()]);

    // 预览里归为 Unknown。
    let env = Env::new();
    let card = card_with_unknown(&env);
    let opts = env.opts();
    let scan = scan_for_copy(&card, &opts.rules, &env.platform).unwrap();
    let listed: BTreeSet<String> = scan.result.unknown().map(|f| f.rel.clone()).collect();
    assert_eq!(listed, unknown);
    assert!(
        scan.result
            .files
            .iter()
            .filter(|f| f.rel.starts_with("DCIM/"))
            .all(|f| f.category == Category::Media)
    );
    assert_eq!(
        opts.unknown_policy,
        UnknownPolicy::Copy,
        "默认拷贝：宁可多拷不漏拷"
    );

    // 默认：一起拷贝并校验。
    let report = env.run(&card, &opts);
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.source_files, 5);
    assert_eq!(
        fs::read_to_string(env.project().join("foo/bar.bin")).unwrap(),
        "mystery"
    );
    assert_eq!(
        fs::read_to_string(env.project().join("README.TXT")).unwrap(),
        "read me"
    );
    assert!(
        report
            .excluded
            .iter()
            .all(|x| x.category != ExcludeCategory::UnknownSkipped)
    );

    // 选「本次不拷」：不拷，报告里记为用户选择。
    let env = Env::new();
    let card = card_with_unknown(&env);
    let mut opts = env.opts();
    opts.unknown_policy = UnknownPolicy::Skip {
        reviewed: Some(unknown.iter().cloned().collect()),
    };
    let report = env.run(&card, &opts);
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.source_files, 3);
    assert!(!env.project().join("README.TXT").exists());
    assert!(!env.project().join("foo").exists());
    let skipped: BTreeSet<String> = report
        .excluded
        .iter()
        .filter(|x| x.category == ExcludeCategory::UnknownSkipped)
        .inspect(|x| assert_eq!(x.reason_code, exclude_code::USER_SKIPPED))
        .map(|x| x.rel.clone())
        .collect();
    assert_eq!(skipped, unknown);

    // 用户做决定之后卡上又多了一个不认识的文件：没看过的不跳过。
    let env = Env::new();
    let card = card_with_unknown(&env);
    env.write_card(&[("NEW.BIN", "appeared later")]);
    let mut opts = env.opts();
    opts.unknown_policy = UnknownPolicy::Skip {
        reviewed: Some(unknown.iter().cloned().collect()),
    };
    let report = env.run(&card, &opts);
    assert!(env.project().join("NEW.BIN").exists());
    assert_eq!(report.source_files, 4);
}

#[test]
fn nothing_to_copy_is_refused_instead_of_counting_as_verified() {
    // 只有不认识的文件又全部跳过时，不能得到一份「0 个文件校验通过」的报告。
    let env = Env::new();
    env.write_card(&[("DCIM/keep/.keep", ""), ("README.TXT", "x")]);
    fs::remove_file(env.card_dir().join("DCIM/keep/.keep")).unwrap();
    let card = env.virtual_card();
    let mut opts = env.opts();
    opts.unknown_policy = UnknownPolicy::Skip { reviewed: None };
    let err = env
        .run_with(&card, &opts, &mut |_| {}, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(err, CoreError::NothingToCopy(_)), "{err}");
    assert_eq!(err.code(), "import.nothing_to_copy");
    assert!(manifest::list(&env.data()).unwrap().is_empty());
}

// ---------- 清卡衔接（R7.3 的基础部分） ----------

const SERIAL: u32 = 0x2B3C_4D5E;

/// 读卡器里的卡（模拟平台）。
fn volume_card(env: &Env) -> Card {
    env.platform.insert(sd_volume(env));
    detect_cards(&env.platform.list_volumes().unwrap(), &env.cfg)
        .pop()
        .unwrap()
}

fn sd_volume(env: &Env) -> VolumeInfo {
    MockPlatform::removable(env.card_dir(), "SD", SERIAL)
}

#[test]
fn management_files_do_not_block_clearing() {
    for mode in [ClearMode::DeleteFiles, ClearMode::QuickFormat] {
        let env = Env::new();
        env.write_card(&CAMERA_CARD);
        let card = volume_card(&env);
        let report = env.run(&card, &env.opts());
        assert!(report.all_verified());
        let plan = plan_clear(&report, mode, &env.platform, &env.cfg).unwrap();
        assert!(plan.unconfirmed.is_empty(), "{:?}", plan.unconfirmed);
        match mode {
            ClearMode::DeleteFiles => {
                let done = delete_files(&plan, &env.platform, &mut |_, _| {}).unwrap();
                assert_eq!(done.deleted, 3);
                assert!(done.kept.is_empty(), "管理文件不算「保留的未确认文件」");
                assert!(env.card_dir().join("FFDB/FFXFER.DAT").exists());
                assert!(env.card_dir().join("NIKON001.DSC").exists());
                assert!(!env.card_dir().join("DCIM/104_FUJI/DSCF0001.RAF").exists());
            }
            ClearMode::QuickFormat => {
                // 确认框里的「将清除」包含会被一起清掉的管理文件。
                assert_eq!(plan.file_count, 6);
                quick_format(&plan, &env.platform, &mut env.cfg.clone()).unwrap();
                assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
            }
        }
    }
}

#[test]
fn skipped_unknown_files_need_confirmation_to_format_and_survive_delete() {
    let env = Env::new();
    card_with_unknown(&env);
    let card = volume_card(&env);
    let mut opts = env.opts();
    opts.unknown_policy = UnknownPolicy::Skip { reviewed: None };
    let report = env.run(&card, &opts);
    assert!(report.all_verified());

    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    assert!(plan.needs_unbacked_ack());
    assert!(plan.unconfirmed.iter().any(|u| u.rel == "README.TXT"));

    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    delete_files(&plan, &env.platform, &mut |_, _| {}).unwrap();
    assert!(env.card_dir().join("README.TXT").exists());
    assert!(env.card_dir().join("foo/bar.bin").exists());
    assert!(env.platform.formatted.lock().unwrap().is_empty());
}

#[test]
fn rules_are_frozen_at_copy_time_for_clearing() {
    // 拷贝后把规则改宽（让没拷过的文件变成「管理文件」），不能让格式化因此漏掉提示。
    let mut env = Env::new();
    env.write_card(&CAMERA_CARD);
    let card = volume_card(&env);
    let report = env.run(&card, &env.opts());
    env.write_card(&[("BACKUP/precious.bin", "not copied")]);
    env.cfg
        .management_rules
        .push(cardcopy_core::config::ManagementRule {
            pattern: "BACKUP/".into(),
            reason_key: "custom".into(),
            enabled: true,
        });
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    assert!(plan.needs_unbacked_ack());
    assert_eq!(plan.unconfirmed.len(), 1);
    assert_eq!(plan.unconfirmed[0].rel, "BACKUP/precious.bin");
}

#[test]
fn data_dir_on_the_card_is_refused() {
    let env = Env::new();
    env.write_card(&CAMERA_CARD);
    let card = env.virtual_card();
    let opts = ImportOptions::from_config(&env.cfg, env.card_dir().join("records"));
    let err = env
        .run_with(&card, &opts, &mut |_| {}, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(err, CoreError::DestinationOnCard { .. }), "{err}");
    assert!(!env.card_dir().join("records").exists(), "对卡只读");
}

// ---------- 验收 5：软件文件不进项目文件夹 ----------

fn small_spec() -> FakeCardSpec {
    FakeCardSpec {
        photos: 10,
        photo_bytes: 64 * 1024,
        videos: 1,
        video_bytes: 300 * 1024,
        seed: 11,
    }
}

fn data_files(env: &Env, sub: &str) -> usize {
    let dir = env.data().join(sub);
    if !dir.is_dir() {
        return 0;
    }
    files_only(&tree(&dir)).len()
}

#[test]
fn no_software_files() {
    // 正常拷贝。
    let env = Env::new();
    generate_fake_card(&env.card_dir(), &small_spec()).unwrap();
    let card = env.virtual_card();
    assert!(env.run(&card, &env.opts()).all_verified());
    assert_no_software_files(&env.project());
    assert_eq!(files_only(&tree(&env.project())).len(), 25);
    assert_eq!(data_files(&env, "manifests"), 1);
    assert_eq!(data_files(&env, "journals"), 1);
    assert_eq!(data_files(&env, "quarantine"), 0);

    // 取消后续传。
    let env = Env::new();
    generate_fake_card(&env.card_dir(), &small_spec()).unwrap();
    let card = env.virtual_card();
    let cancel = AtomicBool::new(false);
    let err = env
        .run_with(
            &card,
            &env.opts(),
            &mut |e| {
                if let ImportEvent::Progress(p) = e
                    && p.phase == Phase::Copying
                    && p.files_done >= 8
                {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        )
        .unwrap_err();
    assert!(matches!(err, CoreError::Cancelled));
    assert_no_software_files(&env.project());
    assert!(
        !tree(&env.project())
            .iter()
            .any(|p| p.ends_with(".cardcopy-part"))
    );
    assert_eq!(data_files(&env, "journals"), 1, "续传日志在数据目录");
    // 上次被杀时留下的临时文件（含加过后缀的名字）在任务开始时清掉，别人的文件不动。
    write(
        &env.project(),
        "100TEST/DSC00010.JPG.cardcopy-part",
        b"half",
    );
    write(
        &env.project(),
        "100TEST/DSC00009_3.ARW.cardcopy-part",
        b"half",
    );
    write(
        &env.project(),
        "100TEST/unrelated.cardcopy-part",
        b"not ours",
    );
    let report = env.run(&card, &env.opts());
    assert!(report.all_verified(), "{:?}", report.failures);
    assert!(report.count(FileAction::Resumed) >= 8);
    let left: Vec<String> = tree(&env.project())
        .into_iter()
        .filter(|p| p.ends_with(".cardcopy-part"))
        .collect();
    assert_eq!(left, ["100TEST/unrelated.cardcopy-part"]);
    fs::remove_file(env.project().join("100TEST/unrelated.cardcopy-part")).unwrap();
    assert_no_software_files(&env.project());

    // 校验失败后重拷：坏文件隔离到数据目录。
    let env = Env::new();
    generate_fake_card(&env.card_dir(), &small_spec()).unwrap();
    let card = env.virtual_card();
    let victim = env.project().join("100TEST/DSC00003.ARW");
    let bad = env
        .run_with(
            &card,
            &env.opts(),
            &mut |e| {
                if let ImportEvent::PhaseStarted(Phase::Verifying) = e {
                    let mut data = fs::read(&victim).unwrap();
                    data[100] ^= 0xFF;
                    fs::write(&victim, data).unwrap();
                }
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(bad.failures.len(), 1);
    let corrupted = fs::read(&victim).unwrap();
    let report = env.run(&card, &env.opts());
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_no_software_files(&env.project());
    assert_eq!(files_only(&tree(&env.project())).len(), 25);
    let quarantined = env
        .data()
        .join("quarantine")
        .join(&report.session_id)
        .join("100TEST/DSC00003.ARW");
    assert_eq!(
        fs::read(&quarantined).unwrap(),
        corrupted,
        "隔离在 data\\quarantine\\<会话号>\\<相对路径>"
    );
    assert_eq!(data_files(&env, "manifests"), 2);
}

#[test]
fn verified_files_changed_afterwards_are_read_again() {
    // 日志在项目文件夹外面：目标文件被换成同样大小的别的内容时，不能只凭日志认作已校验。
    let env = Env::new();
    generate_fake_card(&env.card_dir(), &small_spec()).unwrap();
    let card = env.virtual_card();
    env.run(&card, &env.opts());
    let victim = env.project().join("100TEST/DSC00002.JPG");
    let size = fs::metadata(&victim).unwrap().len() as usize;
    fs::write(&victim, vec![0u8; size]).unwrap();
    fs::File::options()
        .write(true)
        .open(&victim)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();

    let report = env.run(&card, &env.opts());
    assert!(!report.all_verified());
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].source, "DCIM/100TEST/DSC00002.JPG");
    assert_eq!(report.count(FileAction::AlreadyVerified), 24);
}

// ---------- 验收 7：旧导出不被清理 ----------

#[test]
fn legacy_folder_untouched() {
    let env = Env::new();
    env.write_card(&CAMERA_CARD);
    let card = env.virtual_card();
    let project = env.project();
    let journal_name = format!(".cardcopy/journal-{}.jsonl", card.fingerprint());
    // 旧版本留下的清单、续传日志、隔离文件和当时拷进来的管理文件。
    // 日志里写着「DSCF0001.JPG 已经拷到别的名字并校验过」，新版本不能相信它。
    let legacy: Vec<(String, Vec<u8>)> = vec![
        (
            "manifest.json".into(),
            br#"{"format":"cardcopy-manifest","version":1,"sessions":[]}"#.to_vec(),
        ),
        (
            journal_name,
            br#"{"t":"copied","src":"DCIM/104_FUJI/DSCF0001.JPG","dest":"old.JPG","size":3,"mtime_ns":0,"alg":"blake3","hash":"x"}
"#
            .to_vec(),
        ),
        (".cardcopy/quarantine/s/bad.JPG".into(), b"bad".to_vec()),
        ("FFDB/FFXFER.DAT".into(), b"copied by the old version".to_vec()),
        ("NIKON001.DSC".into(), b"copied by the old version".to_vec()),
    ];
    for (rel, content) in &legacy {
        write(&project, rel, content);
    }
    let snapshot = |rel: &str| {
        let path = project.join(rel);
        (
            blake3::hash(&fs::read(&path).unwrap()),
            fs::metadata(&path).unwrap().modified().unwrap(),
        )
    };
    let before: Vec<_> = legacy.iter().map(|(rel, _)| snapshot(rel)).collect();
    let tree_before = tree(&project);

    let report = env.run(&card, &env.opts());
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.count(FileAction::Copied), 3);
    let after: Vec<_> = legacy.iter().map(|(rel, _)| snapshot(rel)).collect();
    assert_eq!(before, after, "旧文件的内容和修改时间都不变");
    let added: Vec<String> = tree(&project).difference(&tree_before).cloned().collect();
    assert_eq!(
        added,
        [
            "104_FUJI/",
            "104_FUJI/DSCF0001.JPG",
            "104_FUJI/DSCF0001.RAF",
            "111D7200/",
            "111D7200/DSC_0001.JPG",
        ]
    );
}
