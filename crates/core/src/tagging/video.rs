//! 视频的标记（R12.15）：**不改写视频文件，也不在旁边建任何东西**，只记在数据目录的
//! `records\video-marks.jsonl` 里。所以 Lightroom 看不到视频的标记。
//!
//! 这是视频标记唯一的存放处（不是可以重建的缓存），所以和其它记录一样只追加。同一个文件
//! 以最后一条为准。按路径认；改名或移动（同一个盘里）后按文件编号认。两种认法都要求大小
//! 和修改时间没变。

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use cardcopy_platform::file_stat;
use serde::{Deserialize, Serialize};

use super::{WriteFailure, Written, code, raw_to_values};
use crate::fs_util::comparable_path;
use crate::journal::mtime_ns;
use crate::marks::{self, Marks};
use crate::media::MediaKind;
use crate::records::{Appender, RECORD_VERSION, records_dir};
use crate::xmp::{MarkEdit, RawMarks};

pub const VIDEO_MARKS_FILE: &str = "video-marks.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VideoRecord {
    v: u32,
    at: String,
    path: String,
    size: u64,
    mtime_ns: u64,
    file_id: Option<String>,
    rating: Option<String>,
    label: Option<String>,
}

impl VideoRecord {
    fn raw(&self) -> RawMarks {
        RawMarks {
            rating: self.rating.clone(),
            label: self.label.clone(),
        }
    }
}

fn path_key(path: &Path) -> String {
    comparable_path(path).to_string_lossy().to_lowercase()
}

#[derive(Debug, Default)]
pub struct VideoMarks {
    by_path: HashMap<String, VideoRecord>,
    by_id: HashMap<String, VideoRecord>,
}

impl VideoMarks {
    pub fn load(data_dir: &Path) -> io::Result<VideoMarks> {
        let mut out = VideoMarks::default();
        let file = match File::open(records_dir(data_dir).join(VIDEO_MARKS_FILE)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for line in BufReader::new(file).split(b'\n') {
            let Ok(record) = serde_json::from_slice::<VideoRecord>(&line?) else {
                continue;
            };
            if let Some(id) = &record.file_id {
                out.by_id.insert(id.clone(), record.clone());
            }
            out.by_path
                .insert(path_key(Path::new(&record.path)), record);
        }
        Ok(out)
    }

    /// 这个视频记过的标记。`file_id` 只在按路径认不出时才去取。
    pub fn get(
        &self,
        path: &Path,
        size: u64,
        mtime_ns: u64,
        file_id: impl FnOnce() -> Option<String>,
    ) -> Option<RawMarks> {
        if self.by_path.is_empty() {
            return None;
        }
        let same = |r: &&VideoRecord| r.size == size && r.mtime_ns == mtime_ns;
        self.by_path
            .get(&path_key(path))
            .filter(same)
            .or_else(|| file_id().and_then(|id| self.by_id.get(&id).filter(same)))
            .map(VideoRecord::raw)
    }
}

/// 记录文件没变时复用上次读到的内容。
#[derive(Default)]
pub struct VideoMarkCache {
    cached: Mutex<Option<(Stamp, Arc<VideoMarks>)>>,
}

/// 记录文件的大小和修改时间；还没有记录文件时为 `None`。
type Stamp = Option<(u64, SystemTime)>;

impl VideoMarkCache {
    /// 读不出来时当作没有记录。
    pub fn load(&self, data_dir: &Path) -> Arc<VideoMarks> {
        let file = records_dir(data_dir).join(VIDEO_MARKS_FILE);
        let stamp = fs::metadata(file)
            .ok()
            .and_then(|m| Some((m.len(), m.modified().ok()?)));
        let mut cached = self.cached.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((s, set)) = cached.as_ref()
            && *s == stamp
        {
            return Arc::clone(set);
        }
        let set = Arc::new(VideoMarks::load(data_dir).unwrap_or_else(|e| {
            tracing::warn!("cannot read video marks: {e}");
            VideoMarks::default()
        }));
        *cached = Some((stamp, Arc::clone(&set)));
        set
    }
}

/// 记过的标记换成显示用的样子。
pub fn shown(raw: &RawMarks) -> Marks {
    marks::combine(raw_to_values(raw), None)
}

/// 给一个视频打标。只读它的元数据。
pub fn write(data_dir: &Path, path: &Path, change: &MarkEdit) -> Result<Written, WriteFailure> {
    let stat = file_stat(path).map_err(|e| WriteFailure::io(&e))?;
    let modified = mtime_ns(stat.modified);
    let stored = VideoMarks::load(data_dir)
        .map_err(|e| WriteFailure::io(&e))?
        .get(path, stat.size, modified, || stat.file_id.clone());
    // 还没记过：现在显示的是旁边 `.xmp`（别的软件写的）里的内容。
    let before = match stored {
        Some(raw) => raw,
        None => {
            let sidecar = path.with_extension("xmp");
            let found = sidecar.is_file().then_some(&sidecar);
            let now = marks::read_marks(path, MediaKind::Video, found, None)
                .map_err(|e| WriteFailure::io(&e))?;
            RawMarks {
                rating: match (now.rejected, now.rating) {
                    (true, _) => Some("-1".to_string()),
                    (false, r) => r.map(|r| r.to_string()),
                },
                label: now.label,
            }
        }
    };
    let after = before.after(change);
    if shown(&after) == shown(&before) {
        return Ok(Written {
            changed: false,
            target: path.to_path_buf(),
            after: before.clone(),
            before,
        });
    }
    let record = VideoRecord {
        v: RECORD_VERSION,
        at: chrono::Local::now().to_rfc3339(),
        path: path.display().to_string(),
        size: stat.size,
        mtime_ns: modified,
        file_id: stat.file_id,
        rating: after.rating.clone(),
        label: after.label.clone(),
    };
    let append = || -> crate::Result<()> {
        let mut appender = Appender::open(data_dir, VIDEO_MARKS_FILE)?;
        appender.append(&record)?;
        appender.sync()
    };
    append().map_err(|e| WriteFailure {
        code: code::RECORD_FAILED,
        detail: Some(e.to_string()),
    })?;
    Ok(Written {
        changed: true,
        target: path.to_path_buf(),
        before,
        after,
    })
}
