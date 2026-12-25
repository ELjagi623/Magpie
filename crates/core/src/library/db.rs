//! 索引库的表和读写。
//!
//! 路径一律是相对存储根目录、`/` 分隔；`path_key` 是它的小写形式（Windows 不分大小写）。
//! 根目录自身的相对路径是空串。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use super::LibraryError;
use super::walk::Listing;

pub const SCHEMA_VERSION: u32 = 1;

type DbResult<T> = std::result::Result<T, LibraryError>;

const SCHEMA: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE dirs(
    id INTEGER PRIMARY KEY, parent_id INTEGER, rel_path TEXT NOT NULL,
    path_key TEXT NOT NULL UNIQUE, mtime_ns INTEGER, listed_gen INTEGER NOT NULL DEFAULT 0);
CREATE INDEX dirs_parent ON dirs(parent_id);
CREATE TABLE files(
    path_key TEXT PRIMARY KEY, dir_id INTEGER NOT NULL, rel_path TEXT NOT NULL,
    name_lower TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL);
CREATE INDEX files_dir ON files(dir_id);
CREATE INDEX files_size ON files(size);
CREATE INDEX files_name ON files(name_lower);
CREATE TABLE facts(
    path_key TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
    change_time INTEGER NOT NULL, file_id TEXT, quick_key BLOB, full_hash TEXT, exif TEXT);
CREATE TABLE walk_queue(path_key TEXT PRIMARY KEY, rel_path TEXT NOT NULL);
";

/// 索引里的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub rel: String,
    pub size: u64,
    pub mtime_ns: i64,
}

impl FileRow {
    pub fn key(&self) -> String {
        path_key(&self.rel)
    }
}

/// 分类要比较的拍摄信息。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExifSummary {
    /// 相机记录的钟面时间（含亚秒）。
    pub capture: Option<String>,
    pub subsec: Option<String>,
    /// 记录的时区偏移（秒）。
    pub offset_secs: Option<i32>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// 从某个本地文件读到的内容信息，只在文件的这几项元数据都没变时有效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub size: u64,
    pub mtime_ns: i64,
    pub change_time: i64,
    pub file_id: Option<String>,
    /// 快速指纹的哈希部分。
    pub quick_key: Option<[u8; 32]>,
    pub exif: Option<ExifSummary>,
}

impl Facts {
    /// 元数据是否和当前文件一致。
    pub fn matches(&self, stat: &Facts) -> bool {
        self.size == stat.size
            && self.mtime_ns == stat.mtime_ns
            && self.change_time == stat.change_time
            && self.file_id == stat.file_id
    }
}

pub fn path_key(rel: &str) -> String {
    rel.to_lowercase()
}

