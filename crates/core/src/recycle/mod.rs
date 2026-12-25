//! 删除废片到系统回收站（第二轮 P10，R14）。**全软件只有这里删除用户存储位置里的素材**
//! （清卡删的是素材卡，见 [`crate::clear`]）。
//!
//! # 不变量（按优先级）
//!
//! 1. **绝不永久删除。** 删文件只经过 [`Platform::recycle`]；它做不到放进回收站就报错。
//!    这里没有任何 `remove_file` / `remove_dir` 作为退路。
//! 2. **删之前先整批预检**（[`precheck`]）：本机固定盘、查得到卷标识、回收站可查询、没有
//!    被设置成直接删除、系统里记着容量上限、放得下且不会挤掉回收站里原有的东西、路径
//!    是回收站处理得了的普通文件。任何一条不满足或查不清：整批拒绝，**一个都不删**。
//! 3. 只删确认框里列出的那些：调用方用 [`fingerprint`] 核对执行时的清单和确认框里的逐个
//!    一致（路径、大小、修改时间、文件编号、元数据变化时间，审查 L4）；每个文件动手前再
//!    核对一次这些还是确认时的样子，并由调用方再查一次写保护（正在拷贝 / 核实的目标、
//!    素材卡）。
//! 4. 回收站的结果无法确认、或系统不肯放进回收站时，**停下整批**。
//! 5. `.xmp` 只随它所属的 RAW 删除：所属 RAW 没删成，或同目录还有别的同名 RAW，就保留。
//! 6. 每个文件的结果都记日志（`records\deletions.jsonl` 和程序日志）；日志打不开就不删。
//! 7. 删掉的是拷过并校验过的内容时追加删除记录（[`culled`]）。记录在删成之后写：中途
//!    出事最多少一条记录（下次插卡算「新素材」），不会出现没删却记了删。

pub mod culled;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use cardcopy_platform::{BusType, DriveKind, Platform, RecycleError, VolumeInfo};
use serde::Serialize;

use crate::card::human_bytes;
use crate::fs_util::{comparable_path, simplify_verbatim};
use crate::journal::mtime_ns;
use crate::library::root_info;
use crate::media::MediaKind;
use crate::records::{Appender, CULLED_FILE, RecordSet};

/// 删除日志（和其它记录放在一起）。
pub const DELETIONS_FILE: &str = "deletions.jsonl";

/// 拒绝和失败的原因代码（同时是语言文件里的键）。
pub mod code {
    /// 网络位置。
    pub const NETWORK: &str = "delete.refused.network";
    /// 可移动盘、读卡器。
    pub const REMOVABLE: &str = "delete.refused.removable";
    /// 其它不是本机固定盘的位置（光盘、内存盘、类型不明）。
    pub const NOT_FIXED: &str = "delete.refused.not_fixed";
    /// 查不清文件在哪个卷上。
    pub const UNKNOWN_VOLUME: &str = "delete.refused.unknown_volume";
    pub const BIN_UNAVAILABLE: &str = "delete.refused.bin_unavailable";
    /// 回收站被设置成删除时直接删除。
    pub const BIN_DISABLED: &str = "delete.refused.bin_disabled";
    /// 系统里没有这个盘的回收站设置，说不清放不放得下。
    pub const BIN_UNKNOWN: &str = "delete.refused.bin_unknown";
    /// 这批比回收站容量上限还大。
    pub const OVER_CAPACITY: &str = "delete.refused.over_capacity";
    /// 放进去会让系统清掉回收站里原有的东西。
    pub const WOULD_PURGE: &str = "delete.refused.would_purge";
    /// 路径是回收站处理不了的（太长、名字结尾是点或空格）。
    pub const PATH: &str = "delete.refused.path";
    pub const NOT_A_FILE: &str = "delete.refused.not_a_file";
    pub const LOG_FAILED: &str = "delete.refused.log_failed";

