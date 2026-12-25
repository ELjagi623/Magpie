//! 清卡依据（第二轮 P5）：一次插卡里确认过什么，以及卡上每个文件现在算哪一类。
//!
//! # 「已备份（显示）」和「可清除（依据）」不是一回事
//!
//! [`crate::classify`] 的「已备份 / 疑似 / 新素材 / 删过」来自快速指纹、拷贝记录和拍摄
//! 信息，**只用于显示和决定拷什么**。能不能清除只看这里：
//!
//! 卡上一个文件**可清除**，只有两种情形：
//! 1. **已确认**：本次插卡里有一条 [`Confirmation`]——卡上这个文件和某个本地文件**两侧
//!    完整内容都实际读过**（本地绕过缓存）、哈希一致。来源只有两个：本次插卡里的拷贝并
//!    校验（[`crate::import::FileEntry::confirmed`]），或完整核实（[`crate::verify`]）。
//!    并且此刻卡上文件的大小、修改时间没变，**那个本地文件此刻还在、没动过、不是卡上的
//!    东西**（[`crate::localcopy`]）。
//! 2. **选片里删掉的**：删除记录对得上这个卡文件，并且**用户为这次清卡单独勾选**。
//!    这是唯一不要求本地副本的放行方式（R3.10）。
//!
//! 分类结果、拷贝记录、快速指纹、续传日志、以往插卡的任何结论，单独都不能让文件可清除。
//! 其余一切素材（含不认识的文件）都算**没有确认备份**：删除模式把它们留在卡上，快速格式化
//! 提示数量并要求用户明确确认（R7.2）；相机管理文件和系统项不计入（R7.3）。
//!
//! # 生命周期
//!
//! [`SessionBasis`] 属于一次插卡：它记着那次插卡的卡对象（带卡会话号和介质变化计数）。
//! 拔卡、换介质后会话结束，这份依据整个作废，插回同一张卡也要重新来过。
//!
//! 用户在最近一次拷贝里主动选「本次不拷」的文件（分组设为不拷、不认识的文件本次不拷）
//! 一律算没有确认备份（R7.2），除非本次插卡里确实用本软件拷过它；核实不能推翻用户的这个选择。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use cardcopy_platform::Platform;

use crate::Result;
use crate::card::Card;
use crate::classify::{Category, Classification, reason};
use crate::config::HashAlgorithm;
use crate::grouping::AnalyzedFile;
use crate::import::{FileAction, ImportReport};
use crate::localcopy::{CardGuard, LocalCopy};
use crate::quickkey::QuickKey;
use crate::records::CulledProof;
use crate::scan::{ExcludeCategory, ScanRules, SourceFile, exclude_code, join_rel, scan_card};
use crate::verify::{Verification, VerifyFailure, VerifyItem};

use super::UnconfirmedKind;

/// 确认是怎么来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmSource {
    /// 本次插卡里拷贝并校验过。
    Copied,
    /// 以前备份的，本次插卡里完整核实过。
    Verified,
}

/// 本次插卡里确认过的一对「卡上文件 ↔ 本地文件」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    /// 卡上相对路径。
    pub rel: String,
    /// 确认时卡上文件的大小和修改时间。
    pub size: u64,
    pub modified: SystemTime,
    /// 两侧一致的完整哈希。
    pub hash: String,
    pub alg: HashAlgorithm,
    pub source: ConfirmSource,
    /// 确认时本地文件的样子。
    pub local: LocalCopy,
}

/// 本次插卡里最近一次拷贝任务的状态。
#[derive(Debug, Clone, Default)]
pub enum CopyState {
    /// 这次插卡里没有开过拷贝任务。
    #[default]
    None,
    /// 开始了，但没有跑完（进行中、取消、出错中止）。
    Unfinished,
    /// 跑完了（不一定全部通过）。
    Finished(Arc<ImportReport>),
}

/// 一次插卡的清卡依据。
#[derive(Debug, Clone)]
pub struct SessionBasis {
    card: Card,
    copy: CopyState,
    confirmed: BTreeMap<String, Vec<Confirmation>>,
    verify_failed: BTreeMap<String, VerifyFailure>,
    rule_sets: Vec<ScanRules>,
}

