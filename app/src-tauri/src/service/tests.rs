//! AppService 的自动化测试：按前端的调用顺序驱动，不需要启动窗口。

mod classify;
mod clearing;
mod copying;
mod cull;
mod focus;
mod grouping;
mod language;
mod marks;
mod presets;
mod removal;
mod structure;
mod viewer;

use super::*;
use cardcopy_core::fixture::{FakeCardSpec, generate_fake_card};
use cardcopy_core::logging::{LogLevel, LogOptions, build_layer};
use cardcopy_platform::mock::MockPlatform;
use serde_json::Value;
use std::time::Instant;
use tracing_subscriber::prelude::*;

/// 文字是不是这个词条（中文或英文任一种）生成的：词条里占位符之间的固定文字都出现在其中。
///
/// P12：后端给用户看的文字随界面语言变化，而 `language::language_default_and_switch` 会在
/// 同一个测试进程里切换语言（测试并行跑），所以其它测试只能断言稳定代码，或用这个函数
/// 「两种语言任一种」地核对文字，不能断言某一种语言的文字。
fn from_key(text: &str, key: &str) -> bool {
    [i18n::Lang::Zh, i18n::Lang::En].iter().any(|l| {
        i18n::tr_in(*l, key, &[])
            .split(['{', '}'])
            .step_by(2)
            .filter(|part| !part.trim().is_empty())
            .all(|part| text.contains(part))
    })
}

/// 整句就是这个词条（不带参数）的中文或英文写法。
fn is_text(text: &str, key: &str) -> bool {
    [i18n::Lang::Zh, i18n::Lang::En]
        .iter()
        .any(|l| i18n::tr_in(*l, key, &[]) == text)
}

#[derive(Default)]
struct CaptureSink(Mutex<Vec<(String, Value)>>);

impl EventSink for CaptureSink {
    fn emit_json(&self, event: &str, payload: Value) {
        lock(&self.0).push((event.to_string(), payload));
    }
}

impl CaptureSink {
    fn events(&self, name: &str) -> Vec<Value> {
        lock(&self.0)
            .iter()
            .filter(|(e, _)| e == name)
            .map(|(_, v)| v.clone())
            .collect()
    }

    /// 等到出现满足条件的事件（最多 30 秒）。
    fn wait_for(&self, name: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(v) = self.events(name).into_iter().find(|v| pred(v)) {
                return v;
            }
            assert!(Instant::now() < deadline, "等待事件 {name} 超时");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Env {
    tmp: tempfile::TempDir,
    sink: Arc<CaptureSink>,
    platform: Arc<MockPlatform>,
    svc: Arc<AppService>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::in_dir(tmp.path().join("home"));
    let sink = Arc::new(CaptureSink::default());
    let platform = Arc::new(MockPlatform::new());
    let svc = AppService::new(paths, Config::default(), platform.clone(), sink.clone());
    Env {
        tmp,
        sink,
        platform,
        svc,
    }
}

impl Env {
    fn fake_card(&self, name: &str, photos: usize, photo_bytes: usize) -> PathBuf {
        let dir = self.tmp.path().join(name);
        let spec = FakeCardSpec {
            photos,
            photo_bytes,
            videos: 0,
            ..Default::default()
        };
        generate_fake_card(&dir, &spec).unwrap();
        dir
    }

    fn set_root(&self) -> PathBuf {
        let root = self.tmp.path().join("Photos");
        // 第二轮 P6：存储根目录不存在时软件从不创建它。
        std::fs::create_dir_all(&root).unwrap();
        self.svc.set_default_root(root.to_str().unwrap()).unwrap();
        root
    }

    fn finished(&self) -> Value {
        self.sink.wait_for(events::IMPORT_FINISHED, |_| true)
    }
}

#[test]
fn first_run_has_no_root_and_root_is_persisted() {
    let e = env();
    assert!(e.svc.init_state().default_root.is_none());
    assert!(e.svc.set_default_root("relative\\dir").is_err());
    let root = e.set_root();
    assert_eq!(
        e.svc.init_state().default_root.unwrap(),
        root.display().to_string()
    );
    let (saved, _) = ConfigStore::new(e.tmp.path().join("home").join("config.toml"))
        .load()
        .unwrap();
    // 第二轮 P6：配置里改记为「直接选的文件夹」（连同它所在盘的身份）。
    assert_eq!(saved.default_root, None);
    assert!(
        matches!(&saved.copy_root, Some(cardcopy_core::config::RootChoice::Custom { path, .. }) if *path == root),
        "{:?}",
        saved.copy_root
    );
}

#[test]
fn preview_shows_folder_name_and_exists_flag() {
    let e = env();
    assert!(
        !e.svc.preview_target("A", "2026-10-1").ok,
        "未设置根目录时不能预览"
    );
    let root = e.set_root();
    let p = e.svc.preview_target("Dt.Walk", "2026-10-1");
    assert!(p.ok && !p.exists);
    assert_eq!(p.folder_name.as_deref(), Some("2026.10.1 - Dt.Walk"));
    std::fs::create_dir_all(root.join("2026.10.1 - Dt.Walk")).unwrap();
    assert!(e.svc.preview_target("Dt.Walk", "2026-10-1").exists);
    let bad = e.svc.preview_target(":::", "2026-10-1");
    assert!(!bad.ok && bad.error.is_some());
    assert!(!e.svc.preview_target("A", "2026-13-1").ok);
    assert!(!e.svc.preview_target("  ", "2026-10-1").ok);
}

#[test]
fn detected_card_appears_with_stats_and_disappears() {
    let e = env();
    let dir = e.fake_card("sd", 3, 32 * 1024);
    e.platform
        .insert(MockPlatform::removable(&dir, "SONY", 0x1234));
    e.svc.poll_cards();
    let cards = e.svc.card_list();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].serial.as_deref(), Some("0000-1234"));
    assert_eq!(cards[0].drive_kind, Some("removable"));
    // 统计在后台完成后会再发一次 cards-changed。
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 6);

    e.platform.remove(&dir);
    e.svc.poll_cards();
    assert!(e.svc.card_list().is_empty());
    let last = e.sink.events(events::CARDS_CHANGED).pop().unwrap();
    assert!(last.as_array().unwrap().is_empty());
}

