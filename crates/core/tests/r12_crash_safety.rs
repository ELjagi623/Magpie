//! P9 验收 5（R12.13）：写到一半断电、拔盘、崩溃、替换失败、复核失败，原文件要么逐字节
//! 不变、要么是完整有效的新文件；残留的临时文件在下次打开文件夹时清理掉。

mod p9_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::media::MediaKind;
use cardcopy_core::tagging::{BACKUP_SUFFIX, Fault, TEMP_SUFFIX, code, recover, sibling};
use cardcopy_core::xmp::jpeg;
use cardcopy_platform::mock::MockPlatform;
use p9_common::*;

const FAULTS: [Fault; 6] = [
    Fault::DiskFull,
    Fault::CrashBeforeFlush,
    Fault::CrashBeforeReplace,
    Fault::ReplaceFails,
    Fault::CrashAfterReplace,
    Fault::VerifyFails,
];

struct Case {
    tmp: tempfile::TempDir,
    platform: MockPlatform,
}

impl Case {
    fn new() -> Case {
        Case {
            tmp: tempfile::tempdir().unwrap(),
            platform: MockPlatform::new(),
        }
    }

    fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    fn photos(&self) -> PathBuf {
        let dir = self.tmp.path().join("photos");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(
        &self,
        path: &Path,
        kind: MediaKind,
        stars: i8,
        fault: Option<Fault>,
    ) -> Result<bool, &'static str> {
        let data = self.data();
        tagger(&self.platform, &data, &[], fault)
            .write(path, kind, &rate(stars))
            .map(|w| w.changed)
            .map_err(|e| e.code)
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.photos())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// 像打开文件夹时那样清理。
    fn open_folder(&self) {
        for target in recover::leftovers_in(&self.photos()) {
            recover::recover(&target);
        }
    }
}

fn sample() -> Vec<u8> {
    with_second_image(&[
        exif_segment(),
        xmp_segment(&camera_packet(2000)),
        mpf_segment(),
    ])
}

fn complete_new_version(original: &[u8], now: &[u8], stars: i8) -> bool {
    jpeg::read_raw(now).is_ok_and(|m| m.rating.as_deref() == Some(&stars.to_string()))
        && jpeg::same_bytes(
            jpeg::essence(original).unwrap(),
            jpeg::essence(now).unwrap(),
        )
}

#[test]
fn jpeg_is_never_half_written() {
    for fault in FAULTS {
        let case = Case::new();
        let path = case.photos().join("P.JPG");
        let original = sample();
        fs::write(&path, &original).unwrap();

        let error = case
            .write(&path, MediaKind::Jpeg, 3, Some(fault))
            .unwrap_err();
        let expected = match fault {
            Fault::DiskFull => code::DISK_FULL,
            Fault::ReplaceFails => code::IN_USE,
            Fault::VerifyFails => code::VERIFY_FAILED,
            _ => code::INTERRUPTED,
        };
        assert_eq!(error, expected, "{fault:?}");
        let now = fs::read(&path).unwrap();
        if fault == Fault::CrashAfterReplace {
            assert!(complete_new_version(&original, &now, 3), "{fault:?}");
            assert!(fs::read(sibling(&path, BACKUP_SUFFIX)).unwrap() == original);
        } else {
            assert!(now == original, "{fault:?} 改动了原文件");
        }
        let crashed = matches!(
            fault,
            Fault::CrashBeforeFlush | Fault::CrashBeforeReplace | Fault::CrashAfterReplace
        );
        if crashed {
            assert!(case.files().len() > 1, "模拟的崩溃应当留下残留");
            // 下次启动知道去哪里清。
            assert_eq!(
                recover::pending_targets(&case.data()),
                std::slice::from_ref(&path)
            );
        } else {
            // 没崩溃的失败当场收拾干净。
            assert_eq!(case.files(), ["P.JPG"], "{fault:?}");
            assert!(recover::pending_targets(&case.data()).is_empty());
        }
        let kept = fs::read(&path).unwrap();
        case.open_folder();
        assert_eq!(case.files(), ["P.JPG"], "{fault:?}");
        assert!(fs::read(&path).unwrap() == kept, "清理残留时动了原文件");
        // 之后能正常打标。
        case.write(&path, MediaKind::Jpeg, 5, None).unwrap();
        assert!(complete_new_version(
            &original,
            &fs::read(&path).unwrap(),
            5
        ));
        assert_eq!(case.files(), ["P.JPG"]);
    }
}

