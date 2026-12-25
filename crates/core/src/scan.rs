//! 扫描卡内文件、给每个文件分类，并计算它在项目文件夹里的目标相对路径。
//!
//! # 分类与不变量（第二轮 R1）
//!
//! 每个文件归为四类之一：
//!
//! | 类别 | 含义 | 拷贝 | 清卡 |
//! |---|---|---|---|
//! | 素材 | 素材目录（已启用识别规则指向的目录）里的全部文件，**不按扩展名过滤** | 拷 | 必须已确认 |
//! | 相机管理文件 | 命中管理规则 | 不拷，可查看 | 不阻止清卡 |
//! | 系统项 | 系统目录 / 文件、符号链接 | 不拷，可查看 | 不阻止清卡 |
//! | 不认识 | 素材目录外、以上都不是 | 默认拷，用户可选不拷 | 必须已确认 |
//!
//! 系统项是唯一「整个目录不进去看」的类别，所以管得最严（安全审查 I2）：
//! - 名单（配置 `exclude_names`）里只有内置的操作系统垃圾名才生效
//!   （[`crate::config::is_system_junk_name`]）；手改配置加进 `DCIM`、相机目录名、项目文件夹名
//!   之类一律不认。
//! - **素材目录里面不套用**：任何一条识别规则（不论启用与否，另加内置的默认规则）指向的
//!   目录内部，以及通往这些目录的各级上级目录，都不会被当成系统项。
//! - 整个来源都算素材时（`all_media`），只在根目录这一层套用。
//!
//! 防漏拷的两条规则：
//! - 素材目录里的文件，只有被**明确写到该素材目录内部**的管理规则（如 `DCIM/CANONMSC/`）
//!   命中才算管理文件；写到别处的规则不会波及素材目录。
//! - 文件夹来源 / 虚拟卡里没有任何素材目录时，除系统项外全部算素材（例如直接把某个照片
//!   文件夹当作来源）。
//!
//! 清卡前重新扫描时必须用拷贝时的**同一份** [`ScanRules`]（记在拷贝报告里），否则中途改过
//! 设置会让「不认识的文件」变成不阻止格式化的「管理文件」。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::card::{Card, CardKind};
use crate::config::{Config, Layout, ManagementRule, default_detection_rules, is_system_junk_name};
use crate::{CoreError, Result};

/// 不拷贝原因的稳定代码（同时是语言文件里的键）。
pub mod exclude_code {
    pub const FUJI_DATABASE: &str = "exclude.management.fuji_database";
    pub const NIKON_DSC: &str = "exclude.management.nikon_dsc";
    pub const DPOF_MISC: &str = "exclude.management.dpof_misc";
    pub const SONY_AVF_INFO: &str = "exclude.management.sony_avf_info";
    pub const CANON_MSC: &str = "exclude.management.canon_msc";
    pub const SONY_SETTINGS: &str = "exclude.management.sony_settings";
    pub const CUSTOM: &str = "exclude.management.custom";
    pub const OS_ITEM: &str = "exclude.system.os_item";
    pub const SYMLINK: &str = "exclude.system.symlink";
    /// 用户选择本次不拷的「不认识的文件」。清卡时按素材对待（阻止格式化）。
    pub const USER_SKIPPED: &str = "exclude.user_skipped";
    /// 分组时用户设为「本次不拷」的文件。清卡时同样按素材对待。
    pub const GROUP_SKIPPED: &str = "exclude.group_skipped";
    /// 「只拷新素材」时不在范围里的几类（见 [`crate::selection`]）。不是用户逐个选的
    /// 「本次不拷」；能不能清卡看它们本次有没有被完整核实。
    pub const SCOPE_BACKED_UP: &str = "exclude.scope.backed_up";
    pub const SCOPE_SUSPECT_UNVERIFIED: &str = "exclude.scope.suspect_unverified";
    pub const SCOPE_SUSPECT_DIFFERS: &str = "exclude.scope.suspect_differs";
    pub const SCOPE_CULLED: &str = "exclude.scope.culled";
    pub const SCOPE_COPIED_BEFORE: &str = "exclude.scope.copied_before";
    /// 不在用户选的拍摄日期里。对清卡来说和没拷过一样。
    pub const SCOPE_DATE: &str = "exclude.scope.date";
}

