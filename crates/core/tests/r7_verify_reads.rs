//! P5-4：核实必须真读。之前备份的文件在完整核实前不可清除；核实读取的字节数等于卡和
//! 本地两侧文件大小之和；本地副本内容改了、大小和修改时间还原了，核实必须失败。

mod p4_common;
mod p5_common;

use cardcopy_core::classify::{Category, reason};
use cardcopy_core::clear::{ClearMode, UnconfirmedKind, code, delete_files, quick_format};
use cardcopy_core::verify::code as verify_code;

use p4_common::{Env, assert_all, spec, tree};
use p5_common::{Insertion, flip_middle_keeping_time, kept, needs_ack, planned};

/// 文件大到中间字节不在快速指纹（开头、结尾各 64 KB）里。
const BIG: usize = 200 * 1024;

fn backed_up_card(pairs: u32) -> Env {
    let env = Env::new();
    for n in 1..=pairs {
        cardcopy_core::fixture::media::put_fuji_pair(&env.card_dir(), n, &spec(n), BIG).unwrap();
    }
    env.copy_into("old");
    env
}

fn media_bytes(s: &Insertion) -> u64 {
    s.files.iter().map(|f| f.size).sum()
}

#[test]
fn nothing_is_clearable_until_both_sides_are_read() {
    let env = backed_up_card(3);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    // 显示上全是「已备份」——这不是清卡依据。
    assert_all(&s.classes, Category::BackedUp);
    for mode in [ClearMode::DeleteFiles, ClearMode::QuickFormat] {
        let e = s.evaluate(&env, mode, false).unwrap();
        assert_eq!(e.breakdown.clear.files, 0);
        assert_eq!(kept(&e), [(UnconfirmedKind::NotVerified, 6)]);
        match mode {
            ClearMode::DeleteFiles => {
                assert_eq!(e.decision.unwrap_err().code, code::NOTHING_COPIED);
            }
            ClearMode::QuickFormat => {
                needs_ack(&env, e);
            }
        }
    }
    assert!(env.platform.verify_reads.lock().unwrap().is_empty());

    let v = s.verify(&env);
    assert_eq!(
        (v.confirmed.len(), v.failed.len(), v.cancelled),
        (6, 0, false)
    );
    let size = media_bytes(&s);
    assert_eq!(v.card_bytes_read, size, "卡上每个文件完整读一遍");
    assert_eq!(v.local_bytes_read, size, "本地副本也完整读一遍");
    let reads = env.platform.verify_reads.lock().unwrap().clone();
    let card_reads = reads
        .iter()
        .filter(|p| p.starts_with(env.card_dir()))
        .count();
    let local_reads = reads
        .iter()
        .filter(|p| p.starts_with(env.storage()))
        .count();
    assert_eq!((card_reads, local_reads, reads.len()), (6, 6, 12));

    let plan = s.plan(&env, ClearMode::QuickFormat, false);
    assert_eq!(plan.breakdown.verified.files, 6);
    assert_eq!(plan.breakdown.copied.files, 0);
    assert!(s.pending(&env).is_empty(), "核实过的不用再读");
}

#[test]
fn a_rewrite_that_restores_size_and_mtime_fails_verification() {
    let env = backed_up_card(2);
    let victim = env.local("old/104_FUJI/DSCF0001.RAF");
    let (len, modified) = {
        let m = std::fs::metadata(&victim).unwrap();
        (m.len(), m.modified().unwrap())
    };
    flip_middle_keeping_time(&victim);
    let now = std::fs::metadata(&victim).unwrap();
    assert_eq!((now.len(), now.modified().unwrap()), (len, modified));

    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    // 快速指纹、拷贝记录、大小、时间全都对得上：显示仍是「已备份」。
    assert_all(&s.classes, Category::BackedUp);
    let v = s.verify(&env);
    assert_eq!(
        (v.confirmed.len(), v.failed.len()),
        (3, 1),
        "{:?}",
        v.failed
    );
    assert_eq!(v.failed[0].code, verify_code::CONTENT_DIFFERS);
    assert_eq!(v.failed[0].rel, "DCIM/104_FUJI/DSCF0001.RAF");

    let format = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&format), [(UnconfirmedKind::VerifyFailed, 1)]);
    needs_ack(&env, format);
    let plan = s.plan(&env, ClearMode::DeleteFiles, false);
    assert!(!planned(&plan).contains(&v.failed[0].rel));
    assert_eq!(planned(&plan).len(), 3);

    // 显示也跟着改：不能再说它「已备份」。
    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    let class = shown.file(&v.failed[0].rel).unwrap();
    assert_eq!(
        (class.category, class.reason),
        (Category::SuspectDiffers, reason::VERIFY_DIFFERS)
    );
    // 试过没通过的不会自动反复读。
    assert!(s.pending(&env).is_empty());
}

#[test]
fn a_rewrite_after_verification_voids_it() {
    let env = backed_up_card(2);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_eq!(s.verify(&env).confirmed.len(), 4);
    let format = s.plan(&env, ClearMode::QuickFormat, false);
    flip_middle_keeping_time(&env.local("old/104_FUJI/DSCF0002.RAF"));

    // 预检发现。
    let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&e), [(UnconfirmedKind::LocalGone, 1)]);
    // 拿着改之前生成的计划执行，也发现。
    let card_before = tree(&env.card_dir());
    let err = quick_format(&format, env.platform.as_ref(), &mut env.cfg.clone()).unwrap_err();
    assert_eq!(err.code(), code::CHANGED_SINCE_PREVIEW, "{err}");
    assert!(env.platform.formatted.lock().unwrap().is_empty());
    assert_eq!(tree(&env.card_dir()), card_before);
    // 重新核实：它读出来内容不同。
    let v = s.verify(&env);
    assert_eq!((v.confirmed.len(), v.failed.len()), (0, 1));
    let plan = s.plan(&env, ClearMode::DeleteFiles, false);
    let done = delete_files(&plan, env.platform.as_ref(), &mut |_, _| {}).unwrap();
    assert_eq!(done.deleted, 3);
    assert!(env.card_file("DCIM/104_FUJI/DSCF0002.RAF").is_file());
}