#[test]
fn full_copy_flow_like_the_ui() {
    let e = env();
    let root = e.set_root();
    let dir = e.fake_card("card", 5, 32 * 1024);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    assert!(
        e.svc.add_virtual_card(dir.to_str().unwrap()).is_err(),
        "不能重复添加"
    );

    e.svc
        .start_copy(&card.key, "Dt.Walk", "2026-10-1", false, None)
        .unwrap();
    let f = e.finished();
    assert_eq!(f["completed"], true, "{f}");
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    assert_eq!(f["report"]["copied"], 11);
    // 清单在数据目录里，项目文件夹里没有任何软件文件。
    let project = root.join("2026.10.1 - Dt.Walk");
    assert!(!project.join("manifest.json").exists());
    assert!(!project.join(".cardcopy").exists());
    let manifest = PathBuf::from(f["report"]["manifest_path"].as_str().unwrap());
    assert!(manifest.starts_with(e.tmp.path().join("home").join("data").join("manifests")));
    assert!(manifest.is_file());
    let phases: Vec<_> = e
        .sink
        .events(events::IMPORT_EVENT)
        .into_iter()
        .filter(|v| v["kind"] == "phase")
        .map(|v| v["phase"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(phases, ["scanning", "copying", "verifying", "finishing"]);
    assert!(!e.svc.job_running());

    // 同名文件夹已存在：不选「追加」会被拒绝，选了才继续。
    let err = e
        .svc
        .start_copy(&card.key, "Dt.Walk", "2026-10-1", false, None)
        .unwrap_err();
    assert!(from_key(&err, "error.target_exists"), "{err}");
    lock(&e.sink.0).clear();
    e.svc
        .start_copy(&card.key, "Dt.Walk", "2026-10-1", true, None)
        .unwrap();
    let f = e.finished();
    assert_eq!(f["report"]["already_verified"], 11, "{f}");
}

#[test]
fn second_job_is_rejected_and_cancel_works() {
    let e = env();
    e.set_root();
    // 足够大，保证取消时还没拷完。
    let dir = e.fake_card("big", 150, 2 * 1024 * 1024);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.svc
        .start_copy(&card.key, "Big", "2026-10-1", false, None)
        .unwrap();
    assert!(
        e.svc
            .start_copy(&card.key, "Other", "2026-10-1", false, None)
            .is_err()
    );
    e.sink
        .wait_for(events::IMPORT_EVENT, |v| v["phase"] == "copying");
    e.svc.cancel_copy().unwrap();
    let f = e.finished();
    assert_eq!(f["cancelled"], true, "{f}");
    assert!(!e.svc.job_running());
}

#[test]
fn unknown_card_key_is_rejected() {
    let e = env();
    e.set_root();
    assert!(
        e.svc
            .start_copy("nope", "A", "2026-10-1", false, None)
            .is_err()
    );
    assert!(!e.svc.job_running());
}

#[test]
fn logs_are_numbered_buffered_and_forwarded() {
    let e = env();
    let (layer, hub) = build_layer(&LogOptions {
        dir: None,
        console: false,
        min_level: LogLevel::Info,
    })
    .unwrap();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    tracing::info!("启动前的日志");
    e.svc.start_log_forwarder(&hub);
    tracing::warn!("实时日志");

    let live = e.sink.wait_for(events::LOG, |v| v["message"] == "实时日志");
    assert_eq!(live["level"], "WARN");
    assert!(
        e.sink
            .events(events::LOG)
            .iter()
            .all(|v| v["message"] != "启动前的日志"),
        "启动前的日志只进缓冲，由前端主动拉取"
    );
    let recent = e.svc.recent_logs();
    assert_eq!(recent[0].message, "启动前的日志");
    assert!(recent.windows(2).all(|w| w[0].seq < w[1].seq));
}

// ---------- 阶段 3：手动添加与设置 ----------

fn rule(name: &str, path: &str) -> crate::dto::RuleDto {
    crate::dto::RuleDto {
        name: name.into(),
        path: path.into(),
        enabled: true,
    }
}

fn settings_input(e: &Env) -> SettingsInput {
    let s = e.svc.get_settings();
    SettingsInput {
        default_root: s.default_root,
        layout: s.layout.into(),
        hash_algorithm: s.hash_algorithm.into(),
        detection_rules: s.detection_rules,
        management_rules: Some(s.management_rules),
        dng_sidecar: None,
        folder_templates: None,
        default_template: None,
    }
}

#[test]
fn manual_add_remembers_card_and_it_is_detected_after_restart() {
    let e = env();
    // 默认规则识别不了的卡。
    let dir = e.tmp.path().join("odd");
    std::fs::create_dir_all(dir.join("XYZCAM")).unwrap();
    std::fs::write(dir.join("XYZCAM/A.MOV"), b"x").unwrap();
    e.platform
        .insert(MockPlatform::removable(&dir, "XYZ", 0xABCD));
    e.svc.poll_cards();
    assert!(e.svc.card_list().is_empty());

    let r = e.svc.add_manual_card(dir.to_str().unwrap()).unwrap();
    assert!(r.remembered && r.newly_remembered && !r.fixed_disk);
    let cards = e.svc.card_list();
    assert_eq!(cards.len(), 1, "登记后立即出现在列表里");
    assert_eq!(cards[0].key, r.card_key);
    assert_eq!(cards[0].matched_by.len(), 1);
    assert!(
        is_text(&cards[0].matched_by[0], card::MATCHED_KNOWN),
        "{:?}",
        cards[0].matched_by
    );
    assert_eq!(e.svc.get_settings().known_cards[0].serial, "0000-ABCD");

    // 重复添加：不重复登记。
    let again = e.svc.add_manual_card(dir.to_str().unwrap()).unwrap();
    assert!(again.remembered && !again.newly_remembered);
    assert_eq!(e.svc.get_settings().known_cards.len(), 1);

    // 「重启」：用保存的配置新建服务，卡插着就能自动识别。
    let (saved, _) = ConfigStore::new(e.tmp.path().join("home").join("config.toml"))
        .load()
        .unwrap();
    let svc2 = AppService::new(
        AppPaths::in_dir(e.tmp.path().join("home")),
        saved,
        e.platform.clone(),
        e.sink.clone(),
    );
    svc2.poll_cards();
    assert_eq!(svc2.card_list().len(), 1);

    // 在设置里移除后，卡从列表消失。
    let s = svc2.forget_known_card(0xABCD, "XYZ").unwrap();
    assert!(s.known_cards.is_empty());
    assert!(svc2.card_list().is_empty());
}

#[test]
fn manual_add_of_fixed_disk_folder_is_one_time() {
    let e = env();
    let disk = e.tmp.path().join("D");
    let folder = disk.join("Backup");
    std::fs::create_dir_all(folder.join("DCIM")).unwrap();
    e.platform.insert(cardcopy_platform::VolumeInfo {
        kind: cardcopy_platform::DriveKind::Fixed,
        ..MockPlatform::removable(&disk, "DATA", 1)
    });
    let r = e.svc.add_manual_card(folder.to_str().unwrap()).unwrap();
    assert!(!r.remembered);
    assert!(
        e.svc.get_settings().known_cards.is_empty(),
        "不能记住固定硬盘"
    );
    let cards = e.svc.card_list();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].kind, "virtual");
    assert_eq!(cards[0].matched_by.len(), 1);
    assert!(
        is_text(&cards[0].matched_by[0], card::MATCHED_MANUAL_ONCE),
        "{:?}",
        cards[0].matched_by
    );
}

