//! P5-2：拷贝范围。疑似默认不拷、一键加入后拷；「全部拷贝」拷全部（内容相同的跳过）；
//! 和分组一起用时组里只有要拷的文件；没有新素材时给出稳定代码且不创建任何文件夹。

mod p4_common;
mod p5_common;

use std::collections::BTreeSet;
use std::fs;

use cardcopy_core::CoreError;
use cardcopy_core::classify::Category;
use cardcopy_core::fixture::media::{ExifSpec, put_fuji_pair};
use cardcopy_core::grouping::{Grouping, TimeSettings};
use cardcopy_core::import::{FileAction, ImportReport};
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::scan::{ExcludeCategory, exclude_code};
use cardcopy_core::selection::CopyScope;
use cardcopy_core::timeline::DisplayTz;

use p4_common::{Env, PADDING, categories, pair_rels, rewrite_tail, spec};
use p5_common::{Insertion, NEW_ONLY, grouped_copy};

fn copied(report: &ImportReport) -> BTreeSet<String> {
    report.entries.iter().map(|e| e.source.clone()).collect()
}

fn set(rels: &[&String]) -> BTreeSet<String> {
    rels.iter().map(|r| (*r).clone()).collect()
}

/// 以前拷过第 1、2 对；第 1 对的 JPG 被别的软件改写过（疑似内容不一致）；第 2 对的 RAF
/// 另外手动复制了一份并删掉软件拷的那份（疑似内容未核实）；第 3 对是新拍的。
fn mixed() -> Env {
    let env = Env::with_card(2);
    env.copy_into("old");
    let [jpg1, _] = pair_rels(1);
    let [_, raf2] = pair_rels(2);
    let name = |rel: &str| rel.rsplit('/').next().unwrap().to_string();
    rewrite_tail(&env.local(&format!("old/104_FUJI/{}", name(&jpg1))), false);
    let moved = env.local(&format!("old/104_FUJI/{}", name(&raf2)));
    env.manual_copy(&raf2, "by hand/other.RAF");
    fs::remove_file(moved).unwrap();
    put_fuji_pair(&env.card_dir(), 3, &spec(3), PADDING).unwrap();
    env
}

#[test]
fn suspects_are_left_out_by_default_and_can_be_added() {
    let env = mixed();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let [jpg1, raf1] = pair_rels(1);
    let [jpg2, raf2] = pair_rels(2);
    let [jpg3, raf3] = pair_rels(3);
    let all = categories(&s.classes);
    assert_eq!(all[&jpg1], Category::SuspectDiffers);
    assert_eq!(all[&raf1], Category::BackedUp);
    assert_eq!(all[&jpg2], Category::BackedUp);
    assert_eq!(all[&raf2], Category::SuspectUnverified);
    assert_eq!(all[&jpg3], Category::New);

    // 默认：只拷新素材。
    let report = s
        .copy(&env, "new only", NEW_ONLY, UnknownPolicy::Copy)
        .unwrap();
    assert!(report.all_verified());
    assert_eq!(copied(&report), set(&[&jpg3, &raf3]));
    let reason = |rel: &str| {
        let x = report.excluded.iter().find(|x| x.rel == rel).unwrap();
        assert_eq!(x.category, ExcludeCategory::OutOfScope);
        x.reason_code
    };
    assert_eq!(reason(&jpg1), exclude_code::SCOPE_SUSPECT_DIFFERS);
    assert_eq!(reason(&raf2), exclude_code::SCOPE_SUSPECT_UNVERIFIED);
    assert_eq!(reason(&jpg2), exclude_code::SCOPE_BACKED_UP);

    // 一键加入疑似。
    s.refresh(&env, &index);
    let with_suspects = CopyScope::NewOnly {
        include_suspect: true,
        include_culled: false,
        include_copied_before: false,
    };
    let report = s
        .copy(&env, "with suspects", with_suspects, UnknownPolicy::Copy)
        .unwrap();
    assert_eq!(copied(&report), set(&[&jpg1, &raf2]));

    // 全部拷贝：拷进已经有同样内容的文件夹，内容相同的跳过。
    s.refresh(&env, &index);
    let report = s
        .copy(&env, "new only", CopyScope::All, UnknownPolicy::Copy)
        .unwrap();
    assert!(report.all_verified());
    assert_eq!(report.entries.len(), 6, "全部拷贝覆盖整张卡");
    assert_eq!(report.count(FileAction::Copied), 4);
    assert_eq!(
        report.count(FileAction::AlreadyVerified) + report.count(FileAction::SkippedIdentical),
        2
    );
}

#[test]
fn nothing_new_reports_a_code_and_creates_nothing() {
    let env = Env::with_card(3);
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let before: Vec<_> = fs::read_dir(env.storage())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let err = s
        .copy(&env, "should not exist", NEW_ONLY, UnknownPolicy::Copy)
        .unwrap_err();
    assert!(matches!(err, CoreError::NoNewFiles(_)), "{err}");
    assert_eq!(err.code(), "copy.no_new_files");
    let after: Vec<_> = fs::read_dir(env.storage())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(after, before, "没有创建任何文件夹");
}

#[test]
fn a_file_changed_after_classification_is_copied_anyway() {
    let env = Env::with_card(2);
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let [jpg1, _] = pair_rels(1);
    // 分类之后卡上这个文件变了（相机又写过）：范围排除不再适用。
    rewrite_tail(&env.card_file(&jpg1), false);
    let report = s
        .copy(&env, "later", NEW_ONLY, UnknownPolicy::Copy)
        .unwrap();
    assert_eq!(copied(&report), set(&[&jpg1]));
}

#[test]
fn groups_hold_only_what_will_be_copied() {
    // 11/27 两对以前拷过；同一天又拍了一对，11/28 拍了一对。
    let env = Env::with_card(2);
    env.copy_into("old");
    put_fuji_pair(&env.card_dir(), 3, &spec(3), PADDING).unwrap();
    put_fuji_pair(
        &env.card_dir(),
        4,
        &ExifSpec::fuji("2026:11:28 09:00:00"),
        PADDING,
    )
    .unwrap();
    // 11/29 的一对也备份过：它自己成一天，但整组都不用拷。
    put_fuji_pair(
        &env.card_dir(),
        5,
        &ExifSpec::fuji("2026:11:29 09:00:00"),
        PADDING,
    )
    .unwrap();
    env.manual_copy(&pair_rels(5)[0], "by hand/a.JPG");
    env.manual_copy(&pair_rels(5)[1], "by hand/a.RAF");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);

    let selection = s.selection(NEW_ONLY);
    let settings = TimeSettings {
        tz: DisplayTz::parse(Some("+08:00")).unwrap(),
        corrections: Default::default(),
    };
    let grouping = Grouping::new(s.files.clone(), settings);
    let ignore = |f: &cardcopy_core::grouping::AnalyzedFile| selection.excludes_analyzed(f);
    let summaries = grouping.summaries(&ignore);
    assert_eq!(
        summaries.iter().map(|g| g.files).collect::<Vec<_>>(),
        [2, 2],
        "整组都备份过的那天不出现，其余组只数要拷的文件"
    );
    assert_eq!(grouping.totals(&ignore).copy_files, 4);
    assert_eq!(
        grouping.main_day_among(&ignore).unwrap().1,
        2,
        "默认日期只看要拷的文件"
    );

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
    let expected: Vec<String> = [pair_rels(3), pair_rels(4)].concat();
    assert_eq!(copied(&report), expected.into_iter().collect());
    assert!(!env.local("2026.11.29 - B").exists());
}
