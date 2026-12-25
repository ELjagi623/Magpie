//! 存储位置与预设（第二轮 P6，R9、R4.7）。
//!
//! 一个「存储位置选择」（[`RootChoice`]）是一个预设，或用户直接选的一个文件夹。这里把它
//! **解析**成此刻的状态：已连接 / 未连接 / 无法确认。认盘规则见
//! [`cardcopy_platform::identity`]。
//!
//! # 不变量
//!
//! - **只有「已连接」才有可写入的路径**（[`Resolution::path`]）。其它状态下任何地方都
//!   拿不到路径，也就不会写入、不会建目录、不会悄悄换到别的位置。
//! - 开始拷贝前必须**当场重新解析**，不用轮询缓存的结果（R9.9、R9.10）。
//! - 存储根目录不存在时软件从不创建它（[`crate::target::create_target`] 只建项目
//!   文件夹这一层），否则会在别的盘上造出同样的路径。
//! - 预设只是快捷方式：增、改名、删都只改配置，不碰硬盘上的任何东西。

use std::path::{Path, PathBuf};

use cardcopy_platform::identity::{self, Location, VolumeStamp, Why};
use cardcopy_platform::{Platform, VolumeInfo};

use crate::config::{Config, RootChoice, StoragePreset, VolumeRecord};
use crate::{CoreError, Result};

/// 预设名最长这么多个字符。
pub const MAX_NAME_CHARS: usize = 60;

/// 不能写入的原因（稳定代码，同时是语言文件里的键）。
pub mod reason {
    pub const VOLUME_ABSENT: &str = "storage.reason.volume_absent";
    pub const OTHER_VOLUME: &str = "storage.reason.other_volume";
    pub const FOLDER_MISSING: &str = "storage.reason.folder_missing";
    pub const NO_IDENTITY: &str = "storage.reason.no_identity";
    pub const IDENTITY_CHANGED: &str = "storage.reason.identity_changed";
    pub const REDIRECTED: &str = "storage.reason.redirected";
    pub const QUERY_FAILED: &str = "storage.reason.query_failed";
}

/// 开始拷贝被拒绝的原因（稳定代码，同时是语言文件里的键）。
pub mod refusal {
    pub const NO_ROOT: &str = "storage.refused.no_root";
    pub const NOT_CONNECTED: &str = "storage.refused.not_connected";
    pub const UNCONFIRMED: &str = "storage.refused.unconfirmed";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootState {
    Connected,
    NotConnected,
    Unconfirmed,
}

impl RootState {
    pub fn code(self) -> &'static str {
        match self {
            RootState::Connected => "connected",
            RootState::NotConnected => "not_connected",
            RootState::Unconfirmed => "unconfirmed",
        }
    }
}

/// 一个存储位置此刻的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub state: RootState,
    /// 可以写入的路径；只有已连接时有。
    pub path: Option<PathBuf>,
    /// 给用户看的路径：已连接时就是 `path`，否则是上次看到它时的路径。
    pub shown: PathBuf,
    /// 不是已连接的原因（见 [`reason`]）。
    pub reason: Option<&'static str>,
    pub free_bytes: Option<u64>,
    /// 现在所在的卷（备份索引据此判断同一个路径是不是换了盘）。
    pub volume_key: Option<String>,
}

impl Resolution {
    /// 现在不能写入时，开始拷贝被拒绝的稳定代码和给用户看的说明。
    pub fn refusal(&self, name: &str) -> Option<(&'static str, String)> {
        let code = match self.state {
            RootState::Connected => return None,
            RootState::NotConnected => refusal::NOT_CONNECTED,
            RootState::Unconfirmed => refusal::UNCONFIRMED,
        };
        let why = self.reason.map(reason_text).unwrap_or_default();
        let path = self.shown.display();
        let message = crate::i18n::tr(code, &[("name", &name), ("path", &path), ("reason", &why)]);
        Some((code, message))
    }
}

pub fn reason_text(code: &str) -> String {
    crate::i18n::tr(code, &[])
}

fn why_code(why: Why) -> &'static str {
    match why {
        Why::VolumeAbsent => reason::VOLUME_ABSENT,
        Why::OtherVolume => reason::OTHER_VOLUME,
        Why::FolderMissing => reason::FOLDER_MISSING,
        Why::NoIdentity => reason::NO_IDENTITY,
        Why::IdentityChanged => reason::IDENTITY_CHANGED,
        Why::Redirected => reason::REDIRECTED,
        Why::QueryFailed => reason::QUERY_FAILED,
    }
}

fn volume_key(v: &VolumeInfo) -> String {
    format!(
        "{}|{:08x}|{}",
        v.volume_guid.as_deref().unwrap_or_default().to_lowercase(),
        v.serial,
        v.total_bytes
    )
}

