//! P9 验收 9（R3.9、R12.16，含 P6-3）：本软件打过标记的照片重新插卡仍算「已备份」，
//! 完整核实后可以清除；说不清「只差本软件写的标记」时一律不放行。
//!
//! 放行条件（见 [`cardcopy_core::verify`]）在每个反向用例里都要单独成立：别的软件改过、
//! 记录丢了、图像数据被动过、记录和实际内容对不上。清卡只做判断（`evaluate`），不执行。

mod p4_common;
mod p5_common;
mod p9_common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use cardcopy_core::classify::{Category, reason};
use cardcopy_core::clear::{ClearMode, UnconfirmedKind, pending_verification};
use cardcopy_core::config::HashAlgorithm;
use cardcopy_core::media::MediaKind;
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::records::{
    Appender, CHAIN_ALG, MARKED_FILE, MarkedRecord, RecordSet, records_dir,
};
use cardcopy_core::scan::{ScanRules, join_rel};
use cardcopy_core::tagging::Tagger;
use cardcopy_core::verify::{Verification, VerifyItem, attach_mark_proofs, code};
use cardcopy_core::verify_backup;
use cardcopy_core::xmp::{MarkEdit, jpeg};
use p4_common::{Env, assert_all, pair_rels, rels_in, spec};
use p5_common::{Insertion, NEW_ONLY, flip_middle_keeping_time};
use p9_common::{label, rate};

/// 大到中间字节不在快速指纹里。
const BIG: usize = 200 * 1024;

fn env_with_pairs() -> Env {
    let env = Env::new();
    for n in 1..=2 {
        cardcopy_core::fixture::media::put_fuji_pair(&env.card_dir(), n, &spec(n), BIG).unwrap();
    }
    env
}

/// 像应用那样打标：打标记录按存储根目录定位，带上拷贝记录里的算法。
fn mark(env: &Env, path: &Path, edit: &MarkEdit) {
    let data = env.data();
    let roots = [env.storage()];
    let algorithms: BTreeSet<String> = RecordSet::load(&data).unwrap().copy_algorithms();
    let kind = MediaKind::of_name(&path.file_name().unwrap().to_string_lossy());
    let written = Tagger {
        platform: env.platform.as_ref(),
        data_dir: &data,
        storage_roots: &roots,
        copy_algorithms: algorithms,
        fault: None,
    }
    .write(path, kind, edit)
    .unwrap_or_else(|e| panic!("{}: {}", path.display(), e.message()));
    assert!(written.changed);
}

fn items_for(env: &Env, s: &Insertion) -> Vec<VerifyItem> {
    let mut items = pending_verification(
        &s.basis,
        Some(&s.classes),
        &s.files,
        env.platform.as_ref(),
        false,
    );
    let records = RecordSet::load(&env.data()).unwrap();
    attach_mark_proofs(&mut items, &s.files, &records);
    items
}

