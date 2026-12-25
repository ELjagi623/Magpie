//! 第二轮 P2（R5.3 / R5.4）：重名不覆盖；同一次拍摄的 RAW、JPG、sidecar 改名后缀一致。
//! 每个场景都包含「大小相同、内容不同」的文件。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use cardcopy_core::card::{Card, virtual_card};
use cardcopy_core::config::{Config, Layout};
use cardcopy_core::import::{FaultInjection, FileAction, ImportOptions, ImportReport, run_import};
use cardcopy_core::plan::plan_single;
use cardcopy_core::scan::{dest_rel, with_suffix};
use cardcopy_platform::mock::MockPlatform;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    platform: MockPlatform,
}

impl Env {
    fn new(layout: Layout) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        Env {
            root: tmp.path().to_path_buf(),
            _tmp: tmp,
            cfg: Config {
                layout,
                ..Config::default()
            },
            platform: MockPlatform::new(),
        }
    }

    /// 造一张虚拟卡。内容由 (标签, 路径) 决定且长度固定为 `len_of(路径)`：
    /// 不同标签得到「大小相同、内容不同」的同名文件。
    fn card(&self, tag: &str, rels: &[&str]) -> Card {
        let dir = self.root.join("cards").join(tag);
        for rel in rels {
            write(&dir, rel, &content(tag, rel));
        }
        virtual_card(&dir, &self.cfg).unwrap()
    }

    fn project(&self) -> PathBuf {
        let p = self.root.join("Photos").join("p");
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn run_faulty(&self, card: &Card, faults: Option<Arc<FaultInjection>>) -> ImportReport {
        let mut opts = ImportOptions::from_config(&self.cfg, self.root.join("data"));
        opts.faults = faults;
        let plan = plan_single(card, &self.project(), &opts, &self.platform).unwrap();
        run_import(
            card,
            &plan,
            &opts,
            &self.platform,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    fn run(&self, card: &Card) -> ImportReport {
        let report = self.run_faulty(card, None);
        assert!(report.all_verified(), "{:?}", report.failures);
        self.assert_matches_card(card, &report);
        report
    }

    /// 每个校验通过的条目，目标内容都与卡上源文件逐字节一致。
    fn assert_matches_card(&self, card: &Card, report: &ImportReport) {
        for e in report.entries.iter().filter(|e| e.verified) {
            assert_eq!(
                fs::read(self.project().join(e.dest.as_ref().unwrap())).unwrap(),
                fs::read(card.root.join(&e.source)).unwrap(),
                "{} → {:?}",
                e.source,
                e.dest
            );
        }
    }

    /// 报告里每个源文件用的后缀序号。
    fn suffixes(&self, report: &ImportReport) -> BTreeMap<String, u32> {
        report
            .entries
            .iter()
            .filter_map(|e| {
                let base = dest_rel(&e.source, self.cfg.layout);
                let dest = e.dest.as_deref()?;
                let n = (0..20).find(|&n| {
                    let candidate = if n == 0 {
                        base.clone()
                    } else {
                        with_suffix(&base, n)
                    };
                    candidate == dest
                })?;
                Some((e.source.clone(), n))
            })
            .collect()
    }

    fn assert_suffix(&self, report: &ImportReport, sources: &[&str], n: u32) {
        let all = self.suffixes(report);
        for source in sources {
            assert_eq!(all.get(*source), Some(&n), "{source}：{all:?}");
        }
    }

    fn files(&self) -> BTreeSet<String> {
        snapshot(&self.project()).into_keys().collect()
    }
}

fn content(tag: &str, rel: &str) -> Vec<u8> {
    // 长度只取决于扩展名：同名文件在不同的卡上大小相同。
    let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let len = match ext.as_str() {
        "raf" => 40_000,
        "jpg" => 10_000,
        "xmp" => 500,
        _ => 2_000,
    };
    let seed = blake3::hash(format!("{tag}/{rel}").as_bytes());
    let mut out = vec![0u8; len];
    blake3::Hasher::new()
        .update(seed.as_bytes())
        .finalize_xof()
        .fill(&mut out);
    out
}

fn write(base: &Path, rel: &str, content: &[u8]) {
    let path = base.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

type Snapshot = BTreeMap<String, (Vec<u8>, SystemTime)>;

fn snapshot(dir: &Path) -> Snapshot {
    fn walk(base: &Path, dir: &Path, out: &mut Snapshot) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                out.insert(rel, (fs::read(&path).unwrap(), modified));
            }
        }
    }
    let mut out = Snapshot::new();
    walk(dir, dir, &mut out);
    out
}

/// `before` 里的每个文件在 `after` 里逐字节、修改时间都不变。
fn assert_untouched(before: &Snapshot, after: &Snapshot) {
    for (rel, old) in before {
        assert!(after.get(rel) == Some(old), "已有文件被改动或消失：{rel}");
    }
}

