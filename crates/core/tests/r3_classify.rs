//! P4：备份分类。改名与移动、索引过期与重建、多份副本与拷贝记录、删除记录、保守性。

mod p4_common;

use std::fs;
use std::path::Path;

use cardcopy_core::classify::{Category, Classification, incomplete, reason};
use cardcopy_core::library::{IndexOptions, IndexState, db_path};
use cardcopy_core::records::{
    Appender, CULLED_FILE, CardFileId, CulledRecord, RECORD_VERSION, records_dir,
};
use p4_common::*;

const PAIRS: u32 = 4;

/// 每个文件匹配到的本地文件都在 `prefix` 下，而且确实存在。
fn all_matches_under(c: &Classification, prefix: &str) {
    for f in &c.files {
        assert!(!f.matches.is_empty(), "{} 没有匹配", f.rel);
        for m in &f.matches {
            assert!(m.rel.starts_with(prefix), "{} → {}", f.rel, m.rel);
            assert!(m.path.is_file(), "{}", m.path.display());
        }
    }
}

#[test]
fn rename_move() {
    let env = Env::with_card(PAIRS);
    // 一部分用本软件拷贝（有记录），另一对只手动复制。
    env.copy_into("2026.11.27 - Game");
    put_file(
        &env.card_dir(),
        "DCIM/104_FUJI/DSCF0900.JPG",
        &cardcopy_core::fixture::media::jpeg(&spec(900)),
        PADDING,
    );
    env.manual_copy("DCIM/104_FUJI/DSCF0900.JPG", "manual/DSCF0900.JPG");

    let index = env.index();
    let before = env.classify(&index);
    assert!(before.complete(), "{:?}", before.incomplete);
    assert_eq!(before.total(Category::BackedUp).0, 2 * PAIRS as usize);
    assert_eq!(
        rels_in(&before, Category::SuspectUnverified),
        ["DCIM/104_FUJI/DSCF0900.JPG"]
    );
    let expected = categories(&before);

    // 运行中改项目文件夹名。
    fs::rename(env.local("2026.11.27 - Game"), env.local("Renamed")).unwrap();
    assert!(index.wait_settled(WAIT));
    let after = env.classify(&index);
    assert_eq!(categories(&after), expected);
    assert_eq!(after.stats.read_errors, 0);

    // 运行中移到根目录下另一层。
    fs::create_dir_all(env.local("archive/2026")).unwrap();
    fs::rename(env.local("Renamed"), env.local("archive/2026/Renamed")).unwrap();
    fs::rename(env.local("manual"), env.local("archive/manual")).unwrap();
    assert!(index.wait_settled(WAIT));
    let moved = env.classify(&index);
    assert_eq!(categories(&moved), expected);
    all_matches_under(&moved, "archive/");

    // 重启后结果不变。
    drop(index);
    let index = env.index();
    assert_eq!(categories(&env.classify(&index)), expected);

    // 关闭时再改名移动一次，启动对账后结果不变。
    drop(index);
    fs::create_dir_all(env.local("deep/er")).unwrap();
    fs::rename(
        env.local("archive"),
        env.local("deep/er/moved while closed"),
    )
    .unwrap();
    let index = env.index();
    let closed = env.classify(&index);
    assert_eq!(categories(&closed), expected);
    all_matches_under(&closed, "deep/er/");
    assert!(closed.complete(), "{:?}", closed.incomplete);
}

/// 拷好、分类过（指纹进了缓存）之后在软件外删改本地文件。返回各情况的卡上路径。
fn damage_local_files(env: &Env) -> [String; 3] {
    let [deleted, _] = pair_rels(1);
    let [rewritten, _] = pair_rels(2);
    let [restored_time, _] = pair_rels(3);
    let local = |card_rel: &str| env.local(&format!("P/{}", &card_rel["DCIM/".len()..]));
    fs::remove_file(local(&deleted)).unwrap();
    rewrite_tail(&local(&rewritten), false);
    // 内容改了，大小和修改时间还原成原样：靠文件系统的变化时间发现缓存过期。
    rewrite_tail(&local(&restored_time), true);
    [deleted, rewritten, restored_time]
}

fn check_damaged(c: &Classification, damaged: &[String; 3]) {
    let [deleted, rewritten, restored_time] = damaged;
    // 本软件拷过，后来在软件外删掉了：不再当成新素材。
    let gone = c.file(deleted).unwrap();
    assert_eq!(gone.category, Category::CopiedBefore);
    assert_eq!(gone.reason, reason::COPIED_BEFORE);
    assert!(gone.matches.is_empty());
    for rel in [rewritten, restored_time] {
        // 同名、拍摄信息相同、内容变了。
        assert_eq!(
            c.file(rel).unwrap().category,
            Category::SuspectDiffers,
            "{rel}"
        );
        assert_eq!(c.file(rel).unwrap().reason, reason::CONTENT_DIFFERS);
    }
    for f in &c.files {
        if !damaged.contains(&f.rel) {
            assert_eq!(f.category, Category::BackedUp, "{}", f.rel);
        }
    }
}

