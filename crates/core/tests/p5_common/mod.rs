//! P5 测试共用：在 P4 的虚拟卡环境上，插一张模拟读卡器卡，走一遍「分析 → 分类 →
//! 按范围拷贝 → 完整核实 → 整卡清卡判断」。清卡和格式化只发生在临时目录和模拟平台上。
#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use cardcopy_core::card::{Card, detect_cards};
use cardcopy_core::classify::Classification;
use cardcopy_core::clear::{
    ClearMode, ClearPlan, ClearRequest, Count, Evaluation, Hints, SessionBasis, UnconfirmedKind,
    evaluate, pending_verification,
};
use cardcopy_core::config::HashAlgorithm;
use cardcopy_core::grouping::AnalyzedFile;
use cardcopy_core::import::{ImportOptions, ImportReport, run_import};
use cardcopy_core::library::IndexService;
use cardcopy_core::plan::{Assign, UnknownPolicy, scan_for_copy};
use cardcopy_core::scan::{ScanRules, join_rel};
use cardcopy_core::selection::{CopyScope, Selection};
use cardcopy_core::verify::Verification;
use cardcopy_core::verify_backup;
use cardcopy_platform::Platform;
use cardcopy_platform::mock::MockPlatform;

use crate::p4_common::{Env, WAIT, analyze};

pub const SERIAL: u32 = 0x5D50_0005;
pub const NEW_ONLY: CopyScope = CopyScope::NewOnly {
    include_suspect: false,
    include_culled: false,
    include_copied_before: false,
};

/// 一次插卡：卡对象、分析与分类结果、清卡依据。
pub struct Insertion {
    pub card: Card,
    pub files: Vec<AnalyzedFile>,
    pub classes: Classification,
    pub basis: SessionBasis,
}

/// 把环境里的卡目录当成读卡器里的卡插上。
pub fn insert_card(env: &Env) -> Card {
    env.platform
        .insert(MockPlatform::removable(env.card_dir(), "SD", SERIAL));
    detect_cards(&env.platform.list_volumes().unwrap(), &env.cfg)
        .into_iter()
        .next()
        .expect("应识别出卡")
}

impl Insertion {
    /// 还没分析、分类过的一次插卡。
    pub fn empty(card: Card, basis: SessionBasis) -> Insertion {
        Insertion {
            card,
            files: Vec::new(),
            classes: Classification {
                root: None,
                files: Vec::new(),
                incomplete: Vec::new(),
                stats: Default::default(),
            },
            basis,
        }
    }

    pub fn new(env: &Env, index: &IndexService) -> Insertion {
        let card = insert_card(env);
        let basis = SessionBasis::new(card.clone());
        let mut s = Insertion::empty(card, basis);
        s.refresh(env, index);
        s
    }

    /// 重新分析、分类（卡上或本地内容变了之后）。
    pub fn refresh(&mut self, env: &Env, index: &IndexService) {
        assert!(index.wait_settled(WAIT), "{:?}", index.status());
        self.files = analyze(&self.card, &env.cfg, &env.platform);
        self.classes = env.classify_card(&self.card, &self.files, Some(index));
        assert!(self.classes.complete(), "{:?}", self.classes.incomplete);
    }

    pub fn hints(&self) -> Hints {
        Hints::new(&self.classes, &self.files)
    }

    pub fn selection(&self, scope: CopyScope) -> Selection {
        Selection::new(&self.classes, &self.files, scope)
    }

    /// 按范围把整张卡拷进存储根目录下的 `project`（单文件夹）。
    pub fn copy(
        &mut self,
        env: &Env,
        project: &str,
        scope: CopyScope,
        unknown: UnknownPolicy,
    ) -> cardcopy_core::Result<ImportReport> {
        let selection = self.selection(scope);
        let mut opts = ImportOptions::from_config(&env.cfg, env.data());
        opts.unknown_policy = unknown;
        let scan = scan_for_copy(&self.card, &opts.rules, env.platform.as_ref())?;
        // 没有要拷的就到此为止，不建任何文件夹。
        selection.require_any(&scan, &opts.unknown_policy)?;
        let dir = join_rel(&env.storage(), project);
        fs::create_dir_all(&dir).unwrap();
        let plan = scan.into_plan(vec![dir], &opts, |f| {
            selection
                .excludes_source(f)
                .map_or(Assign::Target(0), Assign::OutOfScope)
        })?;
        self.run(env, &plan, &opts)
    }

    pub fn run(
        &mut self,
        env: &Env,
        plan: &cardcopy_core::plan::CopyPlan,
        opts: &ImportOptions,
    ) -> cardcopy_core::Result<ImportReport> {
        let previous = self.basis.begin_copy();
        let result = run_import(
            &self.card,
            plan,
            opts,
            env.platform.as_ref(),
            &mut |_| {},
            &AtomicBool::new(false),
        );
        match &result {
            Ok(report) => self.basis.finish_copy(report.clone()),
            Err(cardcopy_core::CoreError::NothingToCopy(_)) => self.basis.set_copy_state(previous),
            Err(_) => {}
        }
        result
    }

    pub fn pending(&self, env: &Env) -> Vec<cardcopy_core::verify::VerifyItem> {
        pending_verification(
            &self.basis,
            Some(&self.classes),
            &self.files,
            env.platform.as_ref(),
            false,
        )
    }

