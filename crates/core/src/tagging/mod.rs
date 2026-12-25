//! 把标记写到磁盘上（第二轮 P9，R12.10、R12.13、R12.14、R3.9）。**全软件只有这里改写
//! 用户的原片。** 算「改成什么」见 [`crate::xmp`]，这里管「怎么落盘」。
//!
//! # 不变量
//!
//! 1. **RAW 和视频文件本身永远不打开来写。** RAW 的标记写进旁边的 `主文件名.xmp`；视频
//!    的标记只存本软件的记录（[`video`]）。
//! 2. **从不就地改写。** 同目录写临时文件 → 刷盘 → 读回逐字节核对 → 确认原文件从读进来到
//!    现在没变过 → 原子替换（原内容先留成备份）→ 再读一遍核对 → 才删备份。任何一步
//!    不对：原文件保持原样（已经替换的用备份换回去）。
//!    「换回去」只在原名下确实还是自己刚放上去的那份时做；删备份之前先核对备份就是读进
//!    来时的原内容——不是的话，说明在确认没变到替换之间别的程序写过它，把那个版本换回
//!    原名并报「文件变了」，不删它（审查 L1）。新建的 sidecar 复核失败时也不删（审查 L2）。
//! 3. **原文件名下没有完整内容时，什么都不删。** 临时文件或备份可能是仅存的一份。
//! 4. 改写 JPEG **之前**打标记录必须已经落盘（[`crate::records::MarkedRecord`]）；记不下来
//!    就不改。这样不会出现「改过了但认不出是自己改的」。
//! 5. 拿不准就拒绝并说明原因，不降级、不猜。
//! 6. 能不能改这个位置（素材卡、正在拷贝的目标）由调用方先查
//!    [`crate::browse::write_lock`]；这里不知道有哪些卡。

pub mod recover;
pub mod video;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use cardcopy_platform::{FileStat, Platform, file_stat, rename_no_replace, rename_over};

use crate::config::HashAlgorithm;
use crate::fs_util::comparable_path;
use crate::hash::Hasher;
use crate::journal::mtime_ns;
use crate::library::root_info;
use crate::marks::{self, Marks, XmpValues};
use crate::media::MediaKind;
use crate::records::{Appender, CHAIN_ALG, FileState, MARKED_FILE, MarkedRecord, RECORD_VERSION};
use crate::xmp::{self, Change, MarkEdit, RawMarks, Refusal, jpeg};

/// 改写时的临时文件和原内容备份：`.<原文件名><后缀>`，和原文件在同一个目录。
pub const TEMP_SUFFIX: &str = crate::browse::TEMP_SUFFIX;
pub const BACKUP_SUFFIX: &str = ".cardcopy-bak";

/// 比这大的 JPEG 不改（整个读进内存核对）。
const MAX_JPEG: u64 = 512 * 1024 * 1024;
const MAX_SIDECAR: u64 = 64 * 1024 * 1024;

/// 写失败的原因代码（同时是语言文件里的键）。拒绝类的见 [`Refusal::code`]。
pub mod code {
    pub const READONLY: &str = "mark.error.readonly";
    pub const IN_USE: &str = "mark.error.in_use";
    pub const ACCESS_DENIED: &str = "mark.error.access_denied";
    pub const GONE: &str = "mark.error.gone";
    pub const DISK_FULL: &str = "mark.error.disk_full";
    /// 写的过程中文件被别的程序改了。
    pub const CHANGED: &str = "mark.error.changed";
    /// 写完读回来不对。
    pub const VERIFY_FAILED: &str = "mark.error.verify_failed";
    pub const IO: &str = "mark.error.io";
    /// 打标记录写不下来。
    pub const RECORD_FAILED: &str = "mark.error.record_failed";
    pub const UNSUPPORTED: &str = "mark.error.unsupported";
    /// 同一目录里有两个同主文件名的 RAW，sidecar 会被共用。
    pub const SHARED_SIDECAR: &str = "mark.error.shared_sidecar";
    pub const MULTIPLE_SIDECARS: &str = "mark.error.multiple_sidecars";
    /// 上次留下的临时文件清不掉。
    pub const LEFTOVER: &str = "mark.error.leftover";
    pub const TOO_BIG: &str = "mark.error.too_big";
    /// 只在故障注入里出现：模拟进程在这一步死掉。
    pub const INTERRUPTED: &str = "mark.error.interrupted";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteFailure {
    pub code: &'static str,
    pub detail: Option<String>,
}

impl WriteFailure {
    pub fn new(code: &'static str) -> Self {
        WriteFailure { code, detail: None }
    }