fn verify_items(
    env: &Env,
    s: &mut Insertion,
    items: &[VerifyItem],
    alg: HashAlgorithm,
) -> Verification {
    let result = verify_backup(
        &s.card,
        items,
        alg,
        env.platform.as_ref(),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    s.basis
        .record_verification(&result, &ScanRules::for_card(&s.card, &env.cfg));
    result
}

fn verify(env: &Env, s: &mut Insertion) -> Verification {
    let items = items_for(env, s);
    verify_items(env, s, &items, HashAlgorithm::Blake3)
}

fn confirmed(v: &Verification) -> BTreeSet<String> {
    v.confirmed.iter().map(|c| c.rel.clone()).collect()
}

/// 快速格式化时是否全部有备份（不用用户额外确认）。
fn may_format(env: &Env, s: &Insertion) -> bool {
    s.evaluate(env, ClearMode::QuickFormat, false)
        .unwrap()
        .decision
        .is_ok_and(|plan| !plan.needs_unbacked_ack())
}

fn clearable(env: &Env, s: &Insertion) -> BTreeSet<String> {
    s.evaluate(env, ClearMode::DeleteFiles, false)
        .unwrap()
        .decision
        .map(|plan| plan.clearable.iter().map(|f| f.rel.clone()).collect())
        .unwrap_or_default()
}

/// 拷一份、打标、拔卡再插：返回新的一次插卡。
fn copied_then_marked(env: &Env) -> (cardcopy_core::library::IndexService, Insertion) {
    env.copy_into("trip");
    for n in 1..=2 {
        for rel in pair_rels(n) {
            mark(env, &local_of(env, &rel), &rate(3));
        }
    }
    let index = env.index();
    let s = Insertion::new(env, &index);
    (index, s)
}

/// 卡上这个文件拷到 `trip` 里的位置（导出时不带相机的目录结构，按文件名找）。
fn local_of(env: &Env, rel: &str) -> PathBuf {
    local_in(&env.local("trip"), rel)
}

fn local_in(project: &Path, rel: &str) -> PathBuf {
    let name = rel.rsplit('/').next().unwrap();
    let mut all = Vec::new();
    files_under(project, &mut all);
    all.into_iter()
        .find(|p| p.file_name().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("{} 里没有 {name}", project.display()))
}

#[test]
fn marked_photos_stay_backed_up_and_can_be_cleared_after_verification() {
    let env = env_with_pairs();
    let (_index, mut s) = copied_then_marked(&env);
    assert_all(&s.classes, Category::BackedUp);
    let [jpg, raf] = pair_rels(1);
    assert_eq!(
        s.classes.file(&jpg).unwrap().reason,
        reason::BACKED_UP_MARKED
    );
    assert_eq!(s.classes.file(&raf).unwrap().reason, reason::BACKED_UP);
    assert_all(
        &s.basis.annotate(&s.classes, env.platform.as_ref()),
        Category::BackedUp,
    );
    // 没有要拷的新素材。
    assert!(
        s.copy(&env, "again", NEW_ONLY, UnknownPolicy::default())
            .is_err()
    );
    assert!(!env.local("again").exists());

    // 分类本身不是清卡依据。
    assert!(!may_format(&env, &s));
    assert!(clearable(&env, &s).is_empty());
    let result = verify(&env, &mut s);
    assert!(result.failed.is_empty(), "{:?}", result.failed);
    assert_eq!(result.confirmed.len(), 4);
    assert_eq!(clearable(&env, &s).len(), 4);
    assert!(may_format(&env, &s));
}

#[test]
fn many_edits_and_other_copy_algorithms_still_chain() {
    let mut env = env_with_pairs();
    env.cfg.hash_algorithm = HashAlgorithm::Sha256;
    env.copy_into("trip");
    let jpg = local_of(&env, &pair_rels(1)[0]);
    for edit in [
        rate(1),
        label(Some("Red")),
        rate(-1),
        rate(0),
        label(None),
        rate(5),
    ] {
        mark(&env, &jpg, &edit);
    }
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_all(&s.classes, Category::BackedUp);
    // 核实用的算法和拷贝时不一样也要能对上。
    let items = items_for(&env, &s);
    let result = verify_items(&env, &mut s, &items, HashAlgorithm::Blake3);
    assert_eq!(result.confirmed.len(), 4, "{:?}", result.failed);
    assert!(may_format(&env, &s));
}

#[test]
fn missing_records_mean_suspect_and_never_clearable() {
    for delete_index in [false, true] {
        let env = env_with_pairs();
        let (index, s) = copied_then_marked(&env);
        drop(index);
        drop(s);
        fs::remove_dir_all(records_dir(&env.data())).unwrap();
        if delete_index {
            let _ = fs::remove_dir_all(env.data().join("library"));
        }
        let mut env = env;
        env.records = Default::default();
        let index = env.index();
        let mut s = Insertion::new(&env, &index);
        assert!(
            rels_in(&s.classes, Category::BackedUp).is_empty(),
            "{:?}",
            s.classes.files
        );
        assert!(rels_in(&s.classes, Category::New).is_empty());
        let result = verify(&env, &mut s);
        // RAF 本身没改过，逐字节一致照样能核实；打过标的 JPG 不行。
        for n in 1..=2 {
            assert!(!confirmed(&result).contains(&pair_rels(n)[0]));
        }
        assert!(!may_format(&env, &s));
    }

    // 只丢了打标记录。
    let env = env_with_pairs();
    let (index, s) = copied_then_marked(&env);
    fs::remove_file(records_dir(&env.data()).join(MARKED_FILE)).unwrap();
    drop(s);
    let mut s = Insertion::new(&env, &index);
    let [jpg, raf] = pair_rels(1);
    assert_ne!(s.classes.file(&jpg).unwrap().category, Category::BackedUp);
    assert_eq!(s.classes.file(&raf).unwrap().category, Category::BackedUp);
    let result = verify(&env, &mut s);
    assert!(!confirmed(&result).contains(&jpg));
    assert!(!may_format(&env, &s));
}

/// 别的软件改写：保留本软件写的内容，另外动了 XMP 里的别的东西。
fn rewritten_by_someone_else(path: &Path) {
    let data = fs::read(path).unwrap();
    let from = b"Magpie ";
    let at = data.windows(from.len()).position(|w| w == from).unwrap();
    let mut changed = data.clone();
    changed[at..at + from.len()].copy_from_slice(b"Others ");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(path, changed).unwrap();
}

#[test]
fn another_program_in_the_chain_breaks_the_exception() {
    // 本软件打标 → 别人改写 → 本软件又打标：链在中间断了。
    let env = env_with_pairs();
    env.copy_into("trip");
    let [rel, _] = pair_rels(1);
    let jpg = local_of(&env, &rel);
    mark(&env, &jpg, &rate(2));
    rewritten_by_someone_else(&jpg);
    mark(&env, &jpg, &rate(4));
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_ne!(s.classes.file(&rel).unwrap().category, Category::BackedUp);
    let result = verify(&env, &mut s);
    assert!(!confirmed(&result).contains(&rel));
    assert!(!clearable(&env, &s).contains(&rel));
    assert!(!may_format(&env, &s));

    // 别人先改写（像 Bridge 打过星的照片）、本软件后打标：同样不适用。
    let env = env_with_pairs();
    env.copy_into("trip");
    let jpg = local_of(&env, &rel);
    mark_unrecorded(&jpg);
    mark(&env, &jpg, &rate(4));
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_ne!(s.classes.file(&rel).unwrap().category, Category::BackedUp);
    assert!(!confirmed(&verify(&env, &mut s)).contains(&rel));
    assert!(!may_format(&env, &s));
}

/// 不经过本软件记录地给 JPEG 写一个 XMP（等于别的软件写的）。
fn mark_unrecorded(path: &Path) {
    let data = fs::read(path).unwrap();
    let new = jpeg::rewrite(&data, &rate(3), "2020-01-01T00:00:00+00:00").unwrap();
    fs::write(path, new.bytes).unwrap();
}

#[test]
fn changed_image_data_is_caught_even_if_size_and_time_match() {
    let env = env_with_pairs();
    let (_index, mut s) = copied_then_marked(&env);
    let [rel, _] = pair_rels(1);
    // 打标以后图像数据坏了一个字节，大小和修改时间原样。
    flip_middle_keeping_time(&local_of(&env, &rel));
    let result = verify(&env, &mut s);
    assert!(!confirmed(&result).contains(&rel), "{:?}", result.confirmed);
    assert!(
        result
            .failed
            .iter()
            .any(|f| f.rel == rel && f.code == code::CONTENT_DIFFERS)
    );
    assert!(!may_format(&env, &s));
    assert!(!clearable(&env, &s).contains(&rel));
}

/// 就算记录本身被写错了（说「这个内容是本软件从原片改来的」），本质不一致也不放行。
#[test]
fn a_record_that_lies_about_the_image_is_not_enough() {
    let env = env_with_pairs();
    let (_index, mut s) = copied_then_marked(&env);
    let [rel, _] = pair_rels(1);
    let jpg = local_of(&env, &rel);
    flip_middle_keeping_time(&jpg);
    let path = records_dir(&env.data()).join(MARKED_FILE);
    let mut record: MarkedRecord = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<MarkedRecord>(l).unwrap())
        .find(|r| Path::new(&r.path) == jpg)
        .unwrap();
    let now = fs::read(&jpg).unwrap();
    record
        .after
        .hashes
        .insert(CHAIN_ALG.into(), blake3::hash(&now).to_hex().to_string());
    let mut appender = Appender::open(&env.data(), MARKED_FILE).unwrap();
    appender.append(&record).unwrap();
    drop(appender);
    let result = verify(&env, &mut s);
    assert!(!confirmed(&result).contains(&rel), "{:?}", result.confirmed);
    assert!(!may_format(&env, &s));
}