impl SessionBasis {
    pub fn new(card: Card) -> Self {
        SessionBasis {
            card,
            copy: CopyState::None,
            confirmed: BTreeMap::new(),
            verify_failed: BTreeMap::new(),
            rule_sets: Vec::new(),
        }
    }

    /// 只有一次拷贝可依据时的清卡依据。
    pub fn from_report(report: &ImportReport) -> Self {
        let mut basis = SessionBasis::new(report.card.clone());
        basis.finish_copy(report.clone());
        basis
    }

    pub fn card(&self) -> &Card {
        &self.card
    }

    pub fn copy_state(&self) -> &CopyState {
        &self.copy
    }

    /// 最近一次跑完的拷贝报告。
    pub fn report(&self) -> Option<&ImportReport> {
        match &self.copy {
            CopyState::Finished(r) => Some(r),
            _ => None,
        }
    }

    /// 开始一个拷贝任务：它跑完之前不能清卡。返回原来的状态，任务根本没做任何事时
    /// 用 [`SessionBasis::set_copy_state`] 放回去。
    pub fn begin_copy(&mut self) -> CopyState {
        std::mem::replace(&mut self.copy, CopyState::Unfinished)
    }

    pub fn set_copy_state(&mut self, state: CopyState) {
        self.copy = state;
    }

    pub fn finish_copy(&mut self, report: ImportReport) {
        self.add_rules(&report.scan_rules);
        let confirmations: Vec<Confirmation> = report_confirmations(&report).collect();
        for c in confirmations {
            self.verify_failed.remove(&c.rel);
            self.add(c);
        }
        self.copy = CopyState::Finished(Arc::new(report));
    }

    /// 记下完整核实的结果。`rules` 是决定「哪些算素材」时用的规则。
    pub fn record_verification(&mut self, result: &Verification, rules: &ScanRules) {
        if result.card_session_id != self.card.session_id() {
            return;
        }
        self.add_rules(rules);
        for c in &result.confirmed {
            self.verify_failed.remove(&c.rel);
            self.add(c.clone());
        }
        for f in &result.failed {
            // 读出来发现内容不同：以前对这份本地文件的确认也不能再算数。
            if let Some(list) = self.confirmed.get_mut(&f.rel) {
                list.retain(|c| !f.differing.contains(&c.local.path));
                if list.is_empty() {
                    self.confirmed.remove(&f.rel);
                }
            }
            self.verify_failed.insert(f.rel.clone(), f.clone());
        }
    }

    fn add(&mut self, c: Confirmation) {
        let list = self.confirmed.entry(c.rel.clone()).or_default();
        // 同一个本地文件只留最新的一条；拷贝来源不被后来的核实改写成「之前备份」。
        let copied = c.source == ConfirmSource::Copied
            || list.iter().any(|old| {
                old.local.path == c.local.path
                    && old.source == ConfirmSource::Copied
                    && (old.size, old.modified) == (c.size, c.modified)
            });
        list.retain(|old| old.local.path != c.local.path);
        list.push(Confirmation {
            source: if copied {
                ConfirmSource::Copied
            } else {
                ConfirmSource::Verified
            },
            ..c
        });
    }

    pub fn add_rules(&mut self, rules: &ScanRules) {
        if !self.rule_sets.contains(rules) {
            self.rule_sets.push(rules.clone());
        }
    }

    pub fn rule_sets(&self) -> &[ScanRules] {
        &self.rule_sets
    }

    pub fn confirmations(&self, rel: &str) -> &[Confirmation] {
        self.confirmed.get(rel).map_or(&[], Vec::as_slice)
    }

    /// 本次插卡里有没有确认过任何文件。
    pub fn has_confirmations(&self) -> bool {
        !self.confirmed.is_empty()
    }

    pub fn verify_failure(&self, rel: &str) -> Option<&VerifyFailure> {
        self.verify_failed.get(rel)
    }