#[test]
fn manual_add_rejects_system_disk_root() {
    let e = env();
    let sys = e.tmp.path().join("C");
    std::fs::create_dir_all(&sys).unwrap();
    e.platform.insert(cardcopy_platform::VolumeInfo {
        is_system: true,
        ..MockPlatform::removable(&sys, "OS", 2)
    });
    let err = e.svc.add_manual_card(sys.to_str().unwrap()).unwrap_err();
    assert!(from_key(&err, "card.text.system_root"), "{err}");
    assert!(e.svc.get_settings().known_cards.is_empty());
}

#[test]
fn settings_are_validated_saved_and_applied() {
    let e = env();
    let root = e.set_root();
    let mut input = settings_input(&e);
    input.layout = "flat".into();
    input.hash_algorithm = "sha256".into();
    input
        .detection_rules
        .push(rule("  XYZ 相机 ", "\\XYZCAM\\"));
    let s = e.svc.save_settings(input).unwrap();
    assert_eq!(s.layout, "flat");
    assert_eq!(s.hash_algorithm, "sha256");
    let last = s.detection_rules.last().unwrap();
    assert_eq!(
        (last.name.as_str(), last.path.as_str()),
        ("XYZ 相机", "XYZCAM")
    );
    assert_eq!(s.default_root.as_deref(), Some(root.to_str().unwrap()));

    // 持久化
    let (saved, _) = ConfigStore::new(e.tmp.path().join("home").join("config.toml"))
        .load()
        .unwrap();
    assert_eq!(saved.layout, cardcopy_core::config::Layout::Flat);

    // 新规则立即生效
    let dir = e.tmp.path().join("xyz");
    std::fs::create_dir_all(dir.join("XYZCAM")).unwrap();
    e.platform.insert(MockPlatform::removable(&dir, "X", 3));
    e.svc.poll_cards();
    assert_eq!(e.svc.card_list()[0].matched_by, ["XYZ 相机"]);

    // 新设置用于下一次拷贝：平铺布局
    let card_dir = e.fake_card("flatcard", 2, 1024);
    let card = e.svc.add_virtual_card(card_dir.to_str().unwrap()).unwrap();
    e.svc
        .start_copy(&card.key, "Flat", "2026-10-1", false, None)
        .unwrap();
    let f = e.finished();
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    assert!(root.join("2026.10.1 - Flat").join("DSC00001.ARW").exists());
}

#[test]
fn invalid_settings_are_rejected_without_changing_anything() {
    let e = env();
    e.set_root();
    let before = e.svc.get_settings();
    let mut input = settings_input(&e);
    input.default_root = Some("relative".into());
    input.detection_rules.push(rule("", "../x"));
    input.detection_rules.push(rule("dup", "dcim"));
    let err = e.svc.save_settings(input).unwrap_err();
    assert_eq!(err.lines().count(), 4, "{err}");
    assert_eq!(e.svc.get_settings(), before, "校验失败时内存中的设置不变");
    let (saved, _) = ConfigStore::new(e.tmp.path().join("home").join("config.toml"))
        .load()
        .unwrap();
    assert_eq!(
        crate::dto::settings_dto(&saved),
        before,
        "文件中的设置也不变"
    );

    let mut bad = settings_input(&e);
    bad.layout = "nope".into();
    assert!(e.svc.save_settings(bad).is_err());
}

#[test]
fn disabling_a_rule_removes_card_from_list() {
    let e = env();
    let dir = e.fake_card("sd", 1, 1024);
    e.platform.insert(MockPlatform::removable(&dir, "SD", 4));
    e.svc.poll_cards();
    assert_eq!(e.svc.card_list().len(), 1);
    let mut input = settings_input(&e);
    for r in &mut input.detection_rules {
        r.enabled = false;
    }
    e.svc.save_settings(input).unwrap();
    assert!(e.svc.card_list().is_empty());
}

// ---------- 阶段 4：清卡 ----------

const SD_SERIAL: u32 = 0x5D5D_0001;

impl Env {
    /// 插入一张模拟读卡器卡并完成一次校验通过的拷贝，返回卡的 key。
    fn copied_sd(
        &self,
        vol: impl FnOnce(PathBuf) -> cardcopy_platform::VolumeInfo,
    ) -> (String, PathBuf) {
        self.set_root();
        let dir = self.fake_card("sd", 4, 8 * 1024);
        self.platform.insert(vol(dir.clone()));
        self.svc.poll_cards();
        let key = self.svc.card_list()[0].key.clone();
        self.svc
            .start_copy(&key, "Clear", "2026-10-1", false, None)
            .unwrap();
        let f = self.finished();
        assert_eq!(f["report"]["all_verified"], true, "{f}");
        lock(&self.sink.0).clear();
        (key, dir)
    }

    fn clear_finished(&self) -> Value {
        self.sink.wait_for(events::CLEAR_FINISHED, |_| true)
    }

    fn tweak_volume(&self, dir: &Path, f: impl FnOnce(&mut cardcopy_platform::VolumeInfo)) {
        let mut v = self
            .platform
            .list_volumes()
            .unwrap()
            .into_iter()
            .find(|v| v.root == dir)
            .unwrap();
        f(&mut v);
        self.platform.insert(v);
    }
}