    fn io(e: &io::Error) -> Self {
        WriteFailure {
            code: io_code(e),
            detail: Some(crate::diag::describe_io(e)),
        }
    }

    /// 给人看的一句话。
    pub fn message(&self) -> String {
        let text = crate::i18n::tr(self.code, &[]);
        match &self.detail {
            Some(d) => format!("{text} ({d})"),
            None => text,
        }
    }
}

impl From<Refusal> for WriteFailure {
    fn from(r: Refusal) -> Self {
        WriteFailure::new(r.code())
    }
}

fn io_code(e: &io::Error) -> &'static str {
    match e.kind() {
        io::ErrorKind::NotFound => return code::GONE,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => return code::DISK_FULL,
        io::ErrorKind::ReadOnlyFilesystem => return code::READONLY,
        _ => {}
    }
    // Windows 错误号。
    match e.raw_os_error() {
        Some(32 | 33 | 1175..=1177) => code::IN_USE,
        Some(5) => code::ACCESS_DENIED,
        Some(19) => code::READONLY,
        Some(39 | 112 | 1295) => code::DISK_FULL,
        Some(2 | 3 | 15 | 21 | 53 | 55 | 64 | 67 | 433 | 1006 | 1117 | 1167) => code::GONE,
        _ => code::IO,
    }
}

/// 故障注入（测试用）：在哪一步出事。
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// 写临时文件时磁盘满。
    DiskFull,
    /// 临时文件写了一半、还没刷盘，进程死掉。
    CrashBeforeFlush,
    /// 临时文件已刷盘、还没替换，进程死掉。
    CrashBeforeReplace,
    /// 替换这一步报错（改名覆盖的退路也失败）。
    ReplaceFails,
    /// 替换完成、还没删备份时进程死掉。
    CrashAfterReplace,
    /// 替换后读回来对不上。
    VerifyFails,
    /// 确认原文件没变之后、替换之前，别的程序往原文件末尾追加了 [`FOREIGN_MARK`]（审查 L1）。
    ForeignWriteBeforeReplace,
    /// 同上，而且替换后复核失败（审查 L1 的「双重竞争」）。
    ForeignWriteThenVerifyFails,
    /// 替换完成之后、复核之前，别的程序往文件末尾追加了 [`FOREIGN_MARK`]。
    ForeignWriteAfterReplace,
}

/// 测试里模拟「别的程序同时写同一个文件」时追加的内容。
pub const FOREIGN_MARK: &[u8] = b"<!-- written by another program -->\n";

fn foreign_write(target: &Path) {
    if let Ok(mut data) = fs::read(target) {
        data.extend_from_slice(FOREIGN_MARK);
        let _ = fs::write(target, data);
    }
}

/// 一次写入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// `false` 表示本来就是想要的样子，磁盘一个字节没动。
    pub changed: bool,
    /// 实际写的文件（JPEG 本身或 sidecar）。
    pub target: PathBuf,
    /// 写之前和之后 XMP 里写着的原文（撤销、重做按它来）。
    pub before: RawMarks,
    pub after: RawMarks,
}

pub struct Tagger<'a> {
    pub platform: &'a dyn Platform,
    pub data_dir: &'a Path,
    /// 现在在用的存储根目录（打标记录按它们记相对位置）。
    pub storage_roots: &'a [PathBuf],
    /// 拷贝记录里出现过的哈希算法（打标记录要带上同样的哈希才接得上）。
    pub copy_algorithms: BTreeSet<String>,
    pub fault: Option<Fault>,
}

fn in_flight() -> MutexGuard<'static, HashSet<PathBuf>> {
    static SET: std::sync::OnceLock<Mutex<HashSet<PathBuf>>> = std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// 正在写的目标；掉出作用域时撤掉。
struct Busy(PathBuf);

impl Busy {
    fn claim(target: &Path) -> Result<Busy, WriteFailure> {
        let key = comparable_path(target);
        if !in_flight().insert(key.clone()) {
            return Err(WriteFailure::new(code::IN_USE));
        }
        Ok(Busy(key))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        in_flight().remove(&self.0);
    }
}

