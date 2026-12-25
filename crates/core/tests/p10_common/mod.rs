//! P10 测试共用：合成配对照片、读标记、按同步计划写入。**所有写入和删除都在临时目录里**，
//! 删除一律走模拟回收站（真实回收站只在 `r14_recycle_real` 里用本测试新建的小文件）。
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::fixture::media::{ExifSpec, jpeg, raf};
use cardcopy_core::marks::Marks;
use cardcopy_core::marksync::{self, SyncFile, SyncItem, SyncPlan};
use cardcopy_core::media::MediaKind;
use cardcopy_core::tagging::{Tagger, Written};
use cardcopy_core::xmp::{Change, MarkEdit};
use cardcopy_platform::mock::MockPlatform;

pub fn spec(minute: u32, second: u32) -> ExifSpec {
    ExifSpec::fuji(&format!("2026:11:27 10:{minute:02}:{second:02}"))
}

/// 写一个文件（需要时建目录），末尾加一点填充让各文件内容不同。
pub fn put(root: &Path, rel: &str, mut content: Vec<u8>) -> PathBuf {
    let path = cardcopy_core::scan::join_rel(root, rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    content.extend(rel.as_bytes().iter().cycle().take(4096));
    fs::write(&path, content).unwrap();
    path
}

pub fn put_jpeg(root: &Path, rel: &str, spec: &ExifSpec) -> PathBuf {
    put(root, rel, jpeg(spec))
}

pub fn put_raf(root: &Path, rel: &str, spec: &ExifSpec) -> PathBuf {
    put(root, rel, raf(spec))
}

/// 同一次拍摄的 `<stem>.JPG` 和 `<stem>.RAF`。
pub fn put_pair(root: &Path, stem: &str, spec: &ExifSpec) {
    put_jpeg(root, &format!("{stem}.JPG"), spec);
    put_raf(root, &format!("{stem}.RAF"), spec);
}

pub fn rating(stars: i8) -> MarkEdit {
    MarkEdit {
        rating: Change::Set(stars.to_string()),
        label: Change::Keep,
    }
}

pub fn label(name: &str) -> MarkEdit {
    MarkEdit {
        rating: Change::Keep,
        label: Change::Set(name.to_string()),
    }
}

pub struct Writer {
    pub platform: MockPlatform,
    pub data: tempfile::TempDir,
}

impl Writer {
    pub fn new() -> Writer {
        Writer {
            platform: MockPlatform::new(),
            data: tempfile::tempdir().unwrap(),
        }
    }

    pub fn write(&self, path: &Path, change: &MarkEdit) -> Written {
        let kind = MediaKind::of_name(&path.file_name().unwrap().to_string_lossy());
        Tagger {
            platform: &self.platform,
            data_dir: self.data.path(),
            storage_roots: &[],
            copy_algorithms: Default::default(),
            fault: None,
        }
        .write(path, kind, change)
        .unwrap_or_else(|e| panic!("{}: {}", path.display(), e.message()))
    }

    /// 按同步项写目标文件，返回每个写入结果（撤销用）。
    pub fn apply<'a>(
        &self,
        files: &[SyncFile],
        items: impl IntoIterator<Item = &'a SyncItem>,
    ) -> Vec<(PathBuf, MarkEdit, Written)> {
        items
            .into_iter()
            .map(|item| {
                let path = files[item.target].path.clone();
                let written = self.write(&path, &item.change);
                (path, item.change.clone(), written)
            })
            .collect()
    }
}

pub fn collect(folder: &Path) -> Vec<SyncFile> {
    marksync::collect(folder, true).unwrap()
}

pub fn sources(files: &[SyncFile]) -> Vec<usize> {
    (0..files.len()).collect()
}

pub fn index_of(files: &[SyncFile], rel: &str) -> usize {
    files
        .iter()
        .position(|f| f.rel == rel)
        .unwrap_or_else(|| panic!("没有 {rel}"))
}

pub fn marks_of(folder: &Path, rel: &str) -> Marks {
    let files = collect(folder);
    files[index_of(&files, rel)].marks()
}

/// 计划里各类的相对路径（`will_sync` / `conflicts` 给目标的）。
pub fn targets(files: &[SyncFile], items: &[SyncItem]) -> Vec<String> {
    items.iter().map(|i| files[i.target].rel.clone()).collect()
}

pub fn unpaired(files: &[SyncFile], plan: &SyncPlan) -> Vec<(String, &'static str)> {
    plan.unpaired
        .iter()
        .map(|&(i, why)| (files[i].rel.clone(), why))
        .collect()
}