/// 管理规则原因代码对应的稳定代码。
pub fn management_code(reason_key: &str) -> &'static str {
    match reason_key {
        "fuji_database" => exclude_code::FUJI_DATABASE,
        "nikon_dsc" => exclude_code::NIKON_DSC,
        "dpof_misc" => exclude_code::DPOF_MISC,
        "sony_avf_info" => exclude_code::SONY_AVF_INFO,
        "canon_msc" => exclude_code::CANON_MSC,
        "sony_settings" => exclude_code::SONY_SETTINGS,
        _ => exclude_code::CUSTOM,
    }
}

/// 普通文件的类别（系统项单独列在 [`ScanResult::system`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Media,
    /// 相机管理文件，附原因的稳定代码。
    Management(&'static str),
    Unknown,
}

/// 卡上的一个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// 相对卡根目录的路径，`/` 分隔，保留原大小写，如 `DCIM/100MSDCF/DSC00001.ARW`。
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    pub category: Category,
}

impl SourceFile {
    /// 素材和不认识的文件：默认会拷贝，清卡时必须已确认。
    pub fn is_copyable(&self) -> bool {
        !matches!(self.category, Category::Management(_))
    }
}

/// 系统生成的目录 / 文件或符号链接。目录只记一项，不进入（可能没有权限读取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemItem {
    /// 相对路径；目录以 `/` 结尾。
    pub rel: String,
    /// [`exclude_code::OS_ITEM`] 或 [`exclude_code::SYMLINK`]。
    pub reason_code: &'static str,
    /// 文件大小；目录和链接记 0。
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludeCategory {
    Management,
    System,
    /// 用户选择本次不拷的不认识的文件。
    UnknownSkipped,
    /// 分组时设为「本次不拷」的文件。
    GroupSkipped,
    /// 「只拷新素材」时范围外的文件。
    OutOfScope,
}

impl ExcludeCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            ExcludeCategory::Management => "management",
            ExcludeCategory::System => "system",
            ExcludeCategory::UnknownSkipped => "unknown_skipped",
            ExcludeCategory::GroupSkipped => "group_skipped",
            ExcludeCategory::OutOfScope => "out_of_scope",
        }
    }
}

/// 本次没有拷贝的一项及原因（第二轮 R1.5）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcludedItem {
    pub rel: String,
    pub category: ExcludeCategory,
    pub reason_code: &'static str,
    pub size: u64,
}

impl ExcludedItem {
    /// 给用户看的原因（当前语言）。
    pub fn reason(&self) -> String {
        reason_text(self.reason_code)
    }
}

/// 稳定代码对应的说明文字。
pub fn reason_text(code: &str) -> String {
    crate::i18n::tr(code, &[])
}

/// 扫描与分类用的规则。拷贝时确定，记进拷贝报告，清卡前重新扫描时原样复用。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScanRules {
    /// 系统垃圾目录 / 文件名（不区分大小写）。只有内置名单里的才生效，素材目录里不套用。
    pub exclude_names: Vec<String>,
    /// 里面和通往它的路径上都不套用系统名单的目录：全部识别规则（含停用的）和内置默认
    /// 规则指向的目录。
    pub protected_dirs: Vec<String>,
    /// 已启用的相机管理文件规则。
    pub management: Vec<ManagementRule>,
    /// 素材目录（已启用识别规则的路径）。
    pub media_dirs: Vec<String>,
    /// 除系统项外一律算素材。
    pub all_media: bool,
}

