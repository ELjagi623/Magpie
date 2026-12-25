//! 拷贝记录、删除记录（第二轮 P4）和打标记录（第二轮 P9）：数据目录
//! `records\copied.jsonl`、`records\culled.jsonl`、`records\marked.jsonl`；取消拷贝时作废的
//! 拷贝记录在 `records\revoked.jsonl`。
//!
//! # 不变量
//!
//! - 这些文件是**唯一的真相**，只追加、不改写。备份索引库里的东西都是可以重建的缓存。
//! - `copied.jsonl`：只在一个文件**校验通过**（含「内容相同跳过」「续传」「此前已校验」）后
//!   追加一条，把「卡上文件」和「本地文件」对上。一条记录只说明当时的事实；本地文件现在
//!   是否还在、有没有变过，使用时必须重新核对（见 [`crate::classify`]）。
//! - `culled.jsonl`：本软件在选片中删除了拷过并校验过的文件时追加（写入见
//!   [`crate::recycle::culled`]，第二轮 P10）。一条记录要能当清卡依据，必须带拷贝时校验过
//!   的完整哈希、卡指纹和拷贝会话号，**并且** `copied.jsonl` 里有一条逐项一致的拷贝记录
//!   （[`RecordSet::culled_proof`]）；缺任何一项都只用于显示分类，清卡按「未确认」阻止。
//! - `revoked.jsonl`：取消拷贝并删除文件**之前**追加（落盘成功才删），说明某几次运行里
//!   写的某条拷贝记录作废，读取时直接去掉。这样被取消的拷贝不会被当成「以前拷过」。只作废
//!   取消的那个任务自己的记录；同一个卡文件以前别的任务拷过的记录照旧。
//! - 读取时跳过解析不了的行（进程被杀时最后一行可能只写了一半）。少读到记录只会让结论
//!   更保守（「已备份」变成「疑似」或「新素材」）。
//! - `marked.jsonl`：本软件改写 JPEG **之前**追加一条（落盘成功才改文件），记下改写前后
//!   整个文件的哈希和「本质」（标准 XMP 段以外全部字节）的哈希。它只说明「从内容 A 改成
//!   内容 B 是本软件做的，本质没变」。要拿它认备份，必须从拷贝记录里的原片哈希出发沿着
//!   这些记录一步步连到本地文件现在的内容（[`RecordSet::marked_chain`]）：中间被别的
//!   软件改过一次，链就断了（R3.9）。写进去但没改成的记录对不上任何现有文件，无害。
//! - 记录绝不写到素材卡上或项目文件夹里。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use cardcopy_platform::{Platform, file_stat};
use serde::{Deserialize, Serialize};

use crate::config::HashAlgorithm;
use crate::fs_util::comparable_path;
use crate::journal::mtime_ns;
use crate::library::root_info;
use crate::quickkey::{QuickKey, quick_key_of_file};
use crate::scan::join_rel;
use crate::{CoreError, Result};

const DIR_NAME: &str = "records";
pub const COPIED_FILE: &str = "copied.jsonl";
pub const CULLED_FILE: &str = "culled.jsonl";
pub const MARKED_FILE: &str = "marked.jsonl";
pub const REVOKED_FILE: &str = "revoked.jsonl";
/// 打标记录里链条本身用的算法（拷贝记录可能用别的算法，起点按它的算法比）。
pub const CHAIN_ALG: &str = "blake3";
pub const RECORD_VERSION: u32 = 1;

/// 卡上一个文件的身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFileId {
    /// 卡上相对路径。
    pub rel: String,
    pub size: u64,
    pub mtime_ns: u64,
    /// 快速指纹的十六进制部分。
    pub quick: String,
}

