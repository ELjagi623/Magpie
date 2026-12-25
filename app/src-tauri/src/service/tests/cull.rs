//! 服务层：选片栏目的浏览部分（第二轮 P7）。全部在临时目录和模拟平台上进行。

use super::*;
use crate::dto::cull::{CullFolderDto, CullStateDto};
use cardcopy_core::browse::write_lock;
use cardcopy_core::config::ConfigStore;
use cardcopy_core::fixture::media::{ExifSpec, VideoSpec, jpeg, raf, video};
use cardcopy_core::thumbs::service::ThumbReply;
use cardcopy_platform::identity::real_path;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;

static REQUEST: AtomicU64 = AtomicU64::new(1);

fn request() -> u64 {
    REQUEST.fetch_add(1, Ordering::SeqCst)
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// 一个项目文件夹：`104_FUJI`（JPG + RAF + MOV）和 `111D7200`（JPG）。
fn project(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    let fuji = ExifSpec::fuji("2026:11:27 10:00:00");
    write(&dir.join("104_FUJI/DSCF0001.JPG"), &jpeg(&fuji));
    write(&dir.join("104_FUJI/DSCF0001.RAF"), &raf(&fuji));
    write(
        &dir.join("104_FUJI/DSCF0002.MOV"),
        &video(&VideoSpec {
            created_unix: 1_795_000_000,
            make: Some("FUJIFILM"),
            model: Some("X-Pro3"),
            moov_at_end: false,
            data_bytes: 4096,
        }),
    );
    write(
        &dir.join("111D7200/_DSC0001.JPG"),
        &jpeg(&ExifSpec::nikon("2026:11:27 11:00:00")),
    );
    dir
}

fn root_env() -> (Env, PathBuf) {
    let e = env();
    let root = e.set_root();
    let root = real_path(&root).unwrap();
    e.svc.set_default_root(root.to_str().unwrap()).unwrap();
    (e, root)
}

fn open(e: &Env, path: &str, include_sub: bool) -> CullFolderDto {
    e.svc.open_folder(path, include_sub, request()).unwrap()
}

fn paths(folder: &CullFolderDto) -> Vec<String> {
    folder.entries.iter().map(|x| x.path.clone()).collect()
}

/// 按事件累积出来的文件列表（和界面做的一样）。
fn apply(sink: &CaptureSink, folder: &CullFolderDto) -> BTreeMap<String, Value> {
    let mut list: BTreeMap<String, Value> = folder
        .entries
        .iter()
        .map(|x| (x.path.clone(), serde_json::to_value(x).unwrap()))
        .collect();
    for event in sink.events(events::CULL_LISTING) {
        if event["generation"] != folder.generation {
            continue;
        }
        for path in event["removed"].as_array().unwrap() {
            list.remove(path.as_str().unwrap());
        }
        for key in ["added", "updated"] {
            for entry in event[key].as_array().unwrap() {
                let path = entry["path"].as_str().unwrap().to_string();
                if key == "added" || list.contains_key(&path) {
                    list.insert(path, entry.clone());
                }
            }
        }
    }
    list
}

use std::collections::BTreeMap;

/// 等到条件成立，返回用掉的时间。
fn until(limit: Duration, what: &str, mut ok: impl FnMut() -> bool) -> Duration {
    let started = Instant::now();
    while !ok() {
        assert!(started.elapsed() < limit, "没有在 {limit:?} 内等到：{what}");
        thread::sleep(Duration::from_millis(10));
    }
    started.elapsed()
}

fn tree(e: &Env, path: &str) -> Vec<(String, bool)> {
    e.svc
        .list_subdirs(path)
        .unwrap()
        .into_iter()
        .map(|d| (d.path, d.has_children))
        .collect()
}

#[test]
fn cull_tree_and_listing() {
    let (e, root) = root_env();
    project(&root, "2026.11.27 - Campus");
    write(&root.join("empty/keep.txt"), b"x");
    for hidden in ["$RECYCLE.BIN", ".cardcopy", "System Volume Information"] {
        std::fs::create_dir_all(root.join(hidden)).unwrap();
    }

    // 默认跟随拷卡的根目录。
    let storage = e.svc.storage_snapshot();
    assert!(storage.cull.follows_copy);
    assert_eq!(
        storage.cull.current.as_ref().unwrap().path,
        storage.current.as_ref().unwrap().path
    );

    // 一层一层地读。
    assert_eq!(
        tree(&e, ""),
        [
            ("2026.11.27 - Campus".to_string(), true),
            ("empty".to_string(), false)
        ]
    );
    assert_eq!(
        tree(&e, "2026.11.27 - Campus"),
        [
            ("2026.11.27 - Campus/104_FUJI".to_string(), false),
            ("2026.11.27 - Campus/111D7200".to_string(), false)
        ]
    );

    let all = open(&e, "2026.11.27 - Campus", true);
    assert!(all.complete && !all.on_card);
    assert_eq!(
        paths(&all),
        [
            "104_FUJI/DSCF0001.JPG",
            "104_FUJI/DSCF0001.RAF",
            "104_FUJI/DSCF0002.MOV",
            "111D7200/_DSC0001.JPG"
        ]
    );
    // 关掉「包含子文件夹」只列本层。
    assert!(open(&e, "2026.11.27 - Campus", false).entries.is_empty());
    assert_eq!(
        paths(&open(&e, "2026.11.27 - Campus/111D7200", false)),
        ["_DSC0001.JPG"]
    );
    assert_eq!(open(&e, "", true).entries.len(), 5);

    // 出不了根目录。
    for bad in ["..", "../x", "C:/Windows", "a\\..\\..", "/"] {
        assert!(e.svc.list_subdirs(bad).is_err(), "{bad}");
        assert!(e.svc.open_folder(bad, true, request()).is_err(), "{bad}");
    }
    // 晚到的旧请求不会盖掉新的。
    let old = request();
    let current = open(&e, "empty", true);
    assert!(e.svc.open_folder("2026.11.27 - Campus", true, old).is_err());
    assert_eq!(current.path, "empty");

    // 拍摄信息在后台补上，并换算成拍摄时间。
    let folder = open(&e, "2026.11.27 - Campus", true);
    until(Duration::from_secs(10), "拍摄信息", || {
        apply(&e.sink, &folder)
            .values()
            .all(|x| x["info_ready"] == true)
    });
    let list = apply(&e.sink, &folder);
    assert_eq!(list["104_FUJI/DSCF0001.RAF"]["camera"], "X-Pro3");
    assert!(list["104_FUJI/DSCF0001.JPG"]["taken"].is_string());
    assert_eq!(list["104_FUJI/DSCF0002.MOV"]["kind"], "video");
    assert_eq!(list["104_FUJI/DSCF0002.MOV"]["duration_ms"], 24_000);
    // 再打开：缓存里的信息直接带在列表里。
    e.svc.close_folder();
    let again = open(&e, "2026.11.27 - Campus", true);
    assert!(again.entries.iter().all(|x| x.info_ready), "{again:?}");
    assert!(
        e.tmp
            .path()
            .join("home/data/cache/catalog.sqlite")
            .is_file()
    );
}

#[test]
fn cull_listing_integrity() {
    let (e, root) = root_env();
    let dir = root.join("p");
    let spec = ExifSpec::fuji("2026:11:27 10:00:00");
    let files: [(&str, Vec<u8>); 7] = [
        ("DSCF0001.JPG", jpeg(&spec)),
        ("DSCF0001.RAF", raf(&spec)),
        ("broken.jpg", b"this is not a picture at all".to_vec()),
        ("truncated.jpg", jpeg(&spec)[..200].to_vec()),
        ("zero.jpg", Vec::new()),
        ("notes.xyz", b"??".to_vec()),
        ("sub/clip.mp4", b"not a video".to_vec()),
    ];
    for (name, data) in &files {
        write(&dir.join(name), data);
    }
    write(&dir.join("DSCF0001.xmp"), b"<x/>");
    write(&dir.join("lonely.xmp"), b"<x/>");
    // 本软件的临时文件不显示。
    write(&dir.join("DSCF0002.JPG.cardcopy-part"), b"partial");
    write(&dir.join("DSCF0001.xmp.cardcopy-tmp"), b"partial");

    let folder = open(&e, "p", true);
    let listed: BTreeSet<String> = paths(&folder).into_iter().collect();
    let expected: BTreeSet<String> = files.iter().map(|(n, _)| n.to_string()).collect();
    assert_eq!(
        listed, expected,
        "磁盘上非 sidecar 的文件一个不少、一个不多"
    );
    assert_eq!(folder.orphan_sidecars, 1);
    let entry = |list: &CullFolderDto, name: &str| {
        list.entries
            .iter()
            .find(|x| x.path == name)
            .unwrap()
            .clone()
    };
    assert_eq!(entry(&folder, "DSCF0001.RAF").sidecars, ["DSCF0001.xmp"]);
    assert!(entry(&folder, "DSCF0001.JPG").sidecars.is_empty());
    assert_eq!(
        entry(&folder, "zero.jpg").problem.as_deref(),
        Some("cull.problem.empty")
    );
    assert_eq!(
        entry(&folder, "notes.xyz").problem.as_deref(),
        Some("cull.problem.unsupported")
    );
    until(Duration::from_secs(10), "损坏文件的原因", || {
        let list = apply(&e.sink, &folder);
        list["broken.jpg"]["problem"] == "cull.problem.bad_header"
            && list.values().all(|x| x["info_ready"] == true)
    });

    // 要缩略图时才发现解不开的：原因也补进列表，文件仍然在。
    let thumb = |name: &str| {
        let (tx, rx) = channel();
        let id = entry(&folder, name).id;
        e.svc.thumbnail(
            id,
            256,
            Box::new(move |reply| {
                let _ = tx.send(reply);
            }),
        );
        rx.recv_timeout(Duration::from_secs(30)).unwrap()
    };
    assert!(matches!(thumb("DSCF0001.JPG"), ThumbReply::Image(_)));
    assert!(matches!(thumb("DSCF0001.RAF"), ThumbReply::Image(_)));
    let ThumbReply::Failed(err) = thumb("truncated.jpg") else {
        panic!("截断的文件应当给出失败原因");
    };
    assert_eq!(err.code, "thumb.decode_failed");
    until(Duration::from_secs(5), "缩略图失败原因", || {
        apply(&e.sink, &folder)["truncated.jpg"]["problem"] == "thumb.decode_failed"
    });
    assert_eq!(apply(&e.sink, &folder).len(), files.len());
    // 不认识的号拿不到任何东西。
    let (tx, rx) = channel();
    e.svc.thumbnail(
        12345,
        256,
        Box::new(move |reply| {
            let _ = tx.send(reply);
        }),
    );
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        ThumbReply::Cancelled
    );

    // 关掉再打开：记得上次生成失败过，这次的列表里照样标出原因。
    e.svc.close_folder();
    let again = open(&e, "p", true);
    let id = entry(&again, "truncated.jpg").id;
    let (tx, rx) = channel();
    e.svc.thumbnail(
        id,
        256,
        Box::new(move |reply| {
            let _ = tx.send(reply);
        }),
    );
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30)).unwrap(),
        ThumbReply::Failed(_)
    ));
    until(
        Duration::from_secs(5),
        "重新打开后的失败原因",
        || apply(&e.sink, &again)["truncated.jpg"]["problem"] == "thumb.decode_failed",
    );
}

