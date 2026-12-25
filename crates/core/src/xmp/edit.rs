//! 找到要改的字节区间并拼接。用 quick-xml 逐个读标记取位置；每个起始标记里属性的位置
//! 自己扫一遍。没改到的字节原样照抄。

use std::ops::Range;

use quick_xml::events::Event;
use quick_xml::reader::Reader;

use super::{Change, MarkEdit, NS_RDF, NS_XMP, Refusal, escape};

const NAMES: [&str; 3] = ["Rating", "Label", "MetadataDate"];
const NS_XML: &str = "http://www.w3.org/XML/1998/namespace";

struct Attribute<'a> {
    name: &'a str,
    /// 连同前面的空白，删掉它就是删掉这个属性。
    span: Range<usize>,
    /// 引号里面。
    value: Range<usize>,
}

struct Description {
    /// 起始标记里最后一个属性之后的位置：新属性插在这里。
    insert_at: usize,
    attributes: Vec<(usize, Range<usize>, Range<usize>)>,
    /// 写成子元素的属性。
    elements: Vec<Element>,
    /// 这个元素上生效的命名空间声明（前缀, URI），后面的盖住前面的。
    scope: Vec<(String, String)>,
    about_empty: bool,
}

struct Element {
    which: usize,
    qname: String,
    /// 整个元素。
    span: Range<usize>,
    /// 起始标记结束处到结束标记开始处；`<a/>` 写法为 `None`。
    inner: Option<Range<usize>>,
}

enum Frame {
    Rdf,
    Description(usize),
    /// 一个正在读的目标属性元素：`(所在 Description, 它在 elements 里的位置)`。
    Property(usize, usize),
    Other,
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// 扫一个起始标记。`start` 是 `<` 在整段里的位置，`tag` 不含结尾的 `>` 或 `/>`。
fn scan_tag(tag: &str, start: usize) -> Result<(&str, Vec<Attribute<'_>>), Refusal> {
    let bytes = tag.as_bytes();
    let mut i = 1;
    while i < bytes.len() && !is_space(bytes[i]) {
        i += 1;
    }
    let name = &tag[1..i];
    let mut out = Vec::new();
    loop {
        let gap = i;
        while i < bytes.len() && is_space(bytes[i]) {
            i += 1;
        }
        if i == bytes.len() {
            return Ok((name, out));
        }
        if i == gap {
            return Err(Refusal::BadXml);
        }
        let name_start = i;
        while i < bytes.len() && !is_space(bytes[i]) && bytes[i] != b'=' {
            i += 1;
        }
        let attribute = &tag[name_start..i];
        while i < bytes.len() && is_space(bytes[i]) {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            return Err(Refusal::BadXml);
        }
        i += 1;
        while i < bytes.len() && is_space(bytes[i]) {
            i += 1;
        }
        let quote = match bytes.get(i) {
            Some(&q @ (b'"' | b'\'')) => q,
            _ => return Err(Refusal::BadXml),
        };
        i += 1;
        let value_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i == bytes.len() {
            return Err(Refusal::BadXml);
        }
        out.push(Attribute {
            name: attribute,
            span: start + gap..start + i + 1,
            value: start + value_start..start + i,
        });
        i += 1;
    }
}

/// `前缀:本地名` 按当前作用域解析。没有前缀的属性不属于任何命名空间。
fn resolve<'a>(
    qname: &'a str,
    scope: &'a [(String, String)],
    attribute: bool,
) -> (Option<&'a str>, &'a str) {
    let (prefix, local) = match qname.split_once(':') {
        Some((p, l)) => (p, l),
        None if attribute => return (None, qname),
        None => ("", qname),
    };
    if prefix == "xml" {
        return (Some(NS_XML), local);
    }
    let uri = scope
        .iter()
        .rev()
        .find(|(p, _)| p == prefix)
        .map(|(_, u)| u.as_str())
        .filter(|u| !u.is_empty());
    (uri, local)
}

