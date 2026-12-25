//! 缩略图缓存的位置、上限和清理（第二轮 P7，R16.4），以及后台调度的基本约定。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use cardcopy_core::browse::session::{BrowseOptions, Browser, OpenRequest};
use cardcopy_core::fixture::media::{ExifSpec, jpeg, make_two_projects_card, raf};
use cardcopy_core::thumbs::cache::ThumbCache;
use cardcopy_core::thumbs::service::{ThumbReply, ThumbService, ThumbSource};
use cardcopy_core::thumbs::{Options, Tier};
use cardcopy_platform::mock::MockPlatform;

const MB: u64 = 1024 * 1024;

/// 目录树里每个文件的内容哈希、大小和修改时间；目录只记名字。
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<(u64, SystemTime, String)>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(&dir).unwrap() {
            let item = item.unwrap();
            let meta = item.metadata().unwrap();
            if meta.is_dir() {
                pending.push(item.path());
                out.insert(item.path(), None);
            } else {
                let hash = blake3::hash(&fs::read(item.path()).unwrap()).to_string();
                out.insert(
                    item.path(),
                    Some((meta.len(), meta.modified().unwrap(), hash)),
                );
            }
        }
    }
    out
}

fn disk_usage(dir: &Path) -> u64 {
    if !dir.exists() {
        return 0;
    }
    snapshot(dir).values().flatten().map(|f| f.0).sum()
}

fn service(cache: &Arc<ThumbCache>) -> ThumbService {
    ThumbService::new(
        Arc::clone(cache),
        Arc::new(MockPlatform::new()),
        Options {
            allow_ffmpeg: false,
        },
        Box::new(|_, _| {}),
    )
}

fn ask(thumbs: &ThumbService, source: &ThumbSource, tier: Tier) -> Receiver<ThumbReply> {
    let (tx, rx) = channel();
    thumbs.request(
        source.clone(),
        tier,
        Box::new(move |reply| {
            tx.send(reply).expect("回调只调用一次");
        }),
    );
    rx
}

fn wait(rx: &Receiver<ThumbReply>) -> ThumbReply {
    rx.recv_timeout(Duration::from_secs(60)).expect("有回应")
}

fn browser(data: &Path, cache: &Arc<ThumbCache>) -> Browser {
    Browser::new(
        data,
        Arc::clone(cache),
        BrowseOptions::default(),
        Arc::new(|_| {}),
    )
}

fn sources(browser: &Browser) -> Vec<ThumbSource> {
    let ids: Vec<u64> = browser.entries().iter().map(|e| e.id).collect();
    browser.sources(&ids)
}

