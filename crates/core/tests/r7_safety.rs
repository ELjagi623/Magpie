//! P5 的反向用例：任何拿不准的情况都按「没有确认备份」处理。
//! - 素材卡自身（直接指向、硬链接、联接点、大小写和 `..` 绕路）永远不能当备份；
//! - 不支持绕过缓存读取的位置核实不通过；
//! - 靠续传日志沿用、本次插卡没重读的条目不算确认；
//! - 拷贝没跑完或有失败时整卡不能清；
//! - 换过介质、核实途中换卡、取消核实；
//! - 以前失败过的结论在重新核实通过后才解除。

mod p4_common;
mod p5_common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cardcopy_core::CoreError;
use cardcopy_core::card::virtual_card;
use cardcopy_core::clear::{
    ClearMode, ClearRequest, Hints, SessionBasis, UnconfirmedKind, code, evaluate,
};
use cardcopy_core::config::HashAlgorithm;
use cardcopy_core::import::{FaultInjection, FileAction, ImportOptions, run_import};
use cardcopy_core::plan::{UnknownPolicy, plan_single};
use cardcopy_core::scan::{ScanRules, join_rel};
use cardcopy_core::selection::CopyScope;
use cardcopy_core::verify::{VerifyItem, code as verify_code};
use cardcopy_core::verify_backup;
use cardcopy_platform::mock::MockPlatform;

use p4_common::{Env, pair_rels};
use p5_common::{Insertion, NEW_ONLY, kept, needs_ack};

fn item(env: &Env, rel: &str, candidates: Vec<PathBuf>) -> VerifyItem {
    let m = fs::metadata(env.card_file(rel)).unwrap();
    VerifyItem {
        marked: Vec::new(),
        rel: rel.into(),
        size: m.len(),
        modified: m.modified().unwrap(),
        candidates,
    }
}

