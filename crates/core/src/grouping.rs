//! 按拍摄时间把一张卡分成多个项目文件夹（第二轮 R2）。纯逻辑，不写任何文件。
//!
//! # 不变量
//!
//! - **拍摄组**（[`Shot`]）= 卡上同一目录里主文件名相同的全部文件（RAW、JPG、XMP……，
//!   与重名后缀用同一个 [`ShotKey`]）。分组的任何操作都以整个拍摄组为单位（R2.6）。
//! - 每个拍摄组恰好有一个去处（[`Slot`]）：某个分组、「本次不拷」，或还没分配（只有
//!   读不到拍摄时间的拍摄组会这样）。因此卡上每个文件恰好属于一处，总数守恒（R2.7）。
//! - 建议只是建议：开始拷贝前必须通过 [`Grouping::validate`]，并核对卡上内容与分析时
//!   一致（[`Grouping::matches_card`]）。
//! - 不参与本次拷贝的文件（「不认识的文件本次不拷」、「只拷新素材」时范围外的）仍在分组
//!   结构里，但汇总、默认日期、间隔提示、校验和目标文件夹只看要拷的文件（调用方用
//!   `ignore` 指出），没有要拷文件的分组不出现。
//! - 时间设置（显示时区、按相机校正）变了就按新时间重新建议。已经起好的名称跟着照片走；
//!   「本次不拷」只有在新分组里的照片原来**全部**是不拷的时才保留（宁可多拷）。

mod analyze;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use chrono::{NaiveDate, NaiveDateTime};

use crate::media::{MediaKind, ThumbRef};
use crate::plan::{Assign, ShotKey};
use crate::scan::SourceFile;
use crate::target::{TargetPlan, plan_target};
use crate::timeline::{DisplayTz, Placed, camera_key, place};
use crate::{CoreError, Result, naming};

pub use analyze::{AnalyzedFile, analyze_files};

/// 同一天内相邻两次拍摄隔这么久，就提示可能是不同项目（分钟）。
pub const GAP_MINUTES: i64 = 180;
/// 没有识别出相机的文件归到这个键下。它的校正只在本次有效，不写进配置。
pub const UNKNOWN_CAMERA: &str = "unknown";

/// 时间设置。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimeSettings {
    pub tz: DisplayTz,
    /// 相机键 → 校正分钟数。
    pub corrections: HashMap<String, i64>,
}

/// 卡上出现过的一台相机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    pub key: String,
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    /// 给用户看的名称；识别不出时为空。
    pub label: String,
}

/// 一台相机的拍摄时间概况（让用户发现时间异常）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraRange {
    pub camera: usize,
    pub files: usize,
    /// 换算并校正后的最早、最晚时间（显示时区）。
    pub first: Option<NaiveDateTime>,
    pub last: Option<NaiveDateTime>,
    /// 带时区信息 / 不带时区信息 / 读不到时间的文件数。
    pub with_offset: usize,
    pub without_offset: usize,
    pub without_time: usize,
    pub correction_minutes: i64,
}

/// 一套文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    pub key: ShotKey,
    /// [`Grouping::files`] 的下标，按相对路径排序。
    pub files: Vec<usize>,
    /// 成员中最早的可读时间；都读不到为 `None`。
    pub time: Option<Placed>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: u32,
    pub name: String,
    /// 用户指定的日期；`None` 时用组内最早拍摄日。
    pub date: Option<NaiveDate>,
    /// 整组本次不拷。
    pub skip: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Group(u32),
    /// 本次不拷。
    Skip,
    Unassigned,
}

/// 把拍摄组移到哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveTo {
    Group(u32),
    NewGroup,
    Skip,
    /// 只对读不到时间的拍摄组有效。
    Unassigned,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupOp {
    /// 合并成其中最早的一组。
    Merge {
        groups: Vec<u32>,
    },
    /// 从某个拍摄组开始（含它）拆成新的一组。
    Split {
        group: u32,
        shot: usize,
    },
    Rename {
        group: u32,
        name: String,
    },
    /// `None` 恢复为组内最早拍摄日。
    SetDate {
        group: u32,
        date: Option<NaiveDate>,
    },
    SetSkip {
        group: u32,
        skip: bool,
    },
    Move {
        shots: Vec<usize>,
        to: MoveTo,
    },
    /// 丢掉全部修改，按当前时间设置重新建议。
    Reset,
}

