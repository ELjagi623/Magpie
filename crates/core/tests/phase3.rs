//! 阶段 3：手动指定素材卡、记住指纹、设置校验。
//! 验收：一张自动识别不了的卡，手动添加后下次插入能自动识别。

use std::fs;

use cardcopy_core::card::{
    CardEvent, CardKind, Detector, MATCHED_KNOWN, MATCHED_MANUAL_ONCE, ManualSource, detect_cards,
    resolve_manual,
};
use cardcopy_core::config::{Config, ConfigStore, DetectionRule, KnownCard};
use cardcopy_platform::mock::MockPlatform;
use cardcopy_platform::{DriveKind, Platform, VolumeInfo};

fn removable(dir: &std::path::Path, label: &str, serial: u32) -> VolumeInfo {
    MockPlatform::removable(dir, label, serial)
}

#[test]
fn unrecognized_card_is_recognized_after_manual_add_and_restart() {
    let tmp = tempfile::tempdir().unwrap();
    // 一张卡：根目录下只有厂商私有目录，默认识别规则都不匹配。
    let card_dir = tmp.path().join("E");
    fs::create_dir_all(card_dir.join("XYZCAM/CLIPS")).unwrap();
    fs::write(card_dir.join("XYZCAM/CLIPS/A001.MOV"), b"video").unwrap();

    let platform = MockPlatform::new();
    let vol = removable(&card_dir, "XYZ_CARD", 0xCAFE_0001);
    platform.insert(vol.clone());

    let store = ConfigStore::new(tmp.path().join("config.toml"));
    let (mut cfg, _) = store.load().unwrap();
    let mut det = Detector::new();
    assert!(
        det.update(detect_cards(&platform.list_volumes().unwrap(), &cfg))
            .is_empty(),
        "默认规则不应识别这张卡"
    );

    // 用户手动指定卡里的某个文件夹 → 整张卡被登记。
    let src = resolve_manual(&card_dir.join("XYZCAM"), &platform, &cfg).unwrap();
    let ManualSource::WholeCard {
        card,
        known,
        fixed_disk,
    } = src
    else {
        panic!("可移动卷上的文件夹应按整张卡处理");
    };
    assert!(!fixed_disk);
    assert_eq!(card.root, card_dir, "以卷根目录为准，而不是选中的子文件夹");
    assert!(cfg.remember_card(known));
    store.save(&cfg).unwrap();

    // 模拟软件重启：重新读取配置。
    let (cfg, _) = store.load().unwrap();
    assert_eq!(cfg.known_cards.len(), 1);
    let mut det = Detector::new();

    // 拔卡再插入：自动识别。
    platform.remove(&card_dir);
    assert!(
        det.update(detect_cards(&platform.list_volumes().unwrap(), &cfg))
            .is_empty()
    );
    platform.insert(vol);
    let ev = det.update(detect_cards(&platform.list_volumes().unwrap(), &cfg));
    match ev.as_slice() {
        [CardEvent::Inserted(c)] => {
            assert_eq!(c.serial, Some(0xCAFE_0001));
            assert_eq!(c.matched_by, [MATCHED_KNOWN]);
        }
        other => panic!("应识别为插入：{other:?}"),
    }
}

#[test]
fn reformatted_card_with_new_serial_is_not_recognized() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.remember_card(KnownCard {
        volume_serial: 1,
        label: "A".into(),
        added_at: String::new(),
    });
    let vols = [removable(tmp.path(), "A", 2)];
    assert!(
        detect_cards(&vols, &cfg).is_empty(),
        "指纹 = 序列号 + 卷标，序列号变了就不认"
    );
}

#[test]
fn folder_on_fixed_disk_is_one_time_only() {
    let tmp = tempfile::tempdir().unwrap();
    let disk = tmp.path().join("D");
    let folder = disk.join("Backup/SD1");
    fs::create_dir_all(&folder).unwrap();
    let platform = MockPlatform::new();
    platform.insert(VolumeInfo {
        kind: DriveKind::Fixed,
        ..removable(&disk, "DATA", 7)
    });
    let src = resolve_manual(&folder, &platform, &Config::default()).unwrap();
    let ManualSource::OneTimeFolder(card) = src else {
        panic!("固定盘上的文件夹不能记住指纹，否则整块硬盘以后都会被当成卡");
    };
    assert_eq!(card.kind, CardKind::Virtual);
    assert_eq!(card.matched_by, [MATCHED_MANUAL_ONCE]);
    assert_eq!(card.serial, None);
}