    /// 本软件打过标记的本地文件（分类原因是 [`reason::BACKED_UP_MARKED`]）是例外：改写会
    /// 让改写前的确认失效，这不算「本地文件被人动过」（R3.9）——前提是那份文件现在仍然
    /// 正是本软件最近一次写成的样子。这只影响显示；那条旧确认照样不能作清卡依据，要
    /// 重新完整核实。
    ///
    /// 按本次插卡里的确认和核实结果修正分类的**显示**（也决定「只拷新素材」拷什么）：
    /// 核实通过、且那份本地文件仍在分类匹配里、**此刻还在没动过**（和清卡用同一个
    /// [`CardGuard::still_there`]，只看元数据，R3.6）的显示「已备份」；本次读过的那份
    /// 现在不在了或动过、又没有别的仍然有效的确认时，不再显示「已备份」；读出来内容
    /// 不同的降为「疑似（内容不一致）」；其它没通过的不再显示「已备份」。清卡资格不看
    /// 这里。
    pub fn annotate(
        &self,
        classification: &Classification,
        platform: &dyn Platform,
    ) -> Classification {
        let key = |p: &std::path::Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
        let guard = CardGuard::new(&self.card, platform);
        let mut out = classification.clone();
        for class in &mut out.files {
            if !matches!(
                class.category,
                Category::BackedUp | Category::SuspectUnverified
            ) {
                continue;
            }
            let matches: Vec<String> = class.matches.iter().map(|m| key(&m.path)).collect();
            let card_file = join_rel(&self.card.root, &class.rel);
            let (mut intact, mut stale) = (false, false);
            for c in self.confirmations(&class.rel) {
                if c.size != class.size || !matches.contains(&key(&c.local.path)) {
                    continue;
                }
                match guard.still_there(&c.local, &card_file) {
                    Ok(()) => intact = true,
                    Err(_) => stale = true,
                }
            }
            if intact {
                if class.category != Category::BackedUp {
                    class.category = Category::BackedUp;
                    class.reason = reason::VERIFIED;
                }
                continue;
            }
            let by_marks = class.reason == reason::BACKED_UP_MARKED;
            let still_marked = by_marks
                && class.matches.iter().any(|m| {
                    guard
                        .inspect(&m.path, &card_file)
                        .is_ok_and(|now| m.marked == Some((now.size, i64_nanos(now.modified))))
                });
            // R3.6：认出来以后又被动过（或不在了）的，不能继续显示「已备份」。
            if ((stale && !by_marks) || (by_marks && !still_marked))
                && class.category == Category::BackedUp
            {
                class.category = Category::SuspectUnverified;
                class.reason = reason::LOCAL_CHANGED;
            }
            let Some(failure) = self
                .verify_failure(&class.rel)
                .filter(|f| f.size == class.size)
            else {
                continue;
            };
            let covered = |paths: &[PathBuf]| {
                let paths: Vec<String> = paths.iter().map(|p| key(p)).collect();
                matches.iter().all(|m| paths.contains(m))
            };
            if covered(&failure.differing) {
                class.category = Category::SuspectDiffers;
                class.reason = reason::VERIFY_DIFFERS;
            } else if covered(&failure.tried) {
                class.category = Category::SuspectUnverified;
                class.reason = reason::VERIFY_FAILED;
            }
        }
        out
    }
}

fn i64_nanos(t: SystemTime) -> i64 {
    crate::journal::mtime_ns(t) as i64
}

fn report_confirmations(report: &ImportReport) -> impl Iterator<Item = Confirmation> + '_ {
    report
        .entries
        .iter()
        .filter(|e| e.verified && e.action != FileAction::Failed)
        .filter_map(|e| {
            Some(Confirmation {
                rel: e.source.clone(),
                size: e.size,
                modified: e.modified,
                hash: e.hash.clone()?,
                alg: report.hash_algorithm,
                source: ConfirmSource::Copied,
                local: e.confirmed.clone()?,
            })
        })
}

/// 分类结果里和清卡有关的部分：给没确认的文件说明原因，并认出「选片里删掉的」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHint {
    pub size: u64,
    pub modified: SystemTime,
    pub category: Category,
    pub quick: Option<QuickKey>,
    /// 「选片里删掉的」能作清卡依据时的内容证明（见 [`crate::classify::FileClass`]）。
    pub culled: Option<CulledProof>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints(HashMap<String, FileHint>);

