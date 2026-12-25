//! 安全审查 L3（R3.6）：靠本次插卡里的确认显示成「已备份」的文件，本地副本后来被改了
//! 内容（头尾不变、大小和修改时间还原）或删掉，就不能再显示「已备份」，「只拷新素材」
//! 也不能因此漏拷它。

mod p4_common;
mod p5_common;

use cardcopy_core::classify::{Category, reason};
use cardcopy_core::plan::UnknownPolicy;

use p4_common::{Env, assert_all, rels_in, spec};
use p5_common::{Insertion, NEW_ONLY, flip_middle_keeping_time};

/// 文件大到中间字节不在快速指纹（开头、结尾各 64 KB）里。
const BIG: usize = 200 * 1024;

const RAF: &str = "DCIM/104_FUJI/DSCF0002.RAF";
const JPG: &str = "DCIM/104_FUJI/DSCF0002.JPG";

/// 卡上两对照片都手动复制过一份（没有本软件的拷贝记录）。
fn manually_backed_up() -> Env {
    let env = Env::new();
    for n in 1..=2 {
        cardcopy_core::fixture::media::put_fuji_pair(&env.card_dir(), n, &spec(n), BIG).unwrap();
    }
    for n in 1..=2 {
        for ext in ["JPG", "RAF"] {
            let rel = format!("DCIM/104_FUJI/DSCF{n:04}.{ext}");
            env.manual_copy(&rel, &format!("by-hand/DSCF{n:04}.{ext}"));
        }
    }
    env
}

#[test]
fn a_verified_copy_that_changed_or_vanished_stops_counting_as_backed_up() {
    let env = manually_backed_up();
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_all(&s.classes, Category::SuspectUnverified);
    assert_eq!(s.verify(&env).confirmed.len(), 4);
    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    assert_all(&shown, Category::BackedUp);

    // 核实之后改本地副本中间的内容，大小、修改时间不变；快速指纹看不出来。
    flip_middle_keeping_time(&env.local("by-hand/DSCF0002.RAF"));
    // 另删一个。
    std::fs::remove_file(env.local("by-hand/DSCF0002.JPG")).unwrap();

    // 用改动之前算出来的分类结果叠加：两个都不能再说「已备份」。
    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    for rel in [RAF, JPG] {
        assert_eq!(
            shown.file(rel).unwrap().category,
            Category::SuspectUnverified,
            "{rel}"
        );
    }
    assert_eq!(rels_in(&shown, Category::BackedUp).len(), 2);

    // 重新对账、重新分类后叠加：改过内容的仍是「疑似」，删掉的成了新素材。
    index.refresh(&[env.local("by-hand")]);
    s.refresh(&env, &index);
    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    assert_eq!(
        shown.file(RAF).unwrap().category,
        Category::SuspectUnverified
    );
    assert_eq!(shown.file(JPG).unwrap().category, Category::New);

    // 「只拷新素材」拷删掉的那个；改过的归「疑似」（默认不拷，界面单独列出可一键加入）。
    s.classes = shown;
    let report = s
        .copy(&env, "again", NEW_ONLY, UnknownPolicy::Copy)
        .unwrap();
    let copied: Vec<&str> = report.entries.iter().map(|e| e.source.as_str()).collect();
    assert_eq!(copied, [JPG]);
}

#[test]
fn a_recorded_backup_whose_confirmed_copy_changed_is_downgraded() {
    // 本软件拷过（有拷贝记录，分类本来就是「已备份」）；本次核实读过之后它被改了。
    let env = Env::new();
    cardcopy_core::fixture::media::put_fuji_pair(&env.card_dir(), 2, &spec(2), BIG).unwrap();
    env.copy_into("old");
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_all(&s.classes, Category::BackedUp);
    assert_eq!(s.verify(&env).confirmed.len(), 2);
    flip_middle_keeping_time(&env.local("old/104_FUJI/DSCF0002.RAF"));

    let shown = s.basis.annotate(&s.classes, env.platform.as_ref());
    let raf = shown.file(RAF).unwrap();
    assert_eq!(
        (raf.category, raf.reason),
        (Category::SuspectUnverified, reason::LOCAL_CHANGED)
    );
    assert_eq!(shown.file(JPG).unwrap().category, Category::BackedUp);
}
