//! 标记同步在界面层的部分（第二轮 P10，R13）。算计划见 [`cardcopy_core::marksync`]。
//!
//! # 不变量
//!
//! - 只在打开着的文件夹（及它的子文件夹）里同步。
//! - 写入**排进打标队列**（[`super::marks`]，同一个写入器、同样的写保护和 DNG 同意），
//!   整次同步是一步撤销；撤销按写之前的原文改回去，不删新建的 sidecar。
//! - 冲突默认不覆盖，只覆盖用户在预览里勾选的目标。
//! - 执行时从头重算，和预览不一样就拒绝。

use std::collections::HashSet;
use std::sync::Arc;

use cardcopy_core::config::HashAlgorithm;
use cardcopy_core::hash::Hasher;
use cardcopy_core::marksync::{self, Direction, SyncFile, SyncItem, SyncPlan};
use cardcopy_core::media::MediaKind;
use cardcopy_core::{i18n, pairing, t};

use super::AppService;
use super::marks::QueuedMark;
use crate::dto::marks::{MarkAckDto, MarkValueDto};
use crate::dto::sync::{SyncPairDto, SyncPreviewDto, SyncRequestInput, SyncSkipDto};

struct Computed {
    generation: u64,
    files: Vec<SyncFile>,
    plan: SyncPlan,
}

impl Computed {
    /// 会写的内容的指纹：方向、范围里有什么、目标现在是什么样。
    fn token(&self) -> String {
        let mut text = String::new();
        for (kind, items) in [("s", &self.plan.will_sync), ("c", &self.plan.conflicts)] {
            for item in items {
                let target = &self.files[item.target];
                text.push_str(&format!(
                    "{kind}\0{}\0{:?}\0{:?}\n",
                    target.rel, item.change, item.target_marks
                ));
            }
        }
        let mut hasher = Hasher::new(HashAlgorithm::Blake3);
        hasher.update(text.as_bytes());
        hasher.finish_hex()
    }

    fn pair_dto(&self, item: &SyncItem) -> SyncPairDto {
        SyncPairDto {
            source: self.files[item.source].rel.clone(),
            target: self.files[item.target].rel.clone(),
            source_marks: MarkValueDto::from(item.source_marks.clone()),
            target_marks: MarkValueDto::from(item.target_marks.clone()),
        }
    }
}

impl AppService {
    fn compute_sync(
        self: &Arc<Self>,
        generation: u64,
        request: &SyncRequestInput,
    ) -> Result<Computed, String> {
        let direction =
            Direction::parse(&request.direction).ok_or_else(|| t!("mark.error.bad_request"))?;
        if self.marks_pending() > 0 {
            return Err(t!("sync.refused.marks_pending"));
        }
        let (folder, entries, complete) = self
            .opened_listing(generation)
            .ok_or_else(|| t!("mark.error.folder_changed"))?;
        let (files, sources) = match request.scope.as_str() {
            "folder" => {
                let files = marksync::collect(&folder, request.include_sub)
                    .map_err(|e| t!("cull.cannot_list", path = folder.display(), error = e))?;
                let sources = (0..files.len()).collect::<Vec<_>>();
                (files, sources)
            }
            "selected" | "filtered" => {
                if !complete {
                    return Err(t!("sync.refused.loading"));
                }
                let wanted: HashSet<u64> = request.ids.iter().copied().collect();
                let groups: HashSet<(String, String)> = entries
                    .iter()
                    .filter(|e| wanted.contains(&e.id) && e.kind == direction.source_kind())
                    .map(|e| pairing::group_key(&e.rel))
                    .collect();
                let mut files = Vec::new();
                let mut sources = Vec::new();
                for e in &entries {
                    if !matches!(e.kind, MediaKind::Jpeg | MediaKind::Raw)
                        || !groups.contains(&pairing::group_key(&e.rel))
                    {
                        continue;
                    }
                    if wanted.contains(&e.id) {
                        sources.push(files.len());
                    }
                    let path = cardcopy_core::scan::join_rel(&folder, &e.rel);
                    files.push(SyncFile::read(e, path));
                }
                (files, sources)
            }
            _ => return Err(t!("mark.error.bad_request")),
        };
        let plan = marksync::plan(&files, &sources, direction);
        Ok(Computed {
            generation,
            files,
            plan,
        })
    }

    /// 同步前的预览（R13.5）。只读。调用方应放在后台线程：要读范围里文件的拍摄信息。
    pub fn preview_sync(
        self: &Arc<Self>,
        generation: u64,
        request: &SyncRequestInput,
    ) -> Result<SyncPreviewDto, String> {
        self.poll_cards();
        let computed = self.compute_sync(generation, request)?;
        let token = computed.token();
        let skip = |path: &str, code: &'static str| SyncSkipDto {
            path: path.to_string(),
            code,
            message: i18n::tr(code, &[]),
        };
        let mut out = SyncPreviewDto {
            token,
            no_marks: computed.plan.no_marks.len(),
            same: computed.plan.same.len(),
            unpaired: computed
                .plan
                .unpaired
                .iter()
                .map(|&(i, why)| skip(&computed.files[i].rel, why))
                .collect(),
            ..Default::default()
        };
        let mut locks = self.locks();
        for (conflict, items) in [
            (false, &computed.plan.will_sync),
            (true, &computed.plan.conflicts),
        ] {
            for item in items {
                let target = &computed.files[item.target];
                if let Some(code) = locks.check(&target.path) {
                    out.locked.push(skip(&target.rel, code));
                } else if conflict {
                    out.conflicts.push(computed.pair_dto(item));
                } else {
                    out.will_sync.push(computed.pair_dto(item));
                }
            }
        }
        Ok(out)
    }

    /// 执行同步：不冲突的，加上 `overwrite` 里列出的冲突目标。`token` 是预览给的。
    /// 回执和 `set_marks` 一样（每个文件写完发 `mark-status`）。
    pub fn apply_sync(
        self: &Arc<Self>,
        generation: u64,
        request: &SyncRequestInput,
        overwrite: &[String],
        token: &str,
    ) -> Result<MarkAckDto, String> {
        self.poll_cards();
        let computed = self.compute_sync(generation, request)?;
        if computed.token() != token {
            return Err(t!("sync.refused.changed_since_preview"));
        }
        let chosen: HashSet<&str> = overwrite.iter().map(String::as_str).collect();
        let items: Vec<QueuedMark> = computed
            .plan
            .will_sync
            .iter()
            .chain(
                computed
                    .plan
                    .conflicts
                    .iter()
                    .filter(|i| chosen.contains(computed.files[i.target].rel.as_str())),
            )
            .map(|item| {
                let target = &computed.files[item.target];
                QueuedMark {
                    path: target.path.clone(),
                    rel: target.rel.clone(),
                    name: target.name.clone(),
                    kind: target.kind,
                    change: item.change.clone(),
                }
            })
            .collect();
        tracing::info!(
            "{}",
            t!(
                "sync.log.start",
                direction = request.direction,
                count = items.len()
            )
        );
        Ok(self.queue_marks(computed.generation, items, MarkAckDto::default()))
    }
}