    /// 以下是单个文件的结果。
    pub const GONE: &str = "delete.failed.gone";
    pub const CHANGED: &str = "delete.failed.changed";
    pub const IN_USE: &str = "delete.failed.in_use";
    pub const ACCESS_DENIED: &str = "delete.failed.access_denied";
    pub const IO: &str = "delete.failed.io";
    /// 系统不肯放进回收站（没有删）。
    pub const WOULD_NOT_RECYCLE: &str = "delete.failed.would_not_recycle";
    /// 文件不在原处了，但无法确认进了回收站。
    pub const UNCONFIRMED: &str = "delete.failed.unconfirmed";
    /// 因为前面的问题整批停下，这个没有动。
    pub const ABORTED: &str = "delete.kept.aborted";
    /// `.xmp` 保留：它所属的 RAW 没有删掉，或还有别的同名 RAW。
    pub const SIDECAR_KEPT: &str = "delete.kept.sidecar";
}

/// 这批文件在清单里是怎么来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// 用户选中的。
    Selected,
    /// 勾选「同时删除同一次拍摄的 RAW / JPEG」带上的。
    Pair,
    /// RAW 的 `.xmp`。
    Sidecar,
}

/// 要删的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    /// 给人看和记日志用的相对路径。
    pub rel: String,
    pub name: String,
    pub kind: MediaKind,
    pub role: Role,
    /// 确认时的样子。
    pub size: u64,
    pub mtime_ns: u64,
    /// 文件编号（`卷序列号:文件索引`）：被换成另一个同名文件时会变（审查 L4）。取不到为
    /// `None`，这时不比它。
    pub file_id: Option<String>,
    /// NTFS 的元数据变化时间：就地改了内容又把修改时间改回去也会变。取不到为 0，不比它。
    pub change_time: i64,
    /// `.xmp`：所属 RAW 在清单里的位置。
    pub owners: Vec<usize>,
}

/// 一份删除清单的指纹：每个文件的相对路径、角色、大小、修改时间、文件编号、元数据变化
/// 时间（审查 L4）。确认框显示时算一次，执行时按现状再算一次，必须完全一样才删。
pub fn fingerprint(targets: &[Target]) -> String {
    let mut text = String::new();
    for t in targets {
        text.push_str(&format!(
            "{}\0{:?}\0{}\0{}\0{}\0{}\n",
            t.rel,
            t.role,
            t.size,
            t.mtime_ns,
            t.file_id.as_deref().unwrap_or(""),
            t.change_time
        ));
    }
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

impl Target {
    /// 按磁盘上现在的样子建一个目标。不是普通文件时返回错误。
    pub fn of(path: &Path, rel: &str, kind: MediaKind, role: Role) -> io::Result<Target> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        Ok(Target {
            path: path.to_path_buf(),
            rel: rel.to_string(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            kind,
            role,
            size: meta.len(),
            mtime_ns: mtime_ns(meta.modified()?),
            file_id: None,
            change_time: 0,
            owners: Vec::new(),
        }
        .with_identity())
    }

    /// 补上文件编号和元数据变化时间（取不到的留空，不比）。
    fn with_identity(mut self) -> Target {
        if let Ok(stat) = cardcopy_platform::file_stat(&self.path) {
            self.file_id = stat.file_id;
            self.change_time = stat.change_time;
        }
        self
    }
}

fn stem_of(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// 目录里主文件名是 `stem`（不分大小写）的 RAW 的文件名。
fn raws_with_stem(names: &[String], stem: &str) -> Vec<String> {
    names
        .iter()
        .filter(|n| {
            MediaKind::of_name(n) == MediaKind::Raw
                && stem_of(n).to_lowercase() == stem.to_lowercase()
        })
        .cloned()
        .collect()
}

fn file_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        if !item.file_type()?.is_dir() {
            out.push(item.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(out)
}

/// 在 `targets`（用户选的和带上的配对）后面补上应当随 RAW 一起删的 `.xmp`（R14.5）：
/// `RAW 全名.xmp`；以及 `主文件名.xmp`——仅当同目录里这个主文件名的 RAW **全部**在清单里。
/// 其它 `.xmp`（挂在 JPEG、视频上的，没有对应 RAW 的）一律保留。
pub fn add_sidecars(targets: &mut Vec<Target>) -> io::Result<()> {
    let mut listings: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut found: Vec<Target> = Vec::new();
    for (i, raw) in targets.iter().enumerate() {
        if raw.kind != MediaKind::Raw {
            continue;
        }
        let Some(dir) = raw.path.parent().map(Path::to_path_buf) else {
            continue;
        };
        if !listings.contains_key(&dir) {
            listings.insert(dir.clone(), file_names(&dir)?);
        }
        let names = &listings[&dir];
        let stem = stem_of(&raw.name);
        let shared = raws_with_stem(names, stem);
        let all_listed = shared.iter().all(|other| {
            targets.iter().any(|t| {
                t.path.parent() == Some(dir.as_path()) && t.name.eq_ignore_ascii_case(other)
            })
        });
        for name in names {
            let lower = name.to_lowercase();
            let own = lower == format!("{}.xmp", raw.name.to_lowercase());
            let by_stem = lower == format!("{}.xmp", stem.to_lowercase()) && all_listed;
            if !(own || by_stem) {
                continue;
            }
            let path = dir.join(name);
            if let Some(existing) = found.iter_mut().find(|t| t.path == path) {
                existing.owners.push(i);
                continue;
            }
            let rel = match raw.rel.rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{name}"),
                None => name.clone(),
            };
            let mut sidecar = Target::of(&path, &rel, MediaKind::Sidecar, Role::Sidecar)?;
            sidecar.owners.push(i);
            found.push(sidecar);
        }
    }
    targets.extend(found);
    Ok(())
}

/// 整批不能删的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    /// 出问题的位置或补充信息。
    pub detail: String,
}

impl Refusal {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Refusal {
            code,
            detail: detail.into(),
        }
    }

    pub fn message(&self) -> String {
        crate::i18n::tr(self.code, &[("detail", &self.detail)])
    }
}

