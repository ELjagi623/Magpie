//! 服务层：全屏预览、视频、已有标记和相关状态（第二轮 P8）。全部在临时目录和模拟平台上
//! 进行；视频「用系统播放器打开」只记录在模拟平台里，不启动任何程序。

use super::*;
use crate::dto::cull::{CullEntryDto, CullFolderDto, CullStateDto};
use cardcopy_core::fixture::media::{ExifSpec, VideoSpec, jpeg, raf, video};
use cardcopy_core::viewer::service::{ViewReply, Want};
use cardcopy_platform::identity::real_path;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;

static REQUEST: AtomicU64 = AtomicU64::new(1_000_000);

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn with_xmp(mut jpeg: Vec<u8>, attrs: &str) -> Vec<u8> {
    let packet = format!(
        "http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" {attrs}/>\
         </rdf:RDF></x:xmpmeta>"
    );
    let mut segment = vec![0xFF, 0xE1];
    segment.extend((packet.len() as u16 + 2).to_be_bytes());
    segment.extend(packet.as_bytes());
    jpeg.splice(2..2, segment);
    jpeg
}

fn setup() -> (Env, PathBuf) {
    let e = env();
    let root = e.set_root();
    let root = real_path(&root).unwrap();
    e.svc.set_default_root(root.to_str().unwrap()).unwrap();
    let dir = root.join("shoot");
    let fuji = ExifSpec::fuji("2026:11:27 10:00:00");
    write(
        &dir.join("DSCF0001.JPG"),
        &with_xmp(jpeg(&fuji), "xmp:Rating=\"3\" xmp:Label=\"Select\""),
    );
    write(&dir.join("DSCF0001.RAF"), &raf(&fuji));
    write(
        &dir.join("DSCF0002.MOV"),
        &video(&VideoSpec {
            created_unix: 1_795_000_000,
            make: Some("FUJIFILM"),
            model: Some("X-Pro3"),
            moov_at_end: false,
            data_bytes: 4096,
        }),
    );
    write(&dir.join("notes.txt"), b"not media");
    write(&root.join("other/x.txt"), b"x");
    (e, root)
}

fn open(e: &Env, path: &str) -> CullFolderDto {
    e.svc
        .open_folder(path, true, REQUEST.fetch_add(1, Ordering::SeqCst))
        .unwrap()
}

/// 等拍摄信息读完，返回按事件更新过的条目。
fn read_all(e: &Env, folder: &CullFolderDto) -> BTreeMap<String, Value> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let mut list: BTreeMap<String, Value> = folder
            .entries
            .iter()
            .map(|x| (x.path.clone(), serde_json::to_value(x).unwrap()))
            .collect();
        for event in e.sink.events(events::CULL_LISTING) {
            if event["generation"] == folder.generation {
                for entry in event["updated"].as_array().unwrap() {
                    list.insert(entry["path"].as_str().unwrap().to_string(), entry.clone());
                }
            }
        }
        if list.values().all(|x| x["info_ready"] == true) {
            return list;
        }
        assert!(Instant::now() < end, "拍摄信息没读完");
        thread::sleep(Duration::from_millis(10));
    }
}

use std::collections::BTreeMap;

fn entry<'a>(folder: &'a CullFolderDto, name: &str) -> &'a CullEntryDto {
    folder.entries.iter().find(|x| x.name == name).unwrap()
}

fn view(e: &Env, id: u64, want: Want) -> ViewReply {
    let (tx, rx) = channel();
    e.svc.viewer_image(
        id,
        want,
        Box::new(move |reply| {
            let _ = tx.send(reply);
        }),
    );
    rx.recv_timeout(Duration::from_secs(30))
        .expect("回调一定会调用")
}

#[test]
fn p8_entries_carry_marks_and_capture_info() {
    let (e, _root) = setup();
    let folder = open(&e, "shoot");
    let list = read_all(&e, &folder);
    let jpg = &list["DSCF0001.JPG"];
    assert_eq!(jpg["rating"], 3);
    assert_eq!(jpg["rejected"], false);
    assert_eq!(jpg["label"], "Select");
    assert_eq!(jpg["label_color"], "red", "Bridge 的默认名认作红色");
    assert_eq!(jpg["camera"], "X-Pro3");
    assert!(jpg["taken"].is_string());
    assert_eq!(list["notes.txt"]["rating"], Value::Null);
}

