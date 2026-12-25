//! 拷贝引擎的端到端测试（虚拟卡 + 模拟平台）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, virtual_card};
use cardcopy_core::config::{Config, Layout};
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::import::{
    FileAction, ImportEvent, ImportOptions, ImportReport, Phase, run_import,
};
use cardcopy_core::journal::journal_path;
use cardcopy_core::manifest;
use cardcopy_core::plan::plan_single;
use cardcopy_platform::VolumeInfo;
use cardcopy_platform::mock::MockPlatform;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    platform: MockPlatform,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        Env {
            _tmp: tmp,
            root,
            cfg: Config {
                // 这些测试看的是卡内目录结构下的位置。
                layout: cardcopy_core::config::Layout::PreserveStructure,
                ..Config::default()
            },
            platform: MockPlatform::new(),
        }
    }

    fn card(&self, name: &str, spec: FakeCardSpec) -> Card {
        let dir = self.root.join("cards").join(name);
        generate_fake_card(&dir, &spec).unwrap();
        virtual_card(&dir, &self.cfg).unwrap()
    }

    fn project(&self, name: &str) -> PathBuf {
        let p = self.root.join("Photos").join(name);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn run(&self, card: &Card, project: &Path) -> cardcopy_core::Result<ImportReport> {
        self.run_with(card, project, &mut |_| {}, &AtomicBool::new(false))
    }

    fn run_with(
        &self,
        card: &Card,
        project: &Path,
        on_event: &mut dyn FnMut(&ImportEvent),
        cancel: &AtomicBool,
    ) -> cardcopy_core::Result<ImportReport> {
        let opts = ImportOptions::from_config(&self.cfg, self.data());
        let plan = plan_single(card, project, &opts, &self.platform)?;
        run_import(card, &plan, &opts, &self.platform, on_event, cancel)
    }

    /// 软件的数据目录（清单、续传日志、隔离区）。
    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    /// 全部校验清单，最新的在前。
    fn sessions(&self) -> Vec<manifest::Session> {
        manifest::list(&self.data())
            .unwrap()
            .into_iter()
            .map(|(_, s)| s)
            .collect()
    }
}

fn small() -> FakeCardSpec {
    FakeCardSpec {
        photos: 10,
        photo_bytes: 64 * 1024,
        videos: 1,
        video_bytes: 300 * 1024,
        seed: 1,
    }
}

/// 目录快照：相对路径 → (大小, 修改时间, 内容哈希)。忽略软件的工作目录。
fn snapshot(dir: &Path) -> BTreeMap<String, (u64, std::time::SystemTime, String)> {
    let mut out = BTreeMap::new();
    fn walk(
        base: &Path,
        dir: &Path,
        out: &mut BTreeMap<String, (u64, std::time::SystemTime, String)>,
    ) {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            if e.file_name() == ".cardcopy" {
                continue;
            }
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let m = fs::metadata(&p).unwrap();
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let h = blake3::hash(&fs::read(&p).unwrap()).to_hex().to_string();
                out.insert(rel, (m.len(), m.modified().unwrap(), h));
            }
        }
    }
    walk(dir, dir, &mut out);
    out
}

fn part_files(dir: &Path) -> Vec<String> {
    snapshot_names(dir)
        .into_iter()
        .filter(|n| n.ends_with(".cardcopy-part"))
        .collect()
}

fn snapshot_names(dir: &Path) -> Vec<String> {
    let mut v = Vec::new();
    fn walk(dir: &Path, v: &mut Vec<String>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, v);
            } else {
                v.push(p.to_string_lossy().into_owned());
            }
        }
    }
    walk(dir, &mut v);
    v
}

#[test]
fn full_import_copies_everything_and_verifies() {
    let env = Env::new();
    let card = env.card("A", small());
    let before = snapshot(&card.root);
    let project = env.project("2026.10.1 - Test");

    let mut phases = Vec::new();
    let report = env
        .run_with(
            &card,
            &project,
            &mut |e| {
                if let ImportEvent::PhaseStarted(p) = e {
                    phases.push(*p);
                }
            },
            &AtomicBool::new(false),
        )
        .unwrap();

    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(
        phases,
        [
            Phase::Scanning,
            Phase::Copying,
            Phase::Verifying,
            Phase::Finishing
        ]
    );
    // 10 张照片 × (ARW+JPG) + 2 个 XMP + 1 段视频 (MP4+XML) + MEDIAPRO.XML
    assert_eq!(report.source_files, 25);
    assert_eq!(report.count(FileAction::Copied), 25);

    let after = snapshot(&card.root);
    assert_eq!(before, after, "卡上内容和修改时间必须完全不变");

    let dest = snapshot(&project);
    let (len, mtime, hash) = &before["DCIM/100TEST/DSC00001.ARW"];
    assert_eq!(
        dest["100TEST/DSC00001.ARW"],
        (*len, *mtime, hash.clone()),
        "去掉 DCIM 层，内容和修改时间一致"
    );
    assert!(
        dest.contains_key("PRIVATE/M4ROOT/CLIP/C0001.MP4"),
        "非 DCIM 目录保持完整路径"
    );
    assert!(!dest.keys().any(|k| k.contains("System Volume Information")));
    assert!(part_files(&project).is_empty());

    let sessions = env.sessions();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].status, "verified");
    assert_eq!(sessions[0].files.len(), 25);
    assert_eq!(sessions[0].hash_algorithm, "blake3");
    assert_eq!(sessions[0].targets[0].path, project.display().to_string());
    assert!(!project.join("manifest.json").exists());
    assert!(!project.join(".cardcopy").exists());
}

