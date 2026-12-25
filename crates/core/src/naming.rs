//! 项目文件夹命名：`{年}.{月}.{日} - {项目名}`，月和日不补零。

use chrono::{Datelike, NaiveDate};

use crate::{CoreError, Result};

/// 过滤后项目名的最大字符数（Windows 单级文件名上限 255，留出日期前缀余量）。
pub const MAX_PROJECT_NAME_CHARS: usize = 200;

/// Windows 文件名中不允许的字符。
const ILLEGAL: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// 过滤项目名：去掉非法字符和控制字符，去掉首尾空白与结尾的点。
/// 过滤后为空或过长时返回错误。
pub fn sanitize_project_name(raw: &str) -> Result<String> {
    let filtered: String = raw
        .chars()
        .filter(|c| !ILLEGAL.contains(c) && !c.is_control())
        .collect();
    let trimmed = filtered
        .trim_start()
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return Err(CoreError::InvalidName(crate::t!(
            "naming.empty_after_filter",
            name = raw
        )));
    }
    if trimmed.chars().count() > MAX_PROJECT_NAME_CHARS {
        return Err(CoreError::InvalidName(crate::t!(
            "naming.too_long",
            max = MAX_PROJECT_NAME_CHARS
        )));
    }
    Ok(trimmed.to_string())
}

/// 生成项目文件夹名，如 `2026.10.1 - Dt.Walk`。
pub fn folder_name(date: NaiveDate, project: &str) -> Result<String> {
    let name = sanitize_project_name(project)?;
    Ok(format!(
        "{}.{}.{} - {}",
        date.year(),
        date.month(),
        date.day(),
        name
    ))
}

/// 今天（本地时区），项目日期的默认值。
pub fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// 解析用户输入的日期，接受 `2026-10-1`、`2026.10.1`、`2026/10/01`。
pub fn parse_date(s: &str) -> Result<NaiveDate> {
    let parts: Vec<&str> = s.trim().split(['-', '.', '/']).collect();
    let bad = || CoreError::InvalidName(crate::t!("naming.bad_date", date = s));
    if parts.len() != 3 {
        return Err(bad());
    }
    let nums: Vec<u32> = parts
        .iter()
        .map(|p| p.parse::<u32>().map_err(|_| bad()))
        .collect::<Result<_>>()?;
    NaiveDate::from_ymd_opt(nums[0] as i32, nums[1], nums[2]).ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn no_zero_padding() {
        assert_eq!(
            folder_name(d(2026, 10, 1), "Dt.Walk").unwrap(),
            "2026.10.1 - Dt.Walk"
        );
        assert_eq!(
            folder_name(d(2026, 1, 9), "婚礼").unwrap(),
            "2026.1.9 - 婚礼"
        );
        assert_eq!(folder_name(d(2026, 12, 31), "x").unwrap(), "2026.12.31 - x");
    }

    #[test]
    fn strips_illegal_chars_and_trailing_dots() {
        assert_eq!(
            sanitize_project_name(r#"a\b/c:d*e?f"g<h>i|j"#).unwrap(),
            "abcdefghij"
        );
        assert_eq!(sanitize_project_name("  Trip...  ").unwrap(), "Trip");
        assert_eq!(sanitize_project_name("Trip. . .").unwrap(), "Trip");
        assert_eq!(sanitize_project_name("a\tb\u{0}c\nd").unwrap(), "abcd");
        assert_eq!(sanitize_project_name("Dt.Walk").unwrap(), "Dt.Walk");
        assert_eq!(sanitize_project_name("Mid dle").unwrap(), "Mid dle");
    }

    #[test]
    fn empty_after_filter_is_rejected() {
        for raw in ["", "   ", "...", "\\/:*?", " . . "] {
            assert!(sanitize_project_name(raw).is_err(), "{raw:?}");
        }
    }

    #[test]
    fn too_long_is_rejected() {
        assert!(sanitize_project_name(&"a".repeat(MAX_PROJECT_NAME_CHARS)).is_ok());
        assert!(sanitize_project_name(&"a".repeat(MAX_PROJECT_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn parses_dates() {
        assert_eq!(parse_date("2026-10-1").unwrap(), d(2026, 10, 1));
        assert_eq!(parse_date("2026.10.01").unwrap(), d(2026, 10, 1));
        assert_eq!(parse_date("2026/1/9").unwrap(), d(2026, 1, 9));
        assert!(parse_date("2026-13-1").is_err());
        assert!(parse_date("2026-2-30").is_err());
        assert!(parse_date("today").is_err());
    }
}