#[test]
fn startup_cleans_pending_writes() {
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    fs::write(&path, sample()).unwrap();
    case.write(&path, MediaKind::Jpeg, 3, Some(Fault::CrashBeforeReplace))
        .unwrap_err();
    for target in recover::pending_targets(&case.data()) {
        recover::recover_pending(&case.data(), &target);
    }
    assert_eq!(case.files(), ["P.JPG"]);
    assert!(recover::pending_targets(&case.data()).is_empty());
}

#[test]
fn the_next_write_clears_leftovers_by_itself() {
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    let original = sample();
    fs::write(&path, &original).unwrap();
    case.write(&path, MediaKind::Jpeg, 3, Some(Fault::CrashBeforeReplace))
        .unwrap_err();
    assert_eq!(case.write(&path, MediaKind::Jpeg, 2, None), Ok(true));
    assert_eq!(case.files(), ["P.JPG"]);
}

#[test]
fn sidecars_are_never_half_written() {
    for fault in FAULTS {
        for existing in [false, true] {
            // 新建 sidecar 时没有「改名覆盖前的备份」这回事。
            let case = Case::new();
            let raw = case.photos().join("R.NEF");
            fs::write(&raw, b"raw bytes").unwrap();
            let sidecar = case.photos().join("R.xmp");
            if existing {
                case.write(&raw, MediaKind::Raw, 1, None).unwrap();
            }
            let before = fs::read(&sidecar).ok();
            case.write(&raw, MediaKind::Raw, 4, Some(fault))
                .unwrap_err();
            assert_eq!(fs::read(&raw).unwrap(), b"raw bytes");
            let now = fs::read(&sidecar).ok();
            // 新建的 sidecar 复核失败时留着（P12 审查修复 L2：删它可能连带删掉别人刚写的
            // 内容；里面只有本软件的标记，无害）。
            let new_sidecar_kept = fault == Fault::VerifyFails && !existing;
            if fault == Fault::CrashAfterReplace || new_sidecar_kept {
                let text = String::from_utf8(now.clone().unwrap()).unwrap();
                assert!(text.contains("xmp:Rating=\"4\"") && text.ends_with("</x:xmpmeta>\n"));
            } else {
                assert_eq!(now, before, "{fault:?} existing={existing}");
            }
            case.open_folder();
            assert_eq!(
                fs::read(&sidecar).ok(),
                now,
                "{fault:?} existing={existing}"
            );
            let expected: &[&str] = if now.is_some() {
                &["R.NEF", "R.xmp"]
            } else {
                &["R.NEF"]
            };
            assert_eq!(case.files(), expected, "{fault:?} existing={existing}");
        }
    }
}

