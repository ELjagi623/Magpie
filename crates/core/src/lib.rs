//! Magpie 核心逻辑。
//!
//! 本 crate 不依赖任何 UI：界面层（CLI / Tauri）只通过这里暴露的
//! 函数发指令，并通过事件回调与日志中心（[`logging::LogHub`]）接收进度和日志。

pub mod browse;
pub mod card;
pub mod classify;
pub mod clear;
pub mod config;
pub mod control;
pub mod diag;
pub mod discard;
pub mod error;
pub mod fixture;
pub mod focus;
mod fs_util;
pub mod grouping;
pub mod hash;
pub mod i18n;
pub mod identity;
pub mod import;
pub mod journal;
pub mod library;
pub mod localcopy;
pub mod logging;
pub mod manifest;
pub mod marks;
pub mod marksync;
pub mod media;
pub mod naming;
pub mod pairing;
pub mod paths;
pub mod plan;
pub mod presets;
mod quarantine;
pub mod quickkey;
pub mod records;
pub mod recycle;
pub mod scan;
pub mod selection;
pub mod structure;
pub mod tagging;
pub mod target;
pub mod thumbs;
pub mod timeline;
pub mod verify;
pub mod viewer;
pub mod xmp;

pub use error::{CoreError, Result};
pub use verify::verify_backup;

/// 软件名称，用于目录名、日志文件名等。
pub const APP_NAME: &str = "Magpie";

/// 当前版本号（取自 Cargo.toml）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