impl ScanRules {
    pub fn from_config(cfg: &Config) -> Self {
        ScanRules {
            exclude_names: cfg.exclude_names.clone(),
            management: cfg
                .management_rules
                .iter()
                .filter(|r| r.enabled)
                .cloned()
                .collect(),
            media_dirs: cfg
                .detection_rules
                .iter()
                .filter(|r| r.enabled)
                .map(|r| dir_of_rule(&r.path))
                .collect(),
            protected_dirs: cfg
                .detection_rules
                .iter()
                .chain(&default_detection_rules())
                .map(|r| dir_of_rule(&r.path))
                .collect(),
            all_media: false,
        }
    }

    /// 针对具体来源定稿：文件夹来源里没有任何素材目录时全部算素材。
    pub fn resolved_for(&self, card: &Card) -> Self {
        let mut rules = self.clone();
        rules.all_media = card.kind == CardKind::Virtual
            && !rules
                .media_dirs
                .iter()
                .any(|d| join_rel(&card.root, d).is_dir());
        rules
    }

    pub fn for_card(card: &Card, cfg: &Config) -> Self {
        Self::from_config(cfg).resolved_for(card)
    }

    /// 什么都不排除（只跳过符号链接）：用于统计「格式化会清掉多少文件」。
    pub fn everything() -> Self {
        ScanRules {
            all_media: true,
            ..Default::default()
        }
    }

    /// `rel`（名字是 `name`）要不要当成系统项整个跳过（见模块说明）。
    fn is_system_item(&self, rel: &str, name: &str) -> bool {
        let listed = self
            .exclude_names
            .iter()
            .any(|x| x.eq_ignore_ascii_case(name));
        if !listed || !is_system_junk_name(name) {
            return false;
        }
        let segs: Vec<&str> = rel.split('/').collect();
        if self.all_media {
            return segs.len() == 1;
        }
        !self
            .protected_dirs
            .iter()
            .chain(&self.media_dirs)
            .any(|dir| {
                let dir: Vec<&str> = dir.split('/').collect();
                // 在这个目录里面，或者就是它 / 它的上级目录。
                let shared = dir.len().min(segs.len());
                same_segments(&dir[..shared], &segs[..shared])
            })
    }

    /// 给一个文件（相对路径）分类。系统项不经过这里。
    pub fn classify(&self, rel: &str) -> Category {
        if self.all_media {
            return Category::Media;
        }
        let segs: Vec<&str> = rel.split('/').collect();
        // 包含这个文件的素材目录（按段比较）。
        let containing: Vec<Vec<&str>> = self
            .media_dirs
            .iter()
            .map(|d| d.split('/').collect::<Vec<_>>())
            .filter(|d| segs.len() > d.len() && same_segments(d, &segs[..d.len()]))
            .collect();
        let rule = self.management.iter().find(|rule| {
            pattern_matches(&rule.pattern, &segs)
                && containing
                    .iter()
                    .all(|dir| points_inside(&rule.pattern, dir))
        });
        match rule {
            Some(rule) => Category::Management(management_code(&rule.reason_key)),
            None if containing.is_empty() => Category::Unknown,
            None => Category::Media,
        }
    }
}

fn dir_of_rule(path: &str) -> String {
    path.replace('\\', "/").trim_matches('/').to_string()
}

fn same_segments(a: &[&str], b: &[&str]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.to_lowercase() == y.to_lowercase())
}

/// 规则是否明确写到了素材目录 `dir` 的内部：开头逐段原样等于该目录，而且后面还有内容。
fn points_inside(pattern: &str, dir: &[&str]) -> bool {
    let parts: Vec<&str> = pattern.trim_end_matches('/').split('/').collect();
    parts.len() > dir.len() && same_segments(&parts[..dir.len()], dir)
}

/// 模式从卡根开始匹配。结尾 `/` 表示目录（匹配其下全部文件），否则要求层数相同。
fn pattern_matches(pattern: &str, segs: &[&str]) -> bool {
    let is_dir = pattern.ends_with('/');
    let parts: Vec<&str> = pattern.trim_end_matches('/').split('/').collect();
    let depth_ok = if is_dir {
        segs.len() > parts.len()
    } else {
        segs.len() == parts.len()
    };
    depth_ok
        && parts
            .iter()
            .zip(segs)
            .all(|(p, s)| wildcard_match(&p.to_lowercase(), &s.to_lowercase()))
}

