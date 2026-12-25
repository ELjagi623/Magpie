//! 隔离校验失败的目标文件：移到数据目录 `quarantine\<会话号>\<相对路径>`，不直接删除，
//! 也不留在项目文件夹里。
//!
//! 同一个卷上直接重命名；数据目录和目标不在同一个卷时，只能复制：复制 → 刷盘 → 重新读出
//! 核对与原文件一致 → 才删除原来的坏文件。任何一步失败都保留原文件。
//! （删掉的只是一份校验失败的副本，卡上的原件不受影响。）

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use cardcopy_platform::{open_uncached, rename_no_replace};

use crate::config::HashAlgorithm;
use crate::hash::{Hasher, hash_reader};
use crate::scan::{join_rel, with_suffix};

const DIR_NAME: &str = "quarantine";
/// Windows `ERROR_NOT_SAME_DEVICE`：重命名跨卷。
const ERROR_NOT_SAME_DEVICE: i32 = 17;
const MAX_TRIES: u32 = 9999;

/// 某次拷贝的隔离目录。
pub fn session_dir(data_dir: &Path, session_id: &str) -> PathBuf {
    data_dir.join(DIR_NAME).join(session_id)
}

/// 把 `from` 移进隔离目录，`rel` 是它在项目文件夹里的相对路径。返回新位置。
/// 隔离目录里已有同名文件时加序号，绝不覆盖。
pub fn quarantine(
    from: &Path,
    data_dir: &Path,
    session_id: &str,
    rel: &str,
) -> io::Result<PathBuf> {
    move_with(
        from,
        &session_dir(data_dir, session_id),
        rel,
        rename_no_replace,
    )
}

/// `rename` 单独传入，便于测试跨卷的情况。
fn move_with(
    from: &Path,
    dir: &Path,
    rel: &str,
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    for n in 0..MAX_TRIES {
        let name = if n == 0 {
            rel.to_string()
        } else {
            with_suffix(rel, n)
        };
        let to = join_rel(dir, &name);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if to.symlink_metadata().is_ok() {
            continue;
        }
        return match rename(from, &to) {
            Ok(()) => Ok(to),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) if e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE) => {
                copy_then_remove(from, &to)?;
                Ok(to)
            }
            Err(e) => Err(e),
        };
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

fn copy_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    let copy = || -> io::Result<()> {
        let mut input = File::open(from)?;
        let mut out = OpenOptions::new().write(true).create_new(true).open(to)?;
        let mut hasher = Hasher::new(HashAlgorithm::Blake3);
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = io::Read::read(&mut input, &mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }
        out.sync_all()?;
        drop(out);
        let expected = hasher.finish_hex();
        let (reader, _) = open_uncached(to)?;
        let (got, _) = hash_reader(reader, HashAlgorithm::Blake3, &mut buf, |_| Ok(()))?;
        if got != expected {
            return Err(io::Error::other(crate::t!("import.quarantine_mismatch")));
        }
        Ok(())
    };
    if let Err(e) = copy() {
        // 只清理这次新建的那份；原来就存在的同名文件（create_new 失败）不能删。
        if e.kind() != io::ErrorKind::AlreadyExists {
            let _ = fs::remove_file(to);
        }
        return Err(e);
    }
    fs::remove_file(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cross_device(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(ERROR_NOT_SAME_DEVICE))
    }

    #[test]
    fn same_volume_rename_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        for (i, content) in ["one", "two"].into_iter().enumerate() {
            let from = d.path().join("bad.JPG");
            fs::write(&from, content).unwrap();
            let to = quarantine(&from, &data, "s1", "100/bad.JPG").unwrap();
            assert!(!from.exists());
            assert_eq!(fs::read_to_string(&to).unwrap(), content);
            let expected = ["100/bad.JPG", "100/bad_1.JPG"][i];
            assert_eq!(to, join_rel(&session_dir(&data, "s1"), expected));
        }
    }

    #[test]
    fn cross_volume_copies_verifies_then_removes_original() {
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("bad.bin");
        let content: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(&from, &content).unwrap();
        let to = move_with(&from, &d.path().join("q"), "a/bad.bin", cross_device).unwrap();
        assert!(!from.exists());
        assert_eq!(fs::read(to).unwrap(), content);
    }

    #[test]
    fn failure_keeps_the_original() {
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("bad.bin");
        fs::write(&from, b"x").unwrap();
        let err = move_with(&from, &d.path().join("q"), "bad.bin", |_, _| {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&from).unwrap(), b"x");
    }
}