/// 一个时间间隔提示：在 `before_shot` 之前可以拆开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub before_shot: usize,
    pub minutes: i64,
}

/// 一个分组的汇总（文件数不含按「不认识的文件」策略跳过的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSummary {
    pub group: Group,
    /// 实际使用的日期。
    pub date: Option<NaiveDate>,
    pub start: Option<NaiveDateTime>,
    pub end: Option<NaiveDateTime>,
    pub cameras: Vec<usize>,
    pub shots: usize,
    pub files: usize,
    pub bytes: u64,
}

/// 卡上每个文件恰好计在一项里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Totals {
    pub card_files: usize,
    pub card_bytes: u64,
    /// 会拷贝的。
    pub copy_files: usize,
    pub copy_bytes: u64,
    /// 用户设为「本次不拷」（整组或单个拍摄组）。
    pub skipped_files: usize,
    /// 按「不认识的文件本次不拷」跳过。
    pub ignored_files: usize,
    /// 读不到时间、还没分配。
    pub unassigned_files: usize,
}

/// 不能开始拷贝的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub group: Option<u32>,
    /// 稳定代码（同时是语言文件里的键）。
    pub code: &'static str,
    pub message: String,
}

pub mod problem_code {
    pub const UNASSIGNED: &str = "grouping.problem.unassigned";
    pub const NAME_EMPTY: &str = "grouping.problem.name_empty";
    pub const NAME_INVALID: &str = "grouping.problem.name_invalid";
    pub const DATE_MISSING: &str = "grouping.problem.date_missing";
    pub const DUPLICATE_FOLDER: &str = "grouping.problem.duplicate_folder";
    pub const NOTHING_SELECTED: &str = "grouping.problem.nothing_selected";
    pub const COUNT_MISMATCH: &str = "grouping.problem.count_mismatch";
}

/// 要生成的一个目标文件夹。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPlan {
    pub group: u32,
    pub target: TargetPlan,
    /// 要拷进来的文件数与字节数。
    pub files: usize,
    pub bytes: u64,
}

/// 分组结果：目标文件夹和每个文件的去处。
#[derive(Debug, Clone)]
pub struct FolderLayout {
    pub folders: Vec<FolderPlan>,
    assign: HashMap<String, Assign>,
}

impl FolderLayout {
    /// 供 [`crate::plan::CardScan::into_plan`] 使用。分析时没见过的文件返回 `None`。
    pub fn assign(&self, rel: &str) -> Option<Assign> {
        self.assign.get(rel).copied()
    }
}

#[derive(Debug, Clone)]
pub struct Grouping {
    files: Vec<AnalyzedFile>,
    shots: Vec<Shot>,
    cameras: Vec<Camera>,
    /// 与 `files` 对应的相机下标。
    file_camera: Vec<usize>,
    settings: TimeSettings,
    groups: Vec<Group>,
    /// 与 `shots` 对应。
    slots: Vec<Slot>,
    next_id: u32,
}

fn bad_op(message: String) -> CoreError {
    CoreError::InvalidPlan(message)
}

fn build_shots(files: &[AnalyzedFile]) -> Vec<Shot> {
    let mut index: HashMap<ShotKey, usize> = HashMap::new();
    let mut shots: Vec<Shot> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let key = ShotKey::of(&f.rel);
        let at = *index.entry(key.clone()).or_insert_with(|| {
            shots.push(Shot {
                key,
                files: Vec::new(),
                time: None,
            });
            shots.len() - 1
        });
        shots[at].files.push(i);
    }
    shots
}