fn sd(dir: PathBuf) -> cardcopy_platform::VolumeInfo {
    MockPlatform::removable(dir, "SD", SD_SERIAL)
}

fn count_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            if p.is_dir() { count_files(&p) } else { 1 }
        })
        .sum()
}

#[test]
fn nothing_to_clear_before_a_copy() {
    let e = env();
    for mode in ["delete", "format"] {
        let p = e.svc.prepare_clear(mode).unwrap();
        assert!(!p.allowed && p.reason.is_some());
        assert_eq!(p.reason_code, Some(clear::code::NOTHING_COPIED));
    }
    assert!(e.svc.start_clear("delete", true).is_err());
    assert!(e.svc.prepare_clear("wipe").is_err(), "未知方式");
}

#[test]
fn delete_files_then_eject() {
    let e = env();
    let (key, dir) = e.copied_sd(sd);
    let before = count_files(&dir); // 素材 + 系统垃圾目录里的 1 个文件

    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(p.allowed, "{p:?}");
    assert_eq!(p.file_count, 8); // 4 张照片 × (ARW + JPG)
    assert_eq!(p.serial.as_deref(), Some("5D5D-0001"));
    assert!(p.extra_warning.is_none());

    e.svc.start_clear("delete", false).unwrap();
    let f = e.clear_finished();
    assert_eq!(f["ok"], true, "{f}");
    assert_eq!(f["deleted"], 8);
    assert_eq!(f["can_eject"], true);
    assert_eq!(count_files(&dir), before - 8, "只删拷贝过的文件");
    assert!(!e.sink.events(events::CLEAR_PROGRESS).is_empty());
    // 清卡后重新统计：剩下的只有不拷贝的系统文件，素材数为 0。
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 0);
    assert_eq!(e.svc.card_list()[0].file_count, Some(0));

    // 清过之后不能再用同一次拷贝记录清卡。
    assert!(!e.svc.prepare_clear("delete").unwrap().allowed);

    e.svc.eject_card(&key).unwrap();
    assert!(e.svc.card_list().is_empty(), "弹出后从列表消失");
}

#[test]
fn folder_source_file_count_is_refreshed_after_clear() {
    let e = env();
    // 文件夹来源放在模拟的非系统卷上，才允许清卡。先「接上」这个卷再选根目录：选好之后
    // 同一路径上换了卷会被认作换了盘（第二轮 P6）。
    let dir = e.fake_card("folder", 3, 4 * 1024);
    e.platform
        .insert(MockPlatform::fixed(e.tmp.path(), "DATA", 0xDA7A));
    e.set_root();
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 6);
    e.svc
        .start_copy(&card.key, "F", "2026-10-1", false, None)
        .unwrap();
    assert_eq!(e.finished()["report"]["all_verified"], true);
    lock(&e.sink.0).clear();

    e.svc.start_clear("delete", false).unwrap();
    assert_eq!(e.clear_finished()["deleted"], 6);
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 0);
    assert_eq!(
        e.svc.card_list()[0].file_count,
        Some(0),
        "左侧列表的文件数要随之更新"
    );
}

#[test]
fn system_disk_and_swapped_card_are_refused_by_service() {
    let e = env();
    let (_, dir) = e.copied_sd(sd);
    let before = count_files(&dir);

    e.tweak_volume(&dir, |v| v.is_system = true);
    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(!p.allowed && p.reason.is_some());
    assert_eq!(p.reason_code, Some(clear::code::SYSTEM_DISK));
    assert_eq!(
        e.svc.start_clear("delete", true).unwrap_err().code,
        clear::code::SYSTEM_DISK
    );

    e.tweak_volume(&dir, |v| {
        v.is_system = false;
        v.serial ^= 1;
    });
    let p = e.svc.prepare_clear("format").unwrap();
    assert!(!p.allowed && p.reason.is_some());
    assert_eq!(p.reason_code, Some(clear::code::DIFFERENT_CARD));
    assert!(e.svc.start_clear("format", true).is_err());

    assert_eq!(count_files(&dir), before, "被拒绝时一个文件都不动");
    assert!(e.platform.formatted.lock().unwrap().is_empty());
}

#[test]
fn unverified_copy_cannot_be_cleared() {
    let e = env();
    e.copied_sd(sd);
    lock(&e.svc.last_copy).as_mut().unwrap().entries[0].verified = false;
    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(!p.allowed && p.reason.is_some());
    assert_eq!(p.reason_code, Some(clear::code::NOT_VERIFIED));
}

#[test]
fn local_disk_reader_needs_registration_and_acknowledgement() {
    let e = env();
    let (_, dir) = e.copied_sd(|d| MockPlatform::fixed(d, "SD", SD_SERIAL));
    // 未登记：拒绝
    assert!(!e.svc.prepare_clear("delete").unwrap().allowed);
    // 登记后：允许，但要勾选确认
    e.svc.add_manual_card(dir.to_str().unwrap()).unwrap();
    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(p.allowed && p.extra_warning.is_some(), "{p:?}");
    assert_eq!(
        e.svc.start_clear("delete", false).unwrap_err().code,
        clear::code::ACK_REQUIRED
    );
    e.svc.start_clear("delete", true).unwrap();
    assert_eq!(e.clear_finished()["ok"], true);
}

#[test]
fn quick_format_updates_remembered_fingerprint() {
    let e = env();
    let (_, dir) = e.copied_sd(sd);
    e.svc.add_manual_card(dir.to_str().unwrap()).unwrap();
    let p = e.svc.prepare_clear("format").unwrap();
    assert!(p.allowed, "{p:?}");
    assert_eq!(p.fs_type.as_deref(), Some("exFAT"));
    assert_eq!(
        p.file_count, 9,
        "格式化清除卡上全部文件（含系统目录里的 1 个）"
    );

    e.svc.start_clear("format", false).unwrap();
    let f = e.clear_finished();
    assert_eq!(f["ok"], true, "{f}");
    assert_eq!(f["fingerprint_updated"], true);
    assert_eq!(count_files(&dir), 0);
    let known = e.svc.get_settings().known_cards;
    assert_eq!(known.len(), 1);
    assert_eq!(
        Some(known[0].serial.clone()),
        f["new_serial"].as_str().map(String::from)
    );
    // 新指纹仍能被识别
    assert_eq!(e.svc.card_list().len(), 1);
}

