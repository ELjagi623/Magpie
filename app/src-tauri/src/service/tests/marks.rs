//! 服务层：打标（第二轮 P9）。全部在临时目录和模拟平台上进行，只写测试自己造的文件。

use super::*;
use crate::dto::cull::CullFolderDto;
use crate::dto::marks::{MarkAckDto, MarkItemInput};
use cardcopy_core::config::ConfigStore;
use cardcopy_core::fixture::media::{ExifSpec, VideoSpec, jpeg, raf, video};
use cardcopy_core::tagging::{Fault, code};
use cardcopy_platform::identity::real_path;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static REQUEST: AtomicU64 = AtomicU64::new(1);
const WAIT: Duration = Duration::from_secs(60);
const SERIAL: u32 = 0x5D50_0090;

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn photo(minute: u32) -> ExifSpec {
    ExifSpec::fuji(&format!("2026:11:27 10:{minute:02}:00"))
}

/// `shoot/`：两张 JPG、一个 RAF、一个 DNG、一段视频。
fn fill(dir: &Path) {
    write(&dir.join("A.JPG"), &jpeg(&photo(1)));
    write(&dir.join("B.JPG"), &jpeg(&photo(2)));
    write(&dir.join("R.RAF"), &raf(&photo(3)));
    write(&dir.join("D.DNG"), b"II*\0 pretend DNG");
    write(
        &dir.join("V.MOV"),
        &video(&VideoSpec {
            created_unix: 1_795_000_000,
            make: Some("FUJIFILM"),
            model: Some("X-Pro3"),
            moov_at_end: false,
            data_bytes: 4096,
        }),
    );
}

struct Setup {
    e: Env,
    dir: PathBuf,
    folder: CullFolderDto,
}

impl Setup {
    fn new() -> Setup {
        let e = env();
        let root = real_path(&e.set_root()).unwrap();
        e.svc.set_default_root(root.to_str().unwrap()).unwrap();
        let dir = root.join("shoot");
        fill(&dir);
        let folder = open(&e, "shoot");
        Setup { e, dir, folder }
    }

    fn id(&self, name: &str) -> u64 {
        self.folder
            .entries
            .iter()
            .find(|x| x.name == name)
            .unwrap_or_else(|| panic!("没有 {name}"))
            .id
    }

    fn item(&self, name: &str, rating: Option<i8>, label: Option<&str>) -> MarkItemInput {
        MarkItemInput {
            id: self.id(name),
            rating,
            label: label.map(str::to_string),
        }
    }

    fn send(&self, items: &[MarkItemInput]) -> MarkAckDto {
        self.e.svc.set_marks(self.folder.generation, items).unwrap()
    }

    fn rate(&self, names: &[&str], stars: i8) -> MarkAckDto {
        let items: Vec<_> = names
            .iter()
            .map(|n| self.item(n, Some(stars), None))
            .collect();
        let ack = self.send(&items);
        self.idle();
        ack
    }

    fn idle(&self) {
        assert!(self.e.svc.wait_marks_idle(WAIT), "打标队列没有走完");
    }

    /// 某次操作的全部结果事件。
    fn statuses(&self, op: u64, action: &str) -> Vec<Value> {
        self.e
            .sink
            .events(events::MARK_STATUS)
            .into_iter()
            .filter(|v| v["op"] == op && v["action"] == action)
            .collect()
    }

    /// 文件里（JPG 内嵌，RAW 的 sidecar）写着的评级原文。
    fn written(&self, name: &str) -> Option<String> {
        let path = self.dir.join(name);
        if name.ends_with(".JPG") {
            cardcopy_core::xmp::jpeg::read_raw(&std::fs::read(path).unwrap())
                .unwrap()
                .rating
        } else {
            let text = std::fs::read_to_string(path.with_extension("xmp")).ok()?;
            cardcopy_core::xmp::read_raw(&text).unwrap().rating
        }
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.join(name)).unwrap()
    }
}

fn open(e: &Env, path: &str) -> CullFolderDto {
    let request = REQUEST.fetch_add(1, Ordering::SeqCst);
    e.svc.open_folder(path, true, request).unwrap()
}

