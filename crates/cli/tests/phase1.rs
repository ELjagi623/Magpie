//! 阶段 1 验收（命令行端到端）：虚拟卡「检测 → 拷贝 → 校验」、中途杀进程再运行能续传、
//! 同名文件夹不会覆盖。

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use cardcopy_core::i18n::{Lang, tr_in};

/// 新配置默认英文（P12）：子进程的输出按英文词条核对，不依赖本测试进程的当前语言。
fn en(key: &str) -> String {
    tr_in(Lang::En, key, &[])
}

/// 英文词条里第一个占位符之前的部分。
fn en_head(key: &str) -> String {
    en(key).split('{').next().unwrap().to_string()
}

fn bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cardcopy"));
    c.env_remove("CARDCOPY_HOME")
        .env_remove("CARDCOPY_DEBUG_CHUNK_DELAY_MS");
    c
}

fn run(home: &Path, args: &[&str]) -> Output {
    bin()
        .arg("--home")
        .arg(home)
        .args(args)
        .output()
        .expect("启动 cardcopy 失败")
}

fn ok(out: &Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "失败：{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let root = tmp.path().join("Photos");
        // 第二轮 P6：存储根目录不存在时软件从不创建它，测试里先建好。
        std::fs::create_dir(&root).unwrap();
        Env {
            home,
            root,
            _tmp: tmp,
        }
    }

    fn make_card(&self, name: &str, extra: &[&str]) -> PathBuf {
        let dir = self.home.parent().unwrap().join(name);
        let mut args = vec!["make-virtual-card", dir.to_str().unwrap()];
        args.extend_from_slice(extra);
        ok(&run(&self.home, &args));
        dir
    }

    fn copy_args<'a>(&'a self, card: &'a Path, extra: &[&'a str]) -> Vec<&'a str> {
        let mut v = vec![
            "copy",
            "--virtual",
            card.to_str().unwrap(),
            "--project",
            "Dt.Walk",
            "--date",
            "2026-10-1",
            "--root",
            self.root.to_str().unwrap(),
        ];
        v.extend_from_slice(extra);
        v
    }

    fn project(&self) -> PathBuf {
        self.root.join("2026.10.1 - Dt.Walk")
    }
}

/// 续传日志（在数据目录里）的总行数。
fn journal_lines(home: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(home.join("data").join("journals")) else {
        return 0;
    };
    rd.filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".jsonl"))
        .map(|e| {
            std::fs::read_to_string(e.path())
                .unwrap_or_default()
                .lines()
                // 日志里还有任务和文件夹的归属记录，这里只数拷完的文件。
                .filter(|l| l.contains(r#""t":"copied""#))
                .count()
        })
        .sum()
}

fn count_files(dir: &Path, pred: &dyn Fn(&str) -> bool) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            n += count_files(&p, pred);
        } else if pred(&p.file_name().unwrap().to_string_lossy()) {
            n += 1;
        }
    }
    n
}

#[test]
fn copy_virtual_card_and_verify() {
    let env = Env::new();
    let card = env.make_card(
        "card",
        &[
            "--photos",
            "5",
            "--photo-kb",
            "64",
            "--videos",
            "1",
            "--video-mb",
            "1",
        ],
    );
    let out = ok(&run(&env.home, &env.copy_args(&card, &[])));
    assert!(out.contains(&en("cli.text.verify_ok")), "{out}");
    assert!(env.project().join("DSC00001.ARW").exists());
    // 清单在数据目录里；项目文件夹里没有软件文件。
    assert!(out.contains(&en_head("cli.manifest")), "{out}");
    let manifests = env.home.join("data").join("manifests");
    assert_eq!(count_files(&manifests, &|n| n.ends_with(".json")), 1);
    assert!(!env.project().join("manifest.json").exists());
    assert!(!env.project().join(".cardcopy").exists());
}

