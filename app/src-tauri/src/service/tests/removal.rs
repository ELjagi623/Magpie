//! 服务层：删除废片与标记同步（第二轮 P10）。全部在临时目录和**模拟回收站**上进行。

use super::*;
use crate::dto::cull::CullFolderDto;
use crate::dto::library::ClassificationDto;
use crate::dto::marks::MarkItemInput;
use crate::dto::removal::{DeleteExpectation, DeletePreviewDto};
use crate::dto::sync::SyncRequestInput;
use cardcopy_core::fixture::media::{
    ExifSpec, VideoSpec, jpeg, make_two_projects_card, raf, video,
};
use cardcopy_platform::identity::real_path;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static REQUEST: AtomicU64 = AtomicU64::new(1000);
const WAIT: Duration = Duration::from_secs(60);

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn photo(minute: u32) -> ExifSpec {
    ExifSpec::fuji(&format!("2026:11:27 10:{minute:02}:00"))
}

/// `shoot/`：A 是 JPG + RAF + A.xmp 的一对；B 只有 JPG；C 只有 RAF + C.xmp；E 同名但
/// 拍摄时间差很远；一段视频、一个文本文件。
fn fill(dir: &Path) {
    write(&dir.join("A.JPG"), &jpeg(&photo(1)));
    write(&dir.join("A.RAF"), &raf(&photo(1)));
    write(&dir.join("A.xmp"), XMP.as_bytes());
    write(&dir.join("B.JPG"), &jpeg(&photo(2)));
    write(&dir.join("C.RAF"), &raf(&photo(3)));
    write(&dir.join("C.xmp"), XMP.as_bytes());
    write(&dir.join("E.JPG"), &jpeg(&photo(4)));
    write(&dir.join("E.RAF"), &raf(&photo(40)));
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
    write(&dir.join("note.txt"), b"not a photo");
}

const XMP: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
    <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
    <rdf:Description rdf:about=\"\" xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\" \
    crs:Exposure2012=\"+0.50\"/>\n </rdf:RDF>\n</x:xmpmeta>\n";

struct Setup {
    e: Env,
    dir: PathBuf,
    folder: CullFolderDto,
}

fn open(e: &Env, path: &str) -> CullFolderDto {
    let request = REQUEST.fetch_add(1, Ordering::SeqCst);
    e.svc.open_folder(path, true, request).unwrap()
}

impl Setup {
    fn new() -> Setup {
        let e = env();
        let bin = e.tmp.path().join("bin");
        e.platform.set_recycle(|r| r.dir = Some(bin));
        let root = real_path(&e.set_root()).unwrap();
        e.svc.set_default_root(root.to_str().unwrap()).unwrap();
        let dir = root.join("shoot");
        fill(&dir);
        let folder = open(&e, "shoot");
        let mut s = Setup { e, dir, folder };
        s.reopen();
        s
    }

    /// 等后台把拍摄信息读完，再重新打开一次（缓存里就有了）。
    fn reopen(&mut self) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.folder = open(&self.e, "shoot");
            if self.folder.complete && self.folder.entries.iter().all(|e| e.info_ready) {
                return;
            }
            assert!(Instant::now() < deadline, "拍摄信息没读完");
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn id(&self, name: &str) -> u64 {
        self.folder
            .entries
            .iter()
            .find(|x| x.name == name)
            .unwrap_or_else(|| panic!("没有 {name}"))
            .id
    }

    fn ids(&self, names: &[&str]) -> Vec<u64> {
        names.iter().map(|n| self.id(n)).collect()
    }

    fn preview(&self, names: &[&str], pairs: bool) -> DeletePreviewDto {
        self.e
            .svc
            .preview_delete(self.folder.generation, &self.ids(names), pairs)
    }

    fn exists(&self, name: &str) -> bool {
        self.dir.join(name).exists()
    }

    fn recycled(&self) -> usize {
        self.e.platform.recycled.lock().unwrap().len()
    }

    fn idle(&self) {
        assert!(self.e.svc.wait_marks_idle(WAIT), "打标队列没有走完");
    }

    fn rate(&self, name: &str, rating: i8) {
        let item = MarkItemInput {
            id: self.id(name),
            rating: Some(rating),
            label: None,
        };
        self.e
            .svc
            .set_marks(self.folder.generation, &[item])
            .unwrap();
        self.idle();
    }

    /// RAW 的 sidecar 里写着的评级原文。
    fn sidecar_rating(&self, name: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.dir.join(name)).ok()?;
        cardcopy_core::xmp::read_raw(&text).unwrap().rating
    }
}

