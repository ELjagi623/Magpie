//! P3 验收 5：分组操作与守恒（每个拍摄组恰好一个去处）。

mod p3_common;

use std::fs;

use cardcopy_core::card::detect_cards;
use cardcopy_core::clear::{ClearMode, plan_clear};
use cardcopy_core::fixture::media::{ExifSpec, jpeg, make_two_projects_card, put, put_fuji_pair};
use cardcopy_core::grouping::{GroupOp, Grouping, MoveTo, Slot, problem_code};
use cardcopy_core::plan::scan_for_copy;
use cardcopy_core::scan::exclude_code;
use cardcopy_platform::Platform;
use cardcopy_platform::mock::MockPlatform;
use p3_common::*;

fn codes(g: &Grouping) -> Vec<&'static str> {
    g.validate(&|_| false).into_iter().map(|p| p.code).collect()
}

/// 每个文件恰好计在一处。
fn conserved(g: &Grouping) {
    let t = g.totals(&|_| false);
    assert_eq!(
        t.copy_files + t.skipped_files + t.ignored_files + t.unassigned_files,
        t.card_files
    );
    assert_eq!(t.card_files, g.files().len());
    let mut seen = vec![0; g.shots().len()];
    for id in ids(g) {
        for s in g.group_shots(id) {
            seen[s] += 1;
        }
    }
    for slot in [Slot::Skip, Slot::Unassigned] {
        for s in g.shots_in(slot) {
            seen[s] += 1;
        }
    }
    assert!(seen.iter().all(|&n| n == 1), "{seen:?}");
}

fn two_projects() -> (Env, Grouping) {
    let env = Env::new();
    let files = make_two_projects_card(&env.card_dir(), 2048).unwrap();
    let g = env.grouping("+08:00");
    assert_eq!(g.files().len(), files);
    (env, g)
}

#[test]
fn merge_split_skip_assign_keep_every_shot_in_exactly_one_place() {
    let (env, mut g) = two_projects();
    conserved(&g);
    let days = ids(&g);
    assert_eq!(days.len(), 2);
    assert_eq!(g.untimed_shots().len(), 1);
    assert_eq!(g.group_shots(days[0]).len(), 7 + 3 + 1);
    assert_eq!(
        codes(&g),
        [
            problem_code::UNASSIGNED,
            problem_code::NAME_EMPTY,
            problem_code::NAME_EMPTY
        ]
    );
    assert!(
        g.layout(&env.storage(), &|_| false).is_err(),
        "没通过校验不能生成计划"
    );

    let gap = g.gaps(days[0])[0];
    g.apply(GroupOp::Split {
        group: days[0],
        shot: gap.before_shot,
    })
    .unwrap();
    conserved(&g);
    let three = ids(&g);
    assert_eq!(three.len(), 3);
    assert_eq!(g.group_shots(three[0]).len(), 4 + 2);
    assert_eq!(g.group_shots(three[1]).len(), 3 + 1 + 1);

    rename(&mut g, three[0], "Wedding");
    rename(&mut g, three[1], "wedding ");
    rename(&mut g, three[2], "Walk");
    let unknown = g.untimed_shots()[0];
    g.apply(GroupOp::Move {
        shots: vec![unknown],
        to: MoveTo::Group(three[2]),
    })
    .unwrap();
    conserved(&g);
    assert_eq!(
        codes(&g),
        [problem_code::DUPLICATE_FOLDER],
        "同一天同名（不分大小写）"
    );
    rename(&mut g, three[1], "Football");
    assert!(codes(&g).is_empty());
    rename(&mut g, three[1], "?*<>");
    assert_eq!(codes(&g), [problem_code::NAME_INVALID]);
    rename(&mut g, three[1], "Football");

    // 合并：保留最早那组，名称沿用。
    g.apply(GroupOp::Merge {
        groups: vec![three[1], three[0]],
    })
    .unwrap();
    conserved(&g);
    assert_eq!(ids(&g), [three[0], three[2]]);
    assert_eq!(g.group(three[0]).unwrap().name, "Wedding");
    assert_eq!(g.group_shots(three[0]).len(), 11);

    g.apply(GroupOp::SetSkip {
        group: three[2],
        skip: true,
    })
    .unwrap();
    conserved(&g);
    assert!(codes(&g).is_empty());
    assert_eq!(
        g.totals(&|_| false).skipped_files,
        3,
        "整组不拷：RAW+JPG+时间未知"
    );
    g.apply(GroupOp::SetSkip {
        group: three[0],
        skip: true,
    })
    .unwrap();
    assert_eq!(codes(&g), [problem_code::NOTHING_SELECTED]);
    g.apply(GroupOp::SetSkip {
        group: three[0],
        skip: false,
    })
    .unwrap();

    // 时间未知可以单独设为不拷，也可以退回未分配；有时间的不能退回未分配。
    for to in [MoveTo::Skip, MoveTo::Unassigned] {
        g.apply(GroupOp::Move {
            shots: vec![unknown],
            to,
        })
        .unwrap();
        conserved(&g);
    }
    assert_eq!(codes(&g), [problem_code::UNASSIGNED]);
    let timed = g.group_shots(three[0])[0];
    assert!(
        g.apply(GroupOp::Move {
            shots: vec![timed],
            to: MoveTo::Unassigned
        })
        .is_err()
    );
    // 单个拍摄组可以挪到别的组或新组（调整分界）。
    g.apply(GroupOp::Move {
        shots: vec![timed],
        to: MoveTo::NewGroup,
    })
    .unwrap();
    conserved(&g);
    assert_eq!(ids(&g).len(), 3);

    g.apply(GroupOp::Reset).unwrap();
    conserved(&g);
    assert_eq!(ids(&g).len(), 2);
}

