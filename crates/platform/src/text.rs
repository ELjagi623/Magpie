//! 平台层给用户看的文字（错误说明）。
//!
//! 本 crate 不依赖 core，没法直接用语言文件。做法：错误里带一个 [`Message`]（语言文件里的
//! 键 + 参数 + 英文兜底文字），**显示时**再翻译——core 的 i18n 第一次使用时用
//! [`set_translator`] 注册翻译函数（见 `cardcopy_core::i18n`），所以切换界面语言后，之后
//! 显示的错误也用新语言。没注册翻译函数时（只用本 crate 的测试）显示英文兜底文字。
//!
//! 键都在 core 的 `locales/{zh,en}.toml` 的 `[platform]` 表里。

use std::fmt::{self, Display};
use std::io;
use std::sync::OnceLock;

/// 翻译函数：键 + 参数（名, 值）→ 当前语言的文字。
pub type Translator = fn(key: &str, params: &[(&str, &str)]) -> String;

static TRANSLATOR: OnceLock<Translator> = OnceLock::new();

/// 注册翻译函数（只有第一次有效）。
pub fn set_translator(f: Translator) {
    let _ = TRANSLATOR.set(f);
}

/// 一条可翻译的说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    key: &'static str,
    fallback: &'static str,
    params: Vec<(&'static str, String)>,
}

impl Message {
    /// `fallback` 是英文兜底文字，占位符和语言文件里的一样（`{name}`）。
    pub fn new(key: &'static str, fallback: &'static str) -> Self {
        Message {
            key,
            fallback,
            params: Vec::new(),
        }
    }

    pub fn with(mut self, name: &'static str, value: impl Display) -> Self {
        self.params.push((name, value.to_string()));
        self
    }

    /// 语言文件里的键（也是稳定的错误代码）。
    pub fn key(&self) -> &'static str {
        self.key
    }

    /// 包成 `io::Error`；显示这个错误时才翻译。
    pub fn into_io(self, kind: io::ErrorKind) -> io::Error {
        io::Error::new(kind, self)
    }
}

impl Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let params: Vec<(&str, &str)> = self.params.iter().map(|(k, v)| (*k, v.as_str())).collect();
        match TRANSLATOR.get() {
            Some(tr) => f.write_str(&tr(self.key, &params)),
            None => {
                let mut text = self.fallback.to_string();
                for (name, value) in &params {
                    text = text.replace(&format!("{{{name}}}"), value);
                }
                f.write_str(&text)
            }
        }
    }
}

impl std::error::Error for Message {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_fills_parameters() {
        let m = Message::new(
            "platform.unsupported_fs",
            "Formatting as {fs} isn't supported",
        )
        .with("fs", "HFS");
        // 本 crate 的测试不注册翻译函数。
        assert_eq!(m.to_string(), "Formatting as HFS isn't supported");
        let e = m.clone().into_io(io::ErrorKind::InvalidInput);
        assert_eq!(e.to_string(), m.to_string());
        assert_eq!(m.key(), "platform.unsupported_fs");
    }
}
