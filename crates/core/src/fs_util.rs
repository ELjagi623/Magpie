//! 文件系统小工具。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::{CoreError, Result};

/// 原子写入：先写同目录下的临时文件并刷盘，再重命名覆盖目标。
/// 中途断电/崩溃时，目标文件要么是旧内容，要么是新内容，不会是写了一半的内容。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| CoreError::io(parent, e))?;
    }
    let tmp = tmp_path_for(path);
    let result = (|| {
        let mut f = File::create(&tmp).map_err(|e| CoreError::io(&tmp, e))?;
        f.write_all(bytes).map_err(|e| CoreError::io(&tmp, e))?;
        f.sync_all().map_err(|e| CoreError::io(&tmp, e))?;
        drop(f);
        fs::rename(&tmp, path).map_err(|e| CoreError::io(path, e))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// 把路径规范化成可比较的形式：对最近的已存在上级目录求规范路径，再拼上不存在的部分，
/// Windows 上统一小写。用于判断「A 是否位于 B 之内」，路径不必存在。
pub(crate) fn comparable_path(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut cur = path;
    let base = loop {
        if let Ok(c) = fs::canonicalize(cur) {
            break c;
        }
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                cur = parent;
            }
            _ => break cur.to_path_buf(),
        }
    };
    let mut out = base;
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    if cfg!(windows) {
        PathBuf::from(out.to_string_lossy().to_lowercase())
    } else {
        out
    }
}

/// 去掉 Windows 规范路径的 `\\?\` 前缀（仅限普通盘符路径），便于显示。
pub(crate) fn simplify_verbatim(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
            return PathBuf::from(rest);
        }
    }
    path
}

fn tmp_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_existing_and_leaves_no_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sub").join("a.txt");
        write_atomic(&target, b"one").unwrap();
        write_atomic(&target, b"two").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");
        let entries: Vec<_> = fs::read_dir(target.parent().unwrap()).unwrap().collect();
        assert_eq!(entries.len(), 1, "临时文件应已被重命名掉");
    }

    #[test]
    fn comparable_path_handles_missing_parts() {
        let dir = tempfile::tempdir().unwrap();
        let card = comparable_path(dir.path());
        let inside = comparable_path(&dir.path().join("not").join("yet"));
        assert!(inside.starts_with(&card));
        let upper = PathBuf::from(dir.path().to_string_lossy().to_uppercase());
        if cfg!(windows) {
            assert_eq!(comparable_path(&upper), card, "Windows 上不区分大小写");
        }
    }
}
