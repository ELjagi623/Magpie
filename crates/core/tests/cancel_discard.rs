//! 取消拷贝并删除（`cardcopy_core::discard`）的护栏，暂停，以及取消和「以前拷过」分类的
//! 交互。全部在临时目录里进行。

mod p4_common;
mod p5_common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use cardcopy_core::CoreError;
use cardcopy_core::card::Card;
use cardcopy_core::classify::Category;
use cardcopy_core::clear::{ClearMode, UnconfirmedKind};
use cardcopy_core::control::CopyControl;
use cardcopy_core::discard::{DiscardReport, kept};
use cardcopy_core::fixture::media::put_fuji_pair;
use cardcopy_core::import::{
    CopyOutcome, ImportEvent, ImportOptions, Phase, run_import, run_import_controlled,
};
use cardcopy_core::plan::{CopyPlan, plan_single};
use cardcopy_core::records::{REVOKED_FILE, RecordSet, records_dir};
use p4_common::*;
use p5_common::*;

const PAIRS: u32 = 4;
/// 大于两倍的 64 KB：只改中间时快速指纹看不出来。
const BIG: usize = 200_000;
const FILES: usize = PAIRS as usize * 2;

struct Task {
    card: Card,
    plan: CopyPlan,
    opts: ImportOptions,
}

/// 整张卡拷进 `project`；文件夹不存在就新建，并像服务层那样告诉引擎是新建的。
fn task(env: &Env, card: Card, project: &str) -> Task {
    let dir = env.local(project);
    let mut opts = ImportOptions::from_config(&env.cfg, env.data());
    if !dir.exists() {
        fs::create_dir_all(&dir).unwrap();
        opts.new_targets.push(dir.clone());
    }
    let plan = plan_single(&card, &dir, &opts, env.platform.as_ref()).unwrap();
    Task { card, plan, opts }
}

impl Task {
    fn run(
        &self,
        env: &Env,
        control: &CopyControl,
        mut on_event: impl FnMut(&ImportEvent),
    ) -> cardcopy_core::Result<CopyOutcome> {
        run_import_controlled(
            &self.card,
            &self.plan,
            &self.opts,
            env.platform.as_ref(),
            &mut on_event,
            control,
        )
    }

    /// 全部拷完、正要开始校验时执行 `before`，然后取消。
    fn cancel_after_copying(&self, env: &Env, before: impl FnOnce()) -> DiscardReport {
        let control = CopyControl::new();
        let mut before = Some(before);
        discarded(self.run(env, &control, |e| {
            if *e == ImportEvent::PhaseStarted(Phase::Verifying) {
                before.take().unwrap()();
                assert!(control.cancel());
            }
        }))
    }

    /// 校验完 `n` 个文件时取消。
    fn cancel_after_verifying(&self, env: &Env, n: usize) -> DiscardReport {
        let control = CopyControl::new();
        discarded(self.run(env, &control, |e| {
            if let ImportEvent::Progress(p) = e
                && p.phase == Phase::Verifying
                && p.files_done == n
            {
                control.cancel();
            }
        }))
    }

