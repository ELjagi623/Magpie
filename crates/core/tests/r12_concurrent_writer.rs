//! 第二轮 P12「审查修复」（reports/B5-audit-write-delete.md）的反向用例：打标写入时别的
//! 程序同时写同一个文件（L1）、新建 sidecar 复核失败（L2）、残留清理遇到认不出的现有
//! 文件或内容不止差标记的 `.xmp` 备份（L3）、`recover.rs` 不含字面 NUL（I1）。

mod p9_common;

use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::media::MediaKind;
use cardcopy_core::tagging::{
    BACKUP_SUFFIX, FOREIGN_MARK, Fault, TEMP_SUFFIX, code, recover, sibling,
};
use cardcopy_platform::mock::MockPlatform;
use p9_common::*;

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
        let data = self.tmp.path().join("data");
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

fn plus_foreign(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    out.extend_from_slice(FOREIGN_MARK);
    out
}

/// L1：确认原文件没变到替换之间别的程序写过它。它的版本必须留在原名下，备份不删。
#[test]
fn audit_l1_foreign_write_before_replace_is_kept() {
    for fault in [
        Fault::ForeignWriteBeforeReplace,
        Fault::ForeignWriteThenVerifyFails,
    ] {
        // JPEG（内嵌 XMP）。
        let case = Case::new();
        let path = case.photos().join("P.JPG");
        let original = sample();
        fs::write(&path, &original).unwrap();
        assert_eq!(
            case.write(&path, MediaKind::Jpeg, 3, Some(fault)),
            Err(code::CHANGED),
            "{fault:?}"
        );
        assert!(
            fs::read(&path).unwrap() == plus_foreign(&original),
            "{fault:?}：别的程序写的版本没留在原名下"
        );
        assert_eq!(case.files(), ["P.JPG"], "{fault:?}");

        // 已有的 sidecar（Lightroom / Bridge 写 sidecar 的情形）。
        let case = Case::new();
        let raw = case.photos().join("R.NEF");
        fs::write(&raw, b"raw bytes").unwrap();
        case.write(&raw, MediaKind::Raw, 1, None).unwrap();
        let sidecar = case.photos().join("R.xmp");
        let before = fs::read(&sidecar).unwrap();
        assert_eq!(
            case.write(&raw, MediaKind::Raw, 4, Some(fault)),
            Err(code::CHANGED),
            "{fault:?}"
        );
        assert_eq!(
            fs::read(&sidecar).unwrap(),
            plus_foreign(&before),
            "{fault:?}"
        );
        assert_eq!(fs::read(&raw).unwrap(), b"raw bytes");
        assert_eq!(case.files(), ["R.NEF", "R.xmp"], "{fault:?}");
    }
}

/// L1：替换之后、复核之前别的程序写了它：什么都不覆盖，备份留着，报「文件变了」。
#[test]
fn audit_l1_foreign_write_after_replace_is_not_overwritten() {
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    let original = sample();
    fs::write(&path, &original).unwrap();
    assert_eq!(
        case.write(
            &path,
            MediaKind::Jpeg,
            3,
            Some(Fault::ForeignWriteAfterReplace)
        ),
        Err(code::CHANGED)
    );
    let now = fs::read(&path).unwrap();
    assert!(now.ends_with(FOREIGN_MARK), "别的程序写的内容被盖掉了");
    assert!(
        fs::read(sibling(&path, BACKUP_SUFFIX)).unwrap() == original,
        "原内容的备份不能删"
    );
    // 残留清理也不能拿备份盖掉它。
    case.open_folder();
    assert!(fs::read(&path).unwrap() == now);
}