#[test]
fn cache_lives_only_in_the_data_dir_and_can_be_cleared() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    // 一个项目文件夹和一张虚拟卡。
    let project = tmp.path().join("root").join("2026.11.27 - A");
    fs::create_dir_all(project.join("104_FUJI")).unwrap();
    for i in 0..6 {
        let spec = ExifSpec {
            thumb: i,
            ..ExifSpec::fuji("2026:11:27 10:00:00")
        };
        fs::write(
            project.join(format!("104_FUJI/DSCF{i:04}.JPG")),
            jpeg(&spec),
        )
        .unwrap();
        fs::write(project.join(format!("104_FUJI/DSCF{i:04}.RAF")), raf(&spec)).unwrap();
    }
    let card = tmp.path().join("card");
    make_two_projects_card(&card, 64).unwrap();

    let cache = Arc::new(ThumbCache::new(&data, 2048 * MB));
    let thumbs = service(&cache);
    let browser = browser(&data, &cache);
    for folder in [tmp.path().join("root"), card.clone()] {
        let before = snapshot(&folder);
        browser
            .open(OpenRequest {
                folder: folder.clone(),
                include_sub: true,
                watch_root: None,
            })
            .unwrap();
        let list = sources(&browser);
        let replies: Vec<_> = list
            .iter()
            .map(|s| (s, ask(&thumbs, s, Tier::Small)))
            .collect();
        let mut made = 0;
        for (source, rx) in replies {
            match wait(&rx) {
                ThumbReply::Image(data) => {
                    assert!(data.starts_with(&[0xFF, 0xD8]));
                    made += 1;
                }
                ThumbReply::Failed(_) => {}
                ThumbReply::Cancelled => panic!("{}", source.path.display()),
            }
        }
        assert!(made >= 12, "{made}");
        browser.close();
        assert!(thumbs.wait_idle(Duration::from_secs(30)));
        assert_eq!(snapshot(&folder), before, "{}", folder.display());
    }
    // 数据目录之外什么都没有多出来；缩略图都在 data\cache 里。
    let outside: Vec<PathBuf> = snapshot(tmp.path())
        .into_keys()
        .filter(|p| {
            !p.starts_with(&card)
                && !p.starts_with(tmp.path().join("root"))
                && !p.starts_with(data.join("cache"))
                && p != &data
        })
        .collect();
    assert!(outside.is_empty(), "{outside:?}");
    assert_eq!(cache.dir(), data.join("cache").join("thumbs"));
    let status = cache.status();
    assert!(status.files >= 24, "两档都缓存了：{status:?}");
    assert_eq!(disk_usage(cache.dir()), status.bytes);

    // 清理后是空的，能重新生成。
    assert_eq!(cache.clear(), status.files);
    assert_eq!(cache.status().bytes, 0);
    assert_eq!(disk_usage(cache.dir()), 0);
    browser
        .open(OpenRequest {
            folder: project.clone(),
            include_sub: true,
            watch_root: None,
        })
        .unwrap();
    let first = sources(&browser)[0].clone();
    assert!(matches!(
        wait(&ask(&thumbs, &first, Tier::Large)),
        ThumbReply::Image(_)
    ));
    assert!(cache.status().files >= 2);
}

#[test]
fn total_never_exceeds_a_50_mb_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(tmp.path(), 50 * MB);
    let mut blob = vec![7u8; MB as usize - 3];
    blob[..2].copy_from_slice(&[0xFF, 0xD8]);
    let key = |n: u64| cardcopy_core::thumbs::cache::key("d:\\p\\a.jpg", n, 0, Tier::Large);
    for n in 0..120 {
        cache.put(&key(n), &blob).unwrap();
        assert!(cache.status().bytes <= 50 * MB);
    }
    assert!(disk_usage(cache.dir()) <= 50 * MB);
    assert!(disk_usage(cache.dir()) > 45 * MB, "没有淘汰过头");
    assert!(cache.contains(&key(119)) && !cache.contains(&key(0)));
    // 重启后仍按上限算（以前留下的也算在内）。
    let again = ThumbCache::new(tmp.path(), 50 * MB);
    again.put(&key(500), &blob).unwrap();
    assert!(disk_usage(again.dir()) <= 50 * MB);
}

