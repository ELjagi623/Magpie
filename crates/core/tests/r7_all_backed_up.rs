//! P5-6：整张卡都备份过：0 个新素材、没有拷贝任务；完整核实完成后允许快速格式化
//! （模拟平台），确认框数量正确。

mod p4_common;
mod p5_common;

use cardcopy_core::classify::Category;
use cardcopy_core::clear::{ClearMode, CopyState, quick_format};
use cardcopy_core::plan::UnknownPolicy;

use p4_common::{Env, put_file};
use p5_common::{Insertion, NEW_ONLY};

#[test]
fn verify_then_format_without_any_copy_task() {
    let env = Env::with_card(3);
    env.copy_into("old");
    put_file(&env.card_dir(), "FFDB/FFXFER.DAT", b"index", 100);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_eq!(s.classes.total(Category::New).0, 0);
    let err = s
        .copy(&env, "none", NEW_ONLY, UnknownPolicy::Copy)
        .unwrap_err();
    assert_eq!(err.code(), "copy.no_new_files");
    assert!(!env.storage().join("none").exists());
    assert!(
        matches!(s.basis.copy_state(), CopyState::None),
        "没有拷贝任务"
    );

    let before = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(
        p5_common::needs_ack(&env, before).breakdown.unbacked.files,
        6
    );

    assert_eq!(s.verify(&env).confirmed.len(), 6);
    let plan = s.plan(&env, ClearMode::QuickFormat, false);
    let b = &plan.breakdown;
    assert_eq!(
        (
            b.clear.files,
            b.copied.files,
            b.verified.files,
            b.culled.files
        ),
        (6, 0, 6, 0)
    );
    assert_eq!(b.management.files, 1);
    assert!(b.kept.is_empty() && plan.unconfirmed.is_empty());
    assert_eq!(plan.file_count, 7, "格式化清掉卡上全部文件，含管理文件");

    quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
    assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
}

/// 卡上只有相机管理文件：没有素材会丢，格式化不用额外确认；删除模式没有可删的。
#[test]
fn a_card_with_only_management_files_can_be_formatted() {
    let env = Env::new();
    std::fs::create_dir_all(env.card_dir().join("DCIM")).unwrap();
    put_file(&env.card_dir(), "FFDB/FFXFER.DAT", b"index", 100);
    let card = p5_common::insert_card(&env);
    let basis = cardcopy_core::clear::SessionBasis::new(card.clone());
    let rules = cardcopy_core::scan::ScanRules::for_card(&card, &env.cfg);
    let evaluation = cardcopy_core::clear::evaluate(
        &cardcopy_core::clear::ClearRequest {
            basis: &basis,
            hints: &Default::default(),
            current_rules: Some(&rules),
            mode: ClearMode::QuickFormat,
            include_culled: false,
        },
        env.platform.as_ref(),
        &env.cfg,
    )
    .unwrap();
    let plan = evaluation.decision.unwrap();
    assert!(!plan.needs_unbacked_ack());
    assert_eq!((plan.file_count, plan.breakdown.clear.files), (1, 0));
    quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
    assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
}