fn kind_refusal(volume: &VolumeInfo) -> Option<&'static str> {
    match volume.kind {
        DriveKind::Remote => Some(code::NETWORK),
        DriveKind::Removable => Some(code::REMOVABLE),
        DriveKind::CdRom | DriveKind::RamDisk | DriveKind::Unknown => Some(code::NOT_FIXED),
        DriveKind::Fixed => (volume.removable_media
            || matches!(volume.bus, BusType::Sd | BusType::Mmc))
        .then_some(code::REMOVABLE),
    }
}

/// 一个文件实际所在的卷；不是能用回收站的本机固定盘时拒绝。
fn volume_for(path: &Path, platform: &dyn Platform) -> Result<VolumeInfo, Refusal> {
    let shown = path.display().to_string();
    let unknown = || Refusal::new(code::UNKNOWN_VOLUME, shown.clone());
    if shown.starts_with(r"\\") && !shown.starts_with(r"\\?\") {
        return Err(Refusal::new(code::NETWORK, shown.clone()));
    }
    let parent = path.parent().ok_or_else(unknown)?;
    // 解析掉目录联接点和链接：真正放文件的卷才算数。
    let real = fs::canonicalize(parent).map_err(|_| unknown())?;
    if real.to_string_lossy().starts_with(r"\\?\UNC\") {
        return Err(Refusal::new(code::NETWORK, shown.clone()));
    }
    let real = simplify_verbatim(real);
    let actual = platform.volume_of(&real).map_err(|_| unknown())?;
    let written = platform.volume_of(parent).map_err(|_| unknown())?;
    for volume in [&actual, &written] {
        if let Some(code) = kind_refusal(volume) {
            return Err(Refusal::new(code, shown.clone()));
        }
    }
    let guid = actual.volume_guid.as_deref().ok_or_else(unknown)?;
    if !written
        .volume_guid
        .as_deref()
        .is_some_and(|g| g.eq_ignore_ascii_case(guid))
    {
        return Err(unknown());
    }
    Ok(actual)
}

fn path_supported(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', "\\");
    text.encode_utf16().count() < 260
        && !text
            .split('\\')
            .any(|part| part.ends_with('.') || part.ends_with(' '))
}

