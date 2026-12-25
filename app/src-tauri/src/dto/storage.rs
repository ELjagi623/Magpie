//! 存储位置与预设（第二轮 P6）给界面的数据。

use cardcopy_core::presets::{Resolution, reason_text};
use serde::Serialize;

/// 当前选的存储根目录和全部预设此刻的状态。也是 `storage-changed` 事件的内容。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StorageDto {
    /// 还没选过时为空。
    pub current: Option<RootStatusDto>,
    pub presets: Vec<PresetDto>,
    /// 选片栏目的根目录。
    pub cull: super::cull::CullRootDto,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RootStatusDto {
    /// `preset` 或 `custom`（直接选的文件夹）。
    pub kind: &'static str,
    pub preset_id: Option<String>,
    /// 预设名；直接选的文件夹就是它的路径。
    pub name: String,
    /// 已连接时是现在的路径，否则是上次看到它时的路径。
    pub path: String,
    /// `connected` / `not_connected` / `unconfirmed`。只有 `connected` 能开始拷贝。
    pub state: &'static str,
    pub reason_code: Option<&'static str>,
    pub reason: Option<String>,
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PresetDto {
    pub id: String,
    pub name: String,
    pub path: String,
    pub state: &'static str,
    pub reason_code: Option<&'static str>,
    pub reason: Option<String>,
    pub free_bytes: Option<u64>,
    /// 现在选的就是它。
    pub selected: bool,
}

pub fn root_status_dto(preset_id: Option<String>, name: String, r: &Resolution) -> RootStatusDto {
    RootStatusDto {
        kind: if preset_id.is_some() {
            "preset"
        } else {
            "custom"
        },
        preset_id,
        name,
        path: r.shown.display().to_string(),
        state: r.state.code(),
        reason_code: r.reason,
        reason: r.reason.map(reason_text),
        free_bytes: r.free_bytes,
    }
}

pub fn preset_dto(id: &str, name: &str, selected: bool, r: &Resolution) -> PresetDto {
    PresetDto {
        id: id.to_string(),
        name: name.to_string(),
        path: r.shown.display().to_string(),
        state: r.state.code(),
        reason_code: r.reason,
        reason: r.reason.map(reason_text),
        free_bytes: r.free_bytes,
        selected,
    }
}

/// 轮询时判断「值不值得通知界面」用：剩余空间按约 100 MB 一档比较，免得别的程序一写
/// 东西就刷新。
pub fn coarse(dto: &StorageDto) -> StorageDto {
    let round = |free: Option<u64>| free.map(|f| f / 100_000_000);
    let mut out = dto.clone();
    if let Some(current) = &mut out.current {
        current.free_bytes = round(current.free_bytes);
    }
    for p in &mut out.presets {
        p.free_bytes = round(p.free_bytes);
    }
    if let Some(current) = &mut out.cull.current {
        current.free_bytes = round(current.free_bytes);
    }
    out
}
