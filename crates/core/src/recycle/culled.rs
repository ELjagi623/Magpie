//! 「选片里删掉的」删除记录（`records\culled.jsonl`，R3.10；清卡审查 M1）。
//!
//! # 不变量
//!
//! 这是清卡时唯一「电脑上没有副本也能放行」的依据，所以记录只在**能证明被删的本地文件
//! 就是当初拷过、校验过的那份内容**时才写：
//! - 删除**之前**把本地文件完整读出来：整个文件的哈希必须等于某条拷贝记录里拷贝时读卡
//!   算出的哈希；本软件打过标记的 JPEG 例外——它现在的内容必须在从那个哈希出发的打标
//!   记录链上，并且现在实读出的本质哈希和记录一致（和 R3.9 同一套证明）。
//! - 记录里的完整哈希、算法、卡指纹、会话号和卡上文件身份**全部照抄那条拷贝记录**。
//! - 证明不了（改过内容、没有拷贝记录、读不出来）就不写。少一条记录的后果只是下次插卡
//!   时它算「新素材」。

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::config::HashAlgorithm;
use crate::hash::Hasher;
use crate::media::MediaKind;
use crate::quickkey::quick_key_of_file;
use crate::records::{CHAIN_ALG, CopiedRecord, CulledRecord, RECORD_VERSION, RecordSet};
use crate::xmp::jpeg::EssenceHasher;

/// 按记录认「被删的这个本地文件当初是从卡上哪个文件拷来的」。一批删除建一次。
pub struct CulledFinder<'a> {
    records: &'a RecordSet,
    /// 打标记录链上每个状态的整文件哈希 → `(链起点的拷贝记录, 本质哈希)`。
    marked_ends: HashMap<&'a str, Vec<(&'a CopiedRecord, &'a str)>>,
}

impl<'a> CulledFinder<'a> {
    pub fn new(records: &'a RecordSet) -> Self {
        let mut marked_ends: HashMap<&str, Vec<(&CopiedRecord, &str)>> = HashMap::new();
        if records.has_marked() {
            for copy in records.all_copied() {
                for step in records.marked_chain(&copy.alg, &copy.full_hash) {
                    if let Some(end) = step.after.hash(CHAIN_ALG) {
                        marked_ends
                            .entry(end)
                            .or_default()
                            .push((copy, &step.essence));
                    }
                }
            }
        }
        CulledFinder {
            records,
            marked_ends,
        }
    }

    /// 删掉 `path` 这个文件时应当记下的原片（可能有几条：同一张卡文件拷过几次、拷到过
    /// 几处）。只读 `path`；没有任何可能时不做完整读取。
    pub fn sources(&self, path: &Path, kind: MediaKind) -> io::Result<Vec<&'a CopiedRecord>> {
        let (key, _) = quick_key_of_file(path)?;
        let direct = self.records.copied_for(&key);
        let marked = kind == MediaKind::Jpeg && !self.marked_ends.is_empty();
        if direct.is_empty() && !marked {
            return Ok(Vec::new());
        }
        let mut algorithms: BTreeSet<&str> = direct.iter().map(|r| r.alg.as_str()).collect();
        if marked {
            algorithms.insert(CHAIN_ALG);
        }
        let content = read_content(path, &algorithms, marked)?;
        if content.len != key.size {
            return Err(io::Error::other("file changed while being read"));
        }
        let mut out: Vec<&CopiedRecord> = direct
            .iter()
            .filter(|r| {
                r.card.size == content.len
                    && content.hashes.get(r.alg.as_str()) == Some(&r.full_hash)
            })
            .collect();
        if let (true, Some(essence), Some(now)) =
            (marked, &content.essence, content.hashes.get(CHAIN_ALG))
        {
            for (copy, recorded) in self.marked_ends.get(now.as_str()).into_iter().flatten() {
                if essence == recorded && !out.iter().any(|r| std::ptr::eq(*r, *copy)) {
                    out.push(copy);
                }
            }
        }
        // 同一个卡文件、同一份内容只记一次。
        out.sort_by_key(|r| {
            (
                r.card_fingerprint.clone(),
                r.card.rel.to_lowercase(),
                r.card.mtime_ns,
                r.full_hash.clone(),
                r.session_id.clone(),
            )
        });
        out.dedup_by(|a, b| {
            a.card_fingerprint == b.card_fingerprint
                && a.card.rel.to_lowercase() == b.card.rel.to_lowercase()
                && a.card.mtime_ns == b.card.mtime_ns
                && a.full_hash == b.full_hash
        });
        Ok(out)
    }
}

/// 按一条拷贝记录写出删除记录。`root_key`、`rel` 是被删文件现在所在的存储根目录和相对
/// 位置。
pub fn record_for(copy: &CopiedRecord, root_key: &str, rel: &str) -> CulledRecord {
    CulledRecord {
        v: RECORD_VERSION,
        at: chrono::Local::now().to_rfc3339(),
        root_key: root_key.to_string(),
        rel: rel.to_string(),
        full_hash: Some(copy.full_hash.clone()),
        alg: Some(copy.alg.clone()),
        card_fingerprint: Some(copy.card_fingerprint.clone()),
        session_id: Some(copy.session_id.clone()),
        card: copy.card.clone(),
    }
}

struct Content {
    len: u64,
    hashes: HashMap<String, String>,
    essence: Option<String>,
}

/// 读一遍文件，同时算几种整文件哈希和（需要时）JPEG 本质哈希。
fn read_content(path: &Path, algorithms: &BTreeSet<&str>, essence: bool) -> io::Result<Content> {
    let mut hashers: Vec<(&str, Hasher)> = algorithms
        .iter()
        .filter_map(|&name| Some((name, Hasher::new(HashAlgorithm::parse(name)?))))
        .collect();
    let mut essence = essence.then(EssenceHasher::default);
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut len = 0u64;
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        for (_, h) in &mut hashers {
            h.update(&buf[..n]);
        }
        if let Some(e) = &mut essence {
            e.update(&buf[..n]);
        }
        len += n as u64;
    }
    Ok(Content {
        len,
        hashes: hashers
            .into_iter()
            .map(|(name, h)| (name.to_string(), h.finish_hex()))
            .collect(),
        essence: essence.and_then(EssenceHasher::finish),
    })
}
