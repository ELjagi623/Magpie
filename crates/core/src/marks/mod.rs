//! 照片上已有的星级、颜色标签和拒绝标记（第二轮 P8 读取；写入见第二轮 P9）。
//!
//! # 从哪里读（R12.12）
//!
//! - **JPEG**：文件里内嵌的 XMP（`xmp:Rating` / `xmp:Label`）。JPEG 旁边的 `.xmp` 不读
//!   （Lightroom 也不读）。
//! - **RAW**：旁边的 `.xmp`（优先 `主文件名.xmp`，扩展名不分大小写）；里面没有评级时依次看
//!   RAW 里内嵌的 XMP（RAF 的内嵌 JPEG、TIFF 系的 `0x02BC`、CR3 的 XMP 盒）。
//! - **视频**：只看旁边的 `.xmp`。
//! - 以上都没有 XMP 评级时取 EXIF `Rating`（`0x4746`），**只认大于 0 的值**。
//! - `xmp:Rating = -1` 是「拒绝」。XMP 里写着 0 就是未打星，不再看 EXIF。
//!
//! # 不变量
//!
//! - **只读**。
//! - 解析失败（损坏的 XML、读不出来的段）按「没有这项信息」处理，不让程序出错。
//! - 读 `.xmp` 出错（不是「内容坏了」，是读不到）会返回错误，调用方据此决定不缓存。

use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, ResolveResult};
use quick_xml::reader::NsReader;
use serde::{Deserialize, Serialize};

use crate::media::{MediaInfo, MediaKind, xmp_packets};

const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// 比这大的 `.xmp` 不读（带大量修图历史的 sidecar 一般几十到几百 KB）。
const MAX_SIDECAR_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LABEL_CHARS: usize = 100;

/// 一个文件上的标记。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks {
    /// 1–5；未打星为 `None`。拒绝的文件没有星级。
    pub rating: Option<u8>,
    pub rejected: bool,
    /// 颜色标签的原文（各软件、各语言写的名字不同，见 [`label_color`]）。
    pub label: Option<String>,
}

impl Marks {
    /// 排序用的数值：拒绝 -1，未打星 0，其余是星数。
    pub fn rank(&self) -> i8 {
        if self.rejected {
            -1
        } else {
            self.rating.unwrap_or(0) as i8
        }
    }
}

/// 一段 XMP 里写着的内容；字段为 `None` 表示没有写这一项。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmpValues {
    /// -1（拒绝）到 5。
    pub rating: Option<i8>,
    pub label: Option<String>,
}

impl XmpValues {
    /// 自己没有的项从 `other` 补。
    fn fill_from(&mut self, other: XmpValues) {
        self.rating = self.rating.or(other.rating);
        if self.label.is_none() {
            self.label = other.label;
        }
    }
}

/// 各软件、各语言的标签名与颜色的对照表（数据，不是界面文字）。
const LABEL_NAMES: &str = include_str!("label_names.tsv");
const COLORS: [&str; 5] = ["red", "yellow", "green", "blue", "purple"];

/// 认得出颜色的标签名：Lightroom 的颜色名、Bridge 的默认名，以及它们的中文版。返回
/// `red` / `yellow` / `green` / `blue` / `purple`。
pub fn label_color(label: &str) -> Option<&'static str> {
    let label = label.trim().to_lowercase();
    let line = LABEL_NAMES
        .lines()
        .filter(|l| !l.starts_with('#'))
        .find(|l| l.split('\t').skip(1).any(|name| name.trim() == label))?;
    let color = line.split('\t').next()?;
    COLORS.into_iter().find(|c| *c == color)
}

fn parse_rating(text: &str) -> Option<i8> {
    let value: f64 = text.trim().parse().ok()?;
    let value = value.round();
    (-1.0..=5.0).contains(&value).then_some(value as i8)
}

fn clean_label(text: &str) -> Option<String> {
    let text: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL_CHARS)
        .collect();
    (!text.is_empty()).then_some(text)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Node {
    Rdf,
    /// `rdf:RDF` 直接下面的 `rdf:Description`：它的属性和子元素才是这张照片的属性。
    Description,
    Rating,
    Label,
    Other,
}

fn is_ns(result: &ResolveResult<'_>, uri: &str) -> bool {
    matches!(result, ResolveResult::Bound(Namespace(ns)) if *ns == uri)
}

fn node_of(ns: &ResolveResult<'_>, local: &str, parent: Option<Node>) -> Node {
    if is_ns(ns, NS_RDF) && local == "RDF" {
        Node::Rdf
    } else if is_ns(ns, NS_RDF) && local == "Description" && parent == Some(Node::Rdf) {
        Node::Description
    } else if parent == Some(Node::Description) && is_ns(ns, NS_XMP) && local == "Rating" {
        Node::Rating
    } else if parent == Some(Node::Description) && is_ns(ns, NS_XMP) && local == "Label" {
        Node::Label
    } else {
        Node::Other
    }
}

