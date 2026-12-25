//! P5-8（R3.10）和清卡审查 M1（第二轮 P10，DS7 / DS8）：「备份过、已在选片中删除」的文件
//! 要用户单独勾选才纳入清除范围；确认框带数量和「电脑上已没有这些照片的副本」的文案
//! 代码。
//!
//! 删除记录由**软件的删除流程**写出（`cardcopy_core::recycle`，回收站是模拟的），另有
//! 反向用例用手写 / 改过的记录验证它们一律不放行；放行时执行前完整读卡比对哈希。

mod p4_common;
mod p5_common;

use std::fs;
use std::path::PathBuf;

use cardcopy_core::card::detect_cards;
use cardcopy_core::classify::Category;
use cardcopy_core::clear::{
    ClearGround, ClearMode, SessionBasis, UnconfirmedKind, code, delete_files, quick_format,
};
use cardcopy_core::media::MediaKind;
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::records::{CULLED_FILE, CulledRecord, records_dir};
use cardcopy_core::recycle::{Deletion, Role, Status, Target};
use cardcopy_core::selection::CopyScope;
use cardcopy_platform::Platform;
use cardcopy_platform::mock::MockPlatform;

use p4_common::{Env, pair_rels, put_pairs, rewrite_tail};
use p5_common::{Insertion, NEW_ONLY, SERIAL, flip_middle_keeping_time, kept, needs_ack, planned};

/// 用软件的删除流程删掉存储根目录里的这些文件（模拟回收站）。
fn delete_local(env: &Env, rels: &[String]) {
    env.platform
        .set_recycle(|r| r.dir = Some(env.root.join("bin")));
    let targets: Vec<Target> = rels
        .iter()
        .map(|rel| {
            let path = env.local(rel);
            Target::of(&path, rel, MediaKind::of_name(rel), Role::Selected).unwrap()
        })
        .collect();
    let records = env.records.load(&env.data()).unwrap();
    let storage = [env.storage()];
    let report = Deletion {
        platform: env.platform.as_ref(),
        data_dir: &env.data(),
        storage_roots: &storage,
        records: Some(&records),
        locked: &mut |_| None,
    }
    .run(&targets)
    .unwrap();
    assert_eq!(
        report.count(Status::Deleted),
        rels.len(),
        "{:?}",
        report.items
    );
    assert_eq!((report.culled, report.record_failures), (rels.len(), 0));
}

/// 在序列号为 `serial` 的卡上拷三对照片，再在「选片里」删掉第 2 对。返回环境；卡仍按
/// 这个序列号登记着。
fn culled_card_with(serial: u32, delete: &[u32]) -> Env {
    let env = Env::new();
    put_pairs(&env, 3, 200_000);
    let index = env.index();
    let mut s = insert(&env, serial, &index);
    s.copy(&env, "old", NEW_ONLY, UnknownPolicy::Copy).unwrap();
    drop(index);
    let rels: Vec<String> = delete
        .iter()
        .flat_map(|&n| pair_rels(n))
        .map(|rel| format!("old/104_FUJI/{}", rel.rsplit('/').next().unwrap()))
        .collect();
    delete_local(&env, &rels);
    env
}

fn culled_card() -> Env {
    culled_card_with(SERIAL, &[2])
}

/// 插上序列号为 `serial` 的卡并分析、分类。
fn insert(env: &Env, serial: u32, index: &cardcopy_core::library::IndexService) -> Insertion {
    if serial == SERIAL {
        return Insertion::new(env, index);
    }
    env.platform
        .insert(MockPlatform::removable(env.card_dir(), "SD", serial));
    let card = detect_cards(&env.platform.list_volumes().unwrap(), &env.cfg)
        .into_iter()
        .next()
        .expect("应识别出卡");
    let mut s = Insertion::empty(card.clone(), SessionBasis::new(card));
    s.refresh(env, index);
    s
}

fn culled_records(env: &Env) -> Vec<CulledRecord> {
    fs::read_to_string(records_dir(&env.data()).join(CULLED_FILE))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn write_records(env: &Env, records: &[CulledRecord]) {
    let text: String = records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap() + "\n")
        .collect();
    fs::write(records_dir(&env.data()).join(CULLED_FILE), text).unwrap();
}

fn card_paths(env: &Env, n: u32) -> Vec<PathBuf> {
    pair_rels(n).iter().map(|r| env.card_file(r)).collect()
}

#[test]
fn the_deletion_writes_the_verified_hash_card_and_session() {
    let env = culled_card();
    let records = env.records.load(&env.data()).unwrap();
    let written = culled_records(&env);
    assert_eq!(written.len(), 2);
    for r in &written {
        let copy = records
            .all_copied()
            .find(|c| c.card == r.card)
            .expect("每条删除记录都对得上一条拷贝记录");
        assert_eq!(r.full_hash.as_deref(), Some(copy.full_hash.as_str()));
        assert_eq!(r.alg.as_deref(), Some(copy.alg.as_str()));
        assert_eq!(r.session_id.as_deref(), Some(copy.session_id.as_str()));
        assert_eq!(r.card_fingerprint.as_deref(), Some("vol-5D500005"));
        assert!(records.culled_proof(r).is_some());
    }
}