#[test]
fn verification_without_mark_records_attached_does_not_pass() {
    let env = env_with_pairs();
    let (_index, mut s) = copied_then_marked(&env);
    let mut items = items_for(&env, &s);
    for item in &mut items {
        item.marked.clear();
    }
    let result = verify_items(&env, &mut s, &items, HashAlgorithm::Blake3);
    assert!(!confirmed(&result).contains(&pair_rels(1)[0]));
    assert!(!may_format(&env, &s));
}

/// P6-3：同一次插卡里拷完再打标。显示仍是「已备份」；拷贝时的确认已经失效，清卡要
/// 重新完整核实。
#[test]
fn marking_in_the_same_insertion_keeps_the_display_and_requires_verification() {
    let env = env_with_pairs();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    s.copy(&env, "trip", NEW_ONLY, UnknownPolicy::default())
        .unwrap();
    s.refresh(&env, &index);
    assert!(may_format(&env, &s));
    let [rel, _] = pair_rels(1);
    mark(&env, &local_of(&env, &rel), &rate(4));

    // 用打标之前算出来的分类叠加：还不知道是自己改的，按保守的显示。
    let stale = s.basis.annotate(&s.classes, env.platform.as_ref());
    assert_ne!(stale.file(&rel).unwrap().category, Category::BackedUp);
    // 重新对比以后：已备份，而且不会被失效的确认降回「疑似」。
    index.refresh(&[local_of(&env, &rel).parent().unwrap().to_path_buf()]);
    s.refresh(&env, &index);
    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    assert_all(&shown, Category::BackedUp);
    assert_eq!(shown.file(&rel).unwrap().reason, reason::BACKED_UP_MARKED);

    // 清卡护栏没有放宽：改写过的那份要重新读过才算数。
    let blocked = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(p5_common::kept(&blocked), [(UnconfirmedKind::LocalGone, 1)]);
    p5_common::needs_ack(&env, blocked);
    assert!(!clearable(&env, &s).contains(&rel));
    let items = items_for(&env, &s);
    assert_eq!(items.iter().map(|i| &i.rel).collect::<Vec<_>>(), [&rel]);
    assert_eq!(confirmed(&verify(&env, &mut s)).len(), 1);
    assert!(may_format(&env, &s));

    // 认出来以后又被别人动过：不再显示「已备份」（R3.6），也不能清。
    rewritten_by_someone_else(&local_of(&env, &rel));
    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    assert_eq!(
        shown.file(&rel).unwrap().category,
        Category::SuspectUnverified
    );
    assert!(!may_format(&env, &s));
}

