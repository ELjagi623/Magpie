//! P3 验收 6：按相机校正时间。只影响分组、排序和默认日期，不改任何文件。

mod p3_common;

use cardcopy_core::fixture::media::{ExifSpec, jpeg, put, put_fuji_pair};
use cardcopy_core::grouping::TimeSettings;
use p3_common::*;

#[test]
fn camera_offset_changes_grouping_order_and_default_date_but_no_file() {
    let env = Env::new();
    // 富士一对 JPG+RAF：11/27 23:10（+08:00）。
    put_fuji_pair(
        &env.card_dir(),
        1,
        &ExifSpec::fuji("2026:11:27 23:10:00"),
        3000,
    )
    .unwrap();
    // 尼康 3 张，钟面时间 22:30–23:15。
    for (n, t) in ["22:30:00", "23:05:00", "23:15:00"].iter().enumerate() {
        put(
            &env.card_dir(),
            &format!("DCIM/111D7200/_DSC{:04}.JPG", n + 1),
            &jpeg(&ExifSpec::nikon(&format!("2026:11:27 {t}"))),
            3000,
        )
        .unwrap();
    }
    let card_before = snapshot(&env.card_dir());

    let mut g = env.grouping("+08:00");
    assert_eq!(ids(&g).len(), 1);
    assert_eq!(g.main_day().unwrap(), (date("2026-11-27"), 1));
    let order = |g: &cardcopy_core::grouping::Grouping, id| {
        g.group_shots(id)
            .iter()
            .map(|&s| file_name(&g.files()[g.shots()[s].files[0]].rel))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        order(&g, ids(&g)[0]),
        [
            "_DSC0001.JPG",
            "_DSC0002.JPG",
            "DSCF0001.JPG",
            "_DSC0003.JPG"
        ]
    );

    let nikon = g
        .cameras()
        .iter()
        .find(|c| c.label == "NIKON D7200")
        .unwrap()
        .key
        .clone();
    let mut with_offset: TimeSettings = settings("+08:00");
    with_offset.corrections.insert(nikon.clone(), 60);
    g.set_settings(with_offset);

    let days = ids(&g);
    assert_eq!(
        days.iter()
            .map(|&d| g.effective_date(d).unwrap())
            .collect::<Vec<_>>(),
        [date("2026-11-27"), date("2026-11-28")],
        "尼康 +60 分钟后有两张跨到第二天"
    );
    assert_eq!(
        order(&g, days[0]),
        ["DSCF0001.JPG", "_DSC0001.JPG"],
        "排序跟着变"
    );
    assert_eq!(order(&g, days[1]), ["_DSC0002.JPG", "_DSC0003.JPG"]);
    let range = g
        .camera_ranges()
        .into_iter()
        .find(|r| g.cameras()[r.camera].key == nikon)
        .unwrap();
    assert_eq!(range.correction_minutes, 60);
    assert_eq!((range.without_offset, range.with_offset), (3, 0));
    assert_eq!(range.first.unwrap().to_string(), "2026-11-27 23:30:00.400");

    // 再多一分钟：默认日期（主要拍摄日）从 11/27 变成 11/28。
    let mut more = settings("+08:00");
    more.corrections.insert(nikon, 100);
    g.set_settings(more);
    assert_eq!(g.main_day().unwrap().0, date("2026-11-28"));

    let days = ids(&g);
    rename(&mut g, days[0], "Before");
    rename(&mut g, days[1], "After");
    let report = env.copy(&g);
    assert!(report.all_verified());
    assert_eq!(
        snapshot(&env.card_dir()),
        card_before,
        "卡上一个字节、一个修改时间都不变"
    );
    for e in &report.entries {
        let copied = report.targets[e.target].join(e.dest.as_ref().unwrap());
        let (data, modified) = &card_before[&e.source];
        assert_eq!(&std::fs::read(&copied).unwrap(), data, "{}", e.source);
        assert_eq!(
            &std::fs::metadata(&copied).unwrap().modified().unwrap(),
            modified,
            "{}",
            e.source
        );
    }
}
