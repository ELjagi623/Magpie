//! 运行日志。
//!
//! core 各处直接使用 `tracing::info!` / `warn!` / `error!` 记日志，这里的
//! [`CardCopyLayer`] 把每条日志同时送到三个地方：
//! - 本地日志文件，按**本地日期**滚动：`cardcopy-YYYY-MM-DD.log`，每条立即落盘；
//! - [`LogHub`]：界面层订阅后实时显示（底部日志面板），并保留最近若干条供后打开的界面补显；
//! - 可选的控制台输出（CLI 使用）。

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Local, NaiveDate};
use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;

use crate::{CoreError, Result};

/// 日志文件名前缀。
pub const LOG_FILE_PREFIX: &str = "cardcopy";
/// [`LogHub`] 保留的最近日志条数。
pub const RECENT_CAPACITY: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn from_tracing(level: &tracing::Level) -> Self {
        match *level {
            tracing::Level::ERROR => LogLevel::Error,
            tracing::Level::WARN => LogLevel::Warn,
            tracing::Level::INFO => LogLevel::Info,
            _ => LogLevel::Debug,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// 一条日志。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogRecord {
    pub time: DateTime<Local>,
    pub level: LogLevel,
    /// 产生日志的模块，如 `cardcopy_core::config`。
    pub target: String,
    pub message: String,
}

impl LogRecord {
    /// 日志文件中的一行（不含换行）。
    pub fn file_line(&self) -> String {
        format!(
            "{} [{:<5}] [{}] {}",
            self.time.format("%Y-%m-%d %H:%M:%S%.3f"),
            self.level.as_str(),
            self.target,
            self.message
        )
    }
}

/// 日志分发中心：界面层通过它实时接收日志。
#[derive(Debug, Default)]
pub struct LogHub {
    subscribers: Mutex<Vec<Sender<LogRecord>>>,
    recent: Mutex<VecDeque<LogRecord>>,
}

impl LogHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// 订阅之后产生的日志。接收端被丢弃后自动退订。
    pub fn subscribe(&self) -> Receiver<LogRecord> {
        let (tx, rx) = mpsc::channel();
        lock(&self.subscribers).push(tx);
        rx
    }

    /// 最近的日志（最多 [`RECENT_CAPACITY`] 条，按时间先后）。
    pub fn recent(&self) -> Vec<LogRecord> {
        lock(&self.recent).iter().cloned().collect()
    }

    fn publish(&self, record: LogRecord) {
        {
            let mut recent = lock(&self.recent);
            if recent.len() == RECENT_CAPACITY {
                recent.pop_front();
            }
            recent.push_back(record.clone());
        }
        lock(&self.subscribers).retain(|tx| tx.send(record.clone()).is_ok());
    }
}

/// 日志不能因为某个线程 panic 导致锁中毒而整体失效。
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 按本地日期滚动的日志文件。
#[derive(Debug)]
pub struct DailyFileWriter {
    dir: PathBuf,
    current: Mutex<Option<(NaiveDate, File)>>,
}

impl DailyFileWriter {
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(|e| CoreError::io(&dir, e))?;
        Ok(DailyFileWriter {
            dir,
            current: Mutex::new(None),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 指定日期对应的日志文件路径。
    pub fn path_for(&self, date: NaiveDate) -> PathBuf {
        file_path_for(&self.dir, date)
    }

    fn write_record(&self, record: &LogRecord) -> std::io::Result<()> {
        let date = record.time.date_naive();
        let mut current = lock(&self.current);
        if current.as_ref().is_none_or(|(d, _)| *d != date) {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.path_for(date))?;
            *current = Some((date, file));
        }
        let (_, file) = current.as_mut().expect("log file was just opened");
        // File 不带用户态缓冲，write_all 返回即已交给操作系统；崩溃时不会丢已写的日志。
        writeln!(file, "{}", record.file_line())
    }
}

/// 日志目录下某一天的日志文件路径。
pub fn file_path_for(dir: &Path, date: NaiveDate) -> PathBuf {
    dir.join(format!("{LOG_FILE_PREFIX}-{}.log", date.format("%Y-%m-%d")))
}

/// 把 tracing 事件分发到文件、[`LogHub`] 和控制台的 Layer。
pub struct CardCopyLayer {
    hub: Arc<LogHub>,
    file: Option<DailyFileWriter>,
    console: bool,
    min_level: LogLevel,
    file_error_reported: AtomicBool,
}

impl CardCopyLayer {
    fn handle(&self, record: LogRecord) {
        if let Some(file) = &self.file
            && let Err(e) = file.write_record(&record)
            // 不能用 tracing 报告（会递归），改为控制台 + 日志面板各提示一次。
            && !self.file_error_reported.swap(true, Ordering::Relaxed)
        {
            let msg = crate::t!("logging.file_failed", dir = file.dir().display(), error = e);
            eprintln!("[ERROR] {msg}");
            self.hub.publish(LogRecord {
                time: Local::now(),
                level: LogLevel::Error,
                target: module_path!().to_string(),
                message: msg,
            });
        }
        if self.console {
            eprintln!("[{}] {}", record.level.as_str(), record.message);
        }
        self.hub.publish(record);
    }
}

impl<S: Subscriber> Layer<S> for CardCopyLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let level = LogLevel::from_tracing(meta.level());
        if level < self.min_level {
            return;
        }
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        self.handle(LogRecord {
            time: Local::now(),
            level,
            target: meta.target().to_string(),
            message: visitor.finish(),
        });
    }
}

