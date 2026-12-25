//! 第二轮 P1（R6）：认卡身份与清卡资格。
//!
//! 全部使用模拟平台和临时目录里的虚拟卡，不会格式化、清除或弹出任何真实磁盘。
//! 「换卡」= 同一个根目录（盘符）上换掉目录内容；序列号、卷标、容量、卷 GUID 都不变，
//! 和两张 `0000-0000` 的卡插进同一个读卡器时系统看到的一样。分两种读卡器：
//! 能报告介质变化计数的，和读不到计数的（`media_change_count = None`）。
//!
//! 测试名与计划里的验收命令对应（`cargo test -p cardcopy-core --test r6_identity <名字>`）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use cardcopy_core::CoreError;
use cardcopy_core::card::{Card, Detector, WeakReason, detect_cards};
use cardcopy_core::clear::{
    ClearMode, ClearRefusal, SAMPLE_MAX_FILES, code, delete_files, plan_clear, quick_format,
};
use cardcopy_core::config::{Config, KnownCard};
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::import::{
    FileAction, ImportEvent, ImportOptions, ImportReport, Phase, run_import,
};
use cardcopy_core::plan::plan_single;
use cardcopy_platform::mock::MockPlatform;
use cardcopy_platform::{Platform, VolumeInfo};

const MODES: [ClearMode; 2] = [ClearMode::DeleteFiles, ClearMode::QuickFormat];
const STRONG_SERIAL: u32 = 0x1A2B_3C4D;

/// 目录快照：相对路径 → (内容, 修改时间)。
type Snapshot = BTreeMap<String, (Vec<u8>, SystemTime)>;