#[test]
fn format_failure_is_reported() {
    let e = env();
    let (_, dir) = e.copied_sd(sd);
    *e.platform.fail_format.lock().unwrap() = Some(std::io::ErrorKind::Interrupted);
    let before = count_files(&dir);
    e.svc.start_clear("format", false).unwrap();
    let f = e.clear_finished();
    assert_eq!(f["ok"], false);
    assert!(
        from_key(f["error"].as_str().unwrap(), "clear.run.format_failed"),
        "{f}"
    );
    assert_eq!(count_files(&dir), before);
    assert!(
        e.svc.prepare_clear("delete").unwrap().allowed,
        "失败后仍可重试"
    );
}

#[test]
fn clear_is_rejected_while_copying() {
    let e = env();
    e.copied_sd(sd);
    let big = e.fake_card("big", 150, 2 * 1024 * 1024);
    let card = e.svc.add_virtual_card(big.to_str().unwrap()).unwrap();
    e.svc
        .start_copy(&card.key, "Big", "2026-10-1", false, None)
        .unwrap();
    assert!(e.svc.start_clear("delete", true).is_err());
    e.svc.cancel_copy().unwrap();
    e.finished();
}

// ---------- 阶段 5：健壮性 ----------

#[test]
fn panic_in_copy_thread_is_reported_and_app_stays_usable() {
    let e = env();
    e.set_root();
    let dir = e.fake_card("sd", 4, 8 * 1024);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    let faults = Arc::new(cardcopy_core::import::FaultInjection::default());
    *faults.panic_on.lock().unwrap() = Some("DCIM/100TEST/DSC00002.ARW".into());
    *lock(&e.svc.faults) = Some(faults);

    e.svc
        .start_copy(&card.key, "P", "2026-10-1", false, None)
        .unwrap();
    let f = e.finished();
    assert_eq!(f["completed"], false);
    assert!(
        from_key(f["error"].as_str().unwrap(), "app.text.internal_error"),
        "{f}"
    );
    assert!(
        !e.svc.job_running(),
        "任务位必须释放，否则界面会一直显示拷贝中"
    );

    *lock(&e.svc.faults) = None;
    lock(&e.sink.0).clear();
    e.svc
        .start_copy(&card.key, "P", "2026-10-1", true, None)
        .unwrap();
    assert_eq!(e.finished()["report"]["all_verified"], true, "续传完成");
}

#[test]
fn card_pulled_during_copy_gives_clear_error() {
    let e = env();
    e.set_root();
    let dir = e.fake_card("sd", 120, 256 * 1024);
    e.platform.insert(MockPlatform::removable(&dir, "SD", 0x77));
    e.svc.poll_cards();
    let key = e.svc.card_list()[0].key.clone();
    e.svc
        .start_copy(&key, "Pull", "2026-10-1", false, None)
        .unwrap();
    e.sink.wait_for(events::IMPORT_EVENT, |v| {
        v["kind"] == "progress" && v["phase"] == "copying" && v["files_done"].as_u64() >= Some(3)
    });
    e.platform.remove(&dir);
    let f = e.finished();
    let err = f["error"].as_str().unwrap_or_default();
    assert!(from_key(err, "error.card_removed"), "{f}");
    assert_eq!(f["error_code"], "import.card_removed");
    assert!(!e.svc.job_running());
    e.svc.poll_cards();
    assert!(e.svc.card_list().is_empty(), "列表同步移除");
}

#[test]
fn other_card_removed_during_copy_does_not_disturb_it() {
    let e = env();
    e.set_root();
    let a = e.fake_card("a", 60, 128 * 1024);
    let b = e.fake_card("b", 2, 1024);
    e.platform.insert(MockPlatform::removable(&a, "A", 1));
    e.platform.insert(MockPlatform::removable(&b, "B", 2));
    e.svc.poll_cards();
    assert_eq!(e.svc.card_list().len(), 2, "两张卡同时在场");
    let key_a = e
        .svc
        .card_list()
        .into_iter()
        .find(|c| c.label == "A")
        .unwrap()
        .key;
    e.svc
        .start_copy(&key_a, "Multi", "2026-10-1", false, None)
        .unwrap();
    e.platform.remove(&b);
    e.svc.poll_cards();
    let f = e.finished();
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    assert_eq!(e.svc.card_list().len(), 1);
}

// ---------- 第二轮 P1：卡会话与清卡资格 ----------

use cardcopy_core::clear::code;

/// 两种清卡方式都必须以 `expected` 代码被拒绝（预检和开始清卡都是）。
fn assert_refused(e: &Env, expected: &str) {
    for mode in ["delete", "format"] {
        let p = e.svc.prepare_clear(mode).unwrap();
        assert!(!p.allowed, "{mode}: {p:?}");
        assert_eq!(p.reason_code, Some(expected), "{mode}: {p:?}");
        let err = e.svc.start_clear(mode, true).unwrap_err();
        assert_eq!(err.code, expected, "{mode}: {err:?}");
    }
}