/// 事件和失败原因对得上：状态是失败、带原因代码和说明、显示值是文件里真正的值。
fn assert_failed(status: &Value, expected: &[&str], shown_rating: Option<u8>) {
    assert_eq!(status["status"], "failed", "{status}");
    let got = status["code"].as_str().unwrap();
    assert!(expected.contains(&got), "{got} 不在 {expected:?} 里");
    assert!(!status["message"].as_str().unwrap().is_empty());
    match &status["marks"] {
        Value::Null => {}
        marks => assert_eq!(marks["rating"], serde_json::json!(shown_rating), "{status}"),
    }
}

#[test]
fn marks_are_saved_in_order_and_keep_the_file_ids() {
    let s = Setup::new();
    let ack = s.send(&[
        s.item("A.JPG", Some(3), None),
        s.item("R.RAF", Some(3), None),
    ]);
    assert_eq!(ack.accepted, ["A.JPG", "R.RAF"]);
    let second = s.send(&[s.item("A.JPG", None, Some("Red"))]);
    s.idle();
    for status in s.statuses(ack.op.unwrap(), "apply") {
        assert_eq!(status["status"], "saved", "{status}");
        assert_eq!(status["marks"]["rating"], 3);
    }
    let last = &s.statuses(second.op.unwrap(), "apply")[0];
    assert_eq!(last["marks"]["label_color"], "red");
    assert_eq!(last["remaining"], 0);
    assert_eq!(s.written("A.JPG").as_deref(), Some("3"));
    assert_eq!(s.written("R.RAF").as_deref(), Some("3"));

    // 自己改写过的照片沿用原来的号（缩略图和全屏不跟着换），监视线程也不会再报一遍。
    thread::sleep(Duration::from_millis(1500));
    for event in s.e.sink.events(events::CULL_LISTING) {
        for key in ["added", "updated"] {
            for entry in event[key].as_array().unwrap() {
                let name = entry["name"].as_str().unwrap();
                assert_eq!(entry["id"], s.id(name), "{name} 换了号：{event}");
            }
        }
        assert!(event["removed"].as_array().unwrap().is_empty(), "{event}");
    }
    // 重新打开读到的就是写进去的。
    let again = open(&s.e, "shoot");
    let deadline = Instant::now() + WAIT;
    loop {
        s.e.svc.close_folder();
        let now = open(&s.e, "shoot");
        let a = now.entries.iter().find(|x| x.name == "A.JPG").unwrap();
        if a.rating == Some(3) {
            assert_eq!(a.label.as_deref(), Some("Red"));
            break;
        }
        assert!(Instant::now() < deadline, "{again:?}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn marks_undo_and_redo_restore_what_the_files_said() {
    let s = Setup::new();
    s.rate(&["A.JPG"], 2);
    let batch = s.rate(&["A.JPG", "B.JPG", "R.RAF"], 5);
    assert_eq!(s.written("B.JPG").as_deref(), Some("5"));

    let undone = s.e.svc.undo_marks();
    s.idle();
    assert_eq!(undone.op, batch.op);
    assert_eq!(undone.accepted.len(), 3);
    assert_eq!(s.written("A.JPG").as_deref(), Some("2"), "回到前一个值");
    assert_eq!(s.written("B.JPG"), None, "原来没写过评级");
    assert_eq!(s.written("R.RAF"), None);
    for status in s.statuses(batch.op.unwrap(), "undo") {
        assert_eq!(status["status"], "saved", "{status}");
    }

    s.e.svc.redo_marks();
    s.idle();
    for name in ["A.JPG", "B.JPG", "R.RAF"] {
        assert_eq!(s.written(name).as_deref(), Some("5"), "{name}");
    }

    // 撤销两步回到最初。
    s.e.svc.undo_marks();
    s.e.svc.undo_marks();
    s.idle();
    assert_eq!(s.written("A.JPG"), None);
    assert_eq!(
        s.e.svc.undo_marks(),
        MarkAckDto::default(),
        "没有可撤销的了"
    );
    // 撤销之后做了新操作，就不能再重做。
    s.rate(&["B.JPG"], 1);
    assert_eq!(s.e.svc.redo_marks(), MarkAckDto::default());

    // 一个字节没改的操作不占撤销步。
    let before = s.bytes("B.JPG");
    let noop = s.rate(&["B.JPG"], 1);
    assert_eq!(s.statuses(noop.op.unwrap(), "apply")[0]["status"], "saved");
    assert!(s.bytes("B.JPG") == before);
    s.e.svc.undo_marks();
    s.idle();
    assert_eq!(s.written("B.JPG"), None, "撤销的是上一次真正改过的操作");

    // 按得很快：撤销排在还没写完的操作后面。
    s.send(&[s.item("A.JPG", Some(4), None)]);
    s.e.svc.undo_marks();
    s.idle();
    assert_eq!(s.written("A.JPG"), None);
}

#[test]
fn marks_write_failures_are_reported_and_never_look_saved() {
    let s = Setup::new();
    s.rate(&["A.JPG"], 2);
    let original = s.bytes("A.JPG");
    let fails = |expected: &[&str], what: &str| {
        let ack = s.rate(&["A.JPG"], 5);
        let statuses = s.statuses(ack.op.unwrap(), "apply");
        assert_eq!(statuses.len(), 1, "{what}");
        assert_failed(&statuses[0], expected, Some(2));
        assert!(s.bytes("A.JPG") == original, "{what}：原文件变了");
        assert!(
            !s.e.sink
                .events(events::MARK_STATUS)
                .iter()
                .any(|v| v["op"] == ack.op.unwrap() && v["status"] == "saved"),
            "{what}"
        );
    };
    let path = s.dir.join("A.JPG");

    // 只读文件。
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions.clone()).unwrap();
    fails(&[code::READONLY], "只读");
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();

    // 磁盘满。
    s.e.svc.set_mark_fault(Some(Fault::DiskFull));
    fails(&[code::DISK_FULL], "磁盘满");
    s.e.svc.set_mark_fault(None);

    // 复核不通过。
    s.e.svc.set_mark_fault(Some(Fault::VerifyFails));
    fails(&[code::VERIFY_FAILED], "复核失败");
    s.e.svc.set_mark_fault(None);

    // 被别的程序独占。
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let ack = s.rate(&["A.JPG"], 5);
        assert_failed(
            &s.statuses(ack.op.unwrap(), "apply")[0],
            &[code::IN_USE, code::ACCESS_DENIED],
            Some(2),
        );
        drop(held);
        assert!(s.bytes("A.JPG") == original);
    }

    // 失败的操作没有可撤销的：撤销动的是之前成功的那次。
    s.e.svc.undo_marks();
    s.idle();
    assert_eq!(s.written("A.JPG"), None);
    assert_eq!(s.e.svc.undo_marks(), MarkAckDto::default());

    // 目录在动手前一刻被移走（等于盘断开）。
    let moved = s.dir.with_file_name("moved away");
    let done = Arc::new(AtomicBool::new(false));
    let (from, to, once) = (s.dir.clone(), moved.clone(), Arc::clone(&done));
    s.e.svc.set_before_write(Some(Arc::new(move |_: &Path| {
        if !once.swap(true, Ordering::SeqCst) {
            // 监视线程占着目录时改名可能要等一下。
            let deadline = Instant::now() + Duration::from_secs(10);
            while std::fs::rename(&from, &to).is_err() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(20));
            }
        }
    })));
    let ack = s.rate(&["B.JPG"], 5);
    let status = &s.statuses(ack.op.unwrap(), "apply")[0];
    assert_failed(status, &[code::GONE], None);
    assert_eq!(status["marks"], Value::Null, "读不到就不猜现在的值");
    assert_eq!(
        cardcopy_core::xmp::jpeg::read_raw(&std::fs::read(moved.join("B.JPG")).unwrap())
            .unwrap()
            .rating,
        None
    );
}

