//! 删除废片在界面层的部分（第二轮 P10，R14）。怎么删见 [`cardcopy_core::recycle`]。
//!
//! # 不变量
//!
//! - 只能删**打开着的文件夹**里、界面按号给出的文件（界面只给看得见且选中的，R11.7），
//!   外加用户明确勾选的配对文件和随 RAW 走的 `.xmp`。
//! - 素材卡上的、正在拷贝 / 核实的目标里的一律不删（R8.4、R14.6）：清单里有一个锁着就
//!   整批拒绝；动手删每个文件之前再查一次。
//! - 执行时从头重算清单，和确认框里的数量、逐个文件的身份（路径、大小、修改时间、文件
//!   编号、元数据变化时间，见 [`recycle::fingerprint`]）不一样就拒绝（审查 L4）。
//! - 删除和打标写入互斥（同一时刻只有一个在动照片文件）；还有标记没写完时不让删。
//! - 删完马上让备份索引重看、重新分类（R3.10 的删除记录要立刻反映到清卡判断上）。

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cardcopy_core::browse::write_lock;
use cardcopy_core::marksync::SyncFile;
use cardcopy_core::media::MediaKind;
use cardcopy_core::pairing::{self, Pairing};
use cardcopy_core::recycle::{self, Deletion, Refusal, Role, Status, Target};
use cardcopy_core::{i18n, t};

use super::{AppService, lock};
use crate::dto::removal::{
    DeleteExpectation, DeleteItemDto, DeletePreviewDto, DeleteProblemDto, DeleteRefusalDto,
    DeleteResultDto,
};

/// 删除途中最多隔这么久重新认一遍插着的卡。
const RECHECK_CARDS: Duration = Duration::from_secs(2);

pub mod code {
    pub const FOLDER_CHANGED: &str = "delete.refused.folder_changed";
    pub const LOADING: &str = "delete.refused.loading";
    pub const NOTHING: &str = "delete.refused.nothing";
    pub const MARKS_PENDING: &str = "delete.refused.marks_pending";
    pub const CHANGED_SINCE_PREVIEW: &str = "delete.refused.changed_since_preview";
}

fn refusal_dto(refusal: &Refusal) -> DeleteRefusalDto {
    DeleteRefusalDto {
        code: refusal.code,
        message: refusal.message(),
    }
}

fn plain(code: &'static str) -> DeleteRefusalDto {
    DeleteRefusalDto {
        code,
        message: i18n::tr(code, &[]),
    }
}

fn role_code(role: Role) -> &'static str {
    match role {
        Role::Selected => "selected",
        Role::Pair => "pair",
        Role::Sidecar => "sidecar",
    }
}

/// 算好的删除清单。
struct Planned {
    targets: Vec<Target>,
    /// 和 `targets` 一一对应的列表号。
    ids: Vec<Option<u64>>,
    pair_extra: usize,
    ignored: usize,
}

impl Planned {
    fn expectation(&self) -> DeleteExpectation {
        let sidecars = self
            .targets
            .iter()
            .filter(|t| t.role == Role::Sidecar)
            .count();
        DeleteExpectation {
            files: self.targets.len() - sidecars,
            sidecars,
            bytes: self.targets.iter().map(|t| t.size).sum(),
            token: recycle::fingerprint(&self.targets),
        }
    }
}

