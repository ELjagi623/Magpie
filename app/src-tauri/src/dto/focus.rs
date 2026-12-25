//! 失焦照片筛查（第二轮 P11，R15，试验性）给界面的数据。

use serde::{Deserialize, Serialize};

use super::removal::DeletePreviewDto;

/// 严格程度 0 / 50 / 100 对应的分数阈值。中间的严格程度在相邻两个之间按对数线性换算
/// （公式见 `cardcopy_core::focus::threshold`），界面据此重新分类，不用重新分析。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusThresholdsDto {
    pub loose: f64,
    pub standard: f64,
    pub strict: f64,
}

/// 一个文件的分析结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusResultDto {
    /// 打开着的文件夹里的号。
    pub id: u64,
    /// 相对打开的文件夹。
    pub path: String,
    /// 整图锐度分数（越小越糊）；没算出来时为空。
    pub score: Option<f64>,
    /// 显示用的清晰度 0–100；没算出来时为空。
    pub sharpness: Option<u8>,
    /// 无法判断的原因代码；能判断时为空。和严格程度无关。
    pub unsure: Option<String>,
    /// 原因的文字。
    pub unsure_text: Option<String>,
    /// `jpeg` / `raw_preview`。
    pub source: String,
}

/// 正在进行的分析的进度。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusProgressDto {
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    /// 预计还要多少毫秒（做完一个之后才有）。
    pub eta_ms: Option<u64>,
}

/// `focus_state`：打开着的文件夹里已有的分析结果和保留标记。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusStateDto {
    pub generation: u64,
    pub results: Vec<FocusResultDto>,
    /// 标了保留的文件（相对打开的文件夹）。已打星、带颜色标签的另由界面按标记视为保留。
    pub kept: Vec<String>,
    pub thresholds: FocusThresholdsDto,
    /// 这个文件夹正在分析时的进度。
    pub running: Option<FocusProgressDto>,
    /// 保留标记读不出来时的原因（这时一键删除会被拒绝）。
    pub keep_error: Option<String>,
}

/// `start_focus` 的请求。
#[derive(Debug, Clone, Deserialize)]
pub struct FocusStartInput {
    /// 要分析的文件号（界面按「当前文件夹 / 筛选结果 / 选中的」给出）。
    pub ids: Vec<u64>,
    /// `all` / `jpeg` / `raw`。
    pub kinds: String,
    /// 已经分析过的也重新分析。
    #[serde(default)]
    pub force: bool,
}

/// `start_focus` 的回执。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusStartDto {
    /// 排进分析的个数（0 表示没有要分析的，不会有进度事件）。
    pub queued: usize,
    /// 已经分析过、这次跳过的个数。
    pub already: usize,
    /// 不是要分析的类型（视频、其它文件、没选的 JPEG / RAW）跳过的个数。
    pub skipped: usize,
}

/// `focus-progress` 事件：又分析完了一批。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusProgressEvent {
    /// 分析的是第几次打开的文件夹。
    pub generation: u64,
    pub progress: FocusProgressDto,
    pub results: Vec<FocusResultDto>,
}

/// 没分析成的一个文件。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusFailureDto {
    pub path: String,
    pub code: &'static str,
    pub message: String,
}

/// `focus-finished` 事件。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusFinishedEvent {
    pub generation: u64,
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    pub cancelled: bool,
    /// 取消的原因：`user`（点了取消）/ `folder`（换了文件夹、根目录或要弹出卡）。
    pub reason: Option<&'static str>,
    pub elapsed_ms: u64,
    /// 没分析成的（最多 50 个）。
    pub failures: Vec<FocusFailureDto>,
}

/// `set_focus_keep` 的结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusKeepDto {
    /// 现在标了保留的（相对打开的文件夹，只含这次涉及的文件）。
    pub kept: Vec<String>,
    /// 现在没标保留的。
    pub unkept: Vec<String>,
}

/// 一键删除疑似失焦（`preview_focus_delete`）：哪些会删、哪些按规则不删。只读。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FocusDeletePreviewDto {
    /// 和普通删除一样的确认内容（数量、大小、清单、配对选项、拒绝原因）。
    pub delete: DeletePreviewDto,
    /// 会删的文件号（疑似失焦、没标保留、没打星或标签）。确认时原样带回。
    pub candidates: Vec<u64>,
    /// 范围里按严格程度算是疑似失焦的个数。
    pub soft: usize,
    /// 疑似失焦但标了保留（或同一次拍摄的另一个文件标了保留）的个数。
    pub kept: usize,
    /// 疑似失焦但打过星或颜色标签（或同一次拍摄的另一个文件打过）的个数。
    pub marked: usize,
    /// 无法判断的个数（永远不删）。
    pub unsure: usize,
    /// 还没分析的个数。
    pub unanalyzed: usize,
    pub sharp: usize,
    pub strictness: f64,
}
