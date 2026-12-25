//! P4（R5.1 / R5.2）：任何判断都不能只靠文件名。同名不同内容全部是新素材；本地改过名
//! 但内容相同的不是新素材。

mod p4_common;

use std::fs;

use cardcopy_core::classify::Category;
use cardcopy_core::fixture::media::ExifSpec;
use p4_common::*;

const JPG: &str = "DCIM/104_FUJI/DSCF0001.JPG";

/// 卡上一张照片，加上本地一个同名文件，返回卡上照片的分类。
fn against_same_name(local: &ExifSpec, fill: u8, padding: usize) -> Category {
    let env = Env::new();
    write_jpeg(&env.card_file(JPG), &spec(1), 1, PADDING);
    write_jpeg(&env.local("old/DSCF0001.JPG"), local, fill, padding);
    let index = env.index();
    let c = env.classify(&index);
    c.file(JPG).unwrap().category
}

#[test]
fn same_name_different_shot_is_new() {
    let base = spec(1);
    // 编号重置后的同名照片：大小完全相同，拍摄时间不同。
    let other_time = spec(2);
    assert_eq!(
        cardcopy_core::fixture::media::jpeg(&base).len(),
        cardcopy_core::fixture::media::jpeg(&other_time).len()
    );
    assert_eq!(against_same_name(&other_time, 2, PADDING), Category::New);
    // 大小不同、拍摄时间不同。
    assert_eq!(
        against_same_name(&other_time, 2, PADDING + 7),
        Category::New
    );
    // 两台同型号相机同一秒拍的：机身序列号不同。
    let other_body = ExifSpec {
        serial: Some("9A000002"),
        ..base.clone()
    };
    assert_eq!(against_same_name(&other_body, 2, PADDING), Category::New);
    // 别的品牌的相机同一秒、同名。
    let other_camera = ExifSpec {
        model: "NIKON D7200",
        ..base.clone()
    };
    assert_eq!(against_same_name(&other_camera, 2, PADDING), Category::New);
    // 同一秒内的连拍，只有亚秒不同。
    let with_subsec = |s: &'static str| ExifSpec {
        subsec: Some(s),
        ..base.clone()
    };
    let env = Env::new();
    write_jpeg(&env.card_file(JPG), &with_subsec("10"), 1, PADDING);
    write_jpeg(&env.local("DSCF0001.JPG"), &with_subsec("60"), 2, PADDING);
    assert_eq!(
        env.classify(&env.index()).file(JPG).unwrap().category,
        Category::New
    );
    // 没有拍摄时间：只剩文件名一样。
    let untimed = ExifSpec {
        time: None,
        ..base.clone()
    };
    assert_eq!(against_same_name(&untimed, 2, PADDING), Category::New);
    // 对照：拍摄信息全部相同、内容不同（被改写过）才是疑似。
    assert_eq!(
        against_same_name(&base, 2, PADDING + 7),
        Category::SuspectDiffers
    );
}

/// 读不出拍摄信息的文件（视频附属文件、随机内容）：同名同大小、内容不同也是新素材。
#[test]
fn same_name_same_size_without_capture_info_is_new() {
    let env = Env::new();
    let rels = [
        "DCIM/104_FUJI/DSCF0002.JPG",
        "DCIM/104_FUJI/DSCF0002.MOV",
        "DCIM/104_FUJI/DSCF0002.XMP",
    ];
    for rel in rels {
        let card = env.card_file(rel);
        let local = env.local(rel.rsplit('/').next().unwrap());
        fs::create_dir_all(card.parent().unwrap()).unwrap();
        fs::write(&card, vec![1u8; 200_000]).unwrap();
        fs::write(&local, vec![2u8; 200_000]).unwrap();
    }
    let index = env.index();
    assert_all(&env.classify(&index), Category::New);
}

/// 实测的两处改写习惯（尼康原片经 Adobe 改写）：亚秒末尾的 0 被去掉、机身序列号被补进
/// 标准字段。仍要认出是同一张照片（R3.4），不能当成新素材。
#[test]
fn rewritten_copy_with_trimmed_subsec_and_added_serial_is_suspect() {
    let card = ExifSpec {
        subsec: Some("80"),
        ..ExifSpec::nikon("2026:11:27 14:49:36")
    };
    let rewritten = ExifSpec {
        subsec: Some("8"),
        serial: Some("7502307"),
        ..card.clone()
    };
    let env = Env::new();
    write_jpeg(&env.card_file(JPG), &card, 1, PADDING);
    write_jpeg(&env.local("old/DSCF0001.JPG"), &rewritten, 1, PADDING + 5);
    let index = env.index();
    assert_eq!(
        env.classify(&index).file(JPG).unwrap().category,
        Category::SuspectDiffers
    );
}

#[test]
fn renamed_local_copies_are_still_recognised() {
    // 手动改名的副本：疑似（内容未核实），不是新素材。
    let env = Env::with_card(2);
    for (i, rel) in (1..=2).flat_map(pair_rels).enumerate() {
        env.manual_copy(&rel, &format!("renamed/wedding-{i}.bin"));
    }
    let index = env.index();
    let c = env.classify(&index);
    assert_all(&c, Category::SuspectUnverified);
    drop(index);

    // 本软件拷过、之后在电脑上改了名：仍是已备份。
    let env = Env::with_card(2);
    let report = env.copy_into("P");
    for (i, entry) in report.entries.iter().enumerate() {
        let from = report.project_dir().join(entry.dest.as_ref().unwrap());
        fs::rename(&from, from.with_file_name(format!("best-{i}.bin"))).unwrap();
    }
    let index = env.index();
    let c = env.classify(&index);
    assert_all(&c, Category::BackedUp);
}

/// 验收：同名不同内容（含大小相同）全部判为新素材并完整拷贝，旧文件一个字节不变，
/// 配对文件后缀一致。
#[test]
fn colliding_names_are_new_then_copied_beside_the_old_files() {
    let env = Env::new();
    let mut old = Vec::new();
    for n in 1..=3u32 {
        for ext in ["JPG", "RAF"] {
            let name = format!("DSCF{n:04}.{ext}");
            write_jpeg(
                &env.card_file(&format!("DCIM/104_FUJI/{name}")),
                &spec(n),
                1,
                PADDING,
            );
            // 以前的同名照片：另一次拍摄，大小相同。
            let local = env.local(&format!("P/104_FUJI/{name}"));
            write_jpeg(&local, &spec(n + 100), 2, PADDING);
            old.push((local.clone(), fs::read(local).unwrap()));
        }
    }
    let index = env.index();
    assert_all(&env.classify(&index), Category::New);

    let report = env.copy_into("P");
    for (path, content) in &old {
        assert_eq!(&fs::read(path).unwrap(), content, "{}", path.display());
    }
    let mut dests: Vec<&str> = report
        .entries
        .iter()
        .map(|e| e.dest.as_deref().unwrap())
        .collect();
    dests.sort();
    let expected: Vec<String> = (1..=3)
        .flat_map(|n| ["JPG", "RAF"].map(|e| format!("104_FUJI/DSCF{n:04}_1.{e}")))
        .collect();
    assert_eq!(dests, expected);
    assert!(index.wait_settled(WAIT));
    assert_all(&env.classify(&index), Category::BackedUp);
}