impl AppService {
    /// 按选中的号列出要删的文件。`Err` 是整批不能删的原因。
    fn plan_delete(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        include_pairs: bool,
    ) -> Result<Planned, DeleteRefusalDto> {
        let (folder, entries, complete) = self
            .opened_listing(generation)
            .ok_or_else(|| plain(code::FOLDER_CHANGED))?;
        // 没列完时判断不了配对和同名的 RAW。
        if !complete {
            return Err(plain(code::LOADING));
        }
        let wanted: HashSet<u64> = ids.iter().copied().collect();
        let mut chosen = Vec::new();
        let mut ignored = 0;
        let mut found = 0;
        for (i, entry) in entries.iter().enumerate() {
            if !wanted.contains(&entry.id) {
                continue;
            }
            found += 1;
            if matches!(
                entry.kind,
                MediaKind::Jpeg | MediaKind::Raw | MediaKind::Video
            ) {
                chosen.push(i);
            } else {
                ignored += 1;
            }
        }
        if found != wanted.len() {
            return Err(plain(code::FOLDER_CHANGED));
        }
        if chosen.is_empty() {
            return Err(plain(code::NOTHING));
        }

        // 配对用现读的拍摄信息判断。
        let groups: HashSet<(String, String)> = chosen
            .iter()
            .map(|&i| pairing::group_key(&entries[i].rel))
            .collect();
        let related: Vec<(usize, SyncFile)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                matches!(e.kind, MediaKind::Jpeg | MediaKind::Raw)
                    && groups.contains(&pairing::group_key(&e.rel))
            })
            .map(|(i, e)| {
                let path = cardcopy_core::scan::join_rel(&folder, &e.rel);
                (i, SyncFile::read(e, path))
            })
            .collect();
        let candidates: Vec<pairing::Candidate<'_>> = related
            .iter()
            .map(|(_, f)| pairing::Candidate {
                rel: &f.rel,
                kind: f.kind,
                size: f.size,
                info: f.info.as_ref(),
                problem: f.problem.as_deref(),
            })
            .collect();
        let selected: HashSet<usize> = chosen.iter().copied().collect();
        let mut partners = BTreeSet::new();
        for (at, pair) in pairing::pair(&candidates).into_iter().enumerate() {
            if let Some(Pairing::With(other)) = pair
                && selected.contains(&related[at].0)
                && !selected.contains(&related[other].0)
            {
                partners.insert(related[other].0);
            }
        }

        let mut targets = Vec::new();
        let mut target_ids = Vec::new();
        let extra = partners.iter().filter(|_| include_pairs);
        for (i, role) in chosen
            .iter()
            .map(|i| (i, Role::Selected))
            .chain(extra.map(|i| (i, Role::Pair)))
        {
            let entry = &entries[*i];
            let path = cardcopy_core::scan::join_rel(&folder, &entry.rel);
            let target = Target::of(&path, &entry.rel, entry.kind, role).map_err(|_| {
                refusal_dto(&Refusal::new(
                    recycle::code::GONE,
                    path.display().to_string(),
                ))
            })?;
            targets.push(target);
            target_ids.push(Some(entry.id));
        }
        recycle::add_sidecars(&mut targets).map_err(|e| {
            refusal_dto(&Refusal::new(recycle::code::UNKNOWN_VOLUME, e.to_string()))
        })?;
        target_ids.resize(targets.len(), None);
        Ok(Planned {
            targets,
            ids: target_ids,
            pair_extra: partners.len(),
            ignored,
        })
    }

    /// 现在能不能删这份清单（写保护、回收站预检、没有正在写的标记）。只读。
    fn check_delete(self: &Arc<Self>, targets: &[Target]) -> Option<DeleteRefusalDto> {
        // 刚插上的卡也要认得。
        self.poll_cards();
        let mut locks = self.locks();
        if let Some(code) = targets.iter().find_map(|t| locks.check(&t.path)) {
            return Some(plain(code));
        }
        if self.marks_pending() > 0 {
            return Some(plain(code::MARKS_PENDING));
        }
        recycle::precheck(self.platform.as_ref(), targets)
            .err()
            .map(|r| refusal_dto(&r))
    }

    /// 删除确认框的内容。不修改任何东西。
    pub fn preview_delete(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        include_pairs: bool,
    ) -> DeletePreviewDto {
        let planned = match self.plan_delete(generation, ids, include_pairs) {
            Ok(p) => p,
            Err(refused) => {
                return DeletePreviewDto {
                    refused: Some(refused),
                    include_pairs,
                    ..Default::default()
                };
            }
        };
        let refused = self.check_delete(&planned.targets);
        if let Some(r) = &refused {
            tracing::warn!("{}", t!("delete.log.refused", reason = r.message));
        }
        let counts = planned.expectation();
        DeletePreviewDto {
            refused,
            files: counts.files,
            sidecars: counts.sidecars,
            bytes: counts.bytes,
            token: counts.token,
            pair_extra: planned.pair_extra,
            include_pairs,
            ignored: planned.ignored,
            items: planned
                .targets
                .iter()
                .zip(&planned.ids)
                .map(|(t, id)| DeleteItemDto {
                    id: *id,
                    path: t.rel.clone(),
                    name: t.name.clone(),
                    kind: t.kind.as_str(),
                    size: t.size,
                    role: role_code(t.role),
                })
                .collect(),
        }
    }

    /// 执行删除（移到回收站）。从头重算并重做全部检查；`expected` 是确认框里的数量。
    /// 调用方应放在后台线程：要读被删文件的内容。
    pub fn delete_files(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        include_pairs: bool,
        expected: DeleteExpectation,
    ) -> Result<DeleteResultDto, DeleteRefusalDto> {
        // 和打标写入互斥。
        let _files = lock(&self.marks.files);
        let result = self.delete_locked(generation, ids, include_pairs, expected);
        if let Err(r) = &result {
            tracing::warn!("{}", t!("delete.log.refused", reason = r.message));
        }
        result
    }

    fn delete_locked(
        self: &Arc<Self>,
        generation: u64,
        ids: &[u64],
        include_pairs: bool,
        expected: DeleteExpectation,
    ) -> Result<DeleteResultDto, DeleteRefusalDto> {
        let planned = self.plan_delete(generation, ids, include_pairs)?;
        if planned.expectation() != expected {
            return Err(plain(code::CHANGED_SINCE_PREVIEW));
        }
        if let Some(refused) = self.check_delete(&planned.targets) {
            return Err(refused);
        }
        let records = match self.load_records() {
            Ok(r) => Some(r),
            Err(e) => {
                // 照常删，只是认不出哪些是备份过的（下次插卡算新素材）。
                tracing::warn!("{}", t!("class.log.index_error", error = e));
                None
            }
        };
        let roots = self.mark_roots();
        // 每个文件动手前再查（删的过程中可能开始了拷贝或插上了卡）：正在进行的任务每次
        // 现查；素材卡的情况每个目录查一次，最多隔几秒重新认一遍卡。
        let mut cards = self.locks();
        let mut looked = Instant::now();
        let mut locked = |path: &Path| {
            let job = lock(&self.job)
                .as_ref()
                .is_some_and(|j| write_lock::overlaps(path, &j.folders));
            if job {
                return Some(write_lock::code::JOB);
            }
            if looked.elapsed() > RECHECK_CARDS {
                self.poll_cards();
                cards = self.locks();
                looked = Instant::now();
            }
            cards.check(path)
        };
        let report = Deletion {
            platform: self.platform.as_ref(),
            data_dir: &self.paths.data_dir,
            storage_roots: &roots,
            records: records.as_deref(),
            locked: &mut locked,
        }
        .run(&planned.targets)
        .map_err(|r| refusal_dto(&r))?;

        let mut out = DeleteResultDto {
            deleted: report.count(Status::Deleted),
            aborted: report.aborted,
            culled: report.culled,
            record_failures: report.record_failures,
            ..Default::default()
        };
        let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
        for item in &report.items {
            if item.status == Status::Deleted {
                out.deleted_bytes += item.size;
                if item.role != Role::Sidecar {
                    out.deleted_paths.push(item.rel.clone());
                }
                if let Some(dir) = item.path.parent() {
                    dirs.insert(dir.to_path_buf());
                }
            } else {
                out.problems.push(DeleteProblemDto {
                    path: item.rel.clone(),
                    name: item.name.clone(),
                    status: if item.status == Status::Kept {
                        "kept"
                    } else {
                        "failed"
                    },
                    code: item.code,
                    message: item.message(),
                });
            }
        }
        if !dirs.is_empty() {
            // 备份对比和清卡判断马上按新情况来。
            self.after_file_changes(&dirs.into_iter().collect::<Vec<_>>());
        }
        Ok(out)
    }
}