/// 找出相机。没带序列号的文件（例如视频）归到同厂商同型号里唯一的那台带序列号的相机。
fn build_cameras(files: &[AnalyzedFile]) -> (Vec<Camera>, Vec<usize>) {
    let mut serials: HashMap<(Option<String>, Option<String>), BTreeSet<String>> = HashMap::new();
    for f in files {
        let c = &f.info.camera;
        if let Some(serial) = &c.serial {
            serials
                .entry((c.make.clone(), c.model.clone()))
                .or_default()
                .insert(serial.clone());
        }
    }
    let mut found: BTreeMap<String, Camera> = BTreeMap::new();
    let mut keys = Vec::with_capacity(files.len());
    for f in files {
        let mut tags = f.info.camera.clone();
        if tags.serial.is_none()
            && let Some(set) = serials.get(&(tags.make.clone(), tags.model.clone()))
            && set.len() == 1
        {
            tags.serial = set.iter().next().cloned();
        }
        let key = camera_key(&tags).unwrap_or_else(|| UNKNOWN_CAMERA.to_string());
        found.entry(key.clone()).or_insert_with(|| {
            let make = tags.make.clone().unwrap_or_default();
            let model = tags.model.clone().unwrap_or_default();
            // 型号里已经带厂商名时（NIKON D7200）不重复写。
            let first_word = make.split_whitespace().next().unwrap_or("");
            let label = if !first_word.is_empty()
                && model.to_lowercase().starts_with(&first_word.to_lowercase())
            {
                model
            } else {
                format!("{make} {model}").trim().to_string()
            };
            Camera {
                key: key.clone(),
                make: tags.make.clone(),
                model: tags.model.clone(),
                serial: tags.serial.clone(),
                label,
            }
        });
        keys.push(key);
    }
    let mut cameras: Vec<Camera> = found.into_values().collect();
    // 同名的两台机器用序列号区分。
    let mut seen: HashMap<String, usize> = HashMap::new();
    for c in &cameras {
        *seen.entry(c.label.clone()).or_default() += 1;
    }
    for c in &mut cameras {
        if seen.get(&c.label).is_some_and(|n| *n > 1)
            && let Some(serial) = &c.serial
        {
            c.label = format!("{} ({serial})", c.label);
        }
    }
    let index: HashMap<&str, usize> = cameras
        .iter()
        .enumerate()
        .map(|(i, c)| (c.key.as_str(), i))
        .collect();
    let file_camera = keys.iter().map(|k| index[k.as_str()]).collect();
    (cameras, file_camera)
}

impl Grouping {
    /// 按分析结果建立分组，并给出默认建议（按显示时区的日期分）。
    pub fn new(mut files: Vec<AnalyzedFile>, settings: TimeSettings) -> Self {
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        let shots = build_shots(&files);
        let (cameras, file_camera) = build_cameras(&files);
        let mut out = Grouping {
            slots: vec![Slot::Unassigned; shots.len()],
            files,
            shots,
            cameras,
            file_camera,
            settings,
            groups: Vec::new(),
            next_id: 1,
        };
        out.place_shots();
        out.suggest();
        out
    }

    pub fn files(&self) -> &[AnalyzedFile] {
        &self.files
    }

    pub fn shots(&self) -> &[Shot] {
        &self.shots
    }

    pub fn cameras(&self) -> &[Camera] {
        &self.cameras
    }

    pub fn settings(&self) -> &TimeSettings {
        &self.settings
    }

    pub fn slot(&self, shot: usize) -> Slot {
        self.slots[shot]
    }

    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn camera_of(&self, file: usize) -> usize {
        self.file_camera[file]
    }

    fn correction(&self, file: usize) -> i64 {
        let key = &self.cameras[self.file_camera[file]].key;
        self.settings.corrections.get(key).copied().unwrap_or(0)
    }

    /// 某个文件换算并校正后的时间。
    pub fn file_time(&self, file: usize) -> Option<Placed> {
        let capture = self.files[file].info.capture.as_ref()?;
        place(capture, self.settings.tz, self.correction(file))
    }

    fn place_shots(&mut self) {
        let times: Vec<Option<Placed>> = self
            .shots
            .iter()
            .map(|s| s.files.iter().filter_map(|&f| self.file_time(f)).min())
            .collect();
        for (shot, time) in self.shots.iter_mut().zip(times) {
            shot.time = time;
        }
    }

    /// 按时间排序的键：读不到时间的排最后。
    fn order_key(&self, shot: usize) -> (bool, Option<Placed>, &str) {
        let s = &self.shots[shot];
        (s.time.is_none(), s.time, &self.files[s.files[0]].rel)
    }

    fn new_group(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.groups.push(Group {
            id,
            name: String::new(),
            date: None,
            skip: false,
        });
        id
    }

    /// 默认建议：有时间的拍摄组按显示时区的日期分组。
    fn suggest(&mut self) {
        self.groups.clear();
        let mut days: BTreeMap<NaiveDate, Vec<usize>> = BTreeMap::new();
        for (i, shot) in self.shots.iter().enumerate() {
            self.slots[i] = Slot::Unassigned;
            if let Some(t) = shot.time {
                days.entry(t.local.date()).or_default().push(i);
            }
        }
        for shots in days.into_values() {
            let id = self.new_group();
            for s in shots {
                self.slots[s] = Slot::Group(id);
            }
        }
    }

