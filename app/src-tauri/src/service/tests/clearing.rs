//! 服务层：拷贝范围、完整核实与整卡清卡（第二轮 P5）。全部用模拟平台和临时目录。

use super::*;
use crate::dto::clearing::{ClearExpectation, ScopeInput, VerifyDto};
use crate::dto::library::ClassificationDto;
use cardcopy_core::clear::code;
use cardcopy_core::fixture::media::make_two_projects_card;
use cardcopy_core::import::FaultInjection;

const FILES: usize = 21;
const SERIAL: u32 = 0x5D50_0009;

struct Setup {
    e: Env,
    card: PathBuf,
    root: PathBuf,
    key: String,
}

impl Setup {
    /// 一张插在模拟读卡器里的卡；`backed_up` 时存储根目录里已经有手动复制的整卡备份。
    fn new(backed_up: bool) -> Setup {
        let e = env();
        e.svc.start_library();
        let root = e.set_root();
        std::fs::create_dir_all(&root).unwrap();
        let card = e.tmp.path().join("sd");
        make_two_projects_card(&card, 4096).unwrap();
        if backed_up {
            for (path, data) in contents(&card) {
                let to = root.join("by hand").join(path.strip_prefix(&card).unwrap());
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::write(to, data).unwrap();
            }
        }
        let mut s = Setup {
            e,
            card,
            root,
            key: String::new(),
        };
        s.insert();
        s
    }

    fn insert(&mut self) {
        self.e
            .platform
            .insert(MockPlatform::removable(&self.card, "SD", SERIAL));
        self.e.svc.poll_cards();
        self.key = self.e.svc.card_list()[0].key.clone();
        self.e.svc.analyze_card(&self.key, false).unwrap();
    }