fn snapshot(dir: &Path) -> Snapshot {
    fn walk(base: &Path, dir: &Path, out: &mut Snapshot) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // 软件自己的文件不算拷贝结果。
            if name == ".cardcopy" || name == "manifest.json" {
                continue;
            }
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

fn set_mtime(path: &Path, t: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

/// 改掉内容但保持大小和修改时间。
fn rewrite_same_metadata(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let data: Vec<u8> = fs::read(path).unwrap().iter().map(|b| b ^ 0x5A).collect();
    fs::write(path, data).unwrap();
    set_mtime(path, modified);
}

#[derive(Clone, Copy, PartialEq)]
enum Twin {
    /// 每个文件同名、同大小、同修改时间，内容不同。
    SameMetadata,
    /// 同名同大小，内容和修改时间都不同。
    OtherTimes,
}

/// 把 `from` 复制成一张「很像」的另一张卡放到 `to`。
fn make_twin(from: &Path, to: &Path, kind: Twin) {
    for (rel, (data, modified)) in snapshot(from) {
        let path = to.join(&rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data.iter().map(|b| b ^ 0x5A).collect::<Vec<_>>()).unwrap();
        let modified = match kind {
            Twin::SameMetadata => modified,
            Twin::OtherTimes => modified + Duration::from_secs(3600),
        };
        set_mtime(&path, modified);
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    cfg: Config,
    platform: MockPlatform,
    detector: std::cell::RefCell<Detector>,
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
            detector: Default::default(),
        }
    }

    /// 读卡器（盘符）。
    fn slot(&self) -> PathBuf {
        self.root.join("E")
    }

    /// 序列号 0、无卷标的可移动卡。
    fn zero_serial_volume(&self) -> VolumeInfo {
        MockPlatform::removable(self.slot(), "", 0)
    }

    fn strong_volume(&self) -> VolumeInfo {
        MockPlatform::removable(self.slot(), "SD", STRONG_SERIAL)
    }

    /// 在读卡器里造一张卡并插入。
    fn insert_new_card(&self, vol: VolumeInfo) -> Card {
        generate_fake_card(
            &self.slot(),
            &FakeCardSpec {
                photos: 12,
                photo_bytes: 24 * 1024,
                videos: 1,
                video_bytes: 200 * 1024,
                seed: 7,
            },
        )
        .unwrap();
        self.platform.insert(vol);
        self.detect()
    }

    /// 像后台轮询那样刷新一次检测结果，返回在场的卡（带卡会话）。
    fn detect(&self) -> Card {
        let cards = detect_cards(&self.platform.list_volumes().unwrap(), &self.cfg);
        let mut detector = self.detector.borrow_mut();
        detector.update(cards);
        detector.cards().pop().expect("应识别出卡")
    }

    fn project(&self) -> PathBuf {
        let p = self.root.join("Photos").join("p");
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn run_with(
        &self,
        card: &Card,
        on_event: &mut dyn FnMut(&ImportEvent),
        cancel: &AtomicBool,
    ) -> cardcopy_core::Result<ImportReport> {
        let opts = ImportOptions::from_config(&self.cfg, self.root.join("data"));
        let plan = plan_single(card, &self.project(), &opts, &self.platform)?;
        run_import(card, &plan, &opts, &self.platform, on_event, cancel)
    }

    fn copy(&self, card: &Card) -> ImportReport {
        let report = self
            .run_with(card, &mut |_| {}, &AtomicBool::new(false))
            .unwrap();
        assert!(report.all_verified(), "{:?}", report.failures);
        report
    }

    fn format_count(&self) -> usize {
        self.platform.formatted.lock().unwrap().len()
    }

    fn sample_reads(&self) -> Vec<PathBuf> {
        self.platform.card_reads.lock().unwrap().clone()
    }

    /// 在读卡器里造一张和现在这张「很像」的卡（放在读卡器外备用）。
    fn spare_twin(&self, kind: Twin) -> PathBuf {
        let spare = self.root.join("spare");
        make_twin(&self.slot(), &spare, kind);
        spare
    }

    /// 完整走一遍清卡（生成计划 + 执行），返回拒绝原因；成功返回 `None`。
    fn try_clear(&self, report: &ImportReport, mode: ClearMode) -> Option<ClearRefusal> {
        let mut plan = match plan_clear(report, mode, &self.platform, &self.cfg) {
            Ok(plan) => plan,
            Err(e) => return Some(refusal(e)),
        };
        let result = match mode {
            ClearMode::DeleteFiles => {
                delete_files(&plan, &self.platform, &mut |_, _| {}).map(|_| ())
            }
            ClearMode::QuickFormat => {
                // 最不利的情形：用户已经勾选了「没有备份的也清掉」。
                plan.acknowledge_unbacked();
                quick_format(&plan, &self.platform, &mut self.cfg.clone()).map(|_| ())
            }
        };
        result.err().map(refusal)
    }
}

fn refusal(e: CoreError) -> ClearRefusal {
    match e {
        CoreError::ClearRefused(r) => r,
        other => panic!("应是清卡拒绝，实际：{other}"),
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

// ---------- 验收 1：A 拷完换 B ----------

#[test]
fn swap_zero_serial_is_refused_for_both_modes() {
    let env = Env::new();
    let a = env.insert_new_card(env.zero_serial_volume());
    assert_eq!(a.weak_reason(), Some(WeakReason::ZeroSerial));
    let report = env.copy(&a);

    let b = env.spare_twin(Twin::SameMetadata);
    env.platform.swap_media(&env.slot(), &b).unwrap();
    let before = snapshot(&env.slot());

    // 轮询还没发现换卡时，介质变化计数就足以拒绝。
    for mode in MODES {
        let r = env.try_clear(&report, mode).expect("必须拒绝");
        assert_eq!(r.code, code::SESSION_ENDED, "{mode:?}: {r}");
    }
    // 轮询发现之后：旧会话结束，新会话属于 B。
    let now = env.detect();
    assert_ne!(now.session_id(), report.card_session_id);
    for mode in MODES {
        assert_eq!(
            env.try_clear(&report, mode).unwrap().code,
            code::SESSION_ENDED
        );
    }
    assert_eq!(env.format_count(), 0);
    assert_eq!(snapshot(&env.slot()), before, "B 卡逐字节、修改时间不变");
}

#[test]
fn swap_zero_serial_without_media_change_count_is_caught_by_sampling() {
    let env = Env::new();
    let a = env.insert_new_card(VolumeInfo {
        media_change_count: None,
        ..env.zero_serial_volume()
    });
    let report = env.copy(&a);
    let b = env.spare_twin(Twin::SameMetadata);
    env.platform.swap_media(&env.slot(), &b).unwrap();
    let before = snapshot(&env.slot());
    // 系统看到的一切都没变，轮询也发现不了。
    assert_eq!(env.detect().session_id(), report.card_session_id);

    for mode in MODES {
        let r = env.try_clear(&report, mode).expect("必须拒绝");
        assert_eq!(r.code, code::CONTENT_MISMATCH, "{mode:?}: {r}");
    }
    assert_eq!(env.format_count(), 0);
    assert_eq!(snapshot(&env.slot()), before);
}

/// B 卡上只有一个文件的元数据和 A 完全相同（内容不同），其余修改时间不同：
/// 删除模式本来只会删到这一个，抽样必须覆盖到它。
#[test]
fn swap_zero_serial_with_a_single_lookalike_file_deletes_nothing() {
    let env = Env::new();
    let a = env.insert_new_card(VolumeInfo {
        media_change_count: None,
        ..env.zero_serial_volume()
    });
    let report = env.copy(&a);
    let lookalike = "DCIM/100TEST/DSC00005.JPG";
    let original = snapshot(&env.slot())[lookalike].1;
    let b = env.spare_twin(Twin::OtherTimes);
    set_mtime(&b.join(lookalike), original);
    env.platform.swap_media(&env.slot(), &b).unwrap();
    let before = snapshot(&env.slot());

    let delete = env.try_clear(&report, ClearMode::DeleteFiles).unwrap();
    assert_eq!(delete.code, code::CONTENT_MISMATCH, "{delete}");
    assert!(delete.message.contains(lookalike), "{delete}");
    let format = env.try_clear(&report, ClearMode::QuickFormat).unwrap();
    assert_eq!(format.code, code::CONTENT_MISMATCH, "{format}");
    assert_eq!(env.format_count(), 0);
    assert_eq!(snapshot(&env.slot()), before);
}

// ---------- 验收 2：校验后新增文件 ----------

#[test]
fn new_file_after_verify() {
    for serial_zero in [true, false] {
        let env = Env::new();
        let card = env.insert_new_card(if serial_zero {
            env.zero_serial_volume()
        } else {
            env.strong_volume()
        });
        let report = env.copy(&card);
        // 确认框打开期间也可能新增：先生成计划。
        let mut early_format =
            plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();

        let new_rel = "DCIM/100TEST/NEW00001.JPG";
        fs::write(env.slot().join(new_rel), b"taken after the copy").unwrap();

        let mut now = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
        assert_eq!(now.unconfirmed.len(), 1);
        assert_eq!(now.unconfirmed[0].rel, new_rel);
        assert_eq!(now.breakdown.unbacked.files, 1);
        // 没有确认：拒绝。
        let r = refusal(quick_format(&now, &env.platform, &mut env.cfg.clone()).unwrap_err());
        assert_eq!(r.code, code::UNBACKED_ACK_REQUIRED);
        // 计划是在新增之前生成的：即使勾选过，也要重新确认，并列出变了的文件。
        early_format.acknowledge_unbacked();
        let r =
            refusal(quick_format(&early_format, &env.platform, &mut env.cfg.clone()).unwrap_err());
        assert_eq!(r.code, code::CHANGED_SINCE_PREVIEW);
        assert!(r.message.contains(new_rel), "原因里列出该文件：{r}");
        assert_eq!(r.unconfirmed.len(), 1);
        assert_eq!(env.format_count(), 0);

        let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
        assert_eq!(plan.unconfirmed.len(), 1);
        assert_eq!(plan.file_count, report.source_files);
        let done = delete_files(&plan, &env.platform, &mut |_, _| {}).unwrap();
        assert_eq!(done.deleted, report.source_files);
        assert_eq!(done.kept.len(), 1, "结果里列出保留的文件");
        assert_eq!(done.kept[0].0, new_rel);
        assert_eq!(
            fs::read(env.slot().join(new_rel)).unwrap(),
            b"taken after the copy"
        );

        // 卡上内容又变了（刚删过），之前的计划作废；重新确认后可以格式化。
        now.acknowledge_unbacked();
        let r = refusal(quick_format(&now, &env.platform, &mut env.cfg.clone()).unwrap_err());
        assert_eq!(r.code, code::CHANGED_SINCE_PREVIEW);
        assert_eq!(env.format_count(), 0);
    }
}

/// 超过 20 个对不上的文件时，原因里写明总数、只列前 20 个。
#[test]
fn new_file_after_verify_lists_at_most_twenty() {
    let env = Env::new();
    let card = env.insert_new_card(env.strong_volume());
    let report = env.copy(&card);
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    for i in 0..25 {
        fs::write(env.slot().join(format!("DCIM/100TEST/Z{i:02}.JPG")), b"x").unwrap();
    }
    // 另改一个、删一个。
    fs::write(env.slot().join("DCIM/100TEST/DSC00001.JPG"), b"changed").unwrap();
    fs::remove_file(env.slot().join("DCIM/100TEST/DSC00002.JPG")).unwrap();
    let r = refusal(quick_format(&plan, &env.platform, &mut env.cfg.clone()).unwrap_err());
    assert_eq!(r.unconfirmed.len(), 27);
    assert!(
        r.message.contains("Z19.JPG") && !r.message.contains("Z20.JPG"),
        "{r}"
    );
    assert!(r.message.contains("27"), "{r}");
}

// ---------- 验收 4：确认后、执行前换卡 ----------

#[test]
fn swap_after_confirm_zero_serial() {
    for with_count in [true, false] {
        let env = Env::new();
        let card = env.insert_new_card(VolumeInfo {
            media_change_count: with_count.then_some(1),
            ..env.zero_serial_volume()
        });
        let report = env.copy(&card);
        let delete = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
        let format = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
        assert!(delete.weak && format.weak);

        let b = env.spare_twin(Twin::SameMetadata);
        env.platform.swap_media(&env.slot(), &b).unwrap();
        let before = snapshot(&env.slot());

        let expected = if with_count {
            code::SESSION_ENDED
        } else {
            code::CONTENT_MISMATCH
        };
        let r = refusal(delete_files(&delete, &env.platform, &mut |_, _| {}).unwrap_err());
        assert_eq!(r.code, expected, "{r}");
        let r = refusal(quick_format(&format, &env.platform, &mut env.cfg.clone()).unwrap_err());
        assert_eq!(r.code, expected, "{r}");
        assert_eq!(env.format_count(), 0);
        assert_eq!(snapshot(&env.slot()), before, "删除 0 个文件");
    }
}

/// 删除进行中换卡：从换卡那一刻起一个文件也不再删。
#[test]
fn swap_after_confirm_zero_serial_while_deleting_stops_immediately() {
    let env = Env::new();
    let card = env.insert_new_card(env.zero_serial_volume());
    let report = env.copy(&card);
    let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();
    let b = env.spare_twin(Twin::SameMetadata);
    let mut after_swap = None;
    let err = delete_files(&plan, &env.platform, &mut |done, _| {
        if done == 3 {
            env.platform.swap_media(&env.slot(), &b).unwrap();
            after_swap = Some(snapshot(&env.slot()));
        }
    })
    .unwrap_err();
    assert_eq!(err.code(), code::SESSION_ENDED, "{err}");
    assert_eq!(
        Some(snapshot(&env.slot())),
        after_swap,
        "B 卡一个文件都没删"
    );
}

/// 拔卡后插回同一张卡：上一次拷贝的清卡资格已经作废（core 层）。
#[test]
fn eligibility_ends_with_the_card_session() {
    for vol_serial in [0, STRONG_SERIAL] {
        let env = Env::new();
        let vol = MockPlatform::removable(env.slot(), "SD", vol_serial);
        let card = env.insert_new_card(vol.clone());
        let report = env.copy(&card);
        let plan = plan_clear(&report, ClearMode::DeleteFiles, &env.platform, &env.cfg).unwrap();

        env.platform.remove(&env.slot());
        env.detector.borrow_mut().update(Vec::new());
        env.platform.insert(vol);
        let again = env.detect();
        assert!(again.session_id() > report.card_session_id);

        for mode in MODES {
            assert_eq!(
                env.try_clear(&report, mode).unwrap().code,
                code::SESSION_ENDED
            );
        }
        // 拔插之前生成的计划也不能执行。
        let r = refusal(delete_files(&plan, &env.platform, &mut |_, _| {}).unwrap_err());
        assert_eq!(r.code, code::SESSION_ENDED);
        assert_eq!(env.format_count(), 0);
    }
}

// ---------- 验收 5：弱身份抽样核对 ----------

/// 构造和清单同名、同大小、同修改时间但内容不同的卡（介质计数不变，轮询看不出来）。
fn rewrite_whole_card_same_metadata(env: &Env, report: &ImportReport) {
    for entry in &report.entries {
        rewrite_same_metadata(&env.slot().join(&entry.source));
    }
}

#[test]
fn weak_identity_sample_rehash() {
    for mode in MODES {
        // 弱身份：抽样发现内容不同，拒绝。
        let env = Env::new();
        let card = env.insert_new_card(env.zero_serial_volume());
        let report = env.copy(&card);
        rewrite_whole_card_same_metadata(&env, &report);
        let before = snapshot(&env.slot());
        let plan = plan_clear(&report, mode, &env.platform, &env.cfg).expect("元数据层面看不出");
        assert!(env.sample_reads().is_empty(), "抽样只在执行前做");
        let r = env.try_clear(&report, mode).expect("必须拒绝");
        assert_eq!(r.code, code::CONTENT_MISMATCH, "{r}");
        assert!(plan.weak);
        assert!(!env.sample_reads().is_empty());
        assert_eq!(env.format_count(), 0);
        assert_eq!(snapshot(&env.slot()), before);

        // 强身份的卡做同样的流程：不抽样，一次也不读。
        let env = Env::new();
        let card = env.insert_new_card(env.strong_volume());
        let report = env.copy(&card);
        rewrite_whole_card_same_metadata(&env, &report);
        assert_eq!(env.try_clear(&report, mode), None);
        assert_eq!(env.sample_reads().len(), 0, "强身份抽样读取计数为 0");
    }
}

/// 没换过卡的弱身份卡照常能清；抽样最多 8 个文件，含最大和最小的。
#[test]
fn weak_identity_sample_rehash_passes_for_the_unchanged_card() {
    for mode in MODES {
        let env = Env::new();
        let card = env.insert_new_card(env.zero_serial_volume());
        let report = env.copy(&card);
        assert_eq!(env.try_clear(&report, mode), None);
        let reads = env.sample_reads();
        assert_eq!(reads.len(), SAMPLE_MAX_FILES);
        let sizes: BTreeMap<_, _> = report
            .entries
            .iter()
            .map(|e| (env.slot().join(&e.source), e.size))
            .collect();
        let read_sizes: Vec<u64> = reads.iter().map(|p| sizes[p]).collect();
        assert!(read_sizes.contains(sizes.values().max().unwrap()));
        assert!(read_sizes.contains(sizes.values().min().unwrap()));
        assert_eq!(
            env.format_count(),
            usize::from(mode == ClearMode::QuickFormat)
        );
    }
}

/// 拷贝时是强身份，清卡时出现了另一个同序列号的盘：按弱身份抽样。
#[test]
fn weak_identity_sample_rehash_when_a_duplicate_serial_appears_later() {
    let env = Env::new();
    let card = env.insert_new_card(env.strong_volume());
    assert!(!card.identity_weak());
    let report = env.copy(&card);
    env.platform.insert(MockPlatform::fixed(
        env.root.join("other-disk"),
        "DATA",
        STRONG_SERIAL,
    ));
    assert_eq!(env.try_clear(&report, ClearMode::DeleteFiles), None);
    assert!(!env.sample_reads().is_empty());
}

// ---------- 验收 6：拷贝中途换卡 ----------

#[derive(Clone, Copy, Debug)]
enum MidCopy {
    /// 读不到介质计数；B 同名同大小，修改时间不同。
    OtherTimes,
    /// 读不到介质计数；B 上没有后面那些文件。
    MissingFiles,
    /// B 与 A 的名字、大小、修改时间全部相同，只有介质变化计数能发现。
    SameMetadata,
}

#[test]
fn swap_mid_copy_zero_serial() {
    for variant in [
        MidCopy::OtherTimes,
        MidCopy::MissingFiles,
        MidCopy::SameMetadata,
    ] {
        let env = Env::new();
        let has_count = matches!(variant, MidCopy::SameMetadata);
        let card = env.insert_new_card(VolumeInfo {
            media_change_count: has_count.then_some(1),
            ..env.zero_serial_volume()
        });
        let a_card = snapshot(&env.slot());
        let b = env.spare_twin(if has_count {
            Twin::SameMetadata
        } else {
            Twin::OtherTimes
        });
        if matches!(variant, MidCopy::MissingFiles) {
            fs::remove_dir_all(b.join("DCIM")).unwrap();
        }

        let swapped = AtomicBool::new(false);
        let mut on_event = after_files(4, || {
            env.platform.swap_media(&env.slot(), &b).unwrap();
            swapped.store(true, Ordering::Relaxed);
        });
        let err = env
            .run_with(&card, &mut on_event, &AtomicBool::new(false))
            .expect_err("任务必须整体中止");
        assert!(swapped.load(Ordering::Relaxed));
        assert!(
            matches!(err, CoreError::CardContentChanged(_)),
            "{variant:?}: {err}"
        );
        assert_eq!(err.code(), "import.card_content_changed");

        let copied = snapshot(&env.project());
        assert_eq!(copied.len(), 4, "{variant:?}: 换卡后一个文件都没再转正");
        for (rel, (data, _)) in &copied {
            assert!(!rel.ends_with(".cardcopy-part"), "残留临时文件：{rel}");
            let source = format!("DCIM/{rel}");
            assert_eq!(&a_card[&source].0, data, "{variant:?}: {rel} 必须来自 A 卡");
        }
    }
}

/// 换卡发生在读一个文件的中途：这个文件不能转正。
#[test]
fn swap_mid_copy_zero_serial_during_a_file_is_not_committed() {
    let env = Env::new();
    let card = env.insert_new_card(env.zero_serial_volume());
    let mut bumped = false;
    // 拷贝阶段第一条带字节的进度：第一个文件正在读（或刚读完、还没转正）。
    let mut on_event = |e: &ImportEvent| {
        if let ImportEvent::Progress(p) = e
            && p.phase == Phase::Copying
            && p.bytes_done > 0
            && p.files_done == 0
            && !bumped
        {
            bumped = true;
            env.platform.bump_media_change(&env.slot());
        }
    };
    let err = env
        .run_with(&card, &mut on_event, &AtomicBool::new(false))
        .unwrap_err();
    assert!(bumped);
    assert!(matches!(err, CoreError::CardContentChanged(_)), "{err}");
    assert!(
        snapshot(&env.project()).is_empty(),
        "{:?}",
        snapshot(&env.project()).keys()
    );
}

/// 弱身份卡被拔出时仍然报「卡已被移除」。
#[test]
fn swap_mid_copy_zero_serial_plain_removal_still_reports_removed() {
    let env = Env::new();
    let card = env.insert_new_card(env.zero_serial_volume());
    let root = env.slot();
    let mut on_event = after_files(3, || env.platform.remove(&root));
    let err = env
        .run_with(&card, &mut on_event, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(err, CoreError::CardRemoved(_)), "{err}");
}

// ---------- 验收 7：弱身份续传 ----------

/// A 卡拷 `stop_after` 个文件后取消；返回此时的目标文件夹快照。
fn copy_then_cancel(env: &Env, card: &Card, stop_after: usize) -> Snapshot {
    let cancel = AtomicBool::new(false);
    let mut on_event = after_files(stop_after, || cancel.store(true, Ordering::Relaxed));
    let err = env.run_with(card, &mut on_event, &cancel).unwrap_err();
    assert!(matches!(err, CoreError::Cancelled), "{err}");
    let done = snapshot(&env.project());
    assert_eq!(done.len(), stop_after);
    done
}

#[test]
fn weak_identity_resume_rehash() {
    // (读卡器是否报告介质计数, A 是否整张拷完并校验过)
    for (with_count, a_finished) in [(true, false), (false, false), (false, true)] {
        let env = Env::new();
        let a = env.insert_new_card(VolumeInfo {
            media_change_count: with_count.then_some(1),
            ..env.zero_serial_volume()
        });
        let a_done = if a_finished {
            env.copy(&a);
            snapshot(&env.project())
        } else {
            copy_then_cancel(&env, &a, 6)
        };
        let a_card = snapshot(&env.slot());

        let b = env.spare_twin(Twin::SameMetadata);
        env.platform.swap_media(&env.slot(), &b).unwrap();
        let b_card_now = env.detect();
        let b_card = snapshot(&env.slot());
        let report = env
            .run_with(&b_card_now, &mut |_| {}, &AtomicBool::new(false))
            .unwrap();

        assert_eq!(report.count(FileAction::Resumed), 0);
        assert_eq!(report.count(FileAction::AlreadyVerified), 0);
        let copied = snapshot(&env.project());
        for entry in &report.entries {
            let a_hash = blake3::hash(&a_card[&entry.source].0).to_hex().to_string();
            assert!(
                !(entry.verified && entry.hash.as_deref() == Some(a_hash.as_str())),
                "{} 以 A 的哈希被标为已校验",
                entry.source
            );
            if entry.verified {
                let dest = entry.dest.as_ref().unwrap();
                assert_eq!(
                    copied[dest].0, b_card[&entry.source].0,
                    "{dest} 应与 B 一致"
                );
            } else {
                assert!(
                    report.failures.iter().any(|f| f.source == entry.source),
                    "没校验通过的必须列为失败"
                );
            }
        }
        assert!(report.all_verified(), "{:?}", report.failures);
        for (rel, state) in &a_done {
            assert_eq!(&copied[rel], state, "A 已完成的正式文件不能被覆盖：{rel}");
        }
    }
}

/// 还是同一张弱身份卡：重读核对一致后复用，不重写目标文件。
#[test]
fn weak_identity_resume_rehash_same_card_reuses_finished_files() {
    let env = Env::new();
    let card = env.insert_new_card(env.zero_serial_volume());
    let done = copy_then_cancel(&env, &card, 6);
    let mut rechecked = 0;
    let mut on_event = |e: &ImportEvent| {
        if let ImportEvent::Progress(p) = e
            && p.phase == Phase::Scanning
        {
            rechecked = rechecked.max(p.files_done);
        }
    };
    let report = env
        .run_with(&card, &mut on_event, &AtomicBool::new(false))
        .unwrap();
    assert!(report.all_verified(), "{:?}", report.failures);
    assert_eq!(report.count(FileAction::Resumed), 6);
    assert_eq!(rechecked, 6, "续传前重读了这 6 个卡上文件");
    let after = snapshot(&env.project());
    for (rel, state) in &done {
        assert_eq!(&after[rel], state);
    }
    assert_eq!(after.len(), report.source_files, "没有多出带后缀的副本");
}

// ---------- 验收 8：已记住的弱身份卡在「本地磁盘」型卷上 ----------

#[test]
fn known_weak_local_disk_refused() {
    let mut env = Env::new();
    env.cfg.known_cards.push(KnownCard {
        volume_serial: 0,
        label: String::new(),
        added_at: String::new(),
    });
    let card = env.insert_new_card(MockPlatform::fixed(env.slot(), "", 0));
    assert!(card.identity_weak(), "识别列表里出现且标为弱身份");
    assert!(
        card.matched_by
            .iter()
            .any(|m| m == cardcopy_core::card::MATCHED_KNOWN)
    );
    let report = env.copy(&card);
    let before = snapshot(&env.slot());
    for mode in MODES {
        let r = env.try_clear(&report, mode).expect("必须拒绝");
        assert_eq!(r.code, code::WEAK_LOCAL_DISK, "{mode:?}: {r}");
    }
    assert_eq!(env.format_count(), 0);
    assert_eq!(snapshot(&env.slot()), before);
}

/// 序列号不是 0、但和另一个盘重复的「本地磁盘」，同样拒绝。
#[test]
fn known_weak_local_disk_refused_for_duplicate_serial() {
    let mut env = Env::new();
    env.cfg.known_cards.push(KnownCard {
        volume_serial: STRONG_SERIAL,
        label: "SD".into(),
        added_at: String::new(),
    });
    env.platform.insert(MockPlatform::fixed(
        env.root.join("other-disk"),
        "DATA",
        STRONG_SERIAL,
    ));
    let card = env.insert_new_card(MockPlatform::fixed(env.slot(), "SD", STRONG_SERIAL));
    assert_eq!(card.weak_reason(), Some(WeakReason::DuplicateSerial));
    let report = env.copy(&card);
    for mode in MODES {
        assert_eq!(
            env.try_clear(&report, mode).unwrap().code,
            code::WEAK_LOCAL_DISK
        );
    }
    assert_eq!(env.format_count(), 0);
}

/// 弱身份的登记记录可能代表好几张卡：格式化后保留它，另记新指纹。
#[test]
fn weak_card_format_keeps_the_shared_registration() {
    let mut env = Env::new();
    env.cfg.known_cards.push(KnownCard {
        volume_serial: 0,
        label: String::new(),
        added_at: String::new(),
    });
    let card = env.insert_new_card(env.zero_serial_volume());
    let report = env.copy(&card);
    let plan = plan_clear(&report, ClearMode::QuickFormat, &env.platform, &env.cfg).unwrap();
    let mut cfg = env.cfg.clone();
    let done = quick_format(&plan, &env.platform, &mut cfg).unwrap();
    assert!(done.fingerprint_updated);
    let serials: Vec<u32> = cfg.known_cards.iter().map(|k| k.volume_serial).collect();
    assert_eq!(serials, [0, done.new_serial]);
}