const SHOT: [&str; 3] = [
    "DCIM/100FUJI/DSCF0001.JPG",
    "DCIM/100FUJI/DSCF0001.RAF",
    "DCIM/100FUJI/DSCF0001.xmp",
];

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn number_reset_on_same_card_flat_layout() {
    // 编号重置：同一张卡的两个文件夹里有同名的一套文件，平铺到一个文件夹。
    let env = Env::new(Layout::Flat);
    let second = [
        "DCIM/101FUJI/DSCF0001.JPG",
        "DCIM/101FUJI/DSCF0001.RAF",
        "DCIM/101FUJI/DSCF0001.xmp",
    ];
    let other = "DCIM/101FUJI/DSCF0002.JPG";
    let card = env.card("A", &[&SHOT[..], &second[..], &[other]].concat());
    let report = env.run(&card);
    env.assert_suffix(&report, &SHOT, 0);
    env.assert_suffix(&report, &second, 1);
    env.assert_suffix(&report, &[other], 0);
    assert_eq!(
        env.files(),
        names(&[
            "DSCF0001.JPG",
            "DSCF0001.RAF",
            "DSCF0001.xmp",
            "DSCF0001_1.JPG",
            "DSCF0001_1.RAF",
            "DSCF0001_1.xmp",
            "DSCF0002.JPG",
        ])
    );
    // 再拷一遍：认得出已经拷过的，不产生新副本。
    let before = snapshot(&env.project());
    let again = env.run(&card);
    assert_eq!(again.count(FileAction::AlreadyVerified), 7);
    assert_eq!(snapshot(&env.project()), before);
}

#[test]
fn one_conflicting_old_file_renames_the_whole_shot() {
    // 本地只有一个同名旧 RAF（大小相同、内容不同）：JPG、xmp 虽然不冲突也一起改名。
    let env = Env::new(Layout::PreserveStructure);
    write(
        &env.project(),
        "100FUJI/DSCF0001.RAF",
        &content("old", SHOT[1]),
    );
    let before = snapshot(&env.project());
    let card = env.card("A", &SHOT);
    let report = env.run(&card);
    env.assert_suffix(&report, &SHOT, 1);
    assert_untouched(&before, &snapshot(&env.project()));
    assert_eq!(
        env.files(),
        names(&[
            "100FUJI/DSCF0001.RAF",
            "100FUJI/DSCF0001_1.JPG",
            "100FUJI/DSCF0001_1.RAF",
            "100FUJI/DSCF0001_1.xmp",
        ])
    );
}

#[test]
fn taken_suffixes_are_skipped_for_the_whole_shot() {
    let env = Env::new(Layout::PreserveStructure);
    // _0 被旧 RAF 占，_1 被旧 xmp 占（不同大小也算冲突）。
    write(&env.project(), "100FUJI/DSCF0001.RAF", b"old raf");
    write(
        &env.project(),
        "100FUJI/DSCF0001_1.xmp",
        &content("old", SHOT[2]),
    );
    let before = snapshot(&env.project());
    let report = env.run(&env.card("A", &SHOT));
    env.assert_suffix(&report, &SHOT, 2);
    assert_untouched(&before, &snapshot(&env.project()));
}

#[test]
fn identical_members_are_skipped_and_missing_ones_copied() {
    // 之前只拷过 JPG（内容相同）：沿用不加后缀的名字，补上 RAF 和 xmp。
    let env = Env::new(Layout::PreserveStructure);
    let card = env.card("A", &SHOT);
    write(
        &env.project(),
        "100FUJI/DSCF0001.JPG",
        &content("A", SHOT[0]),
    );
    let before = snapshot(&env.project());
    let report = env.run(&card);
    env.assert_suffix(&report, &SHOT, 0);
    assert_eq!(report.count(FileAction::SkippedIdentical), 1);
    assert_eq!(report.count(FileAction::Copied), 2);
    assert_untouched(&before, &snapshot(&env.project()));
    assert_eq!(env.files().len(), 3);
}

#[test]
fn two_cameras_of_the_same_brand() {
    let env = Env::new(Layout::PreserveStructure);
    let a = env.card("A", &SHOT);
    env.assert_suffix(&env.run(&a), &SHOT, 0);
    let after_a = snapshot(&env.project());

    let b = env.card("B", &SHOT);
    let report = env.run(&b);
    env.assert_suffix(&report, &SHOT, 1);
    assert_eq!(report.count(FileAction::Copied), 3);
    let after_b = snapshot(&env.project());
    assert_untouched(&after_a, &after_b);

    // 两张卡各自再插一次：都认得出自己拷过的。
    for card in [&a, &b] {
        assert_eq!(env.run(card).count(FileAction::AlreadyVerified), 3);
    }
    assert_eq!(snapshot(&env.project()), after_b);

    // 第三张卡有一个成员和 A 的完全一样：照样整套用同一个后缀。
    let c = env.card("C", &SHOT);
    write(&c.root, SHOT[2], &content("A", SHOT[2]));
    let report = env.run(&c);
    env.assert_suffix(&report, &SHOT, 2);
    assert_untouched(&after_b, &snapshot(&env.project()));
}

