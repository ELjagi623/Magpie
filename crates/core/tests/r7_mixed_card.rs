//! P5-3：混合卡的整卡清卡判定。一张卡上同时有：本次拷贝的、之前备份的、内容不一致的、
//! 没拷的新素材、分组时本次不拷的、相机管理文件、跳过的不认识文件。格式化要用户明确确认，
//! 各项数量与构造一致；删除模式只删「本次拷贝」和「已核实」两类，其余逐字节、修改时间
//! 都不变。只用模拟平台和临时目录。

mod p4_common;
mod p5_common;

use std::collections::BTreeSet;

use cardcopy_core::clear::{
    ClearGround, ClearMode, ConfirmSource, UnconfirmedKind, code, delete_files, quick_format,
};
use cardcopy_core::fixture::media::{ExifSpec, put_fuji_pair};
use cardcopy_core::plan::UnknownPolicy;

use p4_common::{Env, PADDING, pair_rels, put_file, rewrite_tail, spec, tree};
use p5_common::{Insertion, NEW_ONLY, grouped_copy, kept, needs_ack, planned};

const MANAGEMENT: &str = "FFDB/FFXFER.DAT";
const UNKNOWN: &str = "notes.txt";

#[test]
fn format_needs_confirmation_and_delete_touches_only_confirmed_files() {
    // 以前那次插卡：只有第 1、2 对，都拷过。
    let env = Env::with_card(2);
    env.copy_into("old");
    let [jpg1, raf1] = pair_rels(1);
    let [jpg2, raf2] = pair_rels(2);
    // 第 2 对的 JPG 后来在电脑上被别的软件改写过。
    rewrite_tail(&env.local("old/104_FUJI/DSCF0002.JPG"), false);
    // 之后又拍了：第 3 对（同一天）、第 5 对（另一天，准备本次不拷）。
    put_fuji_pair(&env.card_dir(), 3, &spec(3), PADDING).unwrap();
    put_fuji_pair(
        &env.card_dir(),
        5,
        &ExifSpec::fuji("2026:11:28 09:00:00"),
        PADDING,
    )
    .unwrap();
    put_file(&env.card_dir(), MANAGEMENT, b"index", 100);
    put_file(&env.card_dir(), UNKNOWN, b"note", 10);

    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let report = grouped_copy(
        &env,
        &mut s,
        &["Today", "Tomorrow"],
        &[1],
        NEW_ONLY,
        UnknownPolicy::Skip { reviewed: None },
    )
    .unwrap();
    assert!(report.all_verified());
    assert_eq!(report.entries.len(), 2, "只拷了第 3 对");
    // 拷完以后又拍了第 6 对。
    put_fuji_pair(&env.card_dir(), 6, &spec(6), PADDING).unwrap();
    s.refresh(&env, &index);

    // ---- 核实之前：之前备份的一个都不能清 ----
    let before = s.evaluate(&env, ClearMode::DeleteFiles, false).unwrap();
    assert_eq!(before.breakdown.copied.files, 2);
    assert_eq!(before.breakdown.verified.files, 0);
    assert!(
        kept(&before).contains(&(UnconfirmedKind::NotVerified, 3)),
        "{:?}",
        kept(&before)
    );
    assert_eq!(planned(&before.decision.unwrap()).len(), 2);

    let verification = s.verify(&env);
    assert_eq!(verification.confirmed.len(), 3, "{:?}", verification.failed);
    assert!(verification.failed.is_empty());

    // ---- 格式化要确认，数量与构造一致 ----
    let expected_kept = vec![
        (UnconfirmedKind::NewNotCopied, 2),
        (UnconfirmedKind::SuspectDiffers, 1),
        (UnconfirmedKind::GroupSkipped, 2),
        (UnconfirmedKind::UnknownSkipped, 1),
    ];
    let format = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&format), expected_kept);
    let b = &format.breakdown;
    assert_eq!(
        (
            b.clear.files,
            b.copied.files,
            b.verified.files,
            b.culled.files
        ),
        (5, 2, 3, 0)
    );
    assert_eq!((b.management.files, b.missing), (1, 0));
    let mut format_plan = needs_ack(&env, format);
    assert_eq!(format_plan.unconfirmed.len(), 6);
    let listed: Vec<&str> = format_plan
        .unconfirmed
        .iter()
        .map(|u| u.rel.as_str())
        .collect();
    for file in [&jpg2, &pair_rels(5)[0], &pair_rels(6)[1], UNKNOWN] {
        assert!(listed.contains(&file), "{listed:?}");
    }
    assert!(!listed.contains(&MANAGEMENT), "管理文件不算素材");

    // ---- 删除模式：只删本次拷贝和已核实 ----
    let plan = s.plan(&env, ClearMode::DeleteFiles, false);
    let deletable: BTreeSet<String> = planned(&plan).into_iter().collect();
    let expected: BTreeSet<String> = [&jpg1, &raf1, &raf2, &pair_rels(3)[0], &pair_rels(3)[1]]
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(deletable, expected);
    for file in &plan.files {
        let ClearGround::Backup { source, copies } = &file.ground else {
            panic!("{}", file.rel);
        };
        let copied_now = file.rel.contains("DSCF0003");
        assert_eq!(*source == ConfirmSource::Copied, copied_now, "{}", file.rel);
        assert!(!copies.is_empty());
    }

    let card_before = tree(&env.card_dir());
    let local_before = tree(&env.storage());
    let done = delete_files(&plan, env.platform.as_ref(), &mut |_, _| {}).unwrap();
    assert_eq!(
        (done.deleted, done.skipped.len(), done.failed.len()),
        (5, 0, 0)
    );
    assert_eq!(done.kept.len(), 6);

    let card_after = tree(&env.card_dir());
    let mut survivors = card_before;
    for rel in &expected {
        survivors.remove(&rel.replace('/', "\\"));
    }
    assert_eq!(card_after, survivors, "其余文件逐字节、修改时间都不变");
    assert!(env.card_file(MANAGEMENT).is_file());
    assert!(env.card_file(&jpg2).is_file());
    assert_eq!(tree(&env.storage()), local_before, "本地一个字节都没动");
    assert!(env.platform.formatted.lock().unwrap().is_empty());

    // ---- 确认过的格式化计划：卡上内容已经和确认时不同，要重新确认 ----
    format_plan.acknowledge_unbacked();
    let format = |plan| quick_format(plan, env.platform.as_ref(), &mut env.cfg.clone());
    assert_eq!(
        format(&format_plan).unwrap_err().code(),
        code::CHANGED_SINCE_PREVIEW
    );
    assert!(env.platform.formatted.lock().unwrap().is_empty());
    // 重新确认后执行。
    let mut plan = needs_ack(
        &env,
        s.evaluate(&env, ClearMode::QuickFormat, false).unwrap(),
    );
    assert_eq!(plan.breakdown.unbacked.files, 6);
    plan.acknowledge_unbacked();
    format(&plan).unwrap();
    assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
}
