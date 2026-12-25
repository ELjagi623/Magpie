//! P6（R9.8、R9.9）：拷贝开始之后目标换了盘（同一盘符换成冒充盘），或项目文件夹整个
//! 没了——立即停下，不往别的盘上写任何东西，也不重建原来的路径。用模拟平台表示。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use cardcopy_core::card::virtual_card;
use cardcopy_core::config::Config;
use cardcopy_core::fixture::media::{ExifSpec, put_fuji_pair};
use cardcopy_core::import::{ImportEvent, ImportOptions, Phase, run_import};
use cardcopy_core::plan::plan_single;
use cardcopy_platform::VolumeInfo;
use cardcopy_platform::identity::real_path;
use cardcopy_platform::mock::MockPlatform;

fn disk(root: &Path, guid: &str) -> VolumeInfo {
    VolumeInfo {
        volume_guid: Some(format!(r"\?\Volume{{{guid}}}\")),
        ..MockPlatform::fixed(root, "BACKUP", 0)
    }
}

/// 目录里的全部条目（相对路径）→ 大小；文件夹记 `None`。
fn listing(root: &Path) -> BTreeMap<PathBuf, Option<u64>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let size = path.is_file().then(|| fs::metadata(&path).unwrap().len());
            if size.is_none() {
                pending.push(path.clone());
            }
            out.insert(path.strip_prefix(root).unwrap().to_path_buf(), size);
        }
    }
    out
}

#[test]
fn a_destination_that_changes_after_the_start_gets_nothing() {
    for impostor_present in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let base = real_path(tmp.path()).unwrap();
        let card_dir = base.join("card");
        put_fuji_pair(&card_dir, 1, &ExifSpec::fuji("2026:11:27 10:00:00"), 5000).unwrap();
        let drive = base.join("E");
        let project = drive.join("Photos").join("2026.11.27 - A");
        fs::create_dir_all(&project).unwrap();
        let platform = MockPlatform::new();
        platform.insert(disk(&drive, "original"));
        let cfg = Config::default();
        let card = virtual_card(&card_dir, &cfg).unwrap();
        let opts = ImportOptions::from_config(&cfg, base.join("data"));
        let plan = plan_single(&card, &project, &opts, &platform).unwrap();

        let mut swapped = None;
        let err = run_import(
            &card,
            &plan,
            &opts,
            &platform,
            &mut |event| {
                if !matches!(event, ImportEvent::PhaseStarted(Phase::Copying)) || swapped.is_some()
                {
                    return;
                }
                // 第一个文件写入之前：原盘被拿走。
                platform.remove(&drive);
                fs::rename(&drive, base.join("shelf")).unwrap();
                if impostor_present {
                    // 冒充盘占了同一个盘符，连项目文件夹都同名。
                    fs::create_dir_all(&project).unwrap();
                    platform.insert(disk(&drive, "impostor"));
                    swapped = Some(listing(&drive));
                } else {
                    swapped = Some(BTreeMap::new());
                }
            },
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert_eq!(err.code(), "import.destination_removed", "{err}");
        if impostor_present {
            assert_eq!(Some(listing(&drive)), swapped, "冒充盘上什么都没多出来");
        } else {
            assert!(!drive.exists(), "不重建原来的路径");
        }
    }
}
