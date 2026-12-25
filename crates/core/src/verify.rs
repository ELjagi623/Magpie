//! 完整核实（第二轮 P5，R7.1）：把卡上文件和本地副本**两侧都完整读一遍**，哈希相同才算数。
//!
//! # 不变量
//!
//! - 一条「核实通过」只在这样的情况下产生：本次读了卡上文件的全部字节，又读了本地文件的
//!   全部字节，两次都绕过系统缓存，字节数都等于文件大小，哈希相同。拷贝记录、快速指纹、
//!   续传日志、以往的清单都**不能**代替这两次读取，它们只用来决定拿哪个本地文件来比。
//! - 本地候选必须通过 [`crate::localcopy`]：素材卡自身的任何东西都不算。
//! - **唯一的例外是本软件打过标记的 JPEG**（R3.9，第二轮 P9）。这时两个文件内容本来就
//!   不同，要同时满足全部下面几条才算通过：这次读到的卡上文件哈希 = 拷贝记录里的原片
//!   哈希；这次读到的本地文件哈希 = 打标记录里从那个原片一步步改到的某个状态
//!   （[`crate::records::RecordSet::marked_chain`]）；这次读到的两个文件的「本质」
//!   （标准 XMP 段以外全部字节）都等于记录里改写前的本质。记录只指明「该比什么」，
//!   通过与否看的仍然是这次实际读到的内容。
//! - 读取前后本地文件的大小、修改时间、变化时间、文件编号都没变；卡上文件读取前后的大小、
//!   修改时间和扫描时一致；每个文件读取前后卡仍是同一次插卡。
//! - 任何一步拿不准（读不出、不支持绕过缓存、查不清是不是卡上的东西）就记为没通过。
//! - 结果只属于这一次插卡：会话结束（拔卡、换介质）后整批作废（见 [`crate::clear`]）。
//! - 对卡和本地文件只读，不写任何记录。

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

use cardcopy_platform::Platform;

use crate::card::{Card, CardKind, human_bytes};
use crate::clear::{ConfirmSource, Confirmation};
use crate::config::HashAlgorithm;
use crate::grouping::AnalyzedFile;
use crate::hash::Hasher;
use crate::identity::media_changed;
use crate::import::check_same_card;
use crate::localcopy::{CardGuard, NotACopy};
use crate::records::RecordSet;
use crate::scan::join_rel;
use crate::xmp::jpeg::EssenceHasher;
use crate::{CoreError, Result};

const BUF_SIZE: usize = 1024 * 1024;

/// 核实没通过的原因（稳定代码，同时是语言文件里的键）。
pub mod code {
    /// 本地副本内容和卡上不一样。
    pub const CONTENT_DIFFERS: &str = "verify.failed.content_differs";
    /// 本地副本不在了，或大小对不上。
    pub const NO_CANDIDATE: &str = "verify.failed.no_candidate";
    /// 候选就在素材卡上。
    pub const ON_CARD: &str = "verify.failed.on_card";
    /// 查不清候选是不是卡上的东西。
    pub const UNIDENTIFIABLE: &str = "verify.failed.unidentifiable";
    pub const LOCAL_UNREADABLE: &str = "verify.failed.local_unreadable";
    /// 读的过程中本地文件变了。
    pub const LOCAL_CHANGED: &str = "verify.failed.local_changed";
    /// 这个位置不支持绕过系统缓存读取。
    pub const CACHED: &str = "verify.failed.cached";
    pub const CARD_UNREADABLE: &str = "verify.failed.card_unreadable";
    /// 卡上文件和分析时不一样了。
    pub const CARD_CHANGED: &str = "verify.failed.card_changed";
}

/// 一个要核实的卡上文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyItem {
    /// 卡上相对路径。
    pub rel: String,
    pub size: u64,
    pub modified: SystemTime,
    /// 拿来比对的本地文件，按顺序试，有一个一致就够。
    pub candidates: Vec<PathBuf>,
    /// 本软件打过标记时，本地副本允许是什么样（[`attach_mark_proofs`]）。
    pub marked: Vec<MarkProof>,
}

