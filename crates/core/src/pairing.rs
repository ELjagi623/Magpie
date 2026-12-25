//! RAW + JPEG 配对（第二轮 P10，R13.4、R13.9；删除时的「连带删除配对文件」R14.4 共用）。
//!
//! # 不变量
//!
//! - **不只看文件名**（编号会重复，R5）。配对要求：同一个文件夹、主文件名相同（不分
//!   大小写）、这个主文件名下**恰好一个** RAW 和一个 JPEG；两者都有拍摄时间时相差不超过
//!   1 秒（两边都记了亚秒时按亚秒比，否则按整秒比）；相机厂商、型号、机身序列号两边都有
//!   时不能不同。
//! - 拿不准就不配对：任何一边还没读过拍摄信息、读不了、是空文件，一律不配对并给原因。
//!   某一项信息只是没记录，不算矛盾。

use std::collections::HashMap;

use chrono::Timelike;

use crate::browse::{Entry, MediaSummary, problem};
use crate::media::MediaKind;

/// 没配上对的原因代码（同时是语言文件里的键）。
pub mod reason {
    pub const NO_PARTNER: &str = "pair.none.no_partner";
    pub const MULTIPLE: &str = "pair.none.multiple";
    pub const TIME: &str = "pair.none.time";
    pub const CAMERA: &str = "pair.none.camera";
    /// 有一边读不了。
    pub const UNREADABLE: &str = "pair.none.unreadable";
    /// 有一边的拍摄信息还没读出来。
    pub const NOT_READY: &str = "pair.none.not_ready";
}

/// 判断配对要看的内容。
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    /// 相对某个共同上级的路径，`/` 分隔。
    pub rel: &'a str,
    pub kind: MediaKind,
    pub size: u64,
    pub info: Option<&'a MediaSummary>,
    pub problem: Option<&'a str>,
}

impl<'a> From<&'a Entry> for Candidate<'a> {
    fn from(e: &'a Entry) -> Self {
        Candidate {
            rel: &e.rel,
            kind: e.kind,
            size: e.size,
            info: e.info.as_ref(),
            problem: e.problem.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// 配对的那个文件在输入里的位置。
    With(usize),
    Unpaired(&'static str),
}

/// 一个文件属于哪一组：`(文件夹, 主文件名)`，都转成小写。
pub fn group_key(rel: &str) -> (String, String) {
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    (dir.to_lowercase(), stem.to_lowercase())
}

fn usable(c: &Candidate<'_>) -> std::result::Result<(), &'static str> {
    let bad = c
        .problem
        .is_some_and(|p| [problem::EMPTY, problem::BAD_HEADER, problem::UNREADABLE].contains(&p));
    if c.size == 0 || bad {
        return Err(reason::UNREADABLE);
    }
    if c.info.is_none() {
        return Err(reason::NOT_READY);
    }
    Ok(())
}

fn differs(a: &Option<String>, b: &Option<String>) -> bool {
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
    };
    matches!((clean(a), clean(b)), (Some(a), Some(b)) if a != b)
}

fn times_agree(a: &MediaSummary, b: &MediaSummary) -> bool {
    let (Some(x), Some(y)) = (a.capture_time(), b.capture_time()) else {
        return true;
    };
    let (mut tx, mut ty) = (x.naive, y.naive);
    // 两边都记了时区时按同一个时刻比。
    if let (Some(ox), Some(oy)) = (x.offset, y.offset) {
        tx -= chrono::Duration::seconds(i64::from(ox.local_minus_utc()));
        ty -= chrono::Duration::seconds(i64::from(oy.local_minus_utc()));
    }
    // 只有一边记了亚秒时，都去掉亚秒再比。
    if x.naive.nanosecond() == 0 || y.naive.nanosecond() == 0 {
        tx = tx.with_nanosecond(0).unwrap_or(tx);
        ty = ty.with_nanosecond(0).unwrap_or(ty);
    }
    (tx - ty).abs() <= chrono::Duration::seconds(1)
}

/// 一个 JPEG 和一个同名 RAW 是不是同一次拍摄。
pub fn same_shot(a: &Candidate<'_>, b: &Candidate<'_>) -> std::result::Result<(), &'static str> {
    usable(a)?;
    usable(b)?;
    let (Some(x), Some(y)) = (a.info, b.info) else {
        return Err(reason::NOT_READY);
    };
    if differs(&x.make, &y.make) || differs(&x.model, &y.model) || differs(&x.serial, &y.serial) {
        return Err(reason::CAMERA);
    }
    if !times_agree(x, y) {
        return Err(reason::TIME);
    }
    Ok(())
}

/// 给一批文件配对。结果和输入一一对应；不是 JPEG / RAW 的为 `None`。同一个文件夹里的
/// 文件必须都在输入里，否则「恰好一个」判断不了。
pub fn pair(files: &[Candidate<'_>]) -> Vec<Option<Pairing>> {
    let mut groups: HashMap<(String, String), (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        match f.kind {
            MediaKind::Raw => groups.entry(group_key(f.rel)).or_default().0.push(i),
            MediaKind::Jpeg => groups.entry(group_key(f.rel)).or_default().1.push(i),
            _ => {}
        }
    }
    let mut out = vec![None; files.len()];
    for (raws, jpegs) in groups.values() {
        let all = || raws.iter().chain(jpegs).copied();
        let result = match (raws.as_slice(), jpegs.as_slice()) {
            ([], _) | (_, []) => Err(reason::NO_PARTNER),
            ([raw], [jpeg]) => same_shot(&files[*jpeg], &files[*raw]).map(|()| (*raw, *jpeg)),
            _ => Err(reason::MULTIPLE),
        };
        match result {
            Ok((raw, jpeg)) => {
                out[raw] = Some(Pairing::With(jpeg));
                out[jpeg] = Some(Pairing::With(raw));
            }
            Err(why) => {
                for i in all() {
                    out[i] = Some(Pairing::Unpaired(why));
                }
            }
        }
    }
    out
}

/// 打开着的文件夹里互相配对的文件：`相对路径 → 配对文件的相对路径`（两个方向都有）。
pub fn pair_map(entries: &[Entry]) -> std::collections::BTreeMap<String, String> {
    let candidates: Vec<Candidate<'_>> = entries.iter().map(Candidate::from).collect();
    pair(&candidates)
        .into_iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Some(Pairing::With(j)) => Some((entries[i].rel.clone(), entries[j].rel.clone())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(time: &str) -> MediaSummary {
        MediaSummary {
            capture: Some(time.into()),
            model: Some("X-Pro3".into()),
            ..Default::default()
        }
    }

    fn agree(a: &str, b: &str) -> bool {
        times_agree(&summary(a), &summary(b))
    }

    #[test]
    fn one_second_window_uses_subseconds_only_when_both_have_them() {
        assert!(agree("2026-01-01T10:00:00.10", "2026-01-01T10:00:01.10"));
        assert!(!agree("2026-01-01T10:00:00.10", "2026-01-01T10:00:01.11"));
        // 只有一边有亚秒：按整秒比。
        assert!(agree("2026-01-01T10:00:00.99", "2026-01-01T10:00:01"));
        assert!(!agree("2026-01-01T10:00:00.99", "2026-01-01T10:00:02"));
        assert!(!agree("2026-01-01T10:00:00", "2026-01-02T10:00:00"));
    }
}
