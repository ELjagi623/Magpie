//! 阶段 3（命令行）：remember / forget 的安全默认行为。
//! 登记真实卷的完整流程在 core 的 tests/phase3.rs 中用模拟平台覆盖；这里不触碰本机的真实磁盘。

use std::process::{Command, Output};

fn run(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cardcopy"))
        .arg("--home")
        .arg(home)
        .args(args)
        .env_remove("CARDCOPY_HOME")
        .output()
        .unwrap()
}

#[test]
fn folder_on_system_disk_is_not_remembered() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let folder = tmp.path().join("photos");
    std::fs::create_dir_all(&folder).unwrap();
    let out = run(&home, &["remember", folder.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // 新配置默认英文（P12）：按英文词条核对子进程的输出。
    // 词条里路径前后的固定部分都要在（路径本身可能被规范化，不逐字比较）。
    let text = cardcopy_core::i18n::tr_in(
        cardcopy_core::i18n::Lang::En,
        "cli.text.one_time_folder",
        &[("path", &"\u{0}")],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for part in text.split('\u{0}').filter(|p| !p.trim().is_empty()) {
        assert!(stdout.contains(part), "{part:?}\n{stdout}");
    }
    let cfg = std::fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(
        !cfg.contains("[[known_cards]]"),
        "不应写入任何已记住的卡：\n{cfg}"
    );
}

#[test]
fn forget_unknown_or_malformed_serial_fails() {
    let tmp = tempfile::tempdir().unwrap();
    for serial in ["1A2B-3C4D", "xyz", "1234"] {
        let out = run(tmp.path(), &["forget", serial]);
        assert!(!out.status.success(), "{serial}");
    }
}
