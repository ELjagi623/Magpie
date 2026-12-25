//! 服务层：以前拷过的文件、按拍摄日期选、暂停 / 继续 / 取消。全部用模拟平台和临时目录。

use super::*;
use crate::dto::clearing::ScopeInput;
use crate::dto::grouping::DayDto;
use crate::dto::library::ClassificationDto;
use cardcopy_core::fixture::media::make_two_projects_card;

const FILES: usize = 21;

struct Setup {
    e: Env,
    root: PathBuf,
    key: String,
}

impl Setup {
    /// 两天的卡（11/27 18 个、11/28 一对 RAW+JPG），外加一个没有拍摄时间的 JPG。
    fn new() -> Setup {
        let e = env();
        e.svc.set_display_tz(Some("+08:00")).unwrap();
        e.svc.start_library();
        let root = e.set_root();
        let card = e.tmp.path().join("two");
        make_two_projects_card(&card, 4096).unwrap();
        let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
        e.svc.analyze_card(&key, false).unwrap();
        Setup { e, root, key }
    }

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

    fn days(&self, scope: Option<&ScopeInput>) -> Vec<DayDto> {
        let dto = self
            .e
            .svc
            .get_scoped_grouping(&self.key, None, scope)
            .unwrap();
        dto.view.unwrap().days
    }

    fn start(&self, project: &str, scope: &ScopeInput) -> Result<(), String> {
        lock(&self.e.sink.0).clear();
        self.e
            .svc
            .start_scoped_copy(&self.key, project, "2026-11-27", false, None, Some(scope))
    }

    fn copy(&self, project: &str, scope: &ScopeInput) -> Value {
        self.start(project, scope).unwrap();
        let done = self.e.finished();
        assert_eq!(done["report"]["all_verified"], true, "{done}");
        done
    }

    fn folders(&self) -> usize {
        std::fs::read_dir(&self.root).unwrap().count()
    }
}

fn count(dto: &ClassificationDto, code: &str) -> usize {
    dto.categories
        .iter()
        .find(|c| c.code == code)
        .unwrap()
        .files
}

fn scope(mode: &str, revision: Option<u64>, dates: Option<&[&str]>) -> ScopeInput {
    ScopeInput {
        mode: mode.into(),
        include_suspect: false,
        include_culled: false,
        include_copied_before: false,
        dates: dates.map(|d| d.iter().map(|x| x.to_string()).collect()),
        revision,
    }
}

fn is_text(err: &str, key: &str) -> bool {
    super::is_text(err, key)
}

/// 拷过、在软件外删掉的废片：默认不再拷，加入后照样能拷回来。
#[test]
fn deleted_rejects_are_not_copied_again_unless_asked() {
    let s = Setup::new();
    let first = s.classes("首次结果", |d| count(d, "new") == FILES);
    s.copy("A", &scope("new_only", Some(first.revision), None));
    s.classes("拷完", |d| count(d, "backed_up") == FILES);

    let project = s.root.join("2026.11.27 - A");
    for n in 1..=3 {
        std::fs::remove_file(project.join(format!("DSCF{n:04}.JPG"))).unwrap();
    }
    let now = s.classes("删掉废片", |d| count(d, "copied_before") == 3);
    assert_eq!(count(&now, "new"), 0);

    let mut only = scope("new_only", Some(now.revision), None);
    let folders = s.folders();
    let err = s.start("B", &only).unwrap_err();
    assert!(is_text(&err, "copy.no_new_files"), "{err}");
    assert_eq!(s.folders(), folders, "没有要拷的就不建文件夹");

    only.include_copied_before = true;
    let done = s.copy("B", &only);
    assert_eq!(done["report"]["source_files"], 3, "{done}");
}

#[test]
fn days_are_listed_and_narrow_both_scopes() {
    let s = Setup::new();
    let first = s.classes("首次结果", |d| count(d, "new") == FILES);
    let days = s.days(None);
    let brief: Vec<_> = days
        .iter()
        .map(|d| (d.date.as_str(), d.files, d.by_modified))
        .collect();
    assert_eq!(brief[..2], [("2026-11-27", 18, 0), ("2026-11-28", 2, 0)]);
    // 没有拍摄时间的按修改时间归到生成它的那一天。
    assert_eq!((days[2].files, days[2].by_modified), (1, 1));
    assert_eq!(days.iter().map(|d| d.files).sum::<usize>(), FILES);

    // 选了日期后列表照旧完整，合计和默认项目日期跟着走。
    let second = scope("all", None, Some(&["2026-11-28"]));
    assert_eq!(s.days(Some(&second)), days);
    let view =
        s.e.svc
            .get_scoped_grouping(&s.key, None, Some(&second))
            .unwrap()
            .view
            .unwrap();
    assert_eq!(view.main_day.as_deref(), Some("2026-11-28"));
    assert_eq!(view.totals.out_of_scope_files, FILES - 2);

    // 全部拷贝 + 一天。
    let done = s.copy("Second", &second);
    assert_eq!(done["report"]["source_files"], 2, "{done}");
    let skipped = done["report"]["excluded"].as_array().unwrap();
    assert_eq!(
        skipped
            .iter()
            .filter(|x| x["reason_code"] == "exclude.scope.date")
            .count(),
        FILES - 2
    );

    // 只拷新素材 + 那一天：都备份过了，说明是所选日期里没有。
    let now = s.classes("拷完一天", |d| count(d, "backed_up") == 2);
    assert!(now.revision > first.revision);
    let err = s
        .start(
            "None",
            &scope("new_only", Some(now.revision), Some(&["2026-11-28"])),
        )
        .unwrap_err();
    assert!(is_text(&err, "copy.no_files_on_days"), "{err}");
    // 两天都选：只拷另一天的。
    let done = s.copy(
        "Both",
        &scope(
            "new_only",
            Some(now.revision),
            Some(&["2026-11-27", "2026-11-28"]),
        ),
    );
    assert_eq!(done["report"]["source_files"], 18, "{done}");
}

