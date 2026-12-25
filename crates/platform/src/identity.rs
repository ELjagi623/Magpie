//! 认盘（第二轮 P6，R9.6–R9.9）：记下一个位置在哪块盘上，之后判断「它现在还在不在、
//! 现在看到的是不是同一块盘」。**只读**，不写任何东西。
//!
//! # 规则
//!
//! 卷序列号可能是 0、可能和别的盘重复（见 P1 认卡），卷标和盘符更不能说明什么。
//!
//! - **记下了卷 GUID**：只认 GUID 相同的卷，按它现在的挂载点拼出路径（换盘符能认出）。
//!   可移动介质的卷 GUID 常常跟读卡器 / 插槽走而不是跟盘走，所以 GUID 相同还要求：
//!   记录的序列号非 0 时序列号相同（可移动介质另要求文件系统和容量相同）；记录的序列号
//!   为 0 时卷标、文件系统、容量全部相同。对不上算「无法确认」。
//! - **没记下 GUID**：只看原来那个路径现在所在的卷。序列号非 0 且序列号、卷标、文件系统、
//!   容量都相同才算同一块盘；序列号为 0 一律「无法确认」。
//! - 认出了盘，还要求记下的文件夹确实存在，并且解析掉联接点、链接之后**仍在这块盘上**
//!   （否则写进去的东西会落到别处）。
//!
//! 只有 [`Location::Connected`] 可以写入。任何一步查不出来都不算已连接。

use std::fs;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::{Platform, VolumeInfo};

/// 记录下来的一块盘的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeStamp {
    pub guid: Option<String>,
    pub serial: u32,
    pub label: String,
    pub fs_type: String,
    pub total_bytes: u64,
}

impl From<&VolumeInfo> for VolumeStamp {
    fn from(v: &VolumeInfo) -> Self {
        VolumeStamp {
            guid: v.volume_guid.clone(),
            serial: v.serial,
            label: v.label.clone(),
            fs_type: v.fs_type.clone(),
            total_bytes: v.total_bytes,
        }
    }
}

/// 为什么不是「已连接」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// 记下的盘现在没有挂载（那个位置上也没有别的盘）。
    VolumeAbsent,
    /// 原来的路径现在在另一块盘上。
    OtherVolume,
    /// 盘认出来了，记下的文件夹不在。
    FolderMissing,
    /// 这块盘没有足够的身份信息（没有卷 GUID，序列号又是 0），分不清是不是它。
    NoIdentity,
    /// 看起来像又不完全一样（格式化过、换过介质，或者插槽里换了一块盘）。
    IdentityChanged,
    /// 记下的文件夹现在通过链接指向了别的盘。
    Redirected,
    /// 查询卷信息失败。
    QueryFailed,
}

/// 两份身份信息的比较结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// 就是记下的那块盘。
    Same,
    /// 肯定是另一块盘。
    Different,
    /// 说不准，按不能写入处理。
    Unsure(Why),
}

fn same_guid(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 现在看到的卷 `current` 是不是记下的 `recorded`（见模块说明）。
pub fn compare(recorded: &VolumeStamp, current: &VolumeInfo) -> Match {
    let same_shape = recorded.fs_type.eq_ignore_ascii_case(&current.fs_type)
        && recorded.total_bytes == current.total_bytes;
    let changed = Match::Unsure(Why::IdentityChanged);
    if let Some(guid) = &recorded.guid {
        if !current
            .volume_guid
            .as_deref()
            .is_some_and(|g| same_guid(g, guid))
        {
            return Match::Different;
        }
        if recorded.serial != 0 {
            let removable = current.removable_media;
            if current.serial == recorded.serial && (!removable || same_shape) {
                Match::Same
            } else {
                changed
            }
        } else if current.serial == 0 && same_shape && current.label == recorded.label {
            Match::Same
        } else {
            changed
        }
    } else if recorded.serial == 0 || current.serial == 0 {
        Match::Unsure(Why::NoIdentity)
    } else if current.serial != recorded.serial {
        Match::Different
    } else if same_shape && current.label == recorded.label {
        Match::Same
    } else {
        changed
    }
}

/// 一个记下的位置现在在哪。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// 可以写入。
    Connected {
        path: PathBuf,
        volume: VolumeInfo,
    },
    NotConnected(Why),
    Unconfirmed(Why),
}

