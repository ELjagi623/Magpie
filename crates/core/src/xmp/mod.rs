//! 写 XMP（第二轮 P9，R12.10、R12.13）。这里只做「给一段字节，算出改好的字节」，不碰磁盘；
//! 落盘见 [`crate::tagging`]。
//!
//! # 不变量（改用户原片，任何一条做不到就拒绝，不猜、不降级）
//!
//! - 只有 `xmp:Rating`、`xmp:Label`、`xmp:MetadataDate` 会变。改动是**按字节区间拼接**的：
//!   没改到的字节原样照抄，不做「解析后重新序列化」。
//! - 改之前用严格解析器（roxmltree）确认是看得懂的 XMP；改完再解析一遍比较前后的结构，
//!   除这三个属性以外必须完全一样（[`check`]）。定位改动位置用的是另一个解析器
//!   （quick-xml，[`edit`]），两边对不上也拒绝。
//! - JPEG 里除标准 XMP 段以外的字节（下称「本质」）逐字节不变（[`jpeg`]）。
//! - 属性按**命名空间 URI** 认，不按前缀。

mod check;
mod edit;
pub mod jpeg;

pub const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// JPEG 里一个 XMP 数据包最大多少字节（段长上限减去段头里的标识）。
pub const MAX_PACKET: usize = 65504;
/// 新包和扩大了的包留这么多空白，以后改写不用再挪动别的内容。
pub const PADDING: usize = 2048;

const BOM: &str = "\u{feff}";
const PACKET_BEGIN: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>";
const PACKET_END: &str = "<?xpacket end=\"w\"?>";

/// 对一个属性做什么。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Keep,
    /// 写成这个文字（没有转义过的）。
    Set(String),
    /// 删掉这个属性。
    Remove,
}

impl Change {
    /// 改成「原来是这样」。
    pub fn restore(previous: &Option<String>) -> Change {
        match previous {
            Some(v) => Change::Set(v.clone()),
            None => Change::Remove,
        }
    }

    pub fn applied(&self, current: &Option<String>) -> Option<String> {
        match self {
            Change::Keep => current.clone(),
            Change::Set(v) => Some(v.clone()),
            Change::Remove => None,
        }
    }

    pub fn is_keep(&self) -> bool {
        *self == Change::Keep
    }
}

/// 一次修改。`xmp:MetadataDate` 总是跟着更新，不在这里。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkEdit {
    pub rating: Change,
    pub label: Change,
}

impl MarkEdit {
    /// 把这次修改**动过的项**改成 `to` 里写着的原文（撤销用写之前的，重做用写之后的）。
    /// 没动过的项保持不动。
    pub fn replaying(&self, to: &RawMarks) -> MarkEdit {
        let pick = |changed: &Change, value: &Option<String>| match changed {
            Change::Keep => Change::Keep,
            _ => Change::restore(value),
        };
        MarkEdit {
            rating: pick(&self.rating, &to.rating),
            label: pick(&self.label, &to.label),
        }
    }
}

/// XMP 里写着的原文；`None` 表示没写这个属性。撤销按它恢复。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawMarks {
    pub rating: Option<String>,
    pub label: Option<String>,
}

impl RawMarks {
    pub fn after(&self, edit: &MarkEdit) -> RawMarks {
        RawMarks {
            rating: edit.rating.applied(&self.rating),
            label: edit.label.applied(&self.label),
        }
    }
}

/// 为什么不写这个文件。代码同时是语言文件里的键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotJpeg,
    /// 文件结尾不完整。
    Truncated,
    BadSegment,
    MultipleXmp,
    ExtendedWithoutStandard,
    NotUtf8,
    BadXml,
    /// 是合法的 XML，但不是认得的 XMP 结构。
    Structure,
    /// 同一个属性写了好几处而且值不一样。
    Conflicting,
    /// 属性带着子结构或限定词。
    ComplexProperty,
    /// 数据包声明为只读。
    ReadOnlyPacket,
    TooLarge,
    /// 要扩大或插入的位置在 MPF 之后，挪动内容会让 MPF 的偏移失效。
    AfterMpf,
    NoDescription,
    BadValue,
    /// 改完的结果没通过自查。
    SelfCheck,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NotJpeg => "mark.refused.not_jpeg",
            Refusal::Truncated => "mark.refused.truncated",
            Refusal::BadSegment => "mark.refused.bad_segment",
            Refusal::MultipleXmp => "mark.refused.multiple_xmp",
            Refusal::ExtendedWithoutStandard => "mark.refused.extended_without_standard",
            Refusal::NotUtf8 => "mark.refused.not_utf8",
            Refusal::BadXml => "mark.refused.bad_xml",
            Refusal::Structure => "mark.refused.structure",
            Refusal::Conflicting => "mark.refused.conflicting",
            Refusal::ComplexProperty => "mark.refused.complex_property",
            Refusal::ReadOnlyPacket => "mark.refused.read_only_packet",
            Refusal::TooLarge => "mark.refused.too_large",
            Refusal::AfterMpf => "mark.refused.after_mpf",
            Refusal::NoDescription => "mark.refused.no_description",
            Refusal::BadValue => "mark.refused.bad_value",
            Refusal::SelfCheck => "mark.refused.self_check",
        }
    }
}

/// 改好的一段 XMP 文字。
#[derive(Debug, Clone)]
pub struct Edited {
    pub text: String,
    pub before: RawMarks,
    pub after: RawMarks,
}

/// 读出现在写着的评级和标签原文。看不懂的结构返回拒绝原因。
pub fn read_raw(xml: &str) -> Result<RawMarks, Refusal> {
    check::inspect(xml.strip_prefix(BOM).unwrap_or(xml)).map(|i| i.marks)
}

