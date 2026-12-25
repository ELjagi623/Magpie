//! 第二轮 P12「审查修复」L4（reports/B5-audit-write-delete.md）的反向用例：确认之后文件被
//! 换成同名、同大小、修改时间也改回去的另一个文件，或就地改了内容再把修改时间改回去，
//! 都不能删；确认框的清单指纹（[`fingerprint`]）也必须不同。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cardcopy_core::media::MediaKind;
use cardcopy_core::recycle::{Deletion, Role, Status, Target, code, fingerprint};
use cardcopy_platform::mock::MockPlatform;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    platform: MockPlatform,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let platform = MockPlatform::new();
    let bin = root.join("bin");
    platform.set_recycle(|r| r.dir = Some(bin));
    Env {
        _tmp: tmp,
        root,
        platform,
    }
}

impl Env {
    fn target(&self, name: &str) -> Target {
        Target::of(
            &self.root.join(name),
            name,
            MediaKind::of_name(name),
            Role::Selected,
        )
        .unwrap()
    }

    fn run(&self, targets: &[Target]) -> Vec<(String, Status, &'static str)> {
        Deletion {
            platform: &self.platform,
            data_dir: &self.root.join("data"),
            storage_roots: &[],
            records: None,
            locked: &mut |_: &Path| None,
        }
        .run(targets)
        .unwrap()
        .items
        .iter()
        .map(|i| (i.name.clone(), i.status, i.code.unwrap_or("")))
        .collect()
    }
}

fn set_mtime(path: &Path, when: SystemTime) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn audit_l4_swapped_for_a_same_size_file_is_not_deleted() {
    let env = env();
    let path = env.root.join("A.JPG");
    fs::write(&path, vec![1u8; 4096]).unwrap();
    let confirmed = vec![env.target("A.JPG")];
    assert!(confirmed[0].file_id.is_some(), "NTFS 上应当取得到文件编号");
    let token = fingerprint(&confirmed);
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();

    // 别的程序导出了另一张同样大小的照片，换到原名下，再把修改时间改回去。
    let other = env.root.join("export.tmp");
    fs::write(&other, vec![9u8; 4096]).unwrap();
    set_mtime(&other, mtime);
    fs::rename(&other, &path).unwrap();
    let now = env.target("A.JPG");
    assert_eq!(
        (now.size, now.mtime_ns),
        (confirmed[0].size, confirmed[0].mtime_ns)
    );

    // 执行时按现状重算的指纹和确认框里的不一样（服务层据此整批拒绝）。
    assert_ne!(fingerprint(std::slice::from_ref(&now)), token);
    // 就算按确认时的清单去删，动手前的逐个核对也拦得住。
    assert_eq!(
        env.run(&confirmed),
        [("A.JPG".to_string(), Status::Failed, code::CHANGED)]
    );
    assert_eq!(fs::read(&path).unwrap(), vec![9u8; 4096]);
}

#[test]
fn audit_l4_rewritten_in_place_with_mtime_put_back_is_not_deleted() {
    let env = env();
    let path = env.root.join("B.JPG");
    fs::write(&path, vec![1u8; 4096]).unwrap();
    let confirmed = vec![env.target("B.JPG")];
    let token = fingerprint(&confirmed);
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    // NTFS 的元数据变化时间有一定粒度，隔一会儿再改。
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(&path, vec![7u8; 4096]).unwrap();
    set_mtime(&path, mtime);
    let now = env.target("B.JPG");
    assert_eq!(
        (now.size, now.mtime_ns, &now.file_id),
        (
            confirmed[0].size,
            confirmed[0].mtime_ns,
            &confirmed[0].file_id
        )
    );
    if confirmed[0].change_time == 0 {
        eprintln!("SKIP 这个卷取不到元数据变化时间");
        return;
    }
    assert_ne!(fingerprint(std::slice::from_ref(&now)), token);
    assert_eq!(
        env.run(&confirmed),
        [("B.JPG".to_string(), Status::Failed, code::CHANGED)]
    );
    assert_eq!(fs::read(&path).unwrap(), vec![7u8; 4096]);
}

#[test]
fn audit_l4_unchanged_files_still_delete() {
    let env = env();
    fs::write(env.root.join("C.JPG"), vec![1u8; 4096]).unwrap();
    let confirmed = vec![env.target("C.JPG")];
    let again = vec![env.target("C.JPG")];
    assert_eq!(fingerprint(&confirmed), fingerprint(&again));
    assert_eq!(
        env.run(&confirmed),
        [("C.JPG".to_string(), Status::Deleted, "")]
    );
}
