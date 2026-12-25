//! P6-6（R4.7）：外置备份盘换盘符重新接入后沿用原来的索引，只重列有变化的目录，分类
//! 结果和断开前一样。「盘」是临时目录里的一个文件夹，在模拟平台上登记成卷。

mod p4_common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cardcopy_core::card::virtual_card;
use cardcopy_core::classify::{Category, Classification, ClassifyInput, classify};
use cardcopy_core::config::Config;
use cardcopy_core::fixture::media::put_fuji_pair;
use cardcopy_core::import::{ImportOptions, run_import};
use cardcopy_core::library::{IndexOptions, IndexService, root_info};
use cardcopy_core::plan::plan_single;
use cardcopy_core::presets::{capture_preset, resolve_preset};
use cardcopy_core::records::RecordCache;
use cardcopy_core::scan::join_rel;
use cardcopy_platform::VolumeInfo;
use cardcopy_platform::identity::real_path;
use cardcopy_platform::mock::MockPlatform;

use p4_common::{PADDING, WAIT, analyze, spec};

fn external(root: &Path) -> VolumeInfo {
    VolumeInfo {
        volume_guid: Some(r"\\?\Volume{external-backup}\".into()),
        ..MockPlatform::fixed(root, "BACKUP", 0x0BAC_0001)
    }
}

struct World {
    _tmp: tempfile::TempDir,
    base: PathBuf,
    data: PathBuf,
    card_dir: PathBuf,
    cfg: Config,
    platform: Arc<MockPlatform>,
}

impl World {
    fn index(&self, root: &Path) -> IndexService {
        let index = IndexService::start(
            self.data.clone(),
            root,
            self.platform.clone(),
            IndexOptions {
                watch: false,
                ..Default::default()
            },
            |_| {},
        );
        assert!(index.wait_settled(WAIT), "{:?}", index.status());
        index
    }

    fn classify(&self, index: &IndexService) -> Classification {
        let card = virtual_card(&self.card_dir, &self.cfg).unwrap();
        let files = analyze(&card, &self.cfg, &self.platform);
        classify(&ClassifyInput {
            card: &card,
            files: &files,
            index: Some(index),
            data_dir: &self.data,
            records: &RecordCache::default(),
            platform: self.platform.as_ref(),
            cancel: &AtomicBool::new(false),
        })
        .unwrap()
    }
}

/// 卡上文件 → (分类, 匹配到的本地文件相对根目录的路径)。
fn summary(c: &Classification) -> BTreeMap<String, (Category, Vec<String>)> {
    c.files
        .iter()
        .map(|f| {
            let matches = f.matches.iter().map(|m| m.rel.clone()).collect();
            (f.rel.clone(), (f.category, matches))
        })
        .collect()
}

#[test]
fn a_drive_that_comes_back_under_another_letter_reuses_its_index() {
    let tmp = tempfile::tempdir().unwrap();
    let base = real_path(tmp.path()).unwrap();
    let world = World {
        data: base.join("data"),
        card_dir: base.join("card"),
        base,
        cfg: Config::default(),
        platform: Arc::new(MockPlatform::new()),
        _tmp: tmp,
    };
    let letter_e = world.base.join("E");
    let root = letter_e.join("Photos");
    fs::create_dir_all(&root).unwrap();
    world.platform.insert(external(&letter_e));

    // 卡上 3 对照片：第 1、2 对用本软件拷过（有拷贝记录），第 3 对没有备份。
    for n in 1..=2 {
        put_fuji_pair(&world.card_dir, n, &spec(n), PADDING).unwrap();
    }
    let project = root.join("old");
    fs::create_dir(&project).unwrap();
    let card = virtual_card(&world.card_dir, &world.cfg).unwrap();
    let mut opts = ImportOptions::from_config(&world.cfg, &world.data);
    opts.storage_root = Some(root.clone());
    let plan = plan_single(&card, &project, &opts, world.platform.as_ref()).unwrap();
    let report = run_import(
        &card,
        &plan,
        &opts,
        world.platform.as_ref(),
        &mut |_| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(report.all_verified());
    put_fuji_pair(&world.card_dir, 3, &spec(3), PADDING).unwrap();
    // 盘上还有一些别的历史文件夹。
    for n in 0..12 {
        let dir = root.join(format!("archive/{n:02}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("notes.bin"), vec![n; 100 + n as usize]).unwrap();
    }
    // 手动复制进来的第 3 对里的一个。
    let manual = root.join("archive/03/copy.RAF");
    fs::copy(
        join_rel(&world.card_dir, "DCIM/104_FUJI/DSCF0003.RAF"),
        &manual,
    )
    .unwrap();

    let preset = capture_preset("外置盘", &root, world.platform.as_ref()).unwrap();
    let key_on_e = root_info(&root, world.platform.as_ref()).unwrap().key;
    let index = world.index(&root);
    let first_run = index.dirs_listed();
    let before = summary(&world.classify(&index));
    let count = |s: &BTreeMap<String, (Category, Vec<String>)>, c: Category| {
        s.values().filter(|v| v.0 == c).count()
    };
    assert_eq!(count(&before, Category::BackedUp), 4);
    assert_eq!(count(&before, Category::SuspectUnverified), 1);
    assert_eq!(count(&before, Category::New), 1);
    let files_indexed = index.status().files;
    index.close();
    assert!(first_run >= 15, "首次准备要列全部目录：{first_run}");

    // 拔掉，换一个盘符接回来。
    world.platform.remove(&letter_e);
    let letter_g = world.base.join("G");
    fs::rename(&letter_e, &letter_g).unwrap();
    world.platform.insert(external(&letter_g));
    let found = resolve_preset(&preset, world.platform.as_ref())
        .path
        .expect("按卷 GUID 认出换了盘符的盘");
    assert_eq!(found, letter_g.join("Photos"));
    assert_eq!(
        root_info(&found, world.platform.as_ref()).unwrap().key,
        key_on_e,
        "索引库的标识不跟盘符走"
    );

    let index = world.index(&found);
    assert!(!index.status().first_run);
    assert_eq!(index.status().files, files_indexed);
    assert_eq!(index.dirs_listed(), 0, "没有变化的目录一个也不用重列");
    let after = world.classify(&index);
    assert_eq!(summary(&after), before);
    assert!(after.complete(), "{:?}", after.incomplete);
    assert!(
        after
            .files
            .iter()
            .flat_map(|f| &f.matches)
            .all(|m| m.path.starts_with(&found)),
        "匹配路径是现在的盘符"
    );
    index.close();

    // 断开期间只有一个文件夹里多了东西：对账只重列它。
    world.platform.remove(&letter_g);
    let letter_h = world.base.join("H");
    fs::rename(&letter_g, &letter_h).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(letter_h.join("Photos/archive/07/new.bin"), b"added").unwrap();
    world.platform.insert(external(&letter_h));
    let index = world.index(&letter_h.join("Photos"));
    assert_eq!(index.dirs_listed(), 1);
    assert_eq!(index.status().files, files_indexed + 1);
    assert_eq!(summary(&world.classify(&index)), before);
}