/// 和 `target` 同目录的 `.<名字><后缀>`。
pub fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(suffix);
    target.with_file_name(name)
}

/// 写进 `xmp:MetadataDate` 的现在时间（带时区偏移）。
fn now_text() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(windows)]
fn is_hidden(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x2 != 0
}

#[cfg(not(windows))]
fn is_hidden(_: &fs::Metadata) -> bool {
    false
}

/// 读进内存的原文件和读它那一刻的样子。
struct Original {
    bytes: Vec<u8>,
    stat: FileStat,
    hidden: bool,
}

fn read_all(path: &Path, limit: u64) -> Result<Vec<u8>, WriteFailure> {
    let mut file = File::open(path).map_err(|e| WriteFailure::io(&e))?;
    let len = file.metadata().map_err(|e| WriteFailure::io(&e))?.len();
    if len > limit {
        return Err(WriteFailure::new(code::TOO_BIG));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    Read::by_ref(&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| WriteFailure::io(&e))?;
    Ok(bytes)
}

impl Original {
    /// 只改普通文件；只读的不改（不替用户去掉只读属性）。
    fn read(path: &Path, limit: u64) -> Result<Original, WriteFailure> {
        let meta = fs::symlink_metadata(path).map_err(|e| WriteFailure::io(&e))?;
        if !meta.is_file() {
            return Err(WriteFailure::new(code::UNSUPPORTED));
        }
        if meta.permissions().readonly() {
            return Err(WriteFailure::new(code::READONLY));
        }
        let stat = file_stat(path).map_err(|e| WriteFailure::io(&e))?;
        let bytes = read_all(path, limit)?;
        if bytes.len() as u64 != stat.size {
            return Err(WriteFailure::new(code::CHANGED));
        }
        Ok(Original {
            bytes,
            stat,
            hidden: is_hidden(&meta),
        })
    }

    /// 现在还是读进来时的那个文件、那些内容。
    fn still(&self, path: &Path) -> Result<(), WriteFailure> {
        let now = Original::read(path, self.bytes.len() as u64).map_err(|e| match e.code {
            code::TOO_BIG => WriteFailure::new(code::CHANGED),
            _ => e,
        })?;
        let same = now.bytes == self.bytes
            && now.stat.modified == self.stat.modified
            && now.stat.change_time == self.stat.change_time
            && now.stat.file_id == self.stat.file_id;
        same.then_some(())
            .ok_or_else(|| WriteFailure::new(code::CHANGED))
    }
}

fn holds(path: &Path, content: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|m| m.len() == content.len() as u64)
        && fs::read(path).is_ok_and(|now| now == content)
}

/// 要写进打标记录的内容；`stat` 是写好的临时文件（改名后就是新的原文件）。
type Prepare<'a> = dyn FnMut(&FileStat) -> Result<(), WriteFailure> + 'a;

