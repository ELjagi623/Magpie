//! 项目文件夹结构：默认平铺不丢文件、按相机 / 类型归入子文件夹、空文件夹的建立与取消。

mod p3_common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cardcopy_core::config::Config;
use cardcopy_core::control::CopyControl;
use cardcopy_core::fixture::media::{ExifSpec, jpeg, put, raf};
use cardcopy_core::grouping::Grouping;
use cardcopy_core::import::{
    CopyOutcome, FaultInjection, ImportEvent, ImportOptions, ImportReport, Phase, run_import,
    run_import_controlled,
};
use cardcopy_core::manifest;
use cardcopy_core::plan::{Assign, CopyPlan, scan_for_copy};
use cardcopy_core::structure::{FileType, Route, Structure, camera_folders, count_sources};
use p3_common::Env;

/// 富士 104、105 两个文件夹里编号重复（计数器进位后从头再来），另有一台尼康。
fn two_cameras(card: &Path) {
    let day1 = |n: u32| ExifSpec::fuji(&format!("2026:12:13 10:00:{n:02}"));
    let day2 = |n: u32| ExifSpec::fuji(&format!("2026:12:14 10:00:{n:02}"));
    for n in 1..=2 {
        for (dir, s) in [("104_FUJI", day1(n)), ("105_FUJI", day2(n))] {
            let rel = |ext| format!("DCIM/{dir}/DSCF{n:04}.{ext}");
            put(card, &rel("RAF"), &raf(&s), 5000).unwrap();
            put(card, &rel("JPG"), &jpeg(&s), 3000).unwrap();
        }
    }
    let nikon = ExifSpec::nikon("2026:12:14 11:00:00");
    put(card, "DCIM/100NIKON/DSC_0001.JPG", &jpeg(&nikon), 2000).unwrap();
    put(card, "DCIM/104_FUJI/DSCF0001.xmp", b"<x/>", 0).unwrap();
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy();
                out.insert(rel.replace('\\', "/"), fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn names(dir: &Path) -> Vec<String> {
    files(dir).into_keys().collect()
}

struct Task {
    plan: CopyPlan,
    opts: ImportOptions,
    project: PathBuf,
}

fn task(env: &Env, structure: Option<&Structure>) -> Task {
    let project = env.storage().join("2026.12.14 - Gala");
    let mut opts = env.opts();
    if !project.exists() {
        fs::create_dir_all(&project).unwrap();
        opts.new_targets.push(project.clone());
    }
    let mut plan = scan_for_copy(&env.card(), &opts.rules, &env.platform)
        .unwrap()
        .into_plan(vec![project.clone()], &opts, |_| Assign::Target(0))
        .unwrap();
    if let Some(s) = structure {
        s.place(&env.grouping("+08:00")).apply(&mut plan).unwrap();
    }
    Task {
        plan,
        opts,
        project,
    }
}

impl Task {
    fn run(&self, env: &Env) -> cardcopy_core::Result<ImportReport> {
        run_import(
            &env.card(),
            &self.plan,
            &self.opts,
            &env.platform,
            &mut |_| {},
            &AtomicBool::new(false),
        )
    }
}

fn route(camera: Option<&str>, kind: Option<FileType>, folder: &str) -> Route {
    Route {
        camera: camera.map(Into::into),
        date: None,
        kind,
        folder: folder.into(),
    }
}

/// 按相机分文件夹，富士再按类型分，另有一个空的 Selects。
fn by_camera(g: &Grouping) -> Structure {
    let folders = camera_folders(g.cameras());
    let mut routes = vec![route(None, None, "")];
    for (c, folder) in g.cameras().iter().zip(folders) {
        let Some(folder) = folder else { continue };
        routes.push(route(Some(&c.key), None, &folder));
        if folder == "Fuji" {
            routes.push(route(Some(&c.key), Some(FileType::Raw), "Fuji/RAW"));
            routes.push(route(Some(&c.key), Some(FileType::Jpeg), "Fuji/JPEG"));
        }
    }
    Structure::new(&["Selects/Web".into()], routes).unwrap()
}

/// 默认设置下的环境（共用的 `Env` 固定用卡内目录结构）。
fn flat_env() -> Env {
    let mut env = Env::new();
    env.cfg.layout = Config::default().layout;
    env
}

fn dual() -> Env {
    let env = flat_env();
    two_cameras(&env.card_dir());
    env
}

/// 计数器进位：两个相机文件夹合到一起，一个文件都不少，RAW 和 JPG 用同一个后缀。
#[test]
fn camera_folders_are_merged_without_losing_files() {
    let env = dual();
    let t = task(&env, None);
    assert!(t.run(&env).unwrap().all_verified());
    let local = files(&t.project);
    assert_eq!(
        local.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "DSCF0001.JPG",
            "DSCF0001.RAF",
            "DSCF0001.xmp",
            "DSCF0001_1.JPG",
            "DSCF0001_1.RAF",
            "DSCF0002.JPG",
            "DSCF0002.RAF",
            "DSCF0002_1.JPG",
            "DSCF0002_1.RAF",
            "DSC_0001.JPG",
        ]
    );
    let card = files(&env.card_dir());
    let contents = |m: &BTreeMap<String, Vec<u8>>| m.values().cloned().collect::<BTreeSet<_>>();
    assert_eq!(contents(&local), contents(&card), "内容全部都在");
    for ext in ["JPG", "RAF"] {
        assert_eq!(
            local[&format!("DSCF0001_1.{ext}")],
            card[&format!("DCIM/105_FUJI/DSCF0001.{ext}")],
            "带后缀的一对是同一次拍摄"
        );
    }

    // 再拷一次：全部认得出是拷过的，不多出文件。
    let again = task(&env, None).run(&env).unwrap();
    assert!(again.all_verified());
    assert_eq!(names(&t.project).len(), 10);
}

/// 一次只有 RAW、另一次只有 JPG：不能凑成一对。
#[test]
fn different_shots_never_share_a_name() {
    let env = flat_env();
    let card = env.card_dir();
    let a = ExifSpec::fuji("2026:12:13 10:00:00");
    let b = ExifSpec::fuji("2026:12:14 10:00:00");
    put(&card, "DCIM/104_FUJI/DSCF0001.RAF", &raf(&a), 0).unwrap();
    put(&card, "DCIM/105_FUJI/DSCF0001.JPG", &jpeg(&b), 0).unwrap();
    let t = task(&env, None);
    assert!(t.run(&env).unwrap().all_verified());
    assert_eq!(names(&t.project), ["DSCF0001.RAF", "DSCF0001_1.JPG"]);
}

#[test]
fn sources_are_split_by_camera_day_and_type() {
    let env = dual();
    let g = env.grouping("+08:00");
    assert_eq!(
        camera_folders(g.cameras())
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        ["Fuji", "Nikon"]
    );
    let sources = count_sources(&g, &|_| false, &|_| true);
    let total: usize = sources.values().map(|n| n.files).sum();
    assert_eq!(total, g.files().len());
    let of = |label: &str, day: &str, kind| -> usize {
        sources
            .iter()
            .filter(|(o, _)| {
                g.cameras()[o.camera].label.contains(label)
                    && o.date.to_string() == day
                    && o.kind == kind
            })
            .map(|(_, n)| n.files)
            .sum()
    };
    // XMP 读不出相机和类型：跟着同一次拍摄的 RAW。
    assert_eq!(of("X-Pro3", "2026-12-13", FileType::Raw), 3);
    assert_eq!(of("X-Pro3", "2026-12-13", FileType::Jpeg), 2);
    assert_eq!(of("X-Pro3", "2026-12-14", FileType::Raw), 2);
    assert_eq!(of("NIKON", "2026-12-14", FileType::Jpeg), 1);
}

#[test]
fn files_go_to_their_folders_and_empty_folders_are_created() {
    let env = dual();
    let s = by_camera(&env.grouping("+08:00"));
    let t = task(&env, Some(&s));
    let report = t.run(&env).unwrap();
    assert!(report.all_verified());
    assert_eq!(
        names(&t.project),
        [
            "Fuji/JPEG/DSCF0001.JPG",
            "Fuji/JPEG/DSCF0001_1.JPG",
            "Fuji/JPEG/DSCF0002.JPG",
            "Fuji/JPEG/DSCF0002_1.JPG",
            "Fuji/RAW/DSCF0001.RAF",
            "Fuji/RAW/DSCF0001.xmp",
            "Fuji/RAW/DSCF0001_1.RAF",
            "Fuji/RAW/DSCF0002.RAF",
            "Fuji/RAW/DSCF0002_1.RAF",
            "Nikon/DSC_0001.JPG",
        ],
        "分开放的 RAW 和 JPG 后缀也一致"
    );
    assert!(t.project.join("Selects/Web").is_dir());
    let sessions = manifest::list(&env.root.join("data")).unwrap();
    assert_eq!(sessions[0].1.layout, "custom");

    // 换成平铺再追加：拷过的认得出来，不重复拷。
    let flat = task(&env, None).run(&env).unwrap();
    assert!(flat.all_verified());
    assert_eq!(names(&t.project).len(), 10);
}

#[test]
fn cancelling_removes_created_folders_and_keeps_existing_ones() {
    let env = dual();
    let project = env.storage().join("2026.12.14 - Gala");
    fs::create_dir_all(project.join("Selects")).unwrap();
    fs::write(project.join("notes.txt"), "mine").unwrap();
    let s = by_camera(&env.grouping("+08:00"));
    let t = task(&env, Some(&s));
    let control = CopyControl::new();
    let outcome = run_import_controlled(
        &env.card(),
        &t.plan,
        &t.opts,
        &env.platform,
        &mut |e| {
            if *e == ImportEvent::PhaseStarted(Phase::Verifying) {
                assert!(project.join("Selects/Web").is_dir());
                control.cancel();
            }
        },
        &control,
    )
    .unwrap();
    let CopyOutcome::Discarded(report) = outcome else {
        panic!("应当按取消处理")
    };
    assert_eq!((report.deleted_files, report.kept.len()), (10, 0));
    assert_eq!(names(&project), ["notes.txt"]);
    assert!(project.join("Selects").is_dir(), "本来就有的空文件夹不删");
    assert!(!project.join("Selects/Web").exists());
    assert!(!project.join("Fuji").exists());
}

/// 还没写任何文件就失败：建好的空子文件夹收走，原有的不动。
#[test]
fn a_failed_start_leaves_no_empty_folders() {
    let env = dual();
    let s = by_camera(&env.grouping("+08:00"));
    let mut t = task(&env, Some(&s));
    let faults = FaultInjection::default();
    faults
        .disk_full_after
        .store(0, std::sync::atomic::Ordering::Relaxed);
    t.opts.faults = Some(Arc::new(faults));
    assert!(t.run(&env).is_err());
    assert_eq!(fs::read_dir(&t.project).unwrap().count(), 0);
}

#[test]
fn a_file_without_a_destination_is_refused() {
    let env = dual();
    let g = env.grouping("+08:00");
    let fuji = g
        .cameras()
        .iter()
        .find(|c| c.label.contains("X-Pro3"))
        .unwrap();
    let s = Structure::new(&[], vec![route(Some(&fuji.key), None, "Fuji")]).unwrap();
    let mut t = task(&env, None);
    let before = t.plan.clone();
    let err = s.place(&g).apply(&mut t.plan).unwrap_err().to_string();
    assert!(err.contains("DSC_0001.JPG"), "{err}");
    assert_eq!(t.plan, before);
}
