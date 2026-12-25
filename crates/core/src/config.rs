//! 配置：数据结构、默认值、校验与读写。
//!
//! 读写策略（数据安全优先）：
//! - 保存一律原子写入，不会留下写了一半的配置。
//! - 文件无法解析时，**不覆盖原文件**：先改名备份为 `config.toml.broken-时间戳`，再使用默认配置。
//! - 个别字段取值非法时，只把该字段恢复默认并记 WARN，其余字段（如已记住的卡）保留。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs_util::write_atomic;
use crate::structure::FolderTemplate;
use crate::{CoreError, Result};

/// 配置格式版本，以后字段有不兼容变化时递增并做迁移。
///
/// 2：拷贝默认不再保留相机文件夹。版本 1 每次保存都写出 `layout`，分不清是默认值还是用户选的，
/// 一律改成新默认值。
pub const SCHEMA_VERSION: u32 = 2;

pub const POLL_INTERVAL_MIN_MS: u64 = 500;
pub const POLL_INTERVAL_MAX_MS: u64 = 10_000;
pub const POLL_INTERVAL_DEFAULT_MS: u64 = 1_500;
/// 选片缩略图缓存上限的默认值和可设范围（MB）。
pub const THUMB_CACHE_DEFAULT_MB: u32 = 2048;
pub const THUMB_CACHE_RANGE_MB: (u32, u32) = (50, 102_400);

/// 拷贝时的目录布局。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// 保持卡内相对目录结构。
    PreserveStructure,
    /// 全部平铺到项目文件夹，重名自动加后缀（默认）。
    #[default]
    Flat,
}

/// 拷贝与校验使用的哈希算法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashAlgorithm {
    #[default]
    Blake3,
    Xxh3,
    Sha256,
}

/// 相机卡识别规则：卷根目录下存在 `path` 指向的文件夹即视为素材卡。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionRule {
    /// 规则说明，显示给用户看。
    pub name: String,
    /// 相对卷根目录的路径，用 `/` 分隔，如 `PRIVATE/M4ROOT`。
    pub path: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// 用户手动登记过的素材卡指纹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownCard {
    /// 卷序列号（Windows `vol` 命令显示的 XXXX-XXXX 对应的 32 位整数）。
    pub volume_serial: u32,
    /// 卷标，可能为空。
    #[serde(default)]
    pub label: String,
    /// 登记时间（RFC 3339，本地时区）。
    #[serde(default)]
    pub added_at: String,
}

/// 相机管理文件规则（第二轮 R1.2）：匹配到的文件不拷贝，但开始前后都能查看。
///
/// 模式相对卡根目录、`/` 分隔，结尾 `/` 表示整个目录，段内可用 `*` 通配（不跨层）。
/// 素材目录（识别规则指向的目录）里的文件，只有被**明确写到该目录内部**的规则命中才排除，
/// 见 [`crate::scan::ScanRules`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagementRule {
    pub pattern: String,
    /// 原因代码（见 [`MANAGEMENT_REASONS`]）；用户自己加的为 [`CUSTOM_REASON`]。
    #[serde(default = "custom_reason")]
    pub reason_key: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// 内置规则：（模式, 原因代码, 是否在真实卡上见过）。
const BUILTIN_MANAGEMENT: [(&str, &str, bool); 6] = [
    ("FFDB/", "fuji_database", true),
    ("NIKON*.DSC", "nikon_dsc", true),
    ("MISC/", "dpof_misc", false),
    ("AVF_INFO/", "sony_avf_info", false),
    ("DCIM/CANONMSC/", "canon_msc", false),
    ("PRIVATE/SONY/", "sony_settings", false),
];

/// 用户自定义规则的原因代码。
pub const CUSTOM_REASON: &str = "custom";

fn custom_reason() -> String {
    CUSTOM_REASON.to_string()
}

pub fn default_management_rules() -> Vec<ManagementRule> {
    BUILTIN_MANAGEMENT
        .iter()
        .map(|(pattern, reason_key, _)| ManagementRule {
            pattern: pattern.to_string(),
            reason_key: reason_key.to_string(),
            enabled: true,
        })
        .collect()
}

/// 原因代码只认内置的几个；其它一律按用户自定义处理。
pub fn known_reason_key(key: &str) -> &str {
    if BUILTIN_MANAGEMENT.iter().any(|(_, k, _)| *k == key) {
        key
    } else {
        CUSTOM_REASON
    }
}

/// 内置规则有没有在真实卡上见过；用户自定义（或改过模式）的返回 `None`。
pub fn management_rule_verified(rule: &ManagementRule) -> Option<bool> {
    BUILTIN_MANAGEMENT
        .iter()
        .find(|(pattern, key, _)| {
            *key == rule.reason_key && pattern.eq_ignore_ascii_case(&rule.pattern)
        })
        .map(|(_, _, verified)| *verified)
}