#[test]
fn cull_watch() {
    let (e, root) = root_env();
    project(&root, "A");
    let two = Duration::from_secs(2);
    let folder = open(&e, "", true);
    assert_eq!(folder.entries.len(), 4);
    let names = || -> BTreeSet<String> { apply(&e.sink, &folder).into_keys().collect() };

    // 新增。
    write(
        &root.join("A/104_FUJI/DSCF0009.JPG"),
        &jpeg(&ExifSpec::fuji("2026:11:27 12:00:00")),
    );
    let took = until(two, "新增", || {
        names().contains("A/104_FUJI/DSCF0009.JPG")
    });
    println!("新增用时 {took:?}");
    let old_id = apply(&e.sink, &folder)["A/104_FUJI/DSCF0009.JPG"]["id"].clone();

    // 内容变化换新号。
    write(
        &root.join("A/104_FUJI/DSCF0009.JPG"),
        &[0xFF, 0xD8, 0xFF, 0xD9, 0, 0],
    );
    until(two, "内容变化", || {
        let now = &apply(&e.sink, &folder)["A/104_FUJI/DSCF0009.JPG"];
        now["size"] == 6 && now["id"] != old_id
    });

    // 只多了 sidecar：号不变。
    let id = apply(&e.sink, &folder)["A/104_FUJI/DSCF0001.RAF"]["id"].clone();
    write(&root.join("A/104_FUJI/DSCF0001.xmp"), b"<x/>");
    until(two, "sidecar", || {
        apply(&e.sink, &folder)["A/104_FUJI/DSCF0001.RAF"]["sidecars"][0] == "DSCF0001.xmp"
    });
    assert_eq!(apply(&e.sink, &folder)["A/104_FUJI/DSCF0001.RAF"]["id"], id);

    // 改名、删除。
    std::fs::rename(
        root.join("A/104_FUJI/DSCF0009.JPG"),
        root.join("A/104_FUJI/renamed.JPG"),
    )
    .unwrap();
    let took = until(two, "改名", || {
        let now = names();
        now.contains("A/104_FUJI/renamed.JPG") && !now.contains("A/104_FUJI/DSCF0009.JPG")
    });
    println!("改名用时 {took:?}");
    // 只改大小写：界面按路径认文件，要看到新的写法、旧的消失。
    std::fs::rename(
        root.join("A/104_FUJI/renamed.JPG"),
        root.join("A/104_FUJI/Renamed.jpg"),
    )
    .unwrap();
    until(two, "只改大小写", || {
        let now = names();
        now.contains("A/104_FUJI/Renamed.jpg") && !now.contains("A/104_FUJI/renamed.JPG")
    });
    std::fs::rename(
        root.join("A/104_FUJI/Renamed.jpg"),
        root.join("A/104_FUJI/renamed.JPG"),
    )
    .unwrap();
    until(two, "改回大小写", || {
        names().contains("A/104_FUJI/renamed.JPG")
    });
    std::fs::remove_file(root.join("A/104_FUJI/renamed.JPG")).unwrap();
    until(two, "删除", || {
        !names().contains("A/104_FUJI/renamed.JPG")
    });

    // 像刚拷进来一个新项目：树和列表都要跟上。
    let before = e.sink.events(events::CULL_TREE_CHANGED).len();
    project(&root, "B new project");
    let took = until(two, "新项目", || {
        names().len() == 8
            && e.sink
                .events(events::CULL_TREE_CHANGED)
                .iter()
                .skip(before)
                .any(|v| v["paths"].as_array().unwrap().iter().any(|p| p == ""))
    });
    println!("新项目用时 {took:?}");
    assert!(tree(&e, "").iter().any(|(p, _)| p == "B new project"));

    // 临时文件不出现。
    write(&root.join("A/x.cardcopy-part"), b"1");
    thread::sleep(Duration::from_millis(1200));
    assert!(!names().iter().any(|n| n.ends_with(".cardcopy-part")));

    // 不含子文件夹时，本层的变化照样反映。
    let flat = open(&e, "A/111D7200", false);
    write(&root.join("A/111D7200/new.jpg"), b"x");
    until(two, "本层新增", || {
        apply(&e.sink, &flat).contains_key("new.jpg")
    });
    // 打开的文件夹被删掉：告诉界面。
    std::fs::remove_dir_all(root.join("A/111D7200")).unwrap();
    let closed = e
        .sink
        .wait_for(events::CULL_CLOSED, |v| v["generation"] == flat.generation);
    assert_eq!(closed["reason"], "gone");

    // 关掉之后不再占着根目录：可以改名。
    e.svc.close_folder();
    let moved = root.with_file_name("Photos-moved");
    until(Duration::from_secs(10), "监视已放开", || {
        std::fs::rename(&root, &moved).is_ok()
    });
}

