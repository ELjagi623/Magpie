//! 阶段 4：清卡。验收：只有校验通过才能清卡；对系统盘、非当前卡的操作会被拒绝。
//! 全部使用模拟平台，不会格式化或删除任何真实磁盘上的东西（只动临时文件夹）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, detect_cards, virtual_card};
use cardcopy_core::clear::{ClearMode, code, delete_files, eject, plan_clear, quick_format};
use cardcopy_core::config::{Config, KnownCard};
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::i18n::{Lang, tr_in};
use cardcopy_core::import::{ImportOptions, ImportReport, run_import};
use cardcopy_core::plan::plan_single;
use cardcopy_platform::mock::MockPlatform;
use cardcopy_platform::{BusType, DriveKind, Platform, VolumeInfo};

const SERIAL: u32 = 0x5D00_0001;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    platform: MockPlatform,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        Env {
            _tmp: tmp,
            root,
            cfg: Config::default(),
            platform: MockPlatform::new(),
        }
    }

    fn card_dir(&self) -> PathBuf {
        self.root.join("E")
    }

    /// 插入一张读卡器里的卡并完成一次校验通过的拷贝。
    fn copied_card(&self, vol: VolumeInfo) -> ImportReport {
        let dir = self.card_dir();
        generate_fake_card(
            &dir,
            &FakeCardSpec {
                photos: 6,
                photo_bytes: 16 * 1024,
                videos: 1,
                video_bytes: 64 * 1024,
                seed: 3,
            },
        )
        .unwrap();
        self.platform.insert(vol);
        let mut cfg = self.cfg.clone();
        // 让固定盘等也能被识别出来，以便测试护栏本身。
        cfg.known_cards.push(KnownCard {
            volume_serial: SERIAL,
            label: "SD".into(),
            added_at: String::new(),
        });
        let card = detect_cards(&self.platform.list_volumes().unwrap(), &cfg)
            .into_iter()
            .next()
            .expect("应识别出卡");
        self.import(&card)
    }

    fn import(&self, card: &Card) -> ImportReport {
        let project = self.root.join("Photos").join("p");
        fs::create_dir_all(&project).unwrap();
        let opts = ImportOptions::from_config(&self.cfg, self.root.join("data"));
        let plan = plan_single(card, &project, &opts, &self.platform).unwrap();
        let r = run_import(
            card,
            &plan,
            &opts,
            &self.platform,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(r.all_verified());
        r
    }

    fn sd(&self) -> VolumeInfo {
        MockPlatform::removable(self.card_dir(), "SD", SERIAL)
    }

    /// 修改模拟卷的属性（模拟换卡、系统盘等）。
    fn tweak(&self, f: impl FnOnce(&mut VolumeInfo)) {
        let mut v = self
            .platform
            .list_volumes()
            .unwrap()
            .into_iter()
            .find(|v| v.root == self.card_dir())
            .unwrap();
        f(&mut v);
        self.platform.insert(v);
    }
}

/// 拒绝原因的稳定代码（P12：文字随界面语言变，测试只看代码）。
fn refused(r: cardcopy_core::Result<impl std::fmt::Debug>) -> &'static str {
    match r {
        Err(CoreError::ClearRefused(refusal)) => refusal.code,
        other => panic!("应被拒绝，实际：{other:?}"),
    }
}

fn files_under(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(base: &Path, d: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    walk(dir, dir, &mut out);
    out
}

// ---------- 删除素材文件 ----------

#[test]
fn delete_removes_only_verified_copied_files() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    let dir = env.card_dir();
    let copies_before = files_under(report.project_dir());
    // 拷贝之后卡上新增的文件：不在清单里，必须保留。
    fs::write(dir.join("DCIM/100TEST/NEW00001.JPG"), b"new").unwrap();

    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    assert_eq!(plan.file_count, report.source_files);
    assert!(plan.extra_warning.is_none());
    let mut progress = Vec::new();
    let rep = delete_files(&plan, &env.platform, &mut |d, t| progress.push((d, t))).unwrap();
    assert_eq!(rep.deleted, report.source_files);
    assert!(rep.skipped.is_empty() && rep.failed.is_empty(), "{rep:?}");
    assert_eq!(progress.last(), Some(&(plan.file_count, plan.file_count)));

    let left: Vec<_> = files_under(&dir).into_keys().collect();
    assert_eq!(
        left,
        [
            "DCIM/100TEST/NEW00001.JPG",
            "System Volume Information/IndexerVolumeGuid"
        ],
        "只保留未拷贝的文件"
    );
    assert!(dir.join("PRIVATE/M4ROOT/CLIP").is_dir(), "目录结构保留");
    assert_eq!(
        files_under(report.project_dir()),
        copies_before,
        "拷贝出的文件不受影响"
    );
}

#[test]
fn not_verified_cannot_be_cleared() {
    let env = Env::new();
    let mut report = env.copied_card(env.sd());
    report.entries[0].verified = false;
    let msg = refused(plan_clear(
        &report,
        ClearMode::DeleteFiles,
        &env.platform,
        &env.cfg,
    ));
    assert_eq!(msg, code::NOT_VERIFIED);
    // 格式化只提示：没通过校验的算没有备份，要用户确认（R7.2）。
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    assert_eq!(plan.breakdown.unbacked.files, 1);
    let msg = refused(quick_format(&plan, &env.platform, &mut env.cfg.clone()));
    assert_eq!(msg, code::UNBACKED_ACK_REQUIRED);
}