    /// 老办法停下（保留已拷的），相当于拷到第 `n` 个时程序被关掉。
    fn interrupt_after(&self, env: &Env, n: usize) {
        let stop = AtomicBool::new(false);
        let result = run_import(
            &self.card,
            &self.plan,
            &self.opts,
            env.platform.as_ref(),
            &mut |e| {
                if let ImportEvent::Progress(p) = e
                    && p.phase == Phase::Copying
                    && p.files_done == n
                {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            },
            &stop,
        );
        assert!(matches!(result, Err(CoreError::Cancelled)));
    }
}

fn discarded(result: cardcopy_core::Result<CopyOutcome>) -> DiscardReport {
    match result.unwrap() {
        CopyOutcome::Discarded(report) => report,
        CopyOutcome::Finished(_) => panic!("应当按取消处理"),
    }
}

fn kept_codes(r: &DiscardReport) -> Vec<(&str, &'static str)> {
    let mut out: Vec<_> = r.kept.iter().map(|k| (k.source.as_str(), k.code)).collect();
    out.sort();
    out
}

fn local_of(env: &Env, project: &str, card_rel: &str) -> PathBuf {
    env.local(&format!("{project}/{}", &card_rel["DCIM/".len()..]))
}

fn copied_records(env: &Env) -> usize {
    RecordSet::load(&env.data()).unwrap().copied_len()
}

#[test]
fn cancel_removes_exactly_what_this_task_wrote() {
    let env = Env::with_card(PAIRS);
    // 开始之前项目文件夹里就有：用户自己的文件，和卡上内容完全相同的一个文件。
    let [same, _] = pair_rels(1);
    env.manual_copy(&same, &format!("P/{}", &same["DCIM/".len()..]));
    fs::write(env.local("P/notes.txt"), b"mine").unwrap();
    fs::create_dir_all(env.local("P/empty")).unwrap();
    let card_before = tree(&env.card_dir());
    let before = tree(&env.storage());

    for verified in [0, 3, FILES] {
        let t = task(&env, env.card(), "P");
        let report = if verified == 0 {
            t.cancel_after_copying(&env, || {
                assert_eq!(tree(&env.local("P")).len(), 3 + FILES);
            })
        } else {
            t.cancel_after_verifying(&env, verified)
        };
        assert_eq!(report.deleted_files, FILES - 1, "内容相同跳过的那个不能删");
        assert!(report.kept.is_empty(), "{:?}", report.kept);
        assert_eq!(tree(&env.storage()), before, "校验了 {verified} 个后取消");
        assert_eq!(
            copied_records(&env),
            usize::from(verified == FILES || verified == 3)
        );
        // 「内容相同跳过」的那个是真的在电脑上，校验过的记录可以留着；清掉以便下一轮比较。
        let _ = fs::remove_dir_all(records_dir(&env.data()));
    }
    assert_eq!(tree(&env.card_dir()), card_before, "卡上什么都没变");
    let manifests = env.data().join("sessions");
    assert!(!manifests.exists() || tree(&manifests).values().all(|(size, ..)| *size == 0));
}

#[test]
fn a_half_written_file_is_removed_too() {
    let env = Env::new();
    put_pairs(&env, 1, 150 * 1024 * 1024);
    let t = task(&env, env.card(), "New");
    let control = CopyControl::new();
    let report = discarded(t.run(&env, &control, |e| {
        if let ImportEvent::Progress(p) = e
            && p.phase == Phase::Copying
            && p.files_done == 0
            && p.bytes_done > 0
        {
            let part = p.current_dest.as_ref().unwrap();
            assert!(cardcopy_core::import::part_path(part).is_file());
            control.cancel();
        }
    }));
    assert_eq!((report.deleted_files, report.kept.len()), (0, 0));
    assert!(
        tree(&env.storage()).is_empty(),
        "为这次任务新建的文件夹也要去掉"
    );
}

#[test]
fn folders_go_only_when_new_and_empty() {
    let env = Env::with_card(1);
    let report = task(&env, env.card(), "A").cancel_after_copying(&env, || {});
    assert_eq!((report.deleted_files, report.removed_folders), (2, 2));
    assert!(!env.local("A").exists());

    // 拷贝期间用户往新文件夹里放了东西：文件夹留下。
    let report = task(&env, env.card(), "B").cancel_after_copying(&env, || {
        fs::write(env.local("B/mine.txt"), b"x").unwrap();
    });
    assert_eq!((report.deleted_files, report.removed_folders), (2, 1));
    assert_eq!(fs::read_dir(env.local("B")).unwrap().count(), 1);

    // 本来就有的空文件夹不算我们的。
    fs::create_dir_all(env.local("C/104_FUJI")).unwrap();
    let report = task(&env, env.card(), "C").cancel_after_copying(&env, || {});
    assert_eq!((report.deleted_files, report.removed_folders), (2, 0));
    assert!(env.local("C/104_FUJI").is_dir());
}

/// 写完之后被动过的、换成别的文件的、卡上原片对不上的，一律保留并说明原因。
#[test]
fn anything_that_no_longer_matches_is_kept() {
    let env = Env::new();
    put_pairs(&env, 6, BIG);
    let t = task(&env, env.card(), "P");
    let rel = |n: u32| pair_rels(n)[0].clone();
    let local = |n: u32| local_of(&env, "P", &rel(n));
    let report = t.cancel_after_copying(&env, || {
        // 1：改了内容，修改时间也变了。
        rewrite_tail(&local(1), false);
        // 2：改了中间的内容，大小、修改时间都还原（快速指纹也看不出来）。
        flip_middle_keeping_time(&local(2));
        // 3：内容、大小、时间都一样，但已经是另一个文件。
        let copy = local(3).with_extension("tmp");
        fs::copy(local(3), &copy).unwrap();
        fs::remove_file(local(3)).unwrap();
        fs::rename(&copy, local(3)).unwrap();
        // 4：卡上原片没了。5：卡上原片换了内容。
        fs::remove_file(env.card_file(&rel(4))).unwrap();
        rewrite_tail(&env.card_file(&rel(5)), true);
        // 6：用户自己先删了。
        fs::remove_file(local(6)).unwrap();
    });
    assert_eq!(
        kept_codes(&report),
        [
            (rel(1).as_str(), kept::CHANGED),
            (rel(2).as_str(), kept::CHANGED),
            (rel(3).as_str(), kept::CHANGED),
            (rel(4).as_str(), kept::ORIGINAL_DIFFERS),
            (rel(5).as_str(), kept::ORIGINAL_DIFFERS),
        ]
    );
    for n in 1..=5 {
        assert!(local(n).is_file(), "{n}");
    }
    assert_eq!((report.deleted_files, report.already_gone), (6, 1));
}

/// 只有属性被碰过（杀毒、索引软件会这样）：内容完整读一遍还是那份，就照常删。
#[test]
fn a_touched_attribute_alone_does_not_keep_the_file() {
    let env = Env::with_card(1);
    let t = task(&env, env.card(), "P");
    let path = local_of(&env, "P", &pair_rels(1)[0]);
    let report = t.cancel_after_copying(&env, || {
        std::thread::sleep(Duration::from_millis(20));
        cardcopy_platform::set_hidden(&path, true).unwrap();
        cardcopy_platform::set_hidden(&path, false).unwrap();
    });
    assert_eq!((report.deleted_files, report.kept.len()), (2, 0));
}

/// 目标文件夹里的一层被换成了指向别处的联接点：绝不顺着它去删别处的文件。
#[cfg(windows)]
#[test]
fn a_junction_in_the_way_is_never_followed() {
    let env = Env::with_card(1);
    let elsewhere = env.root.join("elsewhere");
    let folder = env.local("P/104_FUJI");
    let report = task(&env, env.card(), "P").cancel_after_copying(&env, || {
        fs::rename(&folder, &elsewhere).unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&folder)
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
    });
    assert_eq!(report.deleted_files, 0);
    assert!(report.kept.iter().all(|k| k.code == kept::NOT_PLAIN));
    assert_eq!(report.kept.len(), 2);
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 2);
    assert!(folder.exists(), "联接点本身也不动");
}

