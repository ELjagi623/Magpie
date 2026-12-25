//! P10-6（R14.2）：不支持回收站、或说不清能不能找回时整批拒绝，**一个文件都不删**，原因
//! 代码可读。全部用模拟平台。

mod p10_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::media::MediaKind;
use cardcopy_core::recycle::{Deletion, Role, Status, Target, code, precheck};
use cardcopy_platform::mock::MockPlatform;
use cardcopy_platform::{BusType, DriveKind, RecycleBinState, VolumeInfo};

use p10_common::put;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    platform: MockPlatform,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        // 规范化过的路径：模拟平台按路径前缀认卷。
        let real = fs::canonicalize(tmp.path()).unwrap();
        let root = PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\"));
        let platform = MockPlatform::new();
        let bin = root.join("bin");
        platform.set_recycle(|r| r.dir = Some(bin));
        Env {
            _tmp: tmp,
            root,
            platform,
        }
    }

    fn files(&self) -> Vec<Target> {
        ["a.jpg", "b.jpg", "c.jpg"]
            .iter()
            .map(|name| {
                let path = self.root.join("photos").join(name);
                if !path.exists() {
                    put(&self.root, &format!("photos/{name}"), vec![1; 1000]);
                }
                Target::of(&path, name, MediaKind::Jpeg, Role::Selected).unwrap()
            })
            .collect()
    }

    /// 整批被拒绝（原因代码 `want`），一个文件都没动。
    fn refused(&self, targets: &[Target], want: &str) {
        let data = self.root.join("data");
        let refusal = Deletion {
            platform: &self.platform,
            data_dir: &data,
            storage_roots: &[],
            records: None,
            locked: &mut |_| None,
        }
        .run(targets)
        .unwrap_err();
        assert_eq!(refusal.code, want, "{refusal:?}");
        let message = refusal.message();
        assert!(
            !message.is_empty() && !message.starts_with("delete."),
            "{message}"
        );
        for t in targets {
            assert!(t.path.is_file(), "{} 被删了", t.path.display());
        }
        assert!(self.platform.recycled.lock().unwrap().is_empty(), "{want}");
    }

    fn volume(&self, change: impl FnOnce(&mut VolumeInfo)) {
        let mut volume = MockPlatform::fixed(self.root.clone(), "Disk", 7);
        change(&mut volume);
        self.platform.insert(volume);
    }

    fn bin(&self, used: u64, capacity: Option<u64>, disabled: bool) {
        self.platform.set_recycle(|r| {
            r.state = Some(RecycleBinState {
                used_bytes: used,
                capacity_bytes: capacity,
                disabled,
            })
        });
    }
}

#[test]
fn volumes_that_cannot_be_trusted_refuse_the_whole_batch() {
    type Change = fn(&mut VolumeInfo);
    let cases: [(Change, &str); 8] = [
        (|v| v.kind = DriveKind::Removable, code::REMOVABLE),
        (|v| v.kind = DriveKind::Remote, code::NETWORK),
        (|v| v.kind = DriveKind::CdRom, code::NOT_FIXED),
        (|v| v.kind = DriveKind::RamDisk, code::NOT_FIXED),
        (|v| v.kind = DriveKind::Unknown, code::NOT_FIXED),
        (|v| v.removable_media = true, code::REMOVABLE),
        (|v| v.bus = BusType::Sd, code::REMOVABLE),
        (|v| v.volume_guid = None, code::UNKNOWN_VOLUME),
    ];
    for (change, want) in cases {
        let env = Env::new();
        env.volume(change);
        env.refused(&env.files(), want);
    }
}

#[test]
fn recycle_bin_settings_refuse_the_whole_batch() {
    let env = Env::new();
    env.volume(|_| {});
    let files = env.files();
    let total: u64 = files.iter().map(|f| f.size).sum();

    env.platform.set_recycle(|r| r.query_fails = true);
    env.refused(&files, code::BIN_UNAVAILABLE);
    env.platform.set_recycle(|r| r.query_fails = false);

    // NukeOnDelete=1 或组策略。
    env.bin(0, Some(1 << 30), true);
    env.refused(&files, code::BIN_DISABLED);
    // 系统里没有容量记录。
    env.bin(0, None, false);
    env.refused(&files, code::BIN_UNKNOWN);
    // 超过 MaxCapacity。
    env.bin(0, Some(total - 1), false);
    env.refused(&files, code::OVER_CAPACITY);
    // 放得下这批，但会挤掉回收站里原有的东西。
    env.bin(1000, Some(total + 999), false);
    env.refused(&files, code::WOULD_PURGE);
    // 刚好放得下才通过。
    env.bin(1000, Some(total + 1000), false);
    assert!(precheck(&env.platform, &files).is_ok());
}

#[test]
fn odd_targets_refuse_the_whole_batch() {
    let env = Env::new();
    env.volume(|_| {});
    // 清单里混进一个目录。
    let mut files = env.files();
    fs::create_dir_all(env.root.join("photos/sub")).unwrap();
    let mut folder = files[0].clone();
    folder.path = env.root.join("photos/sub");
    files.push(folder);
    let data = env.root.join("data");
    let run = |targets: &[Target]| {
        Deletion {
            platform: &env.platform,
            data_dir: &data,
            storage_roots: &[],
            records: None,
            locked: &mut |_| None,
        }
        .run(targets)
        .map(|_| ())
        .map_err(|e| e.code)
    };
    assert_eq!(run(&files), Err(code::NOT_A_FILE));
    files.pop();
    // 确认以后有一个不见了。
    fs::remove_file(&files[2].path).unwrap();
    assert_eq!(run(&files), Err(code::GONE));
    assert!(files[0].path.is_file() && files[1].path.is_file());
    // 网络路径。
    let mut unc = files[0].clone();
    unc.path = Path::new(r"\\nas\share\a.jpg").to_path_buf();
    assert!(run(&[unc]).is_err());
    // 日志写不下来就不删。
    fs::create_dir_all(env.root.join("blocked")).unwrap();
    fs::write(env.root.join("blocked/records"), b"in the way").unwrap();
    let refusal = Deletion {
        platform: &env.platform,
        data_dir: &env.root.join("blocked"),
        storage_roots: &[],
        records: None,
        locked: &mut |_| None,
    }
    .run(&files[..2])
    .unwrap_err();
    assert_eq!(refusal.code, code::LOG_FAILED);
    assert!(files[0].path.is_file());
}

/// 动手前系统不肯放进回收站、或删完无法确认：停下整批，后面的一个都不动。
#[test]
fn an_unclear_result_stops_the_batch() {
    for vanish in [false, true] {
        let env = Env::new();
        env.volume(|_| {});
        let files = env.files();
        env.platform.set_recycle(|r| {
            if vanish {
                r.vanish.push(files[1].path.clone());
            } else {
                r.would_not_recycle.push(files[1].path.clone());
            }
        });
        let data = env.root.join("data");
        let report = Deletion {
            platform: &env.platform,
            data_dir: &data,
            storage_roots: &[],
            records: None,
            locked: &mut |_| None,
        }
        .run(&files)
        .unwrap();
        assert!(report.aborted);
        let got: Vec<_> = report.items.iter().map(|i| (i.status, i.code)).collect();
        let want = if vanish {
            code::UNCONFIRMED
        } else {
            code::WOULD_NOT_RECYCLE
        };
        assert_eq!(
            got,
            [
                (Status::Deleted, None),
                (Status::Failed, Some(want)),
                (Status::Kept, Some(code::ABORTED)),
            ]
        );
        assert!(files[2].path.is_file());
        assert_eq!(files[1].path.is_file(), !vanish);
    }
}
