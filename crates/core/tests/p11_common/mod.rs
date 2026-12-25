//! P11 测试共用：在临时目录里造合成照片（落叶纹理 + 高斯模糊，编码成 JPEG）、列分析
//! 任务。**全部在临时目录里**，不碰任何真实素材。
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cardcopy_core::fixture::focus::{dead_leaves, encode_jpeg, gaussian};
use cardcopy_core::focus::Work;
use cardcopy_core::focus::runner::Task;
use cardcopy_core::media::MediaKind;

pub const W: usize = 1600;
pub const H: usize = 1066;

/// 一张合成照片：`seed` 决定画面，`sigma` 是整张的高斯模糊。
pub fn photo(seed: u64, sigma: f32) -> Work {
    gaussian(&dead_leaves(W, H, seed, 20.0, 235.0), sigma)
}

pub fn write_jpeg(dir: &Path, name: &str, work: &Work) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, encode_jpeg(work, 92)).unwrap();
    path
}

/// 均匀灰（无法判断）。
pub fn flat() -> Work {
    Work {
        width: W,
        height: H,
        data: vec![128.0; W * H],
    }
}

/// 和选片列表同一写法的修改时间。
pub fn mtime_ns(path: &Path) -> i64 {
    let m = fs::metadata(path).unwrap();
    match m.modified().unwrap().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}

pub fn task(id: u64, path: &Path) -> Task {
    Task {
        id,
        path: path.to_path_buf(),
        key: path.to_string_lossy().to_lowercase(),
        size: fs::metadata(path).unwrap().len(),
        mtime_ns: mtime_ns(path),
        kind: MediaKind::of_name(&path.file_name().unwrap().to_string_lossy()),
    }
}

pub fn wanted(tasks: &[Task]) -> Vec<(String, u64, i64)> {
    tasks
        .iter()
        .map(|t| (t.key.clone(), t.size, t.mtime_ns))
        .collect()
}

pub fn hash_all(dir: &Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                blake3::hash(&fs::read(e.path()).unwrap())
                    .to_hex()
                    .to_string(),
            )
        })
        .collect();
    out.sort();
    out
}
