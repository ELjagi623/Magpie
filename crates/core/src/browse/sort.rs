//! 选片列表的排序（第二轮 P8，R10.5、R5.5）。
//!
//! 界面在前端内存里排序（切换要即时），实现在 `app/ui/sort.js`；本模块是同一套规则的
//! 参照实现。`tests/cull_sort.rs` 用真实素材核对本模块符合需求，并把结果写出来，
//! `app/ui-test/unit/sort.test.mjs` 核对前端排出的顺序与之完全一致。**改规则要两边一起改。**
//!
//! # 规则
//!
//! - 拍摄时间用换算到显示时区、加过按相机校正后的时刻。还没读到拍摄信息的文件先按修改
//!   时间排（相机原片两者很接近，读完后移动得少）；读过但没有拍摄时间的排在最后，不分
//!   升降序。
//! - 次序键是文件名（按「自然顺序」：`IMG_2` 在 `IMG_10` 前面，不分大小写），再是路径，
//!   所以结果是确定的。降序把整个顺序反过来（没有时间的仍在最后）。

use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Capture,
    Name,
    Modified,
    Size,
    Type,
    Rating,
}

impl SortKey {
    pub const ALL: [SortKey; 6] = [
        SortKey::Capture,
        SortKey::Name,
        SortKey::Modified,
        SortKey::Size,
        SortKey::Type,
        SortKey::Rating,
    ];

    /// 界面和界面状态记忆里用的名字。
    pub fn as_str(self) -> &'static str {
        match self {
            SortKey::Capture => "capture",
            SortKey::Name => "name",
            SortKey::Modified => "mtime",
            SortKey::Size => "size",
            SortKey::Type => "type",
            SortKey::Rating => "rating",
        }
    }

    pub fn parse(text: &str) -> Option<SortKey> {
        SortKey::ALL.into_iter().find(|k| k.as_str() == text)
    }
}

/// 排序要看的几项。
#[derive(Debug, Clone, Copy)]
pub struct SortItem<'a> {
    pub name: &'a str,
    /// 相对打开的文件夹。
    pub path: &'a str,
    pub taken_ms: Option<i64>,
    /// 拍摄信息读过了。
    pub info_ready: bool,
    pub mtime_ms: i64,
    pub size: u64,
    /// 拒绝 -1，未打星 0，其余是星数。
    pub rating: i8,
}

impl SortItem<'_> {
    fn time(&self) -> Option<i64> {
        self.taken_ms
            .or_else(|| (!self.info_ready).then_some(self.mtime_ms))
    }

    fn extension(&self) -> String {
        self.name
            .rsplit_once('.')
            .map_or(String::new(), |(_, e)| e.to_lowercase())
    }
}

/// 自然顺序：连续的数字按数值比，其余逐字符比（不分大小写）；都一样时按原文比。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let x: Vec<char> = a.to_lowercase().chars().collect();
    let y: Vec<char> = b.to_lowercase().chars().collect();
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            let run = |s: &[char], from: usize| {
                let end = s[from..]
                    .iter()
                    .position(|c| !c.is_ascii_digit())
                    .map_or(s.len(), |n| from + n);
                let start = s[from..end]
                    .iter()
                    .position(|&c| c != '0')
                    .map_or(end, |n| from + n);
                (start, end)
            };
            let ((s1, e1), (s2, e2)) = (run(&x, i), run(&y, j));
            let order = (e1 - s1)
                .cmp(&(e2 - s2))
                .then_with(|| x[s1..e1].cmp(&y[s2..e2]));
            if order != Ordering::Equal {
                return order;
            }
            (i, j) = (e1, e2);
        } else {
            let order = x[i].cmp(&y[j]);
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    (x.len() - i).cmp(&(y.len() - j)).then_with(|| a.cmp(b))
}

pub fn compare(a: &SortItem<'_>, b: &SortItem<'_>, key: SortKey, descending: bool) -> Ordering {
    let primary = match key {
        SortKey::Capture => match (a.time(), b.time()) {
            (Some(x), Some(y)) => x.cmp(&y),
            // 没有时间的总在后面：在反转方向之前就定下来。
            (Some(_), None) => return Ordering::Less,
            (None, Some(_)) => return Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        SortKey::Name => Ordering::Equal,
        SortKey::Modified => a.mtime_ms.cmp(&b.mtime_ms),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Type => a.extension().cmp(&b.extension()),
        SortKey::Rating => a.rating.cmp(&b.rating),
    };
    let order = primary
        .then_with(|| natural_cmp(a.name, b.name))
        .then_with(|| natural_cmp(a.path, b.path));
    if descending { order.reverse() } else { order }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = vec![
            "IMG_10.jpg",
            "img_2.jpg",
            "IMG_2.raf",
            "IMG_02.jpg",
            "a.jpg",
            "B.jpg",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            [
                "a.jpg",
                "B.jpg",
                "IMG_02.jpg",
                "img_2.jpg",
                "IMG_2.raf",
                "IMG_10.jpg"
            ]
        );
    }

    fn item<'a>(name: &'a str, taken: Option<i64>, ready: bool, mtime: i64) -> SortItem<'a> {
        SortItem {
            name,
            path: name,
            taken_ms: taken,
            info_ready: ready,
            mtime_ms: mtime,
            size: 0,
            rating: 0,
        }
    }

    #[test]
    fn missing_times_stay_last_and_unread_use_mtime() {
        let items = [
            item("c", Some(30), true, 0),
            item("none", None, true, 1),
            item("unread", None, false, 20),
            item("a", Some(10), true, 0),
            // 时间相同按文件名。
            item("b", Some(10), true, 0),
        ];
        for (desc, expected) in [
            (false, ["a", "b", "unread", "c", "none"]),
            (true, ["c", "unread", "b", "a", "none"]),
        ] {
            let mut list = items.to_vec();
            list.sort_by(|a, b| compare(a, b, SortKey::Capture, desc));
            assert_eq!(list.iter().map(|i| i.name).collect::<Vec<_>>(), expected);
        }
    }
}
