//! P11 验收 5（R15.14）：一键删除只删「疑似失焦 ∧ 没标保留 ∧ 没打星（或颜色标签）」的；
//! 保留的、打星的、无法判断的、没分析的都还在。删除走第二轮 P10 的回收站流程，这里用
//! **模拟回收站**；全部在临时目录里。服务层的整条流程见 `cardcopy-app` 的
//! `r15_focus_delete_*` 测试。

mod p10_common;
mod p11_common;

use std::collections::BTreeSet;
use std::path::Path;

use cardcopy_core::browse::catalog::{Catalog, FocusRow};
use cardcopy_core::browse::read_summary;
use cardcopy_core::focus::keep::{self, KeepMarks, Shot};
use cardcopy_core::focus::{self, LEVEL_LOOSE, LEVEL_STANDARD, LEVEL_STRICT, Pick};
use cardcopy_core::media::MediaKind;
use cardcopy_core::recycle::{Deletion, Role, Status, Target};
use cardcopy_platform::mock::MockPlatform;

use p10_common::{Writer, label, rating};
use p11_common::{flat, photo, task, write_jpeg};

struct Shoot {
    _tmp: tempfile::TempDir,
    dir: std::path::PathBuf,
    data: std::path::PathBuf,
    catalog: Catalog,
}

fn shot_of(path: &Path) -> Shot {
    let (summary, _, _) = read_summary(path, &[]);
    Shot {
        path: path.display().to_string(),
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        capture: summary.capture,
        model: summary.model,
    }
}

impl Shoot {
    fn new() -> Shoot {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("shoot");
        let data = tmp.path().join("data");
        let catalog = Catalog::new(&data);
        let writer = Writer::new();
        for (name, work) in [
            ("sharp.jpg", photo(1, 0.0)),
            ("soft.jpg", photo(2, 8.0)),
            ("soft_kept.jpg", photo(3, 8.0)),
            ("soft_rated.jpg", photo(4, 8.0)),
            ("soft_labeled.jpg", photo(5, 8.0)),
            ("soft_rejected.jpg", photo(6, 8.0)),
            ("unsure.jpg", flat()),
            ("soft_unanalyzed.jpg", photo(7, 8.0)),
        ] {
            write_jpeg(&dir, name, &work);
        }
        // 打星、颜色标签、拒绝都用本软件的写入器写进文件（和界面一样）。
        writer.write(&dir.join("soft_rated.jpg"), &rating(2));
        writer.write(&dir.join("soft_labeled.jpg"), &label("Red"));
        writer.write(&dir.join("soft_rejected.jpg"), &rating(-1));
        keep::set(&data, &[shot_of(&dir.join("soft_kept.jpg"))], true).unwrap();
        let shoot = Shoot {
            _tmp: tmp,
            dir,
            data,
            catalog,
        };
        // 除了 soft_unanalyzed 都分析过。
        let rows: Vec<FocusRow> = shoot
            .names()
            .iter()
            .filter(|n| *n != "soft_unanalyzed.jpg")
            .map(|n| {
                let t = task(0, &shoot.dir.join(n));
                FocusRow {
                    key: t.key,
                    size: t.size,
                    mtime_ns: t.mtime_ns,
                    outcome: focus::analyze_file(&t.path, MediaKind::Jpeg).unwrap(),
                }
            })
            .collect();
        shoot.catalog.save_focus(&rows);
        shoot
    }