#[test]
fn several_sources_merged_into_one_folder() {
    // 平铺时三个来源目录的同名文件合并到一个文件夹，其中两个内容大小相同。
    let env = Env::new(Layout::Flat);
    let rels: Vec<String> = ["100A", "101B", "102C"]
        .iter()
        .flat_map(|dir| ["JPG", "RAF"].map(|ext| format!("DCIM/{dir}/IMG_0001.{ext}")))
        .collect();
    let rels: Vec<&str> = rels.iter().map(String::as_str).collect();
    let card = env.card("A", &rels);
    let report = env.run(&card);
    for (n, pair) in rels.chunks(2).enumerate() {
        env.assert_suffix(&report, pair, n as u32);
    }
    assert_eq!(env.files().len(), 6);
}

#[test]
fn sidecar_naming_styles_stay_paired() {
    let env = Env::new(Layout::PreserveStructure);
    let rels = [
        "PRIVATE/M4ROOT/CLIP/C0001.MP4",
        "PRIVATE/M4ROOT/CLIP/C0001M01.XML",
        "DCIM/100A/DSC_0001.NEF",
        "DCIM/100A/DSC_0001.NEF.xmp",
    ];
    env.run(&env.card("A", &rels));
    let before = snapshot(&env.project());
    let report = env.run(&env.card("B", &rels));
    env.assert_suffix(&report, &rels, 1);
    for expected in [
        "PRIVATE/M4ROOT/CLIP/C0001_1.MP4",
        "PRIVATE/M4ROOT/CLIP/C0001_1M01.XML",
        "100A/DSC_0001_1.NEF",
        "100A/DSC_0001_1.NEF.xmp",
    ] {
        assert!(
            env.files().contains(expected),
            "{expected}：{:?}",
            env.files()
        );
    }
    assert_untouched(&before, &snapshot(&env.project()));
}

fn broken_file(rel: &str) -> Arc<FaultInjection> {
    let faults = Arc::new(FaultInjection::default());
    faults.read_errors.lock().unwrap().insert(rel.into(), 99);
    faults
}

#[test]
fn retry_keeps_the_suffix_of_the_rest_of_the_shot() {
    let env = Env::new(Layout::PreserveStructure);
    write(
        &env.project(),
        "100FUJI/DSCF0001.JPG",
        &content("old", SHOT[0]),
    );
    let card = env.card("A", &SHOT);
    // 第一次 RAF 读不出来：其余成员已经按 _1 拷好。
    let first = env.run_faulty(&card, Some(broken_file(SHOT[1])));
    assert_eq!(first.failures.len(), 1, "{:?}", first.failures);
    env.assert_suffix(&first, &[SHOT[0], SHOT[2]], 1);

    // 重试：RAF 没有冲突，本来能用不加后缀的名字，但必须和同一套的其它文件一致。
    let second = env.run(&card);
    env.assert_suffix(&second, &SHOT, 1);
    assert!(!env.project().join("100FUJI/DSCF0001.RAF").exists());
    assert_eq!(env.files().len(), 4);
}

#[test]
fn retry_renames_the_whole_shot_when_the_old_suffix_got_taken() {
    let env = Env::new(Layout::PreserveStructure);
    write(
        &env.project(),
        "100FUJI/DSCF0001.JPG",
        &content("old", SHOT[0]),
    );
    let card = env.card("A", &SHOT);
    env.run_faulty(&card, Some(broken_file(SHOT[1])));
    // 在重试之前，_1 的 RAF 名字被别的内容占了。
    write(
        &env.project(),
        "100FUJI/DSCF0001_1.RAF",
        &content("intruder", SHOT[1]),
    );
    let before = snapshot(&env.project());

    let report = env.run(&card);
    env.assert_suffix(&report, &SHOT, 2);
    assert_untouched(&before, &snapshot(&env.project()));
}

#[test]
fn a_member_that_cannot_be_read_does_not_break_the_rest() {
    use std::os::windows::fs::OpenOptionsExt;
    // 同名旧文件大小相同，要读卡上源文件比对；JPG 被别的程序独占着，读不出来。
    let env = Env::new(Layout::PreserveStructure);
    for rel in SHOT {
        write(
            &env.project(),
            rel.strip_prefix("DCIM/").unwrap(),
            &content("old", rel),
        );
    }
    let before = snapshot(&env.project());
    let card = env.card("A", &SHOT);
    let guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(card.root.join(SHOT[0]))
        .unwrap();
    let first = env.run_faulty(&card, None);
    drop(guard);
    assert_eq!(first.failures.len(), 1, "{:?}", first.failures);
    assert_eq!(first.failures[0].source, SHOT[0]);
    env.assert_suffix(&first, &[SHOT[1], SHOT[2]], 1);
    assert_untouched(&before, &snapshot(&env.project()));

    // 解除占用后补拷：跟上同一套的后缀。
    let second = env.run(&card);
    env.assert_suffix(&second, &SHOT, 1);
    assert_untouched(&before, &snapshot(&env.project()));
    assert_eq!(env.files().len(), 6);
}
