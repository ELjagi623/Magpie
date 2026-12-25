//! 「这个路径现在能不能改」（R8.4、R8.5）。第二轮 P9（写标记）和 P10（删除）在动任何
//! 文件之前必须查，锁着就拒绝。本阶段只提供查询。
//!
//! # 不变量
//!
//! - 正在拷贝 / 核实的目标文件夹里面的东西锁着；包含这种文件夹的上级目录也锁着（删它、
//!   改它的名字等于动了里面的东西）。
//! - 已识别的素材卡（含添加的文件夹来源）上的东西**永远**锁着：整个软件除了清卡以外
//!   不向素材卡写任何东西。
//! - **查不清就锁**：有素材卡在、而说不清这个路径在哪个卷上时按锁定处理。

use std::path::{Path, PathBuf};

use cardcopy_platform::Platform;

use crate::card::{Card, CardKind};
use crate::fs_util::comparable_path;
use crate::localcopy::hosted_on_card;

/// 锁定原因代码（同时是语言文件里的键）。
pub mod code {
    /// 在正在拷贝或核实的目标文件夹里。
    pub const JOB: &str = "writelock.job";
    /// 在素材卡上。
    pub const CARD: &str = "writelock.card";
    /// 说不清在不在素材卡上。
    pub const CARD_UNKNOWN: &str = "writelock.card_unknown";
}

/// `path` 是否在某个锁定的文件夹里面，或者是它的上级。
pub fn overlaps(path: &Path, locked: &[PathBuf]) -> bool {
    if locked.is_empty() {
        return false;
    }
    let path = comparable_path(path);
    locked.iter().any(|dir| {
        let dir = comparable_path(dir);
        path.starts_with(&dir) || dir.starts_with(&path)
    })
}

/// 路径和素材卡的关系。在卡上或说不清时返回原因代码。
pub fn on_card(path: &Path, cards: &[Card], platform: &dyn Platform) -> Option<&'static str> {
    if cards.is_empty() {
        return None;
    }
    let real = comparable_path(path);
    // 解析掉联接点、链接之后落在卡（来源文件夹）里面。
    if cards
        .iter()
        .any(|c| real.starts_with(comparable_path(&c.root)))
    {
        return Some(code::CARD);
    }
    let Ok(volume) = platform.volume_of(path) else {
        return Some(code::CARD_UNKNOWN);
    };
    let volume_root = comparable_path(&volume.root);
    let mut unclear = false;
    for card in cards {
        if card.kind == CardKind::Volume
            && (comparable_path(&card.root) == volume_root
                || card.serial.is_some_and(|s| s != 0 && s == volume.serial))
        {
            return Some(code::CARD);
        }
        // 路径所在的卷是放在卡上的虚拟磁盘。
        match hosted_on_card(card, platform, &volume.root) {
            Ok(true) => return Some(code::CARD),
            Ok(false) => {}
            Err(_) => unclear = true,
        }
    }
    unclear.then_some(code::CARD_UNKNOWN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_and_above_a_locked_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("root").join("2026.11.27 - A");
        std::fs::create_dir_all(&project).unwrap();
        let locked = [project.clone()];
        assert!(overlaps(&project, &locked));
        assert!(overlaps(&project.join("104").join("new.xmp"), &locked));
        assert!(overlaps(&tmp.path().join("root"), &locked));
        assert!(!overlaps(&tmp.path().join("root").join("other"), &locked));
        // 名字只是前缀相同的兄弟目录不算。
        assert!(!overlaps(
            &tmp.path().join("root").join("2026.11.27 - AB"),
            &locked
        ));
        assert!(!overlaps(&project, &[]));
    }
}
