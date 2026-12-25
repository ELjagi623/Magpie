//! P5-7（R7.4）：一张卡分到多个项目文件夹时，清卡资格按整张卡判断。

mod p4_common;
mod p5_common;

use cardcopy_core::clear::{ClearMode, UnconfirmedKind, quick_format};
use cardcopy_core::fixture::media::{ExifSpec, put_fuji_pair};
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::selection::CopyScope;

use p4_common::{Env, PADDING};
use p5_common::{Insertion, NEW_ONLY, grouped_copy, kept, needs_ack};

fn two_days() -> Env {
    let env = Env::with_card(2);
    put_fuji_pair(
        &env.card_dir(),
        3,
        &ExifSpec::fuji("2026:11:28 09:00:00"),
        PADDING,
    )
    .unwrap();
    env
}

#[test]
fn both_groups_copied_allows_format() {
    let env = two_days();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let report = grouped_copy(
        &env,
        &mut s,
        &["A", "B"],
        &[],
        NEW_ONLY,
        UnknownPolicy::Copy,
    )
    .unwrap();
    assert!(report.all_verified());
    assert_eq!(report.targets.len(), 2);
    let plan = s.plan(&env, ClearMode::QuickFormat, false);
    assert_eq!(plan.breakdown.copied.files, 6);
    quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
    assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
}

#[test]
fn a_skipped_group_needs_confirmation_to_format() {
    for skip in [0, 1] {
        let env = two_days();
        let index = env.index();
        let mut s = Insertion::new(&env, &index);
        let report = grouped_copy(
            &env,
            &mut s,
            &["A", "B"],
            &[skip],
            CopyScope::All,
            UnknownPolicy::Copy,
        )
        .unwrap();
        assert!(report.all_verified());
        let skipped = if skip == 0 { 4 } else { 2 };
        let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
        assert_eq!(kept(&e), [(UnconfirmedKind::GroupSkipped, skipped)]);
        needs_ack(&env, e);
        assert!(env.platform.formatted.lock().unwrap().is_empty());
    }
}

/// 用户主动设为不拷的组，即使别处有备份、核实也不能替他改主意（R7.2）。
#[test]
fn verification_does_not_override_a_skipped_group() {
    let env = two_days();
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    // 先把整张卡都核实一遍（此时全部可清除），之后拷贝时把第二组设为本次不拷。
    assert_eq!(s.verify(&env).confirmed.len(), 6);
    s.plan(&env, ClearMode::QuickFormat, false);
    grouped_copy(
        &env,
        &mut s,
        &["A", "B"],
        &[1],
        CopyScope::All,
        UnknownPolicy::Copy,
    )
    .unwrap();
    s.refresh(&env, &index);
    assert!(s.pending(&env).is_empty(), "不拷的组不去核实");
    let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&e), [(UnconfirmedKind::GroupSkipped, 2)]);
    needs_ack(&env, e);
    assert_eq!(s.plan(&env, ClearMode::DeleteFiles, false).files.len(), 4);
}