#[test]
fn moving_the_marked_folder_keeps_it_backed_up() {
    let env = env_with_pairs();
    let (index, s) = copied_then_marked(&env);
    drop(s);
    fs::rename(env.local("trip"), env.local("renamed trip")).unwrap();
    index.refresh(&[env.storage()]);
    let s = Insertion::new(&env, &index);
    assert_all(&s.classes, Category::BackedUp);
}

// ---------- 真实素材 ----------

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for item in fs::read_dir(dir).unwrap().flatten() {
        if item.path().is_dir() {
            files_under(&item.path(), out);
        } else {
            out.push(item.path());
        }
    }
}

/// realcard-small（只读）拷进测试目录 → 给拷出来的 JPG 和 RAF 打星 → 重新插卡。
#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_card_marked_copies_stay_backed_up() {
    let fixtures = p9_common::fixtures_dir();
    let source = fixtures.join("realcard-small");
    // 卡是真实素材目录的一份复制件：测试里对它的任何操作都碰不到 fixtures。
    let env = Env::new();
    let mut all = Vec::new();
    files_under(&source, &mut all);
    for file in &all {
        let to = env.card_dir().join(file.strip_prefix(&source).unwrap());
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(file, &to).unwrap();
    }
    let report = env.copy_into("trip");
    let marked: Vec<(String, PathBuf)> = report
        .entries
        .iter()
        .filter(|e| {
            let name = e.source.to_lowercase();
            name.ends_with(".jpg") || name.ends_with(".raf")
        })
        .map(|e| {
            (
                e.source.clone(),
                join_rel(&report.targets[e.target], e.dest.as_ref().unwrap()),
            )
        })
        .collect();
    assert!(marked.len() >= 40, "{}", marked.len());
    let raf_before: Vec<Vec<u8>> = marked
        .iter()
        .filter(|(rel, _)| rel.to_lowercase().ends_with(".raf"))
        .take(3)
        .map(|(_, p)| fs::read(p).unwrap())
        .collect();
    for (_, path) in &marked {
        mark(&env, path, &rate(3));
    }
    for ((_, path), before) in marked
        .iter()
        .filter(|(rel, _)| rel.to_lowercase().ends_with(".raf"))
        .zip(&raf_before)
    {
        assert!(&fs::read(path).unwrap() == before);
    }

    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    for (rel, _) in &marked {
        let class = s.classes.file(rel).unwrap();
        assert_eq!(
            class.category,
            Category::BackedUp,
            "{rel}: {}",
            class.reason
        );
    }
    assert!(rels_in(&s.classes, Category::New).is_empty());
    let result = verify(&env, &mut s);
    assert!(result.failed.is_empty(), "{:?}", result.failed);
    let can = clearable(&env, &s);
    for (rel, _) in &marked {
        assert!(can.contains(rel), "{rel}");
    }
    println!("打标 {} 个文件：全部已备份、核实后可清除", marked.len());

    // 删掉记录和索引：打过标的 JPG 变疑似，不能是已备份也不能是新素材。
    drop(index);
    drop(s);
    fs::remove_dir_all(records_dir(&env.data())).unwrap();
    let _ = fs::remove_dir_all(env.data().join("library"));
    let mut env = env;
    env.records = Default::default();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let result = verify(&env, &mut s);
    for (rel, _) in &marked {
        let category = s.classes.file(rel).unwrap().category;
        assert_ne!(category, Category::New, "{rel}");
        if rel.to_lowercase().ends_with(".jpg") {
            assert_ne!(category, Category::BackedUp, "{rel}");
            assert!(!confirmed(&result).contains(rel), "{rel}");
        }
    }
    assert!(!may_format(&env, &s));
}

