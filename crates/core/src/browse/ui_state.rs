//! 界面状态记忆：`<数据目录>\state\ui-state.json`（R10.9）。读不出来就用默认值。
//!
//! 文件夹按「相对选片根目录」记，并记下是哪个根（预设 id 或直接选的路径）。外置盘换了
//! 盘符，同一个预设下仍能恢复到原来的位置；换了根目录则从头开始。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs_util::write_atomic;
use crate::{CoreError, Result};

/// 缩略图大小滑块的范围（界面上的格子边长，像素）。
pub const THUMB_SIZE_RANGE: (u32, u32) = (96, 384);
const DEFAULT_THUMB_SIZE: u32 = 168;
/// 记住的展开节点个数上限。
const MAX_EXPANDED: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CullUiState {
    /// 下面的相对路径属于哪个根目录（见 [`crate::config::RootChoice`]）。
    pub root_key: String,
    /// 上次打开的文件夹（相对根目录，空串是根）。
    pub folder: String,
    /// 展开着的节点（相对根目录）。
    pub expanded: Vec<String>,
    /// 是否一起显示子文件夹里的内容。
    pub include_sub: bool,
    /// 查看方式：`grid`（缩略图）/ `list`（详细信息）/ `loupe`（大图加缩略图条）。
    pub view: String,
    /// 排序字段和方向（第二轮 P8 使用）。
    pub sort: String,
    pub sort_desc: bool,
    pub thumb_size: u32,
    /// 拍摄信息面板、筛选面板开着没有。筛选条件本身不记。
    pub info_panel: bool,
    pub filter_panel: bool,
}

impl Default for CullUiState {
    fn default() -> Self {
        CullUiState {
            root_key: String::new(),
            folder: String::new(),
            expanded: Vec::new(),
            include_sub: true,
            view: "grid".into(),
            sort: "capture".into(),
            sort_desc: false,
            thumb_size: DEFAULT_THUMB_SIZE,
            info_panel: false,
            filter_panel: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub cull: CullUiState,
}

impl UiState {
    fn normalize(&mut self) {
        let cull = &mut self.cull;
        cull.thumb_size = cull
            .thumb_size
            .clamp(THUMB_SIZE_RANGE.0, THUMB_SIZE_RANGE.1);
        cull.expanded.truncate(MAX_EXPANDED);
    }
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("state").join("ui-state.json")
}

pub fn load(data_dir: &Path) -> UiState {
    let mut state: UiState = fs::read(file(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    state.normalize();
    state
}

pub fn save(data_dir: &Path, state: &UiState) -> Result<()> {
    let mut state = state.clone();
    state.normalize();
    let path = file(data_dir);
    let bytes =
        serde_json::to_vec_pretty(&state).map_err(|e| CoreError::InvalidConfig(e.to_string()))?;
    write_atomic(&path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tolerance() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(load(tmp.path()), UiState::default());
        assert!(load(tmp.path()).cull.include_sub, "默认包含子文件夹");
        let mut state = UiState::default();
        state.cull.folder = "a/b".into();
        state.cull.thumb_size = 9999;
        save(tmp.path(), &state).unwrap();
        let back = load(tmp.path());
        assert_eq!(back.cull.folder, "a/b");
        assert_eq!(back.cull.thumb_size, THUMB_SIZE_RANGE.1);
        fs::write(file(tmp.path()), b"{ broken").unwrap();
        assert_eq!(load(tmp.path()), UiState::default());
    }
}