/// 段内通配：`*` 匹配任意长度（含空）。
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && p[i] == t[j] {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    /// 全部普通文件（含管理文件，不含系统项），按相对路径排序。
    pub files: Vec<SourceFile>,
    /// 系统项和符号链接，按相对路径排序。
    pub system: Vec<SystemItem>,
}

impl ScanResult {
    /// 默认会拷贝的文件（素材 + 不认识的）。
    pub fn copyable(&self) -> impl Iterator<Item = &SourceFile> {
        self.files.iter().filter(|f| f.is_copyable())
    }

    pub fn copyable_count(&self) -> usize {
        self.copyable().count()
    }

    pub fn copyable_bytes(&self) -> u64 {
        self.copyable().map(|f| f.size).sum()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn unknown(&self) -> impl Iterator<Item = &SourceFile> {
        self.files
            .iter()
            .filter(|f| f.category == Category::Unknown)
    }

    /// 不论用户怎么选都不拷贝的项：相机管理文件和系统项，按路径排序。
    pub fn always_excluded(&self) -> Vec<ExcludedItem> {
        let management = self.files.iter().filter_map(|f| match f.category {
            Category::Management(reason_code) => Some(ExcludedItem {
                rel: f.rel.clone(),
                category: ExcludeCategory::Management,
                reason_code,
                size: f.size,
            }),
            _ => None,
        });
        let system = self.system.iter().map(|s| ExcludedItem {
            rel: s.rel.clone(),
            category: ExcludeCategory::System,
            reason_code: s.reason_code,
            size: s.size,
        });
        let mut out: Vec<_> = management.chain(system).collect();
        out.sort_by(|a, b| a.rel.cmp(&b.rel));
        out
    }
}

/// 递归扫描卡内全部文件（只读）。
///
/// 任何目录无法列出都视为错误并中止：读不全就不能保证拷全。
pub fn scan_card(root: &Path, rules: &ScanRules) -> Result<ScanResult> {
    let mut out = ScanResult::default();
    walk(root, "", rules, &mut out)?;
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    out.system.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, rules: &ScanRules, out: &mut ScanResult) -> Result<()> {
    let entries = fs::read_dir(dir).map_err(|e| CoreError::io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| CoreError::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if rules.is_system_item(&rel, &name) {
            tracing::debug!("{}", crate::t!("scan.log.system_skipped", path = rel));
            // 取不到类型或大小不影响跳过它。
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            out.system.push(SystemItem {
                rel: if is_dir { format!("{rel}/") } else { rel },
                reason_code: exclude_code::OS_ITEM,
                size: meta.filter(|m| m.is_file()).map_or(0, |m| m.len()),
            });
            continue;
        }
        let ft = entry.file_type().map_err(|e| CoreError::io(&path, e))?;
        if ft.is_symlink() {
            tracing::warn!("{}", crate::t!("scan.log.symlink_skipped", path = rel));
            out.system.push(SystemItem {
                rel,
                reason_code: exclude_code::SYMLINK,
                size: 0,
            });
        } else if ft.is_dir() {
            walk(&path, &rel, rules, out)?;
        } else {
            let meta = entry.metadata().map_err(|e| CoreError::io(&path, e))?;
            let modified = meta.modified().map_err(|e| CoreError::io(&path, e))?;
            let category = rules.classify(&rel);
            out.files.push(SourceFile {
                rel,
                path,
                size: meta.len(),
                modified,
                category,
            });
        }
    }
    Ok(())
}

/// 根据目录布局计算目标相对路径（`/` 分隔）。
///
/// - 保持结构：`DCIM/` 下的内容去掉 `DCIM` 这一层，其余目录保持完整路径；
/// - 平铺：只保留文件名（重名由调用方加后缀）。
pub fn dest_rel(src_rel: &str, layout: Layout) -> String {
    match layout {
        Layout::PreserveStructure => match src_rel.split_once('/') {
            Some((first, rest)) if first.eq_ignore_ascii_case("DCIM") => rest.to_string(),
            _ => src_rel.to_string(),
        },
        Layout::Flat => src_rel.rsplit('/').next().unwrap_or(src_rel).to_string(),
    }
}

/// 附属文件名里可能再带一层扩展名时（`DSCF1.RAF.xmp`），这些算「素材扩展名」。
const SIDECAR_INNER_EXTS: [&str; 18] = [
    "jpg", "jpeg", "raf", "nef", "nrw", "arw", "cr2", "cr3", "dng", "rw2", "orf", "pef", "srw",
    "heic", "tif", "tiff", "mov", "mp4",
];

/// 同一次拍摄的一套文件共用的「主文件名」（文件名的开头部分）。
///
/// 一般是去掉最后一个扩展名；另外认两种附属文件写法：
/// `DSCF1.RAF.xmp` → `DSCF1`；索尼视频的 `C0001M01.XML` → `C0001`。
pub fn shot_stem(name: &str) -> &str {
    let Some((base, ext)) = name.rsplit_once('.').filter(|(base, _)| !base.is_empty()) else {
        return name;
    };
    if ext.eq_ignore_ascii_case("xmp")
        && let Some((inner, inner_ext)) = base.rsplit_once('.')
        && !inner.is_empty()
        && SIDECAR_INNER_EXTS
            .iter()
            .any(|e| e.eq_ignore_ascii_case(inner_ext))
    {
        return inner;
    }
    if ext.eq_ignore_ascii_case("xml")
        && let [.., m, d1, d2] = base.as_bytes()
        && base.len() > 3
        && m.eq_ignore_ascii_case(&b'M')
        && d1.is_ascii_digit()
        && d2.is_ascii_digit()
    {
        return &base[..base.len() - 3];
    }
    base
}

/// 给相对路径的文件名加序号后缀，插在主文件名后面，保证一套文件加完后缀仍然配对：
/// `100/DSC1.ARW` + 1 → `100/DSC1_1.ARW`，`DSC1.ARW.xmp` + 1 → `DSC1_1.ARW.xmp`。
pub fn with_suffix(rel: &str, n: u32) -> String {
    let (dir, name) = match rel.rsplit_once('/') {
        Some((d, n)) => (Some(d), n),
        None => (None, rel),
    };
    let stem = shot_stem(name);
    let new_name = format!("{stem}_{n}{}", &name[stem.len()..]);
    match dir {
        Some(d) => format!("{d}/{new_name}"),
        None => new_name,
    }
}

/// 把 `/` 分隔的相对路径拼到根目录上。
pub fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for seg in rel.split('/') {
        p.push(seg);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_rules() -> ScanRules {
        ScanRules::from_config(&Config::default())
    }

    fn write(root: &Path, rel: &str, len: usize) {
        let full = join_rel(root, rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, vec![0u8; len]).unwrap();
    }

    #[test]
    fn scans_all_files_and_skips_system_dirs() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for (p, len) in [
            ("DCIM/100MSDCF/DSC1.ARW", 10),
            ("DCIM/100MSDCF/DSC1.JPG", 5),
            ("DCIM/100MSDCF/DSC1.XMP", 1),
            ("PRIVATE/M4ROOT/CLIP/C0001.MP4", 20),
            ("MISC/notes.bin", 0),
            ("System Volume Information/IndexerVolumeGuid", 3),
            (".trashes/501/y", 3),
            // 素材目录里面不套用系统名单（安全审查 I2）：当素材拷，并且挡住格式化。
            ("DCIM/.trashes/x", 3),
        ] {
            write(r, p, len);
        }
        let res = scan_card(r, &default_rules()).unwrap();
        let rels: Vec<_> = res.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(
            rels,
            [
                "DCIM/.trashes/x",
                "DCIM/100MSDCF/DSC1.ARW",
                "DCIM/100MSDCF/DSC1.JPG",
                "DCIM/100MSDCF/DSC1.XMP",
                "MISC/notes.bin",
                "PRIVATE/M4ROOT/CLIP/C0001.MP4",
            ]
        );
        assert_eq!(res.total_bytes(), 39);
        assert_eq!(res.copyable_count(), 5, "MISC 是管理文件");
        let system: Vec<_> = res.system.iter().map(|s| s.rel.as_str()).collect();
        assert_eq!(system, [".trashes/", "System Volume Information/"]);
    }

