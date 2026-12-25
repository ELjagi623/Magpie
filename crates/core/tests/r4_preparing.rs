//! P4（R3.5、R4.2、R4.3）：首次准备没做完时结果标为不完整、未匹配的算新素材、可以照常
//! 拷贝；准备可以取消，中断后接着做。

mod p4_common;

use std::fs;

use cardcopy_core::classify::{Category, incomplete};
use cardcopy_core::library::{IndexOptions, IndexState};
use p4_common::*;

const FOLDERS: u32 = 12;

/// 存储根目录里 12 个文件夹，每个放一对卡上照片的手动副本。
fn env() -> Env {
    let env = Env::with_card(FOLDERS);
    for n in 1..=FOLDERS {
        for rel in pair_rels(n) {
            let name = rel.rsplit('/').next().unwrap();
            env.manual_copy(&rel, &format!("project {n:02}/{name}"));
        }
    }
    env
}

fn held_after(dirs: usize) -> IndexOptions {
    IndexOptions {
        hold_after_dirs: Some(dirs),
        ..Default::default()
    }
}

#[test]
fn classification_during_preparation_is_incomplete_and_copy_still_works() {
    let env = env();
    // 根目录加 4 个项目文件夹之后停住。
    let index = env.start_index(held_after(5));
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Preparing && s.files == 8));
    let status = index.status();
    assert!(status.first_run);
    assert_eq!(status.pending_dirs, 8);

    let c = env.classify(&index);
    assert!(!c.complete());
    assert!(
        c.has_incomplete(incomplete::PREPARING),
        "{:?}",
        c.incomplete
    );
    // 已经列到的认得出，没列到的一律算新素材。
    assert_eq!(c.total(Category::SuspectUnverified).0, 8);
    assert_eq!(c.total(Category::New).0, 2 * FOLDERS as usize - 8);
    assert_eq!(c.total(Category::BackedUp).0, 0);

    // 准备没做完照样能拷贝。
    let report = env.copy_into("copied during preparation");
    assert_eq!(report.verified_files, 2 * FOLDERS as usize);

    index.release();
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert!(!index.status().first_run);
    let c = env.classify(&index);
    assert!(c.complete(), "{:?}", c.incomplete);
    assert_all(&c, Category::BackedUp);
}

#[test]
fn cancel_then_resume_keeps_finished_work() {
    let env = env();
    let index = env.start_index(held_after(5));
    assert!(index.wait_for(WAIT, |s| s.files == 8));
    index.cancel();
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Cancelled));
    let c = env.classify(&index);
    assert!(
        c.has_incomplete(incomplete::CANCELLED),
        "{:?}",
        c.incomplete
    );
    assert_eq!(c.total(Category::New).0, 2 * FOLDERS as usize - 8);

    // 同一次运行里继续。
    index.resume();
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Preparing));
    index.cancel();
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Cancelled));
    drop(index);

    // 重启后接着做：已经处理过的不归零。
    let index = env.start_index(held_after(0));
    assert!(index.wait_for(WAIT, |s| s.state == IndexState::Preparing));
    let status = index.status();
    assert_eq!(status.files, 8, "{status:?}");
    assert_eq!(status.pending_dirs, 8, "{status:?}");
    assert!(status.first_run);
    // 关闭期间删掉一个已经列过的文件夹，接着做完后也对上账。
    fs::remove_dir_all(env.local("project 01")).unwrap();
    index.release();
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert_eq!(index.status().files, 2 * u64::from(FOLDERS) - 2);
    assert_eq!(env.classify(&index).total(Category::New).0, 2);
}