impl Tagger<'_> {
    /// 按 `change` 给一个照片文件打标。视频不走这里（见 [`video`]）。
    pub fn write(
        &self,
        path: &Path,
        kind: MediaKind,
        change: &MarkEdit,
    ) -> Result<Written, WriteFailure> {
        match kind {
            MediaKind::Jpeg => self.write_jpeg(path, change),
            MediaKind::Raw => self.write_sidecar(path, change),
            _ => Err(WriteFailure::new(code::UNSUPPORTED)),
        }
    }

    fn write_jpeg(&self, path: &Path, change: &MarkEdit) -> Result<Written, WriteFailure> {
        let _busy = Busy::claim(path)?;
        self.clear_leftovers(path)?;
        let original = Original::read(path, MAX_JPEG)?;
        let before = jpeg::read_raw(&original.bytes)?;
        let change = without_noops(change, &before, || effective(path, MediaKind::Jpeg, None))?;
        if before.after(&change) == before {
            return Ok(Written {
                changed: false,
                target: path.to_path_buf(),
                after: before.clone(),
                before,
            });
        }
        let new = jpeg::rewrite(&original.bytes, &change, &now_text())?;
        let essence = jpeg::essence_hash(&original.bytes)?;
        let mut algorithms = vec![HashAlgorithm::Blake3];
        for alg in [HashAlgorithm::Xxh3, HashAlgorithm::Sha256] {
            if self.copy_algorithms.contains(alg.as_str()) {
                algorithms.push(alg);
            }
        }
        let hashes = |data: &[u8]| -> BTreeMap<String, String> {
            algorithms
                .iter()
                .map(|&alg| {
                    let mut h = Hasher::new(alg);
                    h.update(data);
                    (alg.as_str().to_string(), h.finish_hex())
                })
                .collect()
        };
        debug_assert_eq!(HashAlgorithm::Blake3.as_str(), CHAIN_ALG);
        let (root_key, rel) = self.locate(path);
        let mut record = MarkedRecord {
            v: RECORD_VERSION,
            at: chrono::Local::now().to_rfc3339(),
            root_key,
            rel,
            path: path.display().to_string(),
            file_id: None,
            essence,
            before: FileState {
                size: original.stat.size,
                mtime_ns: mtime_ns(original.stat.modified),
                hashes: hashes(&original.bytes),
            },
            after: FileState {
                size: new.bytes.len() as u64,
                mtime_ns: 0,
                hashes: hashes(&new.bytes),
            },
        };
        let verify = |written: &[u8]| -> Result<(), WriteFailure> {
            jpeg::check_result(&original.bytes, written, &new.after)?;
            Ok(())
        };
        let mut prepare = |temp: &FileStat| -> Result<(), WriteFailure> {
            record.after.mtime_ns = mtime_ns(temp.modified);
            record.file_id.clone_from(&temp.file_id);
            self.append_record(&record)
        };
        self.commit(path, Some(&original), &new.bytes, &verify, &mut prepare)?;
        // 个别文件系统改名后修改时间或编号会变：按实际的再记一条。记不上只会让以后的
        // 结论更保守（「疑似」），文件本身已经写好了。
        if let Ok(stat) = file_stat(path)
            && (mtime_ns(stat.modified) != record.after.mtime_ns || stat.file_id != record.file_id)
        {
            record.after.mtime_ns = mtime_ns(stat.modified);
            record.file_id = stat.file_id;
            if let Err(e) = self.append_record(&record) {
                tracing::warn!("{}", e.message());
            }
        }
        Ok(Written {
            changed: true,
            target: path.to_path_buf(),
            before: new.before,
            after: new.after,
        })
    }

    fn write_sidecar(&self, raw: &Path, change: &MarkEdit) -> Result<Written, WriteFailure> {
        let meta = fs::symlink_metadata(raw).map_err(|e| WriteFailure::io(&e))?;
        if !meta.is_file() {
            return Err(WriteFailure::new(code::UNSUPPORTED));
        }
        let (target, present) = sidecar_target(raw)?;
        let _busy = Busy::claim(&target)?;
        self.clear_leftovers(&target)?;
        // 清掉残留可能把备份换了回来。
        let present = present || exists(&target);
        let original = present
            .then(|| Original::read(&target, MAX_SIDECAR))
            .transpose()?;
        let before = match &original {
            Some(o) => xmp::read_raw(text_of(&o.bytes)?)?,
            None => RawMarks::default(),
        };
        let change = without_noops(change, &before, || {
            effective(raw, MediaKind::Raw, present.then_some(&target))
        })?;
        let unchanged = || Written {
            changed: false,
            target: target.clone(),
            before: before.clone(),
            after: before.clone(),
        };
        if before.after(&change) == before {
            return Ok(unchanged());
        }
        let date = now_text();
        let (text, after) = match &original {
            Some(o) => {
                let edited = xmp::edit_xmp(text_of(&o.bytes)?, &change, &date)?;
                (edited.text, edited.after)
            }
            None => {
                // 有了 sidecar 以后读标记以它为准，所以 RAW 里原有的（相机机内评级等）
                // 没被这次改到的要一起带过去。
                let inside = effective(raw, MediaKind::Raw, None)?;
                let carried = RawMarks {
                    rating: match (inside.rejected, inside.rating) {
                        (true, _) => Some("-1".to_string()),
                        (false, r) => r.map(|r| r.to_string()),
                    },
                    label: inside.label,
                };
                let after = carried.after(&change);
                (xmp::new_document(&after, &date), after)
            }
        };
        let verify = |written: &[u8]| -> Result<(), WriteFailure> {
            if xmp::read_raw(text_of(written)?)? != after {
                return Err(WriteFailure::new(Refusal::SelfCheck.code()));
            }
            Ok(())
        };
        self.commit(
            &target,
            original.as_ref(),
            text.as_bytes(),
            &verify,
            &mut |_| Ok(()),
        )?;
        Ok(Written {
            changed: true,
            target: target.clone(),
            before,
            after,
        })
    }

    fn locate(&self, path: &Path) -> (String, String) {
        let full = comparable_path(path);
        for root in self.storage_roots {
            let Ok(rest) = full.strip_prefix(comparable_path(root)) else {
                continue;
            };
            let depth = rest.components().count();
            let parts: Vec<String> = path
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let key = root_info(root, self.platform).map_or(String::new(), |i| i.key);
            return (key, parts[parts.len().saturating_sub(depth)..].join("/"));
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        (String::new(), name.into_owned())
    }

    fn append_record(&self, record: &MarkedRecord) -> Result<(), WriteFailure> {
        let write = || -> crate::Result<()> {
            let mut appender = Appender::open(self.data_dir, MARKED_FILE)?;
            appender.append(record)?;
            appender.sync()
        };
        write().map_err(|e| WriteFailure {
            code: code::RECORD_FAILED,
            detail: Some(e.to_string()),
        })
    }

    fn clear_leftovers(&self, target: &Path) -> Result<(), WriteFailure> {
        if exists(&sibling(target, TEMP_SUFFIX)) || exists(&sibling(target, BACKUP_SUFFIX)) {
            recover::recover_claimed(target);
            if exists(&sibling(target, TEMP_SUFFIX)) || exists(&sibling(target, BACKUP_SUFFIX)) {
                return Err(WriteFailure::new(code::LEFTOVER));
            }
        }
        Ok(())
    }

    /// 把 `content` 落到 `target` 上（模块注释第 2、3 条）。`original` 是改之前读到的
    /// 内容；`None` 表示新建（目标出现了就失败，不覆盖）。
    fn commit(
        &self,
        target: &Path,
        original: Option<&Original>,
        content: &[u8],
        verify: &dyn Fn(&[u8]) -> Result<(), WriteFailure>,
        prepare: &mut Prepare<'_>,
    ) -> Result<(), WriteFailure> {
        let temp = sibling(target, TEMP_SUFFIX);
        let backup = sibling(target, BACKUP_SUFFIX);
        recover::remember(self.data_dir, target);
        let result = self.commit_inner(target, &temp, &backup, original, content, verify, prepare);
        if matches!(&result, Err(e) if e.code == code::INTERRUPTED) {
            return result;
        }
        if !exists(&temp) && !exists(&backup) {
            recover::forget(self.data_dir, target);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_inner(
        &self,
        target: &Path,
        temp: &Path,
        backup: &Path,
        original: Option<&Original>,
        content: &[u8],
        verify: &dyn Fn(&[u8]) -> Result<(), WriteFailure>,
        prepare: &mut Prepare<'_>,
    ) -> Result<(), WriteFailure> {
        let interrupted = || Err(WriteFailure::new(code::INTERRUPTED));

        // 1. 临时文件：写、刷盘、读回来核对。
        let staged = (|| -> Result<(), WriteFailure> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(temp)
                .map_err(|e| WriteFailure::io(&e))?;
            // 属性设不上不影响安全，只是浏览别的软件时能看到它一小会儿。
            let _ = cardcopy_platform::set_hidden(temp, true);
            let io_err = |e: io::Error| WriteFailure::io(&e);
            let half = content.len() / 2;
            file.write_all(&content[..half]).map_err(io_err)?;
            match self.fault {
                Some(Fault::DiskFull) => {
                    return Err(io_err(io::Error::from_raw_os_error(112)));
                }
                Some(Fault::CrashBeforeFlush) => return interrupted(),
                _ => {}
            }
            file.write_all(&content[half..]).map_err(io_err)?;
            // Windows 上是 FlushFileBuffers。
            file.sync_all().map_err(io_err)?;
            drop(file);
            let written = read_all(temp, content.len() as u64)?;
            if written != content {
                return Err(WriteFailure::new(code::VERIFY_FAILED));
            }
            verify(&written)?;
            // 换上去之前拿掉隐藏属性（原文件本来就隐藏的保持隐藏）。
            cardcopy_platform::set_hidden(temp, original.is_some_and(|o| o.hidden))
                .map_err(|e| WriteFailure::io(&e))?;
            let stat = file_stat(temp).map_err(|e| WriteFailure::io(&e))?;
            prepare(&stat)
        })();
        if let Err(e) = staged {
            if e.code != code::INTERRUPTED {
                // 原文件还没动过。
                let _ = fs::remove_file(temp);
            }
            return Err(e);
        }
        if self.fault == Some(Fault::CrashBeforeReplace) {
            return interrupted();
        }

        // 2. 原文件从读进来到现在没变过。
        let ready = match original {
            Some(o) => o.still(target),
            None if exists(target) => Err(WriteFailure::new(code::CHANGED)),
            None => Ok(()),
        };
        if let Err(e) = ready {
            let _ = fs::remove_file(temp);
            return Err(e);
        }
        if matches!(
            self.fault,
            Some(Fault::ForeignWriteBeforeReplace | Fault::ForeignWriteThenVerifyFails)
        ) {
            foreign_write(target);
        }

        // 3. 换上去。
        let replaced = match original {
            _ if self.fault == Some(Fault::ReplaceFails) => Err(io::Error::from_raw_os_error(32)),
            Some(_) => cardcopy_platform::replace_file(target, temp, backup)
                // 个别文件系统不支持 ReplaceFile：目标原样还在时退回改名覆盖。
                .or_else(|first| match original {
                    Some(o) if holds(target, &o.bytes) && holds(temp, content) => {
                        rename_over(temp, target).map_err(|_| first)
                    }
                    _ => Err(first),
                }),
            None => rename_no_replace(temp, target),
        };
        if let Err(e) = replaced {
            let failure = WriteFailure::io(&e);
            // 按实际情况收拾：原名下必须先有完整内容才能删别的。
            if let Some(o) = original
                && !exists(target)
            {
                if exists(backup) {
                    let _ = rename_over(backup, target);
                } else if holds(temp, content) {
                    let _ = rename_over(temp, target);
                }
                if !holds(target, &o.bytes) && !holds(target, content) {
                    return Err(failure);
                }
            }
            if original.is_none_or(|o| holds(target, &o.bytes)) {
                let _ = fs::remove_file(temp);
                let _ = fs::remove_file(backup);
                return Err(failure);
            }
            if !holds(target, content) {
                return Err(failure);
            }
            // 报了错但其实换成了：走下面的复核。
        }
        if self.fault == Some(Fault::CrashAfterReplace) {
            return interrupted();
        }
        if self.fault == Some(Fault::ForeignWriteAfterReplace) {
            foreign_write(target);
        }

        // 4. 复核。
        let verify_fault = matches!(
            self.fault,
            Some(Fault::VerifyFails | Fault::ForeignWriteThenVerifyFails)
        );
        if verify_fault || !holds(target, content) {
            let Some(o) = original else {
                // 新建的 sidecar：不删（审查 L2）。里面只有本软件写的标记，无害；
                // 删的话，检查与删除之间别人写进去的内容会被一起删掉。
                return Err(WriteFailure::new(code::VERIFY_FAILED));
            };
            // 只有原名下确实还是自己刚放上去的那份时才往回换（审查 L1）。否则说明这一
            // 瞬间有别人写过它：什么都不覆盖，备份留着，报「文件变了」。
            if !holds(target, content) {
                return Err(WriteFailure::new(code::CHANGED));
            }
            return Err(take_back(target, temp, backup, o, code::VERIFY_FAILED));
        }
        // 5. 删备份之前核对它就是读进来时的原内容（审查 L1）。不是的话，说明在确认原文件
        //    没变到换上去之间别人写过它，那个版本现在在备份里：把它换回原名，这次不算写成。
        if let Some(o) = original
            && exists(backup)
            && !holds(backup, &o.bytes)
        {
            let _ = fs::remove_file(temp);
            return Err(take_back(target, temp, backup, o, code::CHANGED));
        }
        let _ = fs::remove_file(backup);
        let _ = fs::remove_file(temp);
        Ok(())
    }
}

/// 原名下是自己刚写的内容时，把它收回：有备份就把备份换回原名（备份可能是读进来时的原
/// 内容，也可能是别人在那一瞬间写的版本，都比自己的新内容该留）；没有备份（改名覆盖的
/// 退路）就把内存里的原内容写回去。备份不是原内容时报 [`code::CHANGED`]，否则报 `failed`。
/// 换不回去时备份原样留着，留给残留清理。
fn take_back(
    target: &Path,
    temp: &Path,
    backup: &Path,
    original: &Original,
    failed: &'static str,
) -> WriteFailure {
    if exists(backup) {
        let theirs = !holds(backup, &original.bytes);
        if let Err(e) = rename_over(backup, target) {
            return WriteFailure::io(&e);
        }
        let _ = fs::remove_file(temp);
        if theirs {
            tracing::warn!(
                "{}",
                crate::t!("mark.log.newer_kept", path = target.display())
            );
            return WriteFailure::new(code::CHANGED);
        }
        return WriteFailure::new(failed);
    }
    match restore(target, temp, &original.bytes) {
        Ok(()) => WriteFailure::new(failed),
        Err(e) => e,
    }
}

/// 复核没过又没有备份时，用内存里的原内容换回去（同样先写临时文件）。
fn restore(target: &Path, temp: &Path, original: &[u8]) -> Result<(), WriteFailure> {
    let io_err = |e: io::Error| WriteFailure::io(&e);
    let _ = fs::remove_file(temp);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)
        .map_err(io_err)?;
    file.write_all(original).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    drop(file);
    rename_over(temp, target).map_err(io_err)
}