/// 「打过标记的副本」要对上的东西。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkProof {
    pub origin_alg: HashAlgorithm,
    /// 拷贝记录里原片的完整哈希。
    pub origin_hash: String,
    /// 原片「本质」的 BLAKE3。
    pub essence: String,
    /// 本软件改写出过的状态：(大小, `origin_alg` 的完整哈希)。
    pub states: Vec<(u64, String)>,
}

/// 按拷贝记录和打标记录给要核实的文件补上 [`MarkProof`]。没有记录就什么都不补，
/// 打过标记的副本会核实不通过。
pub fn attach_mark_proofs(items: &mut [VerifyItem], files: &[AnalyzedFile], records: &RecordSet) {
    if !records.has_marked() {
        return;
    }
    let analyzed: HashMap<&str, &AnalyzedFile> =
        files.iter().map(|f| (f.rel.as_str(), f)).collect();
    for item in items {
        let Some(file) = analyzed
            .get(item.rel.as_str())
            .filter(|f| (f.size, f.modified) == (item.size, item.modified))
        else {
            continue;
        };
        let Some(key) = file.info.quick_key.filter(|k| k.size == item.size) else {
            continue;
        };
        let card_mtime = crate::journal::mtime_ns(item.modified);
        for copy in records
            .copied_for(&key)
            .iter()
            .filter(|r| r.card.is(&item.rel, card_mtime, &key))
        {
            let Some(alg) = [
                HashAlgorithm::Blake3,
                HashAlgorithm::Xxh3,
                HashAlgorithm::Sha256,
            ]
            .into_iter()
            .find(|a| a.as_str() == copy.alg) else {
                continue;
            };
            for step in records.marked_chain(&copy.alg, &copy.full_hash) {
                let Some(hash) = step.after.hash(&copy.alg) else {
                    continue;
                };
                let state = (step.after.size, hash.to_string());
                match item.marked.iter_mut().find(|p| {
                    p.origin_alg == alg
                        && p.origin_hash == copy.full_hash
                        && p.essence == step.essence
                }) {
                    Some(proof) => {
                        if !proof.states.contains(&state) {
                            proof.states.push(state);
                        }
                    }
                    None => item.marked.push(MarkProof {
                        origin_alg: alg,
                        origin_hash: copy.full_hash.clone(),
                        essence: step.essence.clone(),
                        states: vec![state],
                    }),
                }
            }
        }
    }
}

/// 一次完整读取算出来的东西。
struct Digest {
    len: u64,
    /// 按设置里的算法。
    hash: String,
    /// 打标核对要用的其它算法。
    others: Vec<(HashAlgorithm, String)>,
    /// JPEG 的本质哈希；不需要或不是看得懂的 JPEG 时为空。
    essence: Option<String>,
}

impl Digest {
    fn of(&self, alg: HashAlgorithm, main: HashAlgorithm) -> Option<&str> {
        if alg == main {
            return Some(&self.hash);
        }
        self.others
            .iter()
            .find(|(a, _)| *a == alg)
            .map(|(_, h)| h.as_str())
    }
}