impl Hints {
    /// `files` 是分类时用的分析结果（与 `classification.files` 对应）。
    pub fn new(classification: &Classification, files: &[AnalyzedFile]) -> Hints {
        let categories: HashMap<&str, (Category, &Option<CulledProof>)> = classification
            .files
            .iter()
            .map(|f| (f.rel.as_str(), (f.category, &f.culled)))
            .collect();
        Hints(
            files
                .iter()
                .filter_map(|f| {
                    let (category, culled) = *categories.get(f.rel.as_str())?;
                    Some((
                        f.rel.clone(),
                        FileHint {
                            size: f.size,
                            modified: f.modified,
                            category,
                            quick: f.info.quick_key.filter(|k| k.size == f.size),
                            culled: culled.clone(),
                        },
                    ))
                })
                .collect(),
        )
    }

    fn get(&self, rel: &str) -> Option<&FileHint> {
        self.0.get(rel)
    }
}

/// 卡上一个素材此刻的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// 可清除。`copies` 是此刻确实还在、没动过的本地副本。
    Confirmed {
        source: ConfirmSource,
        copies: Vec<Confirmation>,
    },
    /// 选片里删掉的：用户单独勾选后才可清除；执行时完整读卡核对 `proof`。
    Culled { quick: QuickKey, proof: CulledProof },
    /// 没有确认备份：删除模式保留，格式化要用户明确确认。
    Blocked(UnconfirmedKind),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssessedFile {
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, Default)]
pub struct Assessment {
    /// 卡上全部需要确认的文件（素材和不认识的），按路径排序。
    pub files: Vec<AssessedFile>,
    /// 本次确认过、现在卡上却找不到的。
    pub missing: Vec<String>,
    /// 相机管理文件（不阻止清卡）。
    pub management_files: usize,
    pub management_bytes: u64,
}

/// 扫描卡：任何一套规则认为需要确认的文件都算（拷贝时和现在的设置取更严的）。
/// 返回（需要确认的文件, 管理文件数, 管理文件字节数）。
pub(super) fn scan_required(
    card: &Card,
    rule_sets: &[ScanRules],
) -> Result<(BTreeMap<String, SourceFile>, usize, u64)> {
    let mut required = BTreeMap::new();
    let mut management: BTreeMap<String, u64> = BTreeMap::new();
    for rules in rule_sets {
        for file in scan_card(&card.root, rules)?.files {
            if file.is_copyable() {
                required.insert(file.rel.clone(), file);
            } else {
                management.insert(file.rel, file.size);
            }
        }
    }
    management.retain(|rel, _| !required.contains_key(rel));
    let bytes = management.values().sum();
    Ok((required, management.len(), bytes))
}

/// 用户在最近一次拷贝里主动不拷的文件。
fn user_skips(report: Option<&ImportReport>) -> HashMap<&str, UnconfirmedKind> {
    report
        .into_iter()
        .flat_map(|r| &r.excluded)
        .filter_map(|x| {
            let kind = match x.category {
                ExcludeCategory::GroupSkipped => UnconfirmedKind::GroupSkipped,
                ExcludeCategory::UnknownSkipped => UnconfirmedKind::UnknownSkipped,
                _ => return None,
            };
            Some((x.rel.as_str(), kind))
        })
        .collect()
}

fn kind_of_category(category: Category) -> UnconfirmedKind {
    match category {
        Category::BackedUp => UnconfirmedKind::NotVerified,
        Category::SuspectUnverified => UnconfirmedKind::SuspectUnverified,
        Category::SuspectDiffers => UnconfirmedKind::SuspectDiffers,
        Category::Culled => UnconfirmedKind::Culled,
        // 以前拷过但现在找不到：电脑上没有它，和新素材一样算没有备份。
        Category::CopiedBefore | Category::New => UnconfirmedKind::NewNotCopied,
    }
}

