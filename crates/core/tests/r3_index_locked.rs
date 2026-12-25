//! P4 保守性补充（R3.5、R4.5）：索引库被别的连接占用（写锁）时，不认定任何已备份，并标记结果不完整；释放后自动恢复。

mod p4_common;

use cardcopy_core::classify::{Category, incomplete};
use cardcopy_core::library::{IndexOptions, IndexState, db_path};
use p4_common::*;

#[test]
fn index_locked_by_another_connection_never_claims_backed_up() {
    let env = Env::with_card(2);
    env.copy_into("P");
    let index = env.index();
    assert_all(&env.classify(&index), Category::BackedUp);
    let db = db_path(&env.data(), &index.info().unwrap().key);
    drop(index);

    // 另一个连接占住库（排他事务）。
    let holder = rusqlite::Connection::open(&db).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let index = env.start_index(IndexOptions::default());
    assert!(
        index.wait_for(WAIT, |s| s.state == IndexState::Error),
        "{:?}",
        index.status()
    );
    let c = env.classify(&index);
    assert!(
        c.has_incomplete(incomplete::INDEX_ERROR),
        "{:?}",
        c.incomplete
    );
    assert!(!c.complete());
    assert_all(&c, Category::New);

    // 释放锁后自动恢复，不再是新素材。
    holder.execute_batch("ROLLBACK").unwrap();
    drop(holder);
    assert!(index.wait_settled(WAIT), "{:?}", index.status());
    assert_all(&env.classify(&index), Category::BackedUp);
}