    /// 等到分类结果完整、不在重新计算，并满足条件。
    fn classes(&self, what: &str, ok: impl Fn(&ClassificationDto) -> bool) -> ClassificationDto {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let dto = self.e.svc.get_classification(&self.key);
            if dto.status == "ready" && !dto.refreshing && dto.complete && ok(&dto) {
                return dto;
            }
            assert!(Instant::now() < deadline, "等不到 {what}：{dto:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn preview(&self, mode: &str, culled: bool) -> crate::dto::ClearPreviewDto {
        self.e
            .svc
            .preview_clear(Some(&self.key), mode, culled)
            .unwrap()
    }

    fn verify(&self) -> Value {
        lock(&self.e.sink.0).retain(|(name, _)| name != events::VERIFY_FINISHED);
        self.e.svc.start_verify(&self.key, false).unwrap();
        let done = self.e.sink.wait_for(events::VERIFY_FINISHED, |_| true);
        self.wait_idle();
        done
    }

    fn wait_idle(&self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.e.svc.job_running() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn start_clear(&self, mode: &str, expected: ClearExpectation) -> Result<(), ClearErrorDto> {
        self.e
            .svc
            .start_card_clear(Some(&self.key), mode, false, false, false, Some(expected))
    }

    /// 勾选了「没有备份的也清掉，无法恢复」再开始格式化。
    fn format_acknowledged(&self, expected: ClearExpectation) -> Result<(), ClearErrorDto> {
        self.e.svc.start_card_clear(
            Some(&self.key),
            "format",
            false,
            false,
            true,
            Some(expected),
        )
    }

    /// 格式化会清掉多少个没有备份的素材。
    fn unbacked(&self) -> usize {
        let p = self.preview("format", false);
        assert!(p.allowed, "{p:?}");
        p.breakdown.unwrap().unbacked.files
    }

    fn folders(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(&self.root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }
}

fn count(dto: &ClassificationDto, code: &str) -> usize {
    dto.categories
        .iter()
        .find(|c| c.code == code)
        .unwrap()
        .files
}

fn new_only(revision: u64) -> ScopeInput {
    ScopeInput {
        mode: "new_only".into(),
        include_suspect: false,
        include_culled: false,
        include_copied_before: false,
        dates: None,
        revision: Some(revision),
    }
}

fn expectation(p: &crate::dto::ClearPreviewDto) -> ClearExpectation {
    let b = p.breakdown.as_ref().unwrap();
    ClearExpectation {
        clear_files: b.clear.files,
        clear_bytes: b.clear.bytes,
        copied_files: b.copied.files,
        verified_files: b.verified.files,
        culled_files: if b.culled_included { b.culled.files } else { 0 },
        unbacked_files: b.unbacked.files,
        unbacked_bytes: b.unbacked.bytes,
    }
}

/// P5-9：核实后拔卡再插，核实结果和清卡资格都要重来。
#[test]
fn verify_dropped_on_removal() {
    let mut s = Setup::new(true);
    s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    let before = s.preview("format", false);
    assert!(before.allowed, "备份状态只提示：{before:?}");
    assert_eq!(before.breakdown.as_ref().unwrap().unbacked.files, FILES);
    let verify = before.verify.unwrap();
    assert!(verify.ready);
    assert_eq!(verify.pending_files, FILES);

    let done = s.verify();
    assert_eq!(
        (done["status"].as_str(), done["confirmed"].as_u64()),
        (Some("done"), Some(FILES as u64)),
        "{done}"
    );
    assert_eq!(done["card_bytes_read"], done["local_bytes_read"]);
    // 核实通过的显示「已备份」，分类版本号前进。
    s.classes("核实后已备份", |d| count(d, "backed_up") == FILES);
    let ok = s.preview("format", false);
    assert!(ok.allowed, "{ok:?}");
    assert_eq!(ok.breakdown.as_ref().unwrap().unbacked.files, 0);
    assert_eq!(ok.breakdown.as_ref().unwrap().verified.files, FILES);
    assert_eq!(s.e.svc.get_verify(&s.key).status, "done");

    // 拔卡再插回同一张卡。
    let card_before = contents(&s.card);
    s.e.platform.remove(&s.card);
    s.e.svc.poll_cards();
    assert_eq!(s.e.svc.get_verify(&s.key), VerifyDto::none(&s.key));
    s.insert();
    s.classes("重插后又是疑似", |d| {
        count(d, "suspect_unverified") == FILES
    });
    assert_eq!(s.e.svc.get_verify(&s.key).status, "none");
    let again = s.preview("format", false);
    assert_eq!(again.breakdown.as_ref().unwrap().unbacked.files, FILES);
    assert_eq!(again.breakdown.as_ref().unwrap().clear.files, 0);
    assert_eq!(again.verify.unwrap().pending_files, FILES);
    assert_eq!(
        s.start_clear("format", expectation(&ok)).unwrap_err().code,
        code::CHANGED_SINCE_PREVIEW
    );

    // 只换介质（卷一直在）也一样。
    s.verify();
    assert_eq!(s.unbacked(), 0);
    s.e.platform.bump_media_change(&s.card);
    s.e.svc.poll_cards();
    assert_eq!(s.unbacked(), FILES);
    assert_eq!(contents(&s.card), card_before);
    assert!(s.e.platform.formatted.lock().unwrap().is_empty());
}

/// 全部已备份的卡：没有拷贝任务，核实后直接格式化；确认框数量变了就拒绝执行。
#[test]
fn all_backed_up_card_is_cleared_after_verification() {
    let s = Setup::new(true);
    let classes = s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    // 只拷新素材 + 加入疑似才有东西拷；默认没有新素材：返回提示且不建任何文件夹。
    let before = s.folders();
    let err =
        s.e.svc
            .start_scoped_copy(
                &s.key,
                "None",
                "2026-11-27",
                false,
                None,
                Some(&new_only(classes.revision)),
            )
            .unwrap_err();
    assert!(super::is_text(&err, "copy.no_new_files"), "{err}");
    assert_eq!(s.folders(), before);
    assert!(!s.e.svc.job_running());

    s.verify();
    let p = s.preview("format", false);
    assert!(p.allowed, "没有拷贝任务也能清：{p:?}");
    // 确认框显示的数量和现在算出来的不一致时拒绝。
    let mut stale = expectation(&p);
    stale.verified_files -= 1;
    assert_eq!(
        s.start_clear("format", stale).unwrap_err().code,
        code::CHANGED_SINCE_PREVIEW
    );
    assert!(!s.e.svc.job_running());
    assert!(s.e.platform.formatted.lock().unwrap().is_empty());
    s.start_clear("format", expectation(&p)).unwrap();
    assert_eq!(s.e.clear_finished()["ok"], true);
    assert_eq!(s.e.platform.formatted.lock().unwrap().len(), 1);
}

#[test]
fn new_only_copy_uses_what_the_user_saw() {
    let s = Setup::new(false);
    s.classes("全新", |d| count(d, "new") == FILES);
    // 手动复制两张进存储根目录：它们变成疑似。
    for n in [1, 2] {
        let rel = format!("DCIM/111D7200/_DSC{n:04}.JPG");
        let to = s.root.join("by hand").join(format!("_DSC{n:04}.JPG"));
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(cardcopy_core::scan::join_rel(&s.card, &rel), to).unwrap();
    }
    let classes = s.classes("两个疑似", |d| count(d, "suspect_unverified") == 2);

    // 分组视图只包含要拷的文件。
    let scope = new_only(classes.revision);
    let view =
        s.e.svc
            .get_scoped_grouping(&s.key, None, Some(&scope))
            .unwrap()
            .view
            .unwrap();
    assert_eq!(
        view.totals.copy_files + view.totals.unassigned_files,
        FILES - 2
    );
    assert_eq!(view.totals.out_of_scope_files, 2);
    assert_eq!(view.totals.ignored_files, 0);
    assert_eq!(view.class_revision, Some(classes.revision));
    assert!(!view.scope_pending);

    // 版本号对不上：拒绝，什么都不建。
    let before = s.folders();
    let err =
        s.e.svc
            .start_scoped_copy(
                &s.key,
                "Stale",
                "2026-11-27",
                false,
                None,
                Some(&new_only(0)),
            )
            .unwrap_err();
    assert!(super::is_text(&err, "copy.scope.stale"), "{err}");
    assert_eq!(s.folders(), before);

    s.e.svc
        .start_scoped_copy(&s.key, "Fresh", "2026-11-27", false, None, Some(&scope))
        .unwrap();
    let f = s.e.finished();
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    assert_eq!(f["report"]["source_files"], FILES - 2);
    s.wait_idle();

    // 本次拷贝的可以清，两个手动复制的还要核实。
    s.classes("拷完", |d| count(d, "backed_up") == FILES - 2);
    let p = s.preview("format", false);
    let b = p.breakdown.as_ref().unwrap();
    assert_eq!(b.unbacked.files, 2);
    assert_eq!((b.copied.files, b.verified.files), (FILES - 2, 0));
    assert_eq!(p.verify.as_ref().unwrap().pending_files, 2);
    s.verify();
    let p = s.preview("format", false);
    assert!(p.allowed, "{p:?}");
    let b = p.breakdown.as_ref().unwrap();
    assert_eq!((b.copied.files, b.verified.files), (FILES - 2, 2));
}

/// 本地文件在对比之后没了：不能照旧结论跳过它。
#[test]
fn new_only_refuses_when_a_matched_local_file_vanished() {
    let s = Setup::new(true);
    let classes = s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    std::fs::remove_dir_all(s.root.join("by hand")).unwrap();
    let before = s.folders();
    let err =
        s.e.svc
            .start_scoped_copy(
                &s.key,
                "X",
                "2026-11-27",
                false,
                None,
                Some(&new_only(classes.revision)),
            )
            .unwrap_err();
    // 要么还没来得及重新分类（本地文件检查拦下），要么版本号已经换了。
    assert!(
        super::is_text(&err, "copy.scope.stale") || super::is_text(&err, "copy.scope.not_ready"),
        "{err}"
    );
    assert_eq!(s.folders(), before);
}

/// 安全审查 L3：靠本次核实显示「已备份」的本地文件被改写（大小、修改时间还原）后，
/// 开始「只拷新素材」前会再查一遍，不照旧结论跳过它。
#[test]
fn new_only_rechecks_verified_local_copies_before_starting() {
    let s = Setup::new(true);
    s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    assert_eq!(s.verify()["confirmed"], FILES);
    let classes = s.classes("核实后", |d| count(d, "backed_up") == FILES);
    let changed = contents(&s.root.join("by hand"))
        .into_keys()
        .next()
        .unwrap();
    let modified = std::fs::metadata(&changed).unwrap().modified().unwrap();
    let mut data = std::fs::read(&changed).unwrap();
    let middle = data.len() / 2;
    data[middle] ^= 0xFF;
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&changed, data).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&changed)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let before = s.folders();
    let err =
        s.e.svc
            .start_scoped_copy(
                &s.key,
                "X",
                "2026-11-27",
                false,
                None,
                Some(&new_only(classes.revision)),
            )
            .unwrap_err();
    assert!(
        super::is_text(&err, "copy.scope.stale") || super::is_text(&err, "copy.scope.not_ready"),
        "{err}"
    );
    assert_eq!(s.folders(), before);
    s.classes("改过的不再算已备份", |d| {
        count(d, "backed_up") == FILES - 1
    });
}

/// 核实占着任务位置：不能同时拷贝、清卡、弹出；取消后已经通过的仍然有效。
#[test]
fn verification_is_a_job_and_can_be_cancelled() {
    let s = Setup::new(true);
    s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    let svc = Arc::downgrade(&s.e.svc);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let key = s.key.clone();
    *s.e.platform.on_verify_read.lock().unwrap() = Some(Box::new(move |n| {
        if n == 7 {
            let svc = svc.upgrade().unwrap();
            let mut log = log.lock().unwrap();
            log.push(
                svc.start_copy(&key, "No", "2026-11-27", false, None)
                    .is_err(),
            );
            log.push(
                svc.start_card_clear(Some(&key), "delete", false, false, false, None)
                    .is_err_and(|e| e.code == "clear.busy"),
            );
            log.push(svc.eject_card(&key).is_err());
            // 拷贝的取消按钮不影响核实。
            log.push(svc.cancel_copy().is_err());
            svc.cancel_verify();
        }
    }));
    let done = s.verify();
    assert_eq!(done["status"], "cancelled", "{done}");
    assert_eq!(*seen.lock().unwrap(), [true, true, true, true]);
    assert_eq!(done["confirmed"], 3, "{done}");
    let p = s.preview("delete", false);
    assert!(p.allowed, "{p:?}");
    assert_eq!(p.file_count, 3);
    assert_eq!(p.verify.unwrap().pending_files, FILES - 3);
}

/// 核实途中拔卡：结果作废。
#[test]
fn removal_during_verification_discards_the_results() {
    let s = Setup::new(true);
    s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    let platform = Arc::downgrade(&s.e.platform);
    let root = s.card.clone();
    *s.e.platform.on_verify_read.lock().unwrap() = Some(Box::new(move |n| {
        if n == 7 {
            platform.upgrade().unwrap().remove(&root);
        }
    }));
    s.e.svc.start_verify(&s.key, false).unwrap();
    let done = s.e.sink.wait_for(events::VERIFY_FINISHED, |_| true);
    assert_eq!(done["status"], "failed", "{done}");
    assert_eq!(done["confirmed"], 0);
    s.wait_idle();
    assert!(s.e.svc.card_list().is_empty());
    assert_eq!(
        s.e.svc
            .preview_clear(Some(&s.key), "delete", false)
            .unwrap()
            .reason_code,
        Some(code::CARD_REMOVED)
    );
}

/// 没跑完的拷贝让整张卡不能用删除模式，即使之前已经核实过；格式化不看拷贝结果。
#[test]
fn an_unfinished_copy_blocks_clearing_even_after_verification() {
    let s = Setup::new(true);
    s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    s.verify();
    assert!(s.preview("delete", false).allowed);
    // 让拷贝中途出内部错误：任务开始了但没跑完。
    let faults = FaultInjection::default();
    *faults.panic_on.lock().unwrap() = Some("DCIM/111D7200/_DSC0002.JPG".into());
    *lock(&s.e.svc.faults) = Some(Arc::new(faults));
    s.e.svc
        .start_copy(&s.key, "Again", "2026-11-27", false, None)
        .unwrap();
    let f = s.e.finished();
    assert_eq!(f["completed"], false, "{f}");
    s.wait_idle();
    let p = s.preview("delete", false);
    assert_eq!(p.reason_code, Some(code::COPY_INCOMPLETE), "{p:?}");
    assert_eq!(s.unbacked(), 0, "核实过的备份仍然算数");
    s.verify();
    assert!(!s.preview("delete", false).allowed);
    assert_eq!(
        s.e.svc.start_clear("delete", true).unwrap_err().code,
        code::NOTHING_COPIED
    );
    // 重新拷贝并全部通过后解除。
    *lock(&s.e.svc.faults) = None;
    lock(&s.e.sink.0).retain(|(name, _)| name != events::IMPORT_FINISHED);
    s.e.svc
        .start_copy(&s.key, "Again", "2026-11-27", true, None)
        .unwrap();
    assert_eq!(s.e.finished()["report"]["all_verified"], true);
    s.wait_idle();
    s.verify();
    assert!(s.preview("delete", false).allowed);
}

/// R7.2（用户决定）：没有备份的素材只提示。不勾选不执行；勾选但没带回数量、数量对不上都
/// 不执行；勾选并带回看到的数量后执行。
#[test]
fn unbacked_files_can_be_formatted_only_after_confirmation() {
    let s = Setup::new(false);
    s.classes("全新", |d| count(d, "new") == FILES);
    let before = contents(&s.card);
    let p = s.preview("format", false);
    assert!(p.allowed && p.reason.is_none(), "{p:?}");
    let b = p.breakdown.as_ref().unwrap();
    assert_eq!((b.clear.files, b.unbacked.files), (0, FILES));
    assert_eq!(
        b.unbacked.bytes,
        b.kept.iter().map(|k| k.bytes).sum::<u64>()
    );
    // 删除模式照旧：没有确认过备份的一个都不删。
    assert_eq!(
        s.preview("delete", false).reason_code,
        Some(code::NOTHING_COPIED)
    );

    // 没勾选。
    assert_eq!(
        s.start_clear("format", expectation(&p)).unwrap_err().code,
        code::UNBACKED_ACK_REQUIRED
    );
    // 勾了别的确认项（本地磁盘）不能代替。
    assert_eq!(
        s.e.svc
            .start_card_clear(
                Some(&s.key),
                "format",
                false,
                true,
                false,
                Some(expectation(&p))
            )
            .unwrap_err()
            .code,
        code::UNBACKED_ACK_REQUIRED
    );
    // 勾了但没说看到的是多少。
    assert_eq!(
        s.e.svc
            .start_card_clear(Some(&s.key), "format", false, true, true, None)
            .unwrap_err()
            .code,
        code::UNBACKED_ACK_REQUIRED
    );
    // 确认之后卡上多了一张：数量变了，要重新确认。
    let extra = s.card.join("DCIM/111D7200/_DSC9999.JPG");
    std::fs::write(&extra, b"one more").unwrap();
    assert_eq!(
        s.format_acknowledged(expectation(&p)).unwrap_err().code,
        code::CHANGED_SINCE_PREVIEW
    );
    assert!(!s.e.svc.job_running());
    assert!(s.e.platform.formatted.lock().unwrap().is_empty());
    assert_eq!(contents(&s.card).len(), before.len() + 1);

    // 重新查看、勾选后执行。
    assert_eq!(s.unbacked(), FILES + 1);
    let p = s.preview("format", false);
    s.format_acknowledged(expectation(&p)).unwrap();
    assert_eq!(s.e.clear_finished()["ok"], true);
    assert_eq!(s.e.platform.formatted.lock().unwrap().len(), 1);
}

/// 会格式化错对象或做不到的情况：勾选了也不执行。
#[test]
fn hard_blocks_are_not_released_by_the_confirmation() {
    type Tweak = fn(&mut cardcopy_platform::VolumeInfo);
    let s = Setup::new(false);
    s.classes("全新", |d| count(d, "new") == FILES);
    let expected = || expectation(&s.preview("format", false));
    let good = expected();
    let cases: [(&str, Tweak, Tweak); 5] = [
        (
            code::SYSTEM_DISK,
            |v| v.is_system = true,
            |v| v.is_system = false,
        ),
        (
            code::PAGEFILE,
            |v| v.has_pagefile = true,
            |v| v.has_pagefile = false,
        ),
        (
            code::DRIVE_KIND,
            |v| v.kind = cardcopy_platform::DriveKind::Remote,
            |v| v.kind = cardcopy_platform::DriveKind::Removable,
        ),
        (
            code::LOCAL_DISK_UNREGISTERED,
            |v| {
                v.kind = cardcopy_platform::DriveKind::Fixed;
                v.bus = cardcopy_platform::BusType::Usb;
            },
            |v| v.kind = cardcopy_platform::DriveKind::Removable,
        ),
        (code::DIFFERENT_CARD, |v| v.serial ^= 1, |v| v.serial ^= 1),
    ];
    // 不经过轮询直接查 core 的护栏（轮询发现身份变了会先换成一次新插卡）。
    let card = lock(&s.e.svc.cards).find(&s.key).unwrap().card.clone();
    let card = s.e.svc.basis_of(&card);
    let cfg = lock(&s.e.svc.config).clone();
    for (want, broken, restored) in cases {
        s.e.tweak_volume(&s.card, broken);
        let err = cardcopy_core::clear::evaluate(
            &cardcopy_core::clear::ClearRequest {
                basis: &card,
                hints: &Default::default(),
                current_rules: None,
                mode: cardcopy_core::clear::ClearMode::QuickFormat,
                include_culled: false,
            },
            s.e.platform.as_ref(),
            &cfg,
        )
        .unwrap_err();
        assert_eq!(err.code(), want);
        // 服务层：勾选了、数量也对，照样拒绝。
        assert!(s.format_acknowledged(good).is_err(), "{want}");
        s.e.tweak_volume(&s.card, restored);
    }
    // 卡已拔出。
    s.e.platform.remove(&s.card);
    assert_eq!(
        s.format_acknowledged(good).unwrap_err().code,
        code::CARD_REMOVED
    );
    assert!(!s.e.svc.job_running());
    assert!(s.e.platform.formatted.lock().unwrap().is_empty());
}

/// 当前存储位置就在这张卡上：格式化会连备份一起清掉，勾选了也不行。
#[test]
fn a_card_that_holds_the_storage_root_cannot_be_formatted() {
    let s = Setup::new(false);
    s.classes("全新", |d| count(d, "new") == FILES);
    let p = s.preview("format", false);
    // 存储根目录所在的卷后来发现是放在这张卡里的虚拟磁盘。
    s.e.platform
        .insert(MockPlatform::fixed(&s.root, "VHD", 0x0000_0777));
    s.e.platform.set_hosted_on(&s.root, vec![s.card.clone()]);
    s.e.set_root();
    assert_eq!(
        s.preview("format", false).reason_code,
        Some(code::DEST_ON_CARD)
    );
    assert_eq!(
        s.format_acknowledged(expectation(&p)).unwrap_err().code,
        code::DEST_ON_CARD
    );
    assert!(s.e.platform.formatted.lock().unwrap().is_empty());
}

/// 核实正在进行时可以看格式化的数量，但不能执行；勾选也不放行。
#[test]
fn a_running_job_blocks_the_format_even_when_confirmed() {
    let s = Setup::new(true);
    s.classes("疑似", |d| count(d, "suspect_unverified") == FILES);
    let expected = expectation(&s.preview("format", false));
    let svc = Arc::downgrade(&s.e.svc);
    let seen = Arc::new(Mutex::new(None));
    let out = Arc::clone(&seen);
    let key = s.key.clone();
    *s.e.platform.on_verify_read.lock().unwrap() = Some(Box::new(move |n| {
        if n == 3 {
            let svc = svc.upgrade().unwrap();
            let r = svc.start_card_clear(Some(&key), "format", false, true, true, Some(expected));
            *out.lock().unwrap() = Some(r.unwrap_err().code);
        }
    }));
    s.verify();
    assert_eq!(*seen.lock().unwrap(), Some("clear.busy"));
    assert!(s.e.platform.formatted.lock().unwrap().is_empty());
}
