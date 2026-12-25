use std::path::PathBuf;

/// core 层统一错误类型。每个变体都带上下文（路径等），保证日志里能看清出了什么事。
///
/// 文字在显示（`to_string()`）时按当前语言生成（见下面的 `Display`，键在语言文件 `[error]`）；
/// 程序判断错误种类只看 [`CoreError::code`]。
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    NoHomeDir,

    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    ConfigParse {
        path: PathBuf,
        message: String,
    },

    ConfigSerialize(String),

    InvalidConfig(String),

    LoggingInit(String),

    InvalidName(String),

    InvalidCard(String),

    TargetExists(PathBuf),

    /// 存储根目录不存在。软件从不替用户创建它；内容是给用户看的说明。
    RootMissing(String),

    DestinationOnCard {
        dest: PathBuf,
        card: PathBuf,
    },

    InsufficientSpace {
        needed: String,
        available: String,
    },

    CardRemoved(PathBuf),

    CardSwapped {
        root: PathBuf,
        expected: String,
        found: String,
    },

    DestinationFull(PathBuf),

    DestinationNotWritable(PathBuf),

    DestinationRemoved(PathBuf),

    Cancelled,

    Manifest(String),

    /// 清卡安全检查不通过；带稳定代码和给用户看的原因。
    ClearRefused(crate::clear::ClearRefusal),

    /// 弱身份卡在拷贝途中内容变了（可能换了卡）；内容是给用户看的说明。
    CardContentChanged(String),

    /// 拷贝计划本身有问题（没有目标文件夹等）；内容是给用户看的说明。
    InvalidPlan(String),

    /// 计划里没有任何要拷的文件。
    NothingToCopy(String),

    /// 「只拷新素材」时没有要拷的：全都备份过了（或默认不拷）。
    NoNewFiles(String),

    Platform(String),
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::t;
        let text = match self {
            CoreError::NoHomeDir => t!("error.no_home_dir"),
            CoreError::Io { path, source } => {
                t!("error.io", path = path.display(), source = source)
            }
            CoreError::ConfigParse { path, message } => {
                t!(
                    "error.config_parse",
                    path = path.display(),
                    message = message
                )
            }
            CoreError::ConfigSerialize(m) => t!("error.config_serialize", message = m),
            CoreError::InvalidConfig(m) => t!("error.invalid_config", message = m),
            CoreError::LoggingInit(m) => t!("error.logging_init", message = m),
            CoreError::InvalidName(m)
            | CoreError::InvalidCard(m)
            | CoreError::RootMissing(m)
            | CoreError::CardContentChanged(m)
            | CoreError::InvalidPlan(m)
            | CoreError::NothingToCopy(m)
            | CoreError::NoNewFiles(m)
            | CoreError::Platform(m) => return f.write_str(m),
            CoreError::TargetExists(p) => t!("error.target_exists", path = p.display()),
            CoreError::DestinationOnCard { dest, card } => t!(
                "error.destination_on_card",
                dest = dest.display(),
                card = card.display()
            ),
            CoreError::InsufficientSpace { needed, available } => t!(
                "error.insufficient_space",
                needed = needed,
                available = available
            ),
            CoreError::CardRemoved(p) => t!("error.card_removed", path = p.display()),
            CoreError::CardSwapped {
                root,
                expected,
                found,
            } => t!(
                "error.card_swapped",
                root = root.display(),
                expected = expected,
                found = found
            ),
            CoreError::DestinationFull(p) => t!("error.destination_full", path = p.display()),
            CoreError::DestinationNotWritable(p) => {
                t!("error.destination_not_writable", path = p.display())
            }
            CoreError::DestinationRemoved(p) => {
                t!("error.destination_removed", path = p.display())
            }
            CoreError::Cancelled => t!("error.cancelled"),
            CoreError::Manifest(m) => t!("error.manifest", message = m),
            CoreError::ClearRefused(r) => t!("error.clear_refused", reason = r),
        };
        f.write_str(&text)
    }
}

impl CoreError {
    /// 稳定的错误代码：界面和测试按它区分错误种类，不按文字。
    pub fn code(&self) -> &'static str {
        match self {
            CoreError::NoHomeDir => "app.no_home_dir",
            CoreError::Io { .. } => "io",
            CoreError::ConfigParse { .. } => "config.parse",
            CoreError::ConfigSerialize(_) => "config.serialize",
            CoreError::InvalidConfig(_) => "config.invalid",
            CoreError::LoggingInit(_) => "app.logging_init",
            CoreError::InvalidName(_) => "target.invalid_name",
            CoreError::InvalidCard(_) => "card.invalid",
            CoreError::TargetExists(_) => "target.exists",
            CoreError::RootMissing(_) => "target.root_missing",
            CoreError::DestinationOnCard { .. } => "import.destination_on_card",
            CoreError::InsufficientSpace { .. } => "import.insufficient_space",
            CoreError::CardRemoved(_) => "import.card_removed",
            CoreError::CardSwapped { .. } => "import.card_swapped",
            CoreError::DestinationFull(_) => "import.destination_full",
            CoreError::DestinationNotWritable(_) => "import.destination_not_writable",
            CoreError::DestinationRemoved(_) => "import.destination_removed",
            CoreError::Cancelled => "import.cancelled",
            CoreError::Manifest(_) => "import.manifest",
            CoreError::ClearRefused(r) => r.code,
            CoreError::CardContentChanged(_) => "import.card_content_changed",
            CoreError::InvalidPlan(_) => "import.invalid_plan",
            CoreError::NothingToCopy(_) => "import.nothing_to_copy",
            CoreError::NoNewFiles(_) => "copy.no_new_files",
            CoreError::Platform(_) => "platform",
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        CoreError::Io {
            path: path.into(),
            source,
        }
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