#[test]
fn marks_write_lock_covers_job_folders_and_cards() {
    let s = Setup::new();
    let original = s.bytes("A.JPG");
    // 正在拷贝 / 核实的目标文件夹。
    {
        let _claim = s.e.svc.claim_job(JobKind::Copy).unwrap();
        s.e.svc.protect_folders(vec![s.dir.clone()]);
        let ack = s.send(&[
            s.item("A.JPG", Some(3), None),
            s.item("R.RAF", Some(3), None),
            s.item("V.MOV", Some(3), None),
        ]);
        assert_eq!(ack.op, None);
        assert_eq!(ack.skipped.len(), 3);
        assert!(ack.skipped.iter().all(|x| x.code == "writelock.job"));
        assert!(!ack.skipped[0].message.is_empty());
    }
    // 排队之后、动手之前任务才开始：同样拒绝。
    let svc = Arc::clone(&s.e.svc);
    let dir = s.dir.clone();
    let claim = Arc::new(Mutex::new(None));
    let keep = Arc::clone(&claim);
    s.e.svc.set_before_write(Some(Arc::new(move |_: &Path| {
        let mut slot = lock(&keep);
        if slot.is_none() {
            *slot = Some(svc.claim_job(JobKind::Verify).unwrap());
            svc.protect_folders(vec![dir.clone()]);
        }
    })));
    let ack = s.rate(&["A.JPG"], 3);
    assert_failed(
        &s.statuses(ack.op.unwrap(), "apply")[0],
        &["writelock.job"],
        None,
    );
    s.e.svc.set_before_write(None);
    lock(&claim).take();
    assert!(s.bytes("A.JPG") == original);
    assert!(!s.dir.join("R.xmp").exists());

    // 素材卡上的文件。
    let card = s.e.tmp.path().join("sd");
    fill(&card.join("DCIM").join("100TEST"));
    s.e.platform
        .insert(MockPlatform::removable(&card, "SD", SERIAL));
    s.e.svc.poll_cards();
    assert_eq!(s.e.svc.card_list().len(), 1);
    let before = contents(&card);
    s.e.svc.set_cull_root(card.to_str().unwrap()).unwrap();
    let folder = open(&s.e, "DCIM/100TEST");
    assert!(folder.on_card);
    let items: Vec<MarkItemInput> = folder
        .entries
        .iter()
        .map(|x| MarkItemInput {
            id: x.id,
            rating: Some(4),
            label: None,
        })
        .collect();
    assert_eq!(items.len(), 5);
    let ack = s.e.svc.set_marks(folder.generation, &items).unwrap();
    assert_eq!(ack.op, None);
    assert_eq!(ack.skipped.len(), 5);
    assert!(ack.skipped.iter().all(|x| x.code == "writelock.card"));
    s.idle();
    assert_eq!(contents(&card), before, "卡上的内容变了");
}