/// 不管调用方给什么候选，卡上的东西都不算备份，而且连卡都不用读。
#[test]
fn the_card_itself_is_never_accepted_as_a_backup() {
    let env = Env::with_card(1);
    let rel = pair_rels(1)[0].clone();
    let card_file = env.card_file(&rel);
    // 另一个卡上文件，内容和它一模一样。
    let twin = env.card_dir().join("twin.jpg");
    fs::copy(&card_file, &twin).unwrap();
    let hardlink = env.storage().join("hardlink.jpg");
    fs::hard_link(&card_file, &hardlink).unwrap();
    let junction = env.storage().join("junction");
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(env.card_dir())
        .output()
        .unwrap();
    assert!(made.status.success(), "建联接点失败：{made:?}");
    let detour = env
        .storage()
        .join("..")
        .join("CARD")
        .join(rel.replace('/', "\\"));

    // 两种来源分开试：固定盘上的文件夹（这时只有路径和文件编号能挡住），和读卡器里的卡。
    // 顺序不能反：插上模拟卷之后同卷检查会替别的检查挡住。
    for as_volume in [false, true] {
        let card = if as_volume {
            p5_common::insert_card(&env)
        } else {
            virtual_card(&env.card_dir(), &env.cfg).unwrap()
        };
        for candidate in [
            card_file.clone(),
            twin.clone(),
            hardlink.clone(),
            join_rel(&junction, &rel),
            junction.join("twin.jpg"),
            detour.clone(),
        ] {
            let v = verify_backup(
                &card,
                &[item(&env, &rel, vec![candidate.clone()])],
                HashAlgorithm::Blake3,
                env.platform.as_ref(),
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .unwrap();
            assert!(
                v.confirmed.is_empty(),
                "{:?} {}",
                card.kind,
                candidate.display()
            );
            assert_eq!(
                v.failed[0].code,
                verify_code::ON_CARD,
                "{}",
                candidate.display()
            );
            assert_eq!((v.card_bytes_read, v.local_bytes_read), (0, 0));
        }
    }
    // 先删掉联接点本身，避免清理临时目录时顺着它走进去。
    fs::remove_dir(&junction).unwrap();
    assert!(card_file.is_file());
}

/// 存储根目录就在素材卡上：分类关掉对比，也没有任何可核实、可清除的东西。
#[test]
fn a_storage_root_on_the_card_confirms_nothing() {
    let mut env = Env::with_card(2);
    let inside = env.card_dir().join("backup");
    for rel in pair_rels(1) {
        let to = inside.join(rel.rsplit('/').next().unwrap());
        fs::create_dir_all(&inside).unwrap();
        fs::copy(env.card_file(&rel), to).unwrap();
    }
    env.cfg.default_root = Some(inside.clone());
    let index = cardcopy_core::library::IndexService::start(
        env.data(),
        inside,
        env.platform.clone(),
        Default::default(),
        |_| {},
    );
    assert!(index.wait_settled(p4_common::WAIT));
    let card = p5_common::insert_card(&env);
    let files = p4_common::analyze(&card, &env.cfg, &env.platform);
    let classes = env.classify_card(&card, &files, Some(&index));
    let basis = SessionBasis::new(card);
    assert!(
        cardcopy_core::clear::pending_verification(
            &basis,
            Some(&classes),
            &files,
            env.platform.as_ref(),
            true,
        )
        .is_empty()
    );
}

#[test]
fn a_location_that_cannot_bypass_the_cache_is_not_verified() {
    let env = Env::with_card(1);
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    env.platform.cached_only.lock().unwrap().push(env.storage());
    let v = s.verify(&env);
    assert!(v.confirmed.is_empty());
    assert!(
        v.failed.iter().all(|f| f.code == verify_code::CACHED),
        "{:?}",
        v.failed
    );
    let e = s.evaluate(&env, ClearMode::DeleteFiles, false).unwrap();
    assert_eq!(e.breakdown.clear.files, 0);
}

/// 同一张卡再插一次、拷进同一个文件夹：全部靠续传日志沿用，本次插卡两侧都没读过，
/// 不能直接清。
#[test]
fn entries_reused_from_the_journal_need_verification() {
    let env = Env::with_card(2);
    let index = env.index();
    let mut first = Insertion::new(&env, &index);
    first
        .copy(&env, "p", CopyScope::All, UnknownPolicy::Copy)
        .unwrap();
    assert!(
        first
            .evaluate(&env, ClearMode::QuickFormat, false)
            .unwrap()
            .decision
            .is_ok()
    );

    let mut again = Insertion::new(&env, &index);
    let report = again
        .copy(&env, "p", CopyScope::All, UnknownPolicy::Copy)
        .unwrap();
    assert!(report.all_verified(), "拷贝结果本身是通过的");
    assert_eq!(report.count(FileAction::AlreadyVerified), 4);
    assert!(report.entries.iter().all(|e| e.confirmed.is_none()));
    // 老入口（只凭报告）也一样不放行。
    let err = cardcopy_core::clear::plan_clear(
        &report,
        ClearMode::DeleteFiles,
        env.platform.as_ref(),
        &env.cfg,
    )
    .unwrap_err();
    assert_eq!(err.code(), code::NOTHING_COPIED);
    again.refresh(&env, &index);
    let e = again.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&e), [(UnconfirmedKind::NotVerified, 4)]);
    assert_eq!(again.verify(&env).confirmed.len(), 4);
    again.plan(&env, ClearMode::QuickFormat, false);
}