    /// 换时间设置：按新时间重新建议，见模块说明。
    pub fn set_settings(&mut self, settings: TimeSettings) {
        if settings == self.settings {
            return;
        }
        let old_groups = std::mem::take(&mut self.groups);
        let old_slots = self.slots.clone();
        let timed: Vec<bool> = self.shots.iter().map(|s| s.time.is_some()).collect();
        self.settings = settings;
        self.place_shots();
        self.suggest();

        // 旧分组 → 接收它最多拍摄组的新分组。
        let mut heirs: Vec<(usize, u32, u32)> = Vec::new(); // (重合数, 旧 id, 新 id)
        for old in &old_groups {
            let mut count: BTreeMap<u32, usize> = BTreeMap::new();
            for (i, slot) in old_slots.iter().enumerate() {
                if *slot == Slot::Group(old.id)
                    && let Slot::Group(new) = self.slots[i]
                {
                    *count.entry(new).or_default() += 1;
                }
            }
            if let Some((new, n)) = count.into_iter().max_by_key(|(id, n)| (*n, u32::MAX - id)) {
                heirs.push((n, old.id, new));
            }
        }
        heirs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut heir_of: HashMap<u32, u32> = HashMap::new();
        for (_, old_id, new_id) in heirs {
            heir_of.insert(old_id, new_id);
            let Some(old) = old_groups.iter().find(|g| g.id == old_id) else {
                continue;
            };
            if let Some(new) = self.groups.iter_mut().find(|g| g.id == new_id)
                && new.name.is_empty()
                && !old.name.is_empty()
            {
                new.name = old.name.clone();
                new.date = old.date;
            }
        }
        // 「本次不拷」：新组里的照片原来全都不拷，才保留。
        let was_skipped = |slot: Slot| match slot {
            Slot::Skip => true,
            Slot::Group(id) => old_groups.iter().any(|g| g.id == id && g.skip),
            Slot::Unassigned => false,
        };
        let skip_ids: Vec<u32> = self
            .groups
            .iter()
            .map(|g| g.id)
            .filter(|id| {
                let mut members = (0..self.slots.len())
                    .filter(|&i| self.slots[i] == Slot::Group(*id))
                    .peekable();
                members.peek().is_some() && members.all(|i| was_skipped(old_slots[i]))
            })
            .collect();
        for g in &mut self.groups {
            g.skip = skip_ids.contains(&g.id);
        }
        for (i, old) in old_slots.into_iter().enumerate() {
            match old {
                // 用户单独设为不拷的拍摄组保持不拷。
                Slot::Skip => self.slots[i] = Slot::Skip,
                // 读不到时间的拍摄组跟着原来那一组走。
                Slot::Group(id) if !timed[i] && self.shots[i].time.is_none() => {
                    self.slots[i] = heir_of
                        .get(&id)
                        .map_or(Slot::Unassigned, |&n| Slot::Group(n));
                }
                _ => {}
            }
        }
        self.drop_empty_groups();
    }

    fn drop_empty_groups(&mut self) {
        let used: HashSet<u32> = self
            .slots
            .iter()
            .filter_map(|s| match s {
                Slot::Group(id) => Some(*id),
                _ => None,
            })
            .collect();
        self.groups.retain(|g| used.contains(&g.id));
    }

    /// 分组里的拍摄组，按时间排序（读不到时间的排最后）。
    pub fn group_shots(&self, id: u32) -> Vec<usize> {
        self.shots_in(Slot::Group(id))
    }