fn kind_of_scope(code: &str) -> Option<UnconfirmedKind> {
    Some(match code {
        exclude_code::SCOPE_BACKED_UP => UnconfirmedKind::NotVerified,
        exclude_code::SCOPE_SUSPECT_UNVERIFIED => UnconfirmedKind::SuspectUnverified,
        exclude_code::SCOPE_SUSPECT_DIFFERS => UnconfirmedKind::SuspectDiffers,
        exclude_code::SCOPE_CULLED => UnconfirmedKind::Culled,
        exclude_code::SCOPE_COPIED_BEFORE | exclude_code::SCOPE_DATE => {
            UnconfirmedKind::NewNotCopied
        }
        _ => return None,
    })
}

/// 按整张卡逐个判断（R7）。只读：扫描卡、查本地副本的元数据。
pub fn assess(
    basis: &SessionBasis,
    hints: &Hints,
    rule_sets: &[ScanRules],
    platform: &dyn Platform,
) -> Result<Assessment> {
    let (required, management_files, management_bytes) = scan_required(&basis.card, rule_sets)?;
    let guard = CardGuard::new(&basis.card, platform);
    let report = basis.report();
    let skips = user_skips(report);
    let failed: HashSet<&str> = report
        .into_iter()
        .flat_map(|r| r.failures.iter().map(|f| f.source.as_str()))
        .collect();
    let scoped: HashMap<&str, UnconfirmedKind> = report
        .into_iter()
        .flat_map(|r| &r.excluded)
        .filter_map(|x| Some((x.rel.as_str(), kind_of_scope(x.reason_code)?)))
        .collect();
    let entries: HashMap<&str, (u64, SystemTime)> = report
        .into_iter()
        .flat_map(|r| &r.entries)
        .filter(|e| e.verified)
        .map(|e| (e.source.as_str(), (e.size, e.modified)))
        .collect();

    let mut files = Vec::with_capacity(required.len());
    for (rel, f) in &required {
        let stat = (f.size, f.modified);
        let all = basis.confirmations(rel);
        let same: Vec<&Confirmation> = all
            .iter()
            .filter(|c| (c.size, c.modified) == stat)
            .collect();
        let intact: Vec<Confirmation> = same
            .iter()
            .filter(|c| guard.still_there(&c.local, &f.path).is_ok())
            .map(|c| (*c).clone())
            .collect();
        let copied = intact.iter().any(|c| c.source == ConfirmSource::Copied);
        let skip = skips.get(rel.as_str()).copied();
        let hint = hints.get(rel).filter(|h| (h.size, h.modified) == stat);
        // 删除记录缺完整哈希等信息时没有证明，下面按「未确认」阻止。
        let culled = hint
            .filter(|h| h.category == Category::Culled)
            .and_then(|h| Some((h.quick?, h.culled.clone()?)));
        let failure = basis
            .verify_failure(rel)
            .filter(|x| (x.size, x.modified) == stat);

        let blocked = Verdict::Blocked;
        let verdict = if !intact.is_empty() && (skip.is_none() || copied) {
            Verdict::Confirmed {
                source: if copied {
                    ConfirmSource::Copied
                } else {
                    ConfirmSource::Verified
                },
                copies: intact,
            }
        } else if let Some(kind) = skip {
            blocked(kind)
        } else if failed.contains(rel.as_str()) {
            blocked(UnconfirmedKind::CopyFailed)
        } else if (!all.is_empty() && same.is_empty())
            || entries.get(rel.as_str()).is_some_and(|e| *e != stat)
        {
            blocked(UnconfirmedKind::Changed)
        } else if let Some((quick, proof)) = culled {
            Verdict::Culled { quick, proof }
        } else if !same.is_empty() {
            blocked(UnconfirmedKind::LocalGone)
        } else if failure.is_some() {
            blocked(UnconfirmedKind::VerifyFailed)
        } else if let Some(h) = hint {
            blocked(match kind_of_category(h.category) {
                // 删除记录对得上但缺内容证明，或卡上文件的指纹读不出来：当作没确认。
                UnconfirmedKind::Culled => UnconfirmedKind::NotVerified,
                kind => kind,
            })
        } else if let Some(kind) = scoped.get(rel.as_str()) {
            blocked(match kind {
                UnconfirmedKind::Culled => UnconfirmedKind::NotVerified,
                kind => *kind,
            })
        } else if entries.contains_key(rel.as_str()) {
            blocked(UnconfirmedKind::NotVerified)
        } else {
            blocked(UnconfirmedKind::Added)
        };
        files.push(AssessedFile {
            rel: rel.clone(),
            path: f.path.clone(),
            size: f.size,
            modified: f.modified,
            verdict,
        });
    }

    let expected: BTreeSet<&str> = basis
        .confirmed
        .keys()
        .map(String::as_str)
        .chain(entries.keys().copied())
        .collect();
    let missing = expected
        .into_iter()
        .filter(|rel| !required.contains_key(*rel))
        .map(str::to_string)
        .collect();
    Ok(Assessment {
        files,
        missing,
        management_files,
        management_bytes,
    })
}