/// 取一段 XMP（整个包或整个 `.xmp` 文件）里的评级和标签。读不懂的地方当没有。
pub fn parse_xmp(data: &[u8]) -> XmpValues {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    // 内嵌的包常用空字节或空格把预留空间填满。
    let end = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let text = String::from_utf8_lossy(&data[..end]);
    let mut reader = NsReader::from_str(&text);
    let mut stack: Vec<Node> = Vec::new();
    let mut out = XmpValues::default();
    let (mut rating_text, mut label_text) = (String::new(), String::new());
    // 读到结尾或读不下去（损坏）就停。
    while let Ok((ns, event)) = reader.read_resolved_event() {
        let open = |start: &BytesStart<'_>, ns: &ResolveResult<'_>, parent| {
            node_of(ns, start.local_name().into_inner(), parent)
        };
        match event {
            Event::Start(start) => {
                let node = open(&start, &ns, stack.last().copied());
                if node == Node::Description {
                    attributes(&reader, &start, &mut out);
                }
                stack.push(node);
            }
            Event::Empty(start) => {
                if open(&start, &ns, stack.last().copied()) == Node::Description {
                    attributes(&reader, &start, &mut out);
                }
            }
            Event::End(_) => match stack.pop() {
                Some(Node::Rating) => {
                    out.rating = out.rating.or_else(|| parse_rating(&rating_text));
                    rating_text.clear();
                }
                Some(Node::Label) => {
                    if out.label.is_none() {
                        out.label = clean_label(&label_text);
                    }
                    label_text.clear();
                }
                _ => {}
            },
            Event::Text(t) => match stack.last() {
                Some(Node::Rating) => rating_text.push_str(&t),
                Some(Node::Label) => label_text.push_str(&t),
                _ => {}
            },
            Event::CData(t) => {
                if stack.last() == Some(&Node::Label) {
                    label_text.push_str(&t);
                }
            }
            Event::GeneralRef(r) => {
                if stack.last() == Some(&Node::Label) {
                    let resolved = match r.resolve_char_ref() {
                        Ok(Some(c)) => Some(c.to_string()),
                        _ => quick_xml::escape::resolve_predefined_entity(&r).map(str::to_string),
                    };
                    label_text.push_str(&resolved.unwrap_or_default());
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

/// `rdf:Description` 上写成属性的评级和标签。
fn attributes(reader: &NsReader<&[u8]>, start: &BytesStart<'_>, out: &mut XmpValues) {
    for attr in start.attributes().flatten() {
        let (ns, local) = reader.resolver().resolve_attribute(attr.key);
        if !is_ns(&ns, NS_XMP) {
            continue;
        }
        let Ok(value) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        match local.into_inner() {
            "Rating" => out.rating = out.rating.or_else(|| parse_rating(&value)),
            "Label" if out.label.is_none() => out.label = clean_label(&value),
            _ => {}
        }
    }
}

/// 挂在一个文件上的几个 `.xmp` 里读哪一个：优先 `主文件名.xmp`（Adobe 的写法）。
pub fn preferred_sidecar<'a>(name: &str, sidecars: &'a [String]) -> Option<&'a String> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let adobe = format!("{stem}.xmp").to_lowercase();
    sidecars
        .iter()
        .find(|s| s.to_lowercase() == adobe)
        .or_else(|| sidecars.first())
}

/// 这类文件的标记会不会写在 `.xmp` 里。
pub fn uses_sidecar(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Raw | MediaKind::Video)
}

fn read_sidecar(path: &Path) -> io::Result<XmpValues> {
    if fs::metadata(path)?.len() > MAX_SIDECAR_BYTES {
        return Ok(XmpValues::default());
    }
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_SIDECAR_BYTES)
        .read_to_end(&mut data)?;
    Ok(parse_xmp(&data))
}

fn embedded<R: Read + Seek>(source: &mut R, len: u64) -> io::Result<XmpValues> {
    let mut out = XmpValues::default();
    for packet in xmp_packets(source, len)? {
        out.fill_from(parse_xmp(&packet));
    }
    Ok(out)
}

/// 把读到的 XMP 和 EXIF 评级合成最后的标记。
pub fn combine(xmp: XmpValues, exif_rating: Option<u32>) -> Marks {
    let rating = xmp
        .rating
        .or_else(|| exif_rating.filter(|r| (1..=5).contains(r)).map(|r| r as i8));
    Marks {
        rating: rating.filter(|&r| r > 0).map(|r| r as u8),
        rejected: rating == Some(-1),
        label: xmp.label,
    }
}

/// 读一个文件的标记。`sidecar` 是挂在它上面、按 [`preferred_sidecar`] 选出的 `.xmp`；
/// `info` 是 [`crate::media::read_info`] 读到的信息（取 EXIF 评级用）。
pub fn read_marks(
    path: &Path,
    kind: MediaKind,
    sidecar: Option<&PathBuf>,
    info: Option<&MediaInfo>,
) -> io::Result<Marks> {
    let mut values = XmpValues::default();
    if uses_sidecar(kind)
        && let Some(sidecar) = sidecar
    {
        values = read_sidecar(sidecar)?;
    }
    let need_embedded = match kind {
        MediaKind::Jpeg => true,
        // sidecar 里两项都有时不用再开 RAW。
        MediaKind::Raw => values.rating.is_none() || (sidecar.is_none() && values.label.is_none()),
        _ => false,
    };
    if need_embedded {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut inside = embedded(&mut file, len)?;
        // 有 sidecar 时标签以它为准（没写就是没有标签）。
        if kind == MediaKind::Raw && sidecar.is_some() {
            inside.label = None;
        }
        values.fill_from(inside);
    }
    let exif = matches!(kind, MediaKind::Jpeg | MediaKind::Raw)
        .then(|| info.and_then(|i| i.exif_rating))
        .flatten();
    Ok(combine(values, exif))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(body: &str) -> Vec<u8> {
        format!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
             <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
             <rdf:RDF xmlns:rdf=\"{NS_RDF}\">{body}</rdf:RDF></x:xmpmeta>\n\
             <?xpacket end=\"w\"?>"
        )
        .into_bytes()
    }

    fn values(rating: Option<i8>, label: Option<&str>) -> XmpValues {
        XmpValues {
            rating,
            label: label.map(str::to_string),
        }
    }

    #[test]
    fn attribute_and_element_forms_and_other_prefixes() {
        let attr = packet(&format!(
            "<rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"3\" \
             xmp:Label=\"Select\"/>"
        ));
        assert_eq!(parse_xmp(&attr), values(Some(3), Some("Select")));
        // 元素写法、换了前缀名、实体。
        let element = packet(&format!(
            "<rdf:Description rdf:about=\"\" xmlns:xap=\"{NS_XMP}\">\
             <xap:Rating>-1</xap:Rating><xap:Label>A &amp; B&#x7EA2;</xap:Label>\
             </rdf:Description>"
        ));
        assert_eq!(parse_xmp(&element), values(Some(-1), Some("A & B红")));
        // 第二个 Description 里的也认。
        let split = packet(&format!(
            "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"/>\
             <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"5\">\
             </rdf:Description>"
        ));
        assert_eq!(parse_xmp(&split), values(Some(5), None));
    }

    #[test]
    fn nested_and_foreign_properties_are_ignored() {
        let data = packet(&format!(
            "<rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" \
             xmlns:other=\"http://example.com/\" other:Rating=\"4\">\
             <other:Nested><rdf:Description xmp:Rating=\"2\"/></other:Nested>\
             <other:Rating>1</other:Rating></rdf:Description>"
        ));
        assert_eq!(parse_xmp(&data), XmpValues::default());
    }

    #[test]
    fn broken_and_out_of_range_input_is_nothing() {
        for data in [&b""[..], b"not xml at all <<<", b"<x:xmpmeta", b"\0\0\0\0"] {
            assert_eq!(parse_xmp(data), XmpValues::default());
        }
        for bad in ["6", "-2", "abc", ""] {
            let data = packet(&format!(
                "<rdf:Description xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"{bad}\" xmp:Label=\" \"/>"
            ));
            assert_eq!(parse_xmp(&data), XmpValues::default(), "{bad}");
        }
        // 结尾的填充字节。
        let mut padded = packet(&format!(
            "<rdf:Description xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"2.0\"/>"
        ));
        padded.extend([0; 100]);
        assert_eq!(parse_xmp(&padded).rating, Some(2));
    }

    #[test]
    fn exif_rating_only_counts_when_positive_and_xmp_is_silent() {
        let none = XmpValues::default();
        assert_eq!(combine(none.clone(), Some(4)).rating, Some(4));
        assert_eq!(combine(none.clone(), Some(0)), Marks::default());
        assert_eq!(combine(none, Some(99)), Marks::default());
        assert_eq!(combine(values(Some(0), None), Some(4)), Marks::default());
        let rejected = combine(values(Some(-1), None), Some(4));
        assert!(rejected.rejected && rejected.rating.is_none());
        assert_eq!(rejected.rank(), -1);
    }

    #[test]
    fn labels_and_sidecar_choice() {
        for (name, color) in [
            ("Red", Some("red")),
            ("Select", Some("red")),
            ("To Do", Some("purple")),
            ("绿色", Some("green")),
            ("Winner", None),
        ] {
            assert_eq!(label_color(name), color, "{name}");
        }
        let list = vec!["A.RAF.xmp".to_string(), "a.XMP".to_string()];
        assert_eq!(preferred_sidecar("A.RAF", &list).unwrap(), "a.XMP");
        assert_eq!(preferred_sidecar("A.RAF", &list[..1]).unwrap(), "A.RAF.xmp");
        assert!(preferred_sidecar("A.RAF", &[]).is_none());
    }
}