#[test]
fn rerun_after_success_copies_nothing() {
    let env = Env::new();
    let card = env.card("A", small());
    let project = env.project("p");
    env.run(&card, &project).unwrap();
    let snap = snapshot(&project);

    let r2 = env.run(&card, &project).unwrap();
    assert!(r2.all_verified());
    assert_eq!(r2.count(FileAction::AlreadyVerified), 25);
    assert_eq!(r2.count(FileAction::Copied), 0);
    assert_eq!(snap, snapshot(&project), "重复拷贝不能改动已有文件");
    assert_eq!(env.sessions().len(), 2, "每次拷贝一份清单，不覆盖之前的");
}

#[test]
fn cancel_midway_then_resume() {
    let env = Env::new();
    let card = env.card("A", small());
    let project = env.project("p");

    let cancel = AtomicBool::new(false);
    let err = env
        .run_with(
            &card,
            &project,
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
    assert!(part_files(&project).is_empty(), "取消后不能留下临时文件");
    assert!(env.sessions().is_empty(), "未完成的任务不写清单");

    let r = env.run(&card, &project).unwrap();
    assert!(r.all_verified(), "{:?}", r.failures);
    assert!(
        r.count(FileAction::Resumed) >= 8,
        "已拷完的文件不应重拷：{}",
        r.count(FileAction::Resumed)
    );
    assert_eq!(
        r.count(FileAction::Resumed) + r.count(FileAction::Copied),
        25
    );
    let src = snapshot(&card.root);
    let dst = snapshot(&project);
    assert_eq!(
        src["DCIM/100TEST/DSC00010.JPG"].2,
        dst["100TEST/DSC00010.JPG"].2
    );
}

#[test]
fn crash_leftovers_are_handled() {
    let env = Env::new();
    let card = env.card("A", small());
    let project = env.project("p");
    // 模拟进程被杀：留下一个写了一半的临时文件，以及一行写了一半的续传日志。
    fs::create_dir_all(project.join("100TEST")).unwrap();
    fs::write(project.join("100TEST/DSC00001.ARW.cardcopy-part"), b"half").unwrap();
    let journal = journal_path(&env.data(), &project, &card.fingerprint());
    fs::create_dir_all(journal.parent().unwrap()).unwrap();
    fs::write(journal, br#"{"t":"copied","src":"DCIM/100TEST/DSC0"#).unwrap();

    let r = env.run(&card, &project).unwrap();
    assert!(r.all_verified(), "{:?}", r.failures);
    assert!(part_files(&project).is_empty());
    assert_eq!(snapshot(&project)["100TEST/DSC00001.ARW"].0, 64 * 1024);
}

#[test]
fn file_copied_but_not_journaled_is_detected_as_identical() {
    // 进程在「重命名转正」之后、写日志之前被杀：目标文件完整但日志里没有。
    let env = Env::new();
    let card = env.card("A", small());
    let project = env.project("p");
    fs::create_dir_all(project.join("100TEST")).unwrap();
    fs::copy(
        card.root.join("DCIM/100TEST/DSC00002.ARW"),
        project.join("100TEST/DSC00002.ARW"),
    )
    .unwrap();

    let r = env.run(&card, &project).unwrap();
    assert!(r.all_verified());
    assert_eq!(r.count(FileAction::SkippedIdentical), 1);
    assert!(!project.join("100TEST/DSC00002_1.ARW").exists());
}

#[test]
fn append_second_card_never_overwrites() {
    let env = Env::new();
    let a = env.card("A", small());
    let b = env.card("B", FakeCardSpec { seed: 2, ..small() }); // 同名不同内容
    let project = env.project("p");
    env.run(&a, &project).unwrap();
    let after_a = snapshot(&project);

    let r = env.run(&b, &project).unwrap();
    assert!(r.all_verified(), "{:?}", r.failures);
    assert_eq!(r.count(FileAction::Copied), 25);
    let after_b = snapshot(&project);
    for (k, v) in &after_a {
        assert_eq!(&after_b[k], v, "第一张卡的文件被改动：{k}");
    }
    let b_src = snapshot(&b.root);
    assert_eq!(
        after_b["100TEST/DSC00001_1.ARW"].2,
        b_src["DCIM/100TEST/DSC00001.ARW"].2
    );
    assert_eq!(
        after_b["PRIVATE/M4ROOT/MEDIAPRO_1.XML"].2,
        b_src["PRIVATE/M4ROOT/MEDIAPRO.XML"].2
    );

    // 再来一张与 A 内容完全相同的卡：全部识别为相同文件，不产生新副本。
    let a2 = env.card("A2", small());
    let r = env.run(&a2, &project).unwrap();
    assert!(r.all_verified());
    assert_eq!(r.count(FileAction::SkippedIdentical), 25);
    assert!(!project.join("100TEST/DSC00001_2.ARW").exists());
}

#[test]
fn verify_failure_is_reported_then_recopied() {
    let env = Env::new();
    let card = env.card("A", small());
    let project = env.project("p");
    let victim = project.join("100TEST/DSC00003.ARW");

    let r = env
        .run_with(
            &card,
            &project,
            &mut |e| {
                if let ImportEvent::PhaseStarted(Phase::Verifying) = e {
                    // 拷贝后、校验前篡改一个字节（大小不变），模拟写盘出错。
                    let mut data = fs::read(&victim).unwrap();
                    data[100] ^= 0xFF;
                    fs::write(&victim, data).unwrap();
                }
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    assert!(!r.all_verified());
    assert_eq!(r.failures.len(), 1);
    assert_eq!(r.failures[0].source, "DCIM/100TEST/DSC00003.ARW");
    assert!(
        from_key(&r.failures[0].reason, "import.run.verify_hash_mismatch"),
        "{}",
        r.failures[0].reason
    );
    assert_eq!(env.sessions()[0].status, "verify_failed");

    // 「重新拷贝这些文件」：再次拷贝同一张卡，只重拷坏的那个。
    let r2 = env.run(&card, &project).unwrap();
    assert!(r2.all_verified(), "{:?}", r2.failures);
    assert_eq!(r2.count(FileAction::Copied), 1);
    assert_eq!(r2.count(FileAction::AlreadyVerified), 24);
    assert_eq!(
        blake3::hash(&fs::read(&victim).unwrap()),
        blake3::hash(&fs::read(card.root.join("DCIM/100TEST/DSC00003.ARW")).unwrap())
    );
    assert!(
        !project.join("100TEST/DSC00003_1.ARW").exists(),
        "应原位重拷，不加后缀"
    );
    let quarantined = snapshot_names(&env.data().join("quarantine"));
    assert_eq!(quarantined.len(), 1, "坏文件被隔离而不是直接删除");
    assert!(
        !project.join(".cardcopy").exists(),
        "隔离区不在项目文件夹里"
    );
}

#[test]
fn destination_inside_card_is_rejected() {
    let env = Env::new();
    let card = env.card("A", small());
    let inside = card.root.join("backup");
    fs::create_dir_all(&inside).unwrap();
    assert!(matches!(
        env.run(&card, &inside),
        Err(CoreError::DestinationOnCard { .. })
    ));
}

#[test]
fn insufficient_space_aborts_before_copying() {
    let env = Env::new();
    let card = env.card("A", small());
    let project = env.project("p");
    env.platform.insert(VolumeInfo {
        free_bytes: 1024,
        ..MockPlatform::removable(env.root.join("Photos"), "DEST", 9)
    });
    let err = env.run(&card, &project).unwrap_err();
    assert!(matches!(err, CoreError::InsufficientSpace { .. }), "{err}");
    assert!(snapshot(&project).is_empty(), "空间不足时不能开始拷贝");
}

#[test]
fn flat_layout_suffixes_duplicates() {
    let mut env = Env::new();
    env.cfg.layout = Layout::Flat;
    let dir = env.root.join("cards").join("F");
    for (p, c) in [
        ("DCIM/100A/X.JPG", "one"),
        ("DCIM/101A/X.JPG", "two"),
        ("DCIM/101A/Y.JPG", "y"),
    ] {
        let f = dir.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, c).unwrap();
    }
    let card = virtual_card(&dir, &env.cfg).unwrap();
    let project = env.project("p");
    let r = env.run(&card, &project).unwrap();
    assert!(r.all_verified());
    assert_eq!(fs::read_to_string(project.join("X.JPG")).unwrap(), "one");
    assert_eq!(fs::read_to_string(project.join("X_1.JPG")).unwrap(), "two");
    assert_eq!(fs::read_to_string(project.join("Y.JPG")).unwrap(), "y");
}

#[test]
fn other_hash_algorithms_work() {
    for alg in [
        cardcopy_core::config::HashAlgorithm::Xxh3,
        cardcopy_core::config::HashAlgorithm::Sha256,
    ] {
        let mut env = Env::new();
        env.cfg.hash_algorithm = alg;
        let card = env.card("A", small());
        let project = env.project("p");
        assert!(env.run(&card, &project).unwrap().all_verified(), "{alg:?}");
    }
}

/// 文字是不是这个词条（中文或英文任一种）生成的：词条里占位符之间的固定文字都出现在其中。
/// P12：给用户看的文字随界面语言变化，测试不依赖进程当前的语言。
fn from_key(text: &str, key: &str) -> bool {
    use cardcopy_core::i18n::{Lang, tr_in};
    [Lang::Zh, Lang::En].iter().any(|l| {
        tr_in(*l, key, &[])
            .split(['{', '}'])
            .step_by(2)
            .filter(|part| !part.trim().is_empty())
            .all(|part| text.contains(part))
    })
}
