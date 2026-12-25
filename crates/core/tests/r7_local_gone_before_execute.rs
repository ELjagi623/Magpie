//! P5-5：生成清卡计划之后、执行之前本地副本没了：对应的卡上文件不删，并在结果里说明
//! 原因；格式化要求重新确认（没有备份的数量变了）。

mod p4_common;
mod p5_common;

use std::fs;

use cardcopy_core::clear::{ClearMode, code, delete_files, quick_format};
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::selection::CopyScope;

use p4_common::{Env, PADDING, pair_rels, spec, tree};
use p5_common::{Insertion, NEW_ONLY, needs_ack};

/// 第 1 对以前备份过（本次核实），第 2 对本次拷贝。
fn ready(env: &Env) -> Insertion {
    let index = env.index();
    let mut s = Insertion::new(env, &index);
    s.copy(env, "now", NEW_ONLY, UnknownPolicy::Copy).unwrap();
    s.refresh(env, &index);
    assert_eq!(s.verify(env).confirmed.len(), 2);
    s
}

fn card() -> Env {
    let env = Env::with_card(1);
    env.copy_into("old");
    cardcopy_core::fixture::media::put_fuji_pair(&env.card_dir(), 2, &spec(2), PADDING).unwrap();
    env
}

#[test]
fn delete_skips_files_whose_local_copy_disappeared() {
    let env = card();
    let s = ready(&env);
    let plan = s.plan(&env, ClearMode::DeleteFiles, false);
    assert_eq!(plan.files.len(), 4);
    // 一个本次拷贝的、一个之前备份的，本地副本都没了。
    fs::remove_file(env.local("now/104_FUJI/DSCF0002.RAF")).unwrap();
    fs::remove_file(env.local("old/104_FUJI/DSCF0001.JPG")).unwrap();

    let done = delete_files(&plan, env.platform.as_ref(), &mut |_, _| {}).unwrap();
    assert_eq!((done.deleted, done.failed.len()), (2, 0));
    let mut skipped: Vec<&str> = done.skipped.iter().map(|(rel, _)| rel.as_str()).collect();
    skipped.sort_unstable();
    let [jpg1, _] = pair_rels(1);
    let [_, raf2] = pair_rels(2);
    assert_eq!(skipped, [jpg1.as_str(), raf2.as_str()]);
    for (rel, why) in &done.skipped {
        assert!(
            [
                "clear.skip.local_gone",
                "clear.skip.local_changed",
                "clear.skip.local_unsure"
            ]
            .iter()
            .any(|key| from_key(why, key)),
            "{rel}: {why}"
        );
        assert!(env.card_file(rel).is_file(), "{rel} 不能被删");
    }
}

#[test]
fn format_must_be_confirmed_again_when_a_local_copy_disappeared() {
    let env = card();
    let s = ready(&env);
    let plan = s.plan(&env, ClearMode::QuickFormat, false);
    fs::remove_file(env.local("now/104_FUJI/DSCF0002.RAF")).unwrap();
    let before = tree(&env.card_dir());
    let err = quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap_err();
    assert_eq!(err.code(), code::CHANGED_SINCE_PREVIEW, "{err}");
    assert!(err.to_string().contains("DSCF0002.RAF"), "{err}");
    assert!(env.platform.formatted.lock().unwrap().is_empty());
    assert_eq!(tree(&env.card_dir()), before);
    let mut again = needs_ack(
        &env,
        s.evaluate(&env, ClearMode::QuickFormat, false).unwrap(),
    );
    assert_eq!(again.breakdown.unbacked.files, 1);
    again.acknowledge_unbacked();
    quick_format(&again, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
}

/// 同一个文件有两份确认过的副本时，少一份仍然可以清。
#[test]
fn another_confirmed_copy_is_enough() {
    let env = card();
    let mut s = ready(&env);
    let index = env.index();
    s.copy(&env, "again", CopyScope::All, UnknownPolicy::Copy)
        .unwrap();
    s.refresh(&env, &index);
    let plan = s.plan(&env, ClearMode::QuickFormat, false);
    fs::remove_file(env.local("now/104_FUJI/DSCF0002.RAF")).unwrap();
    quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone()).unwrap();
    assert_eq!(env.platform.formatted.lock().unwrap().len(), 1);
}

/// 文字是不是这个词条（中文或英文任一种）生成的：词条里占位符之间的固定文字都出现在其中。
/// P12：给用户看的文字随界面语言变化，测试不依赖进程当前的语言。
fn from_key(text: &str, key: &str) -> bool {
    use cardcopy_core::i18n::{Lang, tr_in};
    [Lang::Zh, Lang::En].iter().any(|l| {
        tr_in(*l, key, &[])
            .split(['{', '}'])
            .step_by(2)
            .filter(|part| !part.trim().is_empty())
            .all(|part| text.contains(part))
    })
}