/// 本地内容是不是「和卡上这份原片只差本软件写的标记」。
fn only_marks_differ(
    proofs: &[MarkProof],
    main: HashAlgorithm,
    card: &Digest,
    local: &Digest,
) -> bool {
    proofs.iter().any(|p| {
        card.of(p.origin_alg, main) == Some(p.origin_hash.as_str())
            && card.essence.as_deref() == Some(p.essence.as_str())
            && local.essence.as_deref() == Some(p.essence.as_str())
            && local.of(p.origin_alg, main).is_some_and(|h| {
                p.states
                    .iter()
                    .any(|(size, hash)| *size == local.len && hash == h)
            })
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyFailure {
    pub rel: String,
    pub size: u64,
    pub modified: SystemTime,
    pub code: &'static str,
    pub detail: Option<String>,
    /// 这次比过（或查过）的全部本地路径。
    pub tried: Vec<PathBuf>,
    /// 其中读完后发现内容不同的那些。
    pub differing: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct Verification {
    /// 属于哪一次插卡。
    pub card_session_id: Option<u64>,
    pub confirmed: Vec<Confirmation>,
    pub failed: Vec<VerifyFailure>,
    /// 实际从卡上和本地读到的字节数。
    pub card_bytes_read: u64,
    pub local_bytes_read: u64,
    /// 用户中途取消；已经通过的仍然有效。
    pub cancelled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyProgress {
    pub files_done: usize,
    pub files_total: usize,
    /// 已读和预计要读的字节数（卡和本地两侧合计）。
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: String,
}

/// 还是不是这次插卡里的那张卡。
fn check_card(card: &Card, platform: &dyn Platform) -> Result<()> {
    check_same_card(card, platform)?;
    let ended = card.session.as_ref().is_some_and(|s| !s.is_live());
    let swapped = card.kind == CardKind::Volume
        && media_changed(
            card.volume.as_ref().and_then(|v| v.media_change_count),
            platform.media_change_count(&card.root),
        );
    if ended || swapped {
        return Err(CoreError::CardContentChanged(crate::t!(
            "verify.session_ended"
        )));
    }
    Ok(())
}

fn card_file_unchanged(path: &Path, item: &VerifyItem) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| {
        m.is_file() && m.len() == item.size && m.modified().ok() == Some(item.modified)
    })
}

enum ReadError {
    Cancelled,
    Cached,
    Io(io::Error),
}

struct Reading<'a> {
    platform: &'a dyn Platform,
    alg: HashAlgorithm,
    cancel: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(&VerifyProgress),
    progress: VerifyProgress,
    last: Instant,
    buf: Vec<u8>,
}

impl Reading<'_> {
    fn emit(&mut self, force: bool) {
        if force || self.last.elapsed().as_millis() >= 100 {
            self.last = Instant::now();
            (self.on_progress)(&self.progress);
        }
    }

    /// 绕过缓存读完整个文件（只读一遍）。读到的字节随时计进 `counter`。`proofs` 非空时
    /// 顺带算出打标核对要用的哈希。
    fn hash(
        &mut self,
        path: &Path,
        counter: &mut u64,
        proofs: &[MarkProof],
    ) -> std::result::Result<Digest, ReadError> {
        let (mut reader, uncached) = self.platform.open_for_verify(path).map_err(ReadError::Io)?;
        if !uncached {
            return Err(ReadError::Cached);
        }
        let mut hasher = Hasher::new(self.alg);
        let mut others: Vec<(HashAlgorithm, Hasher)> = Vec::new();
        for p in proofs {
            if p.origin_alg != self.alg && !others.iter().any(|(a, _)| *a == p.origin_alg) {
                others.push((p.origin_alg, Hasher::new(p.origin_alg)));
            }
        }
        let mut essence = (!proofs.is_empty()).then(EssenceHasher::default);
        let mut total = 0u64;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(ReadError::Cancelled);
            }
            let n = match reader.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ReadError::Io(e)),
            };
            hasher.update(&self.buf[..n]);
            for (_, other) in &mut others {
                other.update(&self.buf[..n]);
            }
            if let Some(essence) = &mut essence {
                essence.update(&self.buf[..n]);
            }
            total += n as u64;
            *counter += n as u64;
            self.progress.bytes_done += n as u64;
            self.emit(false);
        }
        Ok(Digest {
            len: total,
            hash: hasher.finish_hex(),
            others: others
                .into_iter()
                .map(|(a, h)| (a, h.finish_hex()))
                .collect(),
            essence: essence.and_then(EssenceHasher::finish),
        })
    }
}

struct Rejection {
    code: &'static str,
    detail: Option<String>,
}

fn rejection(why: NotACopy) -> Rejection {
    let (code, detail) = match why {
        NotACopy::Gone => (code::NO_CANDIDATE, None),
        NotACopy::Changed => (code::LOCAL_CHANGED, None),
        NotACopy::OnCard => (code::ON_CARD, None),
        NotACopy::Unidentifiable(e) => (code::UNIDENTIFIABLE, Some(e)),
    };
    Rejection { code, detail }
}

