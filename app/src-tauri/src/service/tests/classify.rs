//! 服务层：备份索引与已备份识别（第二轮 P4）。

use super::*;
use crate::dto::library::ClassificationDto;
use cardcopy_core::fixture::media::make_two_projects_card;
use cardcopy_core::scan::join_rel;

/// 两天两场活动的虚拟卡里要拷的文件数。
const CARD_FILES: usize = 21;

struct Setup {
    e: Env,
    card: PathBuf,
    key: String,
    root: PathBuf,
}

impl Setup {
    /// 存储根目录里先手动复制进两张尼康照片；插卡并等分析完成。
    fn new() -> Setup {
        let e = env();
        e.svc.start_library();
        let root = e.set_root();
        let card = e.tmp.path().join("two");
        make_two_projects_card(&card, 4096).unwrap();
        for n in [1, 2] {
            let rel = format!("DCIM/111D7200/_DSC{n:04}.JPG");
            let to = root.join("by hand").join(format!("_DSC{n:04}.JPG"));
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(join_rel(&card, &rel), to).unwrap();
        }
        let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
        e.svc.analyze_card(&key, false).unwrap();
        Setup { e, card, key, root }
    }

    fn classification(&self) -> ClassificationDto {
        self.e.svc.get_classification(&self.key)
    }