#[test]
fn stale_index() {
    let env = Env::with_card(PAIRS);
    env.copy_into("P");
    // 不监视变化：索引对之后的删改一无所知。
    let blind = IndexOptions {
        watch: false,
        ..Default::default()
    };
    let index = env.index_with(blind.clone());
    let first = env.classify(&index);
    assert_all(&first, Category::BackedUp);
    assert!(first.stats.files_read > 0);

    let records = fs::read(records_dir(&env.data()).join("copied.jsonl")).unwrap();
    let damaged = damage_local_files(&env);
    let stale = env.classify(&index);
    check_damaged(&stale, &damaged);
    assert!(stale.stats.stale >= 1);

    // 删掉索引库文件。
    let db = db_path(&env.data(), &index.info().unwrap().key);
    drop(index);
    fs::remove_file(&db).unwrap();
    let index = env.index_with(blind.clone());
    check_damaged(&env.classify(&index), &damaged);

    // 把索引库写成垃圾：自动改名留底并重建。
    drop(index);
    fs::write(&db, vec![0x42u8; 8192]).unwrap();
    let index = env.index_with(blind.clone());
    check_damaged(&env.classify(&index), &damaged);
    assert!(db.with_extension("sqlite.bad").is_file(), "坏库改名留底");

    // 库结构被别的东西改坏。
    drop(index);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("UPDATE meta SET value='999' WHERE key='schema_version'")
        .unwrap();
    drop(conn);
    let index = env.index_with(blind);
    check_damaged(&env.classify(&index), &damaged);

    assert_eq!(
        fs::read(records_dir(&env.data()).join("copied.jsonl")).unwrap(),
        records,
        "记录文件不受索引库影响"
    );
}

fn assert_nothing_positive(c: &Classification, code: &str) {
    assert!(c.has_incomplete(code), "{:?}", c.incomplete);
    assert!(!c.complete());
    assert_all(c, Category::New);
}

fn set_readonly(path: &Path, readonly: bool) {
    let mut p = fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    p.set_readonly(readonly);
    fs::set_permissions(path, p).unwrap();
}

/// 索引库只读或查询出错：不认定任何已备份，并说明结果不完整。
#[test]
fn index_errors_never_claim_backed_up() {
    let env = Env::with_card(2);
    env.copy_into("P");
    let index = env.index();
    assert_all(&env.classify(&index), Category::BackedUp);
    let db = db_path(&env.data(), &index.info().unwrap().key);
    drop(index);

    set_readonly(&db, true);
    let index = env.start_index(IndexOptions::default());
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Error));
    assert_nothing_positive(&env.classify(&index), incomplete::INDEX_ERROR);
    drop(index);
    set_readonly(&db, false);

    // 运行中表没了：这一次不认定任何结论，之后重建恢复。
    let index = env.index();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("DROP TABLE facts").unwrap();
    drop(conn);
    assert_nothing_positive(&env.classify(&index), incomplete::INDEX_ERROR);
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert_all(&env.classify(&index), Category::BackedUp);
}

#[test]
fn unavailable_root_and_unreadable_records() {
    let env = Env::with_card(2);
    env.copy_into("P");
    let index = env.index();

    // 记录读不出来（路径被一个目录占住）：只能是疑似。
    let copied = records_dir(&env.data()).join("copied.jsonl");
    let aside = copied.with_extension("aside");
    fs::rename(&copied, &aside).unwrap();
    fs::create_dir(&copied).unwrap();
    let c = env.classify(&index);
    assert!(
        c.has_incomplete(incomplete::RECORDS_ERROR),
        "{:?}",
        c.incomplete
    );
    assert_all(&c, Category::SuspectUnverified);
    fs::remove_dir(&copied).unwrap();
    fs::rename(&aside, &copied).unwrap();
    assert_all(&env.classify(&index), Category::BackedUp);

    // 根目录不见了（拔掉外置盘）。
    let away = env.root.join("unplugged");
    drop(index);
    fs::rename(env.storage(), &away).unwrap();
    let index = env.start_index(IndexOptions::default());
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Unavailable));
    assert_nothing_positive(&env.classify(&index), incomplete::ROOT_UNAVAILABLE);
    // 接回来后自动恢复。
    fs::rename(&away, env.storage()).unwrap();
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert_all(&env.classify(&index), Category::BackedUp);

    // 没有设置根目录。
    let none = env.classify_card(&env.card(), &env.analyze(), None);
    assert_nothing_positive(&none, incomplete::NO_ROOT);
}