#[test]
fn cleanup_never_destroys_the_only_good_copy() {
    let case = Case::new();
    let dir = case.photos();
    let path = dir.join("P.JPG");
    let original = sample();

    // 原名下没有文件、只剩备份：换回去。
    fs::write(sibling(&path, BACKUP_SUFFIX), &original).unwrap();
    case.open_folder();
    assert!(fs::read(&path).unwrap() == original);
    assert_eq!(case.files(), ["P.JPG"]);

    // 原名下是坏文件、备份完好：换回去（P12 审查修复 L3：坏文件先改名留存，不覆盖）。
    fs::write(&path, &original[..100]).unwrap();
    fs::write(sibling(&path, BACKUP_SUFFIX), &original).unwrap();
    case.open_folder();
    assert!(fs::read(&path).unwrap() == original);
    for name in case.files() {
        if name.starts_with(".P.JPG.cardcopy-replaced-") {
            assert!(fs::read(dir.join(&name)).unwrap() == original[..100]);
            fs::remove_file(dir.join(name)).unwrap();
        }
    }

    // 原名下是另一张完好的照片（用户后来换过）：备份不删、更不盖上去。
    let other = jpeg_with(&[segment(0xE1, b"Exif\0\0II*\0\x08\0\0\0\0\0\0\0\0\0")]);
    fs::write(&path, &other).unwrap();
    fs::write(sibling(&path, BACKUP_SUFFIX), &original).unwrap();
    case.open_folder();
    assert!(fs::read(&path).unwrap() == other);
    assert!(fs::read(sibling(&path, BACKUP_SUFFIX)).unwrap() == original);
    // 这时打标会拒绝而不是盖掉那份备份。
    assert_eq!(
        case.write(&path, MediaKind::Jpeg, 1, None),
        Err(code::LEFTOVER)
    );

    // sidecar 被别的软件改成了本软件不去改的样子（同一项写两处且不一样）：它仍是完好的
    // 文件，旧备份不能盖上去。
    let sidecar = dir.join("S.xmp");
    let theirs = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{NS_RDF}\">         <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"1\"/>         <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"2\"/>         </rdf:RDF></x:xmpmeta>"
    );
    fs::write(&sidecar, &theirs).unwrap();
    fs::write(sibling(&sidecar, BACKUP_SUFFIX), "<old/>").unwrap();
    case.open_folder();
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), theirs);
    fs::remove_file(&sidecar).unwrap();
    let _ = fs::remove_file(sibling(&sidecar, BACKUP_SUFFIX));

    // 只剩临时文件、原名下什么都没有：可能是仅存的一份，不删。
    fs::remove_file(&path).unwrap();
    fs::remove_file(sibling(&path, BACKUP_SUFFIX)).unwrap();
    fs::write(sibling(&path, TEMP_SUFFIX), &original).unwrap();
    case.open_folder();
    assert!(fs::read(sibling(&path, TEMP_SUFFIX)).unwrap() == original);
}

#[test]
fn a_file_changed_meanwhile_is_not_overwritten() {
    // 读进来之后、替换之前别的程序改了文件：用「记录写盘」这一步模拟不出来，直接核对
    // 复核逻辑对只读和占用的处理。
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    let original = sample();
    fs::write(&path, &original).unwrap();

    // 只读。
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions.clone()).unwrap();
    assert_eq!(
        case.write(&path, MediaKind::Jpeg, 1, None),
        Err(code::READONLY)
    );
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&path, permissions).unwrap();

    // 被别的程序独占打开。
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert_eq!(
            case.write(&path, MediaKind::Jpeg, 1, None),
            Err(code::IN_USE)
        );
        drop(held);
        // 允许别人读、但不允许改名删除：替换失败，原文件不动。
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let error = case.write(&path, MediaKind::Jpeg, 1, None).unwrap_err();
        assert!(
            error == code::IN_USE || error == code::ACCESS_DENIED,
            "{error}"
        );
        drop(held);
    }
    assert!(fs::read(&path).unwrap() == original);
    assert_eq!(case.files(), ["P.JPG"]);

    // 不在了。
    let missing = case.photos().join("gone").join("Q.JPG");
    assert_eq!(
        case.write(&missing, MediaKind::Jpeg, 1, None),
        Err(code::GONE)
    );
}

#[test]
fn no_record_no_rewrite() {
    // 打标记录写不下来时不改原片。
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    let original = sample();
    fs::write(&path, &original).unwrap();
    let data = case.data();
    fs::create_dir_all(data.join("records").join("marked.jsonl")).unwrap();
    assert_eq!(
        case.write(&path, MediaKind::Jpeg, 1, None),
        Err(code::RECORD_FAILED)
    );
    assert!(fs::read(&path).unwrap() == original);
    assert_eq!(case.files(), ["P.JPG"]);
}

#[test]
fn attributes_and_creation_time_survive() {
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    fs::write(&path, sample()).unwrap();
    let created = fs::metadata(&path).unwrap().created().unwrap();
    case.write(&path, MediaKind::Jpeg, 1, None).unwrap();
    let after = fs::metadata(&path).unwrap();
    assert_eq!(after.created().unwrap(), created);
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        assert_eq!(after.file_attributes() & 0x2, 0, "不能把照片留成隐藏的");
        cardcopy_platform::set_hidden(&path, true).unwrap();
        case.write(&path, MediaKind::Jpeg, 2, None).unwrap();
        assert_ne!(fs::metadata(&path).unwrap().file_attributes() & 0x2, 0);
    }
}