    /// 完整核实全部待核实的文件并记进清卡依据。
    pub fn verify(&mut self, env: &Env) -> Verification {
        let items = self.pending(env);
        let result = verify_backup(
            &self.card,
            &items,
            HashAlgorithm::Blake3,
            env.platform.as_ref(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        self.basis
            .record_verification(&result, &ScanRules::for_card(&self.card, &env.cfg));
        result
    }

    pub fn evaluate(
        &self,
        env: &Env,
        mode: ClearMode,
        include_culled: bool,
    ) -> cardcopy_core::Result<Evaluation> {
        let hints = self.hints();
        let rules = ScanRules::for_card(&self.card, &env.cfg);
        evaluate(
            &ClearRequest {
                basis: &self.basis,
                hints: &hints,
                current_rules: Some(&rules),
                mode,
                include_culled,
            },
            env.platform.as_ref(),
            &env.cfg,
        )
    }

    pub fn plan(&self, env: &Env, mode: ClearMode, include_culled: bool) -> ClearPlan {
        self.evaluate(env, mode, include_culled)
            .unwrap()
            .decision
            .unwrap_or_else(|r| panic!("应当允许清卡：{r}"))
    }
}

/// 保留原因 → 文件数。
pub fn kept(e: &Evaluation) -> Vec<(UnconfirmedKind, usize)> {
    e.breakdown
        .kept
        .iter()
        .map(|(kind, c)| (*kind, c.files))
        .collect()
}

/// 格式化会清掉没有备份的素材：允许生成计划，但没有用户确认时执行一定被拒绝、什么都不做。
/// 返回还没确认过的计划。
pub fn needs_ack(env: &Env, e: Evaluation) -> ClearPlan {
    let plan = e.decision.expect("备份状态不阻止格式化");
    assert_eq!(plan.mode, ClearMode::QuickFormat);
    let kept: usize = plan.breakdown.kept.iter().map(|(_, c)| c.files).sum();
    assert_eq!(plan.breakdown.unbacked.files, kept);
    assert!(kept > 0 && plan.needs_unbacked_ack());
    let done = env.platform.formatted.lock().unwrap().len();
    let err =
        cardcopy_core::clear::quick_format(&plan, env.platform.as_ref(), &mut env.cfg.clone())
            .unwrap_err();
    assert_eq!(
        err.code(),
        cardcopy_core::clear::code::UNBACKED_ACK_REQUIRED,
        "{err}"
    );
    assert_eq!(env.platform.formatted.lock().unwrap().len(), done);
    plan
}

pub fn files_of(c: Count) -> usize {
    c.files
}

/// 清卡计划里要删的文件。
pub fn planned(plan: &ClearPlan) -> Vec<String> {
    plan.files.iter().map(|f| f.rel.clone()).collect()
}

/// 改掉文件正中间的一个字节：大小和修改时间不变（用 SetFileTime 还原），开头和结尾
/// 64 KB 都不变，所以快速指纹也不变——只有完整读内容才发现得了。文件须大于 128 KB。
pub fn flip_middle_keeping_time(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    let mut data = fs::read(path).unwrap();
    assert!(data.len() > 140 * 1024, "文件要大到中间字节不在快速指纹里");
    let middle = data.len() / 2;
    data[middle] ^= 0xFF;
    // 等一下让文件系统的变化时间一定前进。
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(path, data).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
}

/// 分组拷贝：按拍摄日建议分组，组名依次取 `names`，`skip` 里的组（按时间顺序的下标）
/// 本次不拷。
pub fn grouped_copy(
    env: &Env,
    s: &mut Insertion,
    names: &[&str],
    skip: &[usize],
    scope: CopyScope,
    unknown: UnknownPolicy,
) -> cardcopy_core::Result<ImportReport> {
    use cardcopy_core::grouping::{GroupOp, Grouping, TimeSettings};
    use cardcopy_core::timeline::DisplayTz;

    let selection = s.selection(scope);
    let mut opts = ImportOptions::from_config(&env.cfg, env.data());
    opts.unknown_policy = unknown;
    let ignore = |f: &AnalyzedFile| {
        selection.excludes_analyzed(f) || (f.unknown && opts.unknown_policy != UnknownPolicy::Copy)
    };
    let settings = TimeSettings {
        tz: DisplayTz::parse(Some("+08:00")).unwrap(),
        corrections: Default::default(),
    };
    let mut grouping = Grouping::new(s.files.clone(), settings);
    let ids: Vec<u32> = grouping
        .summaries(&ignore)
        .iter()
        .map(|g| g.group.id)
        .collect();
    assert_eq!(ids.len(), names.len(), "分组数");
    for (n, (&id, name)) in ids.iter().zip(names).enumerate() {
        grouping
            .apply(GroupOp::Rename {
                group: id,
                name: name.to_string(),
            })
            .unwrap();
        if skip.contains(&n) {
            grouping
                .apply(GroupOp::SetSkip {
                    group: id,
                    skip: true,
                })
                .unwrap();
        }
    }
    let scan = scan_for_copy(&s.card, &opts.rules, env.platform.as_ref())?;
    selection.require_any(&scan, &opts.unknown_policy)?;
    let layout = grouping.layout(&env.storage(), &ignore)?;
    for folder in &layout.folders {
        fs::create_dir_all(&folder.target.path).unwrap();
    }
    let targets = layout
        .folders
        .iter()
        .map(|f| f.target.path.clone())
        .collect();
    let plan = scan.into_plan(targets, &opts, |f| {
        selection
            .excludes_source(f)
            .map_or_else(|| layout.assign(&f.rel).unwrap(), Assign::OutOfScope)
    })?;
    s.run(env, &plan, &opts)
}