#[test]
fn nothing_is_deleted_once_the_card_is_gone() {
    let env = Env::with_card(2);
    let card = insert_card(&env);
    let t = task(&env, card, "P");
    let report = t.cancel_after_copying(&env, || env.platform.remove(&env.card_dir()));
    assert_eq!(report.deleted_files, 0);
    assert_eq!(report.kept.len(), 4);
    assert!(report.kept.iter().all(|k| k.code == kept::CARD_GONE));
    assert_eq!(fs::read_dir(env.local("P/104_FUJI")).unwrap().count(), 4);
}

/// 拷贝记录作废不了就一个都不删：不能留下「文件没了、记录还说拷过」。
#[test]
fn nothing_is_deleted_when_the_records_cannot_be_revoked() {
    let env = Env::with_card(2);
    fs::create_dir_all(records_dir(&env.data()).join(REVOKED_FILE)).unwrap();
    let report = task(&env, env.card(), "P").cancel_after_copying(&env, || {});
    assert_eq!(report.deleted_files, 0);
    assert_eq!(report.kept.len(), 4);
    assert!(report.kept.iter().all(|k| k.code == kept::RECORDS_FAILED));
    assert_eq!(fs::read_dir(env.local("P/104_FUJI")).unwrap().count(), 4);
}

/// 续传同一个任务时取消：之前中断时写下的也一起删；做完的任务留下的不删。
#[test]
fn an_interrupted_run_belongs_to_the_task_but_a_finished_one_does_not() {
    let env = Env::with_card(PAIRS);
    task(&env, env.card(), "P").interrupt_after(&env, 3);
    assert_eq!(fs::read_dir(env.local("P/104_FUJI")).unwrap().count(), 3);

    let again = task(&env, env.card(), "P");
    let control = CopyControl::new();
    let mut seen = None;
    let report = discarded(again.run(&env, &control, |e| {
        if let ImportEvent::Progress(p) = e
            && p.phase == Phase::Copying
            && p.files_done == 5
        {
            seen = Some(control.written());
            control.cancel();
        }
    }));
    let seen = seen.unwrap();
    assert_eq!((seen.files, seen.earlier_files), (5, 3));
    assert_eq!(report.deleted_files, 5);
    assert!(
        !env.local("P").exists(),
        "项目文件夹也是这个任务第一次运行时建的"
    );

    // 做完一次；卡上又多了两个文件，再拷到同一个项目然后取消：只删新的两个。
    task(&env, env.card(), "P")
        .run(&env, &CopyControl::new(), |_| {})
        .unwrap();
    let finished = tree(&env.storage());
    put_fuji_pair(&env.card_dir(), PAIRS + 1, &spec(PAIRS + 1), PADDING).unwrap();
    let report = task(&env, env.card(), "P").cancel_after_verifying(&env, FILES + 2);
    assert_eq!(report.deleted_files, 2);
    assert_eq!(tree(&env.storage()), finished);
}

