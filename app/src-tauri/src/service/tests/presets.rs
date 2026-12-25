//! 服务层：存储位置预设与认盘（第二轮 P6）。每块「盘」是临时目录里的一个文件夹，在模拟
//! 平台上登记成一个卷；换盘符 = 改文件夹名并换卷的根，拔盘 = 把文件夹挪走并去掉卷。
//! 不涉及任何真实磁盘操作。

use super::*;
use crate::dto::grouping::GroupedCopyInput;
use crate::dto::storage::StorageDto;
use cardcopy_core::config::{ConfigStore, RootChoice};
use cardcopy_core::presets::{reason, refusal};
use cardcopy_platform::VolumeInfo;
use cardcopy_platform::identity::real_path;
use std::collections::BTreeMap;
use std::path::Path;

fn guid(name: &str) -> String {
    format!(r"\\?\Volume{{disk-{name}}}\")
}

/// 一块备份盘。序列号、卷标、容量都可以和别的盘一样，只有 GUID 区分。
fn volume(root: &Path, id: Option<&str>, serial: u32) -> VolumeInfo {
    VolumeInfo {
        volume_guid: id.map(guid),
        ..MockPlatform::fixed(root, "BACKUP", serial)
    }
}

struct Disks {
    e: Env,
    base: PathBuf,
}

impl Disks {
    fn new() -> Disks {
        let e = env();
        let base = real_path(e.tmp.path()).unwrap();
        Disks { e, base }
    }

    fn at(&self, letter: &str) -> PathBuf {
        self.base.join(letter)
    }

    /// 在「盘符」`letter` 上接一块盘，里面有 `Photos` 文件夹。
    fn plug(&self, letter: &str, id: Option<&str>, serial: u32) -> PathBuf {
        let root = self.at(letter);
        std::fs::create_dir_all(root.join("Photos")).unwrap();
        self.e.platform.insert(volume(&root, id, serial));
        root.join("Photos")
    }

    /// 拔掉 `letter` 上的盘，内容收到 `shelf` 里。备份索引的目录监视占着盘上的句柄时
    /// 改名会失败：这里等软件发现盘不在、把监视放开（要求 10 秒内）。
    fn unplug(&self, letter: &str, shelf: &str) {
        self.e.platform.remove(&self.at(letter));
        self.e.svc.poll_storage();
        release_and_move(&self.at(letter), &self.at(shelf));
    }

    /// 把收起来的盘接到 `letter` 上。
    fn replug(&self, shelf: &str, letter: &str, id: Option<&str>, serial: u32) {
        std::fs::rename(self.at(shelf), self.at(letter)).unwrap();
        self.e.platform.insert(volume(&self.at(letter), id, serial));
    }

    fn add(&self, name: &str, folder: &Path) -> String {
        let dto = self
            .e
            .svc
            .add_storage_preset(name, folder.to_str().unwrap())
            .unwrap();
        dto.presets
            .iter()
            .find(|p| p.name == name)
            .unwrap()
            .id
            .clone()
    }

    fn card(&self) -> String {
        let dir = self.e.fake_card("sd", 4, 3000);
        self.e
            .svc
            .add_virtual_card(dir.to_str().unwrap())
            .unwrap()
            .key
    }

    /// 拷整张卡到项目 `project`，等它结束并全部校验通过。
    fn copy(&self, key: &str, project: &str) {
        let before = self.e.sink.events(events::IMPORT_FINISHED).len();
        self.e
            .svc
            .start_copy(key, project, "2026-11-30", false, None)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let finished = self.e.sink.events(events::IMPORT_FINISHED);
            if let Some(f) = finished.get(before) {
                assert_eq!(f["report"]["all_verified"], true, "{f}");
                break;
            }
            assert!(Instant::now() < deadline, "拷贝没有结束");
            thread::sleep(Duration::from_millis(10));
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.e.svc.job_running() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// 现在开始拷贝必须被拒绝，原因代码是 `code`；单文件夹和分组两种开始方式都查。
    fn assert_refused(&self, key: &str, code: &str, why: &str) {
        let (name, resolved) = self.e.svc.resolve_copy_root().unwrap();
        let (got, message) = resolved.refusal(&name).expect("应当不能写入");
        assert_eq!(got, code);
        assert_eq!(resolved.reason, Some(why), "{message}");
        assert!(resolved.path.is_none());
        let err = self
            .e
            .svc
            .start_copy(key, "Refused", "2026-11-30", false, None)
            .unwrap_err();
        assert_eq!(err, message);
        let grouped = GroupedCopyInput {
            revision: 0,
            append: Vec::new(),
        };
        let err = self
            .e
            .svc
            .start_grouped_copy(key, &grouped, None)
            .unwrap_err();
        assert_eq!(err, message);
        assert!(!self.e.svc.job_running(), "被拒绝后不能占着任务位置");
        let preview = self.e.svc.preview_target("Refused", "2026-11-30");
        assert_eq!((preview.ok, preview.error), (false, Some(message)));
    }

    fn state(dto: &StorageDto, name: &str) -> (&'static str, Option<&'static str>) {
        let p = dto.presets.iter().find(|p| p.name == name).unwrap();
        (p.state, p.reason_code)
    }
}

/// 把一个目录改名；里面有打开的目录句柄时 Windows 不让改，最多等 10 秒让它放开。
fn release_and_move(from: &Path, to: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Err(e) = std::fs::rename(from, to) {
        assert!(Instant::now() < deadline, "对原盘的句柄没有放开：{e}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// 一个目录树里的全部文件和文件夹：相对路径 → 内容哈希（文件夹为空串）。
fn tree_hash(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(rel, String::new());
                walk(root, &path, out);
            } else {
                let data = std::fs::read(&path).unwrap();
                out.insert(rel, format!("{}:{:?}", data.len(), data));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn project_files(root: &Path, project: &str) -> usize {
    let dir = root.join(format!("2026.11.30 - {project}"));
    tree_hash(&dir).values().filter(|v| !v.is_empty()).count()
}

#[test]
fn presets_switch_and_restore() {
    let d = Disks::new();
    let a = d.plug("E", Some("a"), 1);
    let b = d.plug("F", Some("b"), 2);
    d.e.platform
        .update_volume(&d.at("F"), |v| v.free_bytes = 5 << 30);
    let id_a = d.add("盘 A", &a);
    let id_b = d.add("盘 B", &b);
    // 添加预设不改变当前选择。
    assert!(d.e.svc.storage_snapshot().current.is_none());
    let key = d.card();

    let dto = d.e.svc.select_storage_preset(&id_a).unwrap();
    let current = dto.current.unwrap();
    assert_eq!(
        (current.kind, current.state, current.name.as_str()),
        ("preset", "connected", "盘 A")
    );
    let free: Vec<Option<u64>> = dto.presets.iter().map(|p| p.free_bytes).collect();
    assert_eq!(free, [Some(32 << 30), Some(5 << 30)], "下拉里的剩余空间");
    d.copy(&key, "OnA");
    assert!(project_files(&a, "OnA") >= 4);
    assert!(tree_hash(&b).is_empty());

    let a_before = tree_hash(&d.at("E"));
    d.e.svc.select_storage_preset(&id_b).unwrap();
    let preview = d.e.svc.preview_target("OnB", "2026-11-30");
    assert!(preview.path.unwrap().starts_with(b.to_str().unwrap()));
    d.copy(&key, "OnB");
    assert!(project_files(&b, "OnB") >= 4);
    assert_eq!(tree_hash(&d.at("E")), a_before, "切换后不再往原位置写");

    // 重启：从配置文件重新建服务对象。
    let paths = AppPaths::in_dir(d.e.tmp.path().join("home"));
    let (config, _) = ConfigStore::new(&paths.config_file).load().unwrap();
    assert_eq!(
        config.copy_root,
        Some(RootChoice::Preset {
            preset: id_b.clone()
        })
    );
    let sink = Arc::new(CaptureSink::default());
    let again = AppService::new(paths, config, d.e.platform.clone(), sink);
    let init = again.init_state();
    assert_eq!(init.default_root.as_deref(), b.to_str());
    let current = init.storage.current.unwrap();
    assert_eq!(current.preset_id, Some(id_b.clone()));
    assert_eq!(current.state, "connected");
    assert_eq!(
        init.storage
            .presets
            .iter()
            .map(|p| (p.name.as_str(), p.selected))
            .collect::<Vec<_>>(),
        [("盘 A", false), ("盘 B", true)]
    );
    // 设置页原样保存不会把预设变成直接选的路径。
    let s = again.get_settings();
    again
        .save_settings(SettingsInput {
            dng_sidecar: None,
            default_root: s.default_root,
            layout: s.layout.into(),
            hash_algorithm: s.hash_algorithm.into(),
            detection_rules: s.detection_rules,
            management_rules: None,
            folder_templates: None,
            default_template: None,
        })
        .unwrap();
    assert_eq!(
        again.storage_snapshot().current.unwrap().preset_id,
        Some(id_b)
    );
}

#[test]
fn presets_disconnect_reconnect() {
    let d = Disks::new();
    d.e.svc.start_library();
    let a = d.plug("E", Some("a"), 1);
    let other = d.plug("F", Some("b"), 2);
    let id = d.add("外置盘", &a);
    d.add("另一块", &other);
    d.e.svc.select_storage_preset(&id).unwrap();
    let key = d.card();
    d.e.svc.start_storage_watcher();
    d.e.sink
        .wait_for(events::INDEX_STATUS, |v| v["state"] == "ready");

    d.unplug("E", "shelf");
    // 不用手动触发：后台轮询发现。
    d.e.sink.wait_for(events::STORAGE_CHANGED, |v| {
        v["current"]["state"] == "not_connected"
    });
    let dto = d.e.svc.storage_snapshot();
    assert_eq!(
        Disks::state(&dto, "外置盘"),
        ("not_connected", Some(reason::VOLUME_ABSENT))
    );
    assert_eq!(Disks::state(&dto, "另一块").0, "connected");
    // 不会自动换到另一个预设。
    assert_eq!(dto.current.unwrap().preset_id, Some(id.clone()));
    assert!(d.e.svc.select_storage_preset(&id).is_err(), "不可选");
    let other_before = tree_hash(&d.at("F"));
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::VOLUME_ABSENT);
    assert_eq!(tree_hash(&d.at("F")), other_before, "不改存到别处");
    assert!(!d.at("E").exists(), "没有在原来的路径上建任何东西");
    // 备份索引：接不上，不是「还没设置」；对原盘的监视已经放开（目录能改名）。
    let index = d.e.svc.index_status();
    assert_eq!(index.state, "unavailable");

    d.replug("shelf", "E", Some("a"), 1);
    let before = d.e.sink.events(events::STORAGE_CHANGED).len();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !d
        .e
        .sink
        .events(events::STORAGE_CHANGED)
        .iter()
        .skip(before.saturating_sub(1))
        .any(|v| v["current"]["state"] == "connected")
    {
        assert!(Instant::now() < deadline, "没有自动恢复");
        thread::sleep(Duration::from_millis(50));
    }
    d.copy(&key, "Back");
    assert!(project_files(&a, "Back") >= 4);
    // 连接着的时候：索引的目录监视占着盘上的句柄（盘的上级目录改不了名）；换到别的
    // 位置就放开（系统「安全删除硬件」不再提示占用）。
    d.e.sink
        .wait_for(events::INDEX_STATUS, |v| v["state"] == "ready");
    let deadline = Instant::now() + Duration::from_secs(30);
    while d.e.svc.index_status().state != "ready" {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        std::fs::rename(d.at("E"), d.at("held")).is_err(),
        "监视中的盘应当有打开的句柄"
    );
    let other_id = d.e.svc.storage_snapshot().presets[1].id.clone();
    d.e.svc.select_storage_preset(&other_id).unwrap();
    std::fs::rename(d.at("E"), d.at("released")).unwrap();
}

#[test]
fn presets_letter_change() {
    let d = Disks::new();
    let on_e = d.plug("E", Some("a"), 1);
    let id = d.add("外置盘", &on_e);
    d.e.svc.select_storage_preset(&id).unwrap();
    let key = d.card();
    d.copy(&key, "OnE");

    d.unplug("E", "shelf");
    d.replug("shelf", "G", Some("a"), 1);
    // 没等轮询就开始：开始前当场重新解析。
    d.copy(&key, "OnG");
    let on_g = d.at("G").join("Photos");
    assert!(project_files(&on_g, "OnG") >= 4);
    assert!(project_files(&on_g, "OnE") >= 4, "原来的内容跟着盘走");
    assert!(!d.at("E").exists());
    let dto = d.e.svc.poll_storage();
    let current = dto.current.unwrap();
    assert_eq!(current.state, "connected");
    assert_eq!(Path::new(&current.path), on_g);
    // 新路径记进了配置：断开后和重启后显示的是它。
    let paths = AppPaths::in_dir(d.e.tmp.path().join("home"));
    let (config, _) = ConfigStore::new(&paths.config_file).load().unwrap();
    assert_eq!(config.preset(&id).unwrap().last_known_path, on_g);
    assert_eq!(config.preset(&id).unwrap().rel_path, "Photos");
}

#[test]
fn presets_impostor() {
    let d = Disks::new();
    // 原盘序列号就是 0。
    let a = d.plug("E", Some("a"), 0);
    let id = d.add("外置盘", &a);
    d.e.svc.select_storage_preset(&id).unwrap();
    let key = d.card();
    d.unplug("E", "shelf");

    // 冒充盘：同盘符、同卷标、同容量、序列号 0、同名文件夹，只有卷 GUID 不同。
    let impostor = d.plug("E", Some("impostor"), 0);
    std::fs::write(impostor.join("theirs.txt"), b"someone else").unwrap();
    let before = tree_hash(&d.at("E"));
    let dto = d.e.svc.poll_storage();
    assert_eq!(
        Disks::state(&dto, "外置盘"),
        ("not_connected", Some(reason::OTHER_VOLUME))
    );
    assert!(d.e.svc.select_storage_preset(&id).is_err());
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::OTHER_VOLUME);
    assert_eq!(tree_hash(&d.at("E")), before, "冒充盘一个字节都没动");

    // 查不到 GUID 的冒充盘同样不行。
    d.e.platform.insert(volume(&d.at("E"), None, 0));
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::OTHER_VOLUME);
    assert_eq!(tree_hash(&d.at("E")), before);

    // 插槽里换了盘而 GUID 跟着插槽走（可移动介质）：序列号对不上，说不准。
    let mut slot = volume(&d.at("E"), Some("a"), 99);
    slot.removable_media = true;
    d.e.platform.insert(slot);
    d.assert_refused(&key, refusal::UNCONFIRMED, reason::IDENTITY_CHANGED);
    assert_eq!(tree_hash(&d.at("E")), before);

    // 记下时就没有可靠身份（没有 GUID、序列号 0）的位置：一直「无法确认」。
    let nas = d.plug("N", None, 0);
    let nas_id = d.add("说不清的盘", &nas);
    let dto = d.e.svc.storage_snapshot();
    assert_eq!(
        Disks::state(&dto, "说不清的盘"),
        ("unconfirmed", Some(reason::NO_IDENTITY))
    );
    assert!(d.e.svc.select_storage_preset(&nas_id).is_err());
    assert!(tree_hash(&nas).is_empty());
}

#[test]
fn a_folder_chosen_directly_is_not_written_on_another_disk() {
    let d = Disks::new();
    let a = d.plug("E", Some("a"), 7);
    d.e.svc.set_default_root(a.to_str().unwrap()).unwrap();
    let key = d.card();
    d.unplug("E", "shelf");
    let impostor = d.plug("E", Some("impostor"), 7);
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::OTHER_VOLUME);
    assert!(tree_hash(&impostor).is_empty());
    // 用户明确重新选这个文件夹后才用新盘。
    d.e.svc
        .set_default_root(impostor.to_str().unwrap())
        .unwrap();
    d.copy(&key, "Chosen");
    assert!(project_files(&impostor, "Chosen") >= 4);
}

#[test]
fn presets_delete_and_no_root_create() {
    let d = Disks::new();
    let a = d.plug("E", Some("a"), 1);
    std::fs::write(a.join("keep.txt"), b"keep").unwrap();
    let id = d.add("要删的", &a);
    let other = d.add("留下的", &d.plug("F", Some("b"), 2));
    d.e.svc.select_storage_preset(&id).unwrap();
    let key = d.card();
    let before = (tree_hash(&d.at("E")), tree_hash(&d.at("F")));

    let renamed = d.e.svc.rename_storage_preset(&id, "  改过名 ").unwrap();
    assert_eq!(renamed.current.unwrap().name, "改过名");
    assert!(d.e.svc.rename_storage_preset(&id, "留下的").is_err());
    assert!(d.e.svc.rename_storage_preset(&id, "  ").is_err());
    let dto = d.e.svc.delete_storage_preset(&id).unwrap();
    assert_eq!(
        dto.presets
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        [other.as_str()]
    );
    assert_eq!(
        (tree_hash(&d.at("E")), tree_hash(&d.at("F"))),
        before,
        "删除预设只删快捷方式"
    );
    // 当前位置还是那个文件夹，没有换到别处；盘的身份照旧核对。
    let current = dto.current.unwrap();
    assert_eq!((current.kind, current.state), ("custom", "connected"));
    assert_eq!(Path::new(&current.path), a);

    // 根目录不存在：拒绝开始，任何盘上都不新建目录。
    std::fs::rename(&a, d.at("E").join("renamed-by-user")).unwrap();
    let everything = |d: &Disks| (tree_hash(&d.at("E")), tree_hash(&d.at("F")));
    let before = everything(&d);
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::FOLDER_MISSING);
    assert_eq!(everything(&d), before);
    assert!(!a.exists());

    // 预设指向的文件夹没了也一样。
    let back = d.e.svc.storage_snapshot().presets[0].id.clone();
    d.e.svc.select_storage_preset(&back).unwrap();
    std::fs::remove_dir(d.at("F").join("Photos")).unwrap();
    let before = everything(&d);
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::FOLDER_MISSING);
    assert_eq!(everything(&d), before);

    // 直接选一个还不存在的路径：不会替用户建。
    let nowhere = d.base.join("nowhere").join("Photos");
    d.e.svc.set_default_root(nowhere.to_str().unwrap()).unwrap();
    d.assert_refused(&key, refusal::NOT_CONNECTED, reason::FOLDER_MISSING);
    assert!(!d.base.join("nowhere").exists());
}

#[test]
fn an_old_default_root_becomes_a_directly_chosen_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::in_dir(tmp.path().join("home"));
    let root = tmp.path().join("Photos");
    std::fs::create_dir_all(&root).unwrap();
    let old = Config {
        default_root: Some(root.clone()),
        ..Config::default()
    };
    let store = ConfigStore::new(&paths.config_file);
    store.save(&old).unwrap();
    let sink = Arc::new(CaptureSink::default());
    let svc = AppService::new(paths, old, Arc::new(MockPlatform::new()), sink);
    let current = svc.init_state().storage.current.unwrap();
    assert_eq!((current.kind, current.state), ("custom", "connected"));
    let (saved, _) = store.load().unwrap();
    assert_eq!(saved.default_root, None);
    assert_eq!(
        saved.copy_root,
        Some(RootChoice::Custom {
            path: root,
            volume: None
        })
    );
}