#[test]
fn invalid_operations_leave_the_grouping_unchanged() {
    let (_env, mut g) = two_projects();
    let days = ids(&g);
    let before = contents(&g);
    let first = g.group_shots(days[0])[0];
    let other = g.group_shots(days[1])[0];
    for op in [
        GroupOp::Merge {
            groups: vec![days[0]],
        },
        GroupOp::Merge {
            groups: vec![days[0], 999],
        },
        GroupOp::Split {
            group: days[0],
            shot: first,
        },
        GroupOp::Split {
            group: days[0],
            shot: other,
        },
        GroupOp::Split {
            group: 999,
            shot: first,
        },
        GroupOp::Rename {
            group: 999,
            name: "x".into(),
        },
        GroupOp::Move {
            shots: vec![],
            to: MoveTo::Skip,
        },
        GroupOp::Move {
            shots: vec![9999],
            to: MoveTo::Skip,
        },
        GroupOp::Move {
            shots: vec![first],
            to: MoveTo::Group(999),
        },
    ] {
        assert!(g.apply(op.clone()).is_err(), "{op:?}");
        assert_eq!(contents(&g), before, "{op:?}");
    }
}

#[test]
fn changing_the_time_zone_keeps_names_and_only_keeps_safe_skips() {
    let (_env, mut g) = two_projects();
    let days = ids(&g);
    rename(&mut g, days[0], "Big day");
    rename(&mut g, days[1], "Walk");
    let unknown = g.untimed_shots()[0];
    g.apply(GroupOp::Move {
        shots: vec![unknown],
        to: MoveTo::Group(days[1]),
    })
    .unwrap();
    g.apply(GroupOp::SetSkip {
        group: days[1],
        skip: true,
    })
    .unwrap();

    // 换到 −06:00：带时区的富士照片提前 14 小时（10:00 +08:00 → 前一天 20:00），尼康不动。
    g.set_settings(settings("-06:00"));
    conserved(&g);
    let new = ids(&g);
    let named: Vec<(String, bool)> = new
        .iter()
        .map(|&id| (g.group(id).unwrap().name.clone(), g.group(id).unwrap().skip))
        .collect();
    assert!(named.iter().any(|(n, _)| n == "Big day"), "{named:?}");
    // 11/28 09:00 +08:00 换算后与 11/27 下午同一天：那一组里混进了原来要拷的照片，
    // 不能整组沿用「不拷」。
    for &id in &new {
        if g.group(id).unwrap().skip {
            assert!(
                g.group_shots(id)
                    .iter()
                    .all(|&s| names(&g, &[s])[0].starts_with("DSCF0009")),
                "{:?}",
                names(&g, &g.group_shots(id))
            );
        }
    }
    assert_ne!(g.slot(unknown), Slot::Skip);
}