    fn names(&self) -> BTreeSet<String> {
        std::fs::read_dir(&self.dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    /// 每个文件在这个严格程度下的判断（和服务层同样的输入：现读的结果、标记、保留）。
    fn picks(&self, strictness: f64) -> Vec<(String, Pick)> {
        let keep = KeepMarks::load(&self.data).unwrap();
        self.names()
            .into_iter()
            .map(|name| {
                let path = self.dir.join(&name);
                let t = task(0, &path);
                let stored = self
                    .catalog
                    .focus_get(&[(t.key.clone(), t.size, t.mtime_ns)]);
                let (summary, _, _) = read_summary(&path, &[]);
                let pick = focus::pick(
                    stored.get(&t.key),
                    keep.is_kept(&shot_of(&path)),
                    focus::user_marked(&summary.marks),
                    strictness,
                );
                (name, pick)
            })
            .collect()
    }
}

#[test]
fn only_soft_unkept_unmarked_photos_are_deleted() {
    let shoot = Shoot::new();
    let picks = shoot.picks(LEVEL_STANDARD);
    let expect = [
        ("sharp.jpg", Pick::Sharp),
        ("soft.jpg", Pick::Delete),
        ("soft_kept.jpg", Pick::Kept),
        ("soft_labeled.jpg", Pick::Marked),
        ("soft_rated.jpg", Pick::Marked),
        ("soft_rejected.jpg", Pick::Delete),
        ("soft_unanalyzed.jpg", Pick::NotAnalyzed),
        ("unsure.jpg", Pick::Unsure),
    ];
    assert_eq!(
        picks,
        expect
            .iter()
            .map(|(n, p)| (n.to_string(), *p))
            .collect::<Vec<_>>()
    );
    // 调到最严、最松：保留的、打星的、无法判断的、清晰的都不会变成要删。
    for level in [LEVEL_LOOSE, LEVEL_STRICT] {
        let deletable: Vec<String> = shoot
            .picks(level)
            .into_iter()
            .filter(|(_, p)| *p == Pick::Delete)
            .map(|(n, _)| n)
            .collect();
        assert_eq!(
            deletable,
            ["soft.jpg", "soft_rejected.jpg"],
            "严格程度 {level}"
        );
    }

    // 删：模拟回收站。
    let platform = MockPlatform::new();
    let bin = shoot.dir.parent().unwrap().join("bin");
    platform.set_recycle(|r| r.dir = Some(bin));
    let targets: Vec<Target> = picks
        .iter()
        .filter(|(_, p)| *p == Pick::Delete)
        .map(|(name, _)| {
            Target::of(&shoot.dir.join(name), name, MediaKind::Jpeg, Role::Selected).unwrap()
        })
        .collect();
    let report = Deletion {
        platform: &platform,
        data_dir: &shoot.data,
        storage_roots: &[],
        records: None,
        locked: &mut |_| None,
    }
    .run(&targets)
    .unwrap();
    assert_eq!(report.count(Status::Deleted), 2);
    assert_eq!(
        platform.recycled.lock().unwrap().len(),
        2,
        "进了（模拟）回收站"
    );
    let left = shoot.names();
    for kept in [
        "sharp.jpg",
        "soft_kept.jpg",
        "soft_labeled.jpg",
        "soft_rated.jpg",
        "soft_unanalyzed.jpg",
        "unsure.jpg",
    ] {
        assert!(left.contains(kept), "{kept} 应该还在");
    }
    assert!(!left.contains("soft.jpg") && !left.contains("soft_rejected.jpg"));
}

#[test]
fn keep_survives_reanalysis_and_strictness_changes() {
    let shoot = Shoot::new();
    // 重新分析一遍（覆盖缓存里的结果）。
    let t = task(0, &shoot.dir.join("soft_kept.jpg"));
    let outcome = focus::analyze_file(&t.path, MediaKind::Jpeg).unwrap();
    shoot.catalog.save_focus(&[FocusRow {
        key: t.key,
        size: t.size,
        mtime_ns: t.mtime_ns,
        outcome,
    }]);
    for level in [LEVEL_LOOSE, LEVEL_STANDARD, LEVEL_STRICT] {
        let picks = shoot.picks(level);
        assert!(
            picks.contains(&("soft_kept.jpg".into(), Pick::Kept)),
            "{level}"
        );
    }
    // 取消保留后才会进入要删的范围。
    keep::set(
        &shoot.data,
        &[shot_of(&shoot.dir.join("soft_kept.jpg"))],
        false,
    )
    .unwrap();
    assert!(
        shoot
            .picks(LEVEL_STANDARD)
            .contains(&("soft_kept.jpg".into(), Pick::Delete))
    );
}
