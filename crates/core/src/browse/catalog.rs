//! 选片用的拍摄信息缓存：`<数据目录>\cache\catalog.sqlite`。按规范化绝对路径存，只有
//! 大小和修改时间都对得上才用。
//!
//! 这是**可以随时删掉的缓存**：任何数据库错误都只记日志，浏览照常（重新读文件）。
//!
//! 第二轮 P11 起还存失焦筛查的结果（`focus` 表，[`Catalog::save_focus`]）：同样按路径 +
//! 大小 + 修改时间认，另带算法版本；丢了只是要重新分析。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, params};

use super::MediaSummary;
use crate::focus::{ALGO_VERSION, Outcome};

/// 缓存内容的含义变了就加一，旧缓存整个丢掉重读（2：加了标记和传感器尺寸）。
const SCHEMA_VERSION: i64 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// 规范化绝对路径（小写）。
    pub key: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub summary: MediaSummary,
    pub problem: Option<String>,
}

pub struct Catalog {
    path: PathBuf,
    conn: Mutex<Option<Connection>>,
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    conn.execute_batch("PRAGMA synchronous=NORMAL")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS media;
             CREATE TABLE media(key TEXT PRIMARY KEY, size INTEGER NOT NULL,
                 mtime INTEGER NOT NULL, summary TEXT NOT NULL, problem TEXT) WITHOUT ROWID;
             PRAGMA user_version={SCHEMA_VERSION};"
        ))?;
    }
    // 失焦筛查的结果（第二轮 P11）：自带算法版本，和上面的版本号无关。
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS focus(key TEXT PRIMARY KEY, size INTEGER NOT NULL,
             mtime INTEGER NOT NULL, algo INTEGER NOT NULL, result TEXT NOT NULL) WITHOUT ROWID;",
    )?;
    // 读一行，坏库在这里就能发现。
    conn.query_row(
        "SELECT count(*) FROM (SELECT 1 FROM media LIMIT 1)",
        [],
        |_| Ok(()),
    )?;
    Ok(conn)
}

fn open_or_rebuild(path: &Path) -> Option<Connection> {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    match open(path) {
        Ok(c) => Some(c),
        Err(first) => {
            tracing::warn!("catalog: rebuilding after error: {first}");
            for suffix in ["", "-wal", "-shm"] {
                let mut name = path.as_os_str().to_os_string();
                name.push(suffix);
                let _ = fs::remove_file(PathBuf::from(name));
            }
            open(path).map_err(|e| tracing::warn!("catalog: {e}")).ok()
        }
    }
}

impl Catalog {
    pub fn new(data_dir: &Path) -> Catalog {
        Catalog {
            path: data_dir.join("cache").join("catalog.sqlite"),
            conn: Mutex::new(None),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Option<T> {
        let mut slot = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            *slot = open_or_rebuild(&self.path);
        }
        let result = f(slot.as_mut()?);
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                tracing::warn!("catalog: {e}");
                // 下次重新打开（库坏了会重建）。
                *slot = None;
                None
            }
        }
    }

    /// `prefix` 之下（任意层级）的全部记录。`prefix` 以路径分隔符结尾。
    pub fn under(&self, prefix: &str) -> HashMap<String, Row> {
        let upper = format!("{prefix}\u{10FFFF}");
        self.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT key, size, mtime, summary, problem FROM media
                 WHERE key >= ?1 AND key < ?2",
            )?;
            let rows = stmt.query_map(params![prefix, upper], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            let mut out = HashMap::new();
            for row in rows {
                let (key, size, mtime_ns, summary, problem) = row?;
                let Ok(summary) = serde_json::from_str(&summary) else {
                    continue;
                };
                out.insert(
                    key.clone(),
                    Row {
                        key,
                        size: size as u64,
                        mtime_ns,
                        summary,
                        problem,
                    },
                );
            }
            Ok(out)
        })
        .unwrap_or_default()
    }

    pub fn save(&self, rows: &[Row]) {
        if rows.is_empty() {
            return;
        }
        self.with(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR REPLACE INTO media(key, size, mtime, summary, problem)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                for row in rows {
                    let summary = serde_json::to_string(&row.summary).unwrap_or_default();
                    stmt.execute(params![
                        row.key,
                        row.size as i64,
                        row.mtime_ns,
                        summary,
                        row.problem
                    ])?;
                }
            }
            tx.commit()
        });
    }

    // ---------- 失焦筛查的结果（第二轮 P11） ----------

    /// 存失焦分析结果（按当前算法版本）。
    pub fn save_focus(&self, rows: &[FocusRow]) {
        if rows.is_empty() {
            return;
        }
        self.with(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT OR REPLACE INTO focus(key, size, mtime, algo, result)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                for row in rows {
                    let result = serde_json::to_string(&row.outcome).unwrap_or_default();
                    stmt.execute(params![
                        row.key,
                        row.size as i64,
                        row.mtime_ns,
                        i64::from(ALGO_VERSION),
                        result
                    ])?;
                }
            }
            tx.commit()
        });
    }

    /// 这些文件（键、大小、修改时间）现有的分析结果：大小、修改时间和算法版本都对得上才算。
    pub fn focus_get(&self, wanted: &[(String, u64, i64)]) -> HashMap<String, Outcome> {
        if wanted.is_empty() {
            return HashMap::new();
        }
        self.with(|conn| {
            let mut stmt =
                conn.prepare_cached("SELECT size, mtime, algo, result FROM focus WHERE key = ?1")?;
            let mut out = HashMap::new();
            for (key, size, mtime) in wanted {
                let found = stmt
                    .query_row(params![key], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })
                    .map(Some)
                    .or_else(|e| match e {
                        rusqlite::Error::QueryReturnedNoRows => Ok(None),
                        e => Err(e),
                    })?;
                let Some((s, m, algo, result)) = found else {
                    continue;
                };
                if s as u64 != *size || m != *mtime || algo != i64::from(ALGO_VERSION) {
                    continue;
                }
                if let Ok(outcome) = serde_json::from_str(&result) {
                    out.insert(key.clone(), outcome);
                }
            }
            Ok(out)
        })
        .unwrap_or_default()
    }

    /// 本软件改写了文件但画面没变（打标）：结果改挂到新的大小和修改时间上。
    pub fn rekey_focus(&self, key: &str, old: (u64, i64), new: (u64, i64)) {
        if old == new {
            return;
        }
        self.with(|conn| {
            conn.execute(
                "UPDATE focus SET size = ?1, mtime = ?2 WHERE key = ?3 AND size = ?4 AND mtime = ?5",
                params![new.0 as i64, new.1, key, old.0 as i64, old.1],
            )
        });
    }
}

/// 一条失焦分析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct FocusRow {
    /// 规范化绝对路径（小写），和 [`Row::key`] 同一写法。
    pub key: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub outcome: Outcome,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_database_is_rebuilt() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("cache").join("catalog.sqlite");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, vec![7u8; 4096]).unwrap();
        let catalog = Catalog::new(tmp.path());
        let row = Row {
            key: "d:\\a\\1.jpg".into(),
            size: 5,
            mtime_ns: 9,
            summary: MediaSummary {
                model: Some("X".into()),
                ..Default::default()
            },
            problem: None,
        };
        catalog.save(std::slice::from_ref(&row));
        assert_eq!(catalog.under("d:\\a\\").get(&row.key), Some(&row));
        assert!(catalog.under("d:\\b\\").is_empty());
    }
}