impl CardFileId {
    /// 是不是同一个卡上文件：路径（不分大小写）、大小、修改时间、快速指纹都一致。
    pub fn is(&self, rel: &str, mtime_ns: u64, key: &QuickKey) -> bool {
        self.size == key.size
            && self.mtime_ns == mtime_ns
            && self.quick == key.hex()
            && self.rel.to_lowercase() == rel.to_lowercase()
    }
}

/// 记录时本地文件的样子。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalFileRef {
    /// 当时存储根目录的标识（[`crate::library::root_info`]）；取不到为空。
    pub root_key: String,
    /// 相对该根目录的路径，`/` 分隔。
    pub rel: String,
    /// 完整路径（给人看和排查用）。
    pub path: String,
    pub size: u64,
    pub mtime_ns: u64,
    /// `卷序列号:文件索引`；取不到为 `None`。
    pub file_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedRecord {
    pub v: u32,
    /// 记录时间（RFC 3339）。
    pub at: String,
    pub session_id: String,
    pub card_fingerprint: String,
    pub card: CardFileId,
    /// `full_hash` 的算法。
    pub alg: String,
    /// 拷贝时读卡算出的完整哈希（与本地文件校验一致）。
    pub full_hash: String,
    pub local: LocalFileRef,
}

/// 取消拷贝时作废的一条拷贝记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedRecord {
    pub v: u32,
    pub at: String,
    /// 被取消的任务的各次运行（[`CopiedRecord::session_id`]）。
    pub sessions: Vec<String>,
    /// 卡上相对路径。
    pub card_rel: String,
    /// 本地完整路径（[`LocalFileRef::path`]）。
    pub path: String,
}

/// 选片中删掉的一个已备份文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CulledRecord {
    pub v: u32,
    pub at: String,
    /// 删除时所在存储根目录的标识。只有当前存储根目录的记录才参与分类。
    pub root_key: String,
    /// 被删掉的本地文件（相对该根目录）。
    pub rel: String,
    /// 拷贝时读卡算出、并和本地副本校验一致的完整哈希（取自那条拷贝记录）。
    pub full_hash: Option<String>,
    /// `full_hash` 的算法。
    #[serde(default)]
    pub alg: Option<String>,
    /// 当初那张卡的指纹。
    #[serde(default)]
    pub card_fingerprint: Option<String>,
    /// 当初那次拷贝的会话号。
    #[serde(default)]
    pub session_id: Option<String>,
    /// 当初从哪个卡上文件拷来的。
    pub card: CardFileId,
}

/// 「这个卡上文件在选片里删掉了」能作清卡依据时的内容证明：卡上文件**完整读出来**的
/// 哈希必须等于它。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CulledProof {
    pub alg: HashAlgorithm,
    pub full_hash: String,
}

/// 一个文件某一时刻的样子。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileState {
    pub size: u64,
    pub mtime_ns: u64,
    /// 算法名 → 整个文件的哈希。一定有 [`CHAIN_ALG`]，另外带上拷贝记录里出现过的算法。
    pub hashes: BTreeMap<String, String>,
}

impl FileState {
    pub fn hash(&self, alg: &str) -> Option<&str> {
        self.hashes.get(alg).map(String::as_str)
    }
}

/// 本软件对一个 JPEG 的一次改写。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkedRecord {
    pub v: u32,
    pub at: String,
    /// 改写时所在存储根目录的标识；取不到为空。
    pub root_key: String,
    /// 相对该根目录的路径，`/` 分隔。
    pub rel: String,
    pub path: String,
    /// 改写**后**文件的编号。
    pub file_id: Option<String>,
    /// 本质的 BLAKE3；改写前后一样（不一样的结果根本不会落盘）。
    pub essence: String,
    pub before: FileState,
    pub after: FileState,
}

impl MarkedRecord {
    /// 记录说的是不是这个位置上（或改名后同一个编号）的文件。
    pub fn is_at(&self, root_key: &str, rel: &str, file_id: Option<&str>, path: &Path) -> bool {
        (!root_key.is_empty()
            && self.root_key == root_key
            && self.rel.to_lowercase() == rel.to_lowercase())
            || (file_id.is_some() && self.file_id.as_deref() == file_id)
            || comparable_path(Path::new(&self.path)) == comparable_path(path)
    }
}

