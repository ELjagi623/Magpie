//! 安全审查 L1（R7.1）：「备份」所在的卷其实是素材卡上的一个文件（挂载的 VHD 之类），
//! 清卡会把它一起带走——不能当卡外副本，也不能往里拷。承载关系查不清时同样不能清。
//! 虚拟盘用模拟平台表示，没有挂载任何东西。

mod p4_common;
mod p5_common;

use cardcopy_core::classify::incomplete;
use cardcopy_core::clear::{
    ClearMode, UnconfirmedKind, code, quick_format, refuse_storage_on_card,
};
use cardcopy_core::import::check_destination;
use cardcopy_core::plan::UnknownPolicy;
use cardcopy_core::selection::CopyScope;
use cardcopy_core::verify::code as verify_code;
use cardcopy_platform::mock::MockPlatform;

use p4_common::{Env, tree};
use p5_common::{Insertion, NEW_ONLY, kept, needs_ack};

/// 存储根目录是一个单独的卷（像挂载出来的虚拟盘）。
fn on_own_volume(env: &Env) {
    env.platform
        .insert(MockPlatform::fixed(env.storage(), "VHD", 0x0000_0777));
}

fn backed_up_card() -> Env {
    let env = Env::with_card(2);
    env.copy_into("old");
    env
}

#[test]
fn a_backup_on_a_disk_image_stored_on_the_card_never_clears_it() {
    for unknown in [false, true] {
        let env = backed_up_card();
        on_own_volume(&env);
        let index = env.index();
        let mut s = Insertion::new(&env, &index);
        // 分类时还看不出来，之后（例如用户在卡上挂了个镜像）才知道数据在哪。
        if unknown {
            env.platform.set_backing_unknown(&env.storage());
        } else {
            env.platform
                .set_hosted_on(&env.storage(), vec![env.card_dir()]);
        }
        let v = s.verify(&env);
        assert_eq!((v.confirmed.len(), v.failed.len()), (0, 4), "{unknown}");
        let expected = if unknown {
            verify_code::UNIDENTIFIABLE
        } else {
            verify_code::ON_CARD
        };
        assert!(
            v.failed.iter().all(|f| f.code == expected),
            "{:?}",
            v.failed
        );
        for mode in [ClearMode::DeleteFiles, ClearMode::QuickFormat] {
            let e = s.evaluate(&env, mode, false).unwrap();
            assert_eq!(e.breakdown.clear.files, 0);
            match mode {
                ClearMode::DeleteFiles => assert!(e.decision.is_err()),
                // 卡上的镜像不算备份：全部计入没有备份。
                ClearMode::QuickFormat => {
                    assert_eq!(needs_ack(&env, e).breakdown.unbacked.files, 4);
                }
            }
        }
        // 存储位置本身就在卡上：格式化会连备份一起清掉，直接阻止。
        let blocked = refuse_storage_on_card(&s.card, &[env.storage()], env.platform.as_ref());
        match unknown {
            true => blocked.unwrap(),
            false => assert_eq!(blocked.unwrap_err().code(), code::DEST_ON_CARD),
        }
    }
}

#[test]
fn a_volume_that_turns_out_to_live_on_the_card_voids_what_was_confirmed() {
    let env = backed_up_card();
    on_own_volume(&env);
    // 放在另一块硬盘上的虚拟盘是正常的备份位置。
    let other = env.root.join("other-disk");
    std::fs::create_dir_all(&other).unwrap();
    env.platform
        .insert(MockPlatform::fixed(&other, "DATA", 0x0000_0888));
    env.platform.set_hosted_on(&env.storage(), vec![other]);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    assert_eq!(s.verify(&env).confirmed.len(), 4);
    let format = s.plan(&env, ClearMode::QuickFormat, false);

    // 执行之前，这个卷变成了卡上的镜像。
    env.platform
        .set_hosted_on(&env.storage(), vec![env.card_dir()]);
    let e = s.evaluate(&env, ClearMode::QuickFormat, false).unwrap();
    assert_eq!(kept(&e), [(UnconfirmedKind::LocalGone, 4)]);
    needs_ack(&env, e);
    let before = tree(&env.card_dir());
    let err = quick_format(&format, env.platform.as_ref(), &mut env.cfg.clone()).unwrap_err();
    assert_eq!(err.code(), code::CHANGED_SINCE_PREVIEW, "{err}");
    assert_eq!(tree(&env.card_dir()), before);
    assert!(env.platform.formatted.lock().unwrap().is_empty());
}

#[test]
fn nothing_is_copied_into_a_disk_image_on_the_card_and_it_is_not_compared() {
    let env = backed_up_card();
    on_own_volume(&env);
    let index = env.index();
    let mut s = Insertion::new(&env, &index);
    env.platform
        .set_hosted_on(&env.storage(), vec![env.card_dir()]);
    let target = env.storage().join("new");
    let err = check_destination(&s.card, &target, env.platform.as_ref()).unwrap_err();
    assert_eq!(err.code(), "import.destination_on_card");
    let err = s
        .copy(&env, "again", CopyScope::All, UnknownPolicy::Copy)
        .unwrap_err();
    assert_eq!(err.code(), "import.destination_on_card");
    // 对比也关掉：里面的东西和卡同生共死，不能让「只拷新素材」因为它而少拷。
    let classes = env.classify_card(&s.card, &s.files, Some(&index));
    assert!(classes.has_incomplete(incomplete::ROOT_ON_CARD));
    s.classes = classes;
    let selection = s.selection(NEW_ONLY);
    assert!(s.files.iter().all(|f| !selection.excludes_analyzed(f)));
}

/// 真实平台（只查询卷信息）：来源在系统临时目录、副本在项目构建目录——两处在不同的盘上
/// 时会走承载查询。普通硬盘上的副本必须仍然算数，否则这道护栏会让所有清卡失效。
/// 两个临时目录用完即删。
#[test]
fn an_ordinary_disk_still_counts_on_the_real_platform() {
    use cardcopy_core::card::virtual_card;
    use cardcopy_core::config::Config;
    use cardcopy_core::localcopy::{CardGuard, hosted_on_card};

    let source = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    for dir in [source.path(), backup.path()] {
        std::fs::write(dir.join("a.jpg"), b"photo").unwrap();
    }
    let platform = cardcopy_platform::system();
    let card = virtual_card(source.path(), &Config::default()).unwrap();
    let volume = platform.volume_of(backup.path()).unwrap();
    println!(
        "source on {:?}, backup on {:?}",
        platform.volume_of(source.path()).unwrap().root,
        volume.root
    );
    assert_eq!(
        hosted_on_card(&card, platform.as_ref(), &volume.root),
        Ok(false)
    );
    let copy = CardGuard::new(&card, platform.as_ref())
        .inspect(&backup.path().join("a.jpg"), &source.path().join("a.jpg"));
    assert!(copy.is_ok(), "{copy:?}");
}
