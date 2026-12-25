//! 备份索引（第二轮 P4）：当前存储根目录里有哪些文件，插卡时据此找「可能已备份」的候选。
//!
//! # 不变量
//!
//! - **索引只是缓存**。它只回答「哪些本地文件值得看一眼」，从不单独决定任何结论：给出
//!   分类前，每个候选文件都要当场 stat（还在不在、大小、修改时间），内容指纹按
//!   (大小, 修改时间, 变化时间, 文件编号) 缓存，任何一项变了就重算（见 [`crate::classify`]）。
//!   所以索引过期或缺东西只会导致多拷，不会把没备份的说成已备份。
//! - 库坏了、版本不对：改名留底、重新建库、重新遍历。拷贝 / 删除记录不在库里
//!   （见 [`crate::records`]），重建不受影响。库打不开或查询出错时，分类里不会出现
//!   「已备份」，结果标为不完整。
//! - 建索引只读目录项（名称、大小、修改时间），**不读文件内容**；不跟随符号链接和联接点。
//!   对存储根目录只读：库文件在数据目录 `library\<root_key>.sqlite`，项目文件夹里不放
//!   任何东西。
//! - 跳过回收站、系统卷信息、旧版本的 `.cardcopy`（里面可能有校验失败的坏文件）、拷贝
//!   中的临时文件，以及软件自己的数据目录（隔离区里的坏文件不能算备份）。
//!
//! 持续更新由 [`IndexService`] 完成：首次遍历（可取消、可中断后继续）、运行期间监视
//! 目录变化、启动或根目录重新可用时对账。

mod db;
mod service;
pub(crate) mod walk;

use std::path::{Path, PathBuf};

use cardcopy_platform::Platform;

pub use db::{Db, ExifSummary, Facts, FileRow, SCHEMA_VERSION};
pub use service::{IndexEvent, IndexOptions, IndexService, IndexState, IndexStatus};
pub use walk::is_skipped_name;

use crate::fs_util::comparable_path;
use crate::{CoreError, Result};

const DIR_NAME: &str = "library";

/// 索引库出错。
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("{0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// 索引现在没有打开（根目录不可用，或打开失败）。
    #[error("{0}")]
    Unavailable(String),
}

/// 存储根目录的身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootInfo {
    pub path: PathBuf,
    /// `BLAKE3(卷标识 ‖ 卷内相对路径)` 的前 32 位十六进制。换盘符不变。
    pub key: String,
    /// NTFS 上对账时可以按目录修改时间跳过没变化的目录。
    pub ntfs: bool,
}

/// 算存储根目录的标识。卷标识用卷 GUID，查不到时用「序列号 + 容量」。
pub fn root_info(root: &Path, platform: &dyn Platform) -> Result<RootInfo> {
    let volume = platform
        .volume_of(root)
        .map_err(|e| CoreError::io(root, e))?;
    let volume_id = volume
        .volume_guid
        .clone()
        .unwrap_or_else(|| format!("serial:{:08X}:{}", volume.serial, volume.total_bytes));
    let full = comparable_path(root);
    let within = full
        .strip_prefix(comparable_path(&volume.root))
        .unwrap_or(&full)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_matches('/')
        .to_lowercase();
    let mut hasher = blake3::Hasher::new();
    hasher.update(volume_id.to_lowercase().as_bytes());
    hasher.update(b"\0");
    hasher.update(within.as_bytes());
    Ok(RootInfo {
        path: root.to_path_buf(),
        key: hasher.finalize().to_hex()[..32].to_string(),
        ntfs: volume.fs_type.eq_ignore_ascii_case("NTFS"),
    })
}

/// 某个根目录的索引库文件。
pub fn db_path(data_dir: &Path, root_key: &str) -> PathBuf {
    data_dir.join(DIR_NAME).join(format!("{root_key}.sqlite"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cardcopy_platform::mock::MockPlatform;

    #[test]
    fn root_key_follows_the_volume_not_the_letter_or_case() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Photos");
        std::fs::create_dir(&root).unwrap();
        let platform = MockPlatform::new();
        let a = root_info(&root, &platform).unwrap();
        let upper = PathBuf::from(root.to_string_lossy().to_uppercase());
        assert_eq!(root_info(&upper, &platform).unwrap().key, a.key);
        assert_ne!(root_info(dir.path(), &platform).unwrap().key, a.key);
        assert_eq!(a.key.len(), 32);

        // 同一路径换了一块盘（卷 GUID 不同），不能沿用原来的索引。
        platform.insert(MockPlatform::fixed(&root, "A", 1));
        let first = root_info(&root, &platform).unwrap().key;
        let mut other = MockPlatform::fixed(&root, "A", 1);
        other.volume_guid = Some(r"\\?\Volume{another}\".into());
        platform.insert(other);
        assert_ne!(root_info(&root, &platform).unwrap().key, first);
    }
}