#[test]
fn card_changes_after_analysis_are_detected() {
    let (env, g) = two_projects();
    let opts = env.opts();
    let check = || {
        let scan = scan_for_copy(&env.card(), &opts.rules, &env.platform).unwrap();
        g.matches_card(scan.result.copyable())
    };
    assert_eq!(check(), Ok(()));
    // 新拍了一张。
    put(
        &env.card_dir(),
        "DCIM/104_FUJI/DSCF0200.JPG",
        &jpeg(&ExifSpec::fuji("2026:11:29 10:00:00")),
        10,
    )
    .unwrap();
    assert_eq!(check(), Err("DCIM/104_FUJI/DSCF0200.JPG".to_string()));
    fs::remove_file(env.card_dir().join("DCIM/104_FUJI/DSCF0200.JPG")).unwrap();
    assert_eq!(check(), Ok(()));
    // 相机管理文件变化不影响。
    put(&env.card_dir(), "FFDB/OTHER.DAT", b"x", 0).unwrap();
    assert_eq!(check(), Ok(()));
    // 少了一个、改了一个。
    let path = env.card_dir().join("DCIM/111D7200/_DSC0001.JPG");
    let data = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(check(), Err("DCIM/111D7200/_DSC0001.JPG".to_string()));
    fs::write(&path, [&data[..], b"more"].concat()).unwrap();
    assert!(check().is_err());
}

#[test]
fn skipped_groups_are_listed_not_copied_and_block_formatting() {
    let mut env = Env::new();
    for (n, day) in [(1, "27"), (2, "28")] {
        put_fuji_pair(
            &env.card_dir(),
            n,
            &ExifSpec::fuji(&format!("2026:11:{day} 10:00:00")),
            4096,
        )
        .unwrap();
    }
    // 清卡护栏需要一张「可移动盘」（模拟平台）。
    env.platform
        .insert(MockPlatform::removable(env.card_dir(), "SD", 0x1234_5678));
    let card = detect_cards(&env.platform.list_volumes().unwrap(), &env.cfg)
        .pop()
        .unwrap();

    let mut g = Grouping::new(
        analyze_card(&card, &env.cfg, &env.platform),
        settings("+08:00"),
    );
    let days = ids(&g);
    rename(&mut g, days[0], "Keep");
    g.apply(GroupOp::SetSkip {
        group: days[1],
        skip: true,
    })
    .unwrap();
    env.cfg.default_root = Some(env.storage());
    let report = env.copy_card(&card, &g);
    assert!(report.all_verified());
    assert_eq!(report.targets, [env.storage().join("2026.11.27 - Keep")]);
    assert_eq!(report.source_files, 2);
    let skipped: Vec<(&str, &str)> = report
        .excluded
        .iter()
        .map(|x| (x.rel.as_str(), x.reason_code))
        .collect();
    assert_eq!(
        skipped,
        [
            ("DCIM/104_FUJI/DSCF0002.JPG", exclude_code::GROUP_SKIPPED),
            ("DCIM/104_FUJI/DSCF0002.RAF", exclude_code::GROUP_SKIPPED),
        ]
    );
    assert!(!env.storage().join("2026.11.28 - ").exists());
    let format = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    assert!(format.needs_unbacked_ack());
    assert_eq!(format.breakdown.unbacked.files, 2);
    assert!(
        format
            .unconfirmed
            .iter()
            .all(|u| u.rel.contains("DSCF0002"))
    );
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    cardcopy_core::clear::delete_files(&plan, &env.platform, &mut |_, _| {}).unwrap();
    assert!(env.card_dir().join("DCIM/104_FUJI/DSCF0002.RAF").exists());
    assert!(!env.card_dir().join("DCIM/104_FUJI/DSCF0001.RAF").exists());
    assert!(env.platform.formatted.lock().unwrap().is_empty());
}
