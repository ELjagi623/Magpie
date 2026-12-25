//! 取消拷贝：把这次任务写进电脑的文件删掉。**本模块永久删除用户电脑上的文件**，只在用户
//! 确认「取消并删除」之后由 [`crate::import`] 调用。
//!
//! # 不变量
//!
//! 1. **只删这个任务自己新建的文件。** 来源只有续传日志里带 `written` 的记录（见
//!    [`crate::journal`]）和本次运行刚写下的；而且只限这次拷贝计划里的文件。任务开始前就
//!    有的、「内容相同跳过」的、以前做完的任务拷的，都不在其中。
//! 2. **逐个文件当场核对，任何一项不符或查不清就保留**，并把原因告诉用户：
//!    - 目标文件夹还在开始时的那块盘上，路径上没有链接，是普通文件，不在素材卡上；
//!    - 大小、修改时间、文件编号和写完那一刻一样。只有文件系统的变化时间不同时（杀毒、
//!      索引软件会碰它），完整读一遍，内容还是拷过来的那份才算没动过；
//!    - 还是同一张卡、同一次插卡，卡上原片还在，大小、修改时间没变，快速指纹和本地一致。
//! 3. **先作废记录，再删文件。** 拷贝记录（[`crate::records::REVOKED_FILE`]）和续传日志都先
//!    写好并落盘；拷贝记录作废不了就不删。中途断电最多留下一个没有记录的多余文件，绝不会
//!    出现「文件没了，记录还说拷过」。
//! 4. 文件夹只删这个任务新建的、并且已经空了的。
//! 5. **对卡只读。**

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use cardcopy_platform::Platform;

use crate::card::{Card, human_bytes};
use crate::config::HashAlgorithm;
use crate::diag::describe_io;
use crate::hash::hash_reader;
use crate::import::check_same_card;
use crate::journal::{Journal, JournalRecord, WrittenAs, mtime_ns};
use crate::localcopy::{CardGuard, LocalCopy, NotACopy};
use crate::quickkey::quick_key_of_file;
use crate::records::{Appender, RECORD_VERSION, REVOKED_FILE, RevokedRecord};
use crate::scan::{SourceFile, join_rel};
use crate::{CoreError, Result};

/// 一次作废并落盘多少个文件的记录。
const BATCH: usize = 64;
/// 文件被短暂占用（杀毒软件、缩略图）时删除的尝试次数。
const DELETE_ATTEMPTS: u32 = 4;

/// 取消时保留一个文件的原因（稳定代码，同时是语言文件里的键）。
pub mod kept {
    /// 目标文件夹不在了，或那个位置换了一块盘。
    pub const DESTINATION_GONE: &str = "discard.kept.destination_gone";
    /// 写完之后被动过。
    pub const CHANGED: &str = "discard.kept.changed";
    /// 不是普通文件，或路径上有链接。
    pub const NOT_PLAIN: &str = "discard.kept.not_plain";
    /// 在素材卡上。
    pub const ON_CARD: &str = "discard.kept.on_card";
    /// 说不清它是哪个文件。
    pub const UNIDENTIFIABLE: &str = "discard.kept.unidentifiable";
    /// 卡拔了或换了，没法确认原片还在。
    pub const CARD_GONE: &str = "discard.kept.card_gone";
    /// 卡上原片不在了，或和这份对不上。
    pub const ORIGINAL_DIFFERS: &str = "discard.kept.original_differs";
    /// 作废不了拷贝记录。
    pub const RECORDS_FAILED: &str = "discard.kept.records_failed";
    pub const DELETE_FAILED: &str = "discard.kept.delete_failed";
}

/// 没有删掉的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptCopy {
    pub path: PathBuf,
    /// 卡上相对路径；半截临时文件为空。
    pub source: String,
    pub size: u64,
    /// [`kept`] 里的代码。
    pub code: &'static str,
    pub detail: Option<String>,
}

/// 取消并删除的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscardReport {
    pub deleted_files: usize,
    pub deleted_bytes: u64,
    /// 已经不在了、不用删的文件数。
    pub already_gone: usize,
    pub removed_folders: usize,
    pub kept: Vec<KeptCopy>,
}

