//! P3 验收 4（R2 验收第 2 条）：同一天上午婚礼、下午球赛，分成两个自定义名称的文件夹。

mod p3_common;

use std::fs;

use cardcopy_core::fixture::media::{ExifSpec, put_fuji_pair};
use cardcopy_core::grouping::GroupOp;
use p3_common::*;

#[test]
fn same_day_two_projects_copy_into_two_named_folders() {
    let env = Env::new();
    let times = [
        "10:00:00", "10:20:00", "10:40:00", // 婚礼
        "14:40:00", "15:00:00", // 间隔 4 小时后的球赛
    ];
    for (i, t) in times.iter().enumerate() {
        let spec = ExifSpec::fuji(&format!("2026:11:27 {t}"));
        put_fuji_pair(&env.card_dir(), i as u32 + 1, &spec, 20_000).unwrap();
    }
    let mut g = env.grouping("+08:00");
    assert_eq!(ids(&g).len(), 1, "默认按日期分成一组");
    let day = ids(&g)[0];
    let gaps = g.gaps(day);
    assert_eq!(gaps.len(), 1, "有间隔提示");
    assert_eq!(gaps[0].minutes, 240);
    assert_eq!(
        names(&g, &[gaps[0].before_shot]),
        ["DSCF0004.JPG", "DSCF0004.RAF"]
    );

    g.apply(GroupOp::Split {
        group: day,
        shot: gaps[0].before_shot,
    })
    .unwrap();
    let both = ids(&g);
    assert_eq!(both.len(), 2);
    rename(&mut g, both[0], "Wedding");
    rename(&mut g, both[1], "Football");
    assert_eq!(g.validate(&|_| false), []);

    let report = env.copy(&g);
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.targets.len(), 2);
    let wedding = env.storage().join("2026.11.27 - Wedding");
    let football = env.storage().join("2026.11.27 - Football");
    assert_eq!(report.targets, [wedding.clone(), football.clone()]);
    for (i, _) in times.iter().enumerate() {
        let n = i + 1;
        let (here, there) = if n <= 3 {
            (&wedding, &football)
        } else {
            (&football, &wedding)
        };
        for ext in ["JPG", "RAF"] {
            let rel = format!("104_FUJI/DSCF{n:04}.{ext}");
            assert_eq!(
                fs::read(here.join(&rel)).unwrap(),
                fs::read(env.card_dir().join("DCIM").join(&rel)).unwrap(),
                "{rel}"
            );
            assert!(!there.join(&rel).exists(), "{rel} 不应在另一个文件夹");
        }
    }
    let summaries = report.target_summaries();
    assert_eq!(
        summaries
            .iter()
            .map(|t| (t.files, t.verified_files, t.failed))
            .collect::<Vec<_>>(),
        [(6, 6, 0), (4, 4, 0)]
    );
}
