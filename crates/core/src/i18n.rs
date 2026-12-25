//! 后端文案的中英文支持。语言文件 `locales/{zh,en}.toml` 在编译时打包进程序。
//!
//! 用法：`t!("clear.refused.session_ended")`，带参数写作
//! `t!("import.detail_missing", file = rel)`，对应语言文件里的 `{file}` 占位符。
//! 键不存在时返回键名并记一条 WARN（不 panic、不静默丢字）。
//!
//! 约定：
//! - 第二轮起新增的用户可见文字（含运行日志）一律写进语言文件，中英两份都写；
//! - 程序判断错误种类只看稳定的 `code`（如 `clear.refused.session_ended`），不看文字；
//! - `scripts/i18n-lint.mjs` 保证硬编码的汉字字符串只减不增，并核对两份语言文件的键与占位符。

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

const ZH: &str = include_str!("../locales/zh.toml");
const EN: &str = include_str!("../locales/en.toml");

/// 支持的语言代码。
pub const LANGUAGES: [&str; 2] = ["zh", "en"];
/// 默认语言：英文（R17.1，不跟随系统语言）。
pub const DEFAULT_LANGUAGE: &str = "en";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh = 0,
    En = 1,
}

impl Lang {
    /// 不认识的语言代码按默认语言（英文）处理。
    pub fn parse(code: &str) -> Lang {
        Lang::from_code(code).unwrap_or(Lang::En)
    }

    /// 只认支持的语言代码；不支持的返回 `None`（切换语言时用来拒绝非法值）。
    pub fn from_code(code: &str) -> Option<Lang> {
        match code {
            "zh" => Some(Lang::Zh),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
    }
}

/// 进程内的当前语言：启动时是默认语言（英文），随后按配置设置。
static CURRENT: AtomicU8 = AtomicU8::new(Lang::En as u8);

/// 设置整个进程使用的语言（启动时按配置设置一次，设置里切换时再设）。
pub fn set_language(code: &str) {
    CURRENT.store(Lang::parse(code) as u8, Ordering::Relaxed);
    // 顺便装好平台层的翻译函数（装载语言文件时注册）。
    let _ = catalog(Lang::En);
}

pub fn language() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == Lang::Zh as u8 {
        Lang::Zh
    } else {
        Lang::En
    }
}

fn flatten(prefix: &str, table: &toml::Table, out: &mut HashMap<String, String>) {
    for (k, v) in table {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            toml::Value::Table(t) => flatten(&key, t, out),
            toml::Value::String(s) => {
                out.insert(key, s.clone());
            }
            _ => {}
        }
    }
}

/// 给平台层用的翻译函数（平台层不依赖 core，见 `cardcopy_platform::text`）。
fn platform_translator(key: &str, params: &[(&str, &str)]) -> String {
    let params: Vec<(&str, &dyn Display)> = params
        .iter()
        .map(|(name, value)| (*name, value as &dyn Display))
        .collect();
    tr(key, &params)
}

fn catalog(lang: Lang) -> &'static HashMap<String, String> {
    static CATALOGS: OnceLock<[HashMap<String, String>; 2]> = OnceLock::new();
    let all = CATALOGS.get_or_init(|| {
        cardcopy_platform::text::set_translator(platform_translator);
        [ZH, EN].map(|text| {
            // 语言文件编译进程序，格式错误由单元测试拦住。
            let table: toml::Table = toml::from_str(text).expect("locale file is valid TOML");
            let mut out = HashMap::new();
            flatten("", &table, &mut out);
            out
        })
    });
    &all[lang as usize]
}

/// 把 `{name}` 换成参数值。只扫描模板一遍：参数值（如文件路径）里的花括号不会被再次替换。
fn fill(template: &str, params: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let hit = after.find('}').and_then(|end| {
            params
                .iter()
                .find(|(name, _)| *name == &after[..end])
                .map(|(_, value)| (end, value))
        });
        match hit {
            Some((end, value)) => {
                out.push_str(&value.to_string());
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 指定语言翻译（测试用；程序里一般用 [`t!`](crate::t)）。
pub fn tr_in(lang: Lang, key: &str, params: &[(&str, &dyn Display)]) -> String {
    match catalog(lang).get(key) {
        Some(template) => fill(template, params),
        None => {
            // 每个缺失的键只记一次，避免刷屏。
            static REPORTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
            let first = REPORTED
                .get_or_init(Default::default)
                .lock()
                .map(|mut set| set.insert(key.to_string()))
                .unwrap_or(false);
            if first {
                tracing::warn!("missing i18n key: {key} ({})", lang.code());
            }
            key.to_string()
        }
    }
}

/// 用当前语言翻译。
pub fn tr(key: &str, params: &[(&str, &dyn Display)]) -> String {
    tr_in(language(), key, params)
}

/// 取当前语言的文案：`t!("键")` 或 `t!("键", name = value)`。
#[macro_export]
macro_rules! t {
    ($key:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::tr(
            $key,
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*],
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        s.split('{')
            .skip(1)
            .filter_map(|p| p.split_once('}').map(|(name, _)| name.to_string()))
            .collect()
    }

    fn has_han(s: &str) -> bool {
        // CJK 统一表意文字及扩展 A、兼容表意文字。
        s.chars().any(|c| {
            matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FFFF)
        })
    }

    /// P12 验收「词条完整」：`cargo test -p cardcopy-core i18n_catalog`。
    #[test]
    fn i18n_catalog_same_keys_placeholders_and_english_has_no_han() {
        let (zh, en) = (catalog(Lang::Zh), catalog(Lang::En));
        let keys = |m: &HashMap<String, String>| m.keys().cloned().collect::<BTreeSet<_>>();
        assert!(!zh.is_empty());
        assert_eq!(keys(zh), keys(en));
        for (k, v) in zh {
            assert_eq!(placeholders(v), placeholders(&en[k]), "{k}");
        }
        for (k, v) in en {
            assert!(!has_han(v), "en 词条 {k} 里有汉字：{v}");
        }
    }

    #[test]
    fn i18n_catalog_language_codes() {
        assert_eq!(DEFAULT_LANGUAGE, "en");
        assert_eq!(Lang::parse("fr"), Lang::En);
        assert_eq!(Lang::from_code("zh"), Some(Lang::Zh));
        assert_eq!(Lang::from_code("en"), Some(Lang::En));
        assert_eq!(Lang::from_code("fr"), None);
    }

    #[test]
    fn fills_parameters_once_and_missing_key_returns_key() {
        let file = "{count}.JPG";
        let count = 3;
        assert_eq!(
            fill(
                "{file} x{count} {unknown}",
                &[("file", &file), ("count", &count)]
            ),
            "{count}.JPG x3 {unknown}"
        );
        assert_eq!(tr_in(Lang::En, "no.such.key", &[]), "no.such.key");
    }

    #[test]
    fn macro_translates_in_both_languages() {
        let key = "import.detail_missing";
        let file = "a.jpg";
        for lang in [Lang::Zh, Lang::En] {
            let s = tr_in(lang, key, &[("file", &file)]);
            assert!(s.contains("a.jpg") && s != key, "{s}");
        }
        assert!(crate::t!(key, file = "b.jpg").contains("b.jpg"));
    }
}
