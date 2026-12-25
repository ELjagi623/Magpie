//! 校验清单：每次拷卡一份，记录文件清单与校验结果，便于日后核对。
//!
//! 存放在数据目录 `manifests\<年>\<会话号>.json`，**不放进项目文件夹**（第二轮 R1.3）。
//! 写入为原子操作，且绝不覆盖已有清单。旧版本写在项目文件夹里的 `manifest.json`
//! 不读、不改、不删。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use cardcopy_platform::rename_no_replace;
use serde::{Deserialize, Serialize};

use crate::{CoreError, Result};

pub const MANIFEST_FORMAT: &str = "cardcopy-manifest";
pub const MANIFEST_VERSION: u32 = 2;
const DIR_NAME: &str = "manifests";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    pub session: Session,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub session_id: String,
    pub app_version: String,
    pub started_at: String,
    pub finished_at: String,
    /// `verified`（全部通过）或 `verify_failed`。
    pub status: String,
    pub hash_algorithm: String,
    pub layout: String,
    pub card: CardRecord,
    /// 本次写入的项目文件夹。
    pub targets: Vec<TargetRecord>,
    pub summary: Summary,
    pub files: Vec<FileRecord>,
    pub failures: Vec<FailureRecord>,
    /// 本次没有拷贝的项及原因。
    #[serde(default)]
    pub excluded: Vec<ExcludedRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardRecord {
    /// `volume` 或 `virtual`。
    pub kind: String,
    pub fingerprint: String,
    pub root: String,
    pub label: String,
    pub serial: Option<String>,
    pub fs_type: Option<String>,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetRecord {
    /// 项目文件夹的完整路径（拷贝时）。
    pub path: String,
    /// 目标所在卷的 GUID；查不到为空。
    pub volume_guid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub source_files: usize,
    pub source_bytes: u64,
    pub copied: usize,
    pub skipped_identical: usize,
    pub resumed: usize,
    pub already_verified: usize,
    pub failed: usize,
    pub verified_files: usize,
    pub verified_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRecord {
    /// 卡上相对路径。
    pub source: String,
    /// 在 [`Session::targets`] 中的下标。
    pub target: usize,
    /// 项目文件夹内相对路径；拷贝失败时可能为空。
    pub dest: Option<String>,
    pub size: u64,
    /// 源文件修改时间（RFC 3339）。
    pub modified: String,
    pub hash: Option<String>,
    /// `copied` / `skipped_identical` / `resumed` / `already_verified` / `failed`。
    pub action: String,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailureRecord {
    pub source: String,
    pub target: usize,
    pub dest: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExcludedRecord {
    pub source: String,
    /// `management` / `system` / `unknown_skipped`。
    pub category: String,
    pub reason_code: String,
    pub size: u64,
}

pub fn manifests_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR_NAME)
}

/// 保存一次拷贝的清单，返回文件路径。会话号撞上已有清单时在后面加序号
/// （`session.session_id` 随之更新），绝不覆盖。
pub fn save(data_dir: &Path, year: i32, mut session: Session) -> Result<PathBuf> {
    let dir = manifests_dir(data_dir).join(year.to_string());
    fs::create_dir_all(&dir).map_err(|e| CoreError::io(&dir, e))?;
    let base = session.session_id.clone();
    for n in 1..1000u32 {
        if n > 1 {
            session.session_id = format!("{base}-{n}");
        }
        let path = dir.join(format!("{}.json", session.session_id));
        if path.exists() {
            continue;
        }
        let manifest = Manifest {
            format: MANIFEST_FORMAT.into(),
            version: MANIFEST_VERSION,
            session: session.clone(),
        };
        let text = serde_json::to_string_pretty(&manifest)
            .map_err(|e| CoreError::Manifest(e.to_string()))?;
        let tmp = dir.join(format!("{}.tmp-{}", session.session_id, std::process::id()));
        let written = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()))
            .and_then(|_| rename_no_replace(&tmp, &path));
        match written {
            Ok(()) => return Ok(path),
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(CoreError::io(&path, e));
                }
            }
        }
    }
    Err(CoreError::Manifest(crate::t!(
        "import.manifest_name_taken",
        id = base,
    )))
}