fn locate(xml: &str) -> Result<Vec<Description>, Refusal> {
    let mut reader = Reader::from_str(xml);
    let mut descriptions: Vec<Description> = Vec::new();
    // (元素种类, 进入它之前作用域的长度)
    let mut stack: Vec<(Frame, usize)> = Vec::new();
    let mut scope: Vec<(String, String)> = Vec::new();
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|_| Refusal::BadXml)?;
        let end = reader.buffer_position() as usize;
        let raw = xml.get(start..end).ok_or(Refusal::BadXml)?;
        let in_property = matches!(stack.last(), Some((Frame::Property(..), _)));
        match &event {
            Event::Start(_) | Event::Empty(_) => {
                let empty = matches!(event, Event::Empty(_));
                if in_property {
                    return Err(Refusal::ComplexProperty);
                }
                let closing = if empty { "/>" } else { ">" };
                let tag = raw
                    .strip_suffix(closing)
                    .filter(|t| t.starts_with('<'))
                    .ok_or(Refusal::BadXml)?;
                let (name, attributes) = scan_tag(tag, start)?;
                let depth = scope.len();
                for a in &attributes {
                    let prefix = match a.name.strip_prefix("xmlns") {
                        Some("") => Some(""),
                        Some(rest) => rest.strip_prefix(':'),
                        None => None,
                    };
                    if let Some(prefix) = prefix {
                        let uri = &xml[a.value.clone()];
                        scope.push((prefix.to_string(), uri.to_string()));
                    }
                }
                let (ns, local) = resolve(name, &scope, false);
                let frame = match stack.last() {
                    _ if ns == Some(NS_RDF) && local == "RDF" && stack.len() <= 1 => Frame::Rdf,
                    Some((Frame::Rdf, _)) if ns == Some(NS_RDF) && local == "Description" => {
                        let mut found = Vec::new();
                        let mut about_empty = true;
                        for a in attributes.iter().filter(|a| !a.name.starts_with("xmlns")) {
                            let (ns, local) = resolve(a.name, &scope, true);
                            if local == "about" && matches!(ns, None | Some(NS_RDF)) {
                                about_empty = a.value.is_empty();
                            }
                            if ns == Some(NS_XMP)
                                && let Some(which) = NAMES.iter().position(|n| *n == local)
                            {
                                found.push((which, a.span.clone(), a.value.clone()));
                            }
                        }
                        let insert_at = attributes
                            .last()
                            .map_or(start + 1 + name.len(), |a| a.span.end);
                        descriptions.push(Description {
                            insert_at,
                            attributes: found,
                            elements: Vec::new(),
                            scope: scope.clone(),
                            about_empty,
                        });
                        Frame::Description(descriptions.len() - 1)
                    }
                    Some((Frame::Description(d), _)) => {
                        let d = *d;
                        match NAMES.iter().position(|n| *n == local) {
                            Some(which) if ns == Some(NS_XMP) => {
                                if attributes.iter().any(|a| !a.name.starts_with("xmlns")) {
                                    return Err(Refusal::ComplexProperty);
                                }
                                descriptions[d].elements.push(Element {
                                    which,
                                    qname: name.to_string(),
                                    span: start..end,
                                    inner: (!empty).then_some(end..end),
                                });
                                Frame::Property(d, descriptions[d].elements.len() - 1)
                            }
                            _ => Frame::Other,
                        }
                    }
                    _ => Frame::Other,
                };
                if empty {
                    scope.truncate(depth);
                } else {
                    stack.push((frame, depth));
                }
            }
            Event::End(_) => {
                let (frame, depth) = stack.pop().ok_or(Refusal::BadXml)?;
                scope.truncate(depth);
                if let Frame::Property(d, e) = frame {
                    let element = &mut descriptions[d].elements[e];
                    element.span.end = end;
                    if let Some(inner) = &mut element.inner {
                        inner.end = start;
                    }
                }
            }
            Event::Comment(_) | Event::PI(_) if in_property => {
                return Err(Refusal::ComplexProperty);
            }
            Event::DocType(_) => return Err(Refusal::BadXml),
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(Refusal::BadXml);
    }
    Ok(descriptions)
}

