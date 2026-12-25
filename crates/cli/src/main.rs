//! Magpie 命令行入口（阶段 0/1 用于驱动和自测 core）。

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use cardcopy_core::browse::write_lock;
use cardcopy_core::card::{self, Card, CardEvent, Detector, ManualSource, human_bytes};
use cardcopy_core::classify::{self, Category, ClassifyInput};
use cardcopy_core::config::{self, Config, ConfigStore, LoadStatus};
use cardcopy_core::fixture::media as media_fixture;
use cardcopy_core::fixture::perf as perf_fixture;
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::grouping::{self, Grouping, TimeSettings};
use cardcopy_core::import::{ImportEvent, ImportOptions, Phase, run_import};
use cardcopy_core::library::{IndexOptions, IndexService, IndexState};
use cardcopy_core::logging::{self, LogLevel, LogOptions};
use cardcopy_core::media::MediaKind;
use cardcopy_core::paths::AppPaths;
use cardcopy_core::plan::{self, Assign, UnknownPolicy};
use cardcopy_core::presets;
use cardcopy_core::records::{RecordCache, RecordSet};
use cardcopy_core::scan::ScanRules;
use cardcopy_core::tagging::{self, Tagger};
use cardcopy_core::timeline::{self, DisplayTz};
use cardcopy_core::xmp::{Change, MarkEdit};
use cardcopy_core::{naming, scan, t, target};
use cardcopy_platform::{Platform, format_serial};
use clap::{Parser, Subcommand};

/// 校验未通过时的退出码（区别于一般错误的 1）。
const EXIT_VERIFY_FAILED: u8 = 2;

#[derive(Parser)]
#[command(
    name = "cardcopy",
    version,
    about = "Magpie: copy and verify memory cards (command line)"
)]
struct Cli {
    /// 配置与日志放在指定目录（默认用系统用户目录，也可用环境变量 CARDCOPY_HOME）。
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,

    /// 输出 DEBUG 级别日志。
    #[arg(long, short, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 显示目录位置和当前配置摘要（默认命令）。
    Info,
    /// 查看或修改配置。
    #[command(subcommand)]
    Config(ConfigCommand),
    /// 列出所有卷和识别出的素材卡。
    Scan,
    /// 持续监听插拔卡（Ctrl+C 退出）。
    Watch,
    /// 在一个空文件夹里生成虚拟卡（相机目录结构 + 假文件），用于测试。
    MakeVirtualCard {
        dir: PathBuf,
        #[arg(long, default_value_t = 20)]
        photos: usize,
        /// 每张 RAW 的大小（KB），JPG 为其 1/4。
        #[arg(long, default_value_t = 256)]
        photo_kb: usize,
        #[arg(long, default_value_t = 2)]
        videos: usize,
        #[arg(long, default_value_t = 2)]
        video_mb: usize,
        /// 内容随机种子：不同种子生成同名但内容不同的文件。
        #[arg(long, default_value_t = 1)]
        seed: u64,
    },
    /// 开发和测试用的工具。
    #[command(subcommand)]
    Dev(DevCommand),
    /// 手动登记素材卡（盘符或卡上的文件夹），以后插入自动识别。固定硬盘上的文件夹不会登记。
    Remember { path: PathBuf },
    /// 移除已记住的卡。
    Forget {
        /// 卷序列号，如 1A2B-3C4D
        serial: String,
    },
    /// 拷贝一张卡并校验。
    Copy {
        /// 卡的盘符，如 E:
        #[arg(
            long,
            conflicts_with = "virtual_card",
            required_unless_present = "virtual_card"
        )]
        card: Option<String>,
        /// 把文件夹当作虚拟卡。
        #[arg(long = "virtual", value_name = "DIR")]
        virtual_card: Option<PathBuf>,
        /// 项目名称。
        #[arg(long)]
        project: String,
        /// 日期（年-月-日），默认今天。
        #[arg(long)]
        date: Option<String>,
        /// 存储根目录，默认取配置中的值。
        #[arg(long)]
        root: Option<PathBuf>,
        /// 同名项目文件夹已存在时追加进去（默认拒绝）。
        #[arg(long)]
        append: bool,
        /// 不拷贝「不认识的文件」（素材目录外、也不是已知管理文件的文件）。默认一起拷贝。
        #[arg(long)]
        skip_unknown: bool,
    },
}

