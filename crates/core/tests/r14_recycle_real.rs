//! P10-5（R14 验收）：**真实的系统回收站**。只删本测试自己在 `.pipeline\testdata\work\`
//! 下新建的小文件（名字以 `cardcopy-test-` 开头），在回收站里按原位置找到它们，再还原回
//! 原处并逐字节核对。结束时回收站里不留本测试的东西。从不清空回收站、从不永久删除。
//!
//! 需要 `CARDCOPY_FIXTURES`（用来定位 testdata 目录）；项目盘要有可用的回收站。

mod p10_common;

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use cardcopy_core::media::MediaKind;
use cardcopy_core::recycle::{Deletion, Role, Status, Target, add_sidecars, code};

fn testdata() -> PathBuf {
    let fixtures = std::env::var_os("CARDCOPY_FIXTURES")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .expect("SKIP: 没有设置 CARDCOPY_FIXTURES（指向 .pipeline\\testdata\\fixtures）");
    let testdata = fixtures.parent().unwrap().to_path_buf();
    assert!(
        testdata.ends_with(Path::new(".pipeline").join("testdata")),
        "只在 .pipeline\\testdata 下做删除测试：{}",
        testdata.display()
    );
    testdata
}

fn helper(dir: &Path, restore: bool) -> serde_json::Value {
    let script = testdata().join(r"..\..\scripts\recycle-test-helper.ps1");
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .arg("-Dir")
        .arg(dir);
    if restore {
        command.arg("-Restore");
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

fn names(listing: &serde_json::Value) -> Vec<String> {
    let mut out: Vec<String> = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

/// 测试中途失败时也把已经删掉的还原回来。
struct RestoreOnDrop(PathBuf);

impl Drop for RestoreOnDrop {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let left = helper(&self.0, true);
            eprintln!("失败后还原：{left}");
        }
    }
}

#[test]
#[ignore = "会用真实的系统回收站"]
fn files_go_to_the_recycle_bin_and_come_back() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let dir = testdata().join("work").join(format!("p10-recycle-{stamp}"));
    // 中文和空格的子目录名。
    let sub = dir.join("照片 夹");
    fs::create_dir_all(&sub).unwrap();
    let tag = format!("cardcopy-test-{stamp}");
    let files: Vec<(PathBuf, Vec<u8>)> = [".jpg", "-b.RAF", "-b.xmp", "-中文 名.jpg", "-busy.jpg"]
        .iter()
        .enumerate()
        .map(|(i, suffix)| {
            let path = sub.join(format!("{tag}{suffix}"));
            let content: Vec<u8> = (0..4000 + i * 17)
                .map(|n| (n * (i + 3) % 251) as u8)
                .collect();
            fs::write(&path, &content).unwrap();
            (path, content)
        })
        .collect();
    let mut targets: Vec<Target> = files
        .iter()
        .filter(|(p, _)| p.extension().unwrap() != "xmp")
        .map(|(p, _)| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            Target::of(p, &name, MediaKind::of_name(&name), Role::Selected).unwrap()
        })
        .collect();
    add_sidecars(&mut targets).unwrap();
    assert_eq!(targets.len(), 5, "RAW 带上了它的 .xmp");
    assert!(names(&helper(&dir, false)).is_empty());

    let _restore = RestoreOnDrop(dir.clone());
    let busy = &files[4].0;
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(busy)
        .unwrap();
    let platform = cardcopy_platform::system();
    let data = dir.join("data");
    let report = Deletion {
        platform: platform.as_ref(),
        data_dir: &data,
        storage_roots: &[],
        records: None,
        locked: &mut |_| None,
    }
    .run(&targets)
    .unwrap_or_else(|r| panic!("预检拒绝：{} {r:?}", r.message()));
    drop(holder);

    for item in &report.items {
        println!(
            "{:?} {:?} {:?} {}",
            item.status, item.code, item.detail, item.name
        );
    }
    assert!(!report.aborted);
    assert_eq!(report.count(Status::Deleted), 4);
    let failed: Vec<_> = report
        .items
        .iter()
        .filter(|i| i.status == Status::Failed)
        .map(|i| (i.path.clone(), i.code))
        .collect();
    assert_eq!(failed, [(busy.clone(), Some(code::IN_USE))]);
    assert_eq!(fs::read(busy).unwrap(), files[4].1);
    for (path, _) in &files[..4] {
        assert!(!path.exists(), "原路径还在：{}", path.display());
    }

    // 在回收站里按原位置找到。
    let mut expect: Vec<String> = files[..4]
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    expect.sort();
    assert_eq!(names(&helper(&dir, false)), expect);

    // 还原，逐字节一致。
    let restored = helper(&dir, true);
    assert_eq!(restored["restored"], 4, "{restored}");
    for (path, content) in &files {
        assert_eq!(fs::read(path).unwrap(), *content, "{}", path.display());
    }
    assert!(
        names(&helper(&dir, false)).is_empty(),
        "回收站里不应再有本测试的文件"
    );
    // 测试目录里剩下的都是本测试自己建的小文件。
    fs::remove_dir_all(&dir).unwrap();
}