/// 原因越靠前越值得告诉用户（好几个候选各有各的问题时只报一个）。
fn severity(code: &str) -> usize {
    [
        code::CONTENT_DIFFERS,
        code::CACHED,
        code::LOCAL_UNREADABLE,
        code::LOCAL_CHANGED,
        code::UNIDENTIFIABLE,
        code::ON_CARD,
        code::NO_CANDIDATE,
    ]
    .iter()
    .position(|c| *c == code)
    .unwrap_or(usize::MAX)
}

/// 逐个核实。卡被拔出或换掉时返回错误（已经通过的也随会话一起作废）；取消时返回已经
/// 完成的部分。
pub fn verify_backup(
    card: &Card,
    items: &[VerifyItem],
    alg: HashAlgorithm,
    platform: &dyn Platform,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&VerifyProgress),
) -> Result<Verification> {
    check_card(card, platform)?;
    let total: u64 = items.iter().map(|i| i.size).sum();
    tracing::info!(
        "{}",
        crate::t!(
            "verify.log.start",
            count = items.len(),
            size = human_bytes(total),
        )
    );
    let guard = CardGuard::new(card, platform);
    let mut out = Verification {
        card_session_id: card.session_id(),
        ..Default::default()
    };
    let mut reading = Reading {
        platform,
        alg,
        cancel,
        on_progress,
        progress: VerifyProgress {
            files_total: items.len(),
            bytes_total: total.saturating_mul(2),
            ..Default::default()
        },
        last: Instant::now(),
        buf: vec![0u8; BUF_SIZE],
    };
    reading.emit(true);
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        reading.progress.current_file = item.rel.clone();
        reading.emit(false);
        debug_delay();
        let before = reading.progress.bytes_done;
        match verify_one(card, item, &guard, &mut reading, &mut out)? {
            Outcome::Confirmed(c) => out.confirmed.push(*c),
            Outcome::Failed(f) => {
                tracing::warn!(
                    "{}",
                    crate::t!(
                        "verify.log.failed",
                        file = f.rel,
                        reason = crate::i18n::tr(f.code, &[]),
                    )
                );
                out.failed.push(f);
            }
            Outcome::Cancelled => {
                out.cancelled = true;
                break;
            }
        }
        reading.progress.files_done += 1;
        // 提前判定失败的文件没读满：进度照样走完这一份。
        reading.progress.bytes_done = before.saturating_add(item.size.saturating_mul(2));
        reading.emit(false);
    }
    check_card(card, platform)?;
    reading.emit(true);
    tracing::info!(
        "{}",
        crate::t!(
            "verify.log.done",
            ok = out.confirmed.len(),
            failed = out.failed.len(),
            card = human_bytes(out.card_bytes_read),
            local = human_bytes(out.local_bytes_read),
        )
    );
    Ok(out)
}