pub fn records_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR_NAME)
}

/// 追加写一个记录文件。每条记录一行；`sync` 之后才保证落盘。
pub struct Appender {
    file: File,
    path: PathBuf,
}

impl Appender {
    pub fn open(data_dir: &Path, name: &str) -> Result<Appender> {
        let path = records_dir(data_dir).join(name);
        let io_err = |e| CoreError::io(&path, e);
        fs::create_dir_all(records_dir(data_dir)).map_err(io_err)?;
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)
            .map_err(io_err)?;
        // 上次中断可能留下半行：先补一个换行，不让新记录接在它后面。
        let len = file.metadata().map_err(io_err)?.len();
        if len > 0 {
            let mut last = [0u8; 1];
            file.seek(SeekFrom::Start(len - 1)).map_err(io_err)?;
            file.read_exact(&mut last).map_err(io_err)?;
            if last[0] != b'\n' {
                file.write_all(b"\n").map_err(io_err)?;
            }
        }
        Ok(Appender { file, path })
    }

    pub fn append<T: Serialize>(&mut self, record: &T) -> Result<()> {
        let mut line = serde_json::to_vec(record)
            .map_err(|e| CoreError::io(&self.path, io::Error::other(e)))?;
        line.push(b'\n');
        self.file
            .write_all(&line)
            .map_err(|e| CoreError::io(&self.path, e))
    }

    pub fn sync(&mut self) -> Result<()> {
        self.file
            .sync_data()
            .map_err(|e| CoreError::io(&self.path, e))
    }
}

/// 一个目标文件夹在记录里怎么写：它属于哪个存储根目录。
struct TargetLocation {
    root_key: String,
    /// 目标文件夹相对该根目录的路径。
    rel: String,
}

/// 拷贝过程中追加 `copied.jsonl`。写记录失败不影响已经校验通过的拷贝（缺记录只会让以后
/// 的结论更保守），只记告警。
pub(crate) struct CopyRecorder {
    appender: Option<Appender>,
    targets: Vec<TargetLocation>,
}

/// [`CopyRecorder::record`] 要记的一个已校验文件。
pub(crate) struct VerifiedFile<'a> {
    pub target: usize,
    pub target_dir: &'a Path,
    /// 项目文件夹内相对路径。
    pub dest: &'a str,
    pub card_rel: &'a str,
    pub size: u64,
    pub card_mtime_ns: u64,
    pub full_hash: &'a str,
}

impl CopyRecorder {
    /// 目标在存储根目录里时按根目录记相对路径，否则以目标的上级目录为根。
    pub fn new(
        data_dir: &Path,
        storage_root: Option<&Path>,
        targets: &[PathBuf],
        platform: &dyn Platform,
    ) -> Self {
        let appender = Appender::open(data_dir, COPIED_FILE)
            .map_err(|e| tracing::warn!("{}", crate::t!("records.write_failed", error = e)))
            .ok();
        let targets = targets
            .iter()
            .map(|target| {
                let full = comparable_path(target);
                let base = storage_root
                    .filter(|root| full.starts_with(comparable_path(root)))
                    .or_else(|| target.parent())
                    .unwrap_or(target);
                let depth = full
                    .strip_prefix(comparable_path(base))
                    .map_or(0, |rest| rest.components().count());
                let parts: Vec<String> = target
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                TargetLocation {
                    root_key: root_info(base, platform).map_or(String::new(), |i| i.key),
                    rel: parts[parts.len().saturating_sub(depth)..].join("/"),
                }
            })
            .collect();
        CopyRecorder { appender, targets }
    }

