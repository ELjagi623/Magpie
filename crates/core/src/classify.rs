//! 卡上素材和当前存储根目录对比（第二轮 P4，R3 / R5）。P5、P9、P10 沿用这里的定义。
//!
//! # 定义
//!
//! - **快速指纹** quick_key = (大小, BLAKE3(开头 64 KB ‖ 结尾 64 KB))，见 [`crate::quickkey`]。
//! - **拷贝记录**：本软件拷贝并校验过的每个文件一条，把卡上文件和本地文件对上
//!   （见 [`crate::records`]）。
//! - 分类按下面的顺序判断，先中先得：
//!
//! | 分类 | 条件 |
//! |---|---|
//! | 已备份 | 有本地文件快速指纹一致，且有拷贝记录把**这个卡文件**（路径、大小、修改时间、指纹）和**这个本地文件**（文件编号或同根目录同相对路径）对上，本地文件现在的大小、修改时间与记录一致 |
//! | 疑似已备份（内容未核实） | 有本地文件快速指纹一致，但没有对得上的记录（例如手动复制的备份） |
//! | 疑似已备份（内容不一致） | 没有指纹一致的，但有同名文件，拍摄时间（含亚秒、时区）、相机（厂商、型号、机身序列号）、像素尺寸都相同（典型：被别的软件改写过） |
//! | 备份过，已在选片中删除 | 当前存储根目录的删除记录里有这个卡文件 |
//! | 以前拷过，电脑上找不到了 | 当前存储根目录有一条拷贝记录说的就是这个卡文件（路径、大小、修改时间、指纹），但本地已经找不到它（典型：在资源管理器或别的软件里删了废片） |
//! | 新素材 | 以上都不是 |
//!
//! 「疑似」里名字、拍摄时间、相机、尺寸缺任何一项或对不上，一律算新素材：只靠文件名或
//! 编号绝不能认定备份过（R5.1）。本地改过名但内容相同的靠指纹找到（R5.2）。机身序列号
//! 唯一的例外见 `same_shot`。
//!
//! 「以前拷过，电脑上找不到了」只看**当前**存储根目录的记录：换一块新硬盘时照常全部算
//! 新素材。它不看卡指纹（弱身份卡的序列号都是 `0000-0000`），靠四项文件身份认。索引还没
//! 对完账（准备中、被取消）时「找不到」可能只是还没看到，这时不下这个结论，算新素材。
//!
//! # 不变量
//!
//! 1. **「已备份」只是显示结论，不是清卡依据。** 清卡只认本次插卡里实际读出卡和本地两侧
//!    完整内容、哈希一致的文件（见 [`crate::clear`]；以前备份的文件靠 [`crate::verify`]
//!    完整核实）。核实结果会反过来修正显示（[`crate::clear::SessionBasis::annotate`]）。
//! 2. 给出任何肯定结论前，候选的本地文件都当场 stat 过；指纹和拍摄信息的缓存只在
//!    大小、修改时间、变化时间、文件编号全部没变时沿用。索引过期只会导致多拷。
//! 3. **拿不准一律按没备份处理**（R3.5）：索引库打不开或读写出错时，结果里没有任何肯定
//!    结论；读不出的本地候选不算数；读不出指纹的卡上文件算新素材。结果同时标为不完整
//!    并说明原因。
//! 4. **卡不能和它自己比。** 存储根目录在素材卡上（或同一个卷；文件夹来源则指同一个
//!    可移动卷）时整个对比关闭；素材卡是存储根目录里的一个文件夹时，这个文件夹里的
//!    文件不作候选；和卡上文件是同一个
//!    物理文件（链接、替换盘符等）的候选也排除。
//! 5. 对卡和存储根目录只读：指纹缓存写在数据目录的索引库里。
//! 6. **「以前拷过，电脑上找不到了」等于没有备份**：它只影响默认拷什么，对清卡来说和新
//!    素材一样会阻止（[`crate::clear`]）。取消并删除的拷贝不留下这种记录（见
//!    [`crate::discard`]）。
//! 7. 只读「同大小」或「同名」的候选，每个最多读结尾 64 KB 加解析拍摄信息所需的开头部分
//!    （≤ 256 KB）；有缓存就不读。不遍历存储根目录。

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cardcopy_platform::{BusType, DriveKind, Platform, file_stat};

use crate::card::{Card, CardKind};
use crate::fs_util::comparable_path;
use crate::grouping::AnalyzedFile;
use crate::journal::mtime_ns;
use crate::library::{ExifSummary, Facts, FileRow, IndexService, IndexState, LibraryError};
use crate::localcopy::hosted_on_card;
use crate::media::{MediaInfo, read_info_keyed};
use crate::quickkey::{QuickKey, quick_key_of_file};
use crate::records::{
    CopiedRecord, CulledProof, CulledRecord, MarkedRecord, RecordCache, RecordSet,
};
use crate::scan::join_rel;
use crate::{CoreError, Result};