#[test]
fn fixed_volume_root_is_whole_card_with_warning() {
    // 显示为「本地磁盘」的读卡器：用户指定整个盘符。
    let tmp = tempfile::tempdir().unwrap();
    let platform = MockPlatform::new();
    platform.insert(VolumeInfo {
        kind: DriveKind::Fixed,
        ..removable(tmp.path(), "CARD", 9)
    });
    match resolve_manual(tmp.path(), &platform, &Config::default()).unwrap() {
        ManualSource::WholeCard {
            fixed_disk, known, ..
        } => {
            assert!(fixed_disk, "固定磁盘需要界面额外提醒");
            assert_eq!(known.volume_serial, 9);
            assert!(!known.added_at.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn system_volume_root_is_rejected_but_its_folders_are_one_time() {
    let tmp = tempfile::tempdir().unwrap();
    let sub = tmp.path().join("Users/me/Pictures");
    fs::create_dir_all(&sub).unwrap();
    let platform = MockPlatform::new();
    platform.insert(VolumeInfo {
        kind: DriveKind::Fixed,
        is_system: true,
        ..removable(tmp.path(), "OS", 1)
    });
    let cfg = Config::default();
    assert!(resolve_manual(tmp.path(), &platform, &cfg).is_err());
    assert!(matches!(
        resolve_manual(&sub, &platform, &cfg).unwrap(),
        ManualSource::OneTimeFolder(_)
    ));
}

#[test]
fn missing_path_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let platform = MockPlatform::new();
    assert!(resolve_manual(&tmp.path().join("nope"), &platform, &Config::default()).is_err());
}

#[test]
fn remember_is_idempotent_and_forget_works() {
    let mut cfg = Config::default();
    let k = KnownCard {
        volume_serial: 5,
        label: "X".into(),
        added_at: "t".into(),
    };
    assert!(cfg.remember_card(k.clone()));
    assert!(!cfg.remember_card(k.clone()), "重复登记不应产生两条");
    assert!(cfg.remember_card(KnownCard {
        label: "Y".into(),
        ..k.clone()
    }));
    assert!(cfg.forget_card(5, "X"));
    assert!(!cfg.forget_card(5, "X"));
    assert_eq!(cfg.known_cards.len(), 1);
}

#[test]
fn settings_validation_lists_all_problems() {
    let mut cfg = Config::default();
    assert!(cfg.validate().is_ok());
    cfg.default_root = Some("relative".into());
    cfg.detection_rules.push(DetectionRule {
        name: " ".into(),
        path: "../x".into(),
        enabled: true,
    });
    cfg.detection_rules.push(DetectionRule {
        name: "dup".into(),
        path: "dcim".into(),
        enabled: true,
    });
    let errs = cfg.validate().unwrap_err();
    assert_eq!(errs.len(), 4, "{errs:?}"); // 根目录、缺名称、路径非法、与 DCIM 重复
}

#[test]
fn normalize_cleans_user_input() {
    let mut cfg = Config {
        detection_rules: vec![DetectionRule {
            name: "  我的相机 ".into(),
            path: " \\PRIVATE\\XYZ\\ ".into(),
            enabled: true,
        }],
        ..Default::default()
    };
    cfg.normalize();
    assert_eq!(cfg.detection_rules[0].name, "我的相机");
    assert_eq!(cfg.detection_rules[0].path, "PRIVATE/XYZ");
    assert!(cfg.validate().is_ok());
}

#[test]
fn custom_rule_takes_effect() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("XYZCAM")).unwrap();
    let mut cfg = Config::default();
    let vols = [removable(tmp.path(), "C", 3)];
    assert!(detect_cards(&vols, &cfg).is_empty());
    cfg.detection_rules.push(DetectionRule {
        name: "XYZ 相机".into(),
        path: "XYZCAM".into(),
        enabled: true,
    });
    assert_eq!(detect_cards(&vols, &cfg)[0].matched_by, ["XYZ 相机"]);
}