#[test]
fn p8_viewer_images_only_come_from_the_open_folder() {
    let (e, _root) = setup();
    let folder = open(&e, "shoot");
    read_all(&e, &folder);
    let jpg = entry(&folder, "DSCF0001.JPG").id;
    let raw = entry(&folder, "DSCF0001.RAF").id;
    e.svc.viewer_focus(folder.generation, &[jpg, raw], 1920);
    let ViewReply::Screen(data) = view(&e, jpg, Want::Screen(1920)) else {
        panic!("适应屏幕的图");
    };
    assert!(data.starts_with(&[0xFF, 0xD8]));
    let source = e.svc.full_source(jpg).unwrap();
    assert_eq!((source.source, source.note_code), ("original", None));
    // RAF 的内嵌预览够不够清晰取决于内容，但一定给得出一张图。
    let source = e.svc.full_source(raw).unwrap();
    assert!(source.width > 0 && source.height > 0);
    // 视频和别的文件不出图；不认识的号直接取消。
    let mov = entry(&folder, "DSCF0002.MOV").id;
    assert!(matches!(view(&e, mov, Want::Full), ViewReply::Failed(_)));
    assert!(matches!(view(&e, 1, Want::Full), ViewReply::Cancelled));
    assert!(e.svc.full_source(1).is_err());
    // 换了文件夹，之前的号作废。
    open(&e, "other");
    assert!(matches!(view(&e, jpg, Want::Full), ViewReply::Cancelled));
    assert!(matches!(
        view(&e, jpg, Want::Screen(1920)),
        ViewReply::Cancelled
    ));
    e.svc.close_folder();
    assert!(matches!(view(&e, raw, Want::Full), ViewReply::Cancelled));
}

#[test]
fn p8_video_paths_are_given_only_for_videos() {
    let (e, root) = setup();
    let folder = open(&e, "shoot");
    let mov = entry(&folder, "DSCF0002.MOV").id;
    let expected = root.join("shoot").join("DSCF0002.MOV");
    assert_eq!(e.svc.video_source(mov).unwrap(), expected);
    for other in ["DSCF0001.JPG", "DSCF0001.RAF", "notes.txt"] {
        let id = entry(&folder, other).id;
        assert!(e.svc.video_source(id).is_err(), "{other}");
        assert!(e.svc.open_externally(id).is_err(), "{other}");
    }
    assert!(e.platform.opened.lock().unwrap().is_empty());
    e.svc.open_externally(mov).unwrap();
    assert_eq!(
        *e.platform.opened.lock().unwrap(),
        std::slice::from_ref(&expected)
    );
    // 文件没了、文件夹关了。
    e.svc.close_folder();
    assert!(e.svc.video_source(mov).is_err());
    assert!(e.svc.open_externally(mov).is_err());
    assert_eq!(e.platform.opened.lock().unwrap().len(), 1);
}

#[test]
fn p8_time_settings_resend_taken_times() {
    let (e, _root) = setup();
    e.svc.set_display_tz(Some("-06:00")).unwrap();
    let folder = open(&e, "shoot");
    let before = read_all(&e, &folder)["DSCF0001.JPG"].clone();
    assert!(before["taken"].is_string());
    e.svc.set_display_tz(Some("+03:00")).unwrap();
    let after = e.sink.wait_for(events::CULL_LISTING, |v| {
        v["generation"] == folder.generation
            && v["kind"] == "info"
            && v["updated"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|x| x["path"] == "DSCF0001.JPG" && x["taken"] != before["taken"])
            })
    });
    assert_eq!(after["removed"].as_array().unwrap().len(), 0);
}

#[test]
fn p8_view_state_is_remembered() {
    let (e, _root) = setup();
    let mut state: CullStateDto = e.svc.get_ui_state();
    assert_eq!(
        (state.view.as_str(), state.sort.as_str(), state.sort_desc),
        ("grid", "capture", false)
    );
    assert!(!state.info_panel && !state.filter_panel);
    state.view = "loupe".into();
    state.sort = "rating".into();
    state.sort_desc = true;
    state.info_panel = true;
    state.filter_panel = true;
    e.svc.save_ui_state(state.clone()).unwrap();
    assert_eq!(e.svc.get_ui_state(), state);
}
