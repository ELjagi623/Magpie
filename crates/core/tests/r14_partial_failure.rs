//! P10-9（R14.7）：一个文件被别的程序独占打开——其余照常进回收站，失败项逐个列出，日志
//! 每项都有记录。附：确认之后变化过的、锁定的、`.xmp` 的去留（R14.4、R14.5）。

mod p10_common;

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use cardcopy_core::media::MediaKind;
use cardcopy_core::records::records_dir;
use cardcopy_core::recycle::{
    DELETIONS_FILE, Deletion, Report, Role, Status, Target, add_sidecars, code,
};
use cardcopy_platform::mock::MockPlatform;

use p10_common::put;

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
        let path = self.root.join(name);
        if !path.exists() {
            put(&self.root, name, vec![2; 500]);
        }
        Target::of(&path, name, MediaKind::of_name(name), Role::Selected).unwrap()
    }

    fn run(&self, targets: &[Target], locked: &str) -> Report {
        Deletion {
            platform: &self.platform,
            data_dir: &self.root.join("data"),
            storage_roots: &[],
            records: None,
            // 预检时不锁，动手时才锁住（排着队的时候开始了拷贝）。
            locked: &mut {
                let mut seen = 0;
                let total = targets.len();
                move |path: &Path| {
                    seen += 1;
                    (seen > total && !locked.is_empty() && path.ends_with(locked))
                        .then_some("writelock.job")
                }
            },
        }
        .run(targets)
        .unwrap()
    }

    fn log(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(records_dir(&self.root.join("data")).join(DELETIONS_FILE))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn exists(&self, name: &str) -> bool {
        self.root.join(name).exists()
    }
}

#[test]
fn one_file_in_use_does_not_stop_the_others_and_everything_is_logged() {
    let env = env();
    let targets: Vec<Target> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"]
        .map(|n| env.target(n))
        .to_vec();
    // b 被独占打开；d 在确认之后变了。
    let holder = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(env.root.join("b.jpg"))
        .unwrap();
    fs::write(env.root.join("d.jpg"), b"changed after the dialog").unwrap();
    let report = env.run(&targets, "e.jpg");
    drop(holder);
    assert!(!report.aborted);
    let got: Vec<(&str, Status, Option<&str>)> = report
        .items
        .iter()
        .map(|i| (i.rel.as_str(), i.status, i.code))
        .collect();
    assert_eq!(
        got,
        [
            ("a.jpg", Status::Deleted, None),
            ("b.jpg", Status::Failed, Some(code::IN_USE)),
            ("c.jpg", Status::Deleted, None),
            ("d.jpg", Status::Failed, Some(code::CHANGED)),
            ("e.jpg", Status::Failed, Some("writelock.job")),
        ]
    );
    for item in &report.items {
        if item.status == Status::Failed {
            let message = item.message().unwrap();
            assert!(!message.starts_with("delete."), "{message}");
        }
    }
    assert!(!env.exists("a.jpg") && env.exists("b.jpg") && !env.exists("c.jpg"));
    assert!(env.exists("d.jpg") && env.exists("e.jpg"));
    let log = env.log();
    assert_eq!(log.len(), 5, "日志每项都有记录");
    for (line, (rel, status, why)) in log.iter().zip(&got) {
        assert!(line["path"].as_str().unwrap().ends_with(rel));
        let status = if *status == Status::Deleted {
            "deleted"
        } else {
            "failed"
        };
        assert_eq!(line["status"], status);
        assert_eq!(line["code"].as_str(), *why);
        assert_eq!(line["in_bin"].is_string(), status == "deleted");
    }
}

#[test]
fn xmp_goes_only_with_its_raw() {
    let env = env();
    for name in [
        "A.RAF",
        "A.xmp",
        "A.RAF.xmp",
        "A.JPG",
        "B.RAF",
        "B.XMP",
        "C.RAF",
        "C.DNG",
        "C.xmp",
        "D.JPG",
        "D.xmp",
        "E.RAF",
        "E.xmp",
    ] {
        env.target(name);
    }
    let names = |t: &[Target]| -> Vec<String> {
        let mut out: Vec<String> = t.iter().map(|t| t.name.clone()).collect();
        out.sort();
        out
    };
    // 只删 JPEG：什么 .xmp 都不带。
    let mut only_jpeg = vec![env.target("A.JPG"), env.target("D.JPG")];
    add_sidecars(&mut only_jpeg).unwrap();
    assert_eq!(names(&only_jpeg), ["A.JPG", "D.JPG"]);
    // 删 RAW：它的两种 .xmp 一起。
    let mut with_raw = vec![env.target("A.RAF"), env.target("B.RAF")];
    add_sidecars(&mut with_raw).unwrap();
    assert_eq!(
        names(&with_raw),
        ["A.RAF", "A.RAF.xmp", "A.xmp", "B.RAF", "B.XMP"]
    );
    // 同名的两个 RAW 只删一个：C.xmp 保留；两个都删才带上。
    let mut one_of_two = vec![env.target("C.RAF")];
    add_sidecars(&mut one_of_two).unwrap();
    assert_eq!(names(&one_of_two), ["C.RAF"]);
    let mut both = vec![env.target("C.RAF"), env.target("C.DNG")];
    add_sidecars(&mut both).unwrap();
    assert_eq!(names(&both), ["C.DNG", "C.RAF", "C.xmp"]);

    let report = env.run(&with_raw, "");
    assert_eq!(report.count(Status::Deleted), 5);
    assert!(env.exists("A.JPG") && !env.exists("A.xmp"));

    // RAW 没删成：它的 .xmp 保留。
    let mut locked = vec![env.target("E.RAF")];
    add_sidecars(&mut locked).unwrap();
    let report = env.run(&locked, "E.RAF");
    assert_eq!(
        report.items.iter().map(|i| i.code).collect::<Vec<_>>(),
        [Some("writelock.job"), Some(code::SIDECAR_KEPT)]
    );
    assert!(env.exists("E.RAF") && env.exists("E.xmp"));

    // 确认之后又多出一个同名 RAW：.xmp 保留。
    let mut grew = vec![env.target("E.RAF")];
    add_sidecars(&mut grew).unwrap();
    env.target("E.DNG");
    let report = env.run(&grew, "");
    assert_eq!(report.items[1].code, Some(code::SIDECAR_KEPT));
    assert!(env.exists("E.xmp") && !env.exists("E.RAF"));
}
