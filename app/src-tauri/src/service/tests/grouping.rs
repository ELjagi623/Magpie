//! 服务层：卡分析、分组与分组拷贝（第二轮 P3）。时区一律显式设置。

use super::*;
use crate::dto::grouping::{GroupOpInput, GroupedCopyInput, GroupingDto, GroupingViewDto};
use cardcopy_core::fixture::media::{ExifSpec, jpeg, make_two_projects_card, put};

struct Setup {
    e: Env,
    card: PathBuf,
    key: String,
    root: PathBuf,
}

/// 插一张「两天两场活动」的虚拟卡并等分析完成。
fn setup() -> Setup {
    let e = env();
    let root = e.set_root();
    let card = e.tmp.path().join("two");
    make_two_projects_card(&card, 4096).unwrap();
    let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
    e.svc.set_display_tz(Some("+08:00")).unwrap();
    e.svc.analyze_card(&key, false).unwrap();
    e.sink
        .wait_for(events::ANALYSIS_FINISHED, |v| v["status"] == "ready");
    Setup { e, card, key, root }
}

impl Setup {
    fn view(&self) -> GroupingViewDto {
        let dto = self.e.svc.get_grouping(&self.key, None).unwrap();
        assert_eq!(dto.status, "ready");
        dto.view.unwrap()
    }

    fn op(&self, op: GroupOpInput) -> GroupingViewDto {
        let dto = self.e.svc.grouping_op(&self.key, op, None).unwrap();
        dto.view.unwrap()
    }

    fn start(&self, revision: u64, append: Vec<u32>) -> Result<(), String> {
        self.e
            .svc
            .start_grouped_copy(&self.key, &GroupedCopyInput { revision, append }, None)
    }

    /// 两天分别命名，时间未知的分到第二天。返回可以开始的视图。
    fn ready_to_start(&self) -> GroupingViewDto {
        let view = self.view();
        let (a, b) = (view.groups[0].id, view.groups[1].id);
        self.op(GroupOpInput::Rename {
            group: a,
            name: "Event".into(),
        });
        self.op(GroupOpInput::Rename {
            group: b,
            name: "Walk".into(),
        });
        let view = self.op(GroupOpInput::Move {
            shots: vec![view.unknown_time[0].shot_id],
            to: "group".into(),
            group: Some(b),
        });
        assert_eq!(view.problems, []);
        view
    }