/// campus-copy 里被 Bridge 改写过的 JPG：就算本软件又给它打了标，也仍然是疑似。
#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn bridge_rewritten_jpegs_stay_suspect() {
    let fixtures = p9_common::fixtures_dir();
    let mut campus = Vec::new();
    files_under(&fixtures.join("campus-copy"), &mut campus);
    let mut originals = Vec::new();
    files_under(&fixtures.join("realcard-full").join("DCIM"), &mut originals);
    campus.sort();
    let rewritten: Vec<(PathBuf, PathBuf)> = campus
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")))
        .filter_map(|p| {
            let original = originals.iter().find(|o| o.file_name() == p.file_name())?;
            let data = fs::read(p).unwrap();
            let rated = jpeg::read_raw(&data).ok()?.rating.as_deref() == Some("3");
            rated.then(|| (original.clone(), p.clone()))
        })
        .take(4)
        .collect();
    assert_eq!(rewritten.len(), 4);
    let env = Env::new();
    let mut locals = Vec::new();
    for (original, bridged) in &rewritten {
        let name = original.file_name().unwrap().to_string_lossy().into_owned();
        let card = env.card_file(&format!("DCIM/100TEST/{name}"));
        fs::create_dir_all(card.parent().unwrap()).unwrap();
        fs::copy(original, &card).unwrap();
        let local = env.local(&format!("by-hand/{name}"));
        fs::create_dir_all(local.parent().unwrap()).unwrap();
        fs::copy(bridged, &local).unwrap();
        locals.push((format!("DCIM/100TEST/{name}"), local));
    }
    for (_, local) in &locals {
        mark(&env, local, &rate(5));
    }
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    let result = verify(&env, &mut s);
    for (rel, _) in &locals {
        let category = s.classes.file(rel).unwrap().category;
        assert!(
            matches!(
                category,
                Category::SuspectDiffers | Category::SuspectUnverified
            ),
            "{rel}: {category:?}"
        );
        assert!(!confirmed(&result).contains(rel), "{rel}");
    }
    assert!(!may_format(&env, &s));
}