/// 管理规则的模式必须是相对路径；不接受某一段全是通配符的模式——那会把认不出的文件
/// 当成「相机管理文件」，既不拷贝也不阻止格式化，等于静默丢素材。
pub fn validate_management_pattern(pattern: &str) -> Result<()> {
    let bad = |why: String| {
        CoreError::InvalidConfig(crate::t!(
            "config.management.invalid",
            pattern = pattern,
            why = why,
        ))
    };
    let body = pattern.strip_suffix('/').unwrap_or(pattern);
    if body.trim().is_empty() {
        return Err(bad(crate::t!("config.management.empty")));
    }
    if body.contains(':') || body.contains('\\') || body.starts_with('/') {
        return Err(bad(crate::t!("config.management.not_relative")));
    }
    for seg in body.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(bad(crate::t!("config.management.bad_segment")));
        }
        if seg.chars().all(|c| matches!(c, '*' | '.' | '?')) {
            return Err(bad(crate::t!("config.management.too_broad")));
        }
    }
    Ok(())
}

/// 记下的一块盘的身份（见 [`crate::presets`]）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_guid: Option<String>,
    #[serde(default)]
    pub serial: u32,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub fs: String,
    #[serde(default)]
    pub total_bytes: u64,
}

/// 一个存储位置预设（第二轮 R9）：只是快捷方式，增、改名、删都不碰硬盘。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoragePreset {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_guid: Option<String>,
    #[serde(default)]
    pub serial: u32,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub fs: String,
    #[serde(default)]
    pub total_bytes: u64,
    /// 相对卷挂载点的文件夹，`/` 分隔；卷根目录是空串。
    #[serde(default)]
    pub rel_path: String,
    /// 上次看到它时的完整路径。
    pub last_known_path: PathBuf,
}

impl StoragePreset {
    pub fn volume(&self) -> VolumeRecord {
        VolumeRecord {
            volume_guid: self.volume_guid.clone(),
            serial: self.serial,
            label: self.label.clone(),
            fs: self.fs.clone(),
            total_bytes: self.total_bytes,
        }
    }
}

/// 一个栏目选的存储根目录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RootChoice {
    /// 预设（按 id）。
    Preset { preset: String },
    /// 用户直接选的文件夹；选的时候它在的话记下盘的身份。
    Custom {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<VolumeRecord>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    /// 旧版本的存储根目录。启动时迁移成 [`Config::copy_root`] 的自定义路径
    /// （[`Config::migrate_root`]），之后不再写出。读取当前选择一律用
    /// [`Config::copy_choice`]。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_root: Option<PathBuf>,
    /// 拷卡栏目选的存储根目录；和 `default_root` 都没有表示尚未设置。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_root: Option<RootChoice>,
    /// 选片栏目的根目录（第二轮 P7 使用）；没有表示跟随拷卡。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cull_root: Option<RootChoice>,
    /// 存储位置预设。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub storage_presets: Vec<StoragePreset>,
    pub layout: Layout,
    pub hash_algorithm: HashAlgorithm,
    /// 盘符轮询间隔（毫秒）。
    pub poll_interval_ms: u64,
    /// 拷贝时跳过的系统垃圾目录/文件名（不区分大小写，按名称匹配）。只接受
    /// [`is_system_junk_name`] 认得的名字；素材目录里面不套用（见 [`crate::scan`]）。
    pub exclude_names: Vec<String>,
    pub detection_rules: Vec<DetectionRule>,
    /// 相机管理文件规则：命中的文件不拷贝（第二轮 R1.2）。
    pub management_rules: Vec<ManagementRule>,
    pub known_cards: Vec<KnownCard>,
    /// 界面和日志的语言：`zh` 或 `en`（见 [`crate::i18n`]）。
    pub language: String,
    /// 分组和排序用的显示时区：不写表示跟随电脑，否则是 `+08:00` 这样的固定偏移。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_timezone: Option<String>,
    /// 选片缩略图缓存的上限（MB）。
    pub thumb_cache_limit_mb: u32,
    /// 给 DNG 打标要写 sidecar，而 Lightroom Classic 读不到 DNG 的 sidecar（R12.11）：
    /// 用户的选择。`None` 表示还没问过。
    pub dng_sidecar: Option<bool>,
    /// 按相机的时间校正（相机时钟设错时用）。只影响分组、排序和默认日期。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub camera_corrections: Vec<CameraCorrection>,
    /// 新建项目默认用的结构模板（按 id）；没有表示按 `layout`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_template: Option<String>,
    /// 项目文件夹的结构模板（见 [`crate::structure`]）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folder_templates: Vec<FolderTemplate>,
}

