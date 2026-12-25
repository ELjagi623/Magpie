//! 卡分析与分组的数据结构（第二轮 P3）。时间一律是**显示时区**里的钟面时间，
//! 写成 `YYYY-MM-DD HH:MM`；日期写成 `YYYY-MM-DD`。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use cardcopy_core::classify::{Category, Classification};
use cardcopy_core::grouping::{AnalyzedFile, GroupOp, Grouping, MoveTo, Slot, UNKNOWN_CAMERA};
use cardcopy_core::media::MediaKind;
use cardcopy_core::target::plan_target;
use cardcopy_core::timeline::format_offset;
use cardcopy_core::{naming, t};
use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use super::structure::{StructureViewDto, structure_view};

/// 分界点两侧各取几张缩略图。
const GAP_THUMBS: usize = 2;
/// 每组开头和结尾各取几张。
const EDGE_THUMBS: usize = 3;

/// 读一个拍摄组缩略图的回调（带缓存，读不到返回 `None`）。
pub trait ThumbSource {
    fn data_uri(&mut self, grouping: &Grouping, shot: usize) -> Option<String>;
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GroupingDto {
    pub card_key: String,
    /// `none` / `running` / `ready` / `failed` / `cancelled`。
    pub status: &'static str,
    pub error: Option<String>,
    /// `running` 时的进度（文件数）。
    pub done: usize,
    pub total: usize,
    /// 只有 `ready` 时有。
    pub view: Option<GroupingViewDto>,
}

impl GroupingDto {
    pub fn status(card_key: &str, status: &'static str) -> Self {
        GroupingDto {
            card_key: card_key.to_string(),
            status,
            error: None,
            done: 0,
            total: 0,
            view: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GroupingViewDto {
    /// 分组每变一次就换一个更大的值；开始拷贝时带上，对不上就拒绝。
    pub revision: u64,
    pub timezone: TimezoneDto,
    pub cameras: Vec<CameraDto>,
    /// 按时间排序。
    pub groups: Vec<GroupDto>,
    /// 读不到拍摄时间的拍摄组（不论分到了哪里）。
    pub unknown_time: Vec<ShotDto>,
    /// 有拍摄时间、但被单独设为本次不拷的拍摄组。
    pub skipped_shots: Vec<ShotDto>,
    pub totals: TotalsDto,
    /// 非空时不能开始拷贝。
    pub problems: Vec<ProblemDto>,
    /// 主要拍摄日（单文件夹模式的默认日期）。
    pub main_day: Option<String>,
    /// 素材跨了几天。
    pub day_count: usize,
    /// 「只拷新素材」时分组依据的分类版本号；开始拷贝时放进 `scope.revision`。
    pub class_revision: Option<u64>,
    /// 选了「只拷新素材」但备份对比还没出来：现在显示的是全部文件，不能开始。
    pub scope_pending: bool,
    /// 卡上素材的拍摄日期，按日期排序。不受 `scope` 影响：没选中的日期也在里面。
    pub days: Vec<DayDto>,
    /// 要拷的文件按相机、日期、类型汇总（项目文件夹结构用）。
    pub structure: StructureViewDto,
}

/// 一个拍摄日期。日期和分组用同一套换算（显示时区 + 相机校正），以一套文件为单位。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DayDto {
    pub date: String,
    /// 会拷贝的文件（素材和不认识的；选了「本次不拷」的不认识文件不算）。
    pub files: usize,
    pub bytes: u64,
    /// 其中读不到拍摄时间、按文件修改时间归到这一天的文件数。
    pub by_modified: usize,
    /// 按备份对比分类的数量；还没有分类结果时为空。
    pub categories: Vec<DayCategoryDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DayCategoryDto {
    /// 与 `CategoryDto.code` 相同。
    pub code: &'static str,
    pub files: usize,
    pub bytes: u64,
}

fn day_list(
    g: &Grouping,
    classes: Option<&Classification>,
    ignored: &dyn Fn(&AnalyzedFile) -> bool,
) -> Vec<DayDto> {
    let class_of: HashMap<&str, Category> = classes
        .into_iter()
        .flat_map(|c| &c.files)
        .map(|f| (f.rel.as_str(), f.category))
        .collect();
    let mut days: BTreeMap<NaiveDate, DayDto> = BTreeMap::new();
    for (i, shot) in g.shots().iter().enumerate() {
        let date = g.shot_day(i);
        for file in shot.files.iter().map(|&f| &g.files()[f]) {
            if ignored(file) {
                continue;
            }
            let day = days.entry(date).or_insert_with(|| DayDto {
                date: date_text(date),
                files: 0,
                bytes: 0,
                by_modified: 0,
                categories: Vec::new(),
            });
            day.files += 1;
            day.bytes += file.size;
            day.by_modified += usize::from(shot.time.is_none());
            let Some(category) = class_of.get(file.rel.as_str()) else {
                continue;
            };
            let code = category.code();
            match day.categories.iter_mut().find(|c| c.code == code) {
                Some(c) => {
                    c.files += 1;
                    c.bytes += file.size;
                }
                None => day.categories.push(DayCategoryDto {
                    code,
                    files: 1,
                    bytes: file.size,
                }),
            }
        }
    }
    days.into_values().collect()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TimezoneDto {
    /// `null` 表示跟随电脑时区。
    pub setting: Option<String>,
    /// 显示时区当前的偏移，如 `-06:00`。
    pub offset: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CameraDto {
    pub key: String,
    /// 认不出相机时为空串。
    pub label: String,
    pub files: usize,
    pub first: Option<String>,
    pub last: Option<String>,
    /// 带时区信息 / 不带时区信息 / 读不到时间的文件数。
    pub with_offset: usize,
    pub without_offset: usize,
    pub without_time: usize,
    pub offset_minutes: i64,
    /// 校正会记住（认得出的相机）；认不出的只在本次有效。
    pub remembered: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ThumbDto {
    pub shot_id: usize,
    pub name: String,
    pub time: Option<String>,
    /// `photo` / `video` / `other`。
    pub kind: &'static str,
    /// `data:image/jpeg;base64,...`；没有内嵌缩略图时为 `null`。
    pub data: Option<String>,
    /// EXIF 方向（1–8）。
    pub orientation: u16,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GapDto {
    /// 在这个拍摄组之前可以拆开。
    pub shot_id: usize,
    pub minutes: i64,
    pub before: Vec<ThumbDto>,
    pub after: Vec<ThumbDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GroupDto {
    pub id: u32,
    pub name: String,
    /// 实际使用的日期。
    pub date: Option<String>,
    pub date_is_default: bool,
    pub skip: bool,
    pub start: Option<String>,
    pub end: Option<String>,
    /// 相机名称。
    pub cameras: Vec<String>,
    pub shots: usize,
    pub files: usize,
    pub bytes: u64,
    pub folder_name: Option<String>,
    /// 目标文件夹完整路径。
    pub path: Option<String>,
    pub exists: bool,
    /// 这一组不能开始的原因。
    pub problem: Option<String>,
    /// 与前一组只隔这么多分钟（可能是跨午夜的同一场活动）。
    pub near_previous_minutes: Option<i64>,
    pub first_thumbs: Vec<ThumbDto>,
    pub last_thumbs: Vec<ThumbDto>,
    pub gaps: Vec<GapDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ShotDto {
    pub shot_id: usize,
    /// 这套文件的文件名。
    pub names: Vec<String>,
    /// 卡上目录。
    pub dir: String,
    pub files: usize,
    pub bytes: u64,
    pub time: Option<String>,
    /// 读不到时间的原因。
    pub reason: Option<String>,
    /// `group` / `skip` / `unassigned`。
    pub slot: &'static str,
    pub group_id: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TotalsDto {
    pub card_files: usize,
    pub card_bytes: u64,
    pub copy_files: usize,
    pub copy_bytes: u64,
    pub skipped_files: usize,
    pub ignored_files: usize,
    pub unassigned_files: usize,
    /// 不在拷贝范围里（本次不拷：备份过、疑似、删过）。
    pub out_of_scope_files: usize,
    pub out_of_scope_bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProblemDto {
    pub group_id: Option<u32>,
    pub code: &'static str,
    pub message: String,
}

/// 前端传入的分组操作。
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GroupOpInput {
    Merge {
        groups: Vec<u32>,
    },
    Split {
        group: u32,
        shot: usize,
    },
    Rename {
        group: u32,
        name: String,
    },
    /// `date` 为 `null` 或空串时恢复默认日期。
    SetDate {
        group: u32,
        date: Option<String>,
    },
    SetSkip {
        group: u32,
        skip: bool,
    },
    /// `to`：`group`（要给 `group`）/ `new_group` / `skip` / `unassigned`。
    Move {
        shots: Vec<usize>,
        to: String,
        group: Option<u32>,
    },
    Reset,
}

impl GroupOpInput {
    pub fn into_op(self) -> Result<GroupOp, String> {
        Ok(match self {
            GroupOpInput::Merge { groups } => GroupOp::Merge { groups },
            GroupOpInput::Split { group, shot } => GroupOp::Split { group, shot },
            GroupOpInput::Rename { group, name } => GroupOp::Rename { group, name },
            GroupOpInput::SetDate { group, date } => GroupOp::SetDate {
                group,
                date: date
                    .filter(|d| !d.trim().is_empty())
                    .map(|d| naming::parse_date(&d).map_err(|e| e.to_string()))
                    .transpose()?,
            },
            GroupOpInput::SetSkip { group, skip } => GroupOp::SetSkip { group, skip },
            GroupOpInput::Move { shots, to, group } => GroupOp::Move {
                shots,
                to: match (to.as_str(), group) {
                    ("group", Some(id)) => MoveTo::Group(id),
                    ("new_group", _) => MoveTo::NewGroup,
                    ("skip", _) => MoveTo::Skip,
                    ("unassigned", _) => MoveTo::Unassigned,
                    _ => return Err(t!("grouping.error.no_group")),
                },
            },
            GroupOpInput::Reset => GroupOp::Reset,
        })
    }
}

/// `start_copy` 的分组拷贝参数。
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct GroupedCopyInput {
    /// 用户确认时看到的分组版本号。
    pub revision: u64,
    /// 同意「追加到已有文件夹」的分组 id。
    pub append: Vec<u32>,
}

fn time_text(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%d %H:%M").to_string()
}

fn date_text(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn base_name(rel: &str) -> String {
    rel.rsplit('/').next().unwrap_or(rel).to_string()
}

pub fn shot_dto(g: &Grouping, shot: usize) -> ShotDto {
    let s = &g.shots()[shot];
    let first = &g.files()[s.files[0]];
    let (slot, group_id) = match g.slot(shot) {
        Slot::Group(id) => ("group", Some(id)),
        Slot::Skip => ("skip", None),
        Slot::Unassigned => ("unassigned", None),
    };
    ShotDto {
        shot_id: shot,
        names: s
            .files
            .iter()
            .map(|&f| base_name(&g.files()[f].rel))
            .collect(),
        dir: first
            .rel
            .rsplit_once('/')
            .map_or("", |(d, _)| d)
            .to_string(),
        files: s.files.len(),
        bytes: s.files.iter().map(|&f| g.files()[f].size).sum(),
        time: s.time.map(|t| time_text(t.local)),
        reason: s
            .time
            .is_none()
            .then_some(first.info.missing)
            .flatten()
            .map(|m| cardcopy_core::scan::reason_text(m.code())),
        slot,
        group_id,
    }
}

fn thumb_dto(g: &Grouping, shot: usize, thumbs: &mut dyn ThumbSource) -> ThumbDto {
    let s = &g.shots()[shot];
    let picked = g.shot_thumbnail(shot);
    // 没有缩略图时用第一个照片或视频代表这套文件。
    let file = picked.map(|(f, _)| f).unwrap_or_else(|| {
        s.files
            .iter()
            .copied()
            .find(|&f| {
                matches!(
                    g.files()[f].info.kind,
                    MediaKind::Jpeg | MediaKind::Raw | MediaKind::Video
                )
            })
            .unwrap_or(s.files[0])
    });
    let info = &g.files()[file].info;
    ThumbDto {
        shot_id: shot,
        name: base_name(&g.files()[file].rel),
        time: s.time.map(|t| time_text(t.local)),
        kind: match info.kind {
            MediaKind::Jpeg | MediaKind::Raw => "photo",
            MediaKind::Video => "video",
            _ => "other",
        },
        data: picked.and_then(|_| thumbs.data_uri(g, shot)),
        orientation: info.orientation.unwrap_or(1),
    }
}

/// 哪些文件不参与这次分组。
pub struct ViewFilter<'a> {
    /// 「不认识的文件本次不拷」跳过的。
    pub unknown: &'a dyn Fn(&AnalyzedFile) -> bool,
    /// 不在拷贝范围里的。
    pub out_of_scope: &'a dyn Fn(&AnalyzedFile) -> bool,
    pub class_revision: Option<u64>,
    pub scope_pending: bool,
    /// 备份对比结果（按天分类计数用）。
    pub classes: Option<&'a Classification>,
}

/// 生成界面用的分组视图。`root` 是存储根目录（没设置时不给路径）。
pub fn grouping_view(
    g: &Grouping,
    revision: u64,
    root: Option<&Path>,
    filter: &ViewFilter<'_>,
    thumbs: &mut dyn ThumbSource,
) -> GroupingViewDto {
    let both = |f: &AnalyzedFile| (filter.unknown)(f) || (filter.out_of_scope)(f);
    let ignore: &dyn Fn(&AnalyzedFile) -> bool = &both;
    let label = |i: usize| g.cameras()[i].label.clone();
    let visible = |shot: &usize| {
        g.shots()[*shot]
            .files
            .iter()
            .any(|&f| !ignore(&g.files()[f]))
    };
    let problems = g.validate(ignore);
    let mut groups = Vec::new();
    for s in g.summaries(ignore) {
        let id = s.group.id;
        let shots: Vec<usize> = g.group_shots(id).into_iter().filter(visible).collect();
        let mut pick = |list: &[usize]| -> Vec<ThumbDto> {
            list.iter()
                .map(|&shot| thumb_dto(g, shot, thumbs))
                .collect()
        };
        let head = shots.len().min(EDGE_THUMBS);
        let tail = shots.len().saturating_sub(EDGE_THUMBS).max(head);
        let first_thumbs = pick(&shots[..head]);
        let last_thumbs = pick(&shots[tail..]);
        let gaps = g
            .gaps_among(&shots)
            .into_iter()
            .filter_map(|gap| {
                let at = shots.iter().position(|&x| x == gap.before_shot)?;
                Some(GapDto {
                    shot_id: gap.before_shot,
                    minutes: gap.minutes,
                    before: pick(&shots[at.saturating_sub(GAP_THUMBS)..at]),
                    after: pick(&shots[at..shots.len().min(at + GAP_THUMBS)]),
                })
            })
            .collect();
        let target = root
            .zip(s.date)
            .filter(|_| !s.group.name.trim().is_empty())
            .and_then(|(root, date)| plan_target(root, date, &s.group.name).ok());
        groups.push(GroupDto {
            id,
            name: s.group.name.clone(),
            date: s.date.map(date_text),
            date_is_default: s.group.date.is_none(),
            skip: s.group.skip,
            start: s.start.map(time_text),
            end: s.end.map(time_text),
            cameras: s.cameras.iter().map(|&c| label(c)).collect(),
            shots: s.shots,
            files: s.files,
            bytes: s.bytes,
            folder_name: target.as_ref().map(|t| t.folder_name.clone()),
            path: target.as_ref().map(|t| t.path.display().to_string()),
            exists: !s.group.skip && target.as_ref().is_some_and(|t| t.exists),
            problem: problems
                .iter()
                .find(|p| p.group == Some(id))
                .map(|p| p.message.clone()),
            near_previous_minutes: g.near_previous_among(id, ignore),
            first_thumbs,
            last_thumbs,
            gaps,
        });
    }
    let totals = g.totals(ignore);
    // 两种原因都占时记在「不认识的文件」上。
    let (out_of_scope_files, out_of_scope_bytes) = g
        .files()
        .iter()
        .filter(|f| (filter.out_of_scope)(f) && !(filter.unknown)(f))
        .fold((0, 0), |(n, bytes), f| (n + 1, bytes + f.size));
    let tz = g.settings().tz;
    let main_day = g.main_day_among(ignore);
    GroupingViewDto {
        revision,
        timezone: TimezoneDto {
            setting: tz.setting(),
            offset: format_offset(tz.current_offset()),
        },
        cameras: g
            .camera_ranges()
            .into_iter()
            .map(|r| {
                let camera = &g.cameras()[r.camera];
                CameraDto {
                    key: camera.key.clone(),
                    label: camera.label.clone(),
                    files: r.files,
                    first: r.first.map(time_text),
                    last: r.last.map(time_text),
                    with_offset: r.with_offset,
                    without_offset: r.without_offset,
                    without_time: r.without_time,
                    offset_minutes: r.correction_minutes,
                    remembered: camera.key != UNKNOWN_CAMERA,
                }
            })
            .collect(),
        groups,
        unknown_time: g
            .untimed_shots()
            .into_iter()
            .filter(visible)
            .map(|s| shot_dto(g, s))
            .collect(),
        skipped_shots: g
            .shots_in(Slot::Skip)
            .into_iter()
            .filter(|&s| g.shots()[s].time.is_some())
            .filter(visible)
            .map(|s| shot_dto(g, s))
            .collect(),
        totals: TotalsDto {
            card_files: totals.card_files,
            card_bytes: totals.card_bytes,
            copy_files: totals.copy_files,
            copy_bytes: totals.copy_bytes,
            skipped_files: totals.skipped_files,
            ignored_files: totals.ignored_files - out_of_scope_files,
            unassigned_files: totals.unassigned_files,
            out_of_scope_files,
            out_of_scope_bytes,
        },
        problems: problems
            .into_iter()
            .map(|p| ProblemDto {
                group_id: p.group,
                code: p.code,
                message: p.message,
            })
            .collect(),
        main_day: main_day.map(|(d, _)| date_text(d)),
        day_count: main_day.map_or(0, |(_, n)| n),
        class_revision: filter.class_revision,
        scope_pending: filter.scope_pending,
        days: day_list(g, filter.classes, filter.unknown),
        structure: structure_view(g, &|f| ignore(&g.files()[f])),
    }
}