#[derive(Subcommand)]
enum DevCommand {
    /// 在一个空文件夹里生成带拍摄时间的虚拟卡。
    MakeCard {
        dir: PathBuf,
        /// 场景名称，目前只有 two-projects。
        #[arg(long, default_value = media_fixture::SCENARIO_TWO_PROJECTS,
              value_parser = [media_fixture::SCENARIO_TWO_PROJECTS])]
        scenario: String,
        /// 每个文件追加的填充字节（KB）。
        #[arg(long, default_value_t = 64)]
        padding_kb: usize,
        /// 改为生成性能测试卡：这么多个 2–8 KB 的照片（与 make-library 配套）。
        #[arg(long)]
        files: Option<usize>,
    },
    /// 在一个空文件夹里生成性能测试用的历史库（与 make-card --files 配套）。
    MakeLibrary {
        dir: PathBuf,
        #[arg(long, default_value_t = 100_000)]
        files: usize,
    },
    /// 只读地把一个文件夹（当作卡）和一个存储根目录对比，打印每个文件的分类。
    /// 索引库写在数据目录里（请配合 --home 使用测试目录）。
    Classify {
        card: PathBuf,
        #[arg(long)]
        root: PathBuf,
        /// 不逐个列出文件。
        #[arg(long)]
        summary: bool,
    },
    /// 给一个照片打标记（和界面走同一条写入路径，会改写 JPG 或写 RAW 的 .xmp）。只在
    /// 测试复制件上用；素材卡上的文件一律拒绝。配合 --home 使用测试目录。
    Mark {
        file: PathBuf,
        /// -1（拒绝）、0（清除）到 5。
        #[arg(long, allow_hyphen_values = true)]
        rating: Option<i8>,
        /// Red / Yellow / Green / Blue / Purple；空串表示去掉。
        #[arg(long)]
        label: Option<String>,
    },
    /// 生成一组失焦筛查用的合成照片（清晰、不同程度的模糊、均匀灰）。已有同名文件时报错。
    FocusSamples {
        dir: PathBuf,
        /// 文件名前缀。
        #[arg(long, default_value = "")]
        prefix: String,
    },
    /// 只读地对一个文件夹里的 JPEG / RAW 做失焦分析，打印分数和三档下的分类（不存结果）。
    Focus { dir: PathBuf },
    /// 只读地分析一个文件夹（当作卡）：每个文件读到的拍摄信息和默认分组建议。
    Media {
        dir: PathBuf,
        /// 显示时区，如 -06:00；默认跟随电脑。
        #[arg(long, allow_hyphen_values = true)]
        tz: Option<String>,
        /// 不逐个列出文件。
        #[arg(long)]
        summary: bool,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// 打印完整配置文件内容。
    Show,
    /// 打印配置文件路径。
    Path,
    /// 设置本地默认存储根目录。
    SetRoot {
        /// 绝对路径，如 D:\Photos
        path: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            // 日志可能尚未初始化，直接打印完整错误链，保证不静默失败。
            tracing::error!("{e:#}");
            eprintln!("{}", t!("cli.text.error", error = format!("{e:#}")));
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let paths = AppPaths::resolve(cli.home.as_deref())?;

    let mut log_opts = LogOptions::new(&paths.log_dir);
    log_opts.console = true;
    if cli.verbose {
        log_opts.min_level = LogLevel::Debug;
    }
    logging::init(&log_opts).with_context(|| t!("cli.text.logging_failed"))?;
    let store = ConfigStore::new(&paths.config_file);
    // 先按配置里的语言设好，第一条日志就是用户选的语言。
    if let Some(language) = store.peek_language() {
        cardcopy_core::i18n::set_language(&language);
    }
    tracing::info!(
        "{}",
        t!("cli.text.started", version = cardcopy_core::VERSION)
    );

    let (mut cfg, outcome) = store
        .load()
        .with_context(|| t!("cli.text.config_load_failed"))?;
    cardcopy_core::i18n::set_language(&cfg.language);
    if let LoadStatus::RecoveredFromCorrupt { backup, .. } = &outcome.status {
        eprintln!("{}", t!("cli.text.config_corrupt", path = backup.display()));
    }
    paths.ensure_data_dir()?;
    if cfg.migrate_root() {
        store
            .save(&cfg)
            .with_context(|| t!("cli.text.config_save_failed"))?;
    }

    let mut code = ExitCode::SUCCESS;
    match cli.command.unwrap_or(Command::Info) {
        Command::Info => print_info(&paths, &cfg),
        Command::Config(ConfigCommand::Show) => {
            let text = std::fs::read_to_string(store.path())
                .with_context(|| t!("cli.text.read_failed", path = store.path().display()))?;
            print!("{text}");
        }
        Command::Config(ConfigCommand::Path) => println!("{}", store.path().display()),
        Command::Config(ConfigCommand::SetRoot { path }) => {
            config::validate_root(&path)?;
            if !path.is_dir() {
                tracing::warn!("{}", t!("cli.root_not_there_yet", path = path.display()));
            }
            let old = cfg.copy_root_hint();
            let platform = cardcopy_platform::system();
            cfg.set_copy_root(Some(presets::custom_choice(&path, platform.as_ref())));
            store
                .save(&cfg)
                .with_context(|| t!("cli.text.config_save_failed"))?;
            tracing::info!(
                "{}",
                t!(
                    "cli.text.root_set",
                    old = old
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| t!("cli.text.root_unset")),
                    new = path.display(),
                )
            );
        }
        Command::Scan => cmd_scan(&cfg)?,
        Command::Remember { path } => {
            let platform = cardcopy_platform::system();
            match card::resolve_manual(&path, platform.as_ref(), &cfg)? {
                ManualSource::WholeCard {
                    card,
                    known,
                    fixed_disk,
                } => {
                    let desc = t!(
                        "cli.text.card_desc",
                        root = card.root.display(),
                        label = known.label,
                        serial = format_serial(known.volume_serial),
                    );
                    if cfg.remember_card(known) {
                        store
                            .save(&cfg)
                            .with_context(|| t!("cli.text.config_save_failed"))?;
                        tracing::info!("{}", t!("cli.text.remembered", card = desc));
                    } else {
                        println!("{}", t!("cli.text.already_remembered", card = desc));
                    }
                    if fixed_disk {
                        tracing::warn!("{}", t!("cli.text.fixed_disk", root = card.root.display()));
                    }
                }
                ManualSource::OneTimeFolder(card) => {
                    println!(
                        "{}",
                        t!("cli.text.one_time_folder", path = card.root.display())
                    );
                }
            }
        }
        Command::Forget { serial } => {
            let raw = parse_serial(&serial)?;
            let matches: Vec<_> = cfg
                .known_cards
                .iter()
                .filter(|k| k.volume_serial == raw)
                .map(|k| k.label.clone())
                .collect();
            if matches.is_empty() {
                bail!(t!("cli.text.forget_none", serial = format_serial(raw)));
            }
            for label in &matches {
                cfg.forget_card(raw, label);
                tracing::info!(
                    "{}",
                    t!(
                        "cli.text.forgotten",
                        label = label,
                        serial = format_serial(raw)
                    )
                );
            }
            store
                .save(&cfg)
                .with_context(|| t!("cli.text.config_save_failed"))?;
        }
        Command::Watch => cmd_watch(&cfg)?,
        Command::Dev(DevCommand::MakeCard {
            dir,
            padding_kb,
            files,
            ..
        }) => {
            let n = match files {
                Some(files) => perf_fixture::make_perf_card(&dir, files)?,
                None => media_fixture::make_two_projects_card(&dir, padding_kb * 1024)?,
            };
            tracing::info!(
                "{}",
                t!("cli.dev.card_made", path = dir.display(), count = n)
            );
        }
        Command::Dev(DevCommand::MakeLibrary { dir, files }) => {
            let n = perf_fixture::make_perf_library(&dir, files)?;
            tracing::info!(
                "{}",
                t!("cli.dev.library_made", path = dir.display(), count = n)
            );
        }
        Command::Dev(DevCommand::Classify {
            card,
            root,
            summary,
        }) => cmd_classify(&cfg, &paths, &card, &root, summary)?,
        Command::Dev(DevCommand::Mark {
            file,
            rating,
            label,
        }) => cmd_mark(&cfg, &paths, &file, rating, label)?,
        Command::Dev(DevCommand::FocusSamples { dir, prefix }) => {
            let files = cardcopy_core::fixture::focus::write_samples(&dir, &prefix)
                .with_context(|| dir.display().to_string())?;
            tracing::info!(
                "{}",
                t!(
                    "cli.dev.focus_samples",
                    path = dir.display(),
                    count = files.len()
                )
            );
        }
        Command::Dev(DevCommand::Focus { dir }) => cmd_focus(&dir)?,
        Command::Dev(DevCommand::Media { dir, tz, summary }) => {
            cmd_media(&cfg, &dir, tz.as_deref(), summary)?
        }
        Command::MakeVirtualCard {
            dir,
            photos,
            photo_kb,
            videos,
            video_mb,
            seed,
        } => {
            let spec = FakeCardSpec {
                photos,
                photo_bytes: photo_kb * 1024,
                videos,
                video_bytes: video_mb * 1024 * 1024,
                seed,
            };
            let n = generate_fake_card(&dir, &spec)?;
            tracing::info!(
                "{}",
                t!("cli.text.virtual_made", path = dir.display(), count = n)
            );
        }
        Command::Copy {
            card,
            virtual_card,
            project,
            date,
            root,
            append,
            skip_unknown,
        } => {
            let args = CopyArgs {
                drive: card,
                virtual_dir: virtual_card,
                project,
                date,
                root,
                append,
                skip_unknown,
            };
            code = cmd_copy(&cfg, &paths, args)?;
        }
    }

    tracing::info!("{}", t!("cli.text.exit"));
    Ok(code)
}

