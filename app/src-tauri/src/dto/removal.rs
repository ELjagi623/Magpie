//! 删除到回收站（第二轮 P10，R14）给界面的数据。

use serde::{Deserialize, Serialize};

/// 整批不能删的原因。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DeleteRefusalDto {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DeleteItemDto {
    /// 打开着的文件夹里的号（取缩略图用）；`.xmp` 没有。
    pub id: Option<u64>,
    /// 相对打开的文件夹。
    pub path: String,
    pub name: String,
    /// `jpeg` / `raw` / `video` / `sidecar`。
    pub kind: &'static str,
    pub size: u64,
    /// `selected` / `pair` / `sidecar`。
    pub role: &'static str,
}

/// 删除确认框的内容（`preview_delete`）。只读。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct DeletePreviewDto {
    /// 不能删时的原因；有它时不能确认（0 个文件会被删）。
    pub refused: Option<DeleteRefusalDto>,
    /// 要删的照片和视频个数（含勾选带上的配对，不含 `.xmp`）。
    pub files: usize,
    /// 跟着 RAW 一起删的 `.xmp` 个数。
    pub sidecars: usize,
    /// 上面两样的总字节数。
    pub bytes: u64,
    /// 「同时删除同一次拍摄的 RAW / JPEG」会多删几个照片（不管现在勾没勾）。
    pub pair_extra: usize,
    pub include_pairs: bool,
    /// 选中里不是照片、视频、因此不删的个数。
    pub ignored: usize,
    pub items: Vec<DeleteItemDto>,
    /// 这份清单的指纹（每个文件的路径、大小、修改时间、文件编号）。确认时原样放进
    /// [`DeleteExpectation::token`]；执行时按现状重算，不一样就拒绝（审查 L4）。被拒绝时为空。
    pub token: String,
}

/// 确认框里显示过的数量和清单指纹：执行时现算的结果必须一样。
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct DeleteExpectation {
    pub files: usize,
    pub sidecars: usize,
    pub bytes: u64,
    /// 预览返回的 `token`（审查 L4：逐个文件比身份，不只比数量和总字节）。
    pub token: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DeleteProblemDto {
    pub path: String,
    pub name: String,
    /// `failed`（没删成或无法确认）/ `kept`（按规则保留）。
    pub status: &'static str,
    pub code: Option<&'static str>,
    pub message: Option<String>,
}

/// `delete_files` 的结果。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct DeleteResultDto {
    /// 进了回收站的个数（照片、视频和 `.xmp`）。
    pub deleted: usize,
    pub deleted_bytes: u64,
    /// 进了回收站的照片和视频（相对打开的文件夹），界面从列表里去掉。
    pub deleted_paths: Vec<String>,
    /// 没删成和保留的，逐个列出（R14.7）。
    pub problems: Vec<DeleteProblemDto>,
    /// 回收站出了说不清的情况，剩下的没有动。
    pub aborted: bool,
    /// 记作「备份过、已在选片中删除」的个数。
    pub culled: usize,
    /// 应当记下却没记下的个数。
    pub record_failures: usize,
}
