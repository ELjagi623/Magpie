//! P8 验收 1（R10.5、R5.5）：选片列表的排序。
//!
//! 真实素材部分读 `CARDCOPY_FIXTURES\realcard-small`（显示时区固定 UTC−6），走的是界面用的
//! 同一条读取路径（[`Browser`]）。跑法：
//! `cargo test -p cardcopy-core --test cull_sort -- --include-ignored`。
//!
//! 结束时把条目和各种排法的结果写到 `target\tmp\p8\sort.json`，前端的排序
//! （`app/ui-test/unit/sort.test.mjs`）要对同一批数据排出完全一样的顺序。

mod p8_common;

use std::cmp::Ordering;

use cardcopy_core::browse::Entry;
use cardcopy_core::browse::sort::{SortItem, SortKey, compare, natural_cmp};
use cardcopy_core::timeline::DisplayTz;
use p8_common::*;
use serde_json::{Value, json};

#[derive(Clone)]
struct Row {
    name: String,
    path: String,
    taken_ms: Option<i64>,
    info_ready: bool,
    mtime_ms: i64,
    size: u64,
    rating: Option<u8>,
    rejected: bool,
    camera: String,
}

impl Row {
    fn item(&self) -> SortItem<'_> {
        SortItem {
            name: &self.name,
            path: &self.path,
            taken_ms: self.taken_ms,
            info_ready: self.info_ready,
            mtime_ms: self.mtime_ms,
            size: self.size,
            rating: if self.rejected {
                -1
            } else {
                self.rating.unwrap_or(0) as i8
            },
        }
    }

    fn json(&self) -> Value {
        json!({
            "name": self.name, "path": self.path, "taken_ms": self.taken_ms,
            "info_ready": self.info_ready, "mtime_ms": self.mtime_ms, "size": self.size,
            "rating": self.rating, "rejected": self.rejected,
        })
    }
}

fn rows(entries: &[Entry], corrections: &[(String, i64)]) -> Vec<Row> {
    let tz = DisplayTz::parse(Some("-06:00")).unwrap();
    entries
        .iter()
        .map(|e| {
            let info = e.info.as_ref().expect("every file was read");
            Row {
                name: e.name.clone(),
                path: e.rel.clone(),
                taken_ms: info
                    .placed(tz, corrections)
                    .map(|p| p.instant.and_utc().timestamp_millis()),
                info_ready: true,
                mtime_ms: e.mtime_ns / 1_000_000,
                size: e.size,
                rating: info.marks.rating,
                rejected: info.marks.rejected,
                camera: info.model.clone().unwrap_or_default(),
            }
        })
        .collect()
}

fn sorted(rows: &[Row], key: SortKey, desc: bool) -> Vec<Row> {
    let mut out = rows.to_vec();
    out.sort_by(|a, b| compare(&a.item(), &b.item(), key, desc));
    out
}

/// 相邻的同一台相机合并后的顺序。
fn camera_runs(rows: &[Row]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for r in rows {
        match out.last_mut() {
            Some((c, n)) if *c == r.camera => *n += 1,
            _ => out.push((r.camera.clone(), 1)),
        }
    }
    out
}

fn paths(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| r.path.as_str()).collect()
}

fn cases(rows: &[Row]) -> Value {
    let orders: Vec<Value> = SortKey::ALL
        .into_iter()
        .flat_map(|key| [false, true].map(|desc| (key, desc)))
        .map(|(key, desc)| {
            json!({"key": key.as_str(), "desc": desc, "order": paths(&sorted(rows, key, desc))})
        })
        .collect();
    json!({"entries": rows.iter().map(Row::json).collect::<Vec<_>>(), "orders": orders})
}

