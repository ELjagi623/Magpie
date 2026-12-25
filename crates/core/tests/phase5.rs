//! 阶段 5：健壮性。验收：热拔、满盘、坏文件等场景下不崩溃、不丢数据、日志清楚。
//! 拔卡 / 换卡用模拟平台（卷消失 / 序列号变化）模拟；坏道、满盘用故障注入，
//! 注入的是真实的 Windows 错误码，走与真实故障相同的处理路径；占用、无权限、长路径用真实文件系统。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, detect_cards, virtual_card};
use cardcopy_core::config::Config;
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::import::{
    FaultInjection, FileAction, ImportEvent, ImportOptions, ImportReport, Phase, estimate_usage,
    run_import,
};
use cardcopy_core::manifest;
use cardcopy_core::plan::plan_single;
use cardcopy_platform::mock::MockPlatform;
use cardcopy_platform::{Platform, VolumeInfo};

const SERIAL: u32 = 0xAB_CD_00_01;

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    platform: MockPlatform,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        Env {
            root: tmp.path().to_path_buf(),
            _tmp: tmp,
            cfg: Config {
                // 这些测试看的是卡内目录结构下的位置。
                layout: cardcopy_core::config::Layout::PreserveStructure,
                ..Config::default()
            },
            platform: MockPlatform::new(),
        }
    }

    fn card_dir(&self) -> PathBuf {
        self.root.join("E")
    }

    /// 插入一张读卡器里的卡（20 张照片 + 1 段视频）。
    fn sd_card(&self) -> Card {
        generate_fake_card(
            &self.card_dir(),
            &FakeCardSpec {
                photos: 20,
                photo_bytes: 32 * 1024,
                videos: 1,
                video_bytes: 256 * 1024,
                seed: 5,
            },
        )
        .unwrap();
        self.platform.insert(self.vol());
        detect_cards(&self.platform.list_volumes().unwrap(), &self.cfg)
            .pop()
            .unwrap()
    }

    fn vol(&self) -> VolumeInfo {
        MockPlatform::removable(self.card_dir(), "SD", SERIAL)
    }

    fn project(&self) -> PathBuf {
        let p = self.root.join("Photos").join("p");
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn opts(&self, faults: Option<Arc<FaultInjection>>) -> ImportOptions {
        let mut o = ImportOptions::from_config(&self.cfg, self.root.join("data"));
        o.faults = faults;
        o
    }

    fn run(
        &self,
        card: &Card,
        faults: Option<Arc<FaultInjection>>,
        on_event: &mut dyn FnMut(&ImportEvent),
    ) -> cardcopy_core::Result<ImportReport> {
        let opts = self.opts(faults);
        let plan = plan_single(card, &self.project(), &opts, &self.platform)?;
        run_import(
            card,
            &plan,
            &opts,
            &self.platform,
            on_event,
            &AtomicBool::new(false),
        )
    }

    fn no_manifest(&self) -> bool {
        manifest::list(&self.root.join("data")).unwrap().is_empty()
    }

    fn run_plain(&self, card: &Card) -> cardcopy_core::Result<ImportReport> {
        self.run(card, None, &mut |_| {})
    }
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(base: &Path, d: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name == ".cardcopy" || name == "manifest.json" {
                continue;
            }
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

/// 目标文件夹里的每个正式文件，都必须与卡上对应文件逐字节一致（不能有残缺或串卡的文件）。
fn assert_no_corrupt_copies(env: &Env) {
    let src = files(&env.card_dir());
    for (rel, data) in files(&env.project()) {
        assert!(!rel.ends_with(".cardcopy-part"), "残留临时文件：{rel}");
        let src_rel = if rel.starts_with("PRIVATE/") {
            rel.clone()
        } else {
            format!("DCIM/{rel}")
        };
        assert_eq!(
            src.get(&src_rel),
            Some(&data),
            "目标文件与源文件不一致：{rel}"
        );
    }
}

/// 在拷贝阶段处理完第 `n` 个文件时执行一次 `f`。
fn after_files<'a>(n: usize, f: impl FnOnce() + 'a) -> impl FnMut(&ImportEvent) + 'a {
    let mut f = Some(f);
    move |e| {
        if let ImportEvent::Progress(p) = e
            && p.phase == Phase::Copying
            && p.files_done >= n
            && let Some(f) = f.take()
        {
            f()
        }
    }
}

// ---------- 热拔 / 换卡 ----------

#[test]
fn card_pulled_mid_copy_aborts_cleanly_and_resumes() {
    let env = Env::new();
    let card = env.sd_card();
    let removed = AtomicBool::new(false);
    let root = env.card_dir();
    // 模拟拔卡：卷从系统里消失。
    let mut on_event = after_files(10, || {
        env.platform.remove(&root);
        removed.store(true, Ordering::Relaxed);
    });
    let err = env.run(&card, None, &mut on_event).unwrap_err();
    assert!(removed.load(Ordering::Relaxed));
    assert!(matches!(err, CoreError::CardRemoved(_)), "{err}");
    assert!(
        from_key(&err.to_string(), "error.card_removed"),
        "错误提示要告诉用户怎么办：{err}"
    );
    assert!(env.no_manifest());
    assert_no_corrupt_copies(&env);

    // 重新插卡后续传
    env.platform.insert(env.vol());
    let r = env.run_plain(&card).unwrap();
    assert!(r.all_verified(), "{:?}", r.failures);
    assert!(r.count(FileAction::Resumed) >= 10);
    assert_no_corrupt_copies(&env);
}

