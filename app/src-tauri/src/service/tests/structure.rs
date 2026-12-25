//! 服务层：项目文件夹结构（来源清单、开始拷贝、结构模板的保存）。

use super::*;
use crate::dto::grouping::{GroupOpInput, GroupedCopyInput, GroupingViewDto};
use crate::dto::structure::{FolderTemplateDto, RouteInput, StructureInput};
use cardcopy_core::fixture::media::{ExifSpec, jpeg, put, raf};
use cardcopy_core::structure::{FileType, FolderTemplate};

struct Setup {
    e: Env,
    root: PathBuf,
    card: PathBuf,
    key: String,
}

/// 富士两天各一对（编号相同），第二天另有一张尼康。
fn setup() -> Setup {
    setup_with(&[])
}

/// 另有几个读不出相机的文件。
fn setup_with(extra: &[&str]) -> Setup {
    let e = env();
    e.svc.set_display_tz(Some("+08:00")).unwrap();
    e.svc.start_library();
    let root = e.set_root();
    let card = e.tmp.path().join("dual");
    for (dir, day) in [("104_FUJI", 13), ("105_FUJI", 14)] {
        let s = ExifSpec::fuji(&format!("2026:12:{day} 10:00:00"));
        put(&card, &format!("DCIM/{dir}/DSCF0001.RAF"), &raf(&s), 5000).unwrap();
        put(&card, &format!("DCIM/{dir}/DSCF0001.JPG"), &jpeg(&s), 3000).unwrap();
    }
    let nikon = jpeg(&ExifSpec::nikon("2026:12:14 11:00:00"));
    put(&card, "DCIM/100NIKON/DSC_0001.JPG", &nikon, 2000).unwrap();
    for name in extra {
        put(&card, &format!("DCIM/106_MISC/{name}"), name.as_bytes(), 0).unwrap();
    }
    let key = e.svc.add_virtual_card(card.to_str().unwrap()).unwrap().key;
    e.svc.analyze_card(&key, false).unwrap();
    e.sink
        .wait_for(events::ANALYSIS_FINISHED, |v| v["status"] == "ready");
    Setup { e, root, card, key }
}

impl Setup {
    fn view(&self) -> GroupingViewDto {
        self.e
            .svc
            .get_grouping(&self.key, None)
            .unwrap()
            .view
            .unwrap()
    }

    /// 每台相机一个文件夹，外加一个空的 Selects。
    fn by_camera(&self) -> StructureInput {
        let routes = self
            .view()
            .structure
            .cameras
            .into_iter()
            .map(|c| RouteInput {
                camera: Some(c.key),
                folder: c.folder.unwrap(),
                ..Default::default()
            })
            .collect();
        StructureInput {
            mode: "custom".into(),
            folders: vec!["Selects".into()],
            routes,
        }
    }

    fn start(&self, structure: &StructureInput) -> Result<(), String> {
        self.e.svc.start_structured_copy(
            &self.key,
            "Gala",
            "2026-12-14",
            false,
            None,
            None,
            Some(structure),
        )
    }

    fn project(&self) -> PathBuf {
        self.root.join("2026.12.14 - Gala")
    }
}

/// 是这个词条（任一语言、填好了占位符）的文字。
fn has_text(text: &str, key: &str) -> bool {
    [i18n::Lang::Zh, i18n::Lang::En].iter().any(|l| {
        i18n::tr_in(*l, key, &[])
            .split(['{', '}'])
            .step_by(2)
            .all(|part| text.contains(part))
    })
}

fn plain(mode: &str) -> StructureInput {
    StructureInput {
        mode: mode.into(),
        folders: Vec::new(),
        routes: Vec::new(),
    }
}

#[test]
fn the_view_lists_cameras_and_sources() {
    let s = setup();
    let view = s.view().structure;
    let folders: Vec<_> = view
        .cameras
        .iter()
        .filter_map(|c| c.folder.as_deref())
        .collect();
    assert_eq!(folders, ["Fuji", "Nikon"]);
    let rows: Vec<_> = view
        .sources
        .iter()
        .map(|x| (x.date.as_str(), x.kind, x.files, x.grouped_files))
        .collect();
    assert_eq!(
        rows,
        [
            ("2026-12-13", "raw", 1, 1),
            ("2026-12-13", "jpeg", 1, 1),
            ("2026-12-14", "raw", 1, 1),
            ("2026-12-14", "jpeg", 1, 1),
            ("2026-12-14", "jpeg", 1, 1),
        ]
    );
    // 整组不拷的不算进「多个项目」的数量。
    let first = s.view().groups[0].id;
    let op = GroupOpInput::SetSkip {
        group: first,
        skip: true,
    };
    let after = s.e.svc.grouping_op(&s.key, op, None).unwrap().view.unwrap();
    let grouped: usize = after
        .structure
        .sources
        .iter()
        .map(|x| x.grouped_files)
        .sum();
    assert_eq!(grouped, 3);
}

