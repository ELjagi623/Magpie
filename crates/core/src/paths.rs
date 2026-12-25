//! 软件自身用到的目录（配置、日志）。

use std::path::{Path, PathBuf};

use crate::{CoreError, Result};

/// 覆盖默认目录的环境变量：设置后配置和日志都放在这个目录下。
/// 用于自动化测试、便携运行和开发调试。
pub const HOME_ENV: &str = "CARDCOPY_HOME";

const CONFIG_FILE_NAME: &str = "config.toml";
const LOG_DIR_NAME: &str = "logs";
const DATA_DIR_NAME: &str = "data";
/// 改名前的目录名。已经有数据的电脑继续用它，拷贝记录和设置不丢。
const LEGACY_APP_NAME: &str = "CardCopy";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// 配置文件完整路径。
    pub config_file: PathBuf,
    /// 日志目录。
    pub log_dir: PathBuf,
    /// 数据目录：软件自己的记录（清单、续传日志、索引、缓存等）只放这里，
    /// **不放项目文件夹、不放素材卡**。第二轮 P2 起使用。
    pub data_dir: PathBuf,
}

impl AppPaths {
    /// 所有文件都放在同一个指定目录下（测试 / 便携模式）。
    pub fn in_dir(home: impl AsRef<Path>) -> Self {
        let home = home.as_ref();
        AppPaths {
            config_file: home.join(CONFIG_FILE_NAME),
            log_dir: home.join(LOG_DIR_NAME),
            data_dir: home.join(DATA_DIR_NAME),
        }
    }

    /// 创建数据目录（已存在则什么都不做）。
    pub fn ensure_data_dir(&self) -> Result<()> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| CoreError::io(&self.data_dir, e))
    }

    /// 解析顺序：显式参数 > 环境变量 `CARDCOPY_HOME` > 系统用户目录。
    ///
    /// Windows 上系统用户目录为：
    /// - 配置：`%APPDATA%\Magpie\config\config.toml`
    /// - 日志：`%LOCALAPPDATA%\Magpie\data\logs\`
    /// - 数据：`%LOCALAPPDATA%\Magpie\data\`
    ///
    /// 改名前装过旧版（`CardCopy` 目录里有东西、`Magpie` 里还没有设置）时沿用旧目录。
    ///
    /// 指定目录时分别为 `<目录>\config.toml`、`<目录>\logs`、`<目录>\data`。
    pub fn resolve(explicit_home: Option<&Path>) -> Result<Self> {
        if let Some(home) = explicit_home {
            return Ok(Self::in_dir(home));
        }
        if let Some(home) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            return Ok(Self::in_dir(PathBuf::from(home)));
        }
        let named = |name| directories::ProjectDirs::from("", "", name).ok_or(CoreError::NoHomeDir);
        let current = named(crate::APP_NAME)?;
        let legacy = named(LEGACY_APP_NAME)?;
        let dirs = if use_legacy(
            current.config_dir().join(CONFIG_FILE_NAME).exists(),
            legacy.config_dir().join(CONFIG_FILE_NAME).exists() || legacy.data_local_dir().exists(),
        ) {
            legacy
        } else {
            current
        };
        Ok(AppPaths {
            config_file: dirs.config_dir().join(CONFIG_FILE_NAME),
            log_dir: dirs.data_local_dir().join(LOG_DIR_NAME),
            data_dir: dirs.data_local_dir().to_path_buf(),
        })
    }
}

/// 新目录还没有设置、旧目录里有东西：沿用旧目录。
fn use_legacy(has_current: bool, has_legacy: bool) -> bool {
    !has_current && has_legacy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_directory_is_kept_only_when_it_is_the_one_with_data() {
        assert!(use_legacy(false, true));
        assert!(!use_legacy(false, false));
        assert!(!use_legacy(true, true));
        assert!(!use_legacy(true, false));
    }

    #[test]
    fn explicit_home_wins() {
        let p = AppPaths::resolve(Some(Path::new("X:/somewhere"))).unwrap();
        assert_eq!(p.config_file, Path::new("X:/somewhere").join("config.toml"));
        assert_eq!(p.log_dir, Path::new("X:/somewhere").join("logs"));
        assert_eq!(p.data_dir, Path::new("X:/somewhere").join("data"));
    }

    #[test]
    fn data_dir_is_created_on_demand() {
        let tmp = tempfile::tempdir().unwrap();
        let p = AppPaths::in_dir(tmp.path().join("home"));
        assert!(!p.data_dir.exists());
        p.ensure_data_dir().unwrap();
        p.ensure_data_dir().unwrap();
        assert!(p.data_dir.is_dir());
    }
}
