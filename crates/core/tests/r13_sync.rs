//! P10-1（R13 验收）：在手动导出的**副本**上从 JPEG 同步到 RAW。需要
//! `CARDCOPY_FIXTURES\campus-copy`（只读），复制件放在系统临时目录（验收脚本把它指到
//! 项目盘）。

mod p10_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::marksync::{Direction, plan};
use cardcopy_core::media::MediaKind;
use cardcopy_core::pairing::reason;
use cardcopy_platform::file_stat;

use p10_common::*;

fn fixtures() -> PathBuf {
    match std::env::var_os("CARDCOPY_FIXTURES") {
        Some(dir) if Path::new(&dir).is_dir() => PathBuf::from(dir),
        _ => panic!("SKIP: 没有设置 CARDCOPY_FIXTURES（指向 .pipeline\\testdata\\fixtures）"),
    }
}

/// 把照片和 sidecar 复制成**独立的**文件（不复制视频）。
fn copy_photos(from: &Path, to: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    fs::create_dir_all(to).unwrap();
    for item in fs::read_dir(from).unwrap() {
        let item = item.unwrap();
        let (source, target) = (item.path(), to.join(item.file_name()));
        if item.file_type().unwrap().is_dir() {
            out.extend(copy_photos(&source, &target));
        } else if matches!(
            MediaKind::of_name(&item.file_name().to_string_lossy()),
            MediaKind::Jpeg | MediaKind::Raw | MediaKind::Sidecar
        ) {
            fs::copy(&source, &target).unwrap();
            out.push((source, target));
        }
    }
    out
}

fn hash(path: &Path) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    h.update_reader(fs::File::open(path).unwrap()).unwrap();
    h.finalize()
}

/// 去掉 `xmp:Rating` 和 `xmp:MetadataDate`（属性或元素写法）以及空白差异后的内容。
fn without_rating_and_date(text: &str) -> String {
    let mut out = text.to_string();
    for name in ["xmp:Rating", "xmp:MetadataDate"] {
        while let Some(from) = out.find(&format!("{name}=\"")) {
            let quote = from + name.len() + 2;
            let to = quote + out[quote..].find('"').unwrap() + 1;
            out.replace_range(from..to, "");
        }
        while let Some(from) = out.find(&format!("<{name}>")) {
            let close = format!("</{name}>");
            let to = from + out[from..].find(&close).unwrap() + close.len();
            out.replace_range(from..to, "");
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
#[ignore = "需要真实素材"]
fn real_campus_jpeg_to_raw() {
    let source = fixtures().join("campus-copy");
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("campus");
    let copied = copy_photos(&source, &root);
    for (from, to) in copied.iter().take(3) {
        assert_ne!(
            file_stat(from).unwrap().file_id,
            file_stat(to).unwrap().file_id,
            "必须是独立的复制件"
        );
    }
    let raws: Vec<(PathBuf, blake3::Hash)> = copied
        .iter()
        .filter(|(_, to)| {
            MediaKind::of_name(&to.file_name().unwrap().to_string_lossy()) == MediaKind::Raw
        })
        .map(|(from, to)| (to.clone(), hash(from)))
        .collect();
    let sidecars: Vec<(PathBuf, String)> = copied
        .iter()
        .filter(|(_, to)| {
            to.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
        })
        .map(|(_, to)| (to.clone(), fs::read_to_string(to).unwrap()))
        .collect();
    assert_eq!(sidecars.len(), 6, "campus-copy 里的 ACR sidecar");

    let files = collect(&root);
    let result = plan(&files, &sources(&files), Direction::JpegToRaw);
    println!(
        "预览：将同步 {}，冲突 {}，未配对 {}，来源无标记 {}，已一致 {}",
        result.will_sync.len(),
        result.conflicts.len(),
        result.unpaired.len(),
        result.no_marks.len(),
        result.same.len()
    );
    assert_eq!(result.will_sync.len(), 63);
    assert_eq!(result.conflicts.len(), 0);
    assert_eq!(result.unpaired.len(), 44);
    for &(i, why) in &result.unpaired {
        let info = files[i].info.as_ref().unwrap();
        assert!(
            info.model.as_deref().is_some_and(|m| m.contains("NIKON")),
            "{}",
            files[i].rel
        );
        assert_eq!(why, reason::NO_PARTNER, "{}", files[i].rel);
    }

    let writer = Writer::new();
    writer.apply(&files, &result.will_sync);

    let after = collect(&root);
    for item in &result.will_sync {
        let target = &files[item.target];
        let now = &after[index_of(&after, &target.rel)];
        assert_eq!(now.marks().rating, Some(3), "{}", target.rel);
        let (sidecar, present) = cardcopy_core::tagging::sidecar_target(&target.path).unwrap();
        assert!(present, "{}", target.rel);
        let text = fs::read(&sidecar).unwrap();
        assert_eq!(
            cardcopy_core::marks::parse_xmp(&text).rating,
            Some(3),
            "星级来自 sidecar：{}",
            sidecar.display()
        );
    }
    for (path, original) in &raws {
        assert_eq!(hash(path), *original, "RAW 逐字节不变：{}", path.display());
    }
    let mut rewritten = 0;
    for (path, before) in &sidecars {
        let now = fs::read_to_string(path).unwrap();
        if now != *before {
            rewritten += 1;
        }
        assert_eq!(
            without_rating_and_date(&now),
            without_rating_and_date(before),
            "{}",
            path.display()
        );
    }
    let again = plan(&after, &sources(&after), Direction::JpegToRaw);
    assert_eq!((again.will_sync.len(), again.same.len()), (0, 63));
    println!(
        "63 个 RAF 读出 3 星；{} 个 RAF 逐字节不变；6 个原有 sidecar 中改过 {rewritten} 个，其余内容一致",
        raws.len()
    );
}