#[test]
fn card_swapped_mid_copy_is_detected() {
    let env = Env::new();
    let card = env.sd_card();
    let other = VolumeInfo {
        serial: SERIAL ^ 0xFFFF,
        ..env.vol()
    };
    // 同一个盘符上换成另一张卡（序列号不同）。
    let mut on_event = after_files(5, || env.platform.insert(other));
    let err = env.run(&card, None, &mut on_event).unwrap_err();
    match &err {
        CoreError::CardSwapped {
            expected, found, ..
        } => {
            assert_eq!(expected, "ABCD-0001");
            assert_eq!(found, "ABCD-FFFE");
        }
        other => panic!("应识别为换卡：{other}"),
    }
    assert!(from_key(&err.to_string(), "error.card_swapped"), "{err}");
    assert_no_corrupt_copies(&env);

    // 换回原来的卡：续传完成
    env.platform.insert(env.vol());
    assert!(env.run_plain(&card).unwrap().all_verified());
}

#[test]
fn wrong_card_in_slot_before_start_is_refused() {
    let env = Env::new();
    let card = env.sd_card();
    env.platform.insert(VolumeInfo {
        serial: 1,
        ..env.vol()
    });
    assert!(matches!(
        env.run_plain(&card),
        Err(CoreError::CardSwapped { .. })
    ));
    assert!(files(&env.project()).is_empty());
}

// ---------- 满盘 ----------

#[test]
fn disk_full_mid_copy_aborts_without_corrupt_files_then_resumes() {
    let env = Env::new();
    let card = env.sd_card();
    let faults = Arc::new(FaultInjection::default());
    faults.disk_full_after.store(400 * 1024, Ordering::Relaxed);
    let err = env.run(&card, Some(faults), &mut |_| {}).unwrap_err();
    assert!(matches!(err, CoreError::DestinationFull(_)), "{err}");
    assert!(
        from_key(&err.to_string(), "error.destination_full"),
        "{err}"
    );
    let done = files(&env.project()).len();
    assert!(done > 0 && done < 43, "应在中途停下（已完成 {done} 个）");
    assert_no_corrupt_copies(&env);

    let r = env.run_plain(&card).unwrap();
    assert!(r.all_verified());
    assert_eq!(r.count(FileAction::Resumed), done, "已完成的文件不重拷");
}

#[test]
fn space_precheck_counts_cluster_slack() {
    // 43 个小文件，按 1MB 簇计算实际占用远大于文件大小之和。
    assert_eq!(estimate_usage(&[1, 1024, 0], 4096), 8192);
    assert_eq!(estimate_usage(&[1, 1024], 0), 1025);

    let env = Env::new();
    let card = env.sd_card();
    let project = env.project();
    let raw: u64 = files(&env.card_dir())
        .values()
        .map(|v| v.len() as u64)
        .sum();
    env.platform.insert(VolumeInfo {
        cluster_size: 1 << 20,
        // 按文件大小之和够用，按簇估算不够
        free_bytes: raw + cardcopy_core::import::SPACE_MARGIN + (1 << 20),
        ..MockPlatform::fixed(project.parent().unwrap(), "DEST", 9)
    });
    let err = env.run_plain(&card).unwrap_err();
    assert!(matches!(err, CoreError::InsufficientSpace { .. }), "{err}");
    assert!(files(&project).is_empty(), "空间不够时一个文件都不拷");
}

// ---------- 坏道 / 读取错误 ----------

#[test]
fn transient_read_error_is_retried() {
    let env = Env::new();
    let card = env.sd_card();
    let faults = Arc::new(FaultInjection::default());
    faults
        .read_errors
        .lock()
        .unwrap()
        .insert("DCIM/100TEST/DSC00003.ARW".into(), 2);
    let r = env.run(&card, Some(faults), &mut |_| {}).unwrap();
    assert!(r.all_verified(), "{:?}", r.failures);
    assert_no_corrupt_copies(&env);
}

