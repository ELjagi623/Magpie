//! 备份索引与已备份识别的接口结构（第二轮 P4）。字段含义见 docs/ui-contract.md。

use std::collections::BTreeMap;

use cardcopy_core::classify::{Category, Classification};
use cardcopy_core::i18n::tr;
use cardcopy_core::library::IndexStatus;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct IndexStatusDto {
    /// `none`（没有设置存储根目录）/ `opening` / `preparing` / `ready` / `cancelled` /
    /// `unavailable` / `error`。
    pub state: &'static str,
    pub root: Option<String>,
    pub files: u64,
    pub pending_folders: u64,
    pub first_run: bool,
    pub unreadable_folders: u64,
    pub error: Option<String>,
}

pub fn index_status_dto(status: Option<&IndexStatus>) -> IndexStatusDto {
    match status {
        None => IndexStatusDto {
            state: "none",
            root: None,
            files: 0,
            pending_folders: 0,
            first_run: false,
            unreadable_folders: 0,
            error: None,
        },
        Some(s) => IndexStatusDto {
            state: s.state.code(),
            root: Some(s.root.display().to_string()),
            files: s.files,
            pending_folders: s.pending_dirs,
            first_run: s.first_run,
            unreadable_folders: s.unreadable_dirs,
            error: s.error.clone(),
        },
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct IncompleteDto {
    pub code: &'static str,
    pub message: String,
    pub detail: Option<String>,
}

/// 某一类匹配到的本地文件夹。
#[derive(Debug, Clone, Serialize)]
pub struct MatchFolderDto {
    /// 完整路径。
    pub path: String,
    /// 这一类里有多少个卡上文件在这个文件夹里有匹配。
    pub files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CategoryDto {
    pub code: &'static str,
    pub files: usize,
    pub bytes: u64,
    pub folders: Vec<MatchFolderDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassificationDto {
    pub card_key: String,
    /// `none`（还没有分类）/ `running`（第一次还没算完）/ `ready`。
    pub status: &'static str,
    /// 有结果，同时正在重新计算。
    pub refreshing: bool,
    pub root: Option<String>,
    pub complete: bool,
    pub incomplete: Vec<IncompleteDto>,
    pub total_files: usize,
    pub total_bytes: u64,
    /// 固定六项，顺序固定（没有结果时为空）。
    pub categories: Vec<CategoryDto>,
    /// 结果版本号（结论每变一次换一个更大的值）；「只拷新素材」开始时原样带回。
    pub revision: u64,
}

fn match_folders(c: &Classification, category: Category) -> Vec<MatchFolderDto> {
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    for file in c.of(category) {
        let mut mine: Vec<String> = file
            .matches
            .iter()
            .filter_map(|m| Some(m.path.parent()?.display().to_string()))
            .collect();
        mine.sort();
        mine.dedup();
        for path in mine {
            *folders.entry(path).or_default() += 1;
        }
    }
    folders
        .into_iter()
        .map(|(path, files)| MatchFolderDto { path, files })
        .collect()
}

pub fn classification_dto(
    card_key: &str,
    running: bool,
    result: Option<&Classification>,
    revision: u64,
) -> ClassificationDto {
    let mut dto = ClassificationDto {
        card_key: card_key.to_string(),
        status: if running { "running" } else { "none" },
        refreshing: false,
        root: None,
        complete: false,
        incomplete: Vec::new(),
        total_files: 0,
        total_bytes: 0,
        categories: Vec::new(),
        revision,
    };
    let Some(c) = result else { return dto };
    dto.status = "ready";
    dto.refreshing = running;
    dto.root = c.root.as_ref().map(|r| r.display().to_string());
    dto.complete = c.complete();
    dto.incomplete = c
        .incomplete
        .iter()
        .map(|i| IncompleteDto {
            code: i.code,
            message: tr(i.code, &[]),
            detail: i.detail.clone(),
        })
        .collect();
    dto.total_files = c.files.len();
    dto.total_bytes = c.files.iter().map(|f| f.size).sum();
    dto.categories = Category::ALL
        .into_iter()
        .map(|category| {
            let (files, bytes) = c.total(category);
            CategoryDto {
                code: category.code(),
                files,
                bytes,
                folders: match_folders(c, category),
            }
        })
        .collect();
    dto
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassFileDto {
    pub rel: String,
    pub size: u64,
    pub reason_code: &'static str,
    pub reason: String,
    /// 匹配到的全部本地文件（完整路径），有拷贝记录对上的排在前面。
    pub matches: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassFilesDto {
    /// 这一类一共多少个。
    pub total: usize,
    pub offset: usize,
    pub files: Vec<ClassFileDto>,
}

pub fn class_files_dto(
    c: &Classification,
    category: Category,
    offset: usize,
    limit: usize,
) -> ClassFilesDto {
    ClassFilesDto {
        total: c.total(category).0,
        offset,
        files: c
            .of(category)
            .skip(offset)
            .take(limit.clamp(1, 1000))
            .map(|f| ClassFileDto {
                rel: f.rel.clone(),
                size: f.size,
                reason_code: f.reason,
                reason: tr(f.reason, &[]),
                matches: f
                    .matches
                    .iter()
                    .map(|m| m.path.display().to_string())
                    .collect(),
            })
            .collect(),
    }
}
