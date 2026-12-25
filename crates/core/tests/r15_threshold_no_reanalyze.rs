//! P11 验收 4（R15.4）：改严格程度后结果和数量马上更新，**不重新解码、不重新分析**——
//! 只按存下的分数重新分类。全部用临时目录里的合成照片。

mod p11_common;

use cardcopy_core::browse::catalog::Catalog;
use cardcopy_core::focus::runner::{self, Control};
use cardcopy_core::focus::{self, Class, LEVEL_LOOSE, LEVEL_STANDARD, LEVEL_STRICT};

use p11_common::{photo, task, wanted, write_jpeg};

#[test]
fn changing_strictness_only_reclassifies_stored_scores() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("shoot");
    let sigmas = [0.0f32, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0];
    let tasks: Vec<_> = sigmas
        .iter()
        .enumerate()
        .map(|(i, &sigma)| {
            let path = write_jpeg(&dir, &format!("P{i}.JPG"), &photo(i as u64 + 1, sigma));
            task(i as u64, &path)
        })
        .collect();
    let catalog = Catalog::new(&tmp.path().join("data"));
    let before = focus::decode_count();
    let summary = runner::run(&tasks, 2, &Control::default(), &catalog, &mut |_| {});
    assert_eq!((summary.done, summary.failed), (tasks.len(), 0));
    assert_eq!(
        focus::decode_count() - before,
        tasks.len() as u64,
        "每张解码一次"
    );

    // 调严格程度：只读存下的分数。
    let decoded = focus::decode_count();
    let mut counts = Vec::new();
    for level in [
        LEVEL_LOOSE,
        10.0,
        25.0,
        LEVEL_STANDARD,
        60.0,
        80.0,
        LEVEL_STRICT,
    ] {
        let stored = catalog.focus_get(&wanted(&tasks));
        assert_eq!(stored.len(), tasks.len());
        let soft = stored
            .values()
            .filter(|o| o.class(level) == Class::Soft)
            .count();
        counts.push(soft);
    }
    assert_eq!(focus::decode_count(), decoded, "调节严格程度时解码次数为 0");
    println!("各严格程度的疑似失焦数：{counts:?}");
    assert!(
        counts.windows(2).all(|w| w[0] <= w[1]),
        "越严挑出越多：{counts:?}"
    );
    assert!(
        counts[0] < counts[counts.len() - 1],
        "数量随严格程度变化：{counts:?}"
    );
    assert!(counts[0] >= 1, "宽松也挑出整张最糊的");
    assert!(
        *counts.last().unwrap() < tasks.len(),
        "最清晰的那张不被挑出"
    );

    // 再「开始分析」同一批：已经分析过的不会重做（服务层据此跳过）。
    let stored = catalog.focus_get(&wanted(&tasks));
    let remaining: Vec<_> = tasks
        .iter()
        .filter(|t| !stored.contains_key(&t.key))
        .collect();
    assert!(remaining.is_empty());
}