/// 仅调试构建：环境变量 `CARDCOPY_DEBUG_FULL_VERIFY_DELAY_MS` 让完整核实每个文件前停一
/// 会儿，界面走查靠它稳定看到进度、点到取消。发布构建中不存在。
#[cfg(debug_assertions)]
fn debug_delay() {
    if let Some(ms) = std::env::var("CARDCOPY_DEBUG_FULL_VERIFY_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

#[cfg(not(debug_assertions))]
fn debug_delay() {}

enum Outcome {
    Confirmed(Box<Confirmation>),
    Failed(VerifyFailure),
    Cancelled,
}

fn verify_one(
    card: &Card,
    item: &VerifyItem,
    guard: &CardGuard<'_>,
    reading: &mut Reading<'_>,
    out: &mut Verification,
) -> Result<Outcome> {
    let platform = reading.platform;
    let card_path = join_rel(&card.root, &item.rel);
    let mut differing = Vec::new();
    let failed = |code, detail, differing: Vec<PathBuf>| {
        Outcome::Failed(VerifyFailure {
            rel: item.rel.clone(),
            size: item.size,
            modified: item.modified,
            code,
            detail,
            tried: item.candidates.clone(),
            differing,
        })
    };
    check_card(card, platform)?;
    if !card_file_unchanged(&card_path, item) {
        check_card(card, platform)?;
        return Ok(failed(code::CARD_CHANGED, None, differing));
    }

    // 先看哪些候选值得读：不在了、在卡上、大小不对的不用读卡就能排除。
    let mut worst: Option<Rejection> = None;
    let mut note = |r: Rejection| {
        if worst
            .as_ref()
            .is_none_or(|w| severity(r.code) < severity(w.code))
        {
            worst = Some(r);
        }
    };
    let mut usable = Vec::new();
    for candidate in &item.candidates {
        let possible_size = |size: u64| {
            size == item.size
                || item
                    .marked
                    .iter()
                    .any(|p| p.states.iter().any(|(s, _)| *s == size))
        };
        match guard.inspect(candidate, &card_path) {
            Ok(now) if possible_size(now.size) => usable.push(now),
            Ok(_) => note(rejection(NotACopy::Gone)),
            Err(why) => note(rejection(why)),
        }
    }
    if usable.is_empty() {
        let r = worst.unwrap_or(Rejection {
            code: code::NO_CANDIDATE,
            detail: None,
        });
        return Ok(failed(r.code, r.detail, differing));
    }

    let card_digest = match reading.hash(&card_path, &mut out.card_bytes_read, &item.marked) {
        Ok(digest) if digest.len == item.size => digest,
        Ok(_) => {
            check_card(card, platform)?;
            return Ok(failed(code::CARD_CHANGED, None, differing));
        }
        Err(ReadError::Cancelled) => return Ok(Outcome::Cancelled),
        Err(ReadError::Cached) => {
            return Ok(failed(code::CACHED, None, differing));
        }
        Err(ReadError::Io(e)) => {
            check_card(card, platform)?;
            return Ok(failed(
                code::CARD_UNREADABLE,
                Some(crate::diag::describe_io(&e)),
                differing,
            ));
        }
    };
    // 读完再查一次：读的过程中换了卡或文件变了，读到的东西不能算数。
    check_card(card, platform)?;
    if !card_file_unchanged(&card_path, item) {
        return Ok(failed(code::CARD_CHANGED, None, differing));
    }

    for before in usable {
        match reading.hash(&before.path, &mut out.local_bytes_read, &item.marked) {
            Ok(local) => match guard.inspect(&before.path, &card_path) {
                Ok(after) if before.unchanged(&after) => {
                    let same = local.len == item.size && local.hash == card_digest.hash;
                    if same || only_marks_differ(&item.marked, reading.alg, &card_digest, &local) {
                        check_card(card, platform)?;
                        return Ok(Outcome::Confirmed(Box::new(Confirmation {
                            rel: item.rel.clone(),
                            size: item.size,
                            modified: item.modified,
                            hash: card_digest.hash,
                            alg: reading.alg,
                            source: ConfirmSource::Verified,
                            local: after,
                        })));
                    }
                    differing.push(before.path.clone());
                    note(Rejection {
                        code: code::CONTENT_DIFFERS,
                        detail: Some(before.path.display().to_string()),
                    });
                }
                Ok(_) => note(rejection(NotACopy::Changed)),
                Err(why) => note(rejection(why)),
            },
            Err(ReadError::Cancelled) => return Ok(Outcome::Cancelled),
            Err(ReadError::Cached) => note(Rejection {
                code: code::CACHED,
                detail: Some(before.path.display().to_string()),
            }),
            Err(ReadError::Io(e)) => note(Rejection {
                code: code::LOCAL_UNREADABLE,
                detail: Some(crate::diag::describe_io(&e)),
            }),
        }
    }
    let r = worst.unwrap_or(Rejection {
        code: code::NO_CANDIDATE,
        detail: None,
    });
    Ok(failed(r.code, r.detail, differing))
}
