//! 项目文件夹结构：给界面的来源清单、设置里的结构模板，以及开始拷贝时传回的去处。
//! 规则见 [`cardcopy_core::structure`]。文件夹一律是相对项目文件夹的路径（`/` 分隔），空串是
//! 项目文件夹本身。

use cardcopy_core::config::Layout;
use cardcopy_core::grouping::{Grouping, Slot};
use cardcopy_core::structure::{
    CameraSplit, FileType, FolderTemplate, Route, Structure, camera_folders, count_sources,
};
use cardcopy_core::{naming, t};
use serde::{Deserialize, Serialize};

/// 一台相机和建议的文件夹名。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StructureCameraDto {
    /// 与 `CameraDto.key` 相同；认不出的是 `unknown`。
    pub key: String,
    /// 认不出时为空串。
    pub label: String,
    /// 建议的文件夹名，如 `Fuji`；认不出的相机为 `null`。
    pub folder: Option<String>,
}

/// 一类来源：一台相机、一天、一种类型。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StructureSourceDto {
    pub camera: String,
    /// 与 `DayDto.date` 同一套换算。
    pub date: String,
    /// `raw` / `jpeg` / `heif` / `mov` / `mp4` / `video` / `audio` / `other`。附属文件（XMP 等）跟着主文件的类型。
    pub kind: &'static str,
    /// 要拷的文件（已按拷贝范围和不认识文件的选择排除）。
    pub files: usize,
    pub bytes: u64,
    /// 其中属于「多个项目」里会拷的分组的。
    pub grouped_files: usize,
    pub grouped_bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StructureViewDto {
    pub cameras: Vec<StructureCameraDto>,
    pub sources: Vec<StructureSourceDto>,
}

/// `ignore`：不参与这次拷贝的文件（[`Grouping::files`] 的下标）。
pub fn structure_view(g: &Grouping, ignore: &dyn Fn(usize) -> bool) -> StructureViewDto {
    let mut in_group = vec![false; g.files().len()];
    for (i, shot) in g.shots().iter().enumerate() {
        let copied = matches!(g.slot(i), Slot::Group(id) if g.group(id).is_some_and(|x| !x.skip));
        for &f in &shot.files {
            in_group[f] = copied;
        }
    }
    StructureViewDto {
        cameras: g
            .cameras()
            .iter()
            .zip(camera_folders(g.cameras()))
            .map(|(c, folder)| StructureCameraDto {
                key: c.key.clone(),
                label: c.label.clone(),
                folder,
            })
            .collect(),
        sources: count_sources(g, ignore, &|f| in_group[f])
            .into_iter()
            .map(|(origin, n)| StructureSourceDto {
                camera: g.cameras()[origin.camera].key.clone(),
                date: origin.date.format("%Y-%m-%d").to_string(),
                kind: origin.kind.as_str(),
                files: n.files,
                bytes: n.bytes,
                grouped_files: n.grouped_files,
                grouped_bytes: n.grouped_bytes,
            })
            .collect(),
    }
}

/// 设置里的一套结构模板。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FolderTemplateDto {
    pub id: String,
    pub name: String,
    /// 每次都建的子文件夹。
    pub folders: Vec<String>,
    /// 各类型的文件进哪个文件夹。
    pub raw: String,
    pub jpeg: String,
    pub heif: String,
    pub mov: String,
    pub mp4: String,
    /// MOV、MP4 以外的视频格式。
    pub video: String,
    pub audio: String,
    pub other: String,
    /// 有多台相机时再按相机分：`none` / `outer`（相机 / 类型）/ `inner`（类型 / 相机）。
    pub by_camera: String,
}

impl From<&FolderTemplate> for FolderTemplateDto {
    fn from(t: &FolderTemplate) -> Self {
        FolderTemplateDto {
            id: t.id.clone(),
            name: t.name.clone(),
            folders: t.folders.clone(),
            raw: t.raw.clone(),
            jpeg: t.jpeg.clone(),
            heif: t.heif.clone(),
            mov: t.mov.clone(),
            mp4: t.mp4.clone(),
            video: t.video.clone(),
            audio: t.audio.clone(),
            other: t.other.clone(),
            by_camera: match t.by_camera {
                CameraSplit::None => "none",
                CameraSplit::Outer => "outer",
                CameraSplit::Inner => "inner",
            }
            .into(),
        }
    }
}

fn bad(value: &str) -> String {
    t!("structure.error.bad_request", value = value)
}

impl FolderTemplateDto {
    pub fn into_template(self) -> Result<FolderTemplate, String> {
        Ok(FolderTemplate {
            by_camera: match self.by_camera.as_str() {
                "none" => CameraSplit::None,
                "outer" => CameraSplit::Outer,
                "inner" => CameraSplit::Inner,
                other => return Err(bad(other)),
            },
            id: self.id,
            name: self.name,
            folders: self.folders,
            raw: self.raw,
            jpeg: self.jpeg,
            heif: self.heif,
            mov: self.mov,
            mp4: self.mp4,
            video: self.video,
            audio: self.audio,
            other: self.other,
        })
    }
}

/// 一类来源的去处；省略的条件表示不限。
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RouteInput {
    pub camera: Option<String>,
    pub date: Option<String>,
    pub kind: Option<String>,
    pub folder: String,
}

/// `start_copy` 的 `structure`。
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct StructureInput {
    /// `flat`（全部放进项目文件夹）/ `preserve_structure`（保留相机文件夹）/ `custom`。
    pub mode: String,
    /// 没有文件进去也要建的子文件夹（只用于 `custom`）。
    #[serde(default)]
    pub folders: Vec<String>,
    /// 只用于 `custom`：每个要拷的文件都必须对得上一条，对不上就拒绝开始。
    #[serde(default)]
    pub routes: Vec<RouteInput>,
}

impl StructureInput {
    /// 引擎用的布局；`custom` 另给出结构。
    pub fn parse(&self) -> Result<(Layout, Option<Structure>), String> {
        match self.mode.as_str() {
            "flat" => return Ok((Layout::Flat, None)),
            "preserve_structure" => return Ok((Layout::PreserveStructure, None)),
            "custom" => {}
            other => return Err(bad(other)),
        }
        let routes = self
            .routes
            .iter()
            .map(|r| {
                Ok(Route {
                    camera: r.camera.clone(),
                    date: r
                        .date
                        .as_deref()
                        .map(|d| naming::parse_date(d).map_err(|e| e.to_string()))
                        .transpose()?,
                    kind: r
                        .kind
                        .as_deref()
                        .map(|k| FileType::parse(k).ok_or_else(|| bad(k)))
                        .transpose()?,
                    folder: r.folder.clone(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let structure = Structure::new(&self.folders, routes).map_err(|e| e.to_string())?;
        Ok((Layout::Flat, Some(structure)))
    }
}