/// 取出 `message` 字段，其它字段以 `key=value` 追加在后面。
#[derive(Default)]
struct MessageVisitor {
    message: String,
    extra: String,
}

impl MessageVisitor {
    fn finish(self) -> String {
        if self.extra.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.extra.trim_start().to_string()
        } else {
            format!("{}{}", self.message, self.extra)
        }
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.extra, " {}={}", field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.extra, " {}={:?}", field.name(), value);
        }
    }
}

/// 日志初始化参数。
#[derive(Debug, Clone)]
pub struct LogOptions {
    /// 日志文件目录；`None` 表示不写文件（仅测试用）。
    pub dir: Option<PathBuf>,
    /// 是否同时输出到控制台（stderr）。
    pub console: bool,
    pub min_level: LogLevel,
}

impl LogOptions {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        LogOptions {
            dir: Some(dir.into()),
            console: false,
            min_level: LogLevel::Info,
        }
    }
}

/// 构造 Layer 但不注册为全局（测试中配合 `tracing::subscriber::with_default` 使用）。
pub fn build_layer(opts: &LogOptions) -> Result<(CardCopyLayer, Arc<LogHub>)> {
    let hub = Arc::new(LogHub::new());
    let file = opts.dir.as_ref().map(DailyFileWriter::new).transpose()?;
    let layer = CardCopyLayer {
        hub: Arc::clone(&hub),
        file,
        console: opts.console,
        min_level: opts.min_level,
        file_error_reported: AtomicBool::new(false),
    };
    Ok((layer, hub))
}

/// 初始化全局日志（每个进程调用一次），并安装 panic 钩子把崩溃写入日志。
pub fn init(opts: &LogOptions) -> Result<Arc<LogHub>> {
    let (layer, hub) = build_layer(opts)?;
    tracing_subscriber::registry()
        .with(layer)
        .try_init()
        .map_err(|e| CoreError::LoggingInit(e.to_string()))?;
    install_panic_hook();
    Ok(hub)
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| crate::t!("logging.unknown_location"));
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| crate::t!("logging.no_message"));
        tracing::error!(
            "{}",
            crate::t!("logging.panic", payload = payload, location = location)
        );
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_test_logger<F: FnOnce()>(dir: &Path, min_level: LogLevel, f: F) -> Arc<LogHub> {
        let mut opts = LogOptions::new(dir);
        opts.min_level = min_level;
        let (layer, hub) = build_layer(&opts).unwrap();
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, f);
        hub
    }

    #[test]
    fn writes_todays_file_with_levels() {
        let dir = tempfile::tempdir().unwrap();
        with_test_logger(dir.path(), LogLevel::Info, || {
            tracing::info!("检测到卡 {}", "E:");
            tracing::warn!(file = "a.ARW", "文件被占用");
            tracing::error!("读取失败");
            tracing::debug!("不应出现");
        });
        let path = file_path_for(dir.path(), Local::now().date_naive());
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].contains("[INFO ]") && lines[0].ends_with("检测到卡 E:"));
        assert!(lines[1].contains("[WARN ]") && lines[1].ends_with("文件被占用 file=a.ARW"));
        assert!(lines[2].contains("[ERROR]"));
    }

    #[test]
    fn appends_across_sessions() {
        let dir = tempfile::tempdir().unwrap();
        with_test_logger(dir.path(), LogLevel::Info, || tracing::info!("第一次"));
        with_test_logger(dir.path(), LogLevel::Info, || tracing::info!("第二次"));
        let path = file_path_for(dir.path(), Local::now().date_naive());
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("第一次") && text.contains("第二次"));
    }

    #[test]
    fn hub_delivers_live_and_recent() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = LogOptions::new(dir.path());
        opts.min_level = LogLevel::Debug;
        let (layer, hub) = build_layer(&opts).unwrap();
        let rx = hub.subscribe();
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("d");
            tracing::warn!("w");
        });
        let got: Vec<_> = rx.try_iter().map(|r| (r.level, r.message)).collect();
        assert_eq!(
            got,
            vec![(LogLevel::Debug, "d".into()), (LogLevel::Warn, "w".into())]
        );
        assert_eq!(hub.recent().len(), 2);
    }

    #[test]
    fn dropped_subscriber_is_removed() {
        let hub = LogHub::new();
        drop(hub.subscribe());
        let keep = hub.subscribe();
        hub.publish(LogRecord {
            time: Local::now(),
            level: LogLevel::Info,
            target: "t".into(),
            message: "m".into(),
        });
        assert_eq!(lock(&hub.subscribers).len(), 1);
        assert_eq!(keep.try_recv().unwrap().message, "m");
    }

    #[test]
    fn recent_is_bounded() {
        let hub = LogHub::new();
        for i in 0..(RECENT_CAPACITY + 10) {
            hub.publish(LogRecord {
                time: Local::now(),
                level: LogLevel::Info,
                target: "t".into(),
                message: i.to_string(),
            });
        }
        let recent = hub.recent();
        assert_eq!(recent.len(), RECENT_CAPACITY);
        assert_eq!(recent[0].message, "10");
    }

    #[test]
    fn file_name_uses_local_date() {
        let date = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        assert_eq!(
            file_path_for(Path::new("L"), date),
            Path::new("L").join("cardcopy-2026-10-01.log")
        );
    }
}