#[test]
fn cull_releases_the_disk_when_the_location_changes() {
    let (e, root) = root_env();
    project(&root, "A");
    let other = e.tmp.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let folder = open(&e, "", true);
    // 选片换到别处：原来根目录上的监视马上放开。
    e.svc.set_cull_root(other.to_str().unwrap()).unwrap();
    let closed = e.sink.wait_for(events::CULL_CLOSED, |v| {
        v["generation"] == folder.generation
    });
    assert_eq!(closed["reason"], "root");
    let moved = root.with_file_name("Photos-moved");
    until(Duration::from_secs(10), "监视已放开", || {
        std::fs::rename(&root, &moved).is_ok()
    });
}

/// 外置盘拔掉：只靠存储状态轮询，选片就关掉打开的文件夹、放开对那块盘的监视。
#[test]
fn cull_releases_an_unplugged_disk() {
    let e = env();
    let base = real_path(e.tmp.path()).unwrap();
    let disk = base.join("E");
    project(&disk.join("Photos"), "A");
    e.platform.insert(cardcopy_platform::VolumeInfo {
        volume_guid: Some(r"\?Volume{disk-cull}\".into()),
        ..MockPlatform::fixed(&disk, "BACKUP", 0x5150)
    });
    e.svc
        .set_default_root(disk.join("Photos").to_str().unwrap())
        .unwrap();
    let folder = open(&e, "", true);
    assert_eq!(folder.entries.len(), 4);
    // 监视开着时，「盘」的上级目录改不了名（这就是系统报「设备正在使用」的情形）。
    let away = base.join("shelf");
    assert!(std::fs::rename(&disk, &away).is_err());

    e.platform.remove(&disk);
    let storage = e.svc.poll_storage();
    assert_ne!(storage.cull.current.unwrap().state, "connected");
    let closed = e.sink.wait_for(events::CULL_CLOSED, |v| {
        v["generation"] == folder.generation
    });
    assert_eq!(closed["reason"], "root");
    until(Duration::from_secs(10), "监视已放开", || {
        std::fs::rename(&disk, &away).is_ok()
    });
    // 断开期间不能浏览，也不会自己建出原来的目录。
    assert!(e.svc.list_subdirs("").is_err());
    assert!(e.svc.open_folder("", true, request()).is_err());
    assert!(!disk.exists());
}

#[test]
fn cull_state_persist() {
    let (e, root) = root_env();
    project(&root, "A");
    let fresh = e.svc.get_ui_state();
    assert!(fresh.include_sub, "默认包含子文件夹");
    assert_eq!(fresh.folder, "");
    let saved = CullStateDto {
        folder: "A/104_FUJI".into(),
        expanded: vec!["A".into()],
        include_sub: false,
        view: "grid".into(),
        sort: "capture".into(),
        sort_desc: false,
        thumb_size: 232,
        info_panel: false,
        filter_panel: false,
    };
    e.svc.save_ui_state(saved.clone()).unwrap();

    // 重启（同一个数据目录和配置）。
    let restart = |e: &Env| {
        let paths = AppPaths::in_dir(e.tmp.path().join("home"));
        let (config, _) = ConfigStore::new(&paths.config_file).load().unwrap();
        AppService::new(paths, config, e.platform.clone(), e.sink.clone())
    };
    let svc = restart(&e);
    assert_eq!(svc.get_ui_state(), saved);

    // 选片改根目录：拷卡的目标不变。
    let other = e.tmp.path().join("other");
    std::fs::create_dir_all(other.join("old shoots")).unwrap();
    let copy_before = svc.storage_snapshot().current;
    let copy_target = svc.preview_target("P", "2026-12-01").path;
    let after = svc.set_cull_root(other.to_str().unwrap()).unwrap();
    assert!(!after.cull.follows_copy);
    assert_ne!(
        after.cull.current.as_ref().unwrap().path,
        copy_before.as_ref().unwrap().path
    );
    assert_eq!(after.current, copy_before);
    assert_eq!(svc.preview_target("P", "2026-12-01").path, copy_target);
    assert_eq!(svc.list_subdirs("").unwrap()[0].name, "old shoots");
    // 换了根目录，上次的文件夹不再适用；其它偏好保留。
    let switched = svc.get_ui_state();
    assert_eq!((switched.folder.as_str(), switched.thumb_size), ("", 232));
    assert!(switched.expanded.is_empty() && !switched.include_sub);
    // 改拷卡的根目录不影响已经独立的选片根目录。
    svc.set_default_root(root.to_str().unwrap()).unwrap();
    assert!(!restart(&e).storage_snapshot().cull.follows_copy);
    // 改回跟随，原来的位置又能恢复。
    let back = svc.follow_copy_root().unwrap();
    assert_eq!(back.cull.current.unwrap().path, back.current.unwrap().path);
    assert_eq!(svc.get_ui_state(), saved);
}

#[test]
fn cull_write_lock() {
    let (e, root) = root_env();
    let old = project(&root, "old project");
    let card_dir = e.fake_card("big", 150, 2 * 1024 * 1024);
    let card = e.svc.add_virtual_card(card_dir.to_str().unwrap()).unwrap();
    let target = root.join("2026.10.1 - Big");
    assert_eq!(e.svc.write_lock(&target.join("a.jpg")), None);

    e.svc
        .start_copy(&card.key, "Big", "2026-10-1", false, None)
        .unwrap();
    // 任务期间：目标文件夹里面的、目标本身、包含它的根目录都锁着；别的项目不受影响。
    let inside = e.svc.write_lock(&target.join("DCIM/100TEST/DSC00001.xmp"));
    let itself = e.svc.write_lock(&target);
    let above = e.svc.write_lock(&root);
    let other = e.svc.write_lock(&old.join("104_FUJI/DSCF0001.RAF"));
    let through_ui = e.svc.is_write_locked("2026.10.1 - Big").unwrap();
    assert!(e.svc.job_running(), "查询时任务必须还在进行");
    assert_eq!(inside, Some(write_lock::code::JOB));
    assert_eq!(itself, Some(write_lock::code::JOB));
    assert_eq!(above, Some(write_lock::code::JOB));
    assert_eq!(other, None);
    assert!(through_ui.locked && through_ui.reason.is_some());
    // 素材卡上的东西任何时候都锁着。
    assert_eq!(
        e.svc
            .write_lock(&card_dir.join("DCIM/100TEST/DSC00001.JPG")),
        Some(write_lock::code::CARD)
    );
    e.svc.cancel_copy().unwrap();
    e.finished();
    // 任务结束就放开。
    assert_eq!(e.svc.write_lock(&target.join("a.jpg")), None);
    assert!(!e.svc.is_write_locked("2026.10.1 - Big").unwrap().locked);
    assert_eq!(
        e.svc.write_lock(&card_dir.join("DCIM/new.xmp")),
        Some(write_lock::code::CARD)
    );

    // 自动识别出的真实卡：整个卷都锁着（包括还不存在的路径）。
    let sd = e.fake_card("sd", 2, 4096);
    e.platform
        .insert(MockPlatform::removable(&sd, "SONY", 0x1234));
    // 写保护查询自己会刷新卡列表，刚插上的也认得。
    assert_eq!(
        e.svc.write_lock(&sd.join("anything/new.xmp")),
        Some(write_lock::code::CARD)
    );
    e.platform.remove(&sd);
    assert_eq!(e.svc.write_lock(&sd.join("anything/new.xmp")), None);
}

#[test]
fn cull_on_a_card_is_read_only_and_released_before_eject() {
    let (e, _root) = root_env();
    let sd = real_path(&e.fake_card("sd", 3, 4096)).unwrap();
    e.platform
        .insert(MockPlatform::removable(&sd, "SONY", 0x1234));
    e.svc.poll_cards();
    let key = e.svc.card_list()[0].key.clone();
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 6);
    let snapshot = |dir: &Path| {
        let mut out = BTreeSet::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(d) = pending.pop() {
            for item in std::fs::read_dir(&d).unwrap() {
                let item = item.unwrap();
                if item.file_type().unwrap().is_dir() {
                    pending.push(item.path());
                }
                let meta = item.metadata().unwrap();
                // 目录的修改时间 NTFS 是延后写进上级目录项的，只比文件的。
                let (len, modified) = if meta.is_dir() {
                    (0, std::time::SystemTime::UNIX_EPOCH)
                } else {
                    (meta.len(), meta.modified().unwrap())
                };
                out.insert((item.path(), len, modified));
            }
        }
        out
    };
    let before = snapshot(&sd);
    e.svc.set_cull_root(sd.to_str().unwrap()).unwrap();
    let folder = open(&e, "", true);
    assert!(folder.on_card);
    assert_eq!(snapshot(&sd), before, "浏览不往卡上写任何东西");
    // 弹出前先关掉卡上的文件夹。
    e.svc.eject_card(&key).unwrap();
    let closed = e.sink.wait_for(events::CULL_CLOSED, |v| {
        v["generation"] == folder.generation
    });
    assert_eq!(closed["reason"], "card");
    assert_eq!(snapshot(&sd), before);
}