/// 每种排法都满足它的定义：主键单调，主键相同时按文件名。
fn assert_ordered(rows: &[Row], key: SortKey, desc: bool) {
    let out = sorted(rows, key, desc);
    assert_eq!(out.len(), rows.len());
    for pair in out.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let primary = match key {
            SortKey::Capture => a.taken_ms.cmp(&b.taken_ms),
            SortKey::Name => Ordering::Equal,
            SortKey::Modified => a.mtime_ms.cmp(&b.mtime_ms),
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Type => a
                .name
                .rsplit('.')
                .next()
                .unwrap()
                .to_lowercase()
                .cmp(&b.name.rsplit('.').next().unwrap().to_lowercase()),
            SortKey::Rating => a.item().rating.cmp(&b.item().rating),
        };
        let order = primary.then_with(|| natural_cmp(&a.name, &b.name));
        let wrong = if desc {
            Ordering::Less
        } else {
            Ordering::Greater
        };
        assert_ne!(order, wrong, "{key:?} desc={desc}: {} / {}", a.path, b.path);
    }
}

/// 覆盖真实素材里没有的情况：评级各异、拒绝、没有时间、还没读到、编号位数不同。
fn synthetic() -> Vec<Row> {
    let row =
        |path: &str, taken: Option<i64>, ready: bool, mtime: i64, size, rating, rejected| Row {
            name: path.rsplit('/').next().unwrap().to_string(),
            path: path.to_string(),
            taken_ms: taken,
            info_ready: ready,
            mtime_ms: mtime,
            size,
            rating,
            rejected,
            camera: String::new(),
        };
    vec![
        row("a/IMG_10.JPG", Some(500), true, 9, 10, Some(5), false),
        row("a/IMG_2.JPG", Some(500), true, 8, 10, Some(1), false),
        row("b/img_2.jpg", Some(500), true, 7, 30, None, true),
        row("IMG_02.raf", None, true, 6, 20, None, false),
        row("clip.MOV", None, false, 450, 5, Some(3), false),
        row("notes.txt", None, true, 1, 1, None, false),
        row("照片 1.jpg", Some(100), true, 5, 7, Some(3), false),
        row("照片 12.jpg", Some(100), true, 5, 7, Some(3), false),
        row("noext", Some(-5), true, 2, 2, None, false),
    ]
}

