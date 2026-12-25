//! 第二轮 P2：一个拷贝任务写多个项目文件夹（P3 分组和 R2.9 的基础）。

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, virtual_card};
use cardcopy_core::config::Config;
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::import::{
    FileAction, ImportEvent, ImportOptions, ImportReport, Phase, SPACE_MARGIN, run_import,
};
use cardcopy_core::manifest;
use cardcopy_core::plan::Assign;
use cardcopy_core::plan::{CopyPlan, scan_for_copy};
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

    /// 10 张照片（RAW+JPG，2 个 XMP）在 DCIM，1 段视频和 2 个附属文件在 PRIVATE。
    fn card(&self) -> Card {
        let dir = self.root.join("card");
        generate_fake_card(
            &dir,
            &FakeCardSpec {
                photos: 10,
                photo_bytes: 64 * 1024,
                videos: 1,
                video_bytes: 300 * 1024,
                seed: 4,
            },
        )
        .unwrap();
        virtual_card(&dir, &self.cfg).unwrap()
    }

    fn target(&self, name: &str) -> PathBuf {
        let p = self.root.join("Photos").join(name);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn opts(&self) -> ImportOptions {
        ImportOptions::from_config(&self.cfg, self.root.join("data"))
    }

    /// 照片进「Day」，视频进「Film」。
    fn plan(&self, card: &Card) -> CopyPlan {
        let opts = self.opts();
        scan_for_copy(card, &opts.rules, &self.platform)
            .unwrap()
            .into_plan(
                vec![self.target("Day"), self.target("Film")],
                &opts,
                |file| Assign::Target(usize::from(file.rel.starts_with("PRIVATE/"))),
            )
            .unwrap()
    }

    fn run_with(
        &self,
        card: &Card,
        on_event: &mut dyn FnMut(&ImportEvent),
        cancel: &AtomicBool,
    ) -> cardcopy_core::Result<ImportReport> {
        let plan = self.plan(card);
        run_import(card, &plan, &self.opts(), &self.platform, on_event, cancel)
    }

    fn files(&self, name: &str) -> BTreeSet<String> {
        fn walk(base: &std::path::Path, dir: &std::path::Path, out: &mut BTreeSet<String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    out.insert(
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let dir = self.target(name);
        let mut out = BTreeSet::new();
        walk(&dir, &dir, &mut out);
        out
    }
}

#[test]
fn multi_target() {
    let env = Env::new();
    let card = env.card();
    let mut phases = Vec::new();
    let mut last_copy_total = 0;
    let report = env
        .run_with(
            &card,
            &mut |e| match e {
                ImportEvent::PhaseStarted(p) => phases.push(*p),
                ImportEvent::Progress(p) if p.phase == Phase::Verifying => {
                    last_copy_total = p.files_total;
                }
                _ => {}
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
    assert_eq!(last_copy_total, 25, "进度覆盖整个任务");

    // 报告按目标分组。
    let summaries = report.target_summaries();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].path, env.target("Day"));
    assert_eq!((summaries[0].files, summaries[0].verified_files), (22, 22));
    assert_eq!((summaries[1].files, summaries[1].verified_files), (3, 3));
    assert_eq!(
        summaries.iter().map(|s| s.bytes).sum::<u64>(),
        report.source_bytes
    );
    assert!(env.files("Day").iter().all(|f| f.starts_with("100TEST/")));
    assert_eq!(env.files("Day").len(), 22);
    assert!(env.files("Film").contains("PRIVATE/M4ROOT/CLIP/C0001.MP4"));
    assert_eq!(env.files("Film").len(), 3);
    for e in &report.entries {
        let copy = report.targets[e.target].join(e.dest.as_ref().unwrap());
        assert_eq!(
            fs::read(copy).unwrap(),
            fs::read(card.root.join(&e.source)).unwrap()
        );
    }

    // 一份清单覆盖两个目标。
    let sessions = manifest::list(&env.root.join("data")).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].1.targets.len(), 2);
    assert_eq!(
        sessions[0].1.files.iter().filter(|f| f.target == 1).count(),
        3
    );
}