/// 同时读候选文件的线程数。
const READERS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    BackedUp,
    /// 疑似已备份（内容未核实）。
    SuspectUnverified,
    /// 疑似已备份（内容不一致）。
    SuspectDiffers,
    /// 备份过，已在选片中删除。
    Culled,
    /// 以前拷过，电脑上现在找不到。**不是备份**，只是默认不再拷一遍。
    CopiedBefore,
    New,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::BackedUp,
        Category::SuspectUnverified,
        Category::SuspectDiffers,
        Category::Culled,
        Category::CopiedBefore,
        Category::New,
    ];

    /// 稳定代码（语言文件里是 `class.category.<代码>`）。
    pub fn code(self) -> &'static str {
        match self {
            Category::BackedUp => "backed_up",
            Category::SuspectUnverified => "suspect_unverified",
            Category::SuspectDiffers => "suspect_differs",
            Category::Culled => "culled",
            Category::CopiedBefore => "copied_before",
            Category::New => "new",
        }
    }

    pub fn parse(code: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.code() == code)
    }
}

/// 归到某一类的原因（稳定代码，同时是语言文件里的键）。
pub mod reason {
    pub const BACKED_UP: &str = "class.reason.backed_up";
    /// 本地文件被本软件打过标记：和拷贝时的原片相比只有本软件写的标记不同（R3.9）。
    pub const BACKED_UP_MARKED: &str = "class.reason.backed_up_marked";
    pub const NO_RECORD: &str = "class.reason.no_record";
    pub const RECORD_MISMATCH: &str = "class.reason.record_mismatch";
    pub const CONTENT_DIFFERS: &str = "class.reason.content_differs";
    pub const CULLED: &str = "class.reason.culled";
    pub const COPIED_BEFORE: &str = "class.reason.copied_before";
    pub const NEW: &str = "class.reason.new";
    /// 本次插卡里完整核实过（见 [`crate::clear::SessionBasis::annotate`]）。
    pub const VERIFIED: &str = "class.reason.verified";
    pub const VERIFY_DIFFERS: &str = "class.reason.verify_differs";
    pub const VERIFY_FAILED: &str = "class.reason.verify_failed";
    /// 本次插卡里读过内容的那份本地文件，现在不在了或被动过。
    pub const LOCAL_CHANGED: &str = "class.reason.local_changed";
    pub const UNREADABLE: &str = "class.reason.unreadable";
}

/// 结果不完整的原因（稳定代码，同时是语言文件里的键）。
pub mod incomplete {
    pub const NO_ROOT: &str = "class.incomplete.no_root";
    pub const PREPARING: &str = "class.incomplete.preparing";
    pub const CANCELLED: &str = "class.incomplete.cancelled";
    pub const ROOT_UNAVAILABLE: &str = "class.incomplete.root_unavailable";
    pub const INDEX_ERROR: &str = "class.incomplete.index_error";
    pub const ROOT_ON_CARD: &str = "class.incomplete.root_on_card";
    pub const UNREADABLE_DIRS: &str = "class.incomplete.unreadable_dirs";
    pub const LOCAL_READ_ERRORS: &str = "class.incomplete.local_read_errors";
    pub const CARD_READ_ERRORS: &str = "class.incomplete.card_read_errors";
    pub const RECORDS_ERROR: &str = "class.incomplete.records_error";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incomplete {
    pub code: &'static str,
    pub detail: Option<String>,
}

/// 匹配到的一个本地文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalMatch {
    pub path: PathBuf,
    /// 相对存储根目录。
    pub rel: String,
    /// 靠打标记录认出来的：认出它时的大小和修改时间（纳秒），必须正是本软件最近一次
    /// 改写后的样子。别的匹配为 `None`。
    pub marked: Option<(u64, i64)>,
}

