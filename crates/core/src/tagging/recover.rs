//! 上次改写中途被打断时留下的临时文件和备份（启动时和打开文件夹时清理）。
//!
//! # 不变量
//!
//! - 只动名字是 `.<原名>.cardcopy-tmp` / `.cardcopy-bak` 的文件，正在写的不动。
//! - 原名下有看起来完整的文件时，临时文件可以删（它只是还没换上去的新版本）；备份只在
//!   原名下的文件和它「只差标记」时删。原名下的文件看起来完整但对不上（比如用户后来
//!   自己换过）时备份留着不动，**绝不用备份盖掉一个完好的文件**。
//!   `.xmp` 的「只差标记」按内容比：两份都能解析，且除顶层 Description 上的 Rating、
//!   Label、MetadataDate 外完全一致（审查 L3）。
//! - **任何情况下都不覆盖原名下已有的文件**（审查 L3）：原名下没有文件时用不覆盖的改名
//!   把备份换回去；原名下的文件看起来是坏的（可能只是别的软件写成了本软件认不出的样子）
//!   时，先把它用不覆盖的改名留存为 `.<原名>.cardcopy-replaced-<时间>`，再把备份换回去，
//!   并记一条日志。哪一步不成就停下，什么都不删。没有备份时什么都不删（新建 sidecar
//!   的临时文件除外，对应的 RAW 本来就没改过）。
//! - 调用方保证不对素材卡和锁定的位置调用（选片不向卡里写任何东西）。

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_platform::rename_no_replace;

use super::{BACKUP_SUFFIX, Busy, TEMP_SUFFIX, exists, sibling};
use crate::fs_util::comparable_path;
use crate::xmp::jpeg;

const PENDING_DIR: &str = "mark-pending";

fn pending_file(data_dir: &Path, target: &Path) -> PathBuf {
    let key = blake3::hash(comparable_path(target).to_string_lossy().as_bytes());
    data_dir
        .join("state")
        .join(PENDING_DIR)
        .join(format!("{}.txt", &key.to_hex()[..32]))
}

/// 开始改写前记下目标，这样下次启动知道去哪里清理。记不下来不影响写入的安全性。
pub(super) fn remember(data_dir: &Path, target: &Path) {
    let file = pending_file(data_dir, target);
    let write = || -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&file, target.as_os_str().to_string_lossy().as_bytes())
    };
    if let Err(e) = write() {
        tracing::warn!("cannot remember a pending mark write: {e}");
    }
}

pub(super) fn forget(data_dir: &Path, target: &Path) {
    let _ = fs::remove_file(pending_file(data_dir, target));
}