#[test]
fn system_disk_is_refused() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    env.tweak(|v| v.is_system = true);
    for mode in [ClearMode::DeleteFiles, ClearMode::QuickFormat] {
        let msg = refused(plan_clear(&report, mode, &env.platform, &env.cfg));
        assert_eq!(msg, code::SYSTEM_DISK);
    }
}

#[test]
fn volume_with_pagefile_is_refused() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    env.tweak(|v| v.has_pagefile = true);
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg
        )),
        code::PAGEFILE
    );
}

#[test]
fn swapped_or_removed_card_is_refused() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    env.tweak(|v| v.serial ^= 1);
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg
        )),
        code::DIFFERENT_CARD
    );
    env.tweak(|v| {
        v.serial = SERIAL;
        v.label = "OTHER".into();
    });
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg
        )),
        code::DIFFERENT_CARD
    );
    env.platform.remove(&env.card_dir());
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg
        )),
        code::CARD_REMOVED
    );
}

#[test]
fn card_swapped_after_confirmation_is_caught_before_deleting() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    let before = files_under(&env.card_dir());
    env.tweak(|v| v.serial ^= 0xFF); // 确认对话框打开期间换了卡
    let msg = refused(delete_files(&plan, &env.platform, &mut |_, _| {}));
    assert_eq!(msg, code::DIFFERENT_CARD);
    assert_eq!(files_under(&env.card_dir()), before, "一个文件都不能删");

    let mut cfg = env.cfg.clone();
    let mut fplan = plan.clone();
    fplan.mode = ClearMode::QuickFormat;
    assert!(quick_format(&fplan, &env.platform, &mut cfg).is_err());
    assert!(
        env.platform.formatted.lock().unwrap().is_empty(),
        "不能格式化"
    );
}

#[test]
fn fixed_disk_requires_registration_and_extra_warning() {
    let env = Env::new();
    let report = env.copied_card(MockPlatform::fixed(env.card_dir(), "SD", SERIAL));
    // 没登记：拒绝
    let msg = refused(plan_clear(
        &report,
        ClearMode::DeleteFiles,
        &env.platform,
        &env.cfg,
    ));
    assert_eq!(msg, code::LOCAL_DISK_UNREGISTERED);
    // 登记过：允许，但带额外警告
    let mut cfg = env.cfg.clone();
    cfg.remember_card(KnownCard {
        volume_serial: SERIAL,
        label: "SD".into(),
        added_at: String::new(),
    });
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &cfg).unwrap();
    // 警告文字按当前语言生成：和两种语言里的任一种一致即可（不依赖进程语言）。
    let warning = plan.extra_warning.unwrap();
    let root = env.card_dir();
    let bus = format!("{:?}", plan.volume.bus);
    assert!(
        [Lang::Zh, Lang::En].iter().any(|l| tr_in(
            *l,
            "clear.guard.local_disk_warning",
            &[("root", &root.display()), ("bus", &bus)]
        ) == warning),
        "{warning}"
    );
}

#[test]
fn fixed_kind_on_sd_bus_is_treated_as_card() {
    let env = Env::new();
    let report = env.copied_card(VolumeInfo {
        bus: BusType::Sd,
        ..MockPlatform::fixed(env.card_dir(), "SD", SERIAL)
    });
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    assert!(plan.extra_warning.is_none());
}

#[test]
fn non_local_volumes_are_refused() {
    for kind in [
        DriveKind::Remote,
        DriveKind::CdRom,
        DriveKind::RamDisk,
        DriveKind::Unknown,
    ] {
        let env = Env::new();
        let report = env.copied_card(env.sd());
        env.tweak(|v| v.kind = kind);
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg,
        ));
    }
}

#[test]
fn destination_on_the_card_is_refused() {
    let env = Env::new();
    let mut report = env.copied_card(env.sd());
    report.targets = vec![env.card_dir().join("backup")];
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg
        )),
        code::DEST_ON_CARD
    );
}

#[test]
// 测试结束时去掉只读属性以便清理临时目录；本工具只在 Windows 上运行，不涉及 Unix 权限位。
#[allow(clippy::permissions_set_readonly_false)]
fn changed_and_protected_files_are_skipped() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    let dir = env.card_dir();
    // 确认后、执行前：一个文件被相机改动（大小变），一个文件被设为只读（相机里的保护）。
    fs::write(dir.join("DCIM/100TEST/DSC00001.JPG"), b"changed").unwrap();
    let protected = dir.join("DCIM/100TEST/DSC00002.ARW");
    let mut perm = fs::metadata(&protected).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&protected, perm.clone()).unwrap();

    let rep = delete_files(&plan, &env.platform, &mut |_, _| {}).unwrap();
    assert_eq!(rep.deleted, plan.file_count - 2);
    assert_eq!(rep.skipped.len(), 2, "{:?}", rep.skipped);
    assert!(dir.join("DCIM/100TEST/DSC00001.JPG").exists());
    assert!(protected.exists());
    perm.set_readonly(false);
    fs::set_permissions(&protected, perm).unwrap();
}

