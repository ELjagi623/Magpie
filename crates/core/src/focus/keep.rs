//! 「保留」标记（R15.12、R15.13）：用户看过、决定留下的疑似失焦照片。一键删除永远不碰
//! 保留的照片。
//!
//! # 不变量
//!
//! - 保留标记**不写进照片文件**，也不在照片旁边建任何东西：只追加到数据目录的
//!   `records\focus-keep.jsonl`（和视频标记一样是唯一的存放处，不是可以清掉的缓存）。
//! - 和星级分开，不受严格程度、重新分析影响。
//! - 认法偏向「保留」：按完整路径认，或按「同一次拍摄」认（文件名 + 拍摄时间 + 机型都
//!   一样，文件夹改名、换盘符后仍认得）。两种认法里**最后记下的那条**说了算。认错的
//!   后果只会是多保护一张，不会少保护。
//! - 读取时跳过解析不了的行（进程被杀时最后一行可能只写了一半）。
//!
//! 已打星（或带颜色标签）的照片默认视为保留（R15.13）：那由调用方结合标记判断，不记在
//! 这里。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::records::{Appender, RECORD_VERSION, records_dir};

pub const KEEP_FILE: &str = "focus-keep.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeepRecord {
    v: u32,
    at: String,
    path: String,
    name: String,
    capture: Option<String>,
    model: Option<String>,
    keep: bool,
}

/// 一个文件的身份（认保留标记用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    /// 完整路径。
    pub path: String,
    pub name: String,
    /// 相机记录的拍摄时间原文。
    pub capture: Option<String>,
    pub model: Option<String>,
}

impl Shot {
    fn path_key(&self) -> String {
        path_key(&self.path)
    }

    fn shot_key(&self) -> Option<String> {
        shot_key(&self.name, self.capture.as_deref(), self.model.as_deref())
    }
}

fn path_key(path: &str) -> String {
    path.to_lowercase().replace('/', "\\")
}

/// 文件名、拍摄时间、机型都有时才能按「同一次拍摄」认。
fn shot_key(name: &str, capture: Option<&str>, model: Option<&str>) -> Option<String> {
    let (capture, model) = (capture?.trim(), model?.trim());
    if capture.is_empty() || model.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!("{}|{capture}|{model}", name.to_lowercase()))
}

/// 读进来的全部保留标记。
#[derive(Debug, Default)]
pub struct KeepMarks {
    /// 键 → （第几条, 保留与否）。
    by_path: HashMap<String, (usize, bool)>,
    by_shot: HashMap<String, (usize, bool)>,
}

impl KeepMarks {
    pub fn load(data_dir: &Path) -> io::Result<KeepMarks> {
        let mut out = KeepMarks::default();
        let file = match File::open(records_dir(data_dir).join(KEEP_FILE)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for (seq, line) in BufReader::new(file).split(b'\n').enumerate() {
            let Ok(r) = serde_json::from_slice::<KeepRecord>(&line?) else {
                continue;
            };
            out.by_path.insert(path_key(&r.path), (seq, r.keep));
            if let Some(key) = shot_key(&r.name, r.capture.as_deref(), r.model.as_deref()) {
                out.by_shot.insert(key, (seq, r.keep));
            }
        }
        Ok(out)
    }

    /// 这个文件现在是不是标了保留。
    pub fn is_kept(&self, shot: &Shot) -> bool {
        let by_path = self.by_path.get(&shot.path_key());
        let by_shot = shot.shot_key().and_then(|k| self.by_shot.get(&k));
        match (by_path, by_shot) {
            (Some(a), Some(b)) => {
                if a.0 >= b.0 {
                    a.1
                } else {
                    b.1
                }
            }
            (Some(a), None) | (None, Some(a)) => a.1,
            (None, None) => false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty() && self.by_shot.is_empty()
    }
}

/// 给这些文件标上（`keep = true`）或去掉保留。全部落盘后才返回。
pub fn set(data_dir: &Path, shots: &[Shot], keep: bool) -> Result<()> {
    if shots.is_empty() {
        return Ok(());
    }
    let at = chrono::Local::now().to_rfc3339();
    let mut appender = Appender::open(data_dir, KEEP_FILE)?;
    for s in shots {
        appender.append(&KeepRecord {
            v: RECORD_VERSION,
            at: at.clone(),
            path: s.path.clone(),
            name: s.name.clone(),
            capture: s.capture.clone(),
            model: s.model.clone(),
            keep,
        })?;
    }
    appender.sync()
}

/// 记录文件没变时复用上次读到的内容。
#[derive(Default)]
pub struct KeepCache {
    cached: Mutex<Option<(Stamp, Arc<KeepMarks>)>>,
}

type Stamp = Option<(u64, SystemTime)>;

impl KeepCache {
    /// 读不出来时返回错误：调用方不能把「读不出」当成「没有保留」去删照片。
    pub fn load(&self, data_dir: &Path) -> io::Result<Arc<KeepMarks>> {
        let file = records_dir(data_dir).join(KEEP_FILE);
        let stamp = fs::metadata(file)
            .ok()
            .and_then(|m| Some((m.len(), m.modified().ok()?)));
        let mut cached = self.cached.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((s, set)) = cached.as_ref()
            && *s == stamp
        {
            return Ok(Arc::clone(set));
        }
        let set = Arc::new(KeepMarks::load(data_dir)?);
        *cached = Some((stamp, Arc::clone(&set)));
        Ok(set)
    }

    /// 改过记录之后调用：下次一定重读（修改时间的精度可能分辨不出两次写入）。
    pub fn forget(&self) {
        *self.cached.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(path: &str, name: &str, capture: Option<&str>) -> Shot {
        Shot {
            path: path.into(),
            name: name.into(),
            capture: capture.map(str::to_string),
            model: Some("X-Pro3".into()),
        }
    }

    #[test]
    fn keep_follows_the_last_record_by_path_or_by_shot() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let a = shot("D:\\P\\A\\X.JPG", "X.JPG", Some("2026-11-27T10:00:00"));
        let b = shot("D:\\P\\B\\Y.JPG", "Y.JPG", None);
        assert!(KeepMarks::load(data).unwrap().is_empty());
        set(data, &[a.clone(), b.clone()], true).unwrap();
        let marks = KeepMarks::load(data).unwrap();
        assert!(marks.is_kept(&a) && marks.is_kept(&b));
        // 文件夹改名、换盘符：按同一次拍摄认得。
        let moved = shot("E:\\Q\\X.JPG", "X.JPG", Some("2026-11-27T10:00:00"));
        assert!(marks.is_kept(&moved));
        // 没有拍摄时间的只按路径认。
        assert!(!marks.is_kept(&shot("E:\\Q\\Y.JPG", "Y.JPG", None)));
        assert!(marks.is_kept(&shot("d:/p/b/y.jpg", "y.jpg", None)));
        // 另一张同名但时间不同的照片不算。
        assert!(!marks.is_kept(&shot("E:\\Q\\X.JPG", "X.JPG", Some("2026-11-27T10:00:01"))));
        // 取消后不再保留（两种认法都以最后一条为准）。
        set(data, std::slice::from_ref(&moved), false).unwrap();
        let marks = KeepMarks::load(data).unwrap();
        assert!(!marks.is_kept(&a) && !marks.is_kept(&moved));
        assert!(marks.is_kept(&b));
        // 半截行被跳过。
        let file = records_dir(data).join(KEEP_FILE);
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str("{\"v\":1,\"at\":");
        fs::write(&file, text).unwrap();
        let cache = KeepCache::default();
        assert!(cache.load(data).unwrap().is_kept(&b));
    }
}
