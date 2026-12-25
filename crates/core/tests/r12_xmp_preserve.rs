//! P9 验收 2（R12.13）：改星级和标签后，XMP 里其它软件写的内容一项不少、一项不变。
//! 比较方法和被测代码无关：把改前改后的文档用 roxmltree 展开成
//! （命名空间 + 元素 / 属性路径, 值）的集合，除三个属性外必须相同。

mod p9_common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cardcopy_core::marks::parse_xmp;
use cardcopy_core::media::xmp_packets;
use cardcopy_core::xmp::{Change, MarkEdit, RawMarks, Refusal, edit_xmp, jpeg, read_raw};
use p9_common::*;
use roxmltree::{Document, Node};

const DATE: &str = "2026-12-01T10:00:00-07:00";

fn expanded_name(ns: Option<&str>, local: &str) -> String {
    format!("{{{}}}{local}", ns.unwrap_or(""))
}

fn flatten(
    node: Node<'_, '_>,
    path: &str,
    in_description: bool,
    out: &mut BTreeSet<(String, String)>,
) {
    let ours = |ns: Option<&str>, local: &str| {
        ns == Some(NS_XMP) && matches!(local, "Rating" | "Label" | "MetadataDate")
    };
    let is_description = node.tag_name().namespace() == Some(NS_RDF)
        && node.tag_name().name() == "Description"
        && node.parent().is_some_and(|p| p.tag_name().name() == "RDF");
    for a in node.attributes() {
        if (is_description || in_description) && is_description && ours(a.namespace(), a.name()) {
            continue;
        }
        out.insert((
            format!("{path}@{}", expanded_name(a.namespace(), a.name())),
            a.value().to_string(),
        ));
    }
    let mut seen = std::collections::HashMap::new();
    let mut has_element = false;
    for child in node.children() {
        if child.is_comment() {
            out.insert((
                format!("{path}/#comment"),
                child.text().unwrap_or("").into(),
            ));
        }
        if !child.is_element() {
            continue;
        }
        has_element = true;
        let tag = child.tag_name();
        if is_description && ours(tag.namespace(), tag.name()) {
            continue;
        }
        let name = expanded_name(tag.namespace(), tag.name());
        let n = seen.entry(name.clone()).or_insert(0);
        *n += 1;
        flatten(child, &format!("{path}/{name}[{n}]"), is_description, out);
    }
    if !has_element && !is_description {
        let text: String = node
            .children()
            .filter(Node::is_text)
            .filter_map(|c| c.text())
            .collect();
        out.insert((path.to_string(), text));
    }
}

fn other_content(xml: &str) -> BTreeSet<(String, String)> {
    let xml = xml
        .trim_start_matches('\u{feff}')
        .trim_end_matches(['\0', ' ', '\n', '\r', '\t']);
    let doc = Document::parse(xml).expect("独立解析器读不懂");
    let mut out = BTreeSet::new();
    let root = doc.root_element();
    let tag = root.tag_name();
    flatten(
        root,
        &expanded_name(tag.namespace(), tag.name()),
        false,
        &mut out,
    );
    out
}

fn full_edit(stars: i8, color: &str) -> MarkEdit {
    MarkEdit {
        rating: Change::Set(stars.to_string()),
        label: Change::Set(color.into()),
    }
}

/// 改一次、核对别的内容没变和新值能读出来；再按改前的原文撤销回去。返回改后的文字。
fn check(xml: &str) -> String {
    let before = read_raw(xml).unwrap();
    let edited = edit_xmp(xml, &full_edit(4, "Purple"), DATE).unwrap();
    assert_eq!(other_content(&edited.text), other_content(xml));
    let values = parse_xmp(edited.text.trim_start_matches('\u{feff}').as_bytes());
    assert_eq!(
        (values.rating, values.label.as_deref()),
        (Some(4), Some("Purple"))
    );
    assert!(edited.text.contains(DATE));
    assert_eq!(edited.before, before);

    let undo = MarkEdit {
        rating: Change::restore(&before.rating),
        label: Change::restore(&before.label),
    };
    let restored = edit_xmp(&edited.text, &undo, DATE).unwrap();
    assert_eq!(read_raw(&restored.text).unwrap(), before);
    assert_eq!(other_content(&restored.text), other_content(xml));
    edited.text
}

fn doc(descriptions: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Other 1.0\">\n <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\n{descriptions}\n </rdf:RDF>\n</x:xmpmeta>\n"
    )
}

const DEVELOP: &str =
    "xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\" crs:Exposure2012=\"+0.35\"";