fn contents(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        for entry in std::fs::read_dir(d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                pending.push(p);
            } else {
                out.insert(p.clone(), std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// 改掉每个素材文件的内容，大小和修改时间保持不变。
fn rewrite_media_same_metadata(dir: &Path) {
    for (path, data) in contents(&dir.join("DCIM")) {
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, data.iter().map(|b| b ^ 0x5A).collect::<Vec<_>>()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }
}

fn zero_serial(dir: PathBuf) -> cardcopy_platform::VolumeInfo {
    MockPlatform::removable(dir, "", 0)
}

#[test]
fn clear_eligibility_dropped_on_removal() {
    for volume in [
        sd as fn(PathBuf) -> cardcopy_platform::VolumeInfo,
        zero_serial,
    ] {
        // 情形一：拔卡，再插回同一张卡。
        let e = env();
        let (key, dir) = e.copied_sd(volume);
        let session = e.svc.card_list()[0].card_session_id.unwrap();
        assert!(e.svc.prepare_clear("delete").unwrap().allowed);
        let before = contents(&dir);
        e.platform.remove(&dir);
        e.svc.poll_cards();
        assert!(e.svc.card_list().is_empty());
        e.platform.insert(volume(dir.clone()));
        e.svc.poll_cards();
        let again = &e.svc.card_list()[0];
        assert_eq!(again.key, key, "盘符和指纹都没变");
        assert!(
            again.card_session_id.unwrap() > session,
            "但这是一次新的插卡"
        );
        assert_refused(&e, code::SESSION_ENDED);
        assert_eq!(contents(&dir), before);
        assert!(e.platform.formatted.lock().unwrap().is_empty());

        // 情形二：卷一直在，只有介质变化计数变了（不靠后台轮询发现）。
        let e = env();
        let (_, dir) = e.copied_sd(volume);
        let session = e.svc.card_list()[0].card_session_id.unwrap();
        e.platform.bump_media_change(&dir);
        assert_refused(&e, code::SESSION_ENDED);
        assert!(e.svc.card_list()[0].card_session_id.unwrap() > session);
        assert!(e.platform.formatted.lock().unwrap().is_empty());
    }
}

/// 新会话里重新拷贝一次后才能清卡。第二轮 P5 起：这次拷贝靠续传日志沿用、本次插卡里
/// 两侧都没读过的文件，还要完整核实过才算数。
#[test]
fn clear_eligibility_dropped_on_removal_and_restored_only_by_a_new_copy() {
    let e = env();
    let (key, dir) = e.copied_sd(sd);
    e.platform.bump_media_change(&dir);
    e.svc.poll_cards();
    assert_refused(&e, code::SESSION_ENDED);
    e.svc
        .start_copy(&key, "Clear", "2026-10-1", true, None)
        .unwrap();
    let f = e.finished();
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    assert_eq!(
        f["report"]["card_session_id"].as_u64(),
        e.svc.card_list()[0].card_session_id
    );
    assert_eq!(f["report"]["already_verified"], 8, "{f}");
    let p = e.svc.prepare_clear("format").unwrap();
    assert_eq!(p.breakdown.as_ref().unwrap().unbacked.files, 8);
    assert_eq!(p.unconfirmed_count, 8);
    assert!(
        p.unconfirmed.iter().all(|u| u.kind == "not_verified"),
        "{p:?}"
    );
    assert_eq!(p.verify.unwrap().pending_files, 8);

    e.svc.start_verify(&key, false).unwrap();
    let v = e.sink.wait_for(events::VERIFY_FINISHED, |_| true);
    assert_eq!(
        (v["status"].as_str(), v["confirmed"].as_u64()),
        (Some("done"), Some(8)),
        "{v}"
    );
    let p = e.svc.prepare_clear("format").unwrap();
    assert_eq!(p.breakdown.unwrap().unbacked.files, 0);
}

#[test]
fn folder_source_loses_eligibility_when_removed_from_the_list() {
    let e = env();
    let dir = e.fake_card("folder", 3, 4 * 1024);
    e.platform
        .insert(MockPlatform::fixed(e.tmp.path(), "DATA", 0xDA7A));
    e.set_root();
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    assert!(!card.identity_weak && card.card_session_id.is_some());
    e.svc
        .start_copy(&card.key, "F", "2026-10-1", false, None)
        .unwrap();
    assert_eq!(e.finished()["report"]["all_verified"], true);
    assert!(e.svc.prepare_clear("delete").unwrap().allowed);

    e.svc.remove_virtual_card(&card.key);
    assert_eq!(
        e.svc.prepare_clear("delete").unwrap().reason_code,
        Some(code::SESSION_ENDED)
    );
    e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    assert_eq!(
        e.svc.start_clear("delete", true).unwrap_err().code,
        code::SESSION_ENDED
    );
}

#[test]
fn nothing_copied_has_a_stable_code() {
    let e = env();
    assert_refused(&e, code::NOTHING_COPIED);
    assert_eq!(
        e.svc.start_clear("wipe", true).unwrap_err().code,
        "clear.invalid_mode"
    );
}

#[test]
fn weak_card_is_flagged_for_the_ui() {
    let e = env();
    let dir = e.fake_card("sd", 2, 1024);
    e.platform.insert(zero_serial(dir.clone()));
    e.svc.poll_cards();
    let card = e.svc.card_list().remove(0);
    assert!(card.identity_weak);
    assert_eq!(card.identity_weak_reason, Some("zero_serial"));
    assert_eq!(card.serial.as_deref(), Some("0000-0000"));
    let sent = e.sink.wait_for(events::CARDS_CHANGED, |v| v[0].is_object());
    assert_eq!(sent[0]["identity_weak"], true);
    // P12：全新配置默认英文。
    assert_eq!(e.svc.init_state().language, "en");
}

/// 插着的卡因为接上另一个同序列号的盘而变成弱身份时，界面要收到更新。
#[test]
fn weak_card_flag_is_pushed_when_a_duplicate_serial_appears() {
    let e = env();
    let dir = e.fake_card("sd", 2, 1024);
    e.platform.insert(sd(dir));
    e.svc.poll_cards();
    let session = e.svc.card_list()[0].card_session_id;
    assert!(!e.svc.card_list()[0].identity_weak);
    lock(&e.sink.0).clear();

    let disk = e.tmp.path().join("disk");
    std::fs::create_dir_all(&disk).unwrap();
    e.platform
        .insert(MockPlatform::fixed(&disk, "DATA", SD_SERIAL));
    e.svc.poll_cards();
    let update = e
        .sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["identity_weak"] == true);
    assert_eq!(update[0]["identity_weak_reason"], "duplicate_serial");
    assert_eq!(
        e.svc.card_list()[0].card_session_id,
        session,
        "还是同一次插卡"
    );
}

/// 读卡器不报告介质变化：确认框能打开，执行时抽样发现换了卡。
#[test]
fn weak_card_swap_is_caught_at_execution_by_the_service() {
    for mode in ["delete", "format"] {
        let e = env();
        let (_, dir) = e.copied_sd(|d| cardcopy_platform::VolumeInfo {
            media_change_count: None,
            ..zero_serial(d)
        });
        rewrite_media_same_metadata(&dir);
        let before = contents(&dir);
        let p = e.svc.prepare_clear(mode).unwrap();
        assert!(p.allowed && p.identity_weak, "{p:?}");
        e.svc.start_clear(mode, true).unwrap();
        let f = e.clear_finished();
        assert_eq!(f["ok"], false, "{f}");
        assert_eq!(f["error_code"], code::CONTENT_MISMATCH, "{f}");
        assert_eq!(f["deleted"], 0);
        assert_eq!(contents(&dir), before);
        assert!(e.platform.formatted.lock().unwrap().is_empty());
    }
}

#[test]
fn new_file_is_listed_in_preview_and_kept_by_delete() {
    let e = env();
    let (_, dir) = e.copied_sd(sd);
    std::fs::write(dir.join("DCIM/100TEST/NEW.JPG"), b"new").unwrap();

    let p = e.svc.prepare_clear("format").unwrap();
    assert!(p.allowed && p.reason_code.is_none(), "{p:?}");
    assert_eq!(p.breakdown.as_ref().unwrap().unbacked.files, 1);
    assert_eq!(p.unconfirmed_count, 1);
    assert_eq!(p.unconfirmed[0].source, "DCIM/100TEST/NEW.JPG");
    assert_eq!(p.unconfirmed[0].kind, "added");
    let err = e.svc.start_clear("format", true).unwrap_err();
    assert_eq!(err.code, code::UNBACKED_ACK_REQUIRED);
    // 前端按这个结构读取。
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["unconfirmed"][0]["source"], "DCIM/100TEST/NEW.JPG");

    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(p.allowed && p.unconfirmed_count == 1, "{p:?}");
    assert_eq!(p.file_count, 8);
    e.svc.start_clear("delete", false).unwrap();
    let f = e.clear_finished();
    assert_eq!(f["ok"], true, "{f}");
    assert_eq!(f["kept"][0]["source"], "DCIM/100TEST/NEW.JPG", "{f}");
    assert!(dir.join("DCIM/100TEST/NEW.JPG").exists());
    assert!(e.platform.formatted.lock().unwrap().is_empty());
}

/// 弱身份卡拷贝途中换卡：任务中止，界面收到稳定代码；之后不能清卡。
#[test]
fn weak_card_swapped_during_copy_reports_a_code() {
    let e = env();
    e.set_root();
    let dir = e.fake_card("sd", 120, 256 * 1024);
    e.platform.insert(zero_serial(dir.clone()));
    e.svc.poll_cards();
    let key = e.svc.card_list()[0].key.clone();
    e.svc
        .start_copy(&key, "Swap", "2026-10-1", false, None)
        .unwrap();
    e.sink.wait_for(events::IMPORT_EVENT, |v| {
        v["kind"] == "progress" && v["phase"] == "copying" && v["files_done"].as_u64() >= Some(3)
    });
    e.platform.bump_media_change(&dir);
    let f = e.finished();
    assert_eq!(f["completed"], false, "{f}");
    assert_eq!(f["error_code"], "import.card_content_changed", "{f}");
    assert_eq!(
        e.svc.prepare_clear("format").unwrap().reason_code,
        Some(code::NOTHING_COPIED)
    );
}

// ---------- 第二轮 P2：扫描预览、不认识的文件、拷贝记录 ----------

fn write(base: &Path, rel: &str, content: &str) {
    let path = base.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// 富士 / 尼康卡的结构，外加两个认不出的文件。
fn camera_card(e: &Env) -> PathBuf {
    let dir = e.tmp.path().join("camera");
    for (rel, content) in [
        ("DCIM/104_FUJI/DSCF0001.JPG", "jpg"),
        ("DCIM/104_FUJI/DSCF0001.RAF", "raf"),
        ("FFDB/FFXFER.DAT", "fuji"),
        ("NIKON001.DSC", "nikon"),
        ("README.TXT", "readme"),
        ("foo/bar.bin", "mystery"),
        ("System Volume Information/x", "os"),
    ] {
        write(&dir, rel, content);
    }
    dir
}

fn paths_of<'a>(v: &'a Value, key: &str) -> Vec<&'a str> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["source"].as_str().unwrap())
        .collect()
}