#[test]
fn marks_dng_needs_consent_first() {
    let s = Setup::new();
    assert_eq!(s.e.svc.get_settings().dng_sidecar, "ask");
    let both = [
        s.item("D.DNG", Some(3), None),
        s.item("A.JPG", Some(3), None),
    ];
    let jpg = s.bytes("A.JPG");
    // 还没回答过：整批什么都不写。
    let ack = s.send(&both);
    assert!(ack.needs_dng_consent);
    assert_eq!((ack.op, ack.dng_count), (None, 1));
    s.idle();
    assert!(!s.dir.join("D.xmp").exists());
    assert!(s.bytes("A.JPG") == jpg);
    assert_eq!(s.e.svc.get_settings().dng_sidecar, "ask", "没回答就不记");

    // 拒绝：DNG 不写并说明，其它照写；以后不再问。
    s.e.svc.set_dng_choice("deny").unwrap();
    let ack = s.send(&both);
    s.idle();
    assert!(!ack.needs_dng_consent);
    assert_eq!(ack.accepted, ["A.JPG"]);
    assert_eq!(ack.skipped[0].code, "mark.error.dng_declined");
    assert!(ack.skipped[0].message.contains("DNG"));
    assert!(!s.dir.join("D.xmp").exists());

    // 在设置里改成允许。
    let mut input = settings_input(&s.e);
    input.dng_sidecar = Some("allow".into());
    assert_eq!(s.e.svc.save_settings(input).unwrap().dng_sidecar, "allow");
    let dng = s.bytes("D.DNG");
    let ack = s.rate(&["D.DNG"], 4);
    assert_eq!(s.statuses(ack.op.unwrap(), "apply")[0]["status"], "saved");
    assert_eq!(s.written("D.DNG").as_deref(), Some("4"));
    assert!(s.bytes("D.DNG") == dng);

    // 之后又改成不允许：撤销也不写 DNG 的 sidecar，并说明。
    s.e.svc.set_dng_choice("deny").unwrap();
    s.e.svc.undo_marks();
    s.idle();
    assert_failed(
        &s.statuses(ack.op.unwrap(), "undo")[0],
        &["mark.error.dng_declined"],
        Some(4),
    );
    assert_eq!(s.written("D.DNG").as_deref(), Some("4"));
    assert!(s.e.svc.set_dng_choice("maybe").is_err());
}