/// 这批文件能不能全部放进回收站。**任何一项不满足或查不清就整批拒绝。** 只读。
pub fn precheck(platform: &dyn Platform, targets: &[Target]) -> Result<(), Refusal> {
    let mut volumes: HashMap<String, (VolumeInfo, u64)> = HashMap::new();
    // 同一个目录里的文件在同一个卷上：每个目录查一次。
    let mut folders: HashMap<Option<PathBuf>, VolumeInfo> = HashMap::new();
    for target in targets {
        let shown = target.path.display().to_string();
        match fs::symlink_metadata(&target.path) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(Refusal::new(code::NOT_A_FILE, shown)),
            Err(_) => return Err(Refusal::new(code::GONE, shown)),
        }
        if !path_supported(&target.path) {
            return Err(Refusal::new(code::PATH, shown));
        }
        let parent = target.path.parent().map(Path::to_path_buf);
        let volume = match folders.get(&parent) {
            Some(v) => v.clone(),
            None => {
                let v = volume_for(&target.path, platform)?;
                folders.insert(parent, v.clone());
                v
            }
        };
        let key = volume
            .volume_guid
            .clone()
            .unwrap_or_default()
            .to_lowercase();
        volumes.entry(key).or_insert((volume, 0)).1 += target.size;
    }
    for (volume, total) in volumes.values() {
        let root = volume.root.display().to_string();
        let state = platform
            .recycle_bin(volume)
            .map_err(|e| Refusal::new(code::BIN_UNAVAILABLE, format!("{root} ({e})")))?;
        if state.disabled {
            return Err(Refusal::new(code::BIN_DISABLED, root));
        }
        let Some(capacity) = state.capacity_bytes else {
            return Err(Refusal::new(code::BIN_UNKNOWN, root));
        };
        let sizes = || {
            format!(
                "{root} ({} / {})",
                human_bytes(*total),
                human_bytes(capacity)
            )
        };
        if *total > capacity {
            return Err(Refusal::new(code::OVER_CAPACITY, sizes()));
        }
        if state.used_bytes.saturating_add(*total) > capacity {
            return Err(Refusal::new(code::WOULD_PURGE, sizes()));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// 已进回收站。
    Deleted,
    /// 没删成（或无法确认），见原因代码。
    Failed,
    /// 按规则保留，没有尝试删除。
    Kept,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemResult {
    pub path: PathBuf,
    pub rel: String,
    pub name: String,
    pub role: Role,
    pub size: u64,
    pub status: Status,
    pub code: Option<&'static str>,
    pub detail: Option<String>,
}

impl ItemResult {
    pub fn message(&self) -> Option<String> {
        self.code.map(|c| {
            let text = crate::i18n::tr(c, &[]);
            match &self.detail {
                Some(d) => format!("{text} ({d})"),
                None => text,
            }
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    /// 和传入的目标一一对应。
    pub items: Vec<ItemResult>,
    /// 因为回收站出了说不清的情况，剩下的没有动。
    pub aborted: bool,
    /// 追加了删除记录的文件数。
    pub culled: usize,
    /// 删成了、本应写删除记录却没写下来的文件数（下次插卡它们会算「新素材」）。
    pub record_failures: usize,
}

impl Report {
    pub fn count(&self, status: Status) -> usize {
        self.items.iter().filter(|i| i.status == status).count()
    }
}

#[derive(Serialize)]
struct LogLine<'a> {
    at: String,
    path: String,
    size: u64,
    role: Role,
    status: Status,
    code: Option<&'a str>,
    detail: Option<&'a str>,
    /// 回收站里的位置。
    in_bin: Option<String>,
}

/// 执行删除需要的东西。
pub struct Deletion<'a> {
    pub platform: &'a dyn Platform,
    pub data_dir: &'a Path,
    /// 现在在用的存储根目录，删除记录按第一个包含该文件的记相对位置（拷卡的在前）。
    pub storage_roots: &'a [PathBuf],
    /// 现有的拷贝记录和打标记录。读不出来时传 `None`：照常删除，但不写删除记录。
    pub records: Option<&'a RecordSet>,
    /// 动手删每个文件之前查写保护：锁着返回原因代码。
    pub locked: &'a mut dyn FnMut(&Path) -> Option<&'static str>,
}

impl Deletion<'_> {
    /// 被删文件属于哪个存储根目录：`(根目录标识, 相对路径)`。
    fn locate(&self, path: &Path) -> Option<(String, String)> {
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
            let key = root_info(root, self.platform).ok()?.key;
            return Some((key, parts[parts.len().saturating_sub(depth)..].join("/")));
        }
        None
    }

    /// 删除这批文件。`Err` 表示整批拒绝：**一个都没动**。
    pub fn run(&mut self, targets: &[Target]) -> Result<Report, Refusal> {
        if let Some(code) = targets.iter().find_map(|t| (self.locked)(&t.path)) {
            return Err(Refusal::new(code, String::new()));
        }
        precheck(self.platform, targets)?;
        let mut log = Appender::open(self.data_dir, DELETIONS_FILE)
            .map_err(|e| Refusal::new(code::LOG_FAILED, e.to_string()))?;
        let finder = self.records.map(culled::CulledFinder::new);
        let mut report = Report::default();
        let total: u64 = targets.iter().map(|t| t.size).sum();
        tracing::info!(
            "{}",
            crate::t!(
                "delete.log.start",
                count = targets.len(),
                size = human_bytes(total)
            )
        );
        // `.xmp` 排在它所属的 RAW 之后。
        for (i, target) in targets.iter().enumerate() {
            let mut result = ItemResult {
                path: target.path.clone(),
                rel: target.rel.clone(),
                name: target.name.clone(),
                role: target.role,
                size: target.size,
                status: Status::Failed,
                code: None,
                detail: None,
            };
            let mut in_bin = None;
            let mut sources = Vec::new();
            let before = if report.aborted {
                Err((Status::Kept, code::ABORTED, None))
            } else if target.role == Role::Sidecar && !sidecar_free(target, i, &report.items) {
                Err((Status::Kept, code::SIDECAR_KEPT, None))
            } else {
                self.still_as_confirmed(target)
            };
            let outcome = before.and_then(|()| {
                // 删之前认出它是不是拷过的那份（删了就读不到了）。
                if target.role != Role::Sidecar
                    && let Some(finder) = &finder
                {
                    match finder.sources(&target.path, target.kind) {
                        Ok(found) => sources = found,
                        Err(e) => tracing::warn!(
                            "{}",
                            crate::t!(
                                "delete.log.not_recorded",
                                path = target.path.display(),
                                error = e
                            )
                        ),
                    }
                    // 读内容花了时间，再核对一次。
                    self.still_as_confirmed(target)?;
                }
                let location = self.locate(&target.path);
                match self.platform.recycle(&target.path) {
                    Ok(to) => Ok((to, location)),
                    Err(RecycleError::Failed(e)) => Err((
                        Status::Failed,
                        io_code(&e),
                        Some(crate::diag::describe_io(&e)),
                    )),
                    Err(RecycleError::WouldNotRecycle) => {
                        Err((Status::Failed, code::WOULD_NOT_RECYCLE, None))
                    }
                    Err(RecycleError::Unconfirmed(why)) => {
                        Err((Status::Failed, code::UNCONFIRMED, Some(why)))
                    }
                }
            });
            match outcome {
                Ok((to, location)) => {
                    result.status = Status::Deleted;
                    in_bin = Some(to.display().to_string());
                    self.record_culled(&sources, location, &mut report);
                }
                Err((status, why, detail)) => {
                    result.status = status;
                    result.code = Some(why);
                    result.detail = detail;
                    if why == code::WOULD_NOT_RECYCLE || why == code::UNCONFIRMED {
                        report.aborted = true;
                    }
                }
            }
            match result.status {
                Status::Deleted => tracing::info!(
                    "{}",
                    crate::t!("delete.log.deleted", path = result.path.display())
                ),
                Status::Failed => tracing::error!(
                    "{}",
                    crate::t!(
                        "delete.log.failed",
                        path = result.path.display(),
                        reason = result.message().unwrap_or_default()
                    )
                ),
                Status::Kept => tracing::warn!(
                    "{}",
                    crate::t!(
                        "delete.log.kept",
                        path = result.path.display(),
                        reason = result.message().unwrap_or_default()
                    )
                ),
            }
            let line = LogLine {
                at: chrono::Local::now().to_rfc3339(),
                path: result.path.display().to_string(),
                size: result.size,
                role: result.role,
                status: result.status,
                code: result.code,
                detail: result.detail.as_deref(),
                in_bin,
            };
            if let Err(e) = log.append(&line).and_then(|()| log.sync()) {
                // 记不下日志：剩下的不删了。
                tracing::error!("{}", crate::t!("delete.log.log_failed", error = e));
                report.aborted = true;
            }
            report.items.push(result);
        }
        tracing::info!(
            "{}",
            crate::t!(
                "delete.log.finished",
                deleted = report.count(Status::Deleted),
                failed = report.count(Status::Failed),
                kept = report.count(Status::Kept),
                culled = report.culled
            )
        );
        Ok(report)
    }

    fn still_as_confirmed(
        &mut self,
        target: &Target,
    ) -> Result<(), (Status, &'static str, Option<String>)> {
        if let Some(why) = (self.locked)(&target.path) {
            return Err((Status::Failed, why, None));
        }
        let meta = match fs::symlink_metadata(&target.path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err((Status::Failed, code::GONE, None));
            }
            Err(e) => {
                return Err((
                    Status::Failed,
                    io_code(&e),
                    Some(crate::diag::describe_io(&e)),
                ));
            }
        };
        let mut same = meta.is_file()
            && meta.len() == target.size
            && meta.modified().ok().map(mtime_ns) == Some(target.mtime_ns);
        // 文件编号和元数据变化时间也要还是确认时的样子（审查 L4）：同名同大小的另一个
        // 文件、或就地改过再把修改时间改回去的，都不删。确认时取到了、现在取不到也算变了。
        if same && (target.file_id.is_some() || target.change_time != 0) {
            same = match cardcopy_platform::file_stat(&target.path) {
                Ok(now) => {
                    (target.file_id.is_none() || now.file_id == target.file_id)
                        && (target.change_time == 0 || now.change_time == target.change_time)
                }
                Err(_) => false,
            };
        }
        same.then_some(())
            .ok_or((Status::Failed, code::CHANGED, None))
    }

    fn record_culled(
        &self,
        sources: &[&crate::records::CopiedRecord],
        location: Option<(String, String)>,
        report: &mut Report,
    ) {
        if sources.is_empty() {
            return;
        }
        let Some((root_key, rel)) = location else {
            report.record_failures += 1;
            return;
        };
        let write = || -> crate::Result<()> {
            let mut appender = Appender::open(self.data_dir, CULLED_FILE)?;
            for copy in sources {
                appender.append(&culled::record_for(copy, &root_key, &rel))?;
            }
            appender.sync()
        };
        match write() {
            Ok(()) => report.culled += 1,
            Err(e) => {
                report.record_failures += 1;
                tracing::error!("{}", crate::t!("records.write_failed", error = e));
            }
        }
    }
}