#[test]
fn synthetic_cases_sort_by_every_key() {
    let rows = synthetic();
    let order = |key, desc| {
        paths(&sorted(&rows, key, desc))
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        order(SortKey::Capture, false),
        [
            "noext",
            "照片 1.jpg",
            "照片 12.jpg",
            "clip.MOV",
            "a/IMG_2.JPG",
            "b/img_2.jpg",
            "a/IMG_10.JPG",
            "IMG_02.raf",
            "notes.txt"
        ]
    );
    // 降序时没有时间的仍在最后。
    assert_eq!(
        &order(SortKey::Capture, true)[7..],
        ["notes.txt", "IMG_02.raf"]
    );
    let rating = order(SortKey::Rating, true);
    assert_eq!(rating[0], "a/IMG_10.JPG");
    assert_eq!(rating[8], "b/img_2.jpg", "拒绝的排在未打星后面");
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_metadata_sorting() {
    let entries = read_folder(&fixtures_dir().join("realcard-small"));
    let media: Vec<Entry> = entries
        .into_iter()
        .filter(|e| e.rel.starts_with("DCIM/"))
        .collect();
    assert_eq!(media.len(), 62);
    let plain = rows(&media, &[]);

    // 富士记的是 +08:00，尼康没有时区（按显示时区理解）。换算后：11/21 的富士、11/27
    // 下午的尼康、11/27 晚上（相机上写的是 11/28 早上）的富士。
    let by_time = sorted(&plain, SortKey::Capture, false);
    let fuji = "X-Pro3".to_string();
    let nikon = "NIKON D7200".to_string();
    assert_eq!(
        camera_runs(&by_time),
        [(fuji.clone(), 2), (nikon.clone(), 20), (fuji.clone(), 40)]
    );
    assert_eq!(by_time[0].path, "DCIM/104_FUJI/DSCF4306.JPG");
    assert_eq!(
        by_time[1].path, "DCIM/104_FUJI/DSCF4306.RAF",
        "时间相同按文件名"
    );
    assert_eq!(by_time[2].path, "DCIM/111D7200/_DSC8860.JPG");
    assert_eq!(by_time[61].path, "DCIM/104_FUJI/DSCF4611.MOV");
    // 不换算的话（按各自相机上写的钟面时间），富士 11/28 会排在尼康之后很远的地方，
    // 这里核对换算确实生效：第一张富士晚上的照片显示为 11/27 18:25。
    let tz = DisplayTz::parse(Some("-06:00")).unwrap();
    let evening = media
        .iter()
        .find(|e| e.name == "DSCF4307.JPG")
        .unwrap()
        .info
        .clone()
        .unwrap();
    assert_eq!(
        evening
            .placed(tz, &[])
            .unwrap()
            .local
            .format("%F %T")
            .to_string(),
        "2026-11-27 18:25:41"
    );

    // 尼康按相机校正。
    let key = cardcopy_core::timeline::camera_key(
        &media
            .iter()
            .find(|e| e.name == "_DSC8860.JPG")
            .unwrap()
            .info
            .clone()
            .unwrap()
            .camera(),
    )
    .unwrap();
    let shifted = rows(&media, &[(key.clone(), 60)]);
    for (a, b) in plain.iter().zip(&shifted) {
        let delta = b.taken_ms.unwrap() - a.taken_ms.unwrap();
        assert_eq!(
            delta,
            if a.camera == nikon { 3_600_000 } else { 0 },
            "{}",
            a.path
        );
    }
    // 这批素材里尼康（14:30）和富士晚间（18:25 起）相差近 4 小时，+60 分钟还跨不过富士，
    // 所以加一个 15:00 的参照项核对「+60 之后顺序跟着变」。
    let reference = {
        let mut r = plain
            .iter()
            .find(|r| r.name == "_DSC8860.JPG")
            .unwrap()
            .clone();
        r.name = "reference-1500.jpg".into();
        r.path = "reference-1500.jpg".into();
        r.camera = "reference".into();
        // 14:30:11 + 29 分 49 秒。
        r.taken_ms = r.taken_ms.map(|t| (t / 1000 + 29 * 60 + 49) * 1000);
        r
    };
    let position = |set: &[Row]| {
        let mut all = set.to_vec();
        all.push(reference.clone());
        paths(&sorted(&all, SortKey::Capture, false))
            .iter()
            .position(|p| *p == "reference-1500.jpg")
            .unwrap()
    };
    assert_eq!(position(&plain), 22, "没校正时 20 张尼康都在 15:00 之前");
    assert_eq!(position(&shifted), 2, "+60 分钟后 20 张尼康都在 15:00 之后");
    // 校正得更多时，真实文件之间的先后也跟着变：+240 分钟尼康插进富士晚间的照片和视频之间。
    let late = sorted(&rows(&media, &[(key, 240)]), SortKey::Capture, false);
    let runs = camera_runs(&late);
    assert_ne!(runs, camera_runs(&by_time));
    assert_eq!(
        runs.iter()
            .filter(|(c, _)| *c == nikon)
            .map(|r| r.1)
            .sum::<usize>(),
        20
    );
    let first_nikon = late.iter().position(|r| r.camera == nikon).unwrap();
    assert!(first_nikon > 2, "尼康排到了富士晚间照片之后");

    // 六种排序及升降序。
    for key in SortKey::ALL {
        for desc in [false, true] {
            assert_ordered(&plain, key, desc);
            let up = sorted(&plain, key, false);
            if desc {
                let mut down = sorted(&plain, key, true);
                down.reverse();
                assert_eq!(paths(&down), paths(&up), "{key:?}");
            }
        }
    }
    let by_name = sorted(&plain, SortKey::Name, false);
    assert_eq!(by_name[0].name, "_DSC8860.JPG");
    let by_size = sorted(&plain, SortKey::Size, true);
    assert_eq!(by_size[0].name, "DSCF4347.MOV");
    let by_type = sorted(&plain, SortKey::Type, false);
    let extensions: Vec<&str> = by_type
        .iter()
        .map(|r| &r.name[r.name.len() - 3..])
        .collect();
    let mut grouped = extensions.clone();
    grouped.dedup();
    assert_eq!(grouped, ["JPG", "MOV", "RAF"]);

    write_dump(
        "sort.json",
        &json!({"cases": [cases(&plain), cases(&shifted), cases(&synthetic())]}),
    );
}
