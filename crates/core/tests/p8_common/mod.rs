//! P8 测试的公共部分。
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cardcopy_core::browse::Entry;
use cardcopy_core::browse::session::{BrowseOptions, Browser, OpenRequest};
use cardcopy_core::thumbs::cache::ThumbCache;

pub fn fixtures_dir() -> PathBuf {
    match std::env::var_os("CARDCOPY_FIXTURES") {
        Some(dir) if Path::new(&dir).is_dir() => PathBuf::from(dir),
        _ => panic!("SKIP：没有设置 CARDCOPY_FIXTURES（指向 .pipeline\\testdata\\fixtures）"),
    }
}

/// 用界面走的那条路径打开一个文件夹（含子文件夹），等拍摄信息和标记读完。只读该文件夹；
/// 缓存写在临时目录。
pub fn read_folder(folder: &Path) -> Vec<Entry> {
    assert!(folder.is_dir(), "没有这个素材目录：{}", folder.display());
    let data = tempfile::tempdir().unwrap();
    let cache = Arc::new(ThumbCache::new(data.path(), 1 << 20));
    let browser = Browser::new(
        data.path(),
        cache,
        BrowseOptions::default(),
        Arc::new(|_| {}),
    );
    let opened = browser
        .open(OpenRequest {
            folder: folder.to_path_buf(),
            include_sub: true,
            watch_root: None,
        })
        .unwrap();
    let end = Instant::now() + Duration::from_secs(600);
    let mut complete = opened.complete;
    loop {
        let entries = browser.entries();
        if !complete {
            complete = entries.len() > opened.entries.len();
        }
        if entries.iter().all(|e| !e.needs_read()) {
            std::thread::sleep(Duration::from_millis(100));
            let again = browser.entries();
            if again.len() == entries.len() && again.iter().all(|e| !e.needs_read()) {
                browser.close();
                return again;
            }
        }
        assert!(Instant::now() < end, "读拍摄信息超时");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// 给前端单测用的数据：写到 `target\tmp\p8\`。
pub fn write_dump(name: &str, value: &serde_json::Value) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("p8");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), serde_json::to_vec(value).unwrap()).unwrap();
    println!("写出 {}", dir.join(name).display());
}