    #[test]
    fn classifies_real_camera_card_layout() {
        let rules = default_rules();
        use Category::*;
        for (rel, expected) in [
            ("DCIM/104_FUJI/DSCF4306.JPG", Media),
            ("DCIM/104_FUJI/anything.XYZ", Media),
            ("dcim/104_FUJI/DSCF4306.RAF", Media),
            ("PRIVATE/M4ROOT/THMBNL/C0001T01.JPG", Media),
            ("PRIVATE/M4ROOT/MEDIAPRO.XML", Media),
            ("FFDB/FFXFER.DAT", Management(exclude_code::FUJI_DATABASE)),
            ("ffdb/sub/x", Management(exclude_code::FUJI_DATABASE)),
            ("NIKON001.DSC", Management(exclude_code::NIKON_DSC)),
            ("MISC/AUTPRINT.MRK", Management(exclude_code::DPOF_MISC)),
            (
                "DCIM/CANONMSC/M0100.CTG",
                Management(exclude_code::CANON_MSC),
            ),
            (
                "PRIVATE/SONY/SETTINGS.DAT",
                Management(exclude_code::SONY_SETTINGS),
            ),
            // 管理规则只从卡根匹配：素材目录里的同名目录、文件照常算素材。
            ("DCIM/100A/NIKON001.DSC", Media),
            ("DCIM/MISC/a.JPG", Media),
            ("DCIM/FFDB/a.JPG", Media),
            // 素材目录外、认不出来的。
            ("README.TXT", Unknown),
            ("foo/bar.bin", Unknown),
            ("PRIVATE/other.bin", Unknown),
            ("DCIM", Unknown),
            ("FFDB", Unknown),
            ("sub/NIKON001.DSC", Unknown),
        ] {
            assert_eq!(rules.classify(rel), expected, "{rel}");
        }
    }