fn expect(p: &DeletePreviewDto) -> DeleteExpectation {
    DeleteExpectation {
        files: p.files,
        sidecars: p.sidecars,
        bytes: p.bytes,
        token: p.token.clone(),
    }
}

fn listed(p: &DeletePreviewDto) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> =
        p.items.iter().map(|i| (i.name.clone(), i.role)).collect();
    out.sort();
    out
}

fn named(items: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
    items.iter().map(|(n, r)| (n.to_string(), *r)).collect()
}

/// P10-2 后半（R13.9）：真正的配对在网格数据里带配对标识；同名但不是一次拍摄的没有。
#[test]
fn r13_grid_pair_dto() {
    let s = Setup::new();
    let pair_of = |name: &str| {
        s.folder
            .entries
            .iter()
            .find(|e| e.name == name)
            .unwrap()
            .pair
            .clone()
    };
    assert_eq!(pair_of("A.JPG").as_deref(), Some("A.RAF"));
    assert_eq!(pair_of("A.RAF").as_deref(), Some("A.JPG"));
    for name in ["B.JPG", "C.RAF", "E.JPG", "E.RAF", "V.MOV"] {
        assert_eq!(pair_of(name), None, "{name}");
    }

    // 从没打开过的文件夹：拍摄信息在后台读，读完后列表事件带整张对照表。
    let fresh = s.dir.parent().unwrap().join("fresh");
    fill(&fresh);
    let dto = open(&s.e, "fresh");
    assert!(dto.entries.iter().all(|e| e.pair.is_none() || e.info_ready));
    if !dto.entries.iter().all(|e| e.info_ready) {
        let event = s.e.sink.wait_for(events::CULL_LISTING, |e| {
            e["generation"] == dto.generation && e["pairs"]["A.JPG"] == "A.RAF"
        });
        assert!(event["pairs"].get("E.JPG").is_none(), "{event}");
        assert_eq!(event["pairs"]["A.RAF"], "A.JPG");
    }
}

/// P10-7（R14.3–R14.5）：确认框的数量、大小、清单；配对默认关、显示多删几个；只删 JPEG
/// 时 RAW 和它的 .xmp 保留；删 RAW 时 .xmp 一起进回收站。
#[test]
fn r14_confirm_payload() {
    let s = Setup::new();
    let size = |name: &str| std::fs::metadata(s.dir.join(name)).unwrap().len();

    let off = s.preview(&["A.JPG", "B.JPG", "note.txt"], false);
    assert_eq!(off.refused, None);
    assert!(!off.include_pairs);
    assert_eq!(
        (off.files, off.sidecars, off.pair_extra, off.ignored),
        (2, 0, 1, 1)
    );
    assert_eq!(off.bytes, size("A.JPG") + size("B.JPG"));
    assert_eq!(
        listed(&off),
        named(&[("A.JPG", "selected"), ("B.JPG", "selected")])
    );
    assert!(off.items.iter().all(|i| i.id.is_some() && i.size > 0));

    let on = s.preview(&["A.JPG", "B.JPG"], true);
    assert_eq!((on.files, on.sidecars, on.pair_extra), (3, 1, 1));
    assert_eq!(
        on.bytes,
        ["A.JPG", "A.RAF", "A.xmp", "B.JPG"]
            .map(size)
            .iter()
            .sum::<u64>()
    );
    assert_eq!(
        listed(&on),
        named(&[
            ("A.JPG", "selected"),
            ("A.RAF", "pair"),
            ("A.xmp", "sidecar"),
            ("B.JPG", "selected"),
        ])
    );
    // 同名但不是一次拍摄的不算配对。
    assert_eq!(s.preview(&["E.JPG"], true).pair_extra, 0);

    // 确认框里的数量和现在要删的不一样：拒绝，一个都不删。
    let err =
        s.e.svc
            .delete_files(
                s.folder.generation,
                &s.ids(&["A.JPG", "B.JPG"]),
                true,
                expect(&off),
            )
            .unwrap_err();
    assert_eq!(err.code, "delete.refused.changed_since_preview");
    assert_eq!(s.recycled(), 0);

    // 只删 JPEG：RAW 和它的 .xmp 保留。
    let only = s.preview(&["A.JPG"], false);
    assert_eq!((only.files, only.sidecars, only.pair_extra), (1, 0, 1));
    let done =
        s.e.svc
            .delete_files(
                s.folder.generation,
                &s.ids(&["A.JPG"]),
                false,
                expect(&only),
            )
            .unwrap();
    assert_eq!((done.deleted, done.problems.len()), (1, 0), "{done:?}");
    assert_eq!(done.deleted_paths, ["A.JPG"]);
    assert!(!s.exists("A.JPG") && s.exists("A.RAF") && s.exists("A.xmp"));

    // 删 RAW：.xmp 一起进回收站。
    let raw = s.preview(&["C.RAF"], false);
    assert_eq!((raw.files, raw.sidecars), (1, 1));
    let done =
        s.e.svc
            .delete_files(s.folder.generation, &s.ids(&["C.RAF"]), false, expect(&raw))
            .unwrap();
    assert_eq!(
        (done.deleted, done.deleted_paths.as_slice()),
        (2, &["C.RAF".to_string()][..])
    );
    assert!(!s.exists("C.RAF") && !s.exists("C.xmp") && s.exists("A.xmp"));
    assert_eq!(s.recycled(), 3);
}

