//! 严格解析和改前改后的结构比较（roxmltree）。认不出的结构一律拒绝。

use std::fmt::Write;

use roxmltree::{Document, Node, NodeType};

use super::{Change, MarkEdit, NS_RDF, NS_XMP, RawMarks, Refusal};

const NS_META: &str = "adobe:ns:meta/";
/// 本软件会改的三个属性。
const OURS: [&str; 3] = ["Rating", "Label", "MetadataDate"];

pub(super) struct Inspection {
    pub marks: RawMarks,
    /// `rdf:RDF` 下面的 `rdf:Description` 个数（另一个解析器要数出同样多）。
    pub descriptions: usize,
}

fn parse(xml: &str) -> Result<Document<'_>, Refusal> {
    // 默认不接受 DTD；不合规的 XML、没声明的前缀、重复属性都会报错。
    Document::parse(xml).map_err(|_| Refusal::BadXml)
}

fn is(node: Node<'_, '_>, ns: &str, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(ns) && node.tag_name().name() == local
}

fn blank(text: &str) -> bool {
    text.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

fn rdf_of<'a, 'd>(doc: &'a Document<'d>) -> Result<Node<'a, 'd>, Refusal> {
    let root = doc.root_element();
    if is(root, NS_RDF, "RDF") {
        return Ok(root);
    }
    if root.tag_name().namespace() != Some(NS_META)
        || !matches!(root.tag_name().name(), "xmpmeta" | "xapmeta")
    {
        return Err(Refusal::Structure);
    }
    let mut elements = root.children().filter(Node::is_element);
    match (elements.next(), elements.next()) {
        (Some(rdf), None) if is(rdf, NS_RDF, "RDF") => Ok(rdf),
        _ => Err(Refusal::Structure),
    }
}

fn descriptions<'a, 'd>(rdf: Node<'a, 'd>) -> Result<Vec<Node<'a, 'd>>, Refusal> {
    let mut out = Vec::new();
    let mut about: Option<&str> = None;
    for child in rdf.children() {
        match child.node_type() {
            NodeType::Element => {
                if !is(child, NS_RDF, "Description") {
                    return Err(Refusal::Structure);
                }
                // 按规范它们描述的是同一个东西。
                let this = child
                    .attribute((NS_RDF, "about"))
                    .or_else(|| child.attribute("about"))
                    .unwrap_or("");
                if *about.get_or_insert(this) != this {
                    return Err(Refusal::Structure);
                }
                out.push(child);
            }
            NodeType::Text if !blank(child.text().unwrap_or("")) => {
                return Err(Refusal::Structure);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// 一个属性在全部顶层 `Description` 里写着的每一处的值。
fn values(descriptions: &[Node<'_, '_>], local: &str) -> Result<Vec<String>, Refusal> {
    let mut out = Vec::new();
    for d in descriptions {
        if let Some(v) = d.attribute((NS_XMP, local)) {
            out.push(v.to_string());
        }
        for child in d.children().filter(|c| is(*c, NS_XMP, local)) {
            if child.attributes().len() > 0 || child.children().any(|c| !c.is_text()) {
                return Err(Refusal::ComplexProperty);
            }
            out.push(child.children().filter_map(|c| c.text()).collect());
        }
    }
    Ok(out)
}

/// 同一个属性的各处必须一致，否则说不清现在的值是什么。
fn single(values: Vec<String>) -> Result<Option<String>, Refusal> {
    let mut iter = values.into_iter();
    let Some(first) = iter.next() else {
        return Ok(None);
    };
    if iter.any(|v| v != first) {
        return Err(Refusal::Conflicting);
    }
    Ok(Some(first))
}

pub(super) fn inspect(xml: &str) -> Result<Inspection, Refusal> {
    let doc = parse(xml)?;
    let descriptions = descriptions(rdf_of(&doc)?)?;
    values(&descriptions, "MetadataDate")?;
    Ok(Inspection {
        marks: RawMarks {
            rating: single(values(&descriptions, "Rating")?)?,
            label: single(values(&descriptions, "Label")?)?,
        },
        descriptions: descriptions.len(),
    })
}

/// 把整个文档写成一种与前缀、空白无关的形式，本软件会改的三个属性除外。
fn canonical(doc: &Document<'_>) -> Result<String, Refusal> {
    let rdf = rdf_of(doc)?;
    let mut out = String::new();
    for node in doc.root().children() {
        write_node(&mut out, node, rdf, true);
    }
    Ok(out)
}

fn write_node(out: &mut String, node: Node<'_, '_>, rdf: Node<'_, '_>, skip_blank: bool) {
    match node.node_type() {
        NodeType::Element => {
            let top = node.parent() == Some(rdf);
            let name = node.tag_name();
            let _ = write!(out, "<{:?} {:?}", name.namespace(), name.name());
            let mut attributes: Vec<(Option<&str>, &str, &str)> = node
                .attributes()
                .filter(|a| !(top && a.namespace() == Some(NS_XMP) && OURS.contains(&a.name())))
                .map(|a| (a.namespace(), a.name(), a.value()))
                .collect();
            attributes.sort();
            let _ = write!(out, " {attributes:?}>");
            // 排版用的空白不算内容：有子元素时，以及 RDF 和顶层 Description 里面。
            let layout = top || node == rdf || node.children().any(|c| c.is_element());
            for child in node.children() {
                if top
                    && child.is_element()
                    && child.tag_name().namespace() == Some(NS_XMP)
                    && OURS.contains(&child.tag_name().name())
                {
                    continue;
                }
                write_node(out, child, rdf, layout);
            }
            out.push_str("</>");
        }
        NodeType::Text => {
            let text = node.text().unwrap_or("");
            if !(skip_blank && blank(text)) {
                let _ = write!(out, "T{text:?}");
            }
        }
        NodeType::Comment => {
            let _ = write!(out, "C{:?}", node.text().unwrap_or(""));
        }
        NodeType::PI => {
            if let Some(pi) = node.pi() {
                let _ = write!(out, "P{:?}{:?}", pi.target, pi.value);
            }
        }
        NodeType::Root => {}
    }
}

/// 两份 XMP 文本是否只差本软件会改的三个属性（残留清理决定能不能删备份时用）。
/// 任何一份解析不了都算「不只差标记」。
pub(super) fn only_marks_differ(a: &str, b: &str) -> bool {
    let (Ok(x), Ok(y)) = (parse(a), parse(b)) else {
        return false;
    };
    matches!((canonical(&x), canonical(&y)), (Ok(p), Ok(q)) if p == q)
}

/// 改完的结果必须还是认得的 XMP，三个属性是想要的值，别的什么都没变。
pub(super) fn verify(
    old: &str,
    new: &str,
    change: &MarkEdit,
    date: &str,
    expected: &RawMarks,
) -> Result<(), Refusal> {
    let failed = |_| Refusal::SelfCheck;
    let old_doc = parse(old).map_err(failed)?;
    let new_doc = parse(new).map_err(failed)?;
    if canonical(&old_doc).map_err(failed)? != canonical(&new_doc).map_err(failed)? {
        return Err(Refusal::SelfCheck);
    }
    let old_list = descriptions(rdf_of(&old_doc).map_err(failed)?).map_err(failed)?;
    let new_list = descriptions(rdf_of(&new_doc).map_err(failed)?).map_err(failed)?;
    for (name, change, want) in [
        ("Rating", &change.rating, &expected.rating),
        ("Label", &change.label, &expected.label),
    ] {
        let now = values(&new_list, name).map_err(failed)?;
        match change {
            // 没要求改的：每一处都原样。
            Change::Keep => {
                if now != values(&old_list, name).map_err(failed)? {
                    return Err(Refusal::SelfCheck);
                }
            }
            _ => {
                if single(now).map_err(failed)? != *want {
                    return Err(Refusal::SelfCheck);
                }
            }
        }
    }
    let dates = values(&new_list, "MetadataDate").map_err(failed)?;
    if single(dates).map_err(failed)?.as_deref() != Some(date) {
        return Err(Refusal::SelfCheck);
    }
    Ok(())
}