#[test]
fn multi_target_cancel_then_resume_does_not_recopy() {
    let env = Env::new();
    let card = env.card();
    let cancel = AtomicBool::new(false);
    // 拷到第 24 个（第二个目标中途）时取消。
    let err = env
        .run_with(
            &card,
            &mut |e| {
                if let ImportEvent::Progress(p) = e
                    && p.phase == Phase::Copying
                    && p.files_done >= 24
                {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        )
        .unwrap_err();
    assert!(matches!(err, CoreError::Cancelled));
    let done = env.files("Day").len() + env.files("Film").len();
    assert!((24..=25).contains(&done), "{done}");
    let stamp = |name: &str| -> Vec<_> {
        env.files(name)
            .into_iter()
            .map(|f| {
                let m = fs::metadata(env.target(name).join(&f)).unwrap();
                (f, m.len(), m.created().unwrap())
            })
            .collect()
    };
    let before = (stamp("Day"), stamp("Film"));

    let report = env
        .run_with(&card, &mut |_| {}, &AtomicBool::new(false))
        .unwrap();
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.count(FileAction::Resumed), done, "已完成的不重拷");
    assert_eq!(report.count(FileAction::Copied), 25 - done);
    // 之前拷好的文件还是原来那个文件（创建时间没变），也没有多出副本。
    for old in before.0 {
        assert!(stamp("Day").contains(&old), "{old:?}");
    }
    for old in before.1 {
        assert!(stamp("Film").contains(&old), "{old:?}");
    }
    assert_eq!(env.files("Day").len() + env.files("Film").len(), 25);
}

#[test]
fn verification_failure_is_reported_per_target_and_retried() {
    let env = Env::new();
    let card = env.card();
    let victim = env.target("Film").join("PRIVATE/M4ROOT/CLIP/C0001.MP4");
    let report = env
        .run_with(
            &card,
            &mut |e| {
                if let ImportEvent::PhaseStarted(Phase::Verifying) = e {
                    let mut data = fs::read(&victim).unwrap();
                    data[7] ^= 1;
                    fs::write(&victim, data).unwrap();
                }
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    let summaries = report.target_summaries();
    assert_eq!((summaries[0].failed, summaries[1].failed), (0, 1));
    assert_eq!(report.failures[0].target, 1);

    let retry = env
        .run_with(&card, &mut |_| {}, &AtomicBool::new(false))
        .unwrap();
    assert!(retry.all_verified(), "{:?}", retry.failures);
    assert_eq!(retry.count(FileAction::Copied), 1);
    assert_eq!(env.files("Film").len(), 3);
}

#[test]
fn space_check_covers_the_whole_plan() {
    let env = Env::new();
    let card = env.card();
    let plan = env.plan(&card);
    let per_target = |t: usize| -> u64 {
        plan.items
            .iter()
            .filter(|i| i.target == t)
            .map(|i| i.src.size)
            .sum()
    };
    // 两个目标在同一个卷上：每个单独放得下，加起来放不下。
    let free = per_target(0).max(per_target(1)) + SPACE_MARGIN + 1024;
    assert!(free < plan.total_bytes() + SPACE_MARGIN);
    env.platform.insert(VolumeInfo {
        free_bytes: free,
        cluster_size: 0,
        ..MockPlatform::fixed(env.root.join("Photos"), "DEST", 9)
    });
    let err = run_import(
        &card,
        &plan,
        &env.opts(),
        &env.platform,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, CoreError::InsufficientSpace { .. }), "{err}");
    assert!(env.files("Day").is_empty() && env.files("Film").is_empty());
}

#[test]
fn invalid_plans_are_rejected_before_touching_anything() {
    let env = Env::new();
    let card = env.card();
    let opts = env.opts();
    let scan = || scan_for_copy(&card, &opts.rules, &env.platform).unwrap();
    let err = scan()
        .into_plan(vec![env.target("Day")], &opts, |_| Assign::Target(1))
        .unwrap_err();
    assert_eq!(err.code(), "import.invalid_plan");
    assert!(
        scan()
            .into_plan(vec![], &opts, |_| Assign::Target(0))
            .is_err()
    );

    // 任何一个目标在卡上，整个任务都拒绝。
    let on_card = card.root.join("backup");
    fs::create_dir_all(&on_card).unwrap();
    let plan = scan()
        .into_plan(vec![env.target("Day"), on_card.clone()], &opts, |_| {
            Assign::Target(0)
        })
        .unwrap();
    let err = run_import(
        &card,
        &plan,
        &opts,
        &env.platform,
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(matches!(err, CoreError::DestinationOnCard { .. }), "{err}");
    assert!(env.files("Day").is_empty());
    assert!(fs::read_dir(on_card).unwrap().next().is_none());
}