/// R8.4、R14.6：拷贝 / 核实中的目标、素材卡上的内容、回收站不可用、还有标记在写：
/// 一律拒绝，一个都不删。
#[test]
fn r14_delete_refusals_delete_nothing() {
    let s = Setup::new();
    let ids = s.ids(&["A.JPG", "B.JPG"]);
    let ok = s.preview(&["A.JPG", "B.JPG"], false);
    let attempt = |want: &str| {
        let p = s.preview(&["A.JPG", "B.JPG"], false);
        assert_eq!(p.refused.as_ref().map(|r| r.code), Some(want), "{p:?}");
        assert!(!p.refused.unwrap().message.is_empty());
        let err =
            s.e.svc
                .delete_files(s.folder.generation, &ids, false, expect(&ok))
                .unwrap_err();
        assert_eq!(err.code, want);
        assert!(s.exists("A.JPG") && s.exists("B.JPG"));
        assert_eq!(s.recycled(), 0);
    };
    {
        let _claim = s.e.svc.claim_job(JobKind::Copy).unwrap();
        s.e.svc.protect_folders(vec![s.dir.clone()]);
        attempt("writelock.job");
    }
    s.e.platform.set_recycle(|r| r.query_fails = true);
    attempt("delete.refused.bin_unavailable");
    s.e.platform.set_recycle(|r| r.query_fails = false);

    // 还有标记在写的时候。
    let svc = Arc::clone(&s.e.svc);
    let (generation, probe) = (s.folder.generation, ids.clone());
    let seen = Arc::new(Mutex::new(None));
    let keep = Arc::clone(&seen);
    s.e.svc.set_before_write(Some(Arc::new(move |_: &Path| {
        let p = svc.preview_delete(generation, &probe, false);
        *lock(&keep) = p.refused.map(|r| r.code);
    })));
    s.rate("B.JPG", 2);
    s.e.svc.set_before_write(None);
    assert_eq!(*lock(&seen), Some("delete.refused.marks_pending"));

    // 号对不上（文件夹换过了）。
    let stale =
        s.e.svc
            .preview_delete(s.folder.generation + 99, &ids, false);
    assert_eq!(
        stale.refused.map(|r| r.code),
        Some("delete.refused.folder_changed")
    );
}