#[test]
fn many_writers_stay_under_the_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = Arc::new(ThumbCache::new(tmp.path(), 2 * MB));
    let writers: Vec<_> = (0..6u64)
        .map(|w| {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || {
                let mut blob = vec![w as u8; 90_000];
                blob[..2].copy_from_slice(&[0xFF, 0xD8]);
                for n in 0..40 {
                    let key = cardcopy_core::thumbs::cache::key(
                        "d:\\p\\b.jpg",
                        w * 1000 + n,
                        0,
                        Tier::Small,
                    );
                    cache.put(&key, &blob).unwrap();
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    assert!(disk_usage(cache.dir()) <= 2 * MB);
}

#[test]
fn cancelled_requests_each_get_exactly_one_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("p");
    fs::create_dir_all(&folder).unwrap();
    for i in 0..60 {
        fs::write(
            folder.join(format!("{i:03}.jpg")),
            jpeg(&ExifSpec::fuji("2026:11:27 10:00:00")),
        )
        .unwrap();
    }
    let cache = Arc::new(ThumbCache::new(&tmp.path().join("data"), 100 * MB));
    let thumbs = service(&cache);
    let browser = browser(&tmp.path().join("data"), &cache);
    browser
        .open(OpenRequest {
            folder,
            include_sub: false,
            watch_root: None,
        })
        .unwrap();
    let list = sources(&browser);
    let replies: Vec<_> = list.iter().map(|s| ask(&thumbs, s, Tier::Small)).collect();
    thumbs.cancel_all();
    for rx in &replies {
        wait(rx);
        // 发送端随回调一起丢掉：不会有第二次。
        assert!(rx.recv_timeout(Duration::from_secs(30)).is_err());
    }
    assert!(thumbs.wait_idle(Duration::from_secs(30)));
    // 取消之后照常工作；看得见的不等页面来要也会生成。
    cache.clear();
    thumbs.set_wanted(&list[..5], &list[5..10]);
    let started = Instant::now();
    while cache.status().files < 20 {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?}",
            cache.status()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!cache.contains(&list[40].cache_key(Tier::Small)));
}

/// 滚过去的请求要马上回话（页面在途请求数有限，占着名额会堵住眼前的），刚发的不能误伤。
#[test]
fn requests_scrolled_past_are_answered_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("p");
    fs::create_dir_all(&folder).unwrap();
    // 第一个是视频：它的画面要问模拟平台的缩略图接口，闸门关着就一直占住解码线程。
    fs::write(folder.join("000.mov"), b"video").unwrap();
    for i in 1..8 {
        fs::write(
            folder.join(format!("{i:03}.jpg")),
            jpeg(&ExifSpec::fuji("2026:11:27 10:00:00")),
        )
        .unwrap();
    }
    let cache = Arc::new(ThumbCache::new(&tmp.path().join("data"), 100 * MB));
    let platform = Arc::new(MockPlatform::new());
    platform.hold_shell_thumbnails();
    let thumbs = ThumbService::new(
        Arc::clone(&cache),
        platform.clone(),
        Options {
            allow_ffmpeg: false,
        },
        Box::new(|_, _| {}),
    );
    // 只留一个解码线程，让后面的排队。
    thumbs.set_throttled(true);
    let browser = browser(&tmp.path().join("data"), &cache);
    browser
        .open(OpenRequest {
            folder,
            include_sub: false,
            watch_root: None,
        })
        .unwrap();
    let list = sources(&browser);
    let first = ask(&thumbs, &list[0], Tier::Small);
    let started = Instant::now();
    while thumbs.decoding() != 1 {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    let old: Vec<_> = (1..6)
        .map(|i| ask(&thumbs, &list[i], Tier::Small))
        .collect();
    // 连报两次别处：之前的请求已经滚过去了（不管它们还在查缓存还是已经在排队解码）。
    thumbs.set_wanted(&list[6..7], &[]);
    thumbs.set_wanted(&list[6..7], &[]);
    for rx in &old {
        assert_eq!(wait(rx), ThumbReply::Cancelled);
    }
    // 刚发的请求，即使下一次上报里还没有它，也不取消。
    let fresh = ask(&thumbs, &list[7], Tier::Small);
    thumbs.set_wanted(&list[6..7], &[]);
    // 正在做的那个也滚过去了：请求早早回话。
    assert_eq!(wait(&first), ThumbReply::Cancelled);
    assert!(fresh.try_recv().is_err(), "刚发的还在排队，没有被回掉");
    // 放行：刚发的拿到图；正在做的那个结果照样进缓存。
    platform.release_shell_thumbnails();
    assert!(matches!(wait(&fresh), ThumbReply::Image(_)));
    assert!(thumbs.wait_idle(Duration::from_secs(60)));
    assert!(cache.contains(&list[0].cache_key(Tier::Small)));
}