/// 改一段 XMP（整个 `.xmp` 文件，或 JPEG 数据包里结尾标记之前的部分）。`date` 是写进
/// `xmp:MetadataDate` 的时间。
pub fn edit_xmp(xml: &str, change: &MarkEdit, date: &str) -> Result<Edited, Refusal> {
    let (bom, body) = match xml.strip_prefix(BOM) {
        Some(rest) => (BOM, rest),
        None => ("", xml),
    };
    let old = check::inspect(body)?;
    for value in [&change.rating, &change.label] {
        if let Change::Set(v) = value
            && v.chars()
                .any(|c| c < ' ' && !matches!(c, '\t' | '\n' | '\r'))
        {
            return Err(Refusal::BadValue);
        }
    }
    let new_body = edit::apply(body, change, date, old.descriptions)?;
    let after = old.marks.after(change);
    check::verify(body, &new_body, change, date, &after)?;
    Ok(Edited {
        text: format!("{bom}{new_body}"),
        before: old.marks,
        after,
    })
}

/// 两份 sidecar 的原始字节是否只差本软件会改的三个属性（Rating、Label、MetadataDate）。
/// 残留清理只有在这时才删 `.xmp` 的备份（审查 L3）：解析不了、编码不对、别的内容有任何
/// 不同都返回 `false`，备份留着。
pub(crate) fn sidecar_only_marks_differ(a: &[u8], b: &[u8]) -> bool {
    fn text(data: &[u8]) -> Option<&str> {
        let end = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        let data = &data[..end];
        if data.contains(&0) {
            return None;
        }
        let text = std::str::from_utf8(data).ok()?;
        Some(text.trim_start_matches('\u{feff}'))
    }
    match (text(a), text(b)) {
        (Some(x), Some(y)) => check::only_marks_differ(x, y),
        _ => false,
    }
}

pub(crate) fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
    out
}

/// 一个新的 XMP 文档（不带 xpacket 包装，仿 Lightroom / ACR 的 sidecar）。
pub fn new_document(marks: &RawMarks, date: &str) -> String {
    let mut properties = String::new();
    if let Some(v) = &marks.rating {
        properties.push_str(&format!("\n   xmp:Rating=\"{}\"", escape(v)));
    }
    if let Some(v) = &marks.label {
        properties.push_str(&format!("\n   xmp:Label=\"{}\"", escape(v)));
    }
    properties.push_str(&format!("\n   xmp:MetadataDate=\"{}\"", escape(date)));
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"{} {}\">\n \
         <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\n  \
         <rdf:Description rdf:about=\"\"\n    \
         xmlns:xmp=\"{NS_XMP}\"{properties}/>\n \
         </rdf:RDF>\n</x:xmpmeta>\n",
        crate::APP_NAME,
        crate::VERSION,
    )
}

/// 数据包 = 内容 + 空白填充 + 结尾标记。
struct Packet {
    body: String,
    /// `<?xpacket end=...?>`；没有包装时为空。
    trailer: String,
}

fn split_packet(data: &[u8]) -> Result<Packet, Refusal> {
    let end = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let data = &data[..end];
    if data.contains(&0) {
        // UTF-16 或别的二进制内容。
        return Err(Refusal::NotUtf8);
    }
    let text = std::str::from_utf8(data).map_err(|_| Refusal::NotUtf8)?;
    let text = text.trim_end_matches([' ', '\t', '\r', '\n']);
    let (body, trailer) = match text.rfind("<?xpacket end=") {
        Some(at) => {
            let trailer = &text[at..];
            if trailer.find("?>") != Some(trailer.len() - 2) {
                return Err(Refusal::Structure);
            }
            if trailer.contains("end=\"r\"") || trailer.contains("end='r'") {
                return Err(Refusal::ReadOnlyPacket);
            }
            (&text[..at], trailer)
        }
        None => (text, ""),
    };
    Ok(Packet {
        body: body.trim_end_matches([' ', '\t', '\r', '\n']).to_string(),
        trailer: trailer.to_string(),
    })
}

/// 恰好 `len` 字节的空白（每 100 字节换一行）。
fn padding(len: usize) -> impl Iterator<Item = u8> {
    (0..len).map(|i| if i % 100 == 0 { b'\n' } else { b' ' })
}

/// 把内容和结尾标记拼成数据包。放得进 `keep_len` 时长度恰好是它；否则按新长度（带约
/// 2 KB 填充）。超过 JPEG 段的上限返回 `None`。
fn assemble(body: &str, trailer: &str, keep_len: Option<usize>) -> Option<Vec<u8>> {
    let used = body.len() + trailer.len();
    let pad = match keep_len {
        Some(len) if used <= len => len - used,
        _ => PADDING.min(MAX_PACKET.checked_sub(used)?),
    };
    let mut out = Vec::with_capacity(used + pad);
    out.extend_from_slice(body.as_bytes());
    out.extend(padding(pad));
    out.extend_from_slice(trailer.as_bytes());
    (out.len() <= MAX_PACKET).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_and_new_document() {
        let marks = RawMarks {
            rating: Some("3".into()),
            label: Some("A & <B> \"C\"".into()),
        };
        let doc = new_document(&marks, "2026-12-01T10:00:00-07:00");
        assert_eq!(read_raw(&doc).unwrap(), marks);
        assert!(!doc.contains("xpacket"));
    }

    #[test]
    fn padding_has_exact_length() {
        for len in [0, 1, 99, 100, 101, 2048] {
            assert_eq!(padding(len).count(), len);
        }
        let packet = assemble("<a/>", PACKET_END, Some(500)).unwrap();
        assert_eq!(packet.len(), 500);
        assert!(assemble(&"x".repeat(MAX_PACKET), PACKET_END, None).is_none());
    }
}
