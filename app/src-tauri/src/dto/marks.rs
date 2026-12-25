//! 打标（第二轮 P9）给界面的数据。

use cardcopy_core::marks::{Marks, label_color};
use serde::{Deserialize, Serialize};

/// 对一个文件要做的修改。两项都可以省略（省略 = 不动）。
#[derive(Debug, Clone, Deserialize)]
pub struct MarkItemInput {
    /// 打开着的文件夹里的号。
    pub id: u64,
    /// -1（拒绝）、0（清除星级）到 5。
    #[serde(default)]
    pub rating: Option<i8>,
    /// `Red` / `Yellow` / `Green` / `Blue` / `Purple`；空串表示去掉颜色标签。
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MarkSkipDto {
    /// 相对打开的文件夹。
    pub path: String,
    pub name: String,
    pub code: &'static str,
    pub message: String,
}

/// 打标、撤销、重做命令的回执。真正写没写成看 `mark-status` 事件。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct MarkAckDto {
    /// 排进队列的这次操作的号；没有任何文件要写时为空。
    pub op: Option<u64>,
    /// 里面有 DNG、而用户还没回答过 DNG 的问题：**什么都没写**，先问用户。
    pub needs_dng_consent: bool,
    pub dng_count: usize,
    /// 排进队列的文件。
    pub accepted: Vec<String>,
    /// 没排进队列的文件和原因。
    pub skipped: Vec<MarkSkipDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MarkValueDto {
    pub rating: Option<u8>,
    pub rejected: bool,
    pub label: Option<String>,
    pub label_color: Option<&'static str>,
}

impl From<Marks> for MarkValueDto {
    fn from(m: Marks) -> Self {
        MarkValueDto {
            rating: m.rating,
            rejected: m.rejected,
            label_color: m.label.as_deref().and_then(label_color),
            label: m.label,
        }
    }
}

/// `mark-status`：一个文件的写入结束了。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MarkStatusEvent {
    pub op: u64,
    /// `apply` / `undo` / `redo`。
    pub action: &'static str,
    /// 下指令时打开的文件夹的代号。
    pub generation: u64,
    pub path: String,
    pub name: String,
    /// `saved` / `failed`。**只有磁盘上确实是想要的样子才是 `saved`。**
    pub status: &'static str,
    pub code: Option<&'static str>,
    pub message: Option<String>,
    /// 文件里现在的标记；读不到时为空（界面退回写之前显示的）。
    pub marks: Option<MarkValueDto>,
    /// 队列里还没写完的文件数。
    pub remaining: usize,
}