/// 给还没声明 XMP 命名空间的元素挑一个没被占用的前缀。
fn free_prefix(scope: &[(String, String)]) -> String {
    ["xmp", "xap"]
        .into_iter()
        .map(str::to_string)
        .chain((1..).map(|n| format!("xmp{n}")))
        .find(|p| !scope.iter().any(|(used, _)| used == p))
        .expect("an unused prefix always exists")
}

/// 作用域里现在指向 XMP 命名空间的非空前缀。
fn xmp_prefix(scope: &[(String, String)]) -> Option<&str> {
    scope.iter().rev().find_map(|(prefix, uri)| {
        let effective = scope.iter().rev().find(|(p, _)| p == prefix);
        (!prefix.is_empty() && uri == NS_XMP && effective.is_some_and(|(_, u)| u == NS_XMP))
            .then_some(prefix.as_str())
    })
}

pub(super) fn apply(
    xml: &str,
    change: &MarkEdit,
    date: &str,
    expected_descriptions: usize,
) -> Result<String, Refusal> {
    let descriptions = locate(xml)?;
    if descriptions.len() != expected_descriptions {
        return Err(Refusal::SelfCheck);
    }
    let date = Change::Set(date.to_string());
    let mut splices: Vec<(Range<usize>, String)> = Vec::new();
    // 没有现成位置、要新加的属性。
    let mut additions: Vec<(&str, &str)> = Vec::new();
    for (which, change) in [&change.rating, &change.label, &date]
        .into_iter()
        .enumerate()
    {
        if change.is_keep() {
            continue;
        }
        let mut found = false;
        for d in &descriptions {
            for (_, span, value) in d.attributes.iter().filter(|(w, ..)| *w == which) {
                found = true;
                match change {
                    Change::Set(v) => splices.push((value.clone(), escape(v))),
                    _ => splices.push((span.clone(), String::new())),
                }
            }
            for e in d.elements.iter().filter(|e| e.which == which) {
                found = true;
                match (change, &e.inner) {
                    (Change::Set(v), Some(inner)) => splices.push((inner.clone(), escape(v))),
                    (Change::Set(v), None) => {
                        let open = xml[e.span.clone()]
                            .strip_suffix("/>")
                            .ok_or(Refusal::SelfCheck)?;
                        let text = format!("{open}>{}</{}>", escape(v), e.qname);
                        splices.push((e.span.clone(), text));
                    }
                    _ => {
                        // 连同它前面那段排版空白一起删。
                        let before = xml[..e.span.start].trim_end_matches([' ', '\t', '\r', '\n']);
                        splices.push((before.len()..e.span.end, String::new()));
                    }
                }
            }
        }
        if !found && let Change::Set(v) = change {
            additions.push((NAMES[which], v));
        }
    }
    if !additions.is_empty() {
        let target = descriptions
            .iter()
            .find(|d| xmp_prefix(&d.scope).is_some())
            .or_else(|| descriptions.iter().find(|d| d.about_empty))
            .or_else(|| descriptions.first())
            .ok_or(Refusal::NoDescription)?;
        let mut text = String::new();
        let prefix = match xmp_prefix(&target.scope) {
            Some(p) => p.to_string(),
            None => {
                let p = free_prefix(&target.scope);
                text.push_str(&format!("\n    xmlns:{p}=\"{NS_XMP}\""));
                p
            }
        };
        for (name, value) in additions {
            text.push_str(&format!("\n   {prefix}:{name}=\"{}\"", escape(value)));
        }
        splices.push((target.insert_at..target.insert_at, text));
    }
    splices.sort_by_key(|(range, _)| (range.start, range.end));
    if splices.windows(2).any(|w| w[0].0.end > w[1].0.start) {
        return Err(Refusal::SelfCheck);
    }
    let mut out = xml.to_string();
    for (range, text) in splices.into_iter().rev() {
        out.replace_range(range, &text);
    }
    Ok(out)
}
