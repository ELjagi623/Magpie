//! P3 验收 7：跨午夜的活动能合并成一个文件夹；单文件夹模式默认日期是主要拍摄日。

mod p3_common;

use cardcopy_core::fixture::media::{ExifSpec, put_fuji_pair};
use cardcopy_core::grouping::GroupOp;
use p3_common::*;

#[test]
fn midnight_event_can_be_merged_into_one_folder() {
    let env = Env::new();
    let times = [
        "2026:11:27 23:30:00",
        "2026:11:27 23:50:00",
        "2026:11:28 00:10:00",
    ];
    for (n, t) in times.iter().enumerate() {
        put_fuji_pair(&env.card_dir(), n as u32 + 1, &ExifSpec::fuji(t), 2000).unwrap();
    }
    let mut g = env.grouping("+08:00");
    let days = ids(&g);
    assert_eq!(days.len(), 2, "默认按日期分");
    assert_eq!(g.near_previous(days[1]), Some(20), "提示两组只隔 20 分钟");
    assert_eq!(g.near_previous(days[0]), None);
    g.apply(GroupOp::Merge { groups: days }).unwrap();
    let one = ids(&g);
    assert_eq!(one.len(), 1);
    assert_eq!(
        g.effective_date(one[0]),
        Some(date("2026-11-27")),
        "合并后用开始那天"
    );
    rename(&mut g, one[0], "Party");
    let report = env.copy(&g);
    assert!(report.all_verified());
    assert_eq!(report.targets, [env.storage().join("2026.11.27 - Party")]);
    assert_eq!(report.verified_files, 6);

    // 用户可以改日期。
    g.apply(GroupOp::SetDate {
        group: one[0],
        date: Some(date("2026-11-28")),
    })
    .unwrap();
    assert_eq!(g.effective_date(one[0]), Some(date("2026-11-28")));
    g.apply(GroupOp::SetDate {
        group: one[0],
        date: None,
    })
    .unwrap();
    assert_eq!(g.effective_date(one[0]), Some(date("2026-11-27")));
}

#[test]
fn default_date_is_the_main_shooting_day_not_today() {
    let env = Env::new();
    let times = [
        "2020:03:01 10:00:00",
        "2020:03:02 10:00:00",
        "2020:03:02 10:01:00",
        "2020:03:02 10:02:00",
        "2020:03:05 10:00:00",
    ];
    for (n, t) in times.iter().enumerate() {
        put_fuji_pair(&env.card_dir(), n as u32 + 1, &ExifSpec::fuji(t), 100).unwrap();
    }
    let g = env.grouping("+08:00");
    assert_eq!(g.main_day(), Some((date("2020-03-02"), 3)));
    assert_ne!(g.main_day().unwrap().0, cardcopy_core::naming::today());

    // 没有任何可读时间时没有默认日期（界面退回今天）。
    let empty = Env::new();
    std::fs::write(empty.card_dir().join("a.jpg"), b"junk").unwrap();
    let g = empty.grouping("+08:00");
    assert_eq!(g.main_day(), None);
    assert_eq!(g.untimed_shots().len(), 1);
}