#[test]
fn element_form_is_changed_in_place() {
    let xml = doc(&format!(
        "  <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" {DEVELOP}>\n   \
         <xmp:Rating>2</xmp:Rating>\n   <xmp:Label>Select</xmp:Label>\n   <xmp:MetadataDate/>\n   \
         <crs:ToneCurve><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurve>\n  \
         </rdf:Description>"
    ));
    let new = check(&xml);
    assert!(
        new.contains("<xmp:Rating>4</xmp:Rating>"),
        "原地改值，不改写法"
    );
    assert!(!new.contains("xmp:Rating=\""));
    assert!(new.contains(&format!("<xmp:MetadataDate>{DATE}</xmp:MetadataDate>")));
    // 清除标签 = 删掉那个元素。
    let cleared = edit_xmp(&new, &label(None), DATE).unwrap().text;
    assert!(!cleared.contains("Label"));
    assert_eq!(other_content(&cleared), other_content(&xml));
}

#[test]
fn only_the_three_values_change_in_the_bytes() {
    let xml = doc(&format!(
        "  <rdf:Description rdf:about=\"\"\n    xmlns:xmp=\"{NS_XMP}\"\n    {DEVELOP}\n   xmp:Rating='1'\n   xmp:ModifyDate=\"2020-01-01T00:00:00\"\n   xmp:MetadataDate=\"2020-01-01T00:00:00\"/>"
    ));
    let new = edit_xmp(&xml, &rate(5), DATE).unwrap().text;
    let expected = xml.replace("xmp:Rating='1'", "xmp:Rating='5'").replace(
        "MetadataDate=\"2020-01-01T00:00:00\"",
        &format!("MetadataDate=\"{DATE}\""),
    );
    assert_eq!(new, expected);
}

#[test]
fn undeclared_namespace_and_prefix_conflicts() {
    let xml = doc(&format!("  <rdf:Description rdf:about=\"\" {DEVELOP}/>"));
    assert!(check(&xml).contains(&format!("xmlns:xmp=\"{NS_XMP}\"")));
    // `xmp` 前缀已经指向别的命名空间：别人的 xmp:Rating 不能动。
    let xml = doc(
        "  <rdf:Description rdf:about=\"\" xmlns:xmp=\"urn:someone-else\" xmp:Rating=\"9\" xmp:Label=\"theirs\"/>",
    );
    let new = check(&xml);
    assert!(new.contains("xmp:Rating=\"9\"") && new.contains("xap:Rating=\"4\""));
    // 连 xap 也被占了。
    let xml = doc(
        "  <rdf:Description rdf:about=\"\" xmlns:xmp=\"urn:a\" xmlns:xap=\"urn:b\" xmp:Rating=\"9\" xap:Rating=\"8\"/>",
    );
    assert!(check(&xml).contains("xmp1:Rating=\"4\""));
    // 老软件用 xap 前缀指同一个命名空间：按命名空间认。
    let xml = doc(&format!(
        "  <rdf:Description rdf:about=\"\" xmlns:xap=\"{NS_XMP}\" xap:Rating=\"2\" xap:CreatorTool=\"Old\"/>"
    ));
    let new = check(&xml);
    assert!(new.contains("xap:Rating=\"4\"") && !new.contains("xmlns:xmp="));
    // 默认命名空间写法的子元素。
    let xml = doc(&format!(
        "  <rdf:Description rdf:about=\"\"><Rating xmlns=\"{NS_XMP}\">1</Rating></rdf:Description>"
    ));
    check(&xml);
}

#[test]
fn several_descriptions_comments_cdata_and_bom() {
    let xml = doc(&format!(
        "  <!-- 别的软件写的注释 <rdf:Description xmp:Rating=\"1\"/> -->\n  \
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n   \
         <dc:description><![CDATA[a <b> & \"c\" xmp:Rating=\"1\"]]></dc:description>\n  </rdf:Description>\n  \
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:CreatorTool=\"A &amp; B\">\n   \
         <xmp:Nested><rdf:Description xmp:Rating=\"2\"/></xmp:Nested>\n  </rdf:Description>"
    ));
    let new = check(&format!("\u{feff}{xml}"));
    assert!(new.starts_with('\u{feff}'));
    // 加在已经声明了命名空间的那个 Description 上；嵌套结构里的同名属性不动。
    assert!(new.contains("<rdf:Description xmp:Rating=\"2\"/>"));
    assert!(new.contains("<![CDATA[a <b> & \"c\" xmp:Rating=\"1\"]]>"));
    assert!(new.contains("<!-- 别的软件写的注释"));
    assert_eq!(new.matches("xmlns:xmp=").count(), 1);
}

#[test]
fn the_same_value_written_twice_is_changed_everywhere() {
    let xml = doc(&format!(
        "  <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"2\"/>\n  \
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\"><xmp:Rating>2</xmp:Rating></rdf:Description>"
    ));
    let new = check(&xml);
    assert!(new.contains("xmp:Rating=\"4\"") && new.contains("<xmp:Rating>4</xmp:Rating>"));
}

