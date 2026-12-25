//! 服务层：失焦照片筛查（第二轮 P11，R15）。全部在临时目录、合成照片和**模拟回收站**上
//! 进行。

use super::*;
use crate::dto::cull::CullFolderDto;
use crate::dto::focus::{FocusDeletePreviewDto, FocusStartInput};
use crate::dto::marks::MarkItemInput;
use crate::dto::removal::DeleteExpectation;
use cardcopy_core::fixture::focus::{dead_leaves, encode_jpeg, gaussian};
use cardcopy_core::fixture::media::{ExifSpec, raf};
use cardcopy_core::focus::Work;
use cardcopy_platform::identity::real_path;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static REQUEST: AtomicU64 = AtomicU64::new(5000);
const WAIT: Duration = Duration::from_secs(60);

fn photo(seed: u64, sigma: f32) -> Vec<u8> {
    encode_jpeg(
        &gaussian(&dead_leaves(1600, 1066, seed, 20.0, 235.0), sigma),
        92,
    )
}

fn flat() -> Vec<u8> {
    encode_jpeg(
        &Work {
            width: 1600,
            height: 1066,
            data: vec![128.0; 1600 * 1066],
        },
        92,
    )
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

/// `shoot/`：清晰、整张糊掉的几张（其中一张后面标保留、一张打星）、均匀灰（无法判断）、
/// 一对糊掉的 JPEG + RAF（RAF 后面标保留）、一段视频。
fn fill(dir: &Path) {
    write(&dir.join("sharp.jpg"), &photo(1, 0.0));
    write(&dir.join("soft.jpg"), &photo(2, 8.0));
    write(&dir.join("soft_kept.jpg"), &photo(3, 8.0));
    write(&dir.join("soft_rated.jpg"), &photo(4, 8.0));
    write(&dir.join("flat.jpg"), &flat());
    write(&dir.join("PAIR.JPG"), &photo(5, 8.0));
    write(
        &dir.join("PAIR.RAF"),
        &raf(&ExifSpec::fuji("2026:11:27 10:00:00")),
    );
    write(&dir.join("V.MOV"), &[0u8; 2048]);
}

struct Setup {
    e: Env,
    dir: PathBuf,
    folder: CullFolderDto,
}

fn open(e: &Env, path: &str) -> CullFolderDto {
    let request = REQUEST.fetch_add(1, Ordering::SeqCst);
    e.svc.open_folder(path, true, request).unwrap()
}

impl Setup {
    fn new() -> Setup {
        let e = env();
        let bin = e.tmp.path().join("bin");
        e.platform.set_recycle(|r| r.dir = Some(bin));
        let root = real_path(&e.set_root()).unwrap();
        e.svc.set_default_root(root.to_str().unwrap()).unwrap();
        let dir = root.join("shoot");
        fill(&dir);
        let folder = open(&e, "shoot");
        let mut s = Setup { e, dir, folder };
        s.reopen();
        s
    }

    fn reopen(&mut self) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.folder = open(&self.e, "shoot");
            if self.folder.complete && self.folder.entries.iter().all(|e| e.info_ready) {
                return;
            }
            assert!(Instant::now() < deadline, "拍摄信息没读完");
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn id(&self, name: &str) -> u64 {
        self.folder
            .entries
            .iter()
            .find(|x| x.name == name)
            .unwrap_or_else(|| panic!("没有 {name}"))
            .id
    }

    fn ids(&self, names: &[&str]) -> Vec<u64> {
        names.iter().map(|n| self.id(n)).collect()
    }

    fn all(&self) -> Vec<u64> {
        self.folder.entries.iter().map(|e| e.id).collect()
    }

    fn generation(&self) -> u64 {
        self.folder.generation
    }

    /// 分析这些号，等结束事件。
    fn analyze(
        &self,
        ids: Vec<u64>,
        force: bool,
    ) -> (crate::dto::focus::FocusStartDto, Option<Value>) {
        let before = self.e.sink.events(events::FOCUS_FINISHED).len();
        let started = self
            .e
            .svc
            .start_focus(
                self.generation(),
                &FocusStartInput {
                    ids,
                    kinds: "all".into(),
                    force,
                },
            )
            .unwrap();
        if started.queued == 0 {
            return (started, None);
        }
        let deadline = Instant::now() + WAIT;
        loop {
            let finished = self.e.sink.events(events::FOCUS_FINISHED);
            if finished.len() > before {
                return (started, finished.last().cloned());
            }
            assert!(Instant::now() < deadline, "分析没有结束");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn exists(&self, name: &str) -> bool {
        self.dir.join(name).exists()
    }

    fn preview(&self, strictness: f64) -> FocusDeletePreviewDto {
        self.e
            .svc
            .preview_focus_delete(self.generation(), &self.all(), strictness, false)
    }
}

fn expect(p: &FocusDeletePreviewDto) -> DeleteExpectation {
    DeleteExpectation {
        files: p.delete.files,
        sidecars: p.delete.sidecars,
        bytes: p.delete.bytes,
        token: p.delete.token.clone(),
    }
}

/// P11-5、P11-6、P11-7 的服务层部分：分析、结果、保留、已打星视为保留、一键删除、重新
/// 分析后保留仍在。
#[test]
fn r15_focus_delete_flow() {
    let s = Setup::new();
    let (started, finished) = s.analyze(s.all(), false);
    // 视频不参与；RAF（合成文件没有可解的预览）照样分析，结果是无法判断。
    assert_eq!(
        (started.queued, started.already, started.skipped),
        (7, 0, 1)
    );
    let finished = finished.unwrap();
    assert_eq!(finished["cancelled"], false, "{finished}");
    assert_eq!(finished["done"], 7);
    let progress = s.e.sink.events(events::FOCUS_PROGRESS);
    assert!(
        progress.iter().any(|p| p["progress"]["eta_ms"].is_u64()),
        "有预计剩余时间"
    );
    assert!(progress.iter().all(|p| p["generation"] == s.generation()));

    let state = s.e.svc.focus_state(s.generation()).unwrap();
    assert_eq!(state.results.len(), 7);
    assert_eq!(state.thresholds.standard, cardcopy_core::focus::STANDARD);
    assert!(state.running.is_none());
    let result = |name: &str| {
        state
            .results
            .iter()
            .find(|r| r.path == name)
            .unwrap()
            .clone()
    };
    assert!(result("flat.jpg").unsure.is_some());
    assert!(result("flat.jpg").unsure_text.is_some());
    assert!(result("PAIR.RAF").unsure.is_some());
    assert!(result("soft.jpg").score.unwrap() < cardcopy_core::focus::LOOSE);
    assert!(result("sharp.jpg").score.unwrap() > cardcopy_core::focus::STRICT);

    // 已经分析过的不重做。
    let (again, _) = s.analyze(s.all(), false);
    assert_eq!((again.queued, again.already), (0, 7));

    // 保留（K）：soft_kept 和 RAF（让同一次拍摄的 JPEG 也不删）。
    let kept =
        s.e.svc
            .set_focus_keep(
                s.generation(),
                &s.ids(&["soft_kept.jpg", "PAIR.RAF", "V.MOV"]),
                true,
            )
            .unwrap();
    let mut names = kept.kept.clone();
    names.sort();
    assert_eq!(names, ["PAIR.RAF", "soft_kept.jpg"], "视频不标保留");
    // 打星：本软件改写 JPEG，号和分析结果都还在（画面没变）。
    s.e.svc
        .set_marks(
            s.generation(),
            &[MarkItemInput {
                id: s.id("soft_rated.jpg"),
                rating: Some(3),
                label: None,
            }],
        )
        .unwrap();
    assert!(s.e.svc.wait_marks_idle(WAIT));
    let state = s.e.svc.focus_state(s.generation()).unwrap();
    assert!(
        state
            .results
            .iter()
            .any(|r| r.path == "soft_rated.jpg" && r.id == s.id("soft_rated.jpg")),
        "打标后结果仍在"
    );
    let mut kept_now = state.kept.clone();
    kept_now.sort();
    assert_eq!(kept_now, ["PAIR.RAF", "soft_kept.jpg"]);

    // 一键删除：只删 soft.jpg。
    let p = s.preview(cardcopy_core::focus::LEVEL_STANDARD);
    assert_eq!(p.delete.refused, None, "{:?}", p.delete.refused);
    assert_eq!(p.candidates, s.ids(&["soft.jpg"]));
    assert_eq!(
        (p.soft, p.kept, p.marked, p.unsure, p.sharp, p.unanalyzed),
        (4, 2, 1, 2, 1, 0),
        "{p:?}"
    );
    assert_eq!(p.delete.files, 1);
    // 确认框之后又有变化：拒绝，一个都不删。
    let stale =
        s.e.svc
            .delete_focus(
                s.generation(),
                &s.all(),
                cardcopy_core::focus::LEVEL_STANDARD,
                false,
                &s.ids(&["soft.jpg", "soft_kept.jpg"]),
                expect(&p),
            )
            .unwrap_err();
    assert_eq!(stale.code, "focus.refused.changed_since_preview");
    assert!(s.exists("soft.jpg"));
    let done =
        s.e.svc
            .delete_focus(
                s.generation(),
                &s.all(),
                cardcopy_core::focus::LEVEL_STANDARD,
                false,
                &p.candidates,
                expect(&p),
            )
            .unwrap();
    assert_eq!(done.deleted, 1);
    assert_eq!(s.e.platform.recycled.lock().unwrap().len(), 1);
    assert!(!s.exists("soft.jpg"));
    for name in [
        "sharp.jpg",
        "soft_kept.jpg",
        "soft_rated.jpg",
        "flat.jpg",
        "PAIR.JPG",
        "PAIR.RAF",
        "V.MOV",
    ] {
        assert!(s.exists(name), "{name} 应该还在");
    }

    // 什么都不剩可删时拒绝。
    let mut s = s;
    s.reopen();
    let p = s.preview(cardcopy_core::focus::LEVEL_STRICT);
    assert!(p.candidates.is_empty());
    assert_eq!(p.delete.refused.unwrap().code, "focus.refused.nothing");

    // 重新分析后保留仍在。
    let (again, finished) = s.analyze(s.all(), true);
    assert_eq!(again.queued, 6);
    assert_eq!(finished.unwrap()["cancelled"], false);
    let mut kept_now = s.e.svc.focus_state(s.generation()).unwrap().kept;
    kept_now.sort();
    assert_eq!(kept_now, ["PAIR.RAF", "soft_kept.jpg"]);
}

/// 换文件夹时正在进行的分析被取消（不占着盘）；已完成的结果保留，再次运行只做剩下的。
#[test]
fn r15_focus_stops_when_the_folder_closes() {
    let s = Setup::new();
    let other = s.dir.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let started =
        s.e.svc
            .start_focus(
                s.generation(),
                &FocusStartInput {
                    ids: s.all(),
                    kinds: "jpeg".into(),
                    force: false,
                },
            )
            .unwrap();
    assert_eq!((started.queued, started.skipped), (6, 2), "只分析 JPEG");
    // 已经有一次在进行时不能再开始。
    let busy = s.e.svc.start_focus(
        s.generation(),
        &FocusStartInput {
            ids: s.all(),
            kinds: "all".into(),
            force: false,
        },
    );
    assert!(busy.is_err());
    open(&s.e, "other");
    let finished = s.e.sink.wait_for(events::FOCUS_FINISHED, |_| true);
    if finished["cancelled"] == true {
        assert_eq!(finished["reason"], "folder");
    }
    let done = finished["done"].as_u64().unwrap() as usize;
    let mut s = s;
    s.reopen();
    let (again, _) = s.analyze(s.all(), false);
    assert_eq!(again.already, done.min(6));
    assert_eq!(again.queued + again.already, 7);
    // 请求无效。
    assert!(
        s.e.svc
            .start_focus(
                s.generation(),
                &FocusStartInput {
                    ids: s.all(),
                    kinds: "video".into(),
                    force: false,
                },
            )
            .is_err()
    );
}