    /// 等到分类结果满足条件（完整且不在重新计算中）。
    fn wait_for(&self, what: &str, ok: impl Fn(&ClassificationDto) -> bool) -> ClassificationDto {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let dto = self.classification();
            if dto.status == "ready" && !dto.refreshing && dto.complete && ok(&dto) {
                return dto;
            }
            // 超时时把索引状态一起打出来（P7 起偶发等满 60 秒、至今未能复现，留证据）。
            assert!(
                Instant::now() < deadline,
                "等不到 {what}：{dto:?}\n索引：{:?}",
                self.e.svc.index_status()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn count(dto: &ClassificationDto, code: &str) -> usize {
    dto.categories
        .iter()
        .find(|c| c.code == code)
        .unwrap()
        .files
}

#[test]
fn classification_follows_analysis_external_changes_and_copies() {
    let s = Setup::new();
    let first = s.wait_for("首次结果", |d| count(d, "suspect_unverified") == 2);
    assert_eq!(first.total_files, CARD_FILES);
    assert_eq!(count(&first, "new"), CARD_FILES - 2);
    let codes: Vec<&str> = first.categories.iter().map(|c| c.code).collect();
    assert_eq!(
        codes,
        [
            "backed_up",
            "suspect_unverified",
            "suspect_differs",
            "culled",
            "copied_before",
            "new"
        ]
    );
    let suspect = &first.categories[1];
    assert_eq!(suspect.folders.len(), 1);
    assert!(suspect.folders[0].path.ends_with("by hand"));
    assert_eq!(suspect.folders[0].files, 2);
    s.e.sink.wait_for(events::CLASSIFICATION_CHANGED, |v| {
        v["card_key"] == s.key.as_str()
    });
    s.e.sink
        .wait_for(events::INDEX_STATUS, |v| v["state"] == "ready");

    let page =
        s.e.svc
            .get_class_files(&s.key, "suspect_unverified", 1, 50)
            .unwrap();
    assert_eq!((page.total, page.offset, page.files.len()), (2, 1, 1));
    assert_eq!(page.files[0].reason_code, "class.reason.no_record");
    assert!(page.files[0].matches[0].ends_with("_DSC0002.JPG"));
    assert!(s.e.svc.get_class_files(&s.key, "nope", 0, 10).is_err());

    // 在软件外删掉一个：结果跟着变。
    std::fs::remove_file(s.root.join("by hand").join("_DSC0001.JPG")).unwrap();
    s.wait_for("删除后重新分类", |d| {
        count(d, "suspect_unverified") == 1
    });

    // 用软件拷贝整张卡：之后全部是已备份。
    s.e.svc
        .start_copy(&s.key, "All", "2026-11-27", false, None)
        .unwrap();
    assert_eq!(s.e.finished()["report"]["all_verified"], true);
    let after = s.wait_for("拷贝后重新分类", |d| {
        count(d, "backed_up") == CARD_FILES
    });
    assert_eq!(count(&after, "new"), 0);
    // 手动复制的那份也列出来。
    let backed =
        s.e.svc
            .get_class_files(&s.key, "backed_up", 0, 1000)
            .unwrap();
    let both = backed
        .files
        .iter()
        .find(|f| f.rel.ends_with("_DSC0002.JPG"))
        .unwrap();
    assert_eq!(both.matches.len(), 2, "{:?}", both.matches);
    assert!(
        both.matches[0].contains("2026.11.27 - All"),
        "有记录的排前面"
    );
}

#[test]
fn changing_the_root_or_removing_the_card_drops_the_result() {
    let s = Setup::new();
    s.wait_for("首次结果", |d| count(d, "suspect_unverified") == 2);

    // 换到一个空的存储根目录：旧结论马上不能再显示。
    let other = s.e.tmp.path().join("Other");
    std::fs::create_dir_all(&other).unwrap();
    s.e.svc.set_default_root(other.to_str().unwrap()).unwrap();
    let now = s.classification();
    assert!(
        now.categories
            .iter()
            .all(|c| c.code == "new" || c.files == 0),
        "{now:?}"
    );
    let empty = s.wait_for("换根目录后", |d| count(d, "new") == CARD_FILES);
    assert!(empty.root.unwrap().ends_with("Other"));
    assert!(s.e.svc.index_status().root.unwrap().ends_with("Other"));

    // 把存储根目录设到素材卡上：不对比。
    s.e.svc.set_default_root(s.card.to_str().unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let dto = s.classification();
        if dto
            .incomplete
            .iter()
            .any(|i| i.code == "class.incomplete.root_on_card")
        {
            assert_eq!(count(&dto, "new"), CARD_FILES);
            break;
        }
        assert!(Instant::now() < deadline, "{dto:?}");
        thread::sleep(Duration::from_millis(20));
    }

    s.e.svc.remove_virtual_card(&s.key);
    assert_eq!(s.classification().status, "none");
}

#[test]
fn cancel_and_resume_index_reach_the_service() {
    let e = env();
    e.svc.start_library();
    assert_eq!(e.svc.index_status().state, "none", "还没有设置根目录");
    std::fs::create_dir_all(e.tmp.path().join("Photos")).unwrap();
    let root = e.set_root();
    e.sink
        .wait_for(events::INDEX_STATUS, |v| v["state"] == "ready");
    e.svc.cancel_index();
    e.sink
        .wait_for(events::INDEX_STATUS, |v| v["state"] == "cancelled");
    e.svc.resume_index();
    let deadline = Instant::now() + Duration::from_secs(30);
    while e.svc.index_status().state != "ready" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        e.svc.index_status().root.as_deref(),
        Some(root.to_str().unwrap())
    );
}

/// 慢测：10 万个文件的根目录准备期间，界面取初始状态不被卡住。
#[test]
#[ignore = "需要 CARDCOPY_FIXTURES"]
fn perf_init_state_during_preparation() {
    let Some(fixtures) = std::env::var_os("CARDCOPY_FIXTURES").map(PathBuf::from) else {
        panic!("SKIP：没有设置 CARDCOPY_FIXTURES");
    };
    let library = fixtures.join("lib100k");
    assert!(library.is_dir(), "SKIP：缺少性能素材 lib100k");
    let tmp = tempfile::tempdir().unwrap();
    let config = Config {
        default_root: Some(library),
        ..Default::default()
    };
    let started = Instant::now();
    let svc = AppService::new(
        AppPaths::in_dir(tmp.path().join("home")),
        config,
        Arc::from(cardcopy_platform::system()),
        Arc::new(CaptureSink::default()),
    );
    svc.start_library();
    let launch = started.elapsed();

    let mut worst = Duration::ZERO;
    let mut during = 0;
    loop {
        let state = svc.index_status().state;
        if state == "ready" {
            break;
        }
        assert!(state == "opening" || state == "preparing", "{state}");
        let t = Instant::now();
        let init = svc.init_state();
        let _ = svc.index_status();
        worst = worst.max(t.elapsed());
        assert!(init.default_root.is_some());
        during += 1;
        assert!(started.elapsed() < Duration::from_secs(600));
        thread::sleep(Duration::from_millis(5));
    }
    println!(
        "启动索引 {launch:.1?} 返回；准备期间调用 init_state {during} 次，最慢 {worst:.1?}（上限 500ms）；准备总耗时 {:.1?}，{} 个文件",
        started.elapsed(),
        svc.index_status().files
    );
    assert!(during > 0, "没有在准备期间调用到 init_state");
    assert!(launch <= Duration::from_millis(500));
    assert!(worst <= Duration::from_millis(500));
}
