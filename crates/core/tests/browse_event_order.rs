//! 打开着的文件夹发出的事件顺序（第二轮 P8 修的竞争）：监视线程发「有变化」，读取线程发
//! 「信息补上了」。后者讲的是前者带来的新内容，**绝不能先到**，否则界面会拿旧内容盖掉新
//! 内容（`.xmp` 里的标记改了看不到），或把新文件的信息当成不认识的文件丢掉。
//!
//! 复现办法：让「有变化」的回调故意慢一点。

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_core::browse::Entry;
use cardcopy_core::browse::session::{BrowseEvent, BrowseOptions, Browser, OpenRequest};
use cardcopy_core::fixture::media::{ExifSpec, jpeg, raf};
use cardcopy_core::thumbs::cache::ThumbCache;

/// 和界面一样按事件到达的顺序拼出列表。
type Seen = Arc<Mutex<BTreeMap<String, Entry>>>;

fn apply(seen: &Seen, event: BrowseEvent) {
    let mut list = seen.lock().unwrap();
    match event {
        BrowseEvent::Added { entries, .. } => {
            for e in entries {
                list.insert(e.rel.clone(), e);
            }
        }
        BrowseEvent::Changed {
            added,
            updated,
            removed,
            ..
        } => {
            for rel in removed {
                list.remove(&rel);
            }
            for e in added.into_iter().chain(updated) {
                list.insert(e.rel.clone(), e);
            }
        }
        BrowseEvent::Info { entries, .. } => {
            for e in entries {
                if list.contains_key(&e.rel) {
                    list.insert(e.rel.clone(), e);
                }
            }
        }
        BrowseEvent::Tree { .. } | BrowseEvent::Gone { .. } => {}
    }
}

fn xmp(rating: u8) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
         xmp:Rating=\"{rating}\"/></rdf:RDF></x:xmpmeta>"
    )
}

#[test]
fn info_never_arrives_before_the_change_it_describes() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("shoot");
    fs::create_dir_all(&folder).unwrap();
    let shot = ExifSpec::fuji("2026:11:27 10:00:00");
    fs::write(folder.join("a.RAF"), raf(&shot)).unwrap();
    let seen: Seen = Arc::default();
    let data = tmp.path().join("data");
    let sink = Arc::clone(&seen);
    let browser = Browser::new(
        &data,
        Arc::new(ThumbCache::new(&data, 1 << 20)),
        BrowseOptions::default(),
        Arc::new(move |event| {
            if matches!(event, BrowseEvent::Changed { .. }) {
                thread::sleep(Duration::from_millis(250));
            }
            apply(&sink, event);
        }),
    );
    let opened = browser
        .open(OpenRequest {
            folder: folder.clone(),
            include_sub: true,
            watch_root: Some(folder.clone()),
        })
        .unwrap();
    for e in opened.entries {
        seen.lock().unwrap().entry(e.rel.clone()).or_insert(e);
    }
    let converge = |what: &str, ok: &dyn Fn(&BTreeMap<String, Entry>) -> bool| {
        let end = Instant::now() + Duration::from_secs(8);
        while !ok(&seen.lock().unwrap()) {
            assert!(
                Instant::now() < end,
                "按事件拼出的列表停在了旧内容上：{what}"
            );
            thread::sleep(Duration::from_millis(20));
        }
        // 迟到的事件不能把它改回去。
        thread::sleep(Duration::from_millis(600));
        assert!(ok(&seen.lock().unwrap()), "又变回了旧内容：{what}");
    };
    let rating = |list: &BTreeMap<String, Entry>| {
        list.get("a.RAF")
            .and_then(|e| e.info.as_ref())
            .and_then(|i| i.marks.rating)
    };
    converge("打开", &|l| {
        l.get("a.RAF").is_some_and(|e| e.info.is_some())
    });

    fs::write(folder.join("a.xmp"), xmp(3)).unwrap();
    converge("新建 .xmp", &|l| rating(l) == Some(3));
    fs::write(folder.join("a.xmp"), xmp(5)).unwrap();
    converge("改 .xmp", &|l| rating(l) == Some(5));
    fs::remove_file(folder.join("a.xmp")).unwrap();
    converge("删 .xmp", &|l| rating(l).is_none());

    fs::write(folder.join("b.JPG"), jpeg(&shot)).unwrap();
    converge("新增照片", &|l| {
        l.get("b.JPG")
            .is_some_and(|e| e.info.as_ref().is_some_and(|i| i.model.is_some()))
    });
    browser.close();
}