fn resolution(location: Location, shown: &Path) -> Resolution {
    let (state, why) = match &location {
        Location::Connected { .. } => (RootState::Connected, None),
        Location::NotConnected(why) => (RootState::NotConnected, Some(why_code(*why))),
        Location::Unconfirmed(why) => (RootState::Unconfirmed, Some(why_code(*why))),
    };
    match location {
        Location::Connected { path, volume } => Resolution {
            state,
            shown: path.clone(),
            path: Some(path),
            reason: why,
            free_bytes: Some(volume.free_bytes),
            volume_key: Some(volume_key(&volume)),
        },
        _ => Resolution {
            state,
            path: None,
            shown: shown.to_path_buf(),
            reason: why,
            free_bytes: None,
            volume_key: None,
        },
    }
}

fn record_of(v: &VolumeInfo) -> VolumeRecord {
    VolumeRecord {
        volume_guid: v.volume_guid.clone(),
        serial: v.serial,
        label: v.label.clone(),
        fs: v.fs_type.clone(),
        total_bytes: v.total_bytes,
    }
}

fn stamp_of(r: &VolumeRecord) -> VolumeStamp {
    VolumeStamp {
        guid: r.volume_guid.clone(),
        serial: r.serial,
        label: r.label.clone(),
        fs_type: r.fs.clone(),
        total_bytes: r.total_bytes,
    }
}

pub fn resolve_preset(preset: &StoragePreset, platform: &dyn Platform) -> Resolution {
    let location = identity::locate(
        &stamp_of(&preset.volume()),
        &preset.rel_path,
        &preset.last_known_path,
        platform,
    );
    resolution(location, &preset.last_known_path)
}

pub fn resolve_custom(
    path: &Path,
    record: Option<&VolumeRecord>,
    platform: &dyn Platform,
) -> Resolution {
    let stamp = record.map(stamp_of);
    resolution(identity::check_path(path, stamp.as_ref(), platform), path)
}

/// 当前（或指定的）选择现在的状态和给用户看的名字。选的预设已经不在配置里时返回 `None`。
pub fn resolve_choice(
    cfg: &Config,
    choice: &RootChoice,
    platform: &dyn Platform,
) -> Option<(String, Resolution)> {
    match choice {
        RootChoice::Preset { preset } => {
            let preset = cfg.preset(preset)?;
            Some((preset.name.clone(), resolve_preset(preset, platform)))
        }
        RootChoice::Custom { path, volume } => Some((
            path.display().to_string(),
            resolve_custom(path, volume.as_ref(), platform),
        )),
    }
}

/// 把用户直接选的文件夹记成一个选择；文件夹现在存在时记下它所在盘的身份。
pub fn custom_choice(path: &Path, platform: &dyn Platform) -> RootChoice {
    let volume = identity::real_path(path)
        .ok()
        .filter(|real| real.is_dir())
        .and_then(|real| platform.volume_of(&real).ok())
        .map(|v| record_of(&v));
    RootChoice::Custom {
        path: path.to_path_buf(),
        volume,
    }
}

/// 整理预设名：去掉首尾空白，不能为空或过长。
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidName(crate::t!(
            "storage.preset.name_empty"
        )));
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(CoreError::InvalidName(crate::t!(
            "storage.preset.name_invalid",
            max = MAX_NAME_CHARS,
        )));
    }
    Ok(name.to_string())
}

/// 用一个现在存在的文件夹新建预设：记下它真实位置所在的卷和卷内相对路径。只读。
pub fn capture_preset(name: &str, folder: &Path, platform: &dyn Platform) -> Result<StoragePreset> {
    let name = clean_name(name)?;
    crate::config::validate_root(folder)?;
    let missing = || {
        CoreError::InvalidConfig(crate::t!(
            "storage.preset.folder_missing",
            path = folder.display(),
        ))
    };
    let real = identity::real_path(folder).map_err(|_| missing())?;
    if !real.is_dir() {
        return Err(missing());
    }
    let volume = platform
        .volume_of(&real)
        .map_err(|e| CoreError::io(&real, e))?;
    let rel_path = identity::relative_to(&volume.root, &real).ok_or_else(missing)?;
    let record = record_of(&volume);
    Ok(StoragePreset {
        id: new_id(),
        name,
        volume_guid: record.volume_guid,
        serial: record.serial,
        label: record.label,
        fs: record.fs,
        total_bytes: record.total_bytes,
        rel_path,
        last_known_path: real,
    })
}

/// 删掉预设后仍指着同一个位置时用的选择：路径和盘的身份照旧（不会因此写到别的盘上，
/// 也不会自动换位置）。
pub fn choice_after_delete(preset: &StoragePreset, platform: &dyn Platform) -> RootChoice {
    let resolved = resolve_preset(preset, platform);
    RootChoice::Custom {
        path: resolved
            .path
            .unwrap_or_else(|| preset.last_known_path.clone()),
        volume: Some(preset.volume()),
    }
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("p{nanos:x}-{}", SEQUENCE.fetch_add(1, Ordering::Relaxed))
}