#[test]
fn one_project_with_a_folder_per_camera() {
    let s = setup();
    s.start(&s.by_camera()).unwrap();
    let done = s.e.finished();
    assert_eq!(done["report"]["all_verified"], true, "{done}");
    let project = s.project();
    for rel in [
        "Fuji/DSCF0001.RAF",
        "Fuji/DSCF0001.JPG",
        "Fuji/DSCF0001_1.RAF",
        "Fuji/DSCF0001_1.JPG",
        "Nikon/DSC_0001.JPG",
    ] {
        assert!(project.join(rel).is_file(), "{rel}");
    }
    assert!(project.join("Selects").is_dir());
    // 备份对比和清卡依据照样认得出子文件夹里的文件。
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let dto = s.e.svc.get_classification(&s.key);
        let backed = dto.categories.iter().find(|c| c.code == "backed_up");
        if dto.status == "ready" && !dto.refreshing && backed.is_some_and(|c| c.files == 5) {
            break;
        }
        assert!(Instant::now() < deadline, "{dto:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn plain_modes_override_the_setting() {
    let s = setup();
    s.start(&plain("preserve_structure")).unwrap();
    assert_eq!(s.e.finished()["report"]["all_verified"], true);
    assert!(s.project().join("105_FUJI/DSCF0001.RAF").is_file());
    assert!(!s.project().join("DSCF0001.RAF").exists());
}

/// 去处不全、参数无效、卡上内容变了：拒绝开始，什么都不建。
#[test]
fn incomplete_structures_create_nothing() {
    let s = setup();
    let mut partial = s.by_camera();
    partial.routes.pop();
    assert!(has_text(
        &s.start(&partial).unwrap_err(),
        "structure.error.unrouted"
    ));
    let mut outside = s.by_camera();
    outside.routes[0].folder = "../elsewhere".into();
    assert!(has_text(
        &s.start(&outside).unwrap_err(),
        "structure.error.folder_name"
    ));
    assert!(has_text(
        &s.start(&plain("other")).unwrap_err(),
        "structure.error.bad_request"
    ));
    let custom = s.by_camera();
    put(&s.card, "DCIM/105_FUJI/DSCF0002.JPG", b"new", 0).unwrap();
    assert!(has_text(
        &s.start(&custom).unwrap_err(),
        "grouping.start.card_changed"
    ));
    assert!(!s.project().exists());
    assert!(!s.e.svc.job_running());
}

#[test]
fn several_projects_share_the_structure() {
    let s = setup();
    for (i, g) in s.view().groups.iter().enumerate() {
        let op = GroupOpInput::Rename {
            group: g.id,
            name: format!("Day {}", i + 1),
        };
        s.e.svc.grouping_op(&s.key, op, None).unwrap();
    }
    let grouped = GroupedCopyInput {
        revision: s.view().revision,
        append: Vec::new(),
    };
    let structure = s.by_camera();
    s.e.svc
        .start_scoped_grouped_copy(&s.key, &grouped, None, None, Some(&structure))
        .unwrap();
    assert_eq!(s.e.finished()["report"]["all_verified"], true);
    let at = |rel: &str| s.root.join(rel);
    assert!(at("2026.12.13 - Day 1/Fuji/DSCF0001.RAF").is_file());
    assert!(at("2026.12.13 - Day 1/Selects").is_dir());
    assert!(
        !at("2026.12.13 - Day 1/Nikon").exists(),
        "没有尼康素材的项目不建"
    );
    assert!(at("2026.12.14 - Day 2/Fuji/DSCF0001.JPG").is_file());
    assert!(at("2026.12.14 - Day 2/Nikon/DSC_0001.JPG").is_file());
}

/// 没有子文件夹的模板。
fn template(id: &str, name: &str) -> FolderTemplateDto {
    FolderTemplateDto::from(&FolderTemplate {
        id: id.into(),
        name: name.into(),
        ..Default::default()
    })
}

/// 编辑器返回时只写这一个模板：别的模板、别的设置、已读的拍摄信息都不动。
#[test]
fn saving_one_template_leaves_everything_else_alone() {
    let s = setup();
    let before = s.e.svc.get_settings();
    let first = FolderTemplateDto {
        folders: vec!["RAW".into(), "EXPORTED".into()],
        raw: "RAW".into(),
        mov: "Clips/MOV".into(),
        ..template("a", " One ")
    };
    s.e.svc.save_folder_template(first).unwrap();
    s.e.svc.save_folder_template(template("b", "Two")).unwrap();
    let edited = FolderTemplateDto {
        heif: "Photos".into(),
        ..template("a", "Renamed")
    };
    let after = s.e.svc.save_folder_template(edited).unwrap();
    let names: Vec<_> = after.folder_templates.iter().map(|t| &t.name).collect();
    assert_eq!(names, ["Renamed", "Two"], "按 id 替换，位置不变");
    assert_eq!(after.folder_templates[0].heif, "Photos");
    assert_eq!(after.folder_templates[0].jpeg, "");
    assert_eq!(after.folder_templates[0].folders, ["Photos"]);
    assert_eq!(
        SettingsDto {
            folder_templates: before.folder_templates.clone(),
            ..after.clone()
        },
        before
    );
    assert_eq!(s.e.svc.get_grouping(&s.key, None).unwrap().status, "ready");
    // 重名、没有名称、文件夹名无效：不保存。
    for bad in [
        template("c", "two"),
        template("a", "  "),
        FolderTemplateDto {
            audio: "../x".into(),
            ..template("d", "Four")
        },
    ] {
        assert!(s.e.svc.save_folder_template(bad).is_err());
    }
    assert_eq!(s.e.svc.get_settings(), after);
}

/// 细分的类型各去各的文件夹；空目录也建出来。
#[test]
fn every_type_goes_to_its_own_folder() {
    let s = setup_with(&["A.HIF", "B.MOV", "C.MP4", "D.MTS", "E.WAV"]);
    let routes = FileType::ALL
        .iter()
        .map(|t| RouteInput {
            kind: Some(t.as_str().into()),
            folder: format!("to-{}", t.as_str()),
            ..Default::default()
        })
        .collect();
    s.start(&StructureInput {
        mode: "custom".into(),
        folders: vec!["EXPORTED".into()],
        routes,
    })
    .unwrap();
    assert_eq!(s.e.finished()["report"]["all_verified"], true);
    for rel in [
        "to-raw/DSCF0001.RAF",
        "to-jpeg/DSC_0001.JPG",
        "to-heif/A.HIF",
        "to-mov/B.MOV",
        "to-mp4/C.MP4",
        "to-video/D.MTS",
        "to-audio/E.WAV",
        "EXPORTED",
    ] {
        assert!(s.project().join(rel).exists(), "{rel}");
    }
    let empty = std::fs::read_dir(s.project().join("EXPORTED"))
        .unwrap()
        .count();
    assert_eq!(empty, 0);
}

#[test]
fn templates_are_saved_checked_and_kept() {
    let e = env();
    assert_eq!(e.svc.get_settings().layout, "flat", "默认不建子文件夹");
    let template = FolderTemplateDto {
        id: "t1".into(),
        name: " Standard ".into(),
        folders: vec!["RAW".into(), "Selects".into()],
        raw: "raw".into(),
        jpeg: "JPEG".into(),
        by_camera: "outer".into(),
        ..template("t1", "")
    };
    let save = |templates: Vec<FolderTemplateDto>, default: &str| {
        e.svc.save_settings(SettingsInput {
            folder_templates: Some(templates),
            default_template: Some(default.into()),
            ..settings_input(&e)
        })
    };
    let saved = save(vec![template.clone()], "t1").unwrap();
    assert_eq!(saved.default_template, "t1");
    assert_eq!(saved.folder_templates[0].name, "Standard");
    assert_eq!(
        saved.folder_templates[0].folders,
        ["RAW", "Selects", "JPEG"]
    );
    assert_eq!(saved.folder_templates[0].raw, "RAW");
    // 不带这两项的保存（旧界面）不动模板。
    let kept = e.svc.save_settings(settings_input(&e)).unwrap();
    assert_eq!(
        (kept.folder_templates.len(), kept.default_template.as_str()),
        (1, "t1")
    );
    // 有问题的不保存。
    let twin = FolderTemplateDto {
        id: "t2".into(),
        ..template.clone()
    };
    assert!(save(vec![template.clone(), twin], "").is_err());
    let bad = FolderTemplateDto {
        folders: vec!["a/../b".into()],
        ..template
    };
    assert!(save(vec![bad], "").is_err());
    assert!(save(Vec::new(), "t1").is_err());
    assert_eq!(e.svc.get_settings(), kept);
}