fn text_of(bytes: &[u8]) -> Result<&str, WriteFailure> {
    std::str::from_utf8(bytes).map_err(|_| WriteFailure::new(Refusal::NotUtf8.code()))
}

/// 这个文件现在显示出来的标记。
fn effective(
    path: &Path,
    kind: MediaKind,
    sidecar: Option<&PathBuf>,
) -> Result<Marks, WriteFailure> {
    let info = crate::media::read_info(path).ok();
    marks::read_marks(path, kind, sidecar, info.as_ref()).map_err(|e| WriteFailure::io(&e))
}

/// 「清除星级」用在本来就没有任何评级的文件上时不写（不为了一个看不出区别的 0 改写原片）。
fn without_noops(
    change: &MarkEdit,
    before: &RawMarks,
    shown: impl FnOnce() -> Result<Marks, WriteFailure>,
) -> Result<MarkEdit, WriteFailure> {
    let mut out = change.clone();
    if before.rating.is_none() && matches!(&out.rating, Change::Set(v) if v == "0") {
        let shown = shown()?;
        if shown.rating.is_none() && !shown.rejected {
            out.rating = Change::Keep;
        }
    }
    Ok(out)
}

/// 一个 RAW 的标记应该写进哪个 `.xmp`：`(路径, 现在有没有)`。
pub fn sidecar_target(raw: &Path) -> Result<(PathBuf, bool), WriteFailure> {
    let dir = raw.parent().ok_or_else(|| WriteFailure::new(code::GONE))?;
    let name = raw
        .file_name()
        .ok_or_else(|| WriteFailure::new(code::GONE))?
        .to_string_lossy()
        .into_owned();
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    let wanted = format!("{stem}.xmp").to_lowercase();
    let mut sidecars = Vec::new();
    for item in fs::read_dir(dir).map_err(|e| WriteFailure::io(&e))? {
        let item = item.map_err(|e| WriteFailure::io(&e))?;
        let other = item.file_name().to_string_lossy().into_owned();
        let lower = other.to_lowercase();
        if lower == wanted {
            sidecars.push(other);
            continue;
        }
        let same_stem = other
            .rsplit_once('.')
            .is_some_and(|(s, _)| s.to_lowercase() == stem.to_lowercase());
        if same_stem && lower != name.to_lowercase() && MediaKind::of_name(&other) == MediaKind::Raw
        {
            return Err(WriteFailure {
                code: code::SHARED_SIDECAR,
                detail: Some(format!("{name}, {other}")),
            });
        }
    }
    match sidecars.len() {
        0 => Ok((dir.join(format!("{stem}.xmp")), false)),
        1 => Ok((dir.join(&sidecars[0]), true)),
        _ => Err(WriteFailure::new(code::MULTIPLE_SIDECARS)),
    }
}

/// XMP 原文换成界面上的标记（视频记录和撤销用）。
pub fn raw_to_values(raw: &RawMarks) -> XmpValues {
    XmpValues {
        rating: raw
            .rating
            .as_deref()
            .and_then(|r| r.trim().parse::<f64>().ok())
            .map(|r| r.round() as i8),
        label: raw.label.clone().filter(|l| !l.trim().is_empty()),
    }
}