    #[test]
    fn only_rules_written_inside_a_media_dir_can_exclude_from_it() {
        let mut cfg = Config::default();
        let rule = |pattern: &str| ManagementRule {
            pattern: pattern.into(),
            reason_key: "custom".into(),
            enabled: true,
        };
        // 通配开头的规则不算「明确指向素材目录内部」。
        cfg.management_rules = vec![rule("DC*/100A/"), rule("DCIM/"), rule("PRIVATE/")];
        let rules = ScanRules::from_config(&cfg);
        assert_eq!(rules.classify("DCIM/100A/x.JPG"), Category::Media);
        assert_eq!(rules.classify("PRIVATE/M4ROOT/c.MP4"), Category::Media);
        assert_eq!(
            rules.classify("PRIVATE/x.bin"),
            Category::Management(exclude_code::CUSTOM)
        );
        cfg.management_rules = vec![rule("DCIM/100A/")];
        let rules = ScanRules::from_config(&cfg);
        assert_eq!(
            rules.classify("DCIM/100A/x.JPG"),
            Category::Management(exclude_code::CUSTOM)
        );
        assert_eq!(rules.classify("DCIM/101A/x.JPG"), Category::Media);
        // 停用的规则不生效。
        cfg.management_rules[0].enabled = false;
        assert_eq!(
            ScanRules::from_config(&cfg).classify("DCIM/100A/x.JPG"),
            Category::Media
        );
    }

