//! P10-10（R3.10、R3 验收第 5 条）：真实照片拷进测试根目录，删掉若干已备份的（含一张打过
//! 星的 JPEG），重新插卡——归为「备份过，已在选片中删除」、默认不拷；清卡时要单独勾选，
//! 执行时完整读卡核对。需要 `CARDCOPY_FIXTURES\realcard-small`（只读，复制几个文件）。
//! 回收站是**模拟的**（真实回收站只在 `r14_recycle_real` 里用小文件）。

mod p10_common;
mod p4_common;
mod p5_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::classify::Category;
use cardcopy_core::clear::{ClearGround, ClearMode, UnconfirmedKind, quick_format};
use cardcopy_core::media::MediaKind;
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::recycle::{Deletion, Role, Status, Target, add_sidecars};
use cardcopy_core::scan::join_rel;
use cardcopy_core::tagging::Tagger;

use p4_common::{Env, tree};
use p5_common::{Insertion, NEW_ONLY, kept};

const NAMES: [&str; 8] = [
    "DSCF4306.JPG",
    "DSCF4306.RAF",
    "DSCF4307.JPG",
    "DSCF4307.RAF",
    "DSCF4308.JPG",
    "DSCF4308.RAF",
    "DSCF4309.JPG",
    "DSCF4309.RAF",
];

fn source() -> PathBuf {
    let fixtures = std::env::var_os("CARDCOPY_FIXTURES")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .expect("SKIP: 没有设置 CARDCOPY_FIXTURES（指向 testdata 下的 fixtures）");
    fixtures.join(r"realcard-small\DCIM\104_FUJI")
}

#[test]
#[ignore = "需要真实素材"]
fn real_photos_deleted_while_culling() {
    let env = Env::new();
    let card_dir = env.card_dir().join(r"DCIM\104_FUJI");
    fs::create_dir_all(&card_dir).unwrap();
    for name in NAMES {
        fs::copy(source().join(name), card_dir.join(name)).unwrap();
    }
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.copy(&env, "shoot", NEW_ONLY, UnknownPolicy::Copy)
        .unwrap();
    drop(index);
    let local = |name: &str| join_rel(&env.storage(), &format!("shoot/104_FUJI/{name}"));

    // 删之前给一张 JPEG 打星（本软件写入，R3.9 仍算同一张）。
    let records = env.records.load(&env.data()).unwrap();
    let written = Tagger {
        platform: env.platform.as_ref(),
        data_dir: &env.data(),
        storage_roots: &[env.storage()],
        copy_algorithms: records.copy_algorithms(),
        fault: None,
    }
    .write(
        &local("DSCF4307.JPG"),
        MediaKind::Jpeg,
        &p10_common::rating(3),
    )
    .unwrap();
    assert!(written.changed);

    let culled = [
        "DSCF4306.JPG",
        "DSCF4306.RAF",
        "DSCF4307.JPG",
        "DSCF4308.RAF",
    ];
    env.platform
        .set_recycle(|r| r.dir = Some(env.root.join("bin")));
    let mut targets: Vec<Target> = culled
        .iter()
        .map(|name| {
            let path = local(name);
            Target::of(&path, name, MediaKind::of_name(name), Role::Selected).unwrap()
        })
        .collect();
    add_sidecars(&mut targets).unwrap();
    let records = env.records.load(&env.data()).unwrap();
    let report = Deletion {
        platform: env.platform.as_ref(),
        data_dir: &env.data(),
        storage_roots: &[env.storage()],
        records: Some(&records),
        locked: &mut |_| None,
    }
    .run(&targets)
    .unwrap();
    assert_eq!(report.count(Status::Deleted), 4, "{:?}", report.items);
    assert_eq!((report.culled, report.record_failures), (4, 0));

    // 重新插卡。
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    for class in &s.classes.files {
        let name = class.rel.rsplit('/').next().unwrap();
        let want = if culled.contains(&name) {
            Category::Culled
        } else {
            Category::BackedUp
        };
        assert_eq!(class.category, want, "{}", class.rel);
        assert_eq!(class.culled.is_some(), want == Category::Culled, "{name}");
    }
    // 默认一个也不拷。
    let selection = s.selection(NEW_ONLY);
    assert!(s.files.iter().all(|f| selection.excludes_analyzed(f)));
    assert_eq!(s.verify(&env).confirmed.len(), 4);

    let off = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&off), [(UnconfirmedKind::Culled, 4)]);
    p5_common::needs_ack(&env, off);
    let plan = s.plan(&env, ClearMode::DeleteFiles, true);
    assert_eq!(
        plan.clearable
            .iter()
            .filter(|f| matches!(f.ground, ClearGround::Culled { .. }))
            .count(),
        4
    );
    let before = tree(&env.card_dir());
    env.platform.card_reads.lock().unwrap().clear();
    quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
    let reads = env.platform.card_reads.lock().unwrap().clone();
    for name in culled {
        assert!(
            reads.iter().any(|p: &PathBuf| p.ends_with(Path::new(name))),
            "格式化前完整读过 {name}"
        );
    }
    assert!(!before.is_empty());
    println!(
        "真实照片：删 4 张（含 1 张打过星的 JPEG）→ 4 个「选片中删除」、默认不拷、需单独勾选、完整读卡核对后放行"
    );
}
