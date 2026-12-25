//! 阶段 0 验收：能启动、写出日志文件、读取/保存配置。

use std::path::Path;
use std::process::{Command, Output};

use cardcopy_core::i18n::{Lang, tr_in};

/// 新配置默认英文（P12）：子进程的输出按英文词条核对，不依赖本测试进程的当前语言。
fn en(key: &str) -> String {
    tr_in(Lang::En, key, &[])
}

/// 英文词条里第一个占位符之前的部分。
fn en_head(key: &str) -> String {
    en(key).split('{').next().unwrap().to_string()
}

fn cardcopy(home: &Path, args: &[&str]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_cardcopy"))
        .arg("--home")
        .arg(home)
        .args(args)
        .env_remove("CARDCOPY_HOME")
        .output()
        .expect("启动 cardcopy 失败");
    assert!(
        out.status.success(),
        "cardcopy {args:?} 失败：\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn starts_writes_log_and_creates_config() {
    let home = tempfile::tempdir().unwrap();
    let out = cardcopy(home.path(), &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(&en("cli.text.root_none")), "{stdout}");
    assert!(home.path().join("config.toml").exists());

    let log = single_log(home.path());
    let started = tr_in(
        Lang::En,
        "cli.text.started",
        &[("version", &cardcopy_core::VERSION)],
    );
    assert!(log.contains("[INFO ]") && log.contains(&started), "{log}");
    assert!(log.contains(&en_head("config.log.created")), "{log}");
    assert!(log.contains(&en("cli.text.exit")), "{log}");
}

#[test]
fn set_root_is_saved_and_read_back() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("Photos");
    let root_str = root.to_str().unwrap();
    cardcopy(home.path(), &["config", "set-root", root_str]);

    let out = cardcopy(home.path(), &["info"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(&tr_in(Lang::En, "cli.text.root", &[("path", &root_str)])),
        "{stdout}"
    );

    let shown = cardcopy(home.path(), &["config", "show"]);
    // 第二轮 P6：旧的 default_root 字段换成 copy_root（预设或自定义路径）。
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(
        shown.contains("copy_root") && !shown.contains("default_root"),
        "{shown}"
    );

    let log = single_log(home.path());
    assert!(log.contains(&en_head("cli.text.root_set")), "{log}");
    let missing = tr_in(Lang::En, "cli.root_not_there_yet", &[("path", &root_str)]);
    assert!(log.contains("[WARN ]") && log.contains(&missing), "{log}");
}

#[test]
fn relative_root_is_rejected_and_config_untouched() {
    let home = tempfile::tempdir().unwrap();
    cardcopy(home.path(), &[]);
    let before = std::fs::read_to_string(home.path().join("config.toml")).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_cardcopy"))
        .arg("--home")
        .arg(home.path())
        .args(["config", "set-root", "relative\\dir"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(&en_head("config.check.root_not_absolute"))
    );

    let after = std::fs::read_to_string(home.path().join("config.toml")).unwrap();
    assert_eq!(before, after);
    assert!(single_log(home.path()).contains("[ERROR]"));
}

/// 读取日志目录中唯一的日志文件（测试在同一天内完成；跨零点时可能有两个，合并读取）。
fn single_log(home: &Path) -> String {
    let mut files: Vec<_> = std::fs::read_dir(home.join("logs"))
        .expect("应创建日志目录")
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "应写出日志文件");
    for f in &files {
        let name = f.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("cardcopy-") && name.ends_with(".log"),
            "日志文件名不符：{name}"
        );
    }
    files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect()
}
