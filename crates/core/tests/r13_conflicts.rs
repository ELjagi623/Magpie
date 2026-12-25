//! P10-3（R13.6）：目标已有不同标记算冲突，默认不覆盖并列出，选了覆盖才改；来源没有的项
//! 不清掉目标原有的。

mod p10_common;

use cardcopy_core::marksync::{Direction, plan};

use p10_common::*;

#[test]
fn conflicts_are_listed_and_only_overwritten_when_chosen() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let writer = Writer::new();
    for n in 1..=7 {
        put_pair(root, &format!("DSCF000{n}"), &spec(n, 0));
    }
    let path = |name: &str| root.join(name);
    // 1：目标星级不同（冲突）。
    writer.write(&path("DSCF0001.JPG"), &rating(3));
    writer.write(&path("DSCF0001.RAF"), &rating(5));
    // 2：目标被拒绝、来源打了星（冲突）。
    writer.write(&path("DSCF0002.JPG"), &rating(4));
    writer.write(&path("DSCF0002.RAF"), &rating(-1));
    // 3：标签不同（冲突）。
    writer.write(&path("DSCF0003.JPG"), &label("Red"));
    writer.write(&path("DSCF0003.RAF"), &label("Blue"));
    // 4：来源没有任何标记，目标有：保持。
    writer.write(&path("DSCF0004.RAF"), &rating(2));
    // 5：来源只有星级，目标只有标签：不冲突，标签保留。
    writer.write(&path("DSCF0005.JPG"), &rating(1));
    writer.write(&path("DSCF0005.RAF"), &label("Green"));
    // 6：已经一样。
    writer.write(&path("DSCF0006.JPG"), &rating(2));
    writer.write(&path("DSCF0006.RAF"), &rating(2));
    // 7：来源是拒绝。
    writer.write(&path("DSCF0007.JPG"), &rating(-1));

    let files = collect(root);
    let result = plan(&files, &sources(&files), Direction::JpegToRaw);
    assert_eq!(
        targets(&files, &result.conflicts),
        ["DSCF0001.RAF", "DSCF0002.RAF", "DSCF0003.RAF"]
    );
    assert_eq!(
        targets(&files, &result.will_sync),
        ["DSCF0005.RAF", "DSCF0007.RAF"]
    );
    assert_eq!(result.no_marks, [index_of(&files, "DSCF0004.JPG")]);
    assert_eq!(result.same, [index_of(&files, "DSCF0006.JPG")]);
    let first = &result.conflicts[0];
    assert_eq!(
        (first.source_marks.rating, first.target_marks.rating),
        (Some(3), Some(5))
    );

    // 默认只做 will_sync。
    writer.apply(&files, &result.will_sync);
    assert_eq!(marks_of(root, "DSCF0001.RAF").rating, Some(5));
    assert!(marks_of(root, "DSCF0002.RAF").rejected);
    assert_eq!(
        marks_of(root, "DSCF0003.RAF").label.as_deref(),
        Some("Blue")
    );
    assert_eq!(marks_of(root, "DSCF0004.RAF").rating, Some(2));
    let five = marks_of(root, "DSCF0005.RAF");
    assert_eq!(
        (five.rating, five.label.as_deref()),
        (Some(1), Some("Green"))
    );
    assert!(marks_of(root, "DSCF0007.RAF").rejected);

    // 只覆盖选中的那一个。
    writer.apply(&files, [&result.conflicts[0]]);
    assert_eq!(marks_of(root, "DSCF0001.RAF").rating, Some(3));
    assert!(marks_of(root, "DSCF0002.RAF").rejected);
    // 全部覆盖。
    writer.apply(&files, &result.conflicts[1..]);
    assert_eq!(marks_of(root, "DSCF0002.RAF").rating, Some(4));
    assert_eq!(marks_of(root, "DSCF0003.RAF").label.as_deref(), Some("Red"));

    let after = collect(root);
    let again = plan(&after, &sources(&after), Direction::JpegToRaw);
    assert!(
        again.will_sync.is_empty() && again.conflicts.is_empty(),
        "{again:?}"
    );
}

/// 范围外（比如被筛选藏起来）的配对文件也找得到；范围里另一种类型的文件不当来源。
#[test]
fn only_the_scope_is_a_source_but_partners_are_found_anywhere() {
    let tmp = tempfile::tempdir().unwrap();
    let writer = Writer::new();
    for n in 1..=3 {
        put_pair(tmp.path(), &format!("DSCF000{n}"), &spec(n, 0));
        writer.write(&tmp.path().join(format!("DSCF000{n}.JPG")), &rating(3));
    }
    let files = collect(tmp.path());
    let scope = [
        index_of(&files, "DSCF0002.JPG"),
        index_of(&files, "DSCF0003.RAF"),
    ];
    let result = plan(&files, &scope, Direction::JpegToRaw);
    assert_eq!(targets(&files, &result.will_sync), ["DSCF0002.RAF"]);
}