/// 旧版本写的续传日志没有「谁新建的」标记：宁可留下，绝不删。
#[test]
fn files_from_an_old_journal_are_never_deleted() {
    let env = Env::with_card(2);
    task(&env, env.card(), "P").interrupt_after(&env, 2);
    for entry in fs::read_dir(env.data().join("journals")).unwrap() {
        let path = entry.unwrap().path();
        let old: String = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter(|l| l.contains(r#""t":"copied""#))
            .map(|l| {
                let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
                v.as_object_mut().unwrap().remove("written").unwrap();
                format!("{v}\n")
            })
            .collect();
        fs::write(&path, old).unwrap();
    }
    let report = task(&env, env.card(), "P").cancel_after_copying(&env, || {});
    assert_eq!(report.deleted_files, 2, "只删这次新拷的");
    assert_eq!(fs::read_dir(env.local("P/104_FUJI")).unwrap().count(), 2);
}

/// A 和 C 的交互：取消掉的拷贝不算「以前拷过」；以前真拷过的照样算。
#[test]
fn a_cancelled_copy_is_not_remembered_as_copied_before() {
    let env = Env::with_card(PAIRS);
    let index = env.index();
    // 1、2 号以前真的拷过，后来在资源管理器里删了。
    let card = env.card();
    let dir = env.local("Old");
    fs::create_dir_all(&dir).unwrap();
    let opts = ImportOptions::from_config(&env.cfg, env.data());
    let mut plan = plan_single(&card, &dir, &opts, env.platform.as_ref()).unwrap();
    plan.items.truncate(4);
    run_import(
        &card,
        &plan,
        &opts,
        env.platform.as_ref(),
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    index.refresh(&[env.storage()]);
    assert!(index.wait_settled(WAIT));
    let expected: Vec<String> = plan.items.iter().map(|i| i.src.rel.clone()).collect();
    assert_eq!(
        rels_in(&env.classify(&index), Category::CopiedBefore),
        expected
    );

    // 整张卡再拷一遍，全部校验完（记录都写了）才取消。
    let report = task(&env, env.card(), "Again").cancel_after_verifying(&env, FILES);
    assert_eq!(report.deleted_files, FILES);
    index.refresh(&[env.storage()]);
    assert!(index.wait_settled(WAIT));
    let c = env.classify(&index);
    assert_eq!(
        rels_in(&c, Category::CopiedBefore),
        expected,
        "以前那次的记录还在"
    );
    assert_eq!(c.total(Category::New).0, FILES - 4, "取消掉的仍是新素材");

    // 取消之后重新拷一遍，一切照常。
    env.copy_into("Final");
    index.refresh(&[env.storage()]);
    assert!(index.wait_settled(WAIT));
    assert_all(&env.classify(&index), Category::BackedUp);
}

/// 「以前拷过、找不到了」绝不影响清卡：等于没有备份。
#[test]
fn copied_before_never_allows_clearing() {
    let env = Env::with_card(2);
    env.copy_into("P");
    fs::remove_dir_all(env.local("P")).unwrap();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_all(&s.classes, Category::CopiedBefore);
    assert!(s.pending(&env).is_empty(), "没有本地文件可核实");
    // 卡上再加两张新的，只拷新素材。
    put_fuji_pair(&env.card_dir(), 3, &spec(3), PADDING).unwrap();
    s.refresh(&env, &index);
    let report = s
        .copy(
            &env,
            "New",
            NEW_ONLY,
            cardcopy_core::plan::UnknownPolicy::Copy,
        )
        .unwrap();
    assert_eq!(report.entries.len(), 2);
    let e = s.evaluate(&env, ClearMode::DeleteFiles, true).unwrap();
    assert_eq!(kept(&e), [(UnconfirmedKind::NewNotCopied, 4)]);
    let format = s.evaluate(&env, ClearMode::QuickFormat, true).unwrap();
    p5_common::needs_ack(&env, format);
}

#[test]
fn pause_holds_everything_and_does_not_count_as_time() {
    let env = Env::with_card(PAIRS);
    let t = task(&env, env.card(), "P");
    let control = Arc::new(CopyControl::new());
    let started = Instant::now();
    let mut held = Vec::new();
    let mut last = 0.0;
    let outcome = t
        .run(&env, &Arc::clone(&control), |e| match e {
            ImportEvent::Progress(p) => {
                last = p.elapsed_secs;
                if p.phase == Phase::Copying && p.files_done == 2 && held.is_empty() {
                    control.pause();
                }
            }
            ImportEvent::Paused(true) => {
                held.push(tree(&env.storage()).len());
                let control = Arc::clone(&control);
                std::thread::spawn(move || {
                    control.wait_held(Duration::from_secs(10));
                    std::thread::sleep(Duration::from_millis(1200));
                    assert!(control.is_paused());
                    assert!(control.resume());
                });
            }
            ImportEvent::Paused(false) => held.push(tree(&env.storage()).len()),
            _ => {}
        })
        .unwrap();
    let CopyOutcome::Finished(report) = outcome else {
        panic!("继续后应当拷完")
    };
    assert!(report.all_verified());
    assert_eq!(held, [4, 4], "停着的时候什么都没写");
    let wall = started.elapsed().as_secs_f64();
    assert!(wall > 1.2 && last < wall - 1.0, "{last} / {wall}");
    assert!(!control.cancel(), "做完之后取消不了");
    assert_eq!(
        fs::read_dir(env.local("P/104_FUJI")).unwrap().count(),
        FILES
    );
}

#[test]
fn pulling_the_card_while_paused_aborts_and_keeps_the_files() {
    let env = Env::with_card(PAIRS);
    let t = task(&env, insert_card(&env), "P");
    let control = CopyControl::new();
    let mut paused = false;
    let result = t.run(&env, &control, |e| match e {
        ImportEvent::Progress(p) if p.phase == Phase::Copying && p.files_done == 2 && !paused => {
            paused = true;
            control.pause();
        }
        ImportEvent::Paused(true) => env.platform.remove(&env.card_dir()),
        _ => {}
    });
    assert!(matches!(result, Err(CoreError::CardRemoved(_))));
    assert_eq!(fs::read_dir(env.local("P/104_FUJI")).unwrap().count(), 2);

    // 插回来接着拷。
    let t = task(&env, insert_card(&env), "P");
    let CopyOutcome::Finished(report) = t.run(&env, &CopyControl::new(), |_| {}).unwrap() else {
        panic!("应当拷完")
    };
    assert!(report.all_verified());
    assert_eq!(report.count(cardcopy_core::import::FileAction::Resumed), 2);
}
