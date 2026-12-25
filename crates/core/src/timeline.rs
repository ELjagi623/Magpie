//! 时间换算：把相机记录的拍摄时间放到「显示时区」里，用于分组、排序和默认日期。
//!
//! # 规则
//!
//! - 记录了时区偏移（含视频的 UTC）→ 换算到显示时区。
//! - 没记录偏移（如尼康 D7200）→ 视为相机时钟本来就是显示时区的当地时间。
//! - 按相机的整体校正（分钟）在换算之后加上去。校正只影响分组、排序和默认日期，
//!   **不改动任何文件**。
//!
//! 显示时区默认是电脑当前时区（每个时刻按各自的夏令时规则换算），也可以固定为某个
//! UTC 偏移。偏移一律向系统取实际值，不从时区名称推断。

use chrono::{FixedOffset, Local, NaiveDateTime, Offset, TimeDelta, TimeZone, Utc};

use crate::media::{CameraTags, CaptureTime, parse_offset};
use crate::{CoreError, Result};

/// 按相机校正的上限（分钟）：约 100 年，足够纠正设错年份的相机。
pub const MAX_CORRECTION_MINUTES: i64 = 100 * 366 * 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisplayTz {
    /// 电脑当前时区。
    #[default]
    System,
    Fixed(FixedOffset),
}

impl DisplayTz {
    /// 解析设置值：`None` 或空串表示跟随电脑，否则是 `+08:00` 这样的偏移。
    pub fn parse(setting: Option<&str>) -> Result<DisplayTz> {
        match setting.map(str::trim) {
            None | Some("") => Ok(DisplayTz::System),
            Some(s) => parse_offset(s)
                .map(DisplayTz::Fixed)
                .ok_or_else(|| CoreError::InvalidConfig(crate::t!("timezone.invalid", value = s))),
        }
    }

    /// 写进配置的值。
    pub fn setting(&self) -> Option<String> {
        match self {
            DisplayTz::System => None,
            DisplayTz::Fixed(o) => Some(format_offset(*o)),
        }
    }

    /// 某个 UTC 时刻在显示时区里的偏移。
    pub fn offset_at(&self, utc: NaiveDateTime) -> FixedOffset {
        match self {
            DisplayTz::System => Local.offset_from_utc_datetime(&utc).fix(),
            DisplayTz::Fixed(o) => *o,
        }
    }

    /// 当前时刻的偏移（界面上显示用）。
    pub fn current_offset(&self) -> FixedOffset {
        self.offset_at(Utc::now().naive_utc())
    }

    pub(crate) fn to_local(self, utc: NaiveDateTime) -> Option<NaiveDateTime> {
        shift(utc, i64::from(self.offset_at(utc).local_minus_utc()))
    }

    fn to_utc(self, local: NaiveDateTime) -> Option<NaiveDateTime> {
        let offset = match self {
            DisplayTz::Fixed(o) => o,
            DisplayTz::System => match Local.offset_from_local_datetime(&local).earliest() {
                Some(o) => o.fix(),
                // 夏令时跳过的那一小时：按跳过之前的偏移算。
                None => self.offset_at(shift(local, -86_400)?),
            },
        };
        shift(local, -i64::from(offset.local_minus_utc()))
    }
}

fn shift(t: NaiveDateTime, seconds: i64) -> Option<NaiveDateTime> {
    t.checked_add_signed(TimeDelta::try_seconds(seconds)?)
}

/// `+08:00`、`-06:00`。
pub fn format_offset(offset: FixedOffset) -> String {
    let s = offset.local_minus_utc();
    let sign = if s < 0 { '-' } else { '+' };
    let s = s.abs();
    format!("{sign}{:02}:{:02}", s / 3600, (s % 3600) / 60)
}

/// 换算好的拍摄时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Placed {
    /// UTC 时刻，排序和算间隔用。
    pub instant: NaiveDateTime,
    /// 显示时区里的钟面时间，按天分组和显示用。
    pub local: NaiveDateTime,
}

/// 把一个拍摄时间放到显示时区里，并加上按相机的校正。超出可表示范围返回 `None`。
pub fn place(capture: &CaptureTime, tz: DisplayTz, correction_minutes: i64) -> Option<Placed> {
    let correction = correction_minutes
        .clamp(-MAX_CORRECTION_MINUTES, MAX_CORRECTION_MINUTES)
        .saturating_mul(60);
    match capture.offset {
        Some(offset) => {
            let utc = shift(capture.naive, -i64::from(offset.local_minus_utc()))?;
            Some(Placed {
                instant: shift(utc, correction)?,
                local: shift(tz.to_local(utc)?, correction)?,
            })
        }
        None => {
            let local = shift(capture.naive, correction)?;
            Some(Placed {
                instant: tz.to_utc(local)?,
                local,
            })
        }
    }
}

/// 区分相机用的键：厂商、型号、机身序列号。三者都没有返回 `None`。
pub fn camera_key(tags: &CameraTags) -> Option<String> {
    let part = |s: &Option<String>| s.clone().unwrap_or_default().replace('|', " ");
    (tags.make.is_some() || tags.model.is_some()).then(|| {
        format!(
            "{}|{}|{}",
            part(&tags.make),
            part(&tags.model),
            part(&tags.serial)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::TimeSource;
    use chrono::NaiveDate;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    fn capture(s: &str, offset: Option<&str>) -> CaptureTime {
        CaptureTime {
            naive: at(s),
            offset: offset.and_then(parse_offset),
            subsec: None,
            source: TimeSource::ExifOriginal,
        }
    }

    #[test]
    fn offset_times_are_converted_and_naive_times_are_local() {
        let tz = DisplayTz::parse(Some("-06:00")).unwrap();
        let fuji = place(&capture("2026-11-28 08:25", Some("+08:00")), tz, 0).unwrap();
        assert_eq!(fuji.local, at("2026-11-27 18:25"));
        assert_eq!(fuji.instant, at("2026-11-28 00:25"));
        let nikon = place(&capture("2026-11-27 14:30", None), tz, 0).unwrap();
        assert_eq!(nikon.local, at("2026-11-27 14:30"));
        assert_eq!(nikon.instant, at("2026-11-27 20:30"));
        assert!(nikon < fuji);
        let corrected = place(&capture("2026-11-27 23:30", None), tz, 60).unwrap();
        assert_eq!(
            corrected.local.date(),
            NaiveDate::from_ymd_opt(2026, 11, 28).unwrap()
        );
    }

    #[test]
    fn settings_round_trip_and_extremes_do_not_panic() {
        assert_eq!(DisplayTz::parse(None).unwrap(), DisplayTz::System);
        assert_eq!(DisplayTz::parse(Some(" ")).unwrap().setting(), None);
        assert_eq!(
            DisplayTz::parse(Some("+05:30")).unwrap().setting().unwrap(),
            "+05:30"
        );
        assert!(DisplayTz::parse(Some("CST")).is_err());
        let far = capture("2026-01-01 00:00", None);
        assert!(place(&far, DisplayTz::System, i64::MAX).is_some());
        assert!(place(&far, DisplayTz::System, i64::MIN).is_some());
    }
}