#[test]
fn scan_preview_lists_excluded() {
    let e = env();
    let root = e.set_root();
    let dir = camera_card(&e);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    // 卡信息里的「素材文件数」只算会拷贝的。
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 4);

    let preview = serde_json::to_value(e.svc.scan_preview(&card.key).unwrap()).unwrap();
    assert_eq!(preview["card_key"], card.key.as_str());
    assert_eq!(preview["media"]["count"], 2, "{preview}");
    assert_eq!(preview["unknown"]["count"], 2);
    assert_eq!(
        paths_of(&preview["unknown"], "files"),
        ["README.TXT", "foo/bar.bin"]
    );
    assert_eq!(
        paths_of(&preview["management"], "files"),
        ["FFDB/FFXFER.DAT", "NIKON001.DSC"]
    );
    let codes: Vec<&str> = preview["management"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["reason_code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "exclude.management.fuji_database",
            "exclude.management.nikon_dsc"
        ]
    );
    assert!(preview["management"]["files"][0]["reason"] != codes[0]);
    assert_eq!(
        paths_of(&preview["system"], "files"),
        ["System Volume Information/"]
    );

    // 结束后的报告同样列出。
    e.svc
        .start_copy(&card.key, "Cam", "2026-10-1", false, None)
        .unwrap();
    let f = e.finished();
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    assert_eq!(f["report"]["source_files"], 4, "默认连不认识的一起拷");
    let excluded: Vec<(&str, &str, &str)> = f["report"]["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["source"].as_str().unwrap(),
                x["category"].as_str().unwrap(),
                x["reason_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        excluded,
        [
            (
                "FFDB/FFXFER.DAT",
                "management",
                "exclude.management.fuji_database"
            ),
            ("NIKON001.DSC", "management", "exclude.management.nikon_dsc"),
            (
                "System Volume Information/",
                "system",
                "exclude.system.os_item"
            ),
        ]
    );
    let project = root.join("2026.10.1 - Cam");
    assert!(project.join("README.TXT").exists());
    assert!(!project.join("FFDB").exists() && !project.join("NIKON001.DSC").exists());
    assert_eq!(
        f["report"]["targets"][0]["path"],
        project.display().to_string()
    );
    assert_eq!(f["report"]["targets"][0]["verified_files"], 4);
    assert!(e.svc.scan_preview("nope").is_err());
}