/// L2：新建 sidecar 复核失败时不删它（删的话可能连带删掉别人刚写进去的内容）。
#[test]
fn audit_l2_new_sidecar_is_not_deleted_after_failed_check() {
    let case = Case::new();
    let raw = case.photos().join("R.NEF");
    fs::write(&raw, b"raw bytes").unwrap();
    let sidecar = case.photos().join("R.xmp");
    assert_eq!(
        case.write(&raw, MediaKind::Raw, 4, Some(Fault::VerifyFails)),
        Err(code::VERIFY_FAILED)
    );
    let text = fs::read_to_string(&sidecar).unwrap();
    assert!(text.contains("xmp:Rating=\"4\""), "{text}");
    assert_eq!(case.files(), ["R.NEF", "R.xmp"]);

    // 新建之后别的程序马上往里写了东西：内容原样保留。
    let case = Case::new();
    let raw = case.photos().join("R.NEF");
    fs::write(&raw, b"raw bytes").unwrap();
    let sidecar = case.photos().join("R.xmp");
    assert_eq!(
        case.write(
            &raw,
            MediaKind::Raw,
            4,
            Some(Fault::ForeignWriteAfterReplace)
        ),
        Err(code::VERIFY_FAILED)
    );
    assert!(fs::read(&sidecar).unwrap().ends_with(FOREIGN_MARK));
    assert_eq!(fs::read(&raw).unwrap(), b"raw bytes");
}

/// L3：原名下的文件认不出（可能是别的软件写的），残留清理不覆盖它：先改名留存，再换回备份。
#[test]
fn audit_l3_cleanup_sets_an_unreadable_file_aside_instead_of_overwriting() {
    let case = Case::new();
    let path = case.photos().join("P.JPG");
    let original = sample();
    let theirs = original[..100].to_vec();
    fs::write(&path, &theirs).unwrap();
    fs::write(sibling(&path, BACKUP_SUFFIX), &original).unwrap();
    case.open_folder();
    assert!(fs::read(&path).unwrap() == original);
    let aside: Vec<String> = case
        .files()
        .into_iter()
        .filter(|n| n.starts_with(".P.JPG.cardcopy-replaced-"))
        .collect();
    assert_eq!(aside.len(), 1, "{:?}", case.files());
    assert!(fs::read(case.photos().join(&aside[0])).unwrap() == theirs);
    assert!(!sibling(&path, BACKUP_SUFFIX).exists());
}

/// L3：`.xmp` 的备份只有在和现在的文件只差标记时才删。
#[test]
fn audit_l3_xmp_backup_is_removed_only_when_only_marks_differ() {
    let packet = |rating: &str, extra: &str| {
        format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{NS_RDF}\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\" xmp:Rating=\"{rating}\"{extra}/></rdf:RDF></x:xmpmeta>\n"
        )
    };
    let case = Case::new();
    let sidecar = case.photos().join("S.xmp");
    let backup = sibling(&sidecar, BACKUP_SUFFIX);

    // 只差星级：本软件上次写到一半留下的备份，可以删。
    fs::write(&sidecar, packet("4", " crs:Exposure2012=\"+0.50\"")).unwrap();
    fs::write(&backup, packet("1", " crs:Exposure2012=\"+0.50\"")).unwrap();
    case.open_folder();
    assert!(!backup.exists());

    // 修图参数也不一样（备份里可能是别的软件的版本）：备份留着，现在的文件不动。
    let now = packet("4", " crs:Exposure2012=\"+0.50\"");
    let other = packet("1", " crs:Exposure2012=\"-1.00\"");
    fs::write(&sidecar, &now).unwrap();
    fs::write(&backup, &other).unwrap();
    case.open_folder();
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), now);
    assert_eq!(fs::read_to_string(&backup).unwrap(), other);
    assert!(!sibling(&sidecar, TEMP_SUFFIX).exists());
}

/// I1：残留清理的源码不含字面 NUL（否则 git 把它当二进制，审查时看不到改动）。
#[test]
fn audit_i1_recover_source_has_no_literal_nul() {
    let source = include_bytes!("../src/tagging/recover.rs");
    assert!(!source.contains(&0), "recover.rs 里有字面 NUL 字节");
}