// ---------- 虚拟卡 ----------

#[test]
fn virtual_card_can_only_delete_files() {
    let env = Env::new();
    let dir = env.root.join("folder-card");
    generate_fake_card(
        &dir,
        &FakeCardSpec {
            photos: 2,
            videos: 0,
            photo_bytes: 1024,
            ..Default::default()
        },
    )
    .unwrap();
    let card = virtual_card(&dir, &env.cfg).unwrap();
    let report = env.import(&card);
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::QuickFormat,
            &env.platform,
            &env.cfg
        )),
        code::VIRTUAL_FORMAT
    );
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    assert_eq!(
        delete_files(&plan, &env.platform, &mut |_, _| {})
            .unwrap()
            .deleted,
        4
    );
    assert!(eject(&card, &env.platform).is_err(), "文件夹来源不需要弹出");
}

#[test]
fn virtual_card_on_system_disk_is_refused() {
    let env = Env::new();
    let dir = env.root.join("Users/me/Pictures/sd");
    generate_fake_card(
        &dir,
        &FakeCardSpec {
            photos: 1,
            videos: 0,
            photo_bytes: 1024,
            ..Default::default()
        },
    )
    .unwrap();
    let card = virtual_card(&dir, &env.cfg).unwrap();
    let report = env.import(&card);
    env.platform.insert(VolumeInfo {
        is_system: true,
        ..MockPlatform::fixed(env.root.join("Users"), "OS", 1)
    });
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::DeleteFiles,
            &env.platform,
            &env.cfg
        )),
        code::SYSTEM_DISK
    );
}

// ---------- 快速格式化 ----------

#[test]
fn quick_format_keeps_fs_and_label_and_updates_fingerprint() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    assert_eq!(
        plan.file_count,
        report.source_files + 1,
        "格式化清除卡上全部文件（含系统文件）"
    );

    let mut cfg = env.cfg.clone();
    cfg.remember_card(KnownCard {
        volume_serial: SERIAL,
        label: "SD".into(),
        added_at: String::new(),
    });
    let rep = quick_format(&plan, &env.platform, &mut cfg).unwrap();
    let req = env.platform.formatted.lock().unwrap()[0].clone();
    assert_eq!(
        (
            req.fs_type.as_str(),
            req.label.as_str(),
            req.expected_serial
        ),
        ("exFAT", "SD", SERIAL)
    );
    assert!(files_under(&env.card_dir()).is_empty());
    assert_ne!(rep.new_serial, SERIAL);
    assert!(rep.fingerprint_updated);
    assert_eq!(cfg.known_cards.len(), 1);
    assert_eq!(
        cfg.known_cards[0].volume_serial, rep.new_serial,
        "记住的指纹换成新序列号"
    );
}

#[test]
fn quick_format_without_registration_does_not_touch_known_cards() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    let mut cfg = env.cfg.clone();
    let rep = quick_format(&plan, &env.platform, &mut cfg).unwrap();
    assert!(!rep.fingerprint_updated);
    assert!(cfg.known_cards.is_empty());
}

#[test]
fn fat32_over_32gb_cannot_be_formatted() {
    let env = Env::new();
    let report = env.copied_card(VolumeInfo {
        fs_type: "FAT32".into(),
        total_bytes: 64 << 30,
        ..env.sd()
    });
    assert_eq!(
        refused(plan_clear(
            &report,
            ClearMode::QuickFormat,
            &env.platform,
            &env.cfg
        )),
        code::FAT32_TOO_LARGE
    );
    // 删除文件不受影响
    assert!(plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).is_ok());

    // 不超过 32GB 的 FAT32 卡可以格式化。容量是卡身份的一部分（拷贝后容量「变了」
    // 等于换了卡），所以另插一张从一开始就是 16GB 的卡。
    let small = Env::new();
    let report = small.copied_card(VolumeInfo {
        fs_type: "FAT32".into(),
        total_bytes: 16 << 30,
        ..small.sd()
    });
    assert!(plan_clear(&report, ClearMode::QuickFormat, &small.platform, &small.cfg).is_ok());
}

#[test]
fn format_failure_changes_nothing() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    *env.platform.fail_format.lock().unwrap() = Some(std::io::ErrorKind::Interrupted); // 例如取消了 UAC
    let before = files_under(&env.card_dir());
    let mut cfg = env.cfg.clone();
    assert!(quick_format(&plan, &env.platform, &mut cfg).is_err());
    assert_eq!(files_under(&env.card_dir()), before);
    assert_eq!(cfg, env.cfg);
}

#[test]
fn eject_removes_volume() {
    let env = Env::new();
    let report = env.copied_card(env.sd());
    eject(&report.card, &env.platform).unwrap();
    assert!(env.platform.list_volumes().unwrap().is_empty());
    assert_eq!(env.platform.ejected.lock().unwrap().len(), 1);
}
