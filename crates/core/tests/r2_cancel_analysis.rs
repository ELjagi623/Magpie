//! P3 补测（验收清单之外）：卡分析可取消。
//! 需求：卡分析任务「带进度、可取消」。取消标志在开始前已置位时，分析必须立即返回 Cancelled，
//! 不返回部分结果。这里直接调 core 的 analyze_files，避免依赖线程竞态。

mod p3_common;

use std::sync::atomic::AtomicBool;

use cardcopy_core::error::CoreError;
use cardcopy_core::fixture::media::make_two_projects_card;
use cardcopy_core::grouping::analyze_files;
use cardcopy_core::plan::scan_for_copy;
use cardcopy_core::scan::ScanRules;
use p3_common::*;

#[test]
fn analysis_cancelled_before_start_returns_cancelled() {
    let env = Env::new();
    make_two_projects_card(&env.card_dir(), 2048).unwrap();
    let card = env.card();
    let rules = ScanRules::from_config(&env.cfg);
    let scan = scan_for_copy(&card, &rules, &env.platform).unwrap();

    let cancel = AtomicBool::new(true);
    let result = analyze_files(&card, &scan, &env.platform, &mut |_, _| {}, &cancel);
    assert!(
        matches!(result, Err(CoreError::Cancelled)),
        "cancel flag set before start must yield Cancelled"
    );
}

#[test]
fn analysis_without_cancel_completes_for_the_same_card() {
    // 对照组：同一张卡、未取消时应正常完成，证明上面的 Cancelled 来自取消标志。
    let env = Env::new();
    make_two_projects_card(&env.card_dir(), 2048).unwrap();
    let card = env.card();
    let rules = ScanRules::from_config(&env.cfg);
    let scan = scan_for_copy(&card, &rules, &env.platform).unwrap();

    let cancel = AtomicBool::new(false);
    let result = analyze_files(&card, &scan, &env.platform, &mut |_, _| {}, &cancel);
    assert!(result.is_ok(), "uncancelled analysis should complete");
}