#[test]
fn persistent_read_error_fails_only_that_file() {
    let env = Env::new();
    let card = env.sd_card();
    let faults = Arc::new(FaultInjection::default());
    faults
        .read_errors
        .lock()
        .unwrap()
        .insert("DCIM/100TEST/DSC00007.JPG".into(), 99);
    let r = env.run(&card, Some(faults), &mut |_| {}).unwrap();
    assert!(!r.all_verified());
    assert_eq!(r.failures.len(), 1);
    let f = &r.failures[0];
    assert_eq!(f.source, "DCIM/100TEST/DSC00007.JPG");
    assert!(
        from_key(&f.reason, "diag.read_error")
            && from_key(&f.reason, "import.run.retried")
            && f.reason.contains('3'),
        "{}",
        f.reason
    );
    assert_eq!(
        r.verified_files,
        r.source_files - 1,
        "其它文件照常拷完并校验"
    );
    assert!(
        !env.project().join("100TEST/DSC00007.JPG").exists(),
        "失败的文件不留残缺副本"
    );
    assert_no_corrupt_copies(&env);

    // 卡恢复（例如重新插紧）后再拷：只补这一个
    let r = env.run_plain(&card).unwrap();
    assert!(r.all_verified());
    assert_eq!(r.count(FileAction::Copied), 1);
}

#[test]
fn panic_inside_engine_does_not_leave_partial_files() {
    let env = Env::new();
    let card = env.sd_card();
    let faults = Arc::new(FaultInjection::default());
    *faults.panic_on.lock().unwrap() = Some("DCIM/100TEST/DSC00004.ARW".into());
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run(&card, Some(faults), &mut |_| {})
    }));
    assert!(res.is_err());
    assert_no_corrupt_copies(&env);
    assert!(env.run_plain(&card).unwrap().all_verified(), "下次照常续传");
}

// ---------- 文件被占用（真实文件锁） ----------

#[test]
fn locked_source_file_is_reported_and_others_continue() {
    use std::os::windows::fs::OpenOptionsExt;
    let env = Env::new();
    let card = env.sd_card();
    let locked = env.card_dir().join("DCIM/100TEST/DSC00002.ARW");
    // 独占打开（不允许其它程序读），模拟文件被别的软件占用。
    let guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    let r = env.run_plain(&card).unwrap();
    assert_eq!(r.failures.len(), 1, "{:?}", r.failures);
    assert!(
        from_key(&r.failures[0].reason, "diag.in_use"),
        "{}",
        r.failures[0].reason
    );
    assert_eq!(r.verified_files, r.source_files - 1);
    drop(guard);
    assert!(
        env.run_plain(&card).unwrap().all_verified(),
        "解除占用后补拷成功"
    );
}

// ---------- 权限不足（真实 ACL） ----------

#[test]
fn destination_without_write_permission_aborts_with_clear_reason() {
    let env = Env::new();
    let card = env.sd_card();
    let project = env.project();
    let user = std::env::var("USERNAME").unwrap();
    let deny = std::process::Command::new("icacls")
        .arg(&project)
        .args(["/deny", &format!("{user}:(OI)(CI)(W,AD)")])
        .output()
        .unwrap();
    assert!(
        deny.status.success(),
        "{}",
        String::from_utf8_lossy(&deny.stdout)
    );
    let result = env.run_plain(&card);
    let _ = std::process::Command::new("icacls")
        .arg(&project)
        .args(["/remove:d", &user])
        .output();
    let err = result.unwrap_err();
    assert!(matches!(err, CoreError::DestinationNotWritable(_)), "{err}");
    assert!(
        from_key(&err.to_string(), "error.destination_not_writable"),
        "{err}"
    );
}

// ---------- 路径过长 ----------

#[test]
fn very_long_paths_copy_verify_and_resume() {
    let env = Env::new();
    let mut src = env.root.join("card");
    for i in 0..4 {
        src.push(format!("{i}{}", "深层目录名".repeat(10)));
    }
    let file_rel = format!("DCIM/100TEST/{}.ARW", "很长的文件名".repeat(15));
    let full = src.join(&file_rel);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(&full, vec![7u8; 100_000]).unwrap();
    assert!(full.as_os_str().len() > 300);

    let card = virtual_card(&src, &env.cfg).unwrap();
    let mut project = env.root.join("Photos");
    for i in 0..3 {
        project.push(format!("{i}{}", "目标目录".repeat(12)));
    }
    fs::create_dir_all(&project).unwrap();
    let run = || {
        let opts = env.opts(None);
        let plan = plan_single(&card, &project, &opts, &env.platform).unwrap();
        run_import(
            &card,
            &plan,
            &opts,
            &env.platform,
            &mut |_| {},
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let r = run();
    assert!(r.all_verified(), "{:?}", r.failures);
    let dest = project.join("100TEST").join(full.file_name().unwrap());
    assert!(dest.as_os_str().len() > 300);
    assert_eq!(fs::read(&dest).unwrap(), fs::read(&full).unwrap());
    assert_eq!(run().count(FileAction::AlreadyVerified), 1);
}

/// 文字是不是这个词条（中文或英文任一种）生成的：词条里占位符之间的固定文字都出现在其中。
/// P12：给用户看的文字随界面语言变化，测试不依赖进程当前的语言。
fn from_key(text: &str, key: &str) -> bool {
    use cardcopy_core::i18n::{Lang, tr_in};
    [Lang::Zh, Lang::En].iter().any(|l| {
        tr_in(*l, key, &[])
            .split(['{', '}'])
            .step_by(2)
            .filter(|part| !part.trim().is_empty())
            .all(|part| text.contains(part))
    })
}