impl LocalMatch {
    /// 所在文件夹（相对存储根目录；根目录自身是空串）。
    pub fn folder(&self) -> &str {
        self.rel.rsplit_once('/').map_or("", |(dir, _)| dir)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileClass {
    /// 卡上相对路径。
    pub rel: String,
    pub size: u64,
    pub category: Category,
    pub reason: &'static str,
    /// 匹配到的全部本地文件（有记录对上的排在前面）。
    pub matches: Vec<LocalMatch>,
    /// 类别是 [`Category::Culled`]、且删除记录完整并对得上拷贝记录时的内容证明。清卡
    /// 只认它（见 [`RecordSet::culled_proof`]）；没有时单独勾选也不能清。
    pub culled: Option<CulledProof>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassifyStats {
    /// 当场核对过的本地候选文件数。
    pub candidates: usize,
    /// 其中读了内容的个数和总字节数（有缓存的不读）。
    pub files_read: usize,
    pub bytes_read: u64,
    /// 沿用缓存、没读内容的候选数。
    pub cache_hits: usize,
    /// 索引里过期（不在了或变了）的候选数。
    pub stale: usize,
    pub read_errors: usize,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    /// 参与对比的存储根目录。
    pub root: Option<PathBuf>,
    /// 与分析结果一一对应，顺序相同。
    pub files: Vec<FileClass>,
    pub incomplete: Vec<Incomplete>,
    pub stats: ClassifyStats,
}

impl Classification {
    pub fn complete(&self) -> bool {
        self.incomplete.is_empty()
    }

    pub fn of(&self, category: Category) -> impl Iterator<Item = &FileClass> {
        self.files.iter().filter(move |f| f.category == category)
    }

    /// 某一类的文件数和总字节数。
    pub fn total(&self, category: Category) -> (usize, u64) {
        self.of(category)
            .fold((0, 0), |(n, bytes), f| (n + 1, bytes + f.size))
    }

    pub fn file(&self, rel: &str) -> Option<&FileClass> {
        self.files.iter().find(|f| f.rel == rel)
    }

    pub fn has_incomplete(&self, code: &str) -> bool {
        self.incomplete.iter().any(|i| i.code == code)
    }

    fn mark(&mut self, code: &'static str, detail: Option<String>) {
        if !self.has_incomplete(code) {
            self.incomplete.push(Incomplete { code, detail });
        }
    }

    /// 撤掉所有肯定结论。
    fn reset(&mut self) {
        for f in &mut self.files {
            if f.category != Category::New {
                f.category = Category::New;
                f.reason = reason::NEW;
                f.matches.clear();
                f.culled = None;
            }
        }
    }
}

/// 一次分类需要的东西。
pub struct ClassifyInput<'a> {
    pub card: &'a Card,
    /// 卡分析结果（[`crate::grouping::analyze_files`]）。
    pub files: &'a [AnalyzedFile],
    /// 当前存储根目录的索引；还没设置存储根目录时为 `None`。
    pub index: Option<&'a IndexService>,
    pub data_dir: &'a Path,
    pub records: &'a RecordCache,
    pub platform: &'a dyn Platform,
    pub cancel: &'a AtomicBool,
}

/// 给卡上每个要拷的文件分类。只有取消会返回错误；其它问题体现在
/// [`Classification::incomplete`] 里。
pub fn classify(input: &ClassifyInput<'_>) -> Result<Classification> {
    let started = Instant::now();
    let mut out = Classification {
        root: input.index.map(|i| i.root().to_path_buf()),
        files: input
            .files
            .iter()
            .map(|f| FileClass {
                rel: f.rel.clone(),
                size: f.size,
                category: Category::New,
                reason: if card_key_of(f).is_some() {
                    reason::NEW
                } else {
                    reason::UNREADABLE
                },
                matches: Vec::new(),
                culled: None,
            })
            .collect(),
        incomplete: Vec::new(),
        stats: ClassifyStats::default(),
    };
    if out.files.iter().any(|f| f.reason == reason::UNREADABLE) {
        out.mark(incomplete::CARD_READ_ERRORS, None);
    }
    let Some(index) = input.index else {
        out.mark(incomplete::NO_ROOT, None);
        return Ok(out);
    };
    let usable = note_index_state(&mut out, index);
    let overlap = overlap(input.card, index.root(), input.platform);
    if matches!(overlap, Overlap::Everything) {
        out.mark(incomplete::ROOT_ON_CARD, None);
    } else if usable {
        match compare(input, index, &overlap, &mut out) {
            Ok(()) => {}
            Err(Problem::Cancelled) => return Err(CoreError::Cancelled),
            Err(Problem::Index(e)) => {
                tracing::warn!("{}", crate::t!("class.log.index_error", error = e));
                out.reset();
                out.mark(incomplete::INDEX_ERROR, Some(e.to_string()));
            }
        }
        // 对比过程中索引状态变了（开始对账、盘被拔掉）。
        if !note_index_state(&mut out, index) {
            out.reset();
        }
    }
    out.stats.elapsed = started.elapsed();
    Ok(out)
}

/// 把索引状态记进结果。返回索引能不能用来对比。
fn note_index_state(out: &mut Classification, index: &IndexService) -> bool {
    let status = index.status();
    if status.unreadable_dirs > 0 {
        out.mark(
            incomplete::UNREADABLE_DIRS,
            Some(status.unreadable_dirs.to_string()),
        );
    }
    match status.state {
        IndexState::Ready => true,
        IndexState::Preparing => {
            out.mark(incomplete::PREPARING, None);
            true
        }
        IndexState::Cancelled => {
            out.mark(incomplete::CANCELLED, None);
            true
        }
        IndexState::Opening => {
            out.mark(incomplete::PREPARING, None);
            false
        }
        IndexState::Unavailable => {
            out.mark(incomplete::ROOT_UNAVAILABLE, None);
            false
        }
        IndexState::Error => {
            out.mark(incomplete::INDEX_ERROR, status.error);
            false
        }
    }
}

enum Overlap {
    None,
    /// 素材卡是存储根目录里的一个文件夹：这个文件夹里的不作候选。
    Exclude(PathBuf),
    /// 存储根目录在素材卡上。
    Everything,
}

fn overlap(card: &Card, root: &Path, platform: &dyn Platform) -> Overlap {
    // 拿来和承载卷比的是「别的卷」：根目录和来源就在同一个卷时没有承载关系可查。
    let source_volume = (card.kind == CardKind::Virtual)
        .then(|| platform.volume_of(&card.root).ok().map(|v| v.root))
        .flatten();
    let card_root = comparable_path(&card.root);
    let storage = comparable_path(root);
    let same_volume = platform.volume_of(root).is_ok_and(|store| match card.kind {
        CardKind::Volume => comparable_path(&store.root) == card_root,
        // 文件夹来源在一张卡（可移动介质）上，存储根目录又在同一张卡上：这张卡会被清掉，
        // 上面的另一份不能算备份。
        CardKind::Virtual => platform.volume_of(&card.root).is_ok_and(|source| {
            source.root == store.root
                && (source.kind == DriveKind::Removable
                    || source.removable_media
                    || matches!(source.bus, BusType::Sd | BusType::Mmc))
        }),
    });
    // 根目录所在的卷其实是卡上的一个磁盘文件（挂载的 VHD 等）：里面的东西和卡同生共死。
    // 查不清时照常对比（只是显示；清卡时 [`crate::localcopy`] 会按查不清拒绝）。
    let hosted = platform.volume_of(root).is_ok_and(|v| {
        source_volume.as_ref() != Some(&v.root)
            && hosted_on_card(card, platform, &v.root) == Ok(true)
    });
    if same_volume || hosted || storage.starts_with(&card_root) {
        Overlap::Everything
    } else if card_root.starts_with(&storage) {
        Overlap::Exclude(card_root)
    } else {
        Overlap::None
    }
}

enum Problem {
    Cancelled,
    Index(LibraryError),
}

impl From<LibraryError> for Problem {
    fn from(e: LibraryError) -> Self {
        Problem::Index(e)
    }
}

/// 卡上文件的快速指纹；分析时没读出来为 `None`。
fn card_key_of(f: &AnalyzedFile) -> Option<QuickKey> {
    f.info.quick_key.filter(|k| k.size == f.size)
}

fn time_ns(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}

pub(crate) fn exif_summary(info: &MediaInfo) -> ExifSummary {
    ExifSummary {
        capture: info.capture.as_ref().map(|c| c.naive.to_string()),
        // 亚秒是小数位：改写软件会去掉末尾的 0（"80" → "8"），值相同就算相同。
        subsec: info
            .capture
            .as_ref()
            .and_then(|c| c.subsec.as_deref())
            .map(|s| s.trim_end_matches('0').to_string()),
        offset_secs: info
            .capture
            .as_ref()
            .and_then(|c| c.offset.map(|o| o.local_minus_utc())),
        make: info.camera.make.clone(),
        model: info.camera.model.clone(),
        serial: info.camera.serial.clone(),
        width: info.width,
        height: info.height,
    }
}

/// 能不能拿来判断「同一张照片」：拍摄时间和像素尺寸缺一不可。
fn identifies_a_shot(e: &ExifSummary) -> bool {
    e.capture.is_some() && e.width.is_some() && e.height.is_some()
}

/// 本地文件记录的是不是卡上这同一张照片（`card` 须满足 [`identifies_a_shot`]）。
///
/// 机身序列号有一处不对称：有些相机（实测尼康 D7200）把序列号只放在厂商私有区里，卡上
/// 原片的标准字段是空的，Adobe 改写文件时会把它补进标准字段。所以**卡上没有序列号且拍摄
/// 时间带亚秒**时不比序列号；卡上有序列号就必须一致，本地缺了也算不同。
fn same_shot(card: &ExifSummary, local: &ExifSummary) -> bool {
    let serial_ok = card.serial == local.serial || (card.serial.is_none() && card.subsec.is_some());
    let serial = local.serial.clone();
    serial_ok
        && ExifSummary {
            serial,
            ..card.clone()
        } == *local
}

/// 一个当场核对过的本地文件。
#[derive(Debug, Clone)]
struct Local {
    rel: String,
    path: PathBuf,
    facts: Facts,
}

enum Outcome {
    Present {
        local: Box<Local>,
        read_bytes: u64,
        read: bool,
    },
    Gone,
    Failed,
}

struct Request {
    row: FileRow,
    cached: Option<Facts>,
    need_exif: bool,
}

fn stat_facts(path: &Path) -> io::Result<Option<Facts>> {
    // 索引里是普通文件，现在换成了链接就当作不在了。
    if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Ok(None);
    }
    let stat = file_stat(path)?;
    Ok((!stat.is_dir).then(|| Facts {
        size: stat.size,
        mtime_ns: time_ns(stat.modified),
        change_time: stat.change_time,
        file_id: stat.file_id,
        quick_key: None,
        exif: None,
    }))
}

/// 当场核对一个候选：stat，缓存还有效就沿用，缺的才读。
fn examine(root: &Path, request: &Request, quick_sizes: &HashSet<u64>) -> Outcome {
    let path = join_rel(root, &request.row.rel);
    let failed = |e: io::Error| {
        if e.kind() == io::ErrorKind::NotFound {
            return Outcome::Gone;
        }
        tracing::warn!(
            "{}",
            crate::t!("class.log.read_failed", path = path.display(), error = e)
        );
        Outcome::Failed
    };
    let mut now = match stat_facts(&path) {
        Ok(Some(f)) => f,
        Ok(None) => return Outcome::Gone,
        Err(e) => return failed(e),
    };
    if let Some(cached) = &request.cached
        && cached.matches(&now)
    {
        now.quick_key = cached.quick_key;
        now.exif = cached.exif.clone();
    }
    let need_quick = now.quick_key.is_none() && quick_sizes.contains(&now.size);
    let need_exif = request.need_exif && now.exif.is_none();
    let mut read_bytes = 0;
    if need_exif {
        match read_info_keyed(&path) {
            Ok(info) => {
                read_bytes = info.bytes_read + info.key_bytes_read;
                now.quick_key = info.quick_key.map(|k| k.hash);
                now.exif = Some(exif_summary(&info));
            }
            Err(e) => return failed(e),
        }
    } else if need_quick {
        match quick_key_of_file(&path) {
            Ok((key, bytes)) => {
                read_bytes = bytes;
                now.quick_key = Some(key.hash);
            }
            Err(e) => return failed(e),
        }
    }
    let read = need_exif || need_quick;
    if read {
        // 读的时候文件还在变：读到的东西不能算数。
        match stat_facts(&path) {
            Ok(Some(after)) if after.matches(&now) => {}
            Ok(_) => return Outcome::Failed,
            Err(e) => return failed(e),
        }
    }
    Outcome::Present {
        local: Box::new(Local {
            rel: request.row.rel.clone(),
            path,
            facts: now,
        }),
        read_bytes,
        read,
    }
}

fn parallel<T: Sync, R: Send>(
    items: &[T],
    cancel: &AtomicBool,
    work: impl Fn(&T) -> R + Sync,
) -> std::result::Result<Vec<R>, Problem> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    thread::scope(|scope| {
        for _ in 0..READERS.min(items.len()) {
            scope.spawn(|| {
                while !cancel.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let result = work(item);
                    done.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push((i, result));
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err(Problem::Cancelled);
    }
    let mut done = done.into_inner().unwrap_or_else(|p| p.into_inner());
    done.sort_by_key(|(i, _)| *i);
    Ok(done.into_iter().map(|(_, r)| r).collect())
}

/// 本次核对过的本地文件，以及要写回索引库的东西。
#[derive(Default)]
struct Examined {
    /// 路径键 → 现在的样子。
    present: HashMap<String, Local>,
    gone: HashSet<String>,
    changed: HashMap<String, FileRow>,
    learned: HashMap<String, Facts>,
    seen: HashSet<String>,
    read: HashSet<String>,
    stale_dirs: HashSet<String>,
}

impl Examined {
    fn run(
        &mut self,
        index: &IndexService,
        rows: Vec<FileRow>,
        need_exif: bool,
        quick_sizes: &HashSet<u64>,
        cancel: &AtomicBool,
        stats: &mut ClassifyStats,
    ) -> std::result::Result<(), Problem> {
        let mut unique: HashMap<String, FileRow> = HashMap::new();
        for row in rows {
            let key = row.key();
            let known = self.gone.contains(&key)
                || self
                    .present
                    .get(&key)
                    .is_some_and(|l| !need_exif || l.facts.exif.is_some());
            if !known {
                unique.insert(key, row);
            }
        }
        if unique.is_empty() {
            return Ok(());
        }
        let keys: Vec<String> = unique.keys().cloned().collect();
        let mut cached = index.with_db(|db| db.facts(&keys))?;
        let requests: Vec<(String, Request)> = unique
            .into_iter()
            .map(|(key, row)| {
                let cached = self
                    .present
                    .get(&key)
                    .map(|l| l.facts.clone())
                    .or_else(|| cached.remove(&key));
                (
                    key,
                    Request {
                        row,
                        cached,
                        need_exif,
                    },
                )
            })
            .collect();
        let root = index.root();
        let outcomes = parallel(&requests, cancel, |(_, r)| examine(root, r, quick_sizes))?;
        for ((key, request), outcome) in requests.into_iter().zip(outcomes) {
            let first_time = self.seen.insert(key.clone());
            let dir = || {
                let rel = &request.row.rel;
                rel.rsplit_once('/')
                    .map_or(String::new(), |(d, _)| d.to_string())
            };
            match outcome {
                Outcome::Present {
                    local,
                    read_bytes,
                    read,
                } => {
                    stats.bytes_read += read_bytes;
                    if read {
                        self.read.insert(key.clone());
                        self.learned.insert(key.clone(), local.facts.clone());
                    }
                    let current = FileRow {
                        rel: local.rel.clone(),
                        size: local.facts.size,
                        mtime_ns: local.facts.mtime_ns,
                    };
                    if first_time && current != request.row {
                        stats.stale += 1;
                        self.changed.insert(key.clone(), current);
                        self.stale_dirs.insert(dir());
                    }
                    self.present.insert(key, *local);
                }
                Outcome::Gone => {
                    stats.stale += 1;
                    self.present.remove(&key);
                    self.stale_dirs.insert(dir());
                    self.gone.insert(key);
                }
                Outcome::Failed => {
                    stats.read_errors += 1;
                    self.present.remove(&key);
                }
            }
        }
        Ok(())
    }
}

/// 记录里的本地文件和现在这个本地文件是不是对得上。
fn record_points_at(record: &CopiedRecord, root_key: &str, local: &Local) -> bool {
    let same_place = record.local.root_key == root_key
        && record.local.rel.to_lowercase() == local.rel.to_lowercase();
    let same_file = record.local.file_id.is_some() && record.local.file_id == local.facts.file_id;
    (same_place || same_file)
        && record.local.size == local.facts.size
        && record.local.mtime_ns as i64 == local.facts.mtime_ns
}

fn to_matches(locals: &[&Local]) -> Vec<LocalMatch> {
    locals
        .iter()
        .map(|l| LocalMatch {
            path: l.path.clone(),
            rel: l.rel.clone(),
            marked: None,
        })
        .collect()
}

/// 卡上文件的原片经本软件改写后能到达的状态（R3.9）：从对得上这个卡文件的拷贝记录里的
/// 原片哈希出发。
fn marked_states<'a>(
    records: &'a RecordSet,
    file: &AnalyzedFile,
    key: &QuickKey,
) -> Vec<&'a MarkedRecord> {
    if !records.has_marked() {
        return Vec::new();
    }
    let card_mtime = mtime_ns(file.modified);
    records
        .copied_for(key)
        .iter()
        .filter(|r| r.card.is(&file.rel, card_mtime, key))
        .flat_map(|r| records.marked_chain(&r.alg, &r.full_hash))
        .collect()
}

/// 这个本地文件现在正好是 `state` 改写完的样子：位置（或文件编号）、大小、修改时间都对。
fn is_marked_as(state: &MarkedRecord, root_key: &str, local: &Local) -> bool {
    state.after.size == local.facts.size
        && state.after.mtime_ns as i64 == local.facts.mtime_ns
        && state.is_at(
            root_key,
            &local.rel,
            local.facts.file_id.as_deref(),
            &local.path,
        )
}

/// 候选是不是素材卡自己的文件。
struct SelfCheck<'a> {
    excluded_dir: Option<&'a Path>,
}

impl SelfCheck<'_> {
    fn is_the_card_itself(&self, local: &Local, card_file_id: Option<&str>) -> bool {
        let inside = self
            .excluded_dir
            .is_some_and(|d| comparable_path(&local.path).starts_with(d));
        inside || (card_file_id.is_some() && local.facts.file_id.as_deref() == card_file_id)
    }
}