#[test]
fn extended_xmp_segment_is_untouched() {
    let data = jpeg_with(&[
        exif_segment(),
        xmp_segment(&camera_packet(2000)),
        extended_segment(),
    ]);
    let new = jpeg::rewrite(&data, &full_edit(2, "Green"), DATE).unwrap();
    assert_only_xmp_differs(&data, &new.bytes);
    let packet = |d: &[u8]| {
        let mut c = std::io::Cursor::new(d.to_vec());
        String::from_utf8(xmp_packets(&mut c, d.len() as u64).unwrap().remove(0)).unwrap()
    };
    assert_eq!(
        other_content(&packet(&new.bytes)),
        other_content(&packet(&data))
    );
}

#[test]
fn ambiguous_documents_are_refused() {
    let refuse = |xml: &str| edit_xmp(xml, &full_edit(1, "Red"), DATE).unwrap_err();
    // 同一个属性两处值不一样。
    let two = doc(&format!(
        "  <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"2\"/>\n  \
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"3\"/>"
    ));
    assert_eq!(refuse(&two), Refusal::Conflicting);
    // 带限定词或子结构的属性。
    for body in [
        "<xmp:Label xml:lang=\"x\">a</xmp:Label>",
        "<xmp:Label><rdf:Alt><rdf:li>a</rdf:li></rdf:Alt></xmp:Label>",
        "<xmp:Rating><!--x-->3</xmp:Rating>",
    ] {
        let xml = doc(&format!(
            "  <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\">{body}</rdf:Description>"
        ));
        assert_eq!(refuse(&xml), Refusal::ComplexProperty, "{body}");
    }
    let abouts =
        doc("  <rdf:Description rdf:about=\"uuid:1\"/>\n  <rdf:Description rdf:about=\"uuid:2\"/>");
    assert_eq!(refuse(&abouts), Refusal::Structure);
    assert_eq!(refuse(&doc("  <other/>")), Refusal::Structure);
    assert_eq!(refuse(&doc("")), Refusal::NoDescription);
    assert_eq!(refuse("<html><body/></html>"), Refusal::Structure);
    assert_eq!(refuse("<a><b></a></b>"), Refusal::BadXml);
    assert_eq!(refuse(""), Refusal::BadXml);
    // 控制字符不能写进去。
    let ok = doc("  <rdf:Description rdf:about=\"\"/>");
    assert_eq!(
        edit_xmp(&ok, &label(Some("a\u{1}b")), DATE).unwrap_err(),
        Refusal::BadValue
    );
    assert_eq!(read_raw(&ok).unwrap(), RawMarks::default());
}

#[test]
fn odd_label_text_survives_a_round_trip() {
    let xml = doc("  <rdf:Description rdf:about=\"\"/>");
    for text in [
        "待修 & <精选>",
        "\"quoted\" 'single'",
        " padded ",
        "tab\tand\nnewline",
    ] {
        let new = edit_xmp(&xml, &label(Some(text)), DATE).unwrap();
        assert_eq!(read_raw(&new.text).unwrap().label.as_deref(), Some(text));
    }
}

// ---------- 真实素材（只读：改的是内存里的内容） ----------

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for item in fs::read_dir(dir).unwrap().flatten() {
        let path = item.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES"]
fn real_acr_sidecars_and_bridge_jpegs() {
    let mut files = Vec::new();
    walk(&fixtures_dir().join("campus-copy"), &mut files);
    let extension = |p: &Path| {
        p.extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    };
    let mut sidecars = 0;
    for path in files.iter().filter(|p| extension(p) == "xmp") {
        let text = fs::read_to_string(path).unwrap();
        let new = check(&text);
        assert!(new.contains("camera-raw-settings") == text.contains("camera-raw-settings"));
        sidecars += 1;
    }
    assert_eq!(sidecars, 6);

    // Bridge 打过星的 JPEG（XMP 里写着 3 星）。整个文件在内存里改。
    let mut bridge = 0;
    for path in files.iter().filter(|p| extension(p) == "jpg") {
        let data = fs::read(path).unwrap();
        let mut cursor = std::io::Cursor::new(&data);
        let Some(packet) = xmp_packets(&mut cursor, data.len() as u64)
            .unwrap()
            .into_iter()
            .next()
        else {
            continue;
        };
        if parse_xmp(&packet).rating != Some(3) {
            continue;
        }
        bridge += 1;
        let new = jpeg::rewrite(&data, &full_edit(5, "Yellow"), DATE)
            .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
        assert_only_xmp_differs(&data, &new.bytes);
        let mut cursor = std::io::Cursor::new(&new.bytes);
        let rewritten = xmp_packets(&mut cursor, new.bytes.len() as u64)
            .unwrap()
            .remove(0);
        let text = |p: &[u8]| String::from_utf8(p.to_vec()).unwrap();
        assert_eq!(
            other_content(&text(&rewritten)),
            other_content(&text(&packet)),
            "{}",
            path.display()
        );
        let values = parse_xmp(&rewritten);
        assert_eq!(
            (values.rating, values.label.as_deref()),
            (Some(5), Some("Yellow"))
        );
    }
    assert_eq!(bridge, 107);
    println!("核对了 {sidecars} 个 ACR sidecar 和 {bridge} 个 Bridge 写过的 JPEG");
}