/// 最近一次拷贝失败或没跑完：即使之前已经确认过一些文件，删除模式也不能用（原 4.5 护栏）；
/// 格式化只提示，没拷成的算没有备份（R7.2）。
#[test]
fn an_unfinished_or_failed_copy_blocks_clearing() {
    let env = Env::with_card(2);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.copy(&env, "ok", CopyScope::All, UnknownPolicy::Copy)
        .unwrap();
    s.plan(&env, ClearMode::QuickFormat, false);

    // 有失败：某个文件读卡一直出错。
    let mut opts = ImportOptions::from_config(&env.cfg, env.data());
    let faults = FaultInjection::default();
    faults
        .read_errors
        .lock()
        .unwrap()
        .insert(pair_rels(1)[0].clone(), 99);
    opts.faults = Some(Arc::new(faults));
    let dir = env.local("failing");
    fs::create_dir_all(&dir).unwrap();
    let plan = plan_single(&s.card, &dir, &opts, env.platform.as_ref()).unwrap();
    let report = s.run(&env, &plan, &opts).unwrap();
    assert!(!report.all_verified());
    let err = s.evaluate(&env, ClearMode::DeleteFiles, false).unwrap_err();
    assert_eq!(err.code(), code::NOT_VERIFIED);
    // 失败的那个在「ok」里还有一份确认过的副本，不算没有备份。
    s.plan(&env, ClearMode::QuickFormat, false);
    fs::remove_dir_all(env.local("ok")).unwrap();
    let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&e), [(UnconfirmedKind::CopyFailed, 1)]);
    needs_ack(&env, e);

    // 取消。
    let dir = env.local("cancelled");
    fs::create_dir_all(&dir).unwrap();
    let opts = ImportOptions::from_config(&env.cfg, env.data());
    let plan = plan_single(&s.card, &dir, &opts, env.platform.as_ref()).unwrap();
    s.basis.begin_copy();
    let cancelled = run_import(
        &s.card,
        &plan,
        &opts,
        env.platform.as_ref(),
        &mut |_| {},
        &AtomicBool::new(true),
    );
    assert!(matches!(cancelled, Err(CoreError::Cancelled)));
    let err = s.evaluate(&env, ClearMode::DeleteFiles, false).unwrap_err();
    assert_eq!(err.code(), code::COPY_INCOMPLETE);
    let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(needs_ack(&env, e).breakdown.unbacked.files, 1);
    // 核实也不能绕过这个护栏。
    s.verify(&env);
    assert!(s.evaluate(&env, ClearMode::DeleteFiles, false).is_err());
    // 重新拷贝并全部通过后才解除。
    s.copy(&env, "ok", CopyScope::All, UnknownPolicy::Copy)
        .unwrap();
    s.plan(&env, ClearMode::QuickFormat, false);
}

#[test]
fn a_media_change_voids_everything_that_was_verified() {
    let env = Env::with_card(1);
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.verify(&env);
    let plan = s.plan(&env, ClearMode::QuickFormat, false);
    env.platform.bump_media_change(&env.card_dir());
    let err = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap_err();
    assert_eq!(err.code(), code::SESSION_ENDED);
    let err =
        cardcopy_core::clear::quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone())
            .unwrap_err();
    assert_eq!(err.code(), code::SESSION_ENDED);
    assert!(env.platform.formatted.lock().unwrap().is_empty());
}

/// 核实到一半换了卡：整个任务报错，不交出任何结果。取消则保留已经通过的部分。
#[test]
fn swapping_or_cancelling_during_verification() {
    let env = Env::with_card(3);
    env.copy_into("old");
    let index = env.index();
    let s = Insertion::new(&env, &index);
    let items = s.pending(&env);
    assert_eq!(items.len(), 6);

    // 每个文件读两次（卡、本地）：开始读第 3 个文件时取消。
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    *env.platform.on_verify_read.lock().unwrap() = Some(Box::new(move |n| {
        if n == 5 {
            flag.store(true, Ordering::Relaxed);
        }
    }));
    let v = verify_backup(
        &s.card,
        &items,
        HashAlgorithm::Blake3,
        env.platform.as_ref(),
        &cancel,
        &mut |_| {},
    )
    .unwrap();
    assert!(v.cancelled);
    assert_eq!((v.confirmed.len(), v.failed.len()), (2, 0));

    env.platform.verify_reads.lock().unwrap().clear();
    let platform = Arc::downgrade(&env.platform);
    let root = env.card_dir();
    *env.platform.on_verify_read.lock().unwrap() = Some(Box::new(move |n| {
        if n == 5 {
            platform.upgrade().unwrap().bump_media_change(&root);
        }
    }));
    let err = verify_backup(
        &s.card,
        &items,
        HashAlgorithm::Blake3,
        env.platform.as_ref(),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::CardContentChanged(_) | CoreError::CardRemoved(_)
        ),
        "{err}"
    );
}