#[test]
fn unknown_or_missing_dates_are_refused() {
    let s = Setup::new();
    s.classes("首次结果", |d| count(d, "new") == FILES);
    let folders = s.folders();
    for (dates, key) in [
        (&[][..], "copy.scope.no_dates"),
        (&["2026-11-28", "2020-01-01"][..], "copy.scope.dates_stale"),
    ] {
        let err = s.start("X", &scope("all", None, Some(dates))).unwrap_err();
        assert!(is_text(&err, key), "{err}");
    }
    assert!(
        s.start("X", &scope("all", None, Some(&["yesterday"])))
            .is_err()
    );
    assert_eq!(s.folders(), folders);
    assert!(!s.e.svc.job_running());
}

/// 一张要拷一阵子的卡：暂停、看会删多少、继续、取消。
#[test]
fn pause_resume_and_cancel_through_the_service() {
    let e = env();
    let root = e.set_root();
    for result in [e.svc.pause_copy(), e.svc.resume_copy(), e.svc.cancel_copy()] {
        assert!(is_text(&result.unwrap_err(), "app.text.no_copy_running"));
    }
    assert!(e.svc.init_state().copy.is_none());

    let dir = e.fake_card("big", 200, 2 * 1024 * 1024);
    let before = contents(&dir);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.svc
        .start_copy(&card.key, "Big", "2026-10-1", false, None)
        .unwrap();
    let started = e
        .sink
        .wait_for(events::IMPORT_EVENT, |v| v["kind"] == "started");
    assert_eq!(started["job"]["card_key"], card.key.as_str());
    assert!(
        started["job"]["targets"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("2026.10.1 - Big")
    );
    let progress = e.sink.wait_for(events::IMPORT_EVENT, |v| {
        v["kind"] == "progress" && v["phase"] == "copying" && v["files_done"].as_u64() > Some(2)
    });
    assert!(progress["elapsed_secs"].as_f64().unwrap() > 0.0);

    e.svc.pause_copy().unwrap();
    e.sink.wait_for(events::IMPORT_EVENT, |v| {
        v["kind"] == "paused" && v["paused"] == true
    });
    // 暂停着也占着任务位置；界面重新加载能恢复成「已暂停」。
    let init = e.svc.init_state();
    assert!(init.job_running);
    let job = init.copy.unwrap();
    assert!(job.paused && !job.cancelling);
    assert!(
        e.svc
            .start_copy(&card.key, "Other", "2026-10-1", false, None)
            .is_err()
    );
    assert!(e.svc.eject_card(&card.key).is_err());
    assert!(e.svc.start_verify(&card.key, false).is_err());

    // 停住之后数字不再变，而且就是电脑上现有的。
    let p = e.svc.preview_cancel_copy().unwrap();
    let target = root.join("2026.10.1 - Big");
    // 半截的临时文件不算在内，取消时一样删掉。
    let finished = contents(&target)
        .iter()
        .filter(|(path, _)| !path.to_string_lossy().ends_with(".cardcopy-part"))
        .count();
    assert_eq!(p.files, finished);
    assert_eq!(p.earlier_files, 0);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(e.svc.preview_cancel_copy().unwrap(), p);

    e.svc.resume_copy().unwrap();
    e.sink.wait_for(events::IMPORT_EVENT, |v| {
        v["kind"] == "paused" && v["paused"] == false
    });
    e.svc.cancel_copy().unwrap();
    let f = e.finished();
    assert_eq!(f["cancelled"], true, "{f}");
    assert!(f["discard"]["deleted_files"].as_u64().unwrap() >= p.files as u64);
    assert_eq!(f["discard"]["kept"].as_array().unwrap().len(), 0, "{f}");
    assert!(!target.exists(), "这次新建的项目文件夹一起删掉");
    assert_eq!(contents(&dir), before, "卡上一个字节都没动");
    assert!(!e.svc.job_running() && e.svc.init_state().copy.is_none());
}

/// 取消掉的不算「以前拷过」，还是新素材。
#[test]
fn a_cancelled_copy_leaves_the_files_new() {
    let e = env();
    e.svc.start_library();
    let root = e.set_root();
    let card = e.fake_card("big", 200, 2 * 1024 * 1024);
    let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
    e.svc.analyze_card(&key, false).unwrap();
    let s = Setup { e, root, key };
    let first = s.classes("首次结果", |d| count(d, "new") == d.total_files);

    s.start("A", &scope("new_only", Some(first.revision), None))
        .unwrap();
    // 校验了一部分时取消：有的已经写了拷贝记录。
    s.e.sink.wait_for(events::IMPORT_EVENT, |v| {
        v["phase"] == "verifying" && v["files_done"].as_u64() > Some(3)
    });
    s.e.svc.cancel_copy().unwrap();
    let f = s.e.finished();
    assert_eq!(f["cancelled"], true, "{f}");
    assert_eq!(f["discard"]["deleted_files"], first.total_files, "{f}");
    // 完全重新算一遍，不拿取消前的结果凑数。
    s.e.svc.analyze_card(&s.key, true).unwrap();
    let now = s.classes("取消后", |d| {
        d.revision > first.revision && count(d, "new") == d.total_files
    });
    assert_eq!(count(&now, "copied_before"), 0);
    assert_eq!(s.folders(), 0);
}