#[test]
fn marks_dng_choice_is_remembered_across_restarts() {
    let s = Setup::new();
    s.e.svc.set_dng_choice("allow").unwrap();
    let paths = AppPaths::in_dir(s.e.tmp.path().join("home"));
    let (config, _) = ConfigStore::new(&paths.config_file).load().unwrap();
    assert_eq!(config.dng_sidecar, Some(true));
}

#[test]
fn marks_on_video_stay_in_our_records() {
    let s = Setup::new();
    let original = s.bytes("V.MOV");
    let files = std::fs::read_dir(&s.dir).unwrap().count();
    let ack = s.send(&[s.item("V.MOV", Some(5), Some("Green"))]);
    s.idle();
    let status = &s.statuses(ack.op.unwrap(), "apply")[0];
    assert_eq!(status["status"], "saved", "{status}");
    assert_eq!(status["marks"]["rating"], 5);
    assert!(s.bytes("V.MOV") == original);
    assert_eq!(std::fs::read_dir(&s.dir).unwrap().count(), files);
    // 重新打开（读缓存也好、重读文件也好）仍然显示。
    s.e.svc.close_folder();
    let deadline = Instant::now() + WAIT;
    loop {
        let folder = open(&s.e, "shoot");
        let v = folder.entries.iter().find(|x| x.name == "V.MOV").unwrap();
        if v.info_ready {
            assert_eq!((v.rating, v.label_color), (Some(5), Some("green")));
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn marks_only_accept_files_of_the_open_folder_and_known_values() {
    let s = Setup::new();
    assert!(
        s.e.svc
            .set_marks(s.folder.generation + 1, &[s.item("A.JPG", Some(1), None)])
            .is_err()
    );
    let ack = s.send(&[MarkItemInput {
        id: 123,
        rating: Some(1),
        label: None,
    }]);
    assert_eq!(ack, MarkAckDto::default());
    for (rating, label) in [(Some(6), None), (None, Some("Orange")), (None, None)] {
        let ack = s.send(&[s.item("A.JPG", rating, label)]);
        assert_eq!(ack.op, None);
        assert_eq!(ack.skipped[0].code, "mark.error.bad_request");
    }
}

#[test]
fn marks_leftovers_are_cleaned_on_open_and_at_startup() {
    let s = Setup::new();
    s.e.svc.set_mark_fault(Some(Fault::CrashBeforeReplace));
    s.rate(&["A.JPG"], 3);
    s.e.svc.set_mark_fault(None);
    let temp = s.dir.join(".A.JPG.cardcopy-tmp");
    assert!(temp.is_file());
    // 残留文件不出现在列表里。
    let folder = open(&s.e, "shoot");
    assert!(folder.entries.iter().all(|e| !e.name.contains("cardcopy")));
    // 打开文件夹时清掉。
    let deadline = Instant::now() + Duration::from_secs(10);
    while temp.exists() {
        assert!(Instant::now() < deadline, "打开文件夹没有清理残留");
        thread::sleep(Duration::from_millis(20));
    }

    // 启动时按记下的清单清理（不用打开那个文件夹）。
    s.e.svc.close_folder();
    s.e.svc
        .open_folder("", false, REQUEST.fetch_add(1, Ordering::SeqCst))
        .unwrap();
    let other = s.dir.join(".B.JPG.cardcopy-tmp");
    std::fs::write(&other, b"half").unwrap();
    let pending = s.e.tmp.path().join("home/data/state/mark-pending");
    std::fs::create_dir_all(&pending).unwrap();
    std::fs::write(pending.join("x.txt"), s.dir.join("B.JPG").to_str().unwrap()).unwrap();
    s.e.svc.recover_pending_marks();
    assert!(!other.exists());
}

/// R3.9 在应用层接得上：打标后备份对比仍是「已备份」，完整核实能确认打过标的那份。
#[test]
fn marks_keep_the_card_backed_up_and_verifiable() {
    use cardcopy_core::fixture::media::make_two_projects_card;
    let e = env();
    e.svc.start_library();
    let root = real_path(&e.set_root()).unwrap();
    e.svc.set_default_root(root.to_str().unwrap()).unwrap();
    let card = e.tmp.path().join("sd");
    make_two_projects_card(&card, 4096).unwrap();
    e.platform
        .insert(MockPlatform::removable(&card, "SD", SERIAL));
    e.svc.poll_cards();
    let key = e.svc.card_list()[0].key.clone();
    e.svc.analyze_card(&key, false).unwrap();
    let wait = |what: &str, backed_up: usize| {
        let deadline = Instant::now() + WAIT;
        loop {
            let dto = e.svc.get_classification(&key);
            let n = dto.categories.iter().find(|c| c.code == "backed_up");
            if dto.status == "ready"
                && !dto.refreshing
                && dto.complete
                && n.is_some_and(|c| c.files == backed_up)
            {
                return;
            }
            assert!(Instant::now() < deadline, "等不到 {what}：{dto:?}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    wait("首次对比", 0);
    let deadline = Instant::now() + WAIT;
    while let Err(why) = e.svc.start_copy(&key, "trip", "2026-11-27", false, None) {
        assert!(Instant::now() < deadline, "{why}");
        thread::sleep(Duration::from_millis(20));
    }
    e.finished();
    wait("拷完", 21);

    let folder = open(&e, "");
    let items: Vec<MarkItemInput> = folder
        .entries
        .iter()
        .filter(|x| x.kind == "jpeg" || x.kind == "raw")
        // 夹具里这张是只有头尾标记的空壳：打不了（下面单独确认会被拒绝）。
        .filter(|x| x.name != "DSCF0100.JPG")
        .map(|x| MarkItemInput {
            id: x.id,
            rating: Some(3),
            label: None,
        })
        .collect();
    assert!(items.len() >= 10);
    let ack = e.svc.set_marks(folder.generation, &items).unwrap();
    assert_eq!(ack.accepted.len(), items.len(), "{:?}", ack.skipped);
    assert!(e.svc.wait_marks_idle(WAIT));
    for status in e.sink.events(events::MARK_STATUS) {
        assert_eq!(status["status"], "saved", "{status}");
    }
    wait("打标以后仍是已备份", 21);
    let hollow = folder
        .entries
        .iter()
        .find(|x| x.name == "DSCF0100.JPG")
        .unwrap();
    let bad = e
        .svc
        .set_marks(
            folder.generation,
            &[MarkItemInput {
                id: hollow.id,
                rating: Some(1),
                label: None,
            }],
        )
        .unwrap();
    assert!(e.svc.wait_marks_idle(WAIT));
    let status = e
        .sink
        .events(events::MARK_STATUS)
        .into_iter()
        .find(|v| v["op"] == bad.op.unwrap())
        .unwrap();
    assert!(
        status["code"]
            .as_str()
            .unwrap()
            .starts_with("mark.refused."),
        "{status}"
    );

    // 拷贝时的确认对改写过的 JPG 失效了：要重新核实，核实后整卡都有备份。
    let preview = e.svc.preview_clear(Some(&key), "format", false).unwrap();
    assert!(preview.breakdown.unwrap().unbacked.files > 0);
    e.svc.start_verify(&key, false).unwrap();
    let done = e.sink.wait_for(events::VERIFY_FINISHED, |_| true);
    assert_eq!(done["status"], "done", "{done}");
    assert!(done["failed"].as_array().unwrap().is_empty(), "{done}");
    assert!(done["confirmed"].as_u64().unwrap() > 0);
    let deadline = Instant::now() + WAIT;
    loop {
        let preview = e.svc.preview_clear(Some(&key), "format", false).unwrap();
        if preview.breakdown.as_ref().unwrap().unbacked.files == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "{preview:?}");
        thread::sleep(Duration::from_millis(20));
    }
}