#[test]
fn multi_copy_and_provenance() {
    let env = Env::with_card(2);
    env.copy_into("first");
    let rels: Vec<String> = (1..=2).flat_map(pair_rels).collect();
    for rel in &rels {
        env.manual_copy(
            rel,
            &format!("second/sub/{}", rel.rsplit('/').next().unwrap()),
        );
    }
    // 只有手动复制、从没用本软件拷过的一对。
    put_fuji_into_card(&env, 7);
    for rel in pair_rels(7) {
        env.manual_copy(&rel, &format!("hand/{}", rel.rsplit('/').next().unwrap()));
    }

    let index = env.index();
    let c = env.classify(&index);
    for rel in &rels {
        let f = c.file(rel).unwrap();
        assert_eq!(f.category, Category::BackedUp, "{rel}");
        assert_eq!(f.reason, reason::BACKED_UP);
        let found: Vec<&str> = f.matches.iter().map(|m| m.folder()).collect();
        assert_eq!(found, ["first/104_FUJI", "second/sub"], "有记录的排在前面");
    }
    for rel in pair_rels(7) {
        let f = c.file(&rel).unwrap();
        assert_eq!(f.category, Category::SuspectUnverified, "{rel}");
        assert_eq!(f.reason, reason::NO_RECORD);
        assert_eq!(f.matches.len(), 1);
    }

    // 删掉本软件拷的那份：剩下的是没核实过内容的副本。
    fs::remove_dir_all(env.local("first")).unwrap();
    assert!(index.wait_settled(WAIT));
    let c = env.classify(&index);
    for rel in &rels {
        let f = c.file(rel).unwrap();
        assert_eq!(f.category, Category::SuspectUnverified, "{rel}");
        assert_eq!(f.reason, reason::RECORD_MISMATCH);
    }

    // 换了一张内容不同、路径和大小相同的卡：记录对不上这个卡文件。
    let [jpg, _] = pair_rels(1);
    env.copy_into("again");
    rewrite_tail(&env.card_file(&jpg), true);
    assert!(index.wait_settled(WAIT));
    assert_eq!(
        env.classify(&index).file(&jpg).unwrap().category,
        Category::SuspectDiffers
    );
}

fn put_fuji_into_card(env: &Env, n: u32) {
    cardcopy_core::fixture::media::put_fuji_pair(&env.card_dir(), n, &spec(n), PADDING).unwrap();
}

#[test]
fn culled_records_only_count_for_this_root() {
    let env = Env::with_card(2);
    let report = env.copy_into("P");
    let index = env.index();
    let root_key = index.info().unwrap().key;
    let analyzed = env.analyze();

    // 按第二轮 P10 的做法合成删除记录：记下当初的卡上文件，再删掉本地文件。
    let mut out = Appender::open(&env.data(), CULLED_FILE).unwrap();
    let mut culled = Vec::new();
    for (i, file) in analyzed.iter().enumerate().take(2) {
        let key = file.info.quick_key.unwrap();
        let entry = report
            .entries
            .iter()
            .find(|e| e.source == file.rel)
            .unwrap();
        let dest = entry.dest.clone().unwrap();
        fs::remove_file(report.project_dir().join(&dest)).unwrap();
        out.append(&CulledRecord {
            v: RECORD_VERSION,
            at: "2026-12-01T00:00:00+00:00".into(),
            // 第二个记在别的存储根目录名下。
            root_key: if i == 0 {
                root_key.clone()
            } else {
                "other".into()
            },
            rel: format!("P/{dest}"),
            full_hash: entry.hash.clone(),
            alg: None,
            card_fingerprint: None,
            session_id: None,
            card: CardFileId {
                rel: file.rel.clone(),
                size: file.size,
                mtime_ns: file
                    .modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos() as u64,
                quick: key.hex(),
            },
        })
        .unwrap();
        culled.push(file.rel.clone());
    }
    out.sync().unwrap();
    assert!(index.wait_settled(WAIT));

    let c = env.classify(&index);
    assert_eq!(c.file(&culled[0]).unwrap().category, Category::Culled);
    assert_eq!(c.file(&culled[0]).unwrap().reason, reason::CULLED);
    assert_eq!(
        c.file(&culled[1]).unwrap().category,
        Category::CopiedBefore,
        "别的存储位置的删除记录不算；这里有拷贝记录，所以是「以前拷过」"
    );

    // 从回收站找回来（本地又有了一份）：以现在存在的文件为准。
    env.manual_copy(&culled[0], "restored/file");
    assert!(index.wait_settled(WAIT));
    assert_eq!(
        env.classify(&index).file(&culled[0]).unwrap().category,
        Category::SuspectUnverified
    );
}