    pub fn record(
        &mut self,
        session_id: &str,
        card_fingerprint: &str,
        alg: &str,
        f: VerifiedFile<'_>,
    ) {
        let Some(appender) = &mut self.appender else {
            return;
        };
        let path = join_rel(f.target_dir, f.dest);
        let result = (|| -> Result<()> {
            let io_err = |e| CoreError::io(&path, e);
            // 刚校验过的目标和卡上内容一致，指纹从目标算，不再多读一次卡。
            let (key, _) = quick_key_of_file(&path).map_err(io_err)?;
            let stat = file_stat(&path).map_err(io_err)?;
            if key.size != f.size || stat.size != f.size {
                return Err(io_err(io::Error::other("size changed after verification")));
            }
            let location = &self.targets[f.target];
            let rel = if location.rel.is_empty() {
                f.dest.to_string()
            } else {
                format!("{}/{}", location.rel, f.dest)
            };
            appender.append(&CopiedRecord {
                v: RECORD_VERSION,
                at: chrono::Local::now().to_rfc3339(),
                session_id: session_id.to_string(),
                card_fingerprint: card_fingerprint.to_string(),
                card: CardFileId {
                    rel: f.card_rel.to_string(),
                    size: f.size,
                    mtime_ns: f.card_mtime_ns,
                    quick: key.hex(),
                },
                alg: alg.to_string(),
                full_hash: f.full_hash.to_string(),
                local: LocalFileRef {
                    root_key: location.root_key.clone(),
                    rel,
                    path: path.display().to_string(),
                    size: stat.size,
                    mtime_ns: mtime_ns(stat.modified),
                    file_id: stat.file_id,
                },
            })
        })();
        if let Err(e) = result {
            tracing::warn!("{}", crate::t!("records.write_failed", error = e));
        }
    }

    pub fn sync(&mut self) {
        if let Some(appender) = &mut self.appender
            && let Err(e) = appender.sync()
        {
            tracing::warn!("{}", crate::t!("records.write_failed", error = e));
        }
    }
}

/// 按 (快速指纹, 大小) 查记录。
#[derive(Debug, Default)]
pub struct RecordSet {
    copied: HashMap<(String, u64), Vec<CopiedRecord>>,
    culled: HashMap<(String, u64), Vec<CulledRecord>>,
    marked: Vec<MarkedRecord>,
    /// (算法, 改写前的哈希) → 在 `marked` 里的位置。
    marked_from: HashMap<(String, String), Vec<usize>>,
    /// 解析不了而忽略的行数。
    pub ignored_lines: usize,
}

impl RecordSet {
    pub fn copied_for(&self, key: &QuickKey) -> &[CopiedRecord] {
        self.copied
            .get(&(key.hex(), key.size))
            .map_or(&[], Vec::as_slice)
    }

    pub fn culled_for(&self, key: &QuickKey) -> &[CulledRecord] {
        self.culled
            .get(&(key.hex(), key.size))
            .map_or(&[], Vec::as_slice)
    }

    /// 全部拷贝记录（顺序不定）。
    pub fn all_copied(&self) -> impl Iterator<Item = &CopiedRecord> {
        self.copied.values().flatten()
    }

    /// 这条删除记录能不能作清卡依据：带完整哈希、算法、卡指纹和会话号，并且有一条拷贝
    /// 记录在这些项和卡上文件身份上全部一致。手写的、旧格式的、对不上拷贝记录的一律
    /// 返回 `None`。
    pub fn culled_proof(&self, record: &CulledRecord) -> Option<CulledProof> {
        let hash = record.full_hash.as_deref().filter(|h| !h.is_empty())?;
        let alg = record.alg.as_deref()?;
        let fingerprint = record.card_fingerprint.as_deref()?;
        let session = record.session_id.as_deref()?;
        let parsed = HashAlgorithm::parse(alg)?;
        let key = (record.card.quick.clone(), record.card.size);
        let backed = self.copied.get(&key)?.iter().any(|c| {
            c.session_id == session
                && c.card_fingerprint == fingerprint
                && c.alg == alg
                && c.full_hash == hash
                && c.card.mtime_ns == record.card.mtime_ns
                && c.card.rel.to_lowercase() == record.card.rel.to_lowercase()
        });
        backed.then(|| CulledProof {
            alg: parsed,
            full_hash: hash.to_string(),
        })
    }

