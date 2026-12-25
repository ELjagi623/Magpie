//! 安全审查 I2（R1.3 / R7.3）：系统排除名单里的东西既不拷贝也不阻止格式化，所以手改
//! 配置绝不能让它盖住素材：认不出的名字拒绝加载，素材目录里面不套用。

use std::fs;
use std::path::Path;

use cardcopy_core::card::virtual_card;
use cardcopy_core::config::{Config, ConfigStore, default_exclude_names, is_system_junk_name};
use cardcopy_core::scan::{Category, ScanResult, ScanRules, scan_card};

fn put(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, rel).unwrap();
}

const FILES: [&str; 10] = [
    "DCIM/104_FUJI/DSCF0001.RAF",
    "DCIM/104_FUJI/DSCF0001.JPG",
    "DCIM/.Trashes/501/DSCF0009.JPG",
    "DCIM/104_FUJI/Thumbs.db",
    "PRIVATE/M4ROOT/CLIP/C0001.MP4",
    "wedding/IMG_0001.JPG",
    "DSCF0100.RAF",
    ".Trashes/501/old.JPG",
    "System Volume Information/IndexerVolumeGuid",
    "misc/Thumbs.db",
];

/// 手改配置时可能误加的名字。
const DANGEROUS: [&str; 8] = [
    "DCIM",
    "104_FUJI",
    "PRIVATE",
    "M4ROOT",
    "CLIP",
    "wedding",
    "DSCF0100.RAF",
    "DSCF0001.JPG",
];

fn card() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in FILES {
        put(dir.path(), rel);
    }
    dir
}

fn greedy_config() -> Config {
    let mut cfg = Config::default();
    cfg.exclude_names
        .extend(DANGEROUS.iter().map(|s| s.to_string()));
    cfg.exclude_names.push("Thumbs.db".into());
    cfg
}

fn copyable(scan: &ScanResult) -> Vec<&str> {
    scan.copyable().map(|f| f.rel.as_str()).collect()
}

fn system(scan: &ScanResult) -> Vec<&str> {
    scan.system.iter().map(|s| s.rel.as_str()).collect()
}

#[test]
fn dangerous_names_are_refused_when_the_config_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::new(dir.path().join("config.toml"));
    store.save(&greedy_config()).unwrap();
    let (loaded, outcome) = store.load().unwrap();
    let mut expected = default_exclude_names();
    expected.push("Thumbs.db".into());
    assert_eq!(loaded.exclude_names, expected);
    assert_eq!(outcome.fixes.len(), 1, "{:?}", outcome.fixes);
    for name in DANGEROUS {
        assert!(
            outcome.fixes[0].contains(name),
            "{name}: {:?}",
            outcome.fixes
        );
    }
    // 写回去了，下次读不再带着它们。
    assert!(store.load().unwrap().1.fixes.is_empty());
    // 保存设置时的校验同样拒绝。
    assert_eq!(
        greedy_config().validate().unwrap_err().len(),
        DANGEROUS.len()
    );
    assert!(Config::default().validate().is_ok());
    assert!(
        default_exclude_names()
            .iter()
            .all(|n| is_system_junk_name(n))
    );
}

#[test]
fn the_scan_ignores_dangerous_names_and_never_skips_inside_media_folders() {
    let dir = card();
    // 就算绕过加载时的检查（直接拿着这份配置扫描），危险名称也不生效。
    let rules = ScanRules::from_config(&greedy_config());
    let scan = scan_card(dir.path(), &rules).unwrap();
    assert_eq!(
        system(&scan),
        [".Trashes/", "System Volume Information/", "misc/Thumbs.db"]
    );
    let files = copyable(&scan);
    for rel in &FILES[..7] {
        assert!(files.contains(rel), "{rel} 不能被排除：{files:?}");
    }
    let category = |rel: &str| scan.files.iter().find(|f| f.rel == rel).map(|f| f.category);
    assert_eq!(
        category("DCIM/.Trashes/501/DSCF0009.JPG"),
        Some(Category::Media)
    );
    assert_eq!(category("wedding/IMG_0001.JPG"), Some(Category::Unknown));
}

#[test]
fn disabled_detection_rules_still_protect_their_folders() {
    let dir = card();
    let mut cfg = greedy_config();
    for rule in &mut cfg.detection_rules {
        rule.enabled = false;
    }
    // 连规则整条删掉，内置默认目录也还护着。
    for cfg in [cfg.clone(), {
        cfg.detection_rules.clear();
        cfg
    }] {
        let scan = scan_card(dir.path(), &ScanRules::from_config(&cfg)).unwrap();
        let files = copyable(&scan);
        for rel in &FILES[..7] {
            assert!(files.contains(rel), "{rel}：{files:?}");
        }
    }
}

#[test]
fn a_folder_source_without_media_folders_only_skips_junk_at_its_top() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "shoot/a.JPG",
        "shoot/.Trashes/b.JPG",
        ".Trashes/c.JPG",
        "d.JPG",
    ] {
        put(dir.path(), rel);
    }
    let cfg = greedy_config();
    let card = virtual_card(dir.path(), &cfg).unwrap();
    let scan = scan_card(dir.path(), &ScanRules::for_card(&card, &cfg)).unwrap();
    assert_eq!(
        copyable(&scan),
        ["d.JPG", "shoot/.Trashes/b.JPG", "shoot/a.JPG"]
    );
    assert_eq!(system(&scan), [".Trashes/"]);
}