/// `.xmp` 现在能不能删：它所属的 RAW 至少删成了一个、没有一个是还在的，并且同目录里没有
/// 别的 RAW 还在用这个主文件名。
fn sidecar_free(target: &Target, at: usize, done: &[ItemResult]) -> bool {
    let owners: Vec<&ItemResult> = target
        .owners
        .iter()
        .filter(|&&o| o < at)
        .filter_map(|&o| done.get(o))
        .collect();
    if owners.is_empty()
        || owners.len() != target.owners.len()
        || owners.iter().any(|o| o.status != Status::Deleted)
    {
        return false;
    }
    let Some(dir) = target.path.parent() else {
        return false;
    };
    let Ok(names) = file_names(dir) else {
        return false;
    };
    let base = stem_of(&target.name).to_lowercase();
    // `主文件名.xmp`：这个主文件名的 RAW 一个都不剩。`RAW 全名.xmp`：主人已经删掉了。
    raws_with_stem(&names, &base).is_empty()
}

fn io_code(e: &io::Error) -> &'static str {
    match (e.kind(), e.raw_os_error()) {
        (io::ErrorKind::NotFound, _) => code::GONE,
        (_, Some(32 | 33)) => code::IN_USE,
        (_, Some(5)) => code::ACCESS_DENIED,
        _ => code::IO,
    }
}