fn compare(
    input: &ClassifyInput<'_>,
    index: &IndexService,
    overlap: &Overlap,
    out: &mut Classification,
) -> std::result::Result<(), Problem> {
    let records = match input.records.load(input.data_dir) {
        Ok(r) => r,
        Err(e) => {
            out.mark(incomplete::RECORDS_ERROR, Some(e.to_string()));
            Default::default()
        }
    };
    let records: &RecordSet = &records;
    let root_key = index
        .info()
        .map(|i| i.key)
        .ok_or_else(|| LibraryError::Unavailable(crate::t!("library.not_open")))?;
    let own = SelfCheck {
        excluded_dir: match overlap {
            Overlap::Exclude(dir) => Some(dir),
            _ => None,
        },
    };

    let keys: Vec<Option<QuickKey>> = input.files.iter().map(card_key_of).collect();
    let sizes: HashSet<u64> = keys.iter().flatten().map(|k| k.size).collect();
    let states: Vec<Vec<&MarkedRecord>> = input
        .files
        .iter()
        .zip(&keys)
        .map(|(file, key)| {
            key.as_ref()
                .map_or_else(Vec::new, |k| marked_states(records, file, k))
        })
        .collect();
    // 打过标的本地文件大小可能和卡上不一样：它们现在的大小也要查。
    let marked_sizes: HashSet<u64> = states.iter().flatten().map(|s| s.after.size).collect();
    let size_list: Vec<u64> = sizes.union(&marked_sizes).copied().collect();
    let mut examined = Examined::default();

    // ---- 第一轮：同大小的候选，比快速指纹 ----
    let rows = index.with_db(|db| db.files_by_size(&size_list))?;
    examined.run(index, rows, false, &sizes, input.cancel, &mut out.stats)?;
    let mut by_key: HashMap<QuickKey, Vec<&Local>> = HashMap::new();
    for local in examined.present.values() {
        if let Some(hash) = local.facts.quick_key {
            let key = QuickKey {
                size: local.facts.size,
                hash,
            };
            by_key.entry(key).or_default().push(local);
        }
    }

    let mut by_marked_size: HashMap<u64, Vec<&Local>> = HashMap::new();
    for local in examined.present.values() {
        if marked_sizes.contains(&local.facts.size) {
            by_marked_size
                .entry(local.facts.size)
                .or_default()
                .push(local);
        }
    }

    let mut unmatched = Vec::new();
    for (i, (file, key)) in input.files.iter().zip(&keys).enumerate() {
        let Some(key) = key else { continue };
        let mut found: Vec<&Local> = by_key.get(key).cloned().unwrap_or_default();
        let mut marked: Vec<&Local> = states[i]
            .iter()
            .flat_map(|state| {
                by_marked_size
                    .get(&state.after.size)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|l| is_marked_as(state, &root_key, l))
            })
            .collect();
        marked.sort_by_key(|l| l.rel.to_lowercase());
        marked.dedup_by_key(|l| l.rel.to_lowercase());
        if !found.is_empty() || !marked.is_empty() {
            let card_id = file_stat(&file.path).ok().and_then(|s| s.file_id);
            found.retain(|l| !own.is_the_card_itself(l, card_id.as_deref()));
            marked.retain(|l| !own.is_the_card_itself(l, card_id.as_deref()));
        }
        if found.is_empty() && marked.is_empty() {
            unmatched.push(i);
            continue;
        }
        let card_mtime = mtime_ns(file.modified);
        let mine: Vec<&CopiedRecord> = records
            .copied_for(key)
            .iter()
            .filter(|r| r.card.is(&file.rel, card_mtime, key))
            .collect();
        let paired = |l: &&Local| mine.iter().any(|r| record_points_at(r, &root_key, l));
        // 有记录对上的排前面，其余按路径。
        found.sort_by_key(|l| (!paired(l), l.rel.to_lowercase()));
        let (category, why) = if found.first().is_some_and(paired) {
            (Category::BackedUp, reason::BACKED_UP)
        } else if !marked.is_empty() {
            (Category::BackedUp, reason::BACKED_UP_MARKED)
        } else if mine.is_empty() {
            (Category::SuspectUnverified, reason::NO_RECORD)
        } else {
            (Category::SuspectUnverified, reason::RECORD_MISMATCH)
        };
        let mut matches = to_matches(&marked);
        for (m, local) in matches.iter_mut().zip(&marked) {
            m.marked = Some((local.facts.size, local.facts.mtime_ns));
        }
        found.retain(|l| !marked.iter().any(|m| m.path == l.path));
        let mut others = to_matches(&found);
        if why == reason::BACKED_UP {
            others.append(&mut matches);
            matches = others;
        } else {
            matches.append(&mut others);
        }
        let class = &mut out.files[i];
        class.category = category;
        class.reason = why;
        class.matches = matches;
    }
    drop(by_key);
    drop(by_marked_size);

    // ---- 第二轮：没有指纹一致的，找同名且拍摄信息相同的 ----
    let wanted: HashMap<usize, (String, ExifSummary)> = unmatched
        .iter()
        .filter_map(|&i| {
            let file = &input.files[i];
            let summary = exif_summary(&file.info);
            let name = file.rel.rsplit('/').next().unwrap_or(&file.rel);
            identifies_a_shot(&summary).then(|| (i, (name.to_lowercase(), summary)))
        })
        .collect();
    let names: Vec<String> = wanted
        .values()
        .map(|(name, _)| name.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let rows = index.with_db(|db| db.files_by_name(&names))?;
    let name_keys: Vec<(String, String)> = rows
        .iter()
        .map(|r| {
            let name = r.rel.rsplit('/').next().unwrap_or(&r.rel);
            (name.to_lowercase(), r.key())
        })
        .collect();
    examined.run(index, rows, true, &sizes, input.cancel, &mut out.stats)?;
    let mut by_name: HashMap<&str, Vec<&Local>> = HashMap::new();
    for (name, key) in &name_keys {
        if let Some(local) = examined.present.get(key) {
            by_name.entry(name).or_default().push(local);
        }
    }
    for (&i, (name, summary)) in &wanted {
        let file = &input.files[i];
        let mut found: Vec<&Local> = by_name
            .get(name.as_str())
            .map_or(&[] as &[_], Vec::as_slice)
            .iter()
            .copied()
            .filter(|l| l.facts.exif.as_ref().is_some_and(|e| same_shot(summary, e)))
            .collect();
        if !found.is_empty() {
            let card_id = file_stat(&file.path).ok().and_then(|s| s.file_id);
            found.retain(|l| !own.is_the_card_itself(l, card_id.as_deref()));
        }
        if found.is_empty() {
            continue;
        }
        found.sort_by_key(|l| l.rel.to_lowercase());
        let class = &mut out.files[i];
        class.category = Category::SuspectDiffers;
        class.reason = reason::CONTENT_DIFFERS;
        class.matches = to_matches(&found);
    }

    // 索引没对完账时，「没找到」不能说明本地没有。
    let settled =
        !out.has_incomplete(incomplete::PREPARING) && !out.has_incomplete(incomplete::CANCELLED);

    // ---- 第三轮：在选片里删掉的；以前拷过、现在找不到的 ----
    for &i in &unmatched {
        let file = &input.files[i];
        let (Some(key), Category::New) = (keys[i], out.files[i].category) else {
            continue;
        };
        let card_mtime = mtime_ns(file.modified);
        // 记着别的卡指纹的记录说的不是这张卡（同路径同样子的文件另算）。
        let fingerprint = input.card.fingerprint();
        let mine: Vec<&CulledRecord> = records
            .culled_for(&key)
            .iter()
            .filter(|r| r.root_key == root_key && r.card.is(&file.rel, card_mtime, &key))
            .filter(|r| {
                r.card_fingerprint
                    .as_ref()
                    .is_none_or(|f| *f == fingerprint)
            })
            .collect();
        if !mine.is_empty() {
            out.files[i].category = Category::Culled;
            out.files[i].reason = reason::CULLED;
            out.files[i].culled = mine.iter().find_map(|r| records.culled_proof(r));
        } else if settled
            && records.copied_for(&key).iter().any(|r| {
                !root_key.is_empty()
                    && r.local.root_key == root_key
                    && r.card.is(&file.rel, card_mtime, &key)
            })
        {
            out.files[i].category = Category::CopiedBefore;
            out.files[i].reason = reason::COPIED_BEFORE;
        }
    }

    out.stats.candidates = examined.seen.len();
    out.stats.files_read = examined.read.len();
    out.stats.cache_hits = examined
        .present
        .keys()
        .filter(|k| !examined.read.contains(*k))
        .count();
    if out.stats.read_errors > 0 {
        out.mark(
            incomplete::LOCAL_READ_ERRORS,
            Some(out.stats.read_errors.to_string()),
        );
    }

    // ---- 写回缓存 ----
    let gone: Vec<String> = examined.gone.into_iter().collect();
    let changed: Vec<FileRow> = examined.changed.into_values().collect();
    let learned: Vec<(String, Facts)> = examined.learned.into_iter().collect();
    if !(gone.is_empty() && changed.is_empty() && learned.is_empty()) {
        index.with_db(|db| db.write_back(&gone, &changed, &learned))?;
    }
    // 发现索引过期：让后台把这些目录重列一遍（可能是改名或移动，系统通知漏掉了）。
    index.refresh_rel(examined.stale_dirs.into_iter().collect());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_codes_round_trip() {
        for c in Category::ALL {
            assert_eq!(Category::parse(c.code()), Some(c));
        }
        assert_eq!(Category::parse("nope"), None);
    }

    #[test]
    fn serial_is_ignored_only_when_the_card_has_none_and_time_has_subsec() {
        let card = ExifSummary {
            capture: Some("2026-01-01 00:00:00.570".into()),
            subsec: Some("57".into()),
            model: Some("NIKON D7200".into()),
            width: Some(1),
            height: Some(1),
            ..Default::default()
        };
        let with_serial = |s: &ExifSummary, serial: &str| ExifSummary {
            serial: Some(serial.into()),
            ..s.clone()
        };
        assert!(same_shot(&card, &with_serial(&card, "7502307")));
        let other_time = ExifSummary {
            capture: Some("2026-01-01 00:00:00.580".into()),
            ..with_serial(&card, "7502307")
        };
        assert!(!same_shot(&card, &other_time));
        // 没有亚秒：同一秒可能是另一台机器拍的，不放宽。
        let whole = ExifSummary {
            subsec: None,
            ..card.clone()
        };
        assert!(!same_shot(&whole, &with_serial(&whole, "7502307")));
        // 卡上有序列号：必须一致。
        let known = with_serial(&card, "A");
        assert!(same_shot(&known, &known));
        assert!(!same_shot(&known, &with_serial(&card, "B")));
        assert!(!same_shot(&known, &card));
    }

    #[test]
    fn a_shot_needs_time_and_size_to_be_identified() {
        let full = ExifSummary {
            capture: Some("2026-01-01 00:00:00".into()),
            width: Some(1),
            height: Some(1),
            ..Default::default()
        };
        assert!(identifies_a_shot(&full));
        for missing in [
            ExifSummary {
                capture: None,
                ..full.clone()
            },
            ExifSummary {
                width: None,
                ..full.clone()
            },
            ExifSummary {
                height: None,
                ..full
            },
        ] {
            assert!(!identifies_a_shot(&missing));
        }
    }
}