/// 一台相机的时间校正。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraCorrection {
    /// [`crate::timeline::camera_key`] 的结果（厂商|型号|机身序列号）。
    pub camera: String,
    /// 加到拍摄时间上的分钟数，可以为负。
    pub minutes: i64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            schema_version: SCHEMA_VERSION,
            default_root: None,
            copy_root: None,
            cull_root: None,
            storage_presets: Vec::new(),
            layout: Layout::default(),
            hash_algorithm: HashAlgorithm::default(),
            poll_interval_ms: POLL_INTERVAL_DEFAULT_MS,
            exclude_names: default_exclude_names(),
            detection_rules: default_detection_rules(),
            management_rules: default_management_rules(),
            known_cards: Vec::new(),
            language: crate::i18n::DEFAULT_LANGUAGE.to_string(),
            display_timezone: None,
            thumb_cache_limit_mb: THUMB_CACHE_DEFAULT_MB,
            dng_sidecar: None,
            camera_corrections: Vec::new(),
            default_template: None,
            folder_templates: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

pub fn default_exclude_names() -> Vec<String> {
    [
        "System Volume Information",
        "$RECYCLE.BIN",
        ".Trashes",
        ".Spotlight-V100",
        ".fseventsd",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// 允许出现在 `exclude_names` 里的全部名字：操作系统自己生成、不会装用户素材的目录和
/// 文件。这份名单决定哪些东西**既不拷贝也不阻止格式化**，所以是白名单：别的名字（相机
/// 目录、项目文件夹、素材文件名……）一律拒绝。想不拷别的东西用「相机管理文件」规则，
/// 它在设置页可见、拷贝前后都列得出来。
const SYSTEM_JUNK_NAMES: [&str; 16] = [
    "System Volume Information",
    "$RECYCLE.BIN",
    "RECYCLER",
    ".Trashes",
    ".Trash-1000",
    ".Spotlight-V100",
    ".fseventsd",
    ".TemporaryItems",
    ".DocumentRevisions-V100",
    ".metadata_never_index",
    ".VolumeIcon.icns",
    ".apdisk",
    ".DS_Store",
    "Thumbs.db",
    "ehthumbs.db",
    "desktop.ini",
];

/// `name` 是不是认得的操作系统垃圾名（不区分大小写）。
pub fn is_system_junk_name(name: &str) -> bool {
    SYSTEM_JUNK_NAMES
        .iter()
        .any(|x| x.eq_ignore_ascii_case(name))
}

/// 内置识别规则：（名称在语言文件里的键, 路径）。
///
/// # 默认规则名称怎么跟着界面语言变、又不翻译用户自己起的名字
///
/// 配置里存的是名称**文字**（新配置存英文，P12 之前的配置里是中文），不另存「是不是内置
/// 规则」的标记——界面保存设置时整份规则列表原样传回，标记很容易丢。判断只看文字：名称
/// 和某条内置规则的中文或英文默认名称**逐字相同**，就是没改过名的默认规则，显示时换成
/// 当前语言（[`display_rule_name`]）；其它任何名字都是用户起的，原样显示。用户把名字改回
/// 和默认名称一模一样，也就按默认名称显示，这本来就是同一个名字。
const BUILTIN_RULES: [(&str, &str); 5] = [
    ("config.rule.dcim", "DCIM"),
    ("config.rule.sony_xavc", "PRIVATE/M4ROOT"),
    ("config.rule.avchd", "PRIVATE/AVCHD"),
    ("config.rule.sony_xdcam", "XDROOT"),
    ("config.rule.canon_cinema", "CONTENTS/CLIPS001"),
];

/// 新配置里的识别规则。名称存英文（默认语言），与当前界面语言无关，显示时再翻译。
pub fn default_detection_rules() -> Vec<DetectionRule> {
    BUILTIN_RULES
        .into_iter()
        .map(|(key, path)| DetectionRule {
            name: crate::i18n::tr_in(crate::i18n::Lang::En, key, &[]),
            path: path.to_string(),
            enabled: true,
        })
        .collect()
}

/// 识别规则名称的显示文字（当前语言）：内置规则的默认名称（中文或英文写法）翻译成当前
/// 语言，用户自己起的名字原样返回。见 [`BUILTIN_RULES`]。
pub fn display_rule_name(name: &str) -> String {
    use crate::i18n::{Lang, tr, tr_in};
    BUILTIN_RULES
        .iter()
        .find(|(key, _)| {
            [Lang::Zh, Lang::En]
                .iter()
                .any(|l| tr_in(*l, key, &[]) == name)
        })
        .map_or_else(|| name.to_string(), |(key, _)| tr(key, &[]))
}

impl Config {
    /// 检查并修复非法字段：非法字段恢复默认值，返回每一处修复的说明。
    pub fn sanitize(&mut self) -> Vec<String> {
        let mut fixes = Vec::new();

        if self.schema_version == 1 {
            self.schema_version = SCHEMA_VERSION;
            if self.layout != Layout::default() {
                fixes.push(crate::t!("config.fix.layout_default"));
                self.layout = Layout::default();
            }
        }
        if self.schema_version != SCHEMA_VERSION {
            fixes.push(crate::t!(
                "config.fix.schema_version",
                found = self.schema_version,
                current = SCHEMA_VERSION,
            ));
            self.schema_version = SCHEMA_VERSION;
        }

        if !(POLL_INTERVAL_MIN_MS..=POLL_INTERVAL_MAX_MS).contains(&self.poll_interval_ms) {
            fixes.push(crate::t!(
                "config.fix.poll_interval",
                value = self.poll_interval_ms,
                min = POLL_INTERVAL_MIN_MS,
                max = POLL_INTERVAL_MAX_MS,
                default = POLL_INTERVAL_DEFAULT_MS,
            ));
            self.poll_interval_ms = POLL_INTERVAL_DEFAULT_MS;
        }

        if let Some(root) = &self.default_root
            && let Err(e) = validate_root(root)
        {
            fixes.push(crate::t!("config.fix.default_root", error = e));
            self.default_root = None;
        }

        let before = self.storage_presets.len();
        let mut ids = std::collections::HashSet::new();
        self.storage_presets
            .retain(|p| validate_preset(p) && ids.insert(p.id.clone()));
        if self.storage_presets.len() != before {
            fixes.push(crate::t!(
                "config.presets_removed",
                count = before - self.storage_presets.len(),
            ));
        }
        for (field, choice) in [
            ("copy_root", &mut self.copy_root),
            ("cull_root", &mut self.cull_root),
        ] {
            let bad = match choice {
                Some(RootChoice::Preset { preset }) => !ids.contains(preset),
                Some(RootChoice::Custom { path, .. }) => validate_root(path).is_err(),
                None => false,
            };
            if bad {
                *choice = None;
                fixes.push(crate::t!("config.root_choice_cleared", field = field));
            }
        }

        if !crate::i18n::LANGUAGES.contains(&self.language.as_str()) {
            let fallback = crate::i18n::DEFAULT_LANGUAGE;
            fixes.push(crate::t!(
                "config.language_fixed",
                value = self.language,
                fallback = fallback,
            ));
            self.language = fallback.to_string();
        }

        if let Some(tz) = &self.display_timezone
            && crate::timeline::DisplayTz::parse(Some(tz)).is_err()
        {
            fixes.push(crate::t!("config.timezone_fixed", value = tz));
            self.display_timezone = None;
        }

        let (low, high) = THUMB_CACHE_RANGE_MB;
        self.thumb_cache_limit_mb = self.thumb_cache_limit_mb.clamp(low, high);

        let before = self.camera_corrections.len();
        let limit = crate::timeline::MAX_CORRECTION_MINUTES;
        self.camera_corrections.retain(|c| {
            !c.camera.trim().is_empty() && c.minutes != 0 && (-limit..=limit).contains(&c.minutes)
        });
        if self.camera_corrections.len() != before {
            fixes.push(crate::t!(
                "config.corrections_removed",
                count = before - self.camera_corrections.len(),
            ));
        }

        let before = self.folder_templates.len();
        let mut ids = std::collections::HashSet::new();
        self.folder_templates = std::mem::take(&mut self.folder_templates)
            .into_iter()
            .filter_map(|t| t.cleaned().ok())
            .filter(|t| ids.insert(t.id.clone()))
            .collect();
        if self.folder_templates.len() != before {
            fixes.push(crate::t!(
                "config.fix.templates_removed",
                count = before - self.folder_templates.len(),
            ));
        }
        if self
            .default_template
            .as_ref()
            .is_some_and(|id| !ids.contains(id))
        {
            fixes.push(crate::t!("config.fix.default_template"));
            self.default_template = None;
        }

        let before = self.detection_rules.len();
        self.detection_rules
            .retain(|r| validate_rule_path(&r.path).is_ok());
        if self.detection_rules.len() != before {
            fixes.push(crate::t!(
                "config.fix.rules_removed",
                count = before - self.detection_rules.len(),
            ));
        }

        // 系统项名单：认不出的名字拒绝加载（它决定哪些东西不拷也不挡格式化）。
        let rejected: Vec<String> = self
            .exclude_names
            .iter()
            .filter(|n| !is_system_junk_name(n))
            .cloned()
            .collect();
        if !rejected.is_empty() {
            self.exclude_names.retain(|n| is_system_junk_name(n));
            fixes.push(crate::t!(
                "config.exclude_names_rejected",
                names = rejected.join(", "),
            ));
        }

        let before = self.management_rules.len();
        self.management_rules
            .retain(|r| validate_management_pattern(&r.pattern).is_ok());
        if self.management_rules.len() != before {
            fixes.push(crate::t!(
                "config.management.removed",
                count = before - self.management_rules.len(),
            ));
        }

        fixes
    }

    /// 整理用户在设置页输入的内容：去掉首尾空白，规则路径统一用 `/`。
    pub fn normalize(&mut self) {
        for r in &mut self.detection_rules {
            r.name = r.name.trim().to_string();
            r.path = r.path.trim().trim_matches(['/', '\\']).replace('\\', "/");
        }
        for r in &mut self.management_rules {
            // 结尾的 `/` 表示目录，要保留；开头的分隔符去掉。
            r.pattern = r
                .pattern
                .trim()
                .replace('\\', "/")
                .trim_start_matches('/')
                .to_string();
            r.reason_key = known_reason_key(r.reason_key.trim()).to_string();
        }
        for t in &mut self.folder_templates {
            if let Ok(clean) = t.cleaned() {
                *t = clean;
            }
        }
    }

    /// 保存设置前的严格校验。返回全部问题（而不是遇到第一个就停），便于界面一次列出。
    pub fn validate(&self) -> std::result::Result<(), Vec<String>> {
        let mut errs = Vec::new();
        if let Some(RootChoice::Custom { path, .. }) = self.copy_choice()
            && let Err(e) = validate_root(&path)
        {
            errs.push(e.to_string());
        }
        if !(POLL_INTERVAL_MIN_MS..=POLL_INTERVAL_MAX_MS).contains(&self.poll_interval_ms) {
            errs.push(crate::t!(
                "config.check.poll_interval",
                min = POLL_INTERVAL_MIN_MS,
                max = POLL_INTERVAL_MAX_MS,
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for (i, r) in self.detection_rules.iter().enumerate() {
            let n = i + 1;
            if r.name.trim().is_empty() {
                errs.push(crate::t!("config.check.rule_name_missing", row = n));
            }
            if let Err(e) = validate_rule_path(&r.path) {
                errs.push(crate::t!("config.check.rule_row", row = n, error = e));
            } else if !seen.insert(r.path.replace('\\', "/").to_lowercase()) {
                errs.push(crate::t!(
                    "config.check.rule_duplicate",
                    row = n,
                    path = r.path,
                ));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for t in &self.folder_templates {
            if let Err(e) = t.cleaned() {
                errs.push(crate::t!(
                    "structure.error.template_row",
                    name = t.name,
                    error = e
                ));
            } else if !seen.insert(t.name.trim().to_lowercase()) {
                errs.push(crate::t!(
                    "structure.error.template_duplicate",
                    name = t.name
                ));
            }
        }
        if let Some(id) = &self.default_template
            && !self.folder_templates.iter().any(|t| t.id == *id)
        {
            errs.push(crate::t!("structure.error.template_missing"));
        }
        for name in &self.exclude_names {
            if !is_system_junk_name(name) {
                errs.push(crate::t!("config.exclude_names_rejected", names = name));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for (i, r) in self.management_rules.iter().enumerate() {
            if let Err(e) = validate_management_pattern(&r.pattern) {
                errs.push(crate::t!("config.management.row", row = i + 1, error = e));
            } else if !seen.insert(r.pattern.to_lowercase()) {
                errs.push(crate::t!(
                    "config.management.duplicate",
                    row = i + 1,
                    pattern = r.pattern,
                ));
            }
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }

    pub fn preset(&self, id: &str) -> Option<&StoragePreset> {
        self.storage_presets.iter().find(|p| p.id == id)
    }

    /// 拷卡栏目现在选的存储根目录。
    pub fn copy_choice(&self) -> Option<RootChoice> {
        self.copy_root.clone().or_else(|| {
            self.default_root
                .clone()
                .map(|path| RootChoice::Custom { path, volume: None })
        })
    }

    /// 选片栏目的存储根目录：没单独选过时跟随拷卡。
    pub fn cull_choice(&self) -> Option<RootChoice> {
        self.cull_root.clone().or_else(|| self.copy_choice())
    }

    /// 当前选择的路径文字（预设给上次看到的路径）。**只用于显示和记录**，能不能写入
    /// 要看 [`crate::presets`] 的解析结果。
    pub fn copy_root_hint(&self) -> Option<PathBuf> {
        match self.copy_choice()? {
            RootChoice::Preset { preset } => {
                self.preset(&preset).map(|p| p.last_known_path.clone())
            }
            RootChoice::Custom { path, .. } => Some(path),
        }
    }

    /// 换拷卡栏目的存储根目录。
    pub fn set_copy_root(&mut self, choice: Option<RootChoice>) {
        self.copy_root = choice;
        self.default_root = None;
    }

    /// 把旧版本的 `default_root` 迁移成自定义路径。返回配置有没有变化。
    pub fn migrate_root(&mut self) -> bool {
        if self.default_root.is_none() {
            return false;
        }
        let choice = self.copy_choice();
        self.set_copy_root(choice);
        true
    }

    /// 记住一张卡的指纹；同一序列号 + 卷标已存在时不重复添加。返回是否新增。
    pub fn remember_card(&mut self, card: KnownCard) -> bool {
        if self
            .known_cards
            .iter()
            .any(|k| k.volume_serial == card.volume_serial && k.label == card.label)
        {
            return false;
        }
        self.known_cards.push(card);
        true
    }

    /// 忘记一张卡。返回是否确实删除了。
    pub fn forget_card(&mut self, serial: u32, label: &str) -> bool {
        let before = self.known_cards.len();
        self.known_cards
            .retain(|k| !(k.volume_serial == serial && k.label == label));
        before != self.known_cards.len()
    }
}

/// 一条预设能不能用：有 id 和名字，路径写法正常。
fn validate_preset(p: &StoragePreset) -> bool {
    let rel_ok = p.rel_path.is_empty()
        || (!p.rel_path.contains(':')
            && !p.rel_path.contains('\\')
            && p.rel_path
                .split('/')
                .all(|s| !s.is_empty() && s != "." && s != ".."));
    !p.id.is_empty() && !p.name.trim().is_empty() && p.last_known_path.is_absolute() && rel_ok
}

/// 存储根目录必须是绝对路径。
pub fn validate_root(root: &Path) -> Result<()> {
    if !root.is_absolute() {
        return Err(CoreError::InvalidConfig(crate::t!(
            "config.check.root_not_absolute",
            path = root.display()
        )));
    }
    Ok(())
}

/// 识别规则路径必须是相对路径，且不能含 `..`、盘符或空段。
pub fn validate_rule_path(path: &str) -> Result<()> {
    let bad = |why: &str| {
        CoreError::InvalidConfig(crate::t!(
            "config.check.rule_path",
            path = path,
            why = crate::i18n::tr(why, &[]),
        ))
    };
    if path.trim().is_empty() {
        return Err(bad("config.check.rule_path_empty"));
    }
    if path.contains(':') || path.starts_with('/') || path.starts_with('\\') {
        return Err(bad("config.check.rule_path_not_relative"));
    }
    for seg in path.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(bad("config.check.rule_path_bad_segment"));
        }
    }
    Ok(())
}

/// 读取配置的结果。
#[derive(Debug, Clone, PartialEq)]
pub enum LoadStatus {
    /// 正常读取。
    Loaded,
    /// 配置文件不存在，已用默认值创建。
    CreatedDefault,
    /// 原文件无法解析，已备份并改用默认配置。
    RecoveredFromCorrupt { backup: PathBuf, reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadOutcome {
    pub status: LoadStatus,
    /// 字段级修复说明（见 [`Config::sanitize`]）。
    pub fixes: Vec<String>,
}

/// 配置文件的读写。
#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        ConfigStore { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 只看配置文件里的界面语言（不修复、不写任何东西）。启动时在完整读取配置、记第一条
    /// 日志之前用它设置语言，好让启动日志也是用户选的语言。读不出或不支持时返回 `None`。
    pub fn peek_language(&self) -> Option<String> {
        let text = fs::read_to_string(&self.path).ok()?;
        let table: toml::Table = toml::from_str(&text).ok()?;
        let code = table.get("language")?.as_str()?;
        crate::i18n::LANGUAGES
            .contains(&code)
            .then(|| code.to_string())
    }

    /// 读取配置；不存在则创建默认配置，损坏则备份后使用默认配置。
    pub fn load(&self) -> Result<(Config, LoadOutcome)> {
        let text = match fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Config::default();
                self.save(&cfg)?;
                tracing::info!(
                    "{}",
                    crate::t!("config.log.created", path = self.path.display())
                );
                return Ok((
                    cfg,
                    LoadOutcome {
                        status: LoadStatus::CreatedDefault,
                        fixes: Vec::new(),
                    },
                ));
            }
            Err(e) => return Err(CoreError::io(&self.path, e)),
        };

        match toml::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                let fixes = cfg.sanitize();
                for f in &fixes {
                    tracing::warn!("{}", crate::t!("config.log.fixed", fix = f));
                }
                if !fixes.is_empty() {
                    self.save(&cfg)?;
                }
                tracing::info!(
                    "{}",
                    crate::t!("config.log.loaded", path = self.path.display())
                );
                Ok((
                    cfg,
                    LoadOutcome {
                        status: LoadStatus::Loaded,
                        fixes,
                    },
                ))
            }
            Err(parse_err) => {
                let reason = parse_err.to_string();
                let backup = self.backup_path();
                fs::rename(&self.path, &backup).map_err(|e| CoreError::io(&self.path, e))?;
                tracing::error!(
                    "{}",
                    crate::t!(
                        "config.log.corrupt",
                        backup = backup.display(),
                        reason = reason.trim(),
                    )
                );
                let cfg = Config::default();
                self.save(&cfg)?;
                Ok((
                    cfg,
                    LoadOutcome {
                        status: LoadStatus::RecoveredFromCorrupt { backup, reason },
                        fixes: Vec::new(),
                    },
                ))
            }
        }
    }

    /// 原子保存配置。
    pub fn save(&self, cfg: &Config) -> Result<()> {
        let body =
            toml::to_string_pretty(cfg).map_err(|e| CoreError::ConfigSerialize(e.to_string()))?;
        // 文件开头的说明按保存时的界面语言写。
        let text = format!(
            "# {}\n# {}\n\n{body}",
            crate::t!("config.file.title"),
            crate::t!("config.file.hint")
        );
        write_atomic(&self.path, text.as_bytes())
    }

    fn backup_path(&self) -> PathBuf {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let mut name = self.path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".broken-{stamp}"));
        let mut candidate = self.path.with_file_name(&name);
        // 同一秒内多次损坏时避免覆盖之前的备份。
        let mut n = 1;
        while candidate.exists() {
            let mut numbered = name.clone();
            numbered.push(format!("-{n}"));
            candidate = self.path.with_file_name(numbered);
            n += 1;
        }
        candidate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &tempfile::TempDir) -> ConfigStore {
        ConfigStore::new(dir.path().join("config.toml"))
    }

    #[test]
    fn missing_file_creates_default() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let (cfg, out) = s.load().unwrap();
        assert_eq!(out.status, LoadStatus::CreatedDefault);
        assert_eq!(cfg, Config::default());
        assert!(s.path().exists());
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let mut cfg = Config {
            default_root: Some(dir.path().join("Photos")),
            layout: Layout::Flat,
            hash_algorithm: HashAlgorithm::Sha256,
            ..Default::default()
        };
        cfg.known_cards.push(KnownCard {
            volume_serial: 0x1A2B_3C4D,
            label: "SONY A7".into(),
            added_at: "2026-10-21T10:00:00+08:00".into(),
        });
        s.save(&cfg).unwrap();

        let (loaded, out) = s.load().unwrap();
        assert_eq!(out.status, LoadStatus::Loaded);
        assert!(out.fixes.is_empty());
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn default_has_dcim_rule_and_blake3() {
        let cfg = Config::default();
        assert!(
            cfg.detection_rules
                .iter()
                .any(|r| r.path == "DCIM" && r.enabled)
        );
        assert_eq!(cfg.hash_algorithm, HashAlgorithm::Blake3);
        assert_eq!(cfg.layout, Layout::Flat, "不指定时不建子文件夹");
        assert!(cfg.default_root.is_none());
    }

    /// 旧版本总会写下布局，分不出是不是用户选的：升级时改成新的默认，其它设置不动。
    #[test]
    fn old_layout_becomes_the_new_default_once() {
        let mut old = Config {
            schema_version: 1,
            layout: Layout::PreserveStructure,
            hash_algorithm: HashAlgorithm::Sha256,
            ..Config::default()
        };
        assert_eq!(old.sanitize().len(), 1);
        assert_eq!((old.schema_version, old.layout), (2, Layout::Flat));
        assert_eq!(old.hash_algorithm, HashAlgorithm::Sha256);
        // 升级后再选回去的保留。
        old.layout = Layout::PreserveStructure;
        assert!(old.sanitize().is_empty());
        assert_eq!(old.layout, Layout::PreserveStructure);
    }

    #[test]
    fn corrupt_file_is_backed_up_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        let garbage = "this is = = not toml [[[";
        fs::write(s.path(), garbage).unwrap();

        let (cfg, out) = s.load().unwrap();
        assert_eq!(cfg, Config::default());
        let LoadStatus::RecoveredFromCorrupt { backup, .. } = out.status else {
            panic!("应识别为损坏");
        };
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            garbage,
            "原内容必须原样保留"
        );
        // 新的默认配置已写回，可正常读取。
        assert_eq!(s.load().unwrap().1.status, LoadStatus::Loaded);
    }

    #[test]
    fn missing_and_unknown_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        fs::write(s.path(), "layout = \"flat\"\nsome_future_field = 42\n").unwrap();
        let (cfg, out) = s.load().unwrap();
        assert_eq!(out.status, LoadStatus::Loaded);
        assert_eq!(cfg.layout, Layout::Flat);
        assert_eq!(cfg.detection_rules, default_detection_rules());
    }

    #[test]
    fn invalid_field_is_repaired_and_others_kept() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        fs::write(
            s.path(),
            "poll_interval_ms = 5\n\
             default_root = \"relative/path\"\n\
             [[known_cards]]\nvolume_serial = 123\nlabel = \"A\"\n\
             [[detection_rules]]\nname = \"bad\"\npath = \"../etc\"\n\
             [[detection_rules]]\nname = \"ok\"\npath = \"DCIM\"\n",
        )
        .unwrap();
        let (cfg, out) = s.load().unwrap();
        assert_eq!(out.status, LoadStatus::Loaded);
        assert_eq!(out.fixes.len(), 3, "{:?}", out.fixes);
        assert_eq!(cfg.poll_interval_ms, POLL_INTERVAL_DEFAULT_MS);
        assert!(cfg.default_root.is_none());
        assert_eq!(
            cfg.known_cards.len(),
            1,
            "已记住的卡不能因别的字段出错而丢失"
        );
        assert_eq!(cfg.detection_rules.len(), 1);
        assert_eq!(cfg.detection_rules[0].path, "DCIM");
    }

    #[test]
    fn language_defaults_to_en_and_invalid_value_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        assert_eq!(s.load().unwrap().0.language, "en");
        fs::write(s.path(), "language = \"zh\"\n").unwrap();
        assert_eq!(s.load().unwrap().0.language, "zh");
        fs::write(s.path(), "language = \"fr\"\nlayout = \"flat\"\n").unwrap();
        let (cfg, out) = s.load().unwrap();
        assert_eq!(cfg.language, "en");
        assert_eq!(cfg.layout, Layout::Flat, "其它字段保留");
        assert_eq!(out.fixes.len(), 1, "{:?}", out.fixes);
    }

    #[test]
    fn management_rule_patterns_are_validated() {
        for ok in ["FFDB/", "NIKON*.DSC", "DCIM/CANONMSC/", "A/B*.BIN", "X*/"] {
            assert!(validate_management_pattern(ok).is_ok(), "{ok}");
        }
        // 某一段全是通配符的模式会把认不出的文件静默排除掉。
        for bad in [
            "", "/", "*", "*/", "*.*", "DCIM/*", "/FFDB", "C:/x", "../x", "a//b", "a\\b",
        ] {
            assert!(validate_management_pattern(bad).is_err(), "{bad}");
        }
        let mut cfg = Config::default();
        assert!(cfg.validate().is_ok());
        cfg.management_rules[0].pattern = "  \\FFDB\\ ".into();
        cfg.normalize();
        assert_eq!(cfg.management_rules[0].pattern, "FFDB/");
        cfg.management_rules.push(cfg.management_rules[0].clone());
        assert_eq!(cfg.validate().unwrap_err().len(), 1, "重复的模式要报错");
        cfg.management_rules.pop();
        cfg.management_rules[0].pattern = "*".into();
        assert!(cfg.validate().is_err());
        assert_eq!(cfg.sanitize().len(), 1);
        assert_eq!(cfg.management_rules.len(), 5);
    }

    #[test]
    fn only_rules_seen_on_real_cards_are_marked_verified() {
        let verified: Vec<_> = default_management_rules()
            .iter()
            .map(|r| (r.pattern.clone(), management_rule_verified(r)))
            .collect();
        assert_eq!(verified[0], ("FFDB/".to_string(), Some(true)));
        assert_eq!(verified[1], ("NIKON*.DSC".to_string(), Some(true)));
        assert!(verified[2..].iter().all(|(_, v)| *v == Some(false)));
        let custom = ManagementRule {
            pattern: "BACKUP/".into(),
            reason_key: CUSTOM_REASON.into(),
            enabled: true,
        };
        assert_eq!(management_rule_verified(&custom), None);
    }

    #[test]
    fn old_config_without_management_rules_gets_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        fs::write(s.path(), "layout = \"flat\"\n").unwrap();
        assert_eq!(
            s.load().unwrap().0.management_rules,
            default_management_rules()
        );
    }

    #[test]
    fn rule_path_validation() {
        for ok in ["DCIM", "PRIVATE/M4ROOT", "PRIVATE\\AVCHD"] {
            assert!(validate_rule_path(ok).is_ok(), "{ok}");
        }
        for bad in ["", " ", "/DCIM", "C:/DCIM", "../x", "A//B", "A/./B"] {
            assert!(validate_rule_path(bad).is_err(), "{bad}");
        }
    }
}