#[test]
fn skipping_unknown_files_only_skips_what_the_user_reviewed() {
    let e = env();
    let root = e.set_root();
    let dir = camera_card(&e);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.svc.scan_preview(&card.key).unwrap();
    // 看过清单之后又多出一个文件。
    write(&dir, "LATER.BIN", "new");
    assert!(
        e.svc
            .start_copy(&card.key, "Skip", "2026-10-1", false, Some("maybe"))
            .is_err(),
        "未知的处理方式"
    );
    e.svc
        .start_copy(&card.key, "Skip", "2026-10-1", false, Some("skip"))
        .unwrap();
    let f = e.finished();
    assert_eq!(f["report"]["all_verified"], true, "{f}");
    let project = root.join("2026.10.1 - Skip");
    assert!(!project.join("README.TXT").exists() && !project.join("foo").exists());
    assert!(project.join("LATER.BIN").exists(), "没看过的不跳过");
    let skipped: Vec<&str> = f["report"]["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["reason_code"] == "exclude.user_skipped")
        .map(|x| x["source"].as_str().unwrap())
        .collect();
    assert_eq!(skipped, ["README.TXT", "foo/bar.bin"]);

    // 删除模式下，没拷的文件留在卡上并列出来。
    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(p.allowed, "{:?}", p.reason);
    assert_eq!(p.unconfirmed_count, 2);

    // 没看过清单就选「不拷」（换了一次插卡）：什么都不跳过。
    e.svc.remove_virtual_card(&card.key);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    lock(&e.sink.0).clear();
    e.svc
        .start_copy(&card.key, "Unseen", "2026-10-1", false, Some("skip"))
        .unwrap();
    let f = e.finished();
    assert_eq!(f["report"]["source_files"], 5, "{f}");
}

#[test]
fn nothing_to_copy_leaves_no_empty_folder() {
    let e = env();
    let root = e.set_root();
    let dir = e.tmp.path().join("only-unknown");
    write(&dir, "DCIM/x/.keep", "");
    std::fs::remove_file(dir.join("DCIM/x/.keep")).unwrap();
    write(&dir, "README.TXT", "x");
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.svc.scan_preview(&card.key).unwrap();
    e.svc
        .start_copy(&card.key, "Empty", "2026-10-1", false, Some("skip"))
        .unwrap();
    let f = e.finished();
    assert_eq!(f["error_code"], "import.nothing_to_copy", "{f}");
    assert!(!root.join("2026.10.1 - Empty").exists());

    // 追加到原有文件夹时不删任何东西。
    std::fs::create_dir_all(root.join("2026.10.1 - Old")).unwrap();
    lock(&e.sink.0).clear();
    e.svc
        .start_copy(&card.key, "Old", "2026-10-1", true, Some("skip"))
        .unwrap();
    e.finished();
    assert!(root.join("2026.10.1 - Old").is_dir());
}

#[test]
fn copy_records_are_listed_and_revealed() {
    let e = env();
    e.set_root();
    assert!(e.svc.list_sessions().unwrap().is_empty());
    let dir = e.fake_card("rec", 2, 4096);
    let card = e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.svc
        .start_copy(&card.key, "Rec", "2026-10-1", false, None)
        .unwrap();
    let f = e.finished();
    let id = f["report"]["session_id"].as_str().unwrap().to_string();
    let list = e.svc.list_sessions().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].session_id, id);
    assert_eq!(list[0].status, "verified");
    assert_eq!(list[0].files, 4);
    assert!(list[0].targets[0].ends_with("2026.10.1 - Rec"));

    e.svc.reveal_manifest(&id).unwrap();
    let revealed = e.platform.revealed.lock().unwrap().clone();
    assert_eq!(
        revealed,
        [PathBuf::from(
            f["report"]["manifest_path"].as_str().unwrap()
        )]
    );
    assert!(e.svc.reveal_manifest("..\\..\\config").is_err());
    assert!(e.svc.reveal_manifest("nope").is_err());
    assert_eq!(e.platform.revealed.lock().unwrap().len(), 1);

    // 「打开文件夹」只认拷贝记录里的路径。
    e.svc.reveal_copy_folder(&id).unwrap();
    assert_eq!(
        e.platform.revealed.lock().unwrap()[1],
        PathBuf::from(&list[0].targets[0])
    );
    assert!(e.svc.reveal_copy_folder("..\\..\\config").is_err());
    assert_eq!(e.platform.revealed.lock().unwrap().len(), 2);
}

#[test]
fn management_rules_are_saved_validated_and_applied() {
    let e = env();
    e.set_root();
    let dir = camera_card(&e);
    e.svc.add_virtual_card(dir.to_str().unwrap()).unwrap();
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 4);
    let settings = e.svc.get_settings();
    assert_eq!(settings.management_rules.len(), 6);
    assert_eq!(settings.management_rules[0].verified, Some(true));
    assert_eq!(settings.management_rules[2].verified, Some(false));
    assert!(!settings.management_rules[0].reason.is_empty());

    let mut input = settings_input(&e);
    input
        .management_rules
        .as_mut()
        .unwrap()
        .push(crate::dto::ManagementRuleDto {
            pattern: "*".into(),
            reason_key: "custom".into(),
            enabled: true,
            reason: String::new(),
            verified: None,
        });
    assert!(e.svc.save_settings(input).is_err(), "范围太大的规则不保存");
    assert_eq!(e.svc.get_settings().management_rules.len(), 6);

    let mut input = settings_input(&e);
    input
        .management_rules
        .as_mut()
        .unwrap()
        .push(crate::dto::ManagementRuleDto {
            pattern: "\\foo\\".into(),
            reason_key: "made-up".into(),
            enabled: true,
            reason: String::new(),
            verified: None,
        });
    lock(&e.sink.0).clear();
    let saved = e.svc.save_settings(input).unwrap();
    assert_eq!(saved.management_rules[6].pattern, "foo/");
    assert_eq!(saved.management_rules[6].reason_key, "custom");
    assert_eq!(saved.management_rules[6].verified, None);
    // 已在列表里的卡重新统计：foo/bar.bin 不再算进素材文件数。
    e.sink
        .wait_for(events::CARDS_CHANGED, |v| v[0]["file_count"] == 3);

    // 提交时省略规则则保持不变。
    let mut input = settings_input(&e);
    input.management_rules = None;
    assert_eq!(
        e.svc.save_settings(input).unwrap().management_rules.len(),
        7
    );
}