/// 读取一份清单。
pub fn load(path: &Path) -> Result<Manifest> {
    let text = fs::read_to_string(path).map_err(|e| CoreError::io(path, e))?;
    serde_json::from_str(&text).map_err(|e| {
        CoreError::Manifest(crate::t!(
            "import.manifest_unreadable",
            path = path.display(),
            error = e,
        ))
    })
}

/// 全部清单文件的路径（还没有任何清单时返回空表）。
fn all_files(data_dir: &Path) -> Result<Vec<PathBuf>> {
    let root = manifests_dir(data_dir);
    let mut out = Vec::new();
    let years = match fs::read_dir(&root) {
        Ok(it) => it,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(CoreError::io(&root, e)),
    };
    for year in years {
        let year = year.map_err(|e| CoreError::io(&root, e))?.path();
        if !year.is_dir() {
            continue;
        }
        for file in fs::read_dir(&year).map_err(|e| CoreError::io(&year, e))? {
            let path = file.map_err(|e| CoreError::io(&year, e))?.path();
            if path.extension().is_some_and(|e| e == "json") {
                out.push(path);
            }
        }
    }
    Ok(out)
}

/// 全部清单，最新的在前。读不出的清单跳过并记 WARN（不改动它）。
pub fn list(data_dir: &Path) -> Result<Vec<(PathBuf, Session)>> {
    let mut out = Vec::new();
    for path in all_files(data_dir)? {
        match load(&path) {
            Ok(m) => out.push((path, m.session)),
            Err(e) => tracing::warn!("{e}"),
        }
    }
    out.sort_by(|a, b| (&b.1.started_at, &b.1.session_id).cmp(&(&a.1.started_at, &a.1.session_id)));
    Ok(out)
}

/// 按会话号找清单文件。会话号只含字母、数字、`-`、`_`，拒绝任何像路径的输入。
pub fn find(data_dir: &Path, session_id: &str) -> Result<Option<PathBuf>> {
    let valid = !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        return Ok(None);
    }
    let name = format!("{session_id}.json");
    Ok(all_files(data_dir)?
        .into_iter()
        .find(|p| p.file_name().is_some_and(|f| f == name.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, started: &str) -> Session {
        Session {
            session_id: id.into(),
            app_version: "0".into(),
            started_at: started.into(),
            finished_at: started.into(),
            status: "verified".into(),
            hash_algorithm: "blake3".into(),
            layout: "flat".into(),
            card: CardRecord {
                kind: "virtual".into(),
                fingerprint: "f".into(),
                root: "r".into(),
                label: "l".into(),
                serial: None,
                fs_type: None,
                total_bytes: None,
            },
            targets: vec![],
            summary: Summary {
                source_files: 0,
                source_bytes: 0,
                copied: 0,
                skipped_identical: 0,
                resumed: 0,
                already_verified: 0,
                failed: 0,
                verified_files: 0,
                verified_bytes: 0,
            },
            files: vec![],
            failures: vec![],
            excluded: vec![],
        }
    }

    #[test]
    fn saves_under_year_never_overwrites_and_lists_newest_first() {
        let d = tempfile::tempdir().unwrap();
        assert!(list(d.path()).unwrap().is_empty());
        let a = save(d.path(), 2026, session("s-a", "2026-01-01T00:00:00Z")).unwrap();
        assert_eq!(a, manifests_dir(d.path()).join("2026").join("s-a.json"));
        let original = fs::read(&a).unwrap();
        let again = save(d.path(), 2026, session("s-a", "2026-01-02T00:00:00Z")).unwrap();
        assert!(again.ends_with("s-a-2.json"));
        assert_eq!(fs::read(&a).unwrap(), original, "已有清单不能被覆盖");
        assert_eq!(load(&again).unwrap().session.session_id, "s-a-2");

        fs::write(manifests_dir(d.path()).join("2026/broken.json"), "{").unwrap();
        let ids: Vec<_> = list(d.path())
            .unwrap()
            .into_iter()
            .map(|(_, s)| s.session_id)
            .collect();
        assert_eq!(ids, ["s-a-2", "s-a"]);
        assert_eq!(find(d.path(), "s-a").unwrap(), Some(a));
        for bad in ["", "..\\s-a", "../s-a", "nope", "s-a.json"] {
            assert_eq!(find(d.path(), bad).unwrap(), None, "{bad}");
        }
    }
}