/// 这个任务写进电脑的一个文件。
#[derive(Debug, Clone)]
pub(crate) struct OwnFile {
    pub target: usize,
    pub src: SourceFile,
    /// 相对目标文件夹。
    pub dest: String,
    /// 拷贝时卡上文件的大小和修改时间。
    pub size: u64,
    pub card_mtime_ns: u64,
    pub alg: String,
    pub hash: String,
    /// 写完那一刻的样子；当时就查不清的为 `None`（那就不能删）。
    pub written: Option<WrittenAs>,
    /// 是同一个任务上次中断前拷的。
    pub earlier: bool,
}

pub(crate) struct Discard<'a> {
    pub card: &'a Card,
    pub platform: &'a dyn Platform,
    pub data_dir: &'a Path,
    pub targets: &'a [PathBuf],
    pub files: Vec<OwnFile>,
    /// （目标下标, 相对路径）：这个任务新建的文件夹。
    pub dirs: Vec<(usize, String)>,
    /// 每个目标：这个任务的各次运行。
    pub sessions: Vec<Vec<String>>,
    /// 没能清掉的临时文件。
    pub leftover: Option<PathBuf>,
    /// 目标还在开始时的那块盘上。
    pub same_volume: &'a dyn Fn(usize) -> bool,
}

/// 核对之后的决定。
enum Verdict {
    Delete(LocalCopy),
    /// 已经不在了。
    Gone,
}

type Kept = (&'static str, Option<String>);

/// `base` 里的 `rel` 一路都是普通目录项（没有链接、联接点）时返回它的完整路径；不在了返回
/// `Ok(None)`。
fn plain_path(base: &Path, rel: &str) -> std::result::Result<Option<PathBuf>, Kept> {
    let path = join_rel(base, rel);
    let inside = path
        .strip_prefix(base)
        .is_ok_and(|r| r.components().all(|c| matches!(c, Component::Normal(_))));
    if !inside {
        return Err((kept::NOT_PLAIN, None));
    }
    let mut at = base.to_path_buf();
    for part in path
        .strip_prefix(base)
        .into_iter()
        .flat_map(Path::components)
    {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return Err((kept::NOT_PLAIN, None)),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err((kept::UNIDENTIFIABLE, Some(describe_io(&e)))),
        }
    }
    Ok(Some(path))
}