/// P12 审查修复 L4：确认之后文件被换成同名、同大小、修改时间也改回去的另一个文件——
/// 数量和总字节都对得上，但逐个文件的身份对不上，整批拒绝，一个都不删。
#[test]
fn audit_l4_delete_compares_each_file_not_just_totals() {
    let s = Setup::new();
    let ids = s.ids(&["B.JPG"]);
    let p = s.preview(&["B.JPG"], false);
    assert!(p.refused.is_none() && !p.token.is_empty(), "{p:?}");

    // 确认框里的 token 不是这份清单的（例如界面传错或伪造）：拒绝。
    let mut forged = expect(&p);
    forged.token = "0".repeat(64);
    let err =
        s.e.svc
            .delete_files(s.folder.generation, &ids, false, forged)
            .unwrap_err();
    assert_eq!(err.code, "delete.refused.changed_since_preview");

    // 换成同样大小的另一张照片，再把修改时间改回去。
    let path = s.dir.join("B.JPG");
    let before = std::fs::read(&path).unwrap();
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut other = before.clone();
    *other.last_mut().unwrap() ^= 0xFF;
    let staged = s.e.tmp.path().join("export.tmp");
    std::fs::write(&staged, &other).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    std::fs::rename(&staged, &path).unwrap();
    let err =
        s.e.svc
            .delete_files(s.folder.generation, &ids, false, expect(&p))
            .unwrap_err();
    // 监视线程可能已经把它当新文件换了号（号对不上），否则是指纹对不上；都是整批拒绝。
    assert!(
        [
            "delete.refused.changed_since_preview",
            "delete.refused.folder_changed"
        ]
        .contains(&err.code),
        "{err:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), other);
    assert_eq!(s.recycled(), 0);
}

/// R14.6：素材卡上的文件不能删。
#[test]
fn r14_card_files_are_never_deleted() {
    let s = Setup::new();
    let card = s.e.tmp.path().join("sd");
    fill(&card.join("DCIM").join("100TEST"));
    s.e.platform
        .insert(MockPlatform::removable(&card, "SD", 0x5D50_00A0));
    s.e.svc.poll_cards();
    let before = contents(&card);
    s.e.svc.set_cull_root(card.to_str().unwrap()).unwrap();
    let mut folder = open(&s.e, "DCIM/100TEST");
    let deadline = Instant::now() + WAIT;
    while !folder.complete {
        assert!(Instant::now() < deadline);
        folder = open(&s.e, "DCIM/100TEST");
    }
    let ids: Vec<u64> = folder.entries.iter().map(|e| e.id).collect();
    let p = s.e.svc.preview_delete(folder.generation, &ids, true);
    assert_eq!(p.refused.map(|r| r.code), Some("writelock.card"));
    let err =
        s.e.svc
            .delete_files(
                folder.generation,
                &ids,
                true,
                expect(&DeletePreviewDto::default()),
            )
            .unwrap_err();
    assert!(
        ["writelock.card", "delete.refused.changed_since_preview"].contains(&err.code),
        "{err:?}"
    );
    assert_eq!(contents(&card), before);
    assert_eq!(s.recycled(), 0);
}

fn request(direction: &str, scope: &str, ids: Vec<u64>) -> SyncRequestInput {
    SyncRequestInput {
        direction: direction.into(),
        scope: scope.into(),
        ids,
        include_sub: true,
    }
}

/// R13：预览 → 执行（走打标队列）→ 一步撤销（不删新建的 sidecar）；冲突默认不覆盖；
/// 预览过时就拒绝；写保护。
#[test]
fn r13_sync_through_the_mark_queue() {
    let s = Setup::new();
    s.rate("A.JPG", 3);
    s.rate("B.JPG", 4);
    s.rate("E.JPG", 5);
    let raw_before = std::fs::read(s.dir.join("A.RAF")).unwrap();
    let folder = request("jpeg_to_raw", "folder", Vec::new());
    let p = s.e.svc.preview_sync(s.folder.generation, &folder).unwrap();
    assert_eq!(p.will_sync.len(), 1, "{p:?}");
    assert_eq!(p.will_sync[0].target, "A.RAF");
    assert_eq!(p.will_sync[0].source_marks.rating, Some(3));
    let mut why: Vec<(&str, &str)> = p
        .unpaired
        .iter()
        .map(|u| (u.path.as_str(), u.code))
        .collect();
    why.sort();
    assert_eq!(
        why,
        [
            ("B.JPG", "pair.none.no_partner"),
            ("E.JPG", "pair.none.time")
        ]
    );
    // 选中范围：只选 B 时没有可同步的。
    let selected = request("jpeg_to_raw", "selected", s.ids(&["B.JPG", "C.RAF"]));
    let q =
        s.e.svc
            .preview_sync(s.folder.generation, &selected)
            .unwrap();
    assert!(q.will_sync.is_empty() && q.unpaired.len() == 1, "{q:?}");
    // 筛选结果里没有 RAF（被藏起来了）也能找到配对。
    let filtered = request("jpeg_to_raw", "filtered", s.ids(&["A.JPG"]));
    let q =
        s.e.svc
            .preview_sync(s.folder.generation, &filtered)
            .unwrap();
    assert_eq!(q.will_sync.len(), 1);

    let ack =
        s.e.svc
            .apply_sync(s.folder.generation, &folder, &[], &p.token)
            .unwrap();
    assert_eq!(ack.accepted, ["A.RAF"]);
    s.idle();
    assert_eq!(s.sidecar_rating("A.xmp").as_deref(), Some("3"));
    assert!(
        std::fs::read_to_string(s.dir.join("A.xmp"))
            .unwrap()
            .contains("crs:Exposure2012=\"+0.50\"")
    );
    assert_eq!(std::fs::read(s.dir.join("A.RAF")).unwrap(), raw_before);
    assert!(s.sidecar_rating("E.xmp").is_none() && !s.exists("E.xmp"));

    // 一步撤销。
    s.e.svc.undo_marks();
    s.idle();
    assert_eq!(s.sidecar_rating("A.xmp"), None);
    assert!(s.exists("A.xmp"));

    // 冲突默认不覆盖。
    s.rate("A.RAF", 1);
    let p = s.e.svc.preview_sync(s.folder.generation, &folder).unwrap();
    assert_eq!((p.will_sync.len(), p.conflicts.len()), (0, 1));
    let ack =
        s.e.svc
            .apply_sync(s.folder.generation, &folder, &[], &p.token)
            .unwrap();
    assert_eq!(ack.op, None);
    assert_eq!(s.sidecar_rating("A.xmp").as_deref(), Some("1"));
    // 预览之后目标变了：拒绝。
    s.rate("A.RAF", 2);
    let err = s.e.svc.apply_sync(
        s.folder.generation,
        &folder,
        &["A.RAF".to_string()],
        &p.token,
    );
    assert!(err.is_err());
    assert_eq!(s.sidecar_rating("A.xmp").as_deref(), Some("2"));
    // 选了覆盖才改。
    let p = s.e.svc.preview_sync(s.folder.generation, &folder).unwrap();
    s.e.svc
        .apply_sync(
            s.folder.generation,
            &folder,
            &["A.RAF".to_string()],
            &p.token,
        )
        .unwrap();
    s.idle();
    assert_eq!(s.sidecar_rating("A.xmp").as_deref(), Some("3"));

    // 正在拷贝 / 核实的目标：预览里单列，执行不写。
    s.rate("A.RAF", 0);
    let _claim = s.e.svc.claim_job(JobKind::Copy).unwrap();
    s.e.svc.protect_folders(vec![s.dir.clone()]);
    let p = s.e.svc.preview_sync(s.folder.generation, &folder).unwrap();
    assert!(p.will_sync.is_empty() && p.conflicts.is_empty());
    assert_eq!(p.locked.len(), 1);
}

const CARD_FILES: usize = 21;

/// R3.10 和 P5 提醒：用软件拷完、在选片里删掉两张后，**不用做别的**分类就变成
/// 「选片中删除」。
#[test]
fn r3_deleting_reclassifies_right_away() {
    let e = env();
    e.svc.start_library();
    let bin = e.tmp.path().join("bin");
    e.platform.set_recycle(|r| r.dir = Some(bin));
    let root = real_path(&e.set_root()).unwrap();
    e.svc.set_default_root(root.to_str().unwrap()).unwrap();
    let card = e.tmp.path().join("two");
    make_two_projects_card(&card, 4096).unwrap();
    let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
    e.svc.analyze_card(&key, false).unwrap();
    let wait = |what: &str, ok: &dyn Fn(&ClassificationDto) -> bool| {
        let deadline = Instant::now() + WAIT;
        loop {
            let dto = e.svc.get_classification(&key);
            if dto.status == "ready" && !dto.refreshing && dto.complete && ok(&dto) {
                return dto;
            }
            assert!(Instant::now() < deadline, "等不到 {what}：{dto:?}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    let count = |d: &ClassificationDto, code: &str| {
        d.categories.iter().find(|c| c.code == code).unwrap().files
    };
    wait("首次分类", &|d| count(d, "new") == CARD_FILES);
    e.svc
        .start_copy(&key, "All", "2026-11-27", false, None)
        .unwrap();
    e.sink.wait_for(events::IMPORT_FINISHED, |_| true);
    wait("拷完", &|d| count(d, "backed_up") == CARD_FILES);

    let folder_name = std::fs::read_dir(&root)
        .unwrap()
        .map(|x| x.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| n.ends_with("All"))
        .unwrap();
    let deadline = Instant::now() + WAIT;
    let folder = loop {
        let f = open(&e, &folder_name);
        if f.complete {
            break f;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    let ids: Vec<u64> = folder
        .entries
        .iter()
        .filter(|x| x.kind == "jpeg")
        .take(2)
        .map(|x| x.id)
        .collect();
    let p = e.svc.preview_delete(folder.generation, &ids, false);
    assert_eq!(p.refused, None);
    let done = e
        .svc
        .delete_files(folder.generation, &ids, false, expect(&p))
        .unwrap();
    assert_eq!((done.deleted, done.culled, done.record_failures), (2, 2, 0));
    let after = wait("删除后重新分类", &|d| count(d, "culled") == 2);
    assert_eq!(count(&after, "backed_up"), CARD_FILES - 2);
}