/// 「以前拷过」：只认当前存储根目录下、身份完全一致的拷贝记录。
#[test]
fn copied_before_needs_a_matching_record_for_this_root() {
    let mut env = Env::with_card(PAIRS);
    env.copy_into("P");
    fs::remove_dir_all(env.local("P")).unwrap();
    let index = env.index();
    let c = env.classify(&index);
    assert_all(&c, Category::CopiedBefore);

    // 卡上同名位置换了一张照片（大小、修改时间或内容不同）：是新素材。
    let [jpg, raf] = pair_rels(1);
    let time = fs::metadata(env.card_file(&jpg))
        .unwrap()
        .modified()
        .unwrap();
    rewrite_tail(&env.card_file(&jpg), true); // 只有内容不同
    fs::OpenOptions::new()
        .write(true)
        .open(env.card_file(&raf))
        .unwrap()
        .set_modified(time + std::time::Duration::from_secs(9))
        .unwrap(); // 只有修改时间不同
    // 同一个文件换到卡上别的位置也不算。
    let [moved, _] = pair_rels(2);
    fs::rename(
        env.card_file(&moved),
        env.card_file("DCIM/104_FUJI/DSCF0777.JPG"),
    )
    .unwrap();
    let c = env.classify(&index);
    for rel in [jpg.as_str(), raf.as_str(), "DCIM/104_FUJI/DSCF0777.JPG"] {
        assert_eq!(c.file(rel).unwrap().category, Category::New, "{rel}");
    }
    assert_eq!(c.total(Category::CopiedBefore).0, PAIRS as usize * 2 - 3);
    drop(index);

    // 换一个存储根目录：那里没有拷过。
    let other = env.root.join("Other");
    fs::create_dir_all(&other).unwrap();
    env.cfg.default_root = Some(other.clone());
    let index = cardcopy_core::library::IndexService::start(
        env.root.join("data2"),
        other,
        env.platform.clone(),
        IndexOptions::default(),
        |_| {},
    );
    assert!(index.wait_settled(WAIT));
    assert_all(&env.classify(&index), Category::New);
}

/// 卡不能和它自己比。
#[test]
fn the_card_never_matches_itself() {
    // 存储根目录就是（或在）素材卡上。
    let mut env = Env::with_card(2);
    env.cfg.default_root = Some(env.card_dir());
    let index = cardcopy_core::library::IndexService::start(
        env.data(),
        env.card_dir(),
        env.platform.clone(),
        IndexOptions::default(),
        |_| {},
    );
    assert!(index.wait_settled(WAIT));
    let c = env.classify_card(&env.card(), &env.analyze(), Some(&index));
    assert_nothing_positive(&c, incomplete::ROOT_ON_CARD);
    drop(index);

    // 来源是可移动卡上的一个文件夹，存储根目录在同一张卡的另一个文件夹：卡上的另一份
    // 不算备份。同样的目录结构在固定硬盘上照常对比。
    let env = Env::with_card(1);
    for rel in pair_rels(1) {
        env.manual_copy(&rel, rel.rsplit('/').next().unwrap());
    }
    let index = env.index();
    assert_all(&env.classify(&index), Category::SuspectUnverified);
    env.platform
        .insert(cardcopy_platform::mock::MockPlatform::removable(
            &env.root, "SD", 7,
        ));
    assert_nothing_positive(&env.classify(&index), incomplete::ROOT_ON_CARD);
    drop(index);

    // 素材卡是存储根目录里的一个文件夹：它自己的文件不算备份。
    let env = Env::new();
    let inner = env.local("incoming");
    cardcopy_core::fixture::media::put_fuji_pair(&inner, 1, &spec(1), PADDING).unwrap();
    let card = cardcopy_core::card::virtual_card(&inner, &env.cfg).unwrap();
    let files = analyze(&card, &env.cfg, &env.platform);
    let index = env.index();
    let c = env.classify_card(&card, &files, Some(&index));
    assert_all(&c, Category::New);
    assert!(c.complete(), "{:?}", c.incomplete);
    drop(index);

    // 存储根目录里有指向卡上文件的硬链接：是同一个物理文件，不算备份。
    let env = Env::with_card(1);
    for rel in pair_rels(1) {
        let name = rel.rsplit('/').next().unwrap();
        fs::hard_link(env.card_file(&rel), env.local(name)).unwrap();
    }
    let index = env.index();
    assert_all(&env.classify(&index), Category::New);
}