/// 上次没走完的改写目标。
pub fn pending_targets(data_dir: &Path) -> Vec<PathBuf> {
    let Ok(list) = fs::read_dir(data_dir.join("state").join(PENDING_DIR)) else {
        return Vec::new();
    };
    list.flatten()
        .filter_map(|f| fs::read_to_string(f.path()).ok())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// 清理一个上次没走完的目标。清干净了就忘掉它；盘没接着时留到以后。
pub fn recover_pending(data_dir: &Path, target: &Path) {
    recover(target);
    let reachable = target.parent().is_some_and(Path::is_dir);
    if reachable
        && !exists(&sibling(target, TEMP_SUFFIX))
        && !exists(&sibling(target, BACKUP_SUFFIX))
    {
        forget(data_dir, target);
    }
}

/// 一个目录里需要清理的目标（按里面的临时文件和备份认）。
pub fn leftovers_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(list) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = list
        .flatten()
        .filter(|item| item.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|item| {
            let name = item.file_name().to_string_lossy().into_owned();
            let rest = name.strip_prefix('.')?;
            let target = rest
                .strip_suffix(TEMP_SUFFIX)
                .or_else(|| rest.strip_suffix(BACKUP_SUFFIX))?;
            (!target.is_empty()).then(|| dir.join(target))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// 清理一个目标的残留。正在写它时什么都不做。
pub fn recover(target: &Path) {
    if let Ok(_busy) = Busy::claim(target) {
        recover_claimed(target);
    }
}

fn is_xmp(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
}

/// 内容本身是不是完整可读的。
fn looks_whole(path: &Path) -> bool {
    let Ok(data) = fs::read(path) else {
        return false;
    };
    if is_xmp(path) {
        // 只看是不是合法的 XML，**不能**用「本软件认不认得」来判断：别的软件写成我们
        // 不改的样子也是完好的文件，不能拿旧备份盖掉它。
        std::str::from_utf8(&data).is_ok_and(|t| {
            roxmltree::Document::parse(t.trim_start_matches('\u{feff}').trim_end_matches('\0'))
                .is_ok()
        })
    } else {
        jpeg::layout(&data).is_ok_and(|l| data[l.sos..].windows(2).any(|w| w == [0xFF, 0xD9]))
    }
}

/// `target` 和 `backup` 是不是只差标记（备份可以删了）。
fn only_marks_differ(target: &Path, backup: &Path) -> bool {
    let (Ok(a), Ok(b)) = (fs::read(target), fs::read(backup)) else {
        return false;
    };
    if is_xmp(target) {
        return crate::xmp::sidecar_only_marks_differ(&a, &b);
    }
    match (jpeg::essence(&a), jpeg::essence(&b)) {
        (Ok(x), Ok(y)) => looks_whole(target) && jpeg::same_bytes(x, y),
        _ => false,
    }
}

/// 留存名：`.<原名>.cardcopy-replaced-<年月日时分秒>[-n]`，取第一个还不存在的。
fn set_aside_name(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let dir = target.parent().unwrap_or(Path::new(""));
    let mut n = 0;
    loop {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let candidate = dir.join(format!(".{name}{SET_ASIDE_SUFFIX}-{stamp}{suffix}"));
        if !exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// 残留清理把认不出的现有文件留存时用的名字片段（见模块文档）。
pub const SET_ASIDE_SUFFIX: &str = ".cardcopy-replaced";

pub(super) fn recover_claimed(target: &Path) {
    let temp = sibling(target, TEMP_SUFFIX);
    let backup = sibling(target, BACKUP_SUFFIX);
    let remove = |path: &Path| match fs::remove_file(path) {
        Ok(()) => tracing::info!("{}", crate::t!("mark.log.cleaned", path = path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("cannot remove {}: {e}", path.display()),
    };
    let put_back = || match rename_no_replace(&backup, target) {
        Ok(()) => {
            tracing::warn!(
                "{}",
                crate::t!("mark.log.restored", path = target.display())
            );
            true
        }
        Err(e) => {
            tracing::warn!("cannot restore {}: {e}", target.display());
            false
        }
    };
    if exists(&backup) {
        if !exists(target) {
            if !put_back() {
                return;
            }
        } else if !looks_whole(target) && looks_whole(&backup) {
            // 不覆盖：现在的文件先改名留存（可能是别的软件写的、只是本软件认不出）。
            let aside = set_aside_name(target);
            if let Err(e) = rename_no_replace(target, &aside) {
                tracing::warn!("cannot set {} aside: {e}", target.display());
                return;
            }
            tracing::warn!(
                "{}",
                crate::t!(
                    "mark.log.set_aside",
                    path = target.display(),
                    aside = aside.display()
                )
            );
            if !put_back() {
                return;
            }
        } else if only_marks_differ(target, &backup) {
            remove(&backup);
        } else {
            tracing::warn!(
                "{}",
                crate::t!("mark.log.backup_kept", path = backup.display())
            );
        }
    }
    if exists(&temp) {
        // 原名下有完好的文件；或者是还没建成的 sidecar（对应的 RAW 本来就没改过）。
        let spare = if exists(target) {
            looks_whole(target)
        } else {
            is_xmp(target)
        };
        if spare {
            remove(&temp);
        } else {
            tracing::warn!(
                "{}",
                crate::t!("mark.log.backup_kept", path = temp.display())
            );
        }
    }
}