fn name_of(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// 子树的范围：`键/` ≤ x < `键0`（`0` 紧跟在 `/` 后面）。
fn subtree_range(key: &str) -> (String, String) {
    (format!("{key}/"), format!("{key}0"))
}

pub struct Db {
    conn: Connection,
}

impl Db {
    /// 打开索引库。库损坏或版本不符时把旧文件改名留底、建一个新的，返回值第二项说明原因。
    /// 库只读、打不开等环境问题直接返回错误，不动旧文件。
    pub fn open(path: &Path) -> DbResult<(Db, Option<String>)> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        if !path.exists() {
            // 旧库被删掉但日志文件还在时，不能让它们作用到新库上。
            remove_sidecars(path);
            return Ok((Self::create(path)?, None));
        }
        if fs::metadata(path)?.permissions().readonly() {
            return Err(LibraryError::Unavailable(crate::t!(
                "library.read_only",
                path = path.display(),
            )));
        }
        match Self::open_existing(path) {
            Ok(db) => Ok((db, None)),
            Err(OpenProblem::Broken(reason)) => {
                set_aside(path)?;
                Ok((Self::create(path)?, Some(reason)))
            }
            Err(OpenProblem::Other(e)) => Err(e),
        }
    }

    fn connect(path: &Path) -> rusqlite::Result<Connection> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        // 掉电最多丢最近几批缓存，换来的是写入快得多。
        conn.execute_batch("PRAGMA synchronous=NORMAL")?;
        Ok(conn)
    }

    fn create(path: &Path) -> DbResult<Db> {
        let conn = Self::connect(path)?;
        conn.execute_batch(&format!("BEGIN;{SCHEMA}COMMIT;"))?;
        let db = Db { conn };
        db.set_meta("schema_version", &SCHEMA_VERSION.to_string())?;
        db.conn.execute(
            "INSERT INTO dirs(id, parent_id, rel_path, path_key) VALUES (1, NULL, '', '')",
            [],
        )?;
        db.conn.execute(
            "INSERT INTO walk_queue(path_key, rel_path) VALUES ('', '')",
            [],
        )?;
        Ok(db)
    }

    fn open_existing(path: &Path) -> std::result::Result<Db, OpenProblem> {
        let check = || -> rusqlite::Result<(Connection, Option<String>, String)> {
            let conn = Self::connect(path)?;
            let version = conn
                .query_row(
                    "SELECT value FROM meta WHERE key='schema_version'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            let health: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            Ok((conn, version, health))
        };
        match check() {
            Ok((conn, version, health)) => {
                if health != "ok" {
                    return Err(OpenProblem::Broken(health));
                }
                if version.as_deref() != Some(&SCHEMA_VERSION.to_string()) {
                    return Err(OpenProblem::Broken(format!(
                        "schema_version={}",
                        version.unwrap_or_default()
                    )));
                }
                let db = Db { conn };
                // 能写才算能用。
                db.set_meta("last_opened", &chrono::Utc::now().to_rfc3339())
                    .map_err(OpenProblem::Other)?;
                Ok(db)
            }
            Err(e) if is_damage(&e) => Err(OpenProblem::Broken(e.to_string())),
            Err(e) => Err(OpenProblem::Other(e.into())),
        }
    }

    pub fn meta(&self, key: &str) -> DbResult<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> DbResult<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    fn count(&self, sql: &str) -> DbResult<u64> {
        let n: i64 = self.conn.query_row(sql, [], |r| r.get(0))?;
        Ok(n as u64)
    }

    pub fn file_count(&self) -> DbResult<u64> {
        self.count("SELECT COUNT(*) FROM files")
    }

    pub fn queue_len(&self) -> DbResult<u64> {
        self.count("SELECT COUNT(*) FROM walk_queue")
    }

    /// 上次列目录时出错、还没有成功列过的目录数。
    pub fn unreadable_dirs(&self) -> DbResult<u64> {
        self.count("SELECT COUNT(*) FROM dirs WHERE listed_gen < 0")
    }

    /// 取最多 `n` 个等待列出的目录（相对路径）。
    pub(super) fn queued(&self, n: usize) -> DbResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rel_path FROM walk_queue LIMIT ?1")?;
        let rows = stmt.query_map([n as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 已经列过（或列出过错）的目录及记下的修改时间。
    pub(super) fn listed_dirs(&self) -> DbResult<Vec<(String, Option<i64>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT rel_path, mtime_ns FROM dirs WHERE listed_gen != 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 让这些目录重新列一遍。库里还不认识的目录，改为重列它最近的已知上级。
    pub(super) fn enqueue(&mut self, rels: &[String]) -> DbResult<()> {
        let tx = self.conn.transaction()?;
        {
            let mut find =
                tx.prepare_cached("SELECT rel_path FROM dirs WHERE path_key=?1 LIMIT 1")?;
            let mut add = tx.prepare_cached(
                "INSERT OR IGNORE INTO walk_queue(path_key, rel_path) VALUES (?1, ?2)",
            )?;
            for rel in rels {
                let mut key = path_key(rel);
                loop {
                    let known: Option<String> = find.query_row([&key], |r| r.get(0)).optional()?;
                    if let Some(rel) = known {
                        add.execute([&key, &rel])?;
                        break;
                    }
                    match key.rfind('/') {
                        Some(at) => key.truncate(at),
                        None if key.is_empty() => break,
                        None => key.clear(),
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 在一个事务里写入一批目录的列举结果。返回文件表是否有变化。
    pub(super) fn apply_listings(&mut self, listings: &[Listing]) -> DbResult<bool> {
        let tx = self.conn.transaction()?;
        let mut changed = false;
        for listing in listings {
            changed |= apply_listing(&tx, listing)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// 大小在 `sizes` 里的文件。
    pub fn files_by_size(&self, sizes: &[u64]) -> DbResult<Vec<FileRow>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rel_path, size, mtime_ns FROM files WHERE size=?1")?;
        let mut out = Vec::new();
        for size in sizes {
            for row in stmt.query_map([*size as i64], file_row)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// 文件名（小写）在 `names` 里的文件。
    pub fn files_by_name(&self, names: &[String]) -> DbResult<Vec<FileRow>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rel_path, size, mtime_ns FROM files WHERE name_lower=?1")?;
        let mut out = Vec::new();
        for name in names {
            for row in stmt.query_map([name], file_row)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn facts(&self, keys: &[String]) -> DbResult<HashMap<String, Facts>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT size, mtime_ns, change_time, file_id, quick_key, exif
             FROM facts WHERE path_key=?1",
        )?;
        let mut out = HashMap::new();
        for key in keys {
            let found = stmt
                .query_row([key], |r| {
                    let exif: Option<String> = r.get(5)?;
                    Ok(Facts {
                        size: r.get::<_, i64>(0)? as u64,
                        mtime_ns: r.get(1)?,
                        change_time: r.get(2)?,
                        file_id: r.get(3)?,
                        quick_key: r
                            .get::<_, Option<Vec<u8>>>(4)?
                            .and_then(|b| b.try_into().ok()),
                        // 解析不了的缓存当作没有，会重新读文件。
                        exif: exif.and_then(|s| serde_json::from_str(&s).ok()),
                    })
                })
                .optional()?;
            if let Some(f) = found {
                out.insert(key.clone(), f);
            }
        }
        Ok(out)
    }

    /// 把当场核对的结果写回来：不在了的删掉，变了的更新，新读到的内容信息存起来。
    pub fn write_back(
        &mut self,
        gone: &[String],
        changed: &[FileRow],
        facts: &[(String, Facts)],
    ) -> DbResult<()> {
        let tx = self.conn.transaction()?;
        for key in gone {
            tx.prepare_cached("DELETE FROM files WHERE path_key=?1")?
                .execute([key])?;
            tx.prepare_cached("DELETE FROM facts WHERE path_key=?1")?
                .execute([key])?;
        }
        for row in changed {
            tx.prepare_cached("UPDATE files SET size=?2, mtime_ns=?3 WHERE path_key=?1")?
                .execute(params![row.key(), row.size as i64, row.mtime_ns])?;
        }
        for (key, f) in facts {
            let exif = f.exif.as_ref().and_then(|e| serde_json::to_string(e).ok());
            tx.prepare_cached(
                "INSERT OR REPLACE INTO facts
                 (path_key, size, mtime_ns, change_time, file_id, quick_key, exif)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(params![
                key,
                f.size as i64,
                f.mtime_ns,
                f.change_time,
                f.file_id,
                f.quick_key.as_ref().map(|k| k.as_slice()),
                exif,
            ])?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn file_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        rel: r.get(0)?,
        size: r.get::<_, i64>(1)? as u64,
        mtime_ns: r.get(2)?,
    })
}

/// 删掉一个目录和它下面的一切。返回是否删掉过文件。
fn remove_subtree(tx: &Transaction<'_>, key: &str) -> rusqlite::Result<bool> {
    let (from, to) = subtree_range(key);
    let files = tx
        .prepare_cached("DELETE FROM files WHERE path_key >= ?1 AND path_key < ?2")?
        .execute([&from, &to])?;
    tx.prepare_cached("DELETE FROM facts WHERE path_key >= ?1 AND path_key < ?2")?
        .execute([&from, &to])?;
    for table in ["dirs", "walk_queue"] {
        tx.prepare_cached(&format!(
            "DELETE FROM {table} WHERE path_key=?1 OR (path_key >= ?2 AND path_key < ?3)"
        ))?
        .execute([key, &from, &to])?;
    }
    Ok(files > 0)
}

fn apply_listing(tx: &Transaction<'_>, listing: &Listing) -> rusqlite::Result<bool> {
    let (rel, files, subdirs, mtime_ns) = match listing {
        Listing::Dir {
            rel,
            files,
            subdirs,
            mtime_ns,
        } => (rel, files, subdirs, *mtime_ns),
        Listing::Gone { rel } => {
            let key = path_key(rel);
            if key.is_empty() {
                // 根目录本身不见了由服务层处理（根目录不可用），不清空索引。
                return Ok(false);
            }
            return remove_subtree(tx, &key);
        }
        Listing::Failed { rel } => {
            // 记下「没列成」：下次对账再试，期间结果标为不完整。
            let key = path_key(rel);
            tx.prepare_cached("UPDATE dirs SET listed_gen=-1, mtime_ns=NULL WHERE path_key=?1")?
                .execute([&key])?;
            tx.prepare_cached("DELETE FROM walk_queue WHERE path_key=?1")?
                .execute([&key])?;
            return Ok(false);
        }
    };
    let key = path_key(rel);
    let id: Option<i64> = tx
        .prepare_cached("SELECT id FROM dirs WHERE path_key=?1")?
        .query_row([&key], |r| r.get(0))
        .optional()?;
    // 上级目录重列时这个目录已经被删掉了。
    let Some(id) = id else {
        tx.prepare_cached("DELETE FROM walk_queue WHERE path_key=?1")?
            .execute([&key])?;
        return Ok(false);
    };
    let join = |name: &str| {
        if rel.is_empty() {
            name.to_string()
        } else {
            format!("{rel}/{name}")
        }
    };
    let mut changed = false;

    let mut old: HashMap<String, FileRow> = {
        let mut stmt =
            tx.prepare_cached("SELECT rel_path, size, mtime_ns FROM files WHERE dir_id=?1")?;
        stmt.query_map([id], file_row)?
            .map(|r| r.map(|r| (r.key(), r)))
            .collect::<rusqlite::Result<_>>()?
    };
    for file in files {
        let row = FileRow {
            rel: join(&file.name),
            size: file.size,
            mtime_ns: file.mtime_ns,
        };
        let file_key = row.key();
        if old.remove(&file_key).as_ref() == Some(&row) {
            continue;
        }
        changed = true;
        tx.prepare_cached(
            "INSERT OR REPLACE INTO files(path_key, dir_id, rel_path, name_lower, size, mtime_ns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![
            file_key,
            id,
            row.rel,
            name_of(&row.rel).to_lowercase(),
            row.size as i64,
            row.mtime_ns,
        ])?;
    }
    for gone in old.keys() {
        changed = true;
        tx.prepare_cached("DELETE FROM files WHERE path_key=?1")?
            .execute([gone])?;
        tx.prepare_cached("DELETE FROM facts WHERE path_key=?1")?
            .execute([gone])?;
    }

    let mut children: HashMap<String, i64> = {
        let mut stmt =
            tx.prepare_cached("SELECT path_key, listed_gen FROM dirs WHERE parent_id=?1")?;
        stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for name in subdirs {
        let child_rel = join(name);
        let child_key = path_key(&child_rel);
        let listed = children.remove(&child_key);
        if listed.is_none() {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO dirs(parent_id, rel_path, path_key) VALUES (?1, ?2, ?3)",
            )?
            .execute(params![id, child_rel, child_key])?;
        }
        // 新目录、还没列过或上次没列成的目录排进队列。
        if listed.is_none_or(|g| g <= 0) {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO walk_queue(path_key, rel_path) VALUES (?1, ?2)",
            )?
            .execute([&child_key, &child_rel])?;
        }
    }
    for gone in children.keys() {
        changed |= remove_subtree(tx, gone)?;
    }

    tx.prepare_cached("UPDATE dirs SET mtime_ns=?2, listed_gen=1 WHERE id=?1")?
        .execute(params![id, mtime_ns])?;
    tx.prepare_cached("DELETE FROM walk_queue WHERE path_key=?1")?
        .execute([&key])?;
    Ok(changed)
}

enum OpenProblem {
    /// 库本身坏了，应当重建。
    Broken(String),
    /// 环境问题（权限、占用、磁盘满），不能动旧库。
    Other(LibraryError),
}

/// 这个错误是否说明库文件本身坏了。
pub(super) fn is_damage(e: &rusqlite::Error) -> bool {
    match e {
        rusqlite::Error::SqliteFailure(f, message) => match f.code {
            ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => true,
            // 表或列不对（别的东西写过这个库）也按损坏处理。
            ErrorCode::Unknown => message
                .as_deref()
                .is_some_and(|m| m.starts_with("no such ") || m.contains("malformed")),
            _ => false,
        },
        rusqlite::Error::SqlInputError { msg, .. } => msg.starts_with("no such "),
        rusqlite::Error::InvalidColumnType(..) => true,
        _ => false,
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_sidecars(path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(sidecar(path, suffix));
    }
}

/// 坏掉的库改名留底（只留最近一份，免得越积越多）。
pub(super) fn set_aside(path: &Path) -> std::io::Result<()> {
    let backup = sidecar(path, ".bad");
    if backup.exists() {
        fs::remove_file(&backup)?;
    }
    fs::rename(path, &backup)?;
    remove_sidecars(path);
    Ok(())
}