    #[test]
    fn folder_source_without_media_dirs_is_all_media() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "100CANON/a.JPG", 1);
        write(d.path(), "MISC/b.bin", 1);
        write(d.path(), "System Volume Information/x", 1);
        let cfg = Config::default();
        let card = crate::card::virtual_card(d.path(), &cfg).unwrap();
        let rules = ScanRules::for_card(&card, &cfg);
        assert!(rules.all_media);
        let res = scan_card(d.path(), &rules).unwrap();
        assert!(res.files.iter().all(|f| f.category == Category::Media));
        assert_eq!(res.files.len(), 2);
        assert_eq!(res.system.len(), 1);
        // 有了素材目录就按正常规则分类。
        write(d.path(), "DCIM/x.JPG", 1);
        assert!(!ScanRules::for_card(&card, &cfg).all_media);
        // 真实卷即使没有素材目录也不套用这条规则。
        let mut volume = card.clone();
        volume.kind = CardKind::Volume;
        fs::remove_dir_all(d.path().join("DCIM")).unwrap();
        assert!(!ScanRules::for_card(&volume, &cfg).all_media);
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("nikon*.dsc", "nikon001.dsc"));
        assert!(wildcard_match("nikon*.dsc", "nikon.dsc"));
        assert!(!wildcard_match("nikon*.dsc", "nikon001.dsc.jpg"));
        assert!(wildcard_match("*a*b", "xxaxxbxb"));
        assert!(!wildcard_match("a*", "ba"));
    }

    #[test]
    fn missing_root_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(scan_card(&d.path().join("nope"), &ScanRules::everything()).is_err());
    }

    #[test]
    fn dest_mapping() {
        use Layout::*;
        assert_eq!(
            dest_rel("DCIM/100MSDCF/a.ARW", PreserveStructure),
            "100MSDCF/a.ARW"
        );
        assert_eq!(dest_rel("dcim/100/a.ARW", PreserveStructure), "100/a.ARW");
        assert_eq!(
            dest_rel("PRIVATE/M4ROOT/CLIP/c.MP4", PreserveStructure),
            "PRIVATE/M4ROOT/CLIP/c.MP4"
        );
        assert_eq!(
            dest_rel("DCIM", PreserveStructure),
            "DCIM",
            "根目录下名为 DCIM 的文件保持原样"
        );
        assert_eq!(dest_rel("DCIM/100MSDCF/a.ARW", Flat), "a.ARW");
        assert_eq!(dest_rel("a.ARW", Flat), "a.ARW");
    }

    #[test]
    fn suffixes() {
        assert_eq!(with_suffix("100/DSC1.ARW", 1), "100/DSC1_1.ARW");
        assert_eq!(with_suffix("DSC1.ARW", 2), "DSC1_2.ARW");
        assert_eq!(with_suffix("dir/README", 1), "dir/README_1");
        assert_eq!(with_suffix(".hidden", 1), ".hidden_1");
        assert_eq!(with_suffix("a.tar.gz", 3), "a.tar_3.gz");
        assert_eq!(with_suffix("DSC1.RAF.xmp", 1), "DSC1_1.RAF.xmp");
        assert_eq!(with_suffix("CLIP/C0001M01.XML", 1), "CLIP/C0001_1M01.XML");
    }

    #[test]
    fn shot_stems_pair_sidecars_with_their_media() {
        for (name, stem) in [
            ("DSCF4306.JPG", "DSCF4306"),
            ("DSCF4306.RAF", "DSCF4306"),
            ("DSCF4306.xmp", "DSCF4306"),
            ("DSCF4306.RAF.XMP", "DSCF4306"),
            ("C0001.MP4", "C0001"),
            ("C0001M01.XML", "C0001"),
            // 加过后缀的名字再取主文件名也一致。
            ("C0001_1M01.XML", "C0001_1"),
            ("DSCF4306_2.RAF.xmp", "DSCF4306_2"),
            ("MEDIAPRO.XML", "MEDIAPRO"),
            ("M01.XML", "M01"),
            ("notes.v2.xmp", "notes.v2"),
            ("README", "README"),
            (".hidden", ".hidden"),
            ("照片M01.XML", "照片"),
        ] {
            assert_eq!(shot_stem(name), stem, "{name}");
        }
    }
}
