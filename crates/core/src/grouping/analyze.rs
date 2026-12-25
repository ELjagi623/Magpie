//! 卡分析：读出卡上每个要拷的文件的拍摄信息和快速指纹。只读，每个文件只读开头的一小部分
//! 和结尾 64 KB。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use cardcopy_platform::Platform;

use crate::card::Card;
use crate::import::check_same_card;
use crate::media::{MediaInfo, MediaKind, MissingTime, read_info_keyed};
use crate::plan::CardScan;
use crate::scan::Category;
use crate::{CoreError, Result};

/// 分析过的一个文件。
#[derive(Debug, Clone, PartialEq)]
pub struct AnalyzedFile {
    /// 相对卡根目录的路径。
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    /// 「不认识的文件」：用户可以选择本次不拷。
    pub unknown: bool,
    pub info: MediaInfo,
}

/// 读 `scan` 里每个默认会拷贝的文件的信息。
///
/// 单个文件读不出来记为「读取出错」继续（之后归到「时间未知」，不会漏掉）；如果其实是
/// 卡被拔掉或换掉了，整个分析中止。`on_progress(已完成, 总数)`。
pub fn analyze_files(
    card: &Card,
    scan: &CardScan,
    platform: &dyn Platform,
    on_progress: &mut dyn FnMut(usize, usize),
    cancel: &AtomicBool,
) -> Result<Vec<AnalyzedFile>> {
    let total = scan.result.copyable_count();
    let mut out = Vec::with_capacity(total);
    on_progress(0, total);
    for file in scan.result.copyable() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        let info = match read_info_keyed(&file.path) {
            Ok(info) => info,
            Err(e) => {
                check_same_card(card, platform)?;
                tracing::warn!(
                    "{}",
                    crate::t!("analyze.log.read_failed", file = file.rel, error = e)
                );
                MediaInfo {
                    kind: MediaKind::of_name(&file.rel),
                    missing: Some(MissingTime::ReadError),
                    ..Default::default()
                }
            }
        };
        out.push(AnalyzedFile {
            rel: file.rel.clone(),
            path: file.path.clone(),
            size: file.size,
            modified: file.modified,
            unknown: file.category == Category::Unknown,
            info,
        });
        on_progress(out.len(), total);
    }
    // 读的过程中卡可能被换过。
    check_same_card(card, platform)?;
    let timed = out.iter().filter(|f| f.info.capture.is_some()).count();
    tracing::info!(
        "{}",
        crate::t!("analyze.log.done", count = out.len(), timed = timed)
    );
    Ok(out)
}
