//! P3 验收 3（R2 验收第 1 条）：真实卡副本的分组建议，显示时区固定为 UTC−6 和 UTC−7。

mod p3_common;

use std::collections::BTreeMap;

use cardcopy_core::card::virtual_card;
use cardcopy_core::config::Config;
use cardcopy_core::grouping::Grouping;
use cardcopy_core::media::MediaKind;
use cardcopy_platform::mock::MockPlatform;
use p3_common::*;

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_card_grouping() {
    let cfg = Config::default();
    let card = virtual_card(&fixtures_dir().join("realcard-full"), &cfg).unwrap();
    let files = analyze_card(&card, &cfg, &MockPlatform::new());
    // 素材 1137 个（FFDB、NIKON001.DSC 是相机管理文件，不参与分组）。
    assert_eq!(files.len(), 1137);

    // 尼康没有时区信息，所以它和富士之间的间隔随显示时区变化：UTC−6 下约 3 小时 26 分，
    // 超过 3 小时提示线；UTC−7 下约 2 小时 26 分，不提示。
    for (tz, single, expected_gaps) in [
        ("-06:00", "2026-11-21 21:35", 1),
        ("-07:00", "2026-11-21 20:35", 0),
    ] {
        let g = Grouping::new(files.clone(), settings(tz));
        let summaries = g.summaries(&|_| false);
        assert_eq!(
            summaries
                .iter()
                .map(|s| s.date.unwrap())
                .collect::<Vec<_>>(),
            [date("2026-11-21"), date("2026-11-27")],
            "{tz}：只应有 11/21 和 11/27 两组，没有 11/28"
        );
        let early = summaries[0].group.id;
        assert_eq!(
            names(&g, &g.group_shots(early)),
            ["DSCF4306.JPG", "DSCF4306.RAF"],
            "{tz}"
        );
        assert_eq!(
            summaries[0].start.unwrap().format("%F %H:%M").to_string(),
            single
        );

        let main = summaries[1].group.id;
        let mut counts: BTreeMap<(String, &str), usize> = BTreeMap::new();
        let mut evening_fuji = 0;
        for shot in g.group_shots(main) {
            let members = &g.shots()[shot].files;
            for &f in members {
                let file = &g.files()[f];
                let folder = file.rel.split('/').nth(1).unwrap().to_string();
                *counts.entry((folder, file.info.kind.as_str())).or_default() += 1;
                let local = g.file_time(f).unwrap().local;
                assert_eq!(local.date(), date("2026-11-27"), "{tz} {}", file.rel);
                // 相机记录的是 11/28 早上（+08:00）的富士照片，换算后是 11/27 晚上。
                let recorded = file.info.capture.as_ref().unwrap().naive.date();
                if file.info.kind == MediaKind::Jpeg && recorded == date("2026-11-28") {
                    evening_fuji += 1;
                }
                // RAF 跟随同名 JPG。
                if file.info.kind == MediaKind::Raw {
                    assert!(
                        members
                            .iter()
                            .any(|&o| g.files()[o].rel == file.rel.replace(".RAF", ".JPG")),
                        "{}",
                        file.rel
                    );
                }
            }
        }
        assert_eq!(evening_fuji, 430, "{tz}");
        assert_eq!(
            counts.into_iter().collect::<Vec<_>>(),
            [
                (("104_FUJI".to_string(), "jpeg"), 430),
                (("104_FUJI".to_string(), "raw"), 430),
                (("104_FUJI".to_string(), "video"), 5),
                (("111D7200".to_string(), "jpeg"), 270),
            ],
            "{tz}"
        );
        let gaps = g.gaps(main);
        assert_eq!(gaps.len(), expected_gaps, "{tz}");
        assert!(gaps.iter().all(|gap| gap.minutes >= 180));
        assert!(g.untimed_shots().is_empty());
        assert_eq!(g.main_day().unwrap(), (date("2026-11-27"), 2));
        let totals = g.totals(&|_| false);
        assert_eq!((totals.card_files, totals.copy_files), (1137, 1137));
        // 视频和照片认作同一台富士相机。
        assert_eq!(g.cameras().len(), 2, "{:?}", g.cameras());
        println!(
            "{tz}：11/21 {} 个文件；11/27 {} 个文件",
            summaries[0].files, summaries[1].files
        );
    }
}