#[test]
fn culled_files_need_their_own_tick() {
    let env = culled_card();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let [jpg2, raf2] = pair_rels(2);
    assert_eq!(s.classes.total(Category::Culled).0, 2);
    assert_eq!(s.verify(&env).confirmed.len(), 4);

    // 默认不拷回；用户可以选择拷回。
    let back = CopyScope::NewOnly {
        include_suspect: false,
        include_culled: true,
        include_copied_before: false,
    };
    let f = s.files.iter().find(|f| f.rel == jpg2).unwrap();
    assert!(s.selection(NEW_ONLY).excludes_analyzed(f));
    assert!(!s.selection(back).excludes_analyzed(f));

    // 不勾选：不在清除范围；格式化算作没有备份，数量单列。
    let off = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(off.breakdown.culled.files, 2);
    assert!(!off.breakdown.culled_included);
    assert_eq!(kept(&off), [(UnconfirmedKind::Culled, 2)]);
    needs_ack(&env, off);
    let plan = s.plan(&env, ClearMode::DeleteFiles, false);
    assert!(!planned(&plan).contains(&jpg2) && !planned(&plan).contains(&raf2));
    assert_eq!(plan.files.len(), 4);

    // 勾选后才在范围里。
    let on = s.plan(&env, ClearMode::DeleteFiles, true);
    assert_eq!(on.files.len(), 6);
    assert!(on.breakdown.culled_included);
    assert_eq!(
        (on.breakdown.culled.files, on.breakdown.clear.files),
        (2, 6)
    );
    assert_eq!(
        on.files
            .iter()
            .filter(|f| matches!(f.ground, ClearGround::Culled { .. }))
            .count(),
        2
    );
    assert_eq!(code::CULLED_NOTE, "clear.culled.no_local_copy");
    // 显式取中文词条比较（P12：不依赖进程当前语言）。
    assert!(
        cardcopy_core::i18n::tr_in(cardcopy_core::i18n::Lang::Zh, code::CULLED_NOTE, &[])
            .contains("没有本地副本")
    );
    // 格式化没有单独勾选这一说：始终算没有备份，由同一个确认项放行。
    let format = s.evaluate(&env, ClearMode::QuickFormat, true).unwrap();
    assert!(!format.breakdown.culled_included);
    assert_eq!(kept(&format), [(UnconfirmedKind::Culled, 2)]);
    needs_ack(&env, format);

    env.platform.card_reads.lock().unwrap().clear();
    let done = delete_files(&on, env.platform.as_ref(), &mut |_, _| {}).unwrap();
    assert_eq!((done.deleted, done.skipped.len()), (6, 0));
    // 删过的两个是完整读卡核对过才删的。
    let reads = env.platform.card_reads.lock().unwrap().clone();
    for path in card_paths(&env, 2) {
        assert!(reads.contains(&path), "{}: {reads:?}", path.display());
    }
}

/// 勾选了，但执行前卡上这个文件已经不是删除记录里的那个内容：不清。
#[test]
fn a_culled_file_that_changed_is_kept() {
    let env = culled_card();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.verify(&env);
    let delete = s.plan(&env, ClearMode::DeleteFiles, true);
    let [jpg2, _] = pair_rels(2);
    // 大小、修改时间都没变，内容变了。
    rewrite_tail(&env.card_file(&jpg2), true);

    let done = delete_files(&delete, env.platform.as_ref(), &mut |_, _| {}).unwrap();
    assert_eq!(done.deleted, 5);
    assert_eq!(done.skipped.len(), 1);
    assert!(env.card_file(&jpg2).is_file());
}

/// M1：只改中间的内容，大小、修改时间、首尾（快速指纹）都和删过的那份一样。只有完整读卡
/// 才发现得了，删除模式保留它。
#[test]
fn same_head_and_tail_with_a_different_middle_is_kept() {
    let env = culled_card();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.verify(&env);
    let [_, raf2] = pair_rels(2);
    let on_card = env.card_file(&raf2);
    // 分析和生成计划之后才改（模拟坏块 / 位翻转 / 被换过的卡）。
    let delete = s.plan(&env, ClearMode::DeleteFiles, true);
    let quick = cardcopy_core::quickkey::quick_key_of_file(&on_card).unwrap();
    flip_middle_keeping_time(&on_card);
    assert_eq!(
        cardcopy_core::quickkey::quick_key_of_file(&on_card).unwrap(),
        quick,
        "快速指纹看不出这个改动"
    );

    let done = delete_files(&delete, env.platform.as_ref(), &mut |_, _| {}).unwrap();
    assert_eq!((done.deleted, done.skipped.len()), (5, 1), "{done:?}");
    assert_eq!(done.skipped[0].0, raf2);
    assert!(on_card.is_file());
}