/// 另一张卡（另一次插卡）的核实结果记不进来。
#[test]
fn results_from_another_card_session_are_ignored() {
    let env = Env::with_card(1);
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let mut v = {
        let items = s.pending(&env);
        verify_backup(
            &s.card,
            &items,
            HashAlgorithm::Blake3,
            env.platform.as_ref(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap()
    };
    assert_eq!(v.confirmed.len(), 2);
    v.card_session_id = Some(u64::MAX);
    s.basis
        .record_verification(&v, &ScanRules::for_card(&s.card, &env.cfg));
    assert!(s.basis.confirmations(&pair_rels(1)[0]).is_empty());
}

/// 没有分类信息（备份对比还没出来、出错、被丢掉）时全部算没有备份。
#[test]
fn without_classification_nothing_extra_is_clearable() {
    let env = Env::with_card(2);
    env.copy_into("old");
    let card = p5_common::insert_card(&env);
    let basis = SessionBasis::new(card.clone());
    let rules = ScanRules::for_card(&card, &env.cfg);
    let e = evaluate(
        &ClearRequest {
            basis: &basis,
            hints: &Hints::default(),
            current_rules: Some(&rules),
            mode: ClearMode::QuickFormat,
            include_culled: true,
        },
        env.platform.as_ref(),
        &env.cfg,
    )
    .unwrap();
    assert_eq!(e.breakdown.clear.files, 0);
    assert_eq!(needs_ack(&env, e).breakdown.unbacked.files, 4);
}

/// 弱身份卡（序列号 0）：核实通过后在读不到介质变化计数的读卡器上换了一张元数据一样
/// 的卡，执行前的抽样仍然发现。
#[test]
fn weak_card_swap_after_verification_is_caught_by_sampling() {
    let env = Env::with_card(2);
    env.copy_into("old");
    let index = env.index();
    let mut volume = MockPlatform::removable(env.card_dir(), "", 0);
    volume.media_change_count = None;
    env.platform.insert(volume);
    let cards = cardcopy_core::card::detect_cards(
        &cardcopy_platform::Platform::list_volumes(env.platform.as_ref()).unwrap(),
        &env.cfg,
    );
    let mut s = Insertion {
        card: cards[0].clone(),
        files: Vec::new(),
        classes: env.classify_card(&cards[0], &[], Some(&index)),
        basis: SessionBasis::new(cards[0].clone()),
    };
    s.refresh(&env, &index);
    assert!(s.card.identity_weak());
    assert_eq!(s.verify(&env).confirmed.len(), 4);
    let delete = s.plan(&env, ClearMode::DeleteFiles, false);
    let format = s.plan(&env, ClearMode::QuickFormat, false);
    for rel in pair_rels(1).iter().chain(&pair_rels(2)) {
        p4_common::rewrite_tail(&env.card_file(rel), true);
    }
    let before = p4_common::tree(&env.card_dir());
    let err = cardcopy_core::clear::delete_files(&delete, env.platform.as_ref(), &mut |_, _| {})
        .unwrap_err();
    assert_eq!(err.code(), code::CONTENT_MISMATCH, "{err}");
    let err =
        cardcopy_core::clear::quick_format(&format, env.platform.as_ref(), &mut env.cfg.clone())
            .unwrap_err();
    assert_eq!(err.code(), code::CONTENT_MISMATCH, "{err}");
    assert_eq!(p4_common::tree(&env.card_dir()), before);

    // 换上的卡连文件名都不同：确认过的一个都对不上，按换了卡阻止（不是「没有备份」）。
    fs::rename(env.card_dir().join("DCIM"), env.root.join("moved")).unwrap();
    p4_common::put_file(&env.card_dir(), "DCIM/100OTHER/A.JPG", b"other card", 5);
    let err = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap_err();
    assert_eq!(err.code(), code::DIFFERENT_CARD, "{err}");
    assert!(env.platform.formatted.lock().unwrap().is_empty());
}

/// 只拷新素材排除掉的文件不会因此变得可清除。
#[test]
fn being_out_of_scope_never_makes_a_file_clearable() {
    let env = Env::with_card(2);
    env.copy_into("old");
    cardcopy_core::fixture::media::put_fuji_pair(
        &env.card_dir(),
        3,
        &p4_common::spec(3),
        p4_common::PADDING,
    )
    .unwrap();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.copy(&env, "now", NEW_ONLY, UnknownPolicy::Copy).unwrap();
    s.refresh(&env, &index);
    let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!((e.breakdown.clear.files, e.breakdown.copied.files), (2, 2));
    assert_eq!(kept(&e), [(UnconfirmedKind::NotVerified, 4)]);
    needs_ack(&env, e);
}