    pub fn shots_in(&self, slot: Slot) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.shots.len())
            .filter(|&i| self.slots[i] == slot)
            .collect();
        out.sort_by(|&a, &b| self.order_key(a).cmp(&self.order_key(b)));
        out
    }

    /// 读不到拍摄时间的拍摄组（不论分到了哪里），按路径排序。
    pub fn untimed_shots(&self) -> Vec<usize> {
        (0..self.shots.len())
            .filter(|&i| self.shots[i].time.is_none())
            .collect()
    }

    /// 分组 id，按最早拍摄时间排序（没有时间的组按建立顺序排最后）。
    pub fn ordered_groups(&self) -> Vec<u32> {
        let mut first: Vec<(bool, Option<Placed>, u32)> = self
            .groups
            .iter()
            .map(|g| {
                let t = (0..self.shots.len())
                    .filter(|&i| self.slots[i] == Slot::Group(g.id))
                    .filter_map(|i| self.shots[i].time)
                    .min();
                (t.is_none(), t, g.id)
            })
            .collect();
        first.sort();
        first.into_iter().map(|(_, _, id)| id).collect()
    }

    /// 组内超过 [`GAP_MINUTES`] 的时间间隔。
    pub fn gaps(&self, id: u32) -> Vec<Gap> {
        self.gaps_among(&self.group_shots(id))
    }

    /// 按时间排好的一串拍摄组里超过 [`GAP_MINUTES`] 的间隔。
    pub fn gaps_among(&self, shots: &[usize]) -> Vec<Gap> {
        shots
            .windows(2)
            .filter_map(|w| {
                let a = self.shots[w[0]].time?;
                let b = self.shots[w[1]].time?;
                let minutes = (b.instant - a.instant).num_minutes();
                (minutes >= GAP_MINUTES).then_some(Gap {
                    before_shot: w[1],
                    minutes,
                })
            })
            .collect()
    }

    /// 与前一组（按时间）相隔不到 [`GAP_MINUTES`] 时返回分钟数：可能是跨午夜的同一场活动。
    pub fn near_previous(&self, id: u32) -> Option<i64> {
        self.near_previous_among(id, &|_| false)
    }

    /// 同 [`Grouping::near_previous`]，只看有要拷文件的分组和拍摄组。
    pub fn near_previous_among(
        &self,
        id: u32,
        ignore: &dyn Fn(&AnalyzedFile) -> bool,
    ) -> Option<i64> {
        let times = |g: u32| -> Vec<Placed> {
            self.visible_shots(g, ignore)
                .into_iter()
                .filter_map(|i| self.shots[i].time)
                .collect()
        };
        let order: Vec<u32> = self
            .ordered_groups()
            .into_iter()
            .filter(|&g| g == id || !self.visible_shots(g, ignore).is_empty())
            .collect();
        let at = order.iter().position(|&g| g == id)?;
        let previous = *order.get(at.checked_sub(1)?)?;
        let end = times(previous).into_iter().max()?;
        let start = times(id).into_iter().min()?;
        let minutes = (start.instant - end.instant).num_minutes();
        (0..GAP_MINUTES).contains(&minutes).then_some(minutes)
    }

    /// 分组里至少有一个要拷文件的拍摄组，按时间排序。
    pub fn visible_shots(&self, id: u32, ignore: &dyn Fn(&AnalyzedFile) -> bool) -> Vec<usize> {
        self.group_shots(id)
            .into_iter()
            .filter(|&s| self.shots[s].files.iter().any(|&f| !ignore(&self.files[f])))
            .collect()
    }

    /// 组内最早拍摄日。
    pub fn default_date(&self, id: u32) -> Option<NaiveDate> {
        self.group_shots(id)
            .iter()
            .filter_map(|&i| self.shots[i].time)
            .min()
            .map(|t| t.local.date())
    }

    pub fn effective_date(&self, id: u32) -> Option<NaiveDate> {
        self.group(id)?.date.or_else(|| self.default_date(id))
    }

    /// 主要拍摄日（文件最多的那天，并列取最早）和一共跨了几天。单文件夹模式的默认日期。
    pub fn main_day(&self) -> Option<(NaiveDate, usize)> {
        self.main_day_among(&|_| false)
    }

    /// 一套文件算哪一天拍的：拍摄时间（成员里最早的，按显示时区和相机校正换算，和分组、
    /// 默认日期用同一套）；整套都读不到时用最早的文件修改时间。
    pub fn shot_day(&self, shot: usize) -> NaiveDate {
        let shot = &self.shots[shot];
        if let Some(t) = shot.time {
            return t.local.date();
        }
        let modified = shot
            .files
            .iter()
            .map(|&f| self.files[f].modified)
            .min()
            .unwrap_or(std::time::UNIX_EPOCH);
        let utc = chrono::DateTime::<chrono::Utc>::from(modified).naive_utc();
        self.settings.tz.to_local(utc).unwrap_or(utc).date()
    }

    /// 同 [`Grouping::main_day`]，只数要拷的文件。
    pub fn main_day_among(
        &self,
        ignore: &dyn Fn(&AnalyzedFile) -> bool,
    ) -> Option<(NaiveDate, usize)> {
        let mut days: BTreeMap<NaiveDate, usize> = BTreeMap::new();
        for shot in &self.shots {
            let wanted = shot
                .files
                .iter()
                .filter(|&&f| !ignore(&self.files[f]))
                .count();
            if let Some(t) = shot.time
                && wanted > 0
            {
                *days.entry(t.local.date()).or_default() += wanted;
            }
        }
        let count = days.len();
        days.into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|(day, _)| (day, count))
    }

    /// 每台相机的时间范围。
    pub fn camera_ranges(&self) -> Vec<CameraRange> {
        let mut out: Vec<CameraRange> = self
            .cameras
            .iter()
            .enumerate()
            .map(|(i, c)| CameraRange {
                camera: i,
                files: 0,
                first: None,
                last: None,
                with_offset: 0,
                without_offset: 0,
                without_time: 0,
                correction_minutes: self.settings.corrections.get(&c.key).copied().unwrap_or(0),
            })
            .collect();
        for (i, f) in self.files.iter().enumerate() {
            let r = &mut out[self.file_camera[i]];
            r.files += 1;
            match &f.info.capture {
                Some(c) if c.offset.is_some() => r.with_offset += 1,
                Some(_) => r.without_offset += 1,
                None => r.without_time += 1,
            }
            if let Some(t) = self.file_time(i) {
                r.first = Some(r.first.map_or(t.local, |x| x.min(t.local)));
                r.last = Some(r.last.map_or(t.local, |x| x.max(t.local)));
            }
        }
        out
    }

    fn require_group(&self, id: u32) -> Result<usize> {
        self.groups
            .iter()
            .position(|g| g.id == id)
            .ok_or_else(|| bad_op(crate::t!("grouping.error.no_group")))
    }

    /// 做一次用户操作。出错时分组保持原样。
    pub fn apply(&mut self, op: GroupOp) -> Result<()> {
        match op {
            GroupOp::Merge { groups } => {
                let wanted: HashSet<u32> = groups.iter().copied().collect();
                for &id in &wanted {
                    self.require_group(id)?;
                }
                if wanted.len() < 2 {
                    return Err(bad_op(crate::t!("grouping.error.merge_needs_two")));
                }
                let order: Vec<u32> = self
                    .ordered_groups()
                    .into_iter()
                    .filter(|id| wanted.contains(id))
                    .collect();
                let keep = order[0];
                let members: Vec<Group> = order
                    .iter()
                    .filter_map(|&id| self.group(id).cloned())
                    .collect();
                let named = members.iter().find(|g| !g.name.trim().is_empty());
                let at = self.require_group(keep)?;
                if let Some(named) = named {
                    self.groups[at].name = named.name.clone();
                }
                self.groups[at].skip = members.iter().all(|g| g.skip);
                for slot in &mut self.slots {
                    if matches!(slot, Slot::Group(id) if wanted.contains(id)) {
                        *slot = Slot::Group(keep);
                    }
                }
            }
            GroupOp::Split { group, shot } => {
                let at = self.require_group(group)?;
                let shots = self.group_shots(group);
                let Some(from) = shots.iter().position(|&s| s == shot) else {
                    return Err(bad_op(crate::t!("grouping.error.shot_not_in_group")));
                };
                if from == 0 {
                    return Err(bad_op(crate::t!("grouping.error.split_at_start")));
                }
                let skip = self.groups[at].skip;
                let id = self.new_group();
                if let Some(g) = self.groups.last_mut() {
                    g.skip = skip;
                }
                for &s in &shots[from..] {
                    self.slots[s] = Slot::Group(id);
                }
            }
            GroupOp::Rename { group, name } => {
                let at = self.require_group(group)?;
                self.groups[at].name = name;
            }
            GroupOp::SetDate { group, date } => {
                let at = self.require_group(group)?;
                self.groups[at].date = date;
            }
            GroupOp::SetSkip { group, skip } => {
                let at = self.require_group(group)?;
                self.groups[at].skip = skip;
            }
            GroupOp::Move { shots, to } => {
                if shots.iter().any(|&s| s >= self.shots.len()) {
                    return Err(bad_op(crate::t!("grouping.error.no_shot")));
                }
                if shots.is_empty() {
                    return Err(bad_op(crate::t!("grouping.error.no_selection")));
                }
                let slot = match to {
                    MoveTo::Group(id) => {
                        self.require_group(id)?;
                        Slot::Group(id)
                    }
                    MoveTo::NewGroup => Slot::Group(self.new_group()),
                    MoveTo::Skip => Slot::Skip,
                    MoveTo::Unassigned => {
                        if shots.iter().any(|&s| self.shots[s].time.is_some()) {
                            return Err(bad_op(crate::t!("grouping.error.timed_unassign")));
                        }
                        Slot::Unassigned
                    }
                };
                for s in shots {
                    self.slots[s] = slot;
                }
            }
            GroupOp::Reset => self.suggest(),
        }
        self.drop_empty_groups();
        Ok(())
    }

    /// `ignored[i]`：第 i 个文件按「不认识的文件本次不拷」跳过，不参与分组。
    fn ignored_flags(&self, ignore: &dyn Fn(&AnalyzedFile) -> bool) -> Vec<bool> {
        self.files.iter().map(ignore).collect()
    }

    fn summarize(&self, id: u32, ignored: &[bool]) -> Option<GroupSummary> {
        let group = self.group(id)?.clone();
        let shots = self.group_shots(id);
        let mut cameras = BTreeSet::new();
        let (mut files, mut bytes, mut counted_shots) = (0, 0u64, 0);
        let (mut start, mut end): (Option<NaiveDateTime>, Option<NaiveDateTime>) = (None, None);
        for &s in &shots {
            let mut any = false;
            for &f in &self.shots[s].files {
                if ignored[f] {
                    continue;
                }
                any = true;
                files += 1;
                bytes += self.files[f].size;
                cameras.insert(self.file_camera[f]);
                if let Some(t) = self.file_time(f) {
                    start = Some(start.map_or(t.local, |x| x.min(t.local)));
                    end = Some(end.map_or(t.local, |x| x.max(t.local)));
                }
            }
            counted_shots += usize::from(any);
        }
        // 默认日期取要拷的文件里最早的拍摄日。
        let date = group.date.or_else(|| start.map(|t| t.date()));
        Some(GroupSummary {
            date,
            group,
            start,
            end,
            cameras: cameras.into_iter().collect(),
            shots: counted_shots,
            files,
            bytes,
        })
    }

    /// 有要拷文件的分组的汇总，按时间排序（界面和提示里的组号按这个顺序）。
    pub fn summaries(&self, ignore: &dyn Fn(&AnalyzedFile) -> bool) -> Vec<GroupSummary> {
        let ignored = self.ignored_flags(ignore);
        self.ordered_groups()
            .into_iter()
            .filter_map(|id| self.summarize(id, &ignored))
            .filter(|s| s.files > 0)
            .collect()
    }

    /// 卡上每个文件恰好计在一项里。
    pub fn totals(&self, ignore: &dyn Fn(&AnalyzedFile) -> bool) -> Totals {
        let mut t = Totals::default();
        for (s, shot) in self.shots.iter().enumerate() {
            for &f in &shot.files {
                let file = &self.files[f];
                t.card_files += 1;
                t.card_bytes += file.size;
                if ignore(file) {
                    t.ignored_files += 1;
                    continue;
                }
                match self.slots[s] {
                    Slot::Skip => t.skipped_files += 1,
                    Slot::Unassigned => t.unassigned_files += 1,
                    Slot::Group(id) => {
                        if self.group(id).is_some_and(|g| g.skip) {
                            t.skipped_files += 1;
                        } else {
                            t.copy_files += 1;
                            t.copy_bytes += file.size;
                        }
                    }
                }
            }
        }
        t
    }

    /// 能否按当前分组开始拷贝；返回空表示可以。
    pub fn validate(&self, ignore: &dyn Fn(&AnalyzedFile) -> bool) -> Vec<Problem> {
        let mut out = Vec::new();
        let mut push = |group: Option<u32>, code: &'static str, message: String| {
            out.push(Problem {
                group,
                code,
                message,
            })
        };
        let totals = self.totals(ignore);
        let accounted = totals.copy_files
            + totals.skipped_files
            + totals.ignored_files
            + totals.unassigned_files;
        if accounted != self.files.len() || totals.card_files != self.files.len() {
            push(
                None,
                problem_code::COUNT_MISMATCH,
                crate::t!(
                    "grouping.problem.count_mismatch",
                    counted = accounted,
                    total = self.files.len(),
                ),
            );
        }
        if totals.unassigned_files > 0 {
            push(
                None,
                problem_code::UNASSIGNED,
                crate::t!(
                    "grouping.problem.unassigned",
                    count = totals.unassigned_files,
                ),
            );
        }
        let mut folders: HashMap<String, u32> = HashMap::new();
        let mut selected = 0;
        for (n, s) in self.summaries(ignore).into_iter().enumerate() {
            if s.group.skip || s.files == 0 {
                continue;
            }
            selected += 1;
            let id = s.group.id;
            let number = n + 1;
            if s.group.name.trim().is_empty() {
                push(
                    Some(id),
                    problem_code::NAME_EMPTY,
                    crate::t!("grouping.problem.name_empty", number = number),
                );
                continue;
            }
            if naming::sanitize_project_name(&s.group.name).is_err() {
                push(
                    Some(id),
                    problem_code::NAME_INVALID,
                    crate::t!("grouping.problem.name_invalid", number = number),
                );
                continue;
            }
            let Some(date) = s.date else {
                push(
                    Some(id),
                    problem_code::DATE_MISSING,
                    crate::t!("grouping.problem.date_missing", number = number),
                );
                continue;
            };
            if let Ok(folder) = naming::folder_name(date, &s.group.name)
                && folders.insert(folder.to_lowercase(), id).is_some()
            {
                push(
                    Some(id),
                    problem_code::DUPLICATE_FOLDER,
                    crate::t!("grouping.problem.duplicate_folder", folder = folder),
                );
            }
        }
        if selected == 0 && totals.unassigned_files == 0 {
            push(
                None,
                problem_code::NOTHING_SELECTED,
                crate::t!("grouping.problem.nothing_selected"),
            );
        }
        out
    }

    /// 生成目标文件夹清单和每个文件的去处。分组没通过 [`Grouping::validate`] 时拒绝。
    /// 没有任何文件要拷的分组不生成文件夹。
    pub fn layout(
        &self,
        root: &Path,
        ignore: &dyn Fn(&AnalyzedFile) -> bool,
    ) -> Result<FolderLayout> {
        let problems = self.validate(ignore);
        if !problems.is_empty() {
            return Err(bad_op(
                problems
                    .into_iter()
                    .map(|p| p.message)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        let mut folders = Vec::new();
        let mut target_of: HashMap<u32, usize> = HashMap::new();
        for s in self.summaries(ignore) {
            if s.group.skip || s.files == 0 {
                continue;
            }
            // 通过了 validate，日期一定有。
            let Some(date) = s.date else { continue };
            target_of.insert(s.group.id, folders.len());
            folders.push(FolderPlan {
                group: s.group.id,
                target: plan_target(root, date, &s.group.name)?,
                files: s.files,
                bytes: s.bytes,
            });
        }
        let mut assign = HashMap::with_capacity(self.files.len());
        for (s, shot) in self.shots.iter().enumerate() {
            let to = match self.slots[s] {
                Slot::Group(id) => target_of
                    .get(&id)
                    .map_or(Assign::Skip, |&t| Assign::Target(t)),
                Slot::Skip | Slot::Unassigned => Assign::Skip,
            };
            for &f in &shot.files {
                assign.insert(self.files[f].rel.clone(), to);
            }
        }
        Ok(FolderLayout { folders, assign })
    }

    /// 卡上现在要拷的文件是否恰好还是分析时的那批（路径、大小、修改时间）。
    /// 不一致时返回第一个对不上的路径。
    pub fn matches_card<'a>(
        &self,
        current: impl Iterator<Item = &'a SourceFile>,
    ) -> std::result::Result<(), String> {
        let mut left: HashMap<&str, &AnalyzedFile> =
            self.files.iter().map(|f| (f.rel.as_str(), f)).collect();
        for file in current {
            match left.remove(file.rel.as_str()) {
                Some(a) if a.size == file.size && a.modified == file.modified => {}
                _ => return Err(file.rel.clone()),
            }
        }
        match left.keys().min() {
            Some(missing) => Err(missing.to_string()),
            None => Ok(()),
        }
    }

    /// 代表一个拍摄组的缩略图：优先 JPEG，其次 RAW。返回（文件下标, 缩略图位置）。
    pub fn shot_thumbnail(&self, shot: usize) -> Option<(usize, ThumbRef)> {
        let rank = |f: usize| match self.files[f].info.kind {
            MediaKind::Jpeg => 0,
            MediaKind::Raw => 1,
            _ => 2,
        };
        self.shots
            .get(shot)?
            .files
            .iter()
            .copied()
            .filter(|&f| self.files[f].info.thumbnail.is_some())
            .min_by_key(|&f| rank(f))
            .and_then(|f| self.files[f].info.thumbnail.map(|t| (f, t)))
    }
}
