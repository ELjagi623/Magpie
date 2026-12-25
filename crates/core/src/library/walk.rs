//! 列目录：只读目录项里的名称、大小、修改时间，不打开任何文件。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fs_util::comparable_path;
use crate::import::PART_SUFFIX;
use crate::scan::join_rel;

/// 不进索引的目录名（任意层级，不分大小写）。
const SKIPPED_DIRS: [&str; 3] = ["$recycle.bin", "system volume information", ".cardcopy"];

/// 这个名字的目录或文件是否不进索引。
pub fn is_skipped_name(name: &str, is_dir: bool) -> bool {
    let lower = name.to_lowercase();
    if is_dir {
        SKIPPED_DIRS.contains(&lower.as_str())
    } else {
        // 拷贝中的半成品，和改写标记时的临时文件、备份。
        lower.ends_with(PART_SUFFIX)
            || lower.ends_with(crate::tagging::TEMP_SUFFIX)
            || lower.ends_with(crate::tagging::BACKUP_SUFFIX)
    }
}

#[derive(Debug, Clone)]
pub(super) struct ListedFile {
    pub name: String,
    pub size: u64,
    pub mtime_ns: i64,
}

/// 一个目录的列举结果。
#[derive(Debug, Clone)]
pub(super) enum Listing {
    Dir {
        rel: String,
        /// 开始列之前读到的目录修改时间：列的过程中有变化，下次对账能发现。
        mtime_ns: Option<i64>,
        files: Vec<ListedFile>,
        subdirs: Vec<String>,
    },
    /// 目录已经不在了（或变成了链接）。
    Gone { rel: String },
    /// 目录在，但列不出来（权限等）。
    Failed { rel: String },
}

pub(super) fn time_ns(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}

pub(super) fn dir_path(root: &Path, rel: &str) -> PathBuf {
    if rel.is_empty() {
        root.to_path_buf()
    } else {
        join_rel(root, rel)
    }
}

/// 目录的元数据。根目录本身可以是联接点（用户就是这么选的）；下面的一律不跟随链接。
pub(super) fn dir_metadata(root: &Path, rel: &str) -> io::Result<Option<fs::Metadata>> {
    let path = dir_path(root, rel);
    let meta = if rel.is_empty() {
        fs::metadata(&path)
    } else {
        fs::symlink_metadata(&path)
    };
    match meta {
        Ok(m) => Ok(m.is_dir().then_some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// 软件数据目录在存储根目录里面时，它相对根目录的路径（小写）。
pub(super) fn data_dir_rel(root: &Path, data_dir: &Path) -> Option<String> {
    let inside = comparable_path(data_dir);
    let rel = inside.strip_prefix(comparable_path(root)).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/").to_lowercase())
}

pub(super) fn list_dir(root: &Path, rel: &str, skip_rel: Option<&str>) -> Listing {
    let gone = || Listing::Gone {
        rel: rel.to_string(),
    };
    let failed = |e: io::Error| {
        tracing::warn!(
            "{}",
            crate::t!(
                "library.log.list_failed",
                path = dir_path(root, rel).display(),
                error = e,
            )
        );
        Listing::Failed {
            rel: rel.to_string(),
        }
    };
    let meta = match dir_metadata(root, rel) {
        Ok(Some(m)) => m,
        Ok(None) => return gone(),
        Err(e) => return failed(e),
    };
    let entries = match fs::read_dir(dir_path(root, rel)) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return gone(),
        Err(e) => return failed(e),
    };
    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => return failed(e),
        };
        // 单个条目读不出类型或元数据（刚好被删掉）就略过：缺一个只会让它被当成新素材。
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_skipped_name(&name, kind.is_dir()) {
            continue;
        }
        if kind.is_dir() {
            let child = if rel.is_empty() {
                name.to_lowercase()
            } else {
                format!("{rel}/{name}").to_lowercase()
            };
            if skip_rel != Some(child.as_str()) {
                subdirs.push(name);
            }
        } else if let Ok(m) = entry.metadata()
            && let Ok(modified) = m.modified()
        {
            files.push(ListedFile {
                name,
                size: m.len(),
                mtime_ns: time_ns(modified),
            });
        }
    }
    Listing::Dir {
        rel: rel.to_string(),
        mtime_ns: meta.modified().ok().map(time_ns),
        files,
        subdirs,
    }
}