fn print_info(paths: &AppPaths, cfg: &Config) {
    println!(
        "{}",
        t!("cli.text.config_file", path = paths.config_file.display())
    );
    println!("{}", t!("cli.text.log_dir", path = paths.log_dir.display()));
    println!(
        "{}",
        cardcopy_core::t!("cli.data_dir", path = paths.data_dir.display())
    );
    match cfg.copy_root_hint() {
        Some(root) => println!("{}", t!("cli.text.root", path = root.display())),
        None => println!("{}", t!("cli.text.root_none")),
    }
    println!(
        "{}",
        t!("cli.text.layout", layout = format!("{:?}", cfg.layout))
    );
    println!(
        "{}",
        t!("cli.text.hash", hash = format!("{:?}", cfg.hash_algorithm))
    );
    println!(
        "{}",
        t!(
            "cli.text.rules",
            rules = cfg
                .detection_rules
                .iter()
                .filter(|r| r.enabled)
                .map(|r| r.path.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        )
    );
    println!(
        "{}",
        t!("cli.text.known_count", count = cfg.known_cards.len())
    );
}

fn cmd_scan(cfg: &Config) -> Result<()> {
    let platform = cardcopy_platform::system();
    let vols = platform
        .list_volumes()
        .with_context(|| t!("cli.text.list_volumes_failed"))?;
    println!("{}", t!("cli.text.volumes"));
    for v in &vols {
        println!(
            "{}",
            t!(
                "cli.text.volume",
                root = v.root.display(),
                label = v.label,
                kind = format!("{:?}", v.kind),
                bus = format!("{:?}", v.bus),
                system = if v.is_system {
                    t!("cli.text.system_tag")
                } else {
                    String::new()
                },
                pagefile = if v.has_pagefile {
                    t!("cli.text.pagefile_tag")
                } else {
                    String::new()
                },
                fs = v.fs_type,
                serial = format_serial(v.serial),
                total = human_bytes(v.total_bytes),
                used = human_bytes(v.used_bytes()),
            )
        );
    }
    let cards = card::detect_cards(&vols, cfg);
    if cards.is_empty() {
        println!("{}", t!("cli.text.no_cards"));
    } else {
        println!("{}", t!("cli.text.cards"));
        for c in &cards {
            print_card(c, cfg);
        }
    }
    if !cfg.known_cards.is_empty() {
        println!("{}", t!("cli.text.known_title"));
        for k in &cfg.known_cards {
            println!(
                "{}",
                t!(
                    "cli.text.known_item",
                    label = k.label,
                    serial = format_serial(k.volume_serial),
                    added = k.added_at,
                )
            );
        }
    }
    Ok(())
}

/// 解析 `1A2B-3C4D` 或 `1A2B3C4D` 形式的卷序列号。
fn parse_serial(s: &str) -> Result<u32> {
    let hex: String = s.trim().chars().filter(|c| *c != '-').collect();
    u32::from_str_radix(&hex, 16)
        .ok()
        .filter(|_| hex.len() == 8)
        .with_context(|| t!("cli.text.bad_serial", value = s))
}

fn print_card(c: &Card, cfg: &Config) {
    println!(
        "{}",
        t!(
            "cli.text.card_line",
            card = c.describe(),
            basis = c.basis_line()
        )
    );
    match scan::scan_card(&c.root, &ScanRules::for_card(c, cfg)) {
        Ok(s) => println!(
            "{}",
            t!(
                "cli.text.card_files",
                count = s.copyable_count(),
                size = human_bytes(s.copyable_bytes()),
            )
        ),
        Err(e) => println!("{}", t!("cli.text.card_scan_failed", error = e)),
    }
}

/// `dev classify`：固定格式（制表符分隔）：分类代码、卡上路径、匹配到的本地路径。
fn cmd_classify(
    cfg: &Config,
    paths: &AppPaths,
    card_dir: &Path,
    root: &Path,
    summary: bool,
) -> Result<()> {
    let platform: Arc<dyn Platform> = Arc::from(cardcopy_platform::system());
    let card = card::virtual_card(card_dir, cfg)?;
    let scanned = plan::scan_for_copy(&card, &ScanRules::from_config(cfg), platform.as_ref())?;
    let cancel = AtomicBool::new(false);
    let files =
        grouping::analyze_files(&card, &scanned, platform.as_ref(), &mut |_, _| {}, &cancel)?;
    let index = IndexService::start(
        &paths.data_dir,
        root,
        Arc::clone(&platform),
        IndexOptions {
            watch: false,
            ..Default::default()
        },
        |_| {},
    );
    // 出错或根目录不可用时不再等：分类结果会标明不完整。
    index.wait_for(Duration::from_secs(3600), |s| {
        matches!(
            s.state,
            IndexState::Ready | IndexState::Error | IndexState::Unavailable
        )
    });
    let result = classify::classify(&ClassifyInput {
        card: &card,
        files: &files,
        index: Some(&index),
        data_dir: &paths.data_dir,
        records: &RecordCache::default(),
        platform: platform.as_ref(),
        cancel: &cancel,
    })?;
    if !summary {
        for f in &result.files {
            let matches: Vec<&str> = f.matches.iter().map(|m| m.rel.as_str()).collect();
            println!("{}\t{}\t{}", f.category.code(), f.rel, matches.join("\t"));
        }
    }
    for category in Category::ALL {
        let (count, bytes) = result.total(category);
        println!("total\t{}\tfiles={count}\tbytes={bytes}", category.code());
    }
    let reasons: Vec<&str> = result.incomplete.iter().map(|i| i.code).collect();
    println!(
        "complete={}\t{}\tcandidates={}\tlocal_bytes_read={}",
        result.complete(),
        reasons.join(","),
        result.stats.candidates,
        result.stats.bytes_read
    );
    Ok(())
}

/// `dev media`：输出是给开发和测试看的固定格式（制表符分隔），不随界面语言变化。
/// `dev focus`：只读地分析一个文件夹里的照片（不进缓存），一行一个文件。
fn cmd_focus(dir: &Path) -> Result<()> {
    use cardcopy_core::focus::{self, LEVEL_LOOSE, LEVEL_STANDARD, LEVEL_STRICT};
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| dir.display().to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    println!("file\tscore\tsharpness\tloose\tstandard\tstrict\tunsure");
    for path in files {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let kind = MediaKind::of_name(&name);
        if !matches!(kind, MediaKind::Jpeg | MediaKind::Raw) {
            continue;
        }
        match focus::analyze_file(&path, kind) {
            Ok(o) => println!(
                "{name}\t{}\t{}\t{}\t{}\t{}\t{}",
                o.score.map_or("-".into(), |s| format!("{s:.3}")),
                o.score
                    .map_or("-".into(), |s| focus::sharpness(s).to_string()),
                o.class(LEVEL_LOOSE).as_str(),
                o.class(LEVEL_STANDARD).as_str(),
                o.class(LEVEL_STRICT).as_str(),
                o.unsure.as_deref().unwrap_or("-")
            ),
            Err((code, detail)) => println!("{name}\t-\t-\t-\t-\t-\t{code} {detail}"),
        }
    }
    Ok(())
}

fn cmd_media(cfg: &Config, dir: &std::path::Path, tz: Option<&str>, summary: bool) -> Result<()> {
    let platform = cardcopy_platform::system();
    let card = card::virtual_card(dir, cfg)?;
    let scanned = plan::scan_for_copy(&card, &ScanRules::from_config(cfg), platform.as_ref())?;
    let cancel = AtomicBool::new(false);
    let files =
        grouping::analyze_files(&card, &scanned, platform.as_ref(), &mut |_, _| {}, &cancel)?;
    let bytes_read: u64 = files.iter().map(|f| f.info.bytes_read).sum();
    let settings = TimeSettings {
        tz: DisplayTz::parse(tz)?,
        ..Default::default()
    };
    let grouped = Grouping::new(files, settings);
    if !summary {
        for (i, f) in grouped.files().iter().enumerate() {
            let recorded = f.info.capture.as_ref().map(|c| {
                format!(
                    "{}{}",
                    c.naive.format("%Y-%m-%dT%H:%M:%S%.f"),
                    c.offset.map(timeline::format_offset).unwrap_or_default()
                )
            });
            let local = grouped.file_time(i).map(|t| t.local.to_string());
            println!(
                "{}\t{}\t{}\t{}\t{}\t{}",
                f.rel,
                f.info.kind.as_str(),
                recorded.as_deref().unwrap_or("-"),
                local.as_deref().unwrap_or("-"),
                grouped.cameras()[grouped.camera_of(i)].label,
                f.info.missing.map_or("", |m| m.code()),
            );
        }
    }
    println!("files={} bytes_read={bytes_read}", grouped.files().len());
    for s in grouped.summaries(&|_| false) {
        println!(
            "group\t{}\tfiles={}\tshots={}\t{} .. {}\tgaps={}",
            s.date.map(|d| d.to_string()).unwrap_or_default(),
            s.files,
            s.shots,
            s.start.map(|t| t.to_string()).unwrap_or_default(),
            s.end.map(|t| t.to_string()).unwrap_or_default(),
            grouped.gaps(s.group.id).len(),
        );
    }
    println!(
        "unknown_time_files={}",
        grouped.totals(&|_| false).unassigned_files
    );
    Ok(())
}

fn cmd_watch(cfg: &Config) -> Result<()> {
    let platform = cardcopy_platform::system();
    let mut det = Detector::new();
    println!(
        "{}",
        t!("cli.text.watching", interval = cfg.poll_interval_ms)
    );
    loop {
        match platform.list_volumes() {
            Ok(vols) => {
                for ev in det.update(card::detect_cards(&vols, cfg)) {
                    match ev {
                        CardEvent::Inserted(c) => print_card(&c, cfg),
                        CardEvent::Removed(c) => {
                            println!("{}", t!("cli.text.removed", root = c.root.display()))
                        }
                    }
                }
            }
            Err(e) => tracing::warn!("{}", t!("cli.text.list_volumes_error", error = e)),
        }
        std::thread::sleep(Duration::from_millis(cfg.poll_interval_ms));
    }
}

struct CopyArgs {
    drive: Option<String>,
    virtual_dir: Option<PathBuf>,
    project: String,
    date: Option<String>,
    root: Option<PathBuf>,
    append: bool,
    skip_unknown: bool,
}

/// 屏幕上最多逐条列出多少项（完整清单在校验清单文件里）。
const LIST_LIMIT: usize = 50;

/// 打印不拷贝 / 不认识的清单。
fn print_items(title: String, items: &[(&str, String)]) {
    println!("{title}");
    for (file, note) in items.iter().take(LIST_LIMIT) {
        println!("{}", t!("cli.item", file = file, reason = note));
    }
    if items.len() > LIST_LIMIT {
        println!("{}", t!("cli.more", count = items.len() - LIST_LIMIT));
    }
}

/// 配置里选的存储根目录；现在不能写入就带着原因报错（和界面版用同一套认盘规则）。
fn configured_root(cfg: &Config, platform: &dyn Platform) -> Result<PathBuf> {
    let Some(choice) = cfg.copy_choice() else {
        bail!(t!("cli.text.no_root"));
    };
    let Some((name, resolved)) = presets::resolve_choice(cfg, &choice, platform) else {
        bail!(t!("storage.refused.no_root"));
    };
    if let Some((_, message)) = resolved.refusal(&name) {
        bail!(message);
    }
    resolved
        .path
        .ok_or_else(|| anyhow::anyhow!(t!("storage.refused.no_root")))
}

fn cmd_mark(
    cfg: &Config,
    paths: &AppPaths,
    file: &Path,
    rating: Option<i8>,
    label: Option<String>,
) -> Result<()> {
    if rating.is_some_and(|r| !(-1..=5).contains(&r)) {
        bail!(t!("mark.error.bad_request"));
    }
    let file = std::path::absolute(file)?;
    let platform = cardcopy_platform::system();
    let cards = card::detect_cards(&platform.list_volumes()?, cfg);

    if let Some(code) = write_lock::on_card(&file, &cards, platform.as_ref()) {
        bail!(cardcopy_core::i18n::tr(code, &[]));
    }
    let change = MarkEdit {
        rating: rating.map_or(Change::Keep, |r| Change::Set(r.to_string())),
        label: match label {
            None => Change::Keep,
            Some(l) if l.is_empty() => Change::Remove,
            Some(l) => Change::Set(l),
        },
    };
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let kind = MediaKind::of_name(&name);
    let roots: Vec<PathBuf> = cfg.copy_root_hint().into_iter().collect();
    let written = if kind == MediaKind::Video {
        tagging::video::write(&paths.data_dir, &file, &change)
    } else {
        Tagger {
            platform: platform.as_ref(),
            data_dir: &paths.data_dir,
            storage_roots: &roots,
            copy_algorithms: RecordSet::load(&paths.data_dir)?.copy_algorithms(),
            fault: None,
        }
        .write(&file, kind, &change)
    }
    .map_err(|e| anyhow::anyhow!(e.message()))?;
    println!(
        "{}",
        t!(
            "cli.dev.marked",
            path = written.target.display(),
            changed = written.changed
        )
    );
    Ok(())
}

fn cmd_copy(cfg: &Config, paths: &AppPaths, args: CopyArgs) -> Result<ExitCode> {
    let CopyArgs {
        drive,
        virtual_dir,
        project,
        date,
        root,
        append,
        skip_unknown,
    } = args;
    let project = project.as_str();
    let platform = cardcopy_platform::system();
    let card = match (drive, virtual_dir) {
        (_, Some(dir)) => card::virtual_card(&dir, cfg)?,
        (Some(drive), None) => find_card(platform.as_ref(), cfg, &drive)?,
        (None, None) => unreachable!("clap requires exactly one of --card / --virtual"),
    };
    let date = match date {
        Some(d) => naming::parse_date(&d)?,
        None => naming::today(),
    };
    let root = match root {
        Some(r) => r,
        None => configured_root(cfg, platform.as_ref())?,
    };
    config::validate_root(&root)?;

    let plan = target::plan_target(&root, date, project)?;
    println!("{}", t!("cli.text.target", path = plan.path.display()));
    tracing::info!(
        "{}",
        if append {
            t!(
                "cli.text.user_choice_append",
                project = project,
                date = date,
                path = plan.path.display()
            )
        } else {
            t!(
                "cli.text.user_choice",
                project = project,
                date = date,
                path = plan.path.display()
            )
        }
    );
    let mut opts = ImportOptions::from_config(cfg, &paths.data_dir);
    if skip_unknown {
        // 清单在开始拷贝前打印出来。
        opts.unknown_policy = UnknownPolicy::Skip { reviewed: None };
    }
    // 先扫描再建文件夹：同名文件夹的检查仍然先做。
    if plan.exists && !append {
        target::create_target(&plan, append)?;
    }
    let scanned = plan::scan_for_copy(&card, &opts.rules, platform.as_ref())?;
    let unknown: Vec<(&str, String)> = scanned
        .result
        .unknown()
        .map(|f| (f.rel.as_str(), human_bytes(f.size)))
        .collect();
    if !unknown.is_empty() {
        print_items(t!("cli.unknown_title", count = unknown.len()), &unknown);
    }
    let project_dir = plan.path.clone();
    let copy_plan = scanned.into_plan(vec![project_dir], &opts, |_| Assign::Target(0))?;
    if !copy_plan.excluded.is_empty() {
        let items: Vec<(&str, String)> = copy_plan
            .excluded
            .iter()
            .map(|x| (x.rel.as_str(), x.reason()))
            .collect();
        print_items(t!("cli.excluded_title", count = items.len()), &items);
    }
    if !copy_plan.items.is_empty() {
        target::create_target(&plan, append)?;
    } else if !plan.exists {
        bail!(t!("plan.nothing_to_copy"));
    }
    let tty = std::io::stderr().is_terminal();
    let mut on_event = |e: &ImportEvent| match e {
        ImportEvent::Progress(p) if tty => {
            let label = match p.phase {
                Phase::Copying => t!("cli.text.phase_copy"),
                Phase::Verifying => t!("cli.text.phase_verify"),
                _ => String::new(),
            };
            let pct = if p.bytes_total > 0 {
                p.bytes_done as f64 * 100.0 / p.bytes_total as f64
            } else {
                100.0
            };
            let eta = p.eta_secs.map(fmt_secs).unwrap_or_else(|| "--:--".into());
            eprint!(
                "\r[{label}] {}/{} {pct:5.1}% {}/s {}  {:<40.40}",
                p.files_done,
                p.files_total,
                human_bytes(p.bytes_per_sec as u64),
                t!("cli.text.eta", eta = eta),
                p.current_file
            );
            let _ = std::io::stderr().flush();
        }
        ImportEvent::PhaseStarted(Phase::Verifying | Phase::Finishing) if tty => eprintln!(),
        _ => {}
    };
    // 拷贝期间不让电脑自动睡眠。
    let _awake = cardcopy_platform::KeepAwake::new();
    let report = run_import(
        &card,
        &copy_plan,
        &opts,
        platform.as_ref(),
        &mut on_event,
        &AtomicBool::new(false),
    )?;

    println!(
        "{}",
        t!(
            "cli.text.summary",
            files = report.source_files,
            size = human_bytes(report.source_bytes),
            copied = report.count(cardcopy_core::import::FileAction::Copied),
            identical = report.count(cardcopy_core::import::FileAction::SkippedIdentical),
            resumed = report.count(cardcopy_core::import::FileAction::Resumed),
            verified = report.count(cardcopy_core::import::FileAction::AlreadyVerified),
            failed = report.failures.len(),
        )
    );
    println!(
        "{}",
        t!("cli.manifest", path = report.manifest_path.display())
    );
    if report.all_verified() {
        println!("{}", t!("cli.text.verify_ok"));
        Ok(ExitCode::SUCCESS)
    } else {
        println!("{}", t!("cli.text.verify_failed"));
        for f in &report.failures {
            println!("{}", t!("cli.item", file = f.source, reason = f.reason));
        }
        println!("{}", t!("cli.text.retry_hint"));
        Ok(ExitCode::from(EXIT_VERIFY_FAILED))
    }
}

/// 按盘符找到已识别的素材卡。
fn find_card(platform: &dyn Platform, cfg: &Config, drive: &str) -> Result<Card> {
    let letter = drive
        .trim()
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .with_context(|| t!("cli.text.bad_drive", value = drive))?;
    let vols = platform
        .list_volumes()
        .with_context(|| t!("cli.text.list_volumes_failed"))?;
    let root = PathBuf::from(format!("{letter}:\\"));
    if let Some(v) = vols.iter().find(|v| v.root == root)
        && v.is_system
    {
        bail!(t!("cli.text.system_drive", letter = letter));
    }
    card::detect_cards(&vols, cfg)
        .into_iter()
        .find(|c| c.root == root)
        .with_context(|| {
            t!(
                "cli.text.not_a_card",
                letter = letter,
                path = Path::new(&format!("{letter}:\\")).display()
            )
        })
}

fn fmt_secs(s: f64) -> String {
    let s = s.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