/// 还有哪些文件需要完整核实：有可比对的本地文件、本次插卡里还没有仍然有效的确认。
///
/// 拿来比对的本地文件有两个来源：分类结果里快速指纹一致的（当前存储根目录内），和本次
/// 插卡里拷贝写到的目标（例如靠续传日志沿用、这次没重读的）。内容已知不同的（「疑似
/// （内容不一致）」）不在其中。试过没通过的，除非有了新的候选或 `retry`，不再重复读。
pub fn pending_verification(
    basis: &SessionBasis,
    classification: Option<&Classification>,
    files: &[AnalyzedFile],
    platform: &dyn Platform,
    retry: bool,
) -> Vec<VerifyItem> {
    let card = basis.card();
    let guard = CardGuard::new(card, platform);
    let skips = user_skips(basis.report());

    let mut wanted: BTreeMap<String, (u64, SystemTime, Vec<PathBuf>)> = BTreeMap::new();
    if let Some(report) = basis.report() {
        for e in &report.entries {
            if let (true, Some(dest), Some(target)) =
                (e.verified, &e.dest, report.targets.get(e.target))
            {
                wanted.insert(
                    e.source.clone(),
                    (e.size, e.modified, vec![join_rel(target, dest)]),
                );
            }
        }
    }
    if let Some(classification) = classification {
        let analyzed: HashMap<&str, &AnalyzedFile> =
            files.iter().map(|f| (f.rel.as_str(), f)).collect();
        for class in &classification.files {
            if !matches!(
                class.category,
                Category::BackedUp | Category::SuspectUnverified
            ) {
                continue;
            }
            let Some(file) = analyzed.get(class.rel.as_str()) else {
                continue;
            };
            let entry = wanted
                .entry(class.rel.clone())
                .or_insert_with(|| (file.size, file.modified, Vec::new()));
            if (entry.0, entry.1) != (file.size, file.modified) {
                *entry = (file.size, file.modified, Vec::new());
            }
            for m in &class.matches {
                if !entry.2.contains(&m.path) {
                    entry.2.push(m.path.clone());
                }
            }
        }
    }

    wanted
        .into_iter()
        .map(|(rel, (size, modified, mut candidates))| {
            // 已经不在了的本地路径没什么可比的（例如刚在选片里删掉的）。
            candidates.retain(|p| p.is_file());
            (rel, (size, modified, candidates))
        })
        .filter(|(rel, (size, modified, candidates))| {
            if candidates.is_empty() || skips.contains_key(rel.as_str()) {
                return false;
            }
            let card_path = join_rel(&card.root, rel);
            let confirmed = basis.confirmations(rel).iter().any(|c| {
                (c.size, c.modified) == (*size, *modified)
                    && guard.still_there(&c.local, &card_path).is_ok()
            });
            let tried = basis.verify_failure(rel).is_some_and(|f| {
                (f.size, f.modified) == (*size, *modified)
                    && candidates.iter().all(|c| f.tried.contains(c))
            });
            !confirmed && (retry || !tried)
        })
        .map(|(rel, (size, modified, candidates))| VerifyItem {
            rel,
            size,
            modified,
            candidates,
            marked: Vec::new(),
        })
        .collect()
}