    pub fn copied_len(&self) -> usize {
        self.copied.values().map(Vec::len).sum()
    }

    /// 拷贝记录里出现过的哈希算法。
    pub fn copy_algorithms(&self) -> BTreeSet<String> {
        self.copied
            .values()
            .flatten()
            .map(|r| r.alg.clone())
            .collect()
    }

    pub fn has_marked(&self) -> bool {
        !self.marked.is_empty()
    }

    /// 从内容哈希是 `origin`（`alg` 算法）的原片出发，本软件的改写一步步能到达的全部记录。
    /// 每一步改写前的内容必须正是上一步改写后的内容，本质必须一直不变。返回的每条记录的
    /// `after` 都是「和原片只差本软件写的标记」的一个状态。
    pub fn marked_chain(&self, alg: &str, origin: &str) -> Vec<&MarkedRecord> {
        let from = |alg: &str, hash: &str| -> &[usize] {
            self.marked_from
                .get(&(alg.to_string(), hash.to_string()))
                .map_or(&[], Vec::as_slice)
        };
        let mut pending: Vec<usize> = from(alg, origin).to_vec();
        let mut seen: HashSet<usize> = pending.iter().copied().collect();
        let mut out = Vec::new();
        while let Some(i) = pending.pop() {
            let step = &self.marked[i];
            out.push(step);
            let Some(next) = step.after.hash(CHAIN_ALG) else {
                continue;
            };
            for &j in from(CHAIN_ALG, next) {
                if self.marked[j].essence == step.essence && seen.insert(j) {
                    pending.push(j);
                }
            }
        }
        out
    }

    /// 读全部记录文件。文件不存在就是没有记录；存在但读不出来返回错误。
    pub fn load(data_dir: &Path) -> io::Result<RecordSet> {
        let dir = records_dir(data_dir);
        let mut set = RecordSet::default();
        let mut ignored = 0;
        read_lines(&dir.join(COPIED_FILE), &mut ignored, |r: CopiedRecord| {
            let key = (r.card.quick.clone(), r.card.size);
            set.copied.entry(key).or_default().push(r);
        })?;
        let mut revoked: HashSet<(String, String, String)> = HashSet::new();
        read_lines(&dir.join(REVOKED_FILE), &mut ignored, |r: RevokedRecord| {
            for session in r.sessions {
                revoked.insert((session, r.card_rel.to_lowercase(), r.path.to_lowercase()));
            }
        })?;
        if !revoked.is_empty() {
            for list in set.copied.values_mut() {
                list.retain(|r| {
                    !revoked.contains(&(
                        r.session_id.clone(),
                        r.card.rel.to_lowercase(),
                        r.local.path.to_lowercase(),
                    ))
                });
            }
        }
        read_lines(&dir.join(CULLED_FILE), &mut ignored, |r: CulledRecord| {
            let key = (r.card.quick.clone(), r.card.size);
            set.culled.entry(key).or_default().push(r);
        })?;
        read_lines(&dir.join(MARKED_FILE), &mut ignored, |r: MarkedRecord| {
            let at = set.marked.len();
            for (alg, hash) in &r.before.hashes {
                let key = (alg.clone(), hash.clone());
                set.marked_from.entry(key).or_default().push(at);
            }
            set.marked.push(r);
        })?;
        set.ignored_lines = ignored;
        Ok(set)
    }
}