/// M1：缺完整哈希、算法、卡指纹或会话号的记录，以及对不上任何拷贝记录的记录，勾选了也
/// 一律不放行。
#[test]
fn incomplete_or_unbacked_records_never_release_a_file() {
    type Tamper = (&'static str, fn(&mut CulledRecord));
    let cases: [Tamper; 7] = [
        ("没有完整哈希（旧格式、手写）", |r| {
            r.full_hash = None
        }),
        ("完整哈希是空串", |r| {
            r.full_hash = Some(String::new())
        }),
        ("没有算法", |r| r.alg = None),
        ("没有卡指纹", |r| r.card_fingerprint = None),
        ("没有会话号", |r| r.session_id = None),
        ("哈希对不上任何拷贝记录", |r| {
            r.full_hash = Some("0".repeat(64))
        }),
        ("会话号对不上任何拷贝记录", |r| {
            r.session_id = Some("hand-written".into())
        }),
    ];
    let env = culled_card();
    let original = culled_records(&env);
    for (what, tamper) in cases {
        let mut records = original.clone();
        records.iter_mut().for_each(tamper);
        write_records(&env, &records);
        let env_records = env.records.load(&env.data()).unwrap();
        assert!(
            records
                .iter()
                .all(|r| env_records.culled_proof(r).is_none()),
            "{what}"
        );
        let index = env.index();
        let mut s = Insertion::new(&env, &index);
        // 仍然归到「删过的」（默认不重拷）……
        assert_eq!(s.classes.total(Category::Culled).0, 2, "{what}");
        s.verify(&env);
        // ……但清卡按没确认处理。
        let e = s.evaluate(&env, ClearMode::QuickFormat, true).unwrap();
        assert_eq!(e.breakdown.culled.files, 0, "{what}");
        assert_eq!(kept(&e), [(UnconfirmedKind::NotVerified, 2)], "{what}");
        needs_ack(&env, e);
        let plan = s.plan(&env, ClearMode::DeleteFiles, true);
        assert_eq!(plan.files.len(), 4, "{what}");
        assert!(
            plan.files
                .iter()
                .all(|f| matches!(f.ground, ClearGround::Backup { .. })),
            "{what}"
        );
    }
}

/// M1：记录是别的卡写的（卡指纹不同）：这张卡上同路径、同样子的文件算新素材，不放行。
#[test]
fn a_record_of_another_card_does_not_count() {
    let env = culled_card();
    let index = env.index();
    let mut s = insert(&env, 0x1111_2222, &index);
    assert_eq!(s.classes.total(Category::Culled).0, 0);
    s.verify(&env);
    let e = s.evaluate(&env, ClearMode::QuickFormat, true).unwrap();
    assert_eq!(e.breakdown.culled.files, 0);
    needs_ack(&env, e);
}

/// M1：本地文件在删除前已经被改过内容（不是拷过、校验过的那份了）：删掉它不写删除记录。
#[test]
fn deleting_a_changed_local_file_records_nothing() {
    let env = Env::new();
    put_pairs(&env, 1, 200_000);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.copy(&env, "old", NEW_ONLY, UnknownPolicy::Copy).unwrap();
    drop(index);
    let rels = ["old/104_FUJI/DSCF0001.RAF".to_string()];
    flip_middle_keeping_time(&env.local(&rels[0]));
    env.platform
        .set_recycle(|r| r.dir = Some(env.root.join("bin")));
    let target = Target::of(
        &env.local(&rels[0]),
        &rels[0],
        MediaKind::Raw,
        Role::Selected,
    );
    let records = env.records.load(&env.data()).unwrap();
    let storage = [env.storage()];
    let report = Deletion {
        platform: env.platform.as_ref(),
        data_dir: &env.data(),
        storage_roots: &storage,
        records: Some(&records),
        locked: &mut |_| None,
    }
    .run(&[target.unwrap()])
    .unwrap();
    assert_eq!(report.count(Status::Deleted), 1);
    assert_eq!(report.culled, 0);
    assert!(!records_dir(&env.data()).join(CULLED_FILE).exists());
}

/// 弱身份卡上整张卡都是删过的文件：没有可抽样的「已确认」文件，全部算没有备份；用户确认
/// 后格式化，不再为它们逐个完整读卡（反正没有备份可对，读一遍只是让人等）。
#[test]
fn weak_card_of_culled_files_formats_after_confirmation_without_reading() {
    let env = culled_card_with(0, &[1, 2, 3]);
    let index = env.index();
    let s = insert(&env, 0, &index);
    assert!(s.card.identity_weak());
    assert_eq!(s.classes.total(Category::Culled).0, 6);
    let mut plan = needs_ack(
        &env,
        s.evaluate(&env, ClearMode::QuickFormat, true).unwrap(),
    );
    assert_eq!(plan.breakdown.unbacked.files, 6);
    env.platform.card_reads.lock().unwrap().clear();
    plan.acknowledge_unbacked();
    quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
    assert!(env.platform.card_reads.lock().unwrap().is_empty());
    assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
}