    fn folders(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut out: Vec<String> = entries
            .map(|x| x.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }
}

#[test]
fn analysis_reports_progress_and_the_suggested_view() {
    let s = setup();
    let progress = s.e.sink.events(events::ANALYSIS_PROGRESS);
    assert!(!progress.is_empty());
    let last = progress.last().unwrap();
    assert_eq!(
        (last["done"].as_u64(), last["total"].as_u64()),
        (Some(21), Some(21))
    );

    let view = s.view();
    assert_eq!(view.timezone.setting.as_deref(), Some("+08:00"));
    assert_eq!(view.main_day.as_deref(), Some("2026-11-27"));
    assert_eq!(view.day_count, 2);
    assert_eq!(view.groups.len(), 2);
    let day = &view.groups[0];
    assert_eq!(day.date.as_deref(), Some("2026-11-27"));
    assert_eq!(day.files, 7 * 2 + 3 + 1);
    assert_eq!(day.start.as_deref(), Some("2026-11-27 10:00"));
    assert_eq!(day.end.as_deref(), Some("2026-11-27 14:55"));
    assert_eq!(day.cameras, ["FUJIFILM X-Pro3", "NIKON D7200"]);
    assert_eq!((day.first_thumbs.len(), day.last_thumbs.len()), (3, 3));
    assert!(
        day.first_thumbs[0]
            .data
            .as_deref()
            .unwrap()
            .starts_with("data:image/jpeg;base64,/9j/")
    );
    assert_eq!(day.last_thumbs.last().unwrap().kind, "video");
    assert_eq!(day.gaps.len(), 1);
    assert_eq!(day.gaps[0].minutes, 240);
    assert_eq!((day.gaps[0].before.len(), day.gaps[0].after.len()), (2, 2));
    // 按相机分别给出时间范围。
    let cameras: Vec<(&str, usize, Option<&str>, Option<&str>)> = view
        .cameras
        .iter()
        .map(|c| {
            (
                c.label.as_str(),
                c.files,
                c.first.as_deref(),
                c.last.as_deref(),
            )
        })
        .collect();
    assert!(cameras.contains(&(
        "NIKON D7200",
        3,
        Some("2026-11-27 10:05"),
        Some("2026-11-27 14:35")
    )));
    assert_eq!(view.unknown_time.len(), 1);
    assert_eq!(view.unknown_time[0].slot, "unassigned");
    assert!(view.unknown_time[0].reason.is_some());
    assert_eq!(view.totals.card_files, 21);
    assert_eq!(view.totals.copy_files + view.totals.unassigned_files, 21);
    assert!(s.e.svc.get_group_shots(&s.key, day.id).unwrap().len() >= 11);

    // 同一次插卡不重复分析。
    let before = s.e.sink.events(events::ANALYSIS_FINISHED).len();
    s.e.svc.analyze_card(&s.key, false).unwrap();
    assert_eq!(s.view().revision, view.revision);
    assert_eq!(s.e.sink.events(events::ANALYSIS_FINISHED).len(), before);
}

#[test]
fn grouping_start_requires_valid() {
    let s = setup();
    let view = s.view();
    let err = s.start(view.revision, vec![]).unwrap_err();
    assert!(
        super::from_key(&err, "grouping.problem.unassigned"),
        "{err}"
    );
    assert!(s.folders().is_empty(), "没通过校验时不创建任何文件夹");
    assert!(!s.e.svc.job_running());

    let view = s.ready_to_start();
    // 版本号对不上（用户看到的不是最新分组）。
    let err = s.start(view.revision - 1, vec![]).unwrap_err();
    assert!(super::from_key(&err, "grouping.start.stale"), "{err}");
    // 分析之后卡上多了照片：总数对不上，拒绝。
    put(
        &s.card,
        "DCIM/104_FUJI/DSCF0200.JPG",
        &jpeg(&ExifSpec::fuji("2026:11:29 10:00:00")),
        10,
    )
    .unwrap();
    let err = s.start(view.revision, vec![]).unwrap_err();
    assert!(err.contains("DSCF0200"), "{err}");
    assert!(s.folders().is_empty());
    assert!(!s.e.svc.job_running(), "被拒绝后任务位置要释放");

    // 重新分析后旧版本号作废。
    s.e.svc.analyze_card(&s.key, true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while s.e.svc.get_grouping(&s.key, None).unwrap().status != "ready" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(s.start(view.revision, vec![]).is_err());
    assert!(s.folders().is_empty());
}

#[test]
fn grouped_copy_reports_each_folder() {
    let s = setup();
    let view = s.ready_to_start();
    assert_eq!(
        view.groups[0].folder_name.as_deref(),
        Some("2026.11.27 - Event")
    );
    assert_eq!(
        view.groups[1].path.as_deref(),
        Some(
            s.root
                .join("2026.11.28 - Walk")
                .display()
                .to_string()
                .as_str()
        )
    );
    s.start(view.revision, vec![]).unwrap();
    let finished = s.e.finished();
    assert_eq!(finished["completed"], true, "{finished}");
    let report = &finished["report"];
    assert_eq!(report["all_verified"], true);
    assert_eq!(report["source_files"], 21);
    let targets = report["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0]["files"], 18);
    assert_eq!(targets[1]["files"], 3);
    assert_eq!(targets[1]["verified_files"], 3);
    let second: Vec<&str> = targets[1]["file_list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(second, ["DSCF0009.JPG", "DSCF0009.RAF", "DSCF0100.JPG"]);
    assert_eq!(s.folders(), ["2026.11.27 - Event", "2026.11.28 - Walk"]);
    assert_eq!(count_files(&s.root), 21);
    // 整张卡都拷了：可以进入清卡预检。
    let preview = s.e.svc.prepare_clear("delete").unwrap();
    assert!(preview.allowed, "{preview:?}");
}

#[test]
fn grouped_copy_existing_target() {
    let s = setup();
    std::fs::create_dir_all(s.root.join("2026.11.28 - Walk")).unwrap();
    std::fs::write(s.root.join("2026.11.28 - Walk").join("keep.txt"), "x").unwrap();
    let view = s.ready_to_start();
    let (event, walk) = (&view.groups[0], &view.groups[1]);
    assert!(!event.exists);
    assert!(walk.exists);

    // 没对已存在的那一组做决定：拒绝，且另一组的文件夹也不创建。
    for append in [vec![], vec![event.id]] {
        let err = s.start(view.revision, append).unwrap_err();
        assert!(err.contains("2026.11.28 - Walk"), "{err}");
        assert!(!err.contains("2026.11.27 - Event"), "{err}");
        assert_eq!(s.folders(), ["2026.11.28 - Walk"]);
        assert!(!s.e.svc.job_running());
    }
    // 同意追加只影响那一组：之后另一组撞名时仍然要单独决定。
    s.start(view.revision, vec![walk.id]).unwrap();
    let finished = s.e.finished();
    assert_eq!(finished["report"]["all_verified"], true, "{finished}");
    assert_eq!(
        std::fs::read_to_string(s.root.join("2026.11.28 - Walk").join("keep.txt")).unwrap(),
        "x"
    );
    assert_eq!(count_files(&s.root.join("2026.11.28 - Walk")), 4);

    // 改名也是一种决定：改成不存在的名字后不需要追加。
    lock(&s.e.sink.0).clear();
    let view = s.view();
    assert!(view.groups[0].exists && view.groups[1].exists);
    let renamed = s.op(GroupOpInput::Rename {
        group: walk.id,
        name: "Walk 2".into(),
    });
    assert!(!renamed.groups[1].exists);
    let err = s.start(renamed.revision, vec![]).unwrap_err();
    assert!(
        err.contains("2026.11.27 - Event") && !err.contains("Walk 2"),
        "{err}"
    );
    s.start(renamed.revision, vec![event.id]).unwrap();
    assert_eq!(s.e.finished()["report"]["all_verified"], true);
    assert_eq!(s.folders().len(), 3);
}

#[test]
fn skipped_group_is_not_copied_and_blocks_format() {
    let s = setup();
    let view = s.ready_to_start();
    let view = s.op(GroupOpInput::SetSkip {
        group: view.groups[1].id,
        skip: true,
    });
    assert_eq!(view.totals.skipped_files, 3);
    s.start(view.revision, vec![]).unwrap();
    let finished = s.e.finished();
    let report = &finished["report"];
    assert_eq!(report["all_verified"], true, "{finished}");
    assert_eq!(report["source_files"], 18);
    let skipped = report["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["category"] == "group_skipped")
        .count();
    assert_eq!(skipped, 3);
    assert_eq!(s.folders(), ["2026.11.27 - Event"]);
}

#[test]
fn time_settings_are_saved_and_reapplied() {
    let s = setup();
    let before = s.view();
    let nikon = before
        .cameras
        .iter()
        .find(|c| c.label == "NIKON D7200")
        .unwrap()
        .key
        .clone();
    s.e.svc.set_camera_offset(&s.key, &nikon, 24 * 60).unwrap();
    let after = s.view();
    assert!(after.revision > before.revision);
    assert_eq!(after.groups[1].files, before.groups[1].files + 3);
    assert!(s.e.svc.set_camera_offset(&s.key, "nobody", 5).is_err());
    assert!(s.e.svc.set_camera_offset(&s.key, &nikon, i64::MAX).is_err());
    assert!(s.e.svc.set_display_tz(Some("Mars/Olympus")).is_err());

    let (saved, _) = ConfigStore::new(s.e.tmp.path().join("home").join("config.toml"))
        .load()
        .unwrap();
    assert_eq!(saved.display_timezone.as_deref(), Some("+08:00"));
    assert_eq!(saved.camera_corrections.len(), 1);
    assert_eq!(saved.camera_corrections[0].minutes, 24 * 60);
    // 重新分析沿用保存的校正。
    s.e.svc.analyze_card(&s.key, true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while s.e.svc.get_grouping(&s.key, None).unwrap().status != "ready" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(s.view().groups[1].files, before.groups[1].files + 3);
    s.e.svc.set_camera_offset(&s.key, &nikon, 0).unwrap();
    s.e.svc.set_display_tz(None).unwrap();
    let (saved, _) = ConfigStore::new(s.e.tmp.path().join("home").join("config.toml"))
        .load()
        .unwrap();
    assert!(saved.display_timezone.is_none() && saved.camera_corrections.is_empty());
}

/// 存储根目录设在素材卡上：两种拷贝方式都在建任何文件夹之前拒绝。
#[test]
fn destination_on_the_card_creates_nothing() {
    let s = setup();
    let on_card = s.card.join("backup");
    std::fs::create_dir_all(&on_card).unwrap();
    s.e.svc.set_default_root(on_card.to_str().unwrap()).unwrap();
    let view = s.ready_to_start();
    assert!(s.start(view.revision, vec![]).is_err());
    assert!(
        s.e.svc
            .start_copy(&s.key, "A", "2026-11-27", false, None)
            .is_err()
    );
    assert_eq!(
        std::fs::read_dir(&on_card).unwrap().count(),
        0,
        "卡上没有新建任何东西"
    );
    assert!(!s.e.svc.job_running());
}

#[test]
fn analysis_is_dropped_when_the_card_leaves() {
    let s = setup();
    s.e.svc.remove_virtual_card(&s.key);
    let dto: GroupingDto = s.e.svc.get_grouping(&s.key, None).unwrap();
    assert_eq!(dto.status, "none");
    assert!(s.e.svc.analyze_card(&s.key, false).is_err());
    assert!(s.start(1, vec![]).is_err());
}

#[test]
fn skipping_unknown_files_removes_them_from_the_groups() {
    let e = env();
    let root = e.set_root();
    let card = e.tmp.path().join("two");
    make_two_projects_card(&card, 1024).unwrap();
    std::fs::write(card.join("README.TXT"), "not a photo").unwrap();
    let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
    e.svc.set_display_tz(Some("+08:00")).unwrap();
    e.svc.analyze_card(&key, false).unwrap();
    e.sink.wait_for(events::ANALYSIS_FINISHED, |_| true);
    e.svc.scan_preview(&key).unwrap();

    let copy_all = e
        .svc
        .get_grouping(&key, Some("copy"))
        .unwrap()
        .view
        .unwrap();
    assert_eq!(copy_all.unknown_time.len(), 2, "README.TXT 要指定去处");
    let skip = e
        .svc
        .get_grouping(&key, Some("skip"))
        .unwrap()
        .view
        .unwrap();
    assert_eq!(skip.unknown_time.len(), 1);
    assert_eq!(skip.totals.ignored_files, 1);

    let mut revision = skip.revision;
    for (i, group) in skip.groups.iter().enumerate() {
        let op = GroupOpInput::Rename {
            group: group.id,
            name: format!("G{i}"),
        };
        revision = e
            .svc
            .grouping_op(&key, op, Some("skip"))
            .unwrap()
            .view
            .unwrap()
            .revision;
    }
    let op = GroupOpInput::Move {
        shots: vec![skip.unknown_time[0].shot_id],
        to: "skip".into(),
        group: None,
    };
    revision = e
        .svc
        .grouping_op(&key, op, Some("skip"))
        .unwrap()
        .view
        .map_or(revision, |v| v.revision);
    let input = GroupedCopyInput {
        revision,
        append: vec![],
    };
    // 选「全部拷贝」时 README.TXT 还没分配：拒绝。
    assert!(
        e.svc
            .start_grouped_copy(&key, &input, Some("copy"))
            .is_err()
    );
    e.svc
        .start_grouped_copy(&key, &input, Some("skip"))
        .unwrap();
    let finished = e.finished();
    assert_eq!(finished["report"]["all_verified"], true, "{finished}");
    assert_eq!(finished["report"]["source_files"], 20);
    assert!(!root.join("2026.11.27 - G0").join("README.TXT").exists());
}