fn read_lines<T: for<'de> Deserialize<'de>>(
    path: &Path,
    ignored: &mut usize,
    mut each: impl FnMut(T),
) -> io::Result<()> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for line in BufReader::new(file).split(b'\n') {
        let line = line?;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice(&line) {
            Ok(record) => each(record),
            Err(_) => *ignored += 1,
        }
    }
    Ok(())
}

type Stamp = [Option<(u64, SystemTime)>; 4];

/// 记录文件没变时复用上次读到的内容（记录多时每次插卡都重读没有必要）。
#[derive(Default)]
pub struct RecordCache {
    cached: Mutex<Option<(Stamp, Arc<RecordSet>)>>,
}

impl RecordCache {
    pub fn load(&self, data_dir: &Path) -> io::Result<Arc<RecordSet>> {
        let dir = records_dir(data_dir);
        let stamp: Stamp = [COPIED_FILE, REVOKED_FILE, CULLED_FILE, MARKED_FILE].map(|name| {
            let m = fs::metadata(dir.join(name)).ok()?;
            Some((m.len(), m.modified().ok()?))
        });
        let mut cached = self.cached.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((s, set)) = cached.as_ref()
            && *s == stamp
        {
            return Ok(Arc::clone(set));
        }
        let set = Arc::new(RecordSet::load(data_dir)?);
        *cached = Some((stamp, Arc::clone(&set)));
        Ok(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(rel: &str) -> CulledRecord {
        CulledRecord {
            v: RECORD_VERSION,
            at: "2026-01-01T00:00:00+00:00".into(),
            root_key: "k".into(),
            rel: rel.into(),
            full_hash: None,
            alg: None,
            card_fingerprint: None,
            session_id: None,
            card: CardFileId {
                rel: rel.into(),
                size: 3,
                mtime_ns: 1,
                quick: QuickKey::new(3, b"abc", b"abc").hex(),
            },
        }
    }

    #[test]
    fn half_written_last_line_does_not_swallow_the_next_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Appender::open(dir.path(), CULLED_FILE).unwrap();
        a.append(&record("a.jpg")).unwrap();
        drop(a);
        let path = records_dir(dir.path()).join(CULLED_FILE);
        let mut text = fs::read(&path).unwrap();
        text.extend(b"{\"v\":1,\"at\"");
        fs::write(&path, text).unwrap();
        let mut a = Appender::open(dir.path(), CULLED_FILE).unwrap();
        a.append(&record("b.jpg")).unwrap();
        a.sync().unwrap();
        drop(a);

        let set = RecordSet::load(dir.path()).unwrap();
        let key = QuickKey::new(3, b"abc", b"abc");
        let rels: Vec<&str> = set.culled_for(&key).iter().map(|r| &*r.rel).collect();
        assert_eq!(rels, ["a.jpg", "b.jpg"]);
        assert_eq!(set.ignored_lines, 1);
        assert!(set.copied_for(&key).is_empty());
    }

    #[test]
    fn card_identity_needs_every_part() {
        let key = QuickKey::new(3, b"abc", b"abc");
        let id = record("DCIM/A.JPG").card;
        assert!(id.is("dcim/a.jpg", 1, &key));
        assert!(!id.is("DCIM/B.JPG", 1, &key));
        assert!(!id.is("DCIM/A.JPG", 2, &key));
        assert!(!id.is("DCIM/A.JPG", 1, &QuickKey::new(3, b"abd", b"abd")));
    }

    #[test]
    fn cache_reloads_when_the_file_grows() {
        let dir = tempfile::tempdir().unwrap();
        let cache = RecordCache::default();
        let key = QuickKey::new(3, b"abc", b"abc");
        assert!(cache.load(dir.path()).unwrap().culled_for(&key).is_empty());
        let mut a = Appender::open(dir.path(), CULLED_FILE).unwrap();
        a.append(&record("a.jpg")).unwrap();
        a.sync().unwrap();
        assert_eq!(cache.load(dir.path()).unwrap().culled_for(&key).len(), 1);
    }
}