impl Discard<'_> {
    pub fn run(
        mut self,
        journals: &mut [Journal],
        on_file: &mut dyn FnMut(&OwnFile),
    ) -> DiscardReport {
        let mut report = DiscardReport::default();
        let files = std::mem::take(&mut self.files);
        tracing::info!(
            "{}",
            crate::t!(
                "discard.log.start",
                count = files.len(),
                size = human_bytes(files.iter().map(|f| f.size).sum()),
            )
        );
        for batch in files.chunks(BATCH) {
            self.batch(batch, journals, on_file, &mut report);
        }
        if let Some(tmp) = &self.leftover
            && let Err(e) = delete(tmp)
        {
            report.kept.push(KeptCopy {
                path: tmp.clone(),
                source: String::new(),
                size: fs::metadata(tmp).map_or(0, |m| m.len()),
                code: kept::DELETE_FAILED,
                detail: Some(describe_io(&e)),
            });
        }
        report.removed_folders = self.remove_folders();
        for (journal, sessions) in journals.iter_mut().zip(&self.sessions) {
            // 留下来的文件从此归用户，以后的取消不再碰它们。
            let done = JournalRecord::Finished {
                session: sessions.last().cloned().unwrap_or_default(),
            };
            if let Err(e) = journal.append(&done).and_then(|()| journal.sync()) {
                tracing::warn!("{}", crate::t!("discard.log.journal_failed", error = e));
            }
        }
        tracing::info!(
            "{}",
            crate::t!(
                "discard.log.done",
                deleted = report.deleted_files,
                size = human_bytes(report.deleted_bytes),
                kept = report.kept.len(),
                gone = report.already_gone,
                folders = report.removed_folders,
            )
        );
        for k in &report.kept {
            tracing::warn!(
                "{}",
                crate::t!(
                    "discard.log.kept",
                    path = k.path.display(),
                    reason = reason_text(k.code, k.detail.as_deref()),
                )
            );
        }
        report
    }

    fn batch(
        &self,
        batch: &[OwnFile],
        journals: &mut [Journal],
        on_file: &mut dyn FnMut(&OwnFile),
        report: &mut DiscardReport,
    ) {
        let guard = CardGuard::new(self.card, self.platform);
        let mut keep = |f: &OwnFile, (code, detail): Kept| {
            report.kept.push(KeptCopy {
                path: join_rel(&self.targets[f.target], &f.dest),
                source: f.src.rel.clone(),
                size: f.size,
                code,
                detail,
            });
        };
        let mut todo = Vec::with_capacity(batch.len());
        for f in batch {
            match self.check(&guard, f) {
                Ok(v) => todo.push((f, v)),
                Err(why) => {
                    keep(f, why);
                    on_file(f);
                }
            }
        }
        if let Err(e) = self.revoke(todo.iter().map(|(f, _)| *f)) {
            for (f, _) in todo {
                keep(f, (kept::RECORDS_FAILED, Some(e.to_string())));
                on_file(f);
            }
            return;
        }
        // 续传日志写不进去不妨碍删除：文件没了，续传时自然会重拷。
        for (f, _) in &todo {
            let record = JournalRecord::Discarded {
                src: f.src.rel.clone(),
                dest: f.dest.clone(),
            };
            if let Err(e) = journals[f.target].append(&record) {
                tracing::warn!("{}", crate::t!("discard.log.journal_failed", error = e));
            }
        }
        for journal in journals.iter_mut() {
            let _ = journal.sync();
        }
        let mut deleted = (0, 0);
        let mut gone = 0;
        for (f, verdict) in todo {
            let outcome = match verdict {
                Verdict::Gone => {
                    gone += 1;
                    Ok(())
                }
                Verdict::Delete(seen) => self.delete_checked(&guard, f, &seen).map(|()| {
                    deleted.0 += 1;
                    deleted.1 += f.size;
                }),
            };
            if let Err(why) = outcome {
                keep(f, why);
            }
            on_file(f);
        }
        report.deleted_files += deleted.0;
        report.deleted_bytes += deleted.1;
        report.already_gone += gone;
    }

    /// 不变量 2 的全部检查。
    fn check(&self, guard: &CardGuard<'_>, f: &OwnFile) -> std::result::Result<Verdict, Kept> {
        if !(self.same_volume)(f.target) {
            return Err((kept::DESTINATION_GONE, None));
        }
        let Some(path) = plain_path(&self.targets[f.target], &f.dest)? else {
            return Ok(Verdict::Gone);
        };
        let written = f.written.as_ref().ok_or((kept::UNIDENTIFIABLE, None))?;

        // ---- 卡上原片还在，还是那一份 ----
        let card_ok = || {
            check_same_card(self.card, self.platform)
                .map_err(|e| (kept::CARD_GONE, Some(e.to_string())))
        };
        card_ok()?;
        let original = fs::metadata(&f.src.path)
            .map_err(|e| (kept::ORIGINAL_DIFFERS, Some(describe_io(&e))))?;
        let original_time = original.modified().map_or(0, mtime_ns);
        if !original.is_file() || original.len() != f.size || original_time != f.card_mtime_ns {
            return Err((kept::ORIGINAL_DIFFERS, None));
        }

        // ---- 本地这份还是当初写的那份 ----
        let now = guard.inspect(&path, &f.src.path).map_err(|why| match why {
            NotACopy::Gone => (kept::NOT_PLAIN, None),
            NotACopy::Changed => (kept::CHANGED, None),
            NotACopy::OnCard => (kept::ON_CARD, None),
            NotACopy::Unidentifiable(e) => (kept::UNIDENTIFIABLE, Some(e)),
        })?;
        if now.size != f.size
            || mtime_ns(now.modified) != written.mtime_ns
            || now.file_id != written.file_id
        {
            return Err((kept::CHANGED, None));
        }
        if now.change_time != written.change_time {
            let same = HashAlgorithm::parse(&f.alg)
                .and_then(|alg| {
                    let file = fs::File::open(&path).ok()?;
                    hash_reader(file, alg, &mut vec![0; 1 << 20], |_| Ok(())).ok()
                })
                .is_some_and(|(hash, _)| hash == f.hash);
            if !same {
                return Err((kept::CHANGED, None));
            }
        }

        // ---- 两边内容对得上 ----
        let (card_key, _) = quick_key_of_file(&f.src.path)
            .map_err(|e| (kept::ORIGINAL_DIFFERS, Some(describe_io(&e))))?;
        let (local_key, _) =
            quick_key_of_file(&path).map_err(|e| (kept::UNIDENTIFIABLE, Some(describe_io(&e))))?;
        card_ok()?;
        if card_key != local_key {
            return Err((kept::ORIGINAL_DIFFERS, None));
        }
        Ok(Verdict::Delete(now))
    }

    /// 动手前最后看一眼：还是刚才检查的那个文件，卡也还在。
    fn delete_checked(
        &self,
        guard: &CardGuard<'_>,
        f: &OwnFile,
        seen: &LocalCopy,
    ) -> std::result::Result<(), Kept> {
        check_same_card(self.card, self.platform)
            .map_err(|e| (kept::CARD_GONE, Some(e.to_string())))?;
        if !(self.same_volume)(f.target) {
            return Err((kept::DESTINATION_GONE, None));
        }
        guard
            .still_there(seen, &f.src.path)
            .map_err(|_| (kept::CHANGED, None))?;
        delete(&seen.path).map_err(|e| (kept::DELETE_FAILED, Some(describe_io(&e))))
    }

    /// 让这些文件的拷贝记录作废，落盘后才返回成功。
    fn revoke<'f>(&self, files: impl Iterator<Item = &'f OwnFile>) -> Result<()> {
        let mut files = files.peekable();
        if files.peek().is_none() {
            return Ok(());
        }
        let mut out = Appender::open(self.data_dir, REVOKED_FILE)?;
        let at = chrono::Local::now().to_rfc3339();
        for f in files {
            out.append(&RevokedRecord {
                v: RECORD_VERSION,
                at: at.clone(),
                sessions: self.sessions[f.target].clone(),
                card_rel: f.src.rel.clone(),
                path: join_rel(&self.targets[f.target], &f.dest)
                    .display()
                    .to_string(),
            })?;
        }
        out.sync()
    }

    /// 由深到浅删掉这个任务新建、现在空了的文件夹。`remove_dir` 只删得掉空目录。
    fn remove_folders(&self) -> usize {
        let mut dirs = self.dirs.clone();
        dirs.sort_by_key(|(target, rel)| {
            let depth = if rel.is_empty() {
                0
            } else {
                rel.split('/').count()
            };
            (*target, std::cmp::Reverse(depth))
        });
        dirs.dedup();
        dirs.iter()
            .filter(|(target, rel)| {
                let base = &self.targets[*target];
                let path = if rel.is_empty() {
                    fs::symlink_metadata(base)
                        .is_ok_and(|m| m.is_dir())
                        .then(|| base.clone())
                } else {
                    plain_path(base, rel).ok().flatten()
                };
                (self.same_volume)(*target) && path.is_some_and(|p| fs::remove_dir(p).is_ok())
            })
            .count()
    }
}

fn delete(path: &Path) -> io::Result<()> {
    let mut attempt = 1;
    loop {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) if attempt < DELETE_ATTEMPTS => {
                std::thread::sleep(Duration::from_millis(100 * u64::from(attempt)));
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// 保留原因的文字（当前语言）。
pub fn reason_text(code: &str, detail: Option<&str>) -> String {
    let reason = crate::i18n::tr(code, &[]);
    match detail {
        Some(detail) => crate::t!("discard.with_detail", reason = reason, detail = detail),
        None => reason,
    }
}

/// 用户要求取消时任务已经完成了。
pub fn already_finished() -> CoreError {
    CoreError::InvalidPlan(crate::t!("discard.already_finished"))
}