#[test]
fn existing_folder_is_not_touched_without_append() {
    let env = Env::new();
    let a = env.make_card("a", &["--photos", "3", "--videos", "0"]);
    let b = env.make_card("b", &["--photos", "3", "--videos", "0", "--seed", "9"]);
    ok(&run(&env.home, &env.copy_args(&a, &[])));
    let original = std::fs::read(env.project().join("DSC00001.ARW")).unwrap();

    let out = run(&env.home, &env.copy_args(&b, &[]));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains(&en_head("error.target_exists")));

    let out = ok(&run(&env.home, &env.copy_args(&b, &["--append"])));
    assert!(out.contains(&en("cli.text.verify_ok")), "{out}");
    assert_eq!(
        std::fs::read(env.project().join("DSC00001.ARW")).unwrap(),
        original
    );
    assert!(env.project().join("DSC00001_1.ARW").exists());
}

#[test]
fn killed_midway_then_resumes() {
    let env = Env::new();
    // 60 张照片（RAW 1MB + JPG 256KB），每个数据块后暂停 25ms，整个拷贝约 3 秒。
    let card = env.make_card(
        "card",
        &["--photos", "60", "--photo-kb", "1024", "--videos", "0"],
    );
    let mut child = bin()
        .arg("--home")
        .arg(&env.home)
        .args(env.copy_args(&card, &[]))
        .env("CARDCOPY_DEBUG_CHUNK_DELAY_MS", "25")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(30);
    while journal_lines(&env.home) < 20 {
        assert!(Instant::now() < deadline, "等待拷贝开始超时");
        assert!(
            child.try_wait().unwrap().is_none(),
            "拷贝结束得太快，没能在中途杀掉"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    child.kill().unwrap(); // 等同任务管理器「结束进程」
    child.wait().unwrap();
    let done_before = journal_lines(&env.home);
    assert!(
        done_before < 132,
        "进程应在中途被杀（已完成 {done_before}）"
    );

    let out = ok(&run(&env.home, &env.copy_args(&card, &["--append"])));
    assert!(out.contains(&en("cli.text.verify_ok")), "{out}");
    // 摘要行（英文）：「…, {identical} identical already there, {resumed} resumed, …」。
    let resumed: usize = out
        .split(" resumed,")
        .next()
        .and_then(|s| s.rsplit(' ').next())
        .and_then(|s| s.trim().parse().ok())
        .expect("输出中应有续传数量");
    assert!(
        resumed >= 20,
        "已完成的文件应跳过而不是重拷：续传 {resumed}\n{out}"
    );
    assert_eq!(
        count_files(&env.project(), &|n| n.ends_with(".cardcopy-part")),
        0
    );
    assert_eq!(
        count_files(&env.project(), &|n| n.contains("_1.")),
        0,
        "续传不应产生重复副本"
    );
    assert_eq!(count_files(&env.project(), &|_| true), 132);
    assert!(!env.project().join(".cardcopy").exists());
}

#[test]
fn skip_unknown_lists_files_and_leaves_them_out() {
    let env = Env::new();
    let card = env.make_card("card", &["--photos", "2", "--videos", "0"]);
    std::fs::write(card.join("README.TXT"), "x").unwrap();
    std::fs::create_dir_all(card.join("FFDB")).unwrap();
    std::fs::write(card.join("FFDB").join("FFXFER.DAT"), "fuji").unwrap();

    let out = ok(&run(&env.home, &env.copy_args(&card, &["--skip-unknown"])));
    assert!(out.contains(&en("cli.text.verify_ok")), "{out}");
    assert!(
        out.contains("README.TXT") && out.contains("FFDB/FFXFER.DAT"),
        "{out}"
    );
    assert!(!env.project().join("README.TXT").exists());
    assert!(!env.project().join("FFDB").exists());

    // 默认一起拷贝。
    let out = ok(&run(&env.home, &env.copy_args(&card, &["--append"])));
    assert!(out.contains(&en("cli.text.verify_ok")), "{out}");
    assert!(env.project().join("README.TXT").exists());
    assert!(!env.project().join("FFDB").exists());
}