impl Location {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Location::Connected { path, .. } => Some(path),
            _ => None,
        }
    }
}

/// 去掉 [`fs::canonicalize`] 加上的 `\\?\` 前缀。
fn plain(p: PathBuf) -> PathBuf {
    let mut components = p.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return p;
    };
    let head = match prefix.kind() {
        Prefix::VerbatimDisk(letter) => format!("{}:", letter as char),
        Prefix::VerbatimUNC(server, share) => format!(
            r"\\{}\{}",
            server.to_string_lossy(),
            share.to_string_lossy()
        ),
        _ => return p,
    };
    let mut out = PathBuf::from(head + r"\");
    out.extend(components.filter(|c| !matches!(c, Component::RootDir)));
    out
}

/// 解析掉联接点、链接和替换盘符之后的真实路径。
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    fs::canonicalize(path).map(plain)
}

/// `path` 在 `root` 里面时，返回相对部分（`/` 分隔，根本身为空串）。不区分大小写。
pub fn relative_to(root: &Path, path: &Path) -> Option<String> {
    let split = |p: &Path| -> Vec<String> {
        p.to_string_lossy()
            .replace('\\', "/")
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (root, path) = (split(root), split(path));
    if path.len() < root.len()
        || !root
            .iter()
            .zip(&path)
            .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
    {
        return None;
    }
    Some(path[root.len()..].join("/"))
}

fn join(mount: &Path, rel: &str) -> PathBuf {
    let mut out = mount.to_path_buf();
    out.extend(rel.split('/').filter(|s| !s.is_empty()));
    out
}

/// 两个卷信息说的是同一个卷（同一次查询里互相核对用）。
fn same_volume_now(a: &VolumeInfo, b: &VolumeInfo) -> bool {
    match (&a.volume_guid, &b.volume_guid) {
        (Some(x), Some(y)) => same_guid(x, y) && a.serial == b.serial,
        (None, None) => a.serial == b.serial && a.total_bytes == b.total_bytes,
        _ => false,
    }
}

/// 认出盘之后：文件夹要在，而且真实位置还在这块盘上。
fn folder_on(volume: VolumeInfo, folder: PathBuf, platform: &dyn Platform) -> Location {
    if !folder.is_dir() {
        return Location::NotConnected(Why::FolderMissing);
    }
    let actual = real_path(&folder).and_then(|real| platform.volume_of(&real));
    match actual {
        Ok(actual) if same_volume_now(&actual, &volume) => Location::Connected {
            path: folder,
            volume,
        },
        Ok(_) => Location::Unconfirmed(Why::Redirected),
        Err(_) => Location::Unconfirmed(Why::QueryFailed),
    }
}

/// 找一个记下的位置（存储位置预设）：盘 `stamp` 里的 `rel` 文件夹；`last_known` 是上次
/// 看到它时的完整路径。
pub fn locate(
    stamp: &VolumeStamp,
    rel: &str,
    last_known: &Path,
    platform: &dyn Platform,
) -> Location {
    if let Some(guid) = &stamp.guid {
        return match platform.find_volume_by_guid(guid) {
            Ok(Some(volume)) => match compare(stamp, &volume) {
                Match::Same => {
                    let folder = join(&volume.root, rel);
                    folder_on(volume, folder, platform)
                }
                Match::Unsure(why) => Location::Unconfirmed(why),
                Match::Different => Location::NotConnected(Why::VolumeAbsent),
            },
            // 原来的路径上现在有没有别的盘上的东西，只影响说明文字。
            Ok(None) => Location::NotConnected(match platform.volume_of(last_known) {
                Ok(v) if last_known.exists() && compare(stamp, &v) == Match::Different => {
                    Why::OtherVolume
                }
                _ => Why::VolumeAbsent,
            }),
            Err(_) => Location::Unconfirmed(Why::QueryFailed),
        };
    }
    let Ok(volume) = platform.volume_of(last_known) else {
        return Location::NotConnected(Why::VolumeAbsent);
    };
    match compare(stamp, &volume) {
        Match::Same => {
            let folder = join(&volume.root, rel);
            folder_on(volume, folder, platform)
        }
        Match::Different => Location::NotConnected(Why::OtherVolume),
        Match::Unsure(why) => Location::Unconfirmed(why),
    }
}

/// 检查一个用户直接选的文件夹（不是预设）。它按路径使用、不跟着盘符走；选的时候记下过
/// 盘的身份时，**能肯定现在是另一块盘或身份变了**就拒绝。盘本身给不出可靠身份时（没有
/// 卷 GUID、序列号为 0，常见于一些网络位置）只要求文件夹存在。
pub fn check_path(path: &Path, stamp: Option<&VolumeStamp>, platform: &dyn Platform) -> Location {
    let real = real_path(path);
    let queried = platform.volume_of(real.as_deref().unwrap_or(path));
    let Ok(volume) = queried else {
        return Location::NotConnected(Why::VolumeAbsent);
    };
    if let Some(stamp) = stamp {
        match compare(stamp, &volume) {
            Match::Same | Match::Unsure(Why::NoIdentity) => {}
            Match::Different => return Location::NotConnected(Why::OtherVolume),
            Match::Unsure(why) => return Location::Unconfirmed(why),
        }
    }
    if real.is_err() || !path.is_dir() {
        return Location::NotConnected(Why::FolderMissing);
    }
    Location::Connected {
        path: path.to_path_buf(),
        volume,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockPlatform;

    fn volume(guid: Option<&str>, serial: u32) -> VolumeInfo {
        VolumeInfo {
            volume_guid: guid.map(str::to_string),
            ..MockPlatform::fixed(r"E:\", "BACKUP", serial)
        }
    }

    #[test]
    fn guid_decides_and_serial_zero_or_label_never_does() {
        let recorded = VolumeStamp::from(&volume(Some("{a}"), 0));
        assert_eq!(compare(&recorded, &volume(Some("{A}"), 0)), Match::Same);
        // 同卷标、同容量、序列号 0、同盘符，GUID 不同：另一块盘。
        assert_eq!(
            compare(&recorded, &volume(Some("{b}"), 0)),
            Match::Different
        );
        assert_eq!(compare(&recorded, &volume(None, 0)), Match::Different);
        // 序列号非 0 也一样：GUID 不同就是另一块盘（克隆盘序列号相同）。
        let recorded = VolumeStamp::from(&volume(Some("{a}"), 7));
        assert_eq!(
            compare(&recorded, &volume(Some("{b}"), 7)),
            Match::Different
        );
        // GUID 相同但序列号变了（格式化过，或插槽里换了盘）。
        assert_eq!(
            compare(&recorded, &volume(Some("{a}"), 8)),
            Match::Unsure(Why::IdentityChanged)
        );
        // 固定盘扩过容仍是它；可移动介质容量不同就说不准。
        let mut bigger = volume(Some("{a}"), 7);
        bigger.total_bytes *= 2;
        assert_eq!(compare(&recorded, &bigger), Match::Same);
        bigger.removable_media = true;
        assert_eq!(
            compare(&recorded, &bigger),
            Match::Unsure(Why::IdentityChanged)
        );
    }

    #[test]
    fn without_a_guid_everything_must_match_and_serial_zero_is_never_enough() {
        let recorded = VolumeStamp::from(&volume(None, 7));
        assert_eq!(compare(&recorded, &volume(None, 7)), Match::Same);
        assert_eq!(compare(&recorded, &volume(None, 8)), Match::Different);
        let mut other_label = volume(None, 7);
        other_label.label = "OTHER".into();
        assert_eq!(
            compare(&recorded, &other_label),
            Match::Unsure(Why::IdentityChanged)
        );
        let zero = VolumeStamp::from(&volume(None, 0));
        assert_eq!(
            compare(&zero, &volume(None, 0)),
            Match::Unsure(Why::NoIdentity)
        );
        assert_eq!(
            compare(&recorded, &volume(None, 0)),
            Match::Unsure(Why::NoIdentity)
        );
    }

    #[test]
    fn relative_paths_ignore_case_and_separators() {
        assert_eq!(
            relative_to(Path::new(r"E:\"), Path::new(r"e:\Photos\2026")).as_deref(),
            Some("Photos/2026")
        );
        assert_eq!(
            relative_to(Path::new(r"E:\"), Path::new(r"E:\")).as_deref(),
            Some("")
        );
        assert_eq!(relative_to(Path::new(r"E:\a"), Path::new(r"E:\ab")), None);
    }
}
