//! P4（R4.6）：建索引和分类对卡和存储根目录只读；软件自己的记录不进项目文件夹。

mod p4_common;

use std::fs;

use cardcopy_core::classify::Category;
use cardcopy_core::library::{IndexOptions, IndexService};
use p4_common::*;

#[test]
fn preparation_and_classification_write_nothing_to_card_or_projects() {
    let env = Env::with_card(3);
    for rel in pair_rels(1) {
        let name = rel.rsplit('/').next().unwrap();
        env.manual_copy(&rel, &format!("A/{name}"));
    }
    // 同名、拍摄信息相同、内容不同：走到读拍摄信息的那条路。
    let [jpg, _] = pair_rels(2);
    let local = env.manual_copy(&jpg, "B/DSCF0002.JPG");
    rewrite_tail(&local, false);
    fs::write(env.local("B/notes.txt"), "mine").unwrap();
    // 索引不认的内容。
    fs::create_dir_all(env.local("B/.cardcopy/quarantine")).unwrap();
    fs::create_dir_all(env.local("$RECYCLE.BIN")).unwrap();
    for rel in pair_rels(3) {
        let name = rel.rsplit('/').next().unwrap();
        env.manual_copy(&rel, &format!("B/.cardcopy/quarantine/{name}"));
        env.manual_copy(&rel, &format!("$RECYCLE.BIN/{name}"));
        env.manual_copy(&rel, &format!("B/{name}.cardcopy-part"));
    }

    let card_before = tree(&env.card_dir());
    let storage_before = tree(&env.storage());

    for _ in 0..2 {
        let index = env.index();
        let c = env.classify(&index);
        assert_eq!(c.total(Category::SuspectUnverified).0, 2);
        assert_eq!(c.total(Category::SuspectDiffers).0, 1);
        assert_eq!(
            c.total(Category::New).0,
            3,
            "回收站、隔离区、临时文件不算备份"
        );
    }

    assert_eq!(tree(&env.card_dir()), card_before);
    assert_eq!(tree(&env.storage()), storage_before);
    assert!(env.data().join("library").is_dir(), "索引库在数据目录");
}

/// 软件的数据目录放在存储根目录里面时（便携使用），里面的东西不能算备份。
#[test]
fn data_dir_inside_the_storage_root_is_not_indexed() {
    let env = Env::with_card(1);
    let data = env.local("CardCopyHome/data");
    for rel in pair_rels(1) {
        let name = rel.rsplit('/').next().unwrap();
        env.manual_copy(&rel, &format!("CardCopyHome/data/quarantine/s1/{name}"));
    }
    let index = IndexService::start(
        &data,
        env.storage(),
        env.platform.clone(),
        IndexOptions::default(),
        |_| {},
    );
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert_eq!(index.status().files, 0);
    // 运行中新放进去的也不算。
    fs::write(data.join("quarantine/s1/later.bin"), "x").unwrap();
    assert!(index.wait_settled(WAIT));
    assert_eq!(index.status().files, 0);
    assert_all(&env.classify(&index), Category::New);
}
