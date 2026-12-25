//! P11 验收 1–3（R15）：失焦筛查的分数和分档。
//!
//! - `blur_ladder`（真实素材，release）：从 `realcard-small` 取全部 JPG，在工作图上加
//!   σ = 0、1、2、4、8 的高斯模糊。跑法：
//!   `cargo test -p cardcopy-core --release --test r15_focus -- --ignored blur_ladder --nocapture`
//!   （要设 `CARDCOPY_FIXTURES`）。只读素材。
//! - `calibration_table`（同上，只打印）：更细的模糊阶梯和 RAF 预览的分数，标定阈值用。
//! - `dof_and_panning`、`hard_cases`：合成图像（不依赖外部文件）。
//!
//! 人工模糊只能验证流程和单调性，**不能代替真实样张验证准确度**。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cardcopy_core::fixture::focus::{
    dead_leaves, gaussian, motion_horizontal, noisy, paste, squeeze,
};
use cardcopy_core::focus::{
    self, Class, LEVEL_LOOSE, LEVEL_STANDARD, LEVEL_STRICT, Outcome, Work, code, judge,
};
use cardcopy_core::media::MediaKind;

const W: usize = 1600;
const H: usize = 1066;

fn fixtures_dir() -> PathBuf {
    match std::env::var_os("CARDCOPY_FIXTURES") {
        Some(dir) if Path::new(&dir).is_dir() => PathBuf::from(dir),
        _ => panic!("SKIP: 没有设置 CARDCOPY_FIXTURES（指向 .pipeline\\testdata\\fixtures）"),
    }
}

/// `realcard-small` 里某种扩展名的全部文件（按名称排）。
fn real_files(ext: &str) -> Vec<PathBuf> {
    let root = fixtures_dir().join("realcard-small");
    assert!(root.is_dir(), "SKIP: 没有 {}", root.display());
    let mut out = Vec::new();
    let mut pending = vec![root];
    while let Some(dir) = pending.pop() {
        for item in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = item.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn work_of(path: &Path, kind: MediaKind) -> Work {
    match focus::load(path, kind) {
        Ok(loaded) => loaded.work,
        Err(e) => panic!("{}: {e:?}", path.display()),
    }
}

fn outcome(work: &Work) -> Outcome {
    judge(work, "jpeg", (work.width as u32, work.height as u32))
}

fn score(work: &Work) -> f64 {
    outcome(work).score.unwrap()
}

const LADDER: [f32; 5] = [0.0, 1.0, 2.0, 4.0, 8.0];

#[test]
#[ignore = "需要真实素材：设置 CARDCOPY_FIXTURES，用 --release 跑"]
fn blur_ladder() {
    let files = real_files("jpg");
    assert!(files.len() >= 20, "至少要 20 张 JPG，只有 {}", files.len());
    // 每张照片、每个模糊程度：(照片序号, σ, S, 无法判断的原因)。
    let mut rows: Vec<(usize, f32, f64, Option<String>)> = Vec::new();
    for (i, path) in files.iter().enumerate() {
        let work = work_of(path, MediaKind::Jpeg);
        let mut last = f64::INFINITY;
        let mut line = format!("{:<14}", path.file_name().unwrap().to_string_lossy());
        for sigma in LADDER {
            let o = outcome(&gaussian(&work, sigma));
            let s = o.score.unwrap();
            line.push_str(&format!(" σ{sigma}={s:.4}"));
            assert!(
                s < last,
                "{}：σ={sigma} 时 S={s} 没有比上一档 {last} 小",
                path.display()
            );
            last = s;
            rows.push((i, sigma, s, o.unsure.clone()));
        }
        println!("{line}");
    }
    let picked = |level: f64| -> BTreeSet<(usize, u32)> {
        rows.iter()
            .filter(|(_, _, s, unsure)| unsure.is_none() && *s < focus::threshold(level))
            .map(|(i, sigma, _, _)| (*i, (*sigma * 10.0) as u32))
            .collect()
    };
    let (loose, standard, strict) = (
        picked(LEVEL_LOOSE),
        picked(LEVEL_STANDARD),
        picked(LEVEL_STRICT),
    );
    assert!(
        loose.is_subset(&standard) && standard.is_subset(&strict),
        "宽松 ⊆ 标准 ⊆ 严格"
    );
    // 模糊了的不会因为「无法判断」逃掉，也不会漏掉。
    for (i, sigma, s, unsure) in &rows {
        if *sigma >= 4.0 {
            assert!(
                unsure.is_none(),
                "照片 {i} σ={sigma} 判成了无法判断：{unsure:?}"
            );
            assert!(
                loose.contains(&(*i, (*sigma * 10.0) as u32)),
                "宽松漏掉了照片 {i} σ={sigma}（S={s}）"
            );
        }
        if *sigma >= 2.0 {
            assert!(
                strict.contains(&(*i, (*sigma * 10.0) as u32)),
                "严格漏掉了照片 {i} σ={sigma}（S={s}）"
            );
        }
    }
    // 复核排序（S 从低到高）：同一张照片模糊越重越靠前。
    let mut order: Vec<&(usize, f32, f64, Option<String>)> = rows.iter().collect();
    order.sort_by(|a, b| a.2.total_cmp(&b.2));
    for i in 0..files.len() {
        let places: Vec<f32> = order.iter().filter(|r| r.0 == i).map(|r| r.1).collect();
        assert_eq!(places, [8.0, 4.0, 2.0, 1.0, 0.0], "照片 {i} 的复核顺序");
    }
    let sharp_flagged = rows
        .iter()
        .filter(|(i, sigma, _, _)| *sigma == 0.0 && standard.contains(&(*i, 0)))
        .count();
    println!(
        "宽松挑出 {}、标准 {}、严格 {}（共 {} 张 × {} 档）；未加模糊的照片被标准档挑出 {} 张",
        loose.len(),
        standard.len(),
        strict.len(),
        files.len(),
        LADDER.len(),
        sharp_flagged
    );
}

#[test]
#[ignore = "标定用：打印分数表。需要真实素材，用 --release 跑"]
fn calibration_table() {
    let sigmas = [0.0f32, 0.5, 0.8, 1.0, 1.5, 2.0, 3.0, 4.0, 8.0];
    let mut by_sigma: Vec<Vec<f64>> = vec![Vec::new(); sigmas.len()];
    for (ext, kind) in [("jpg", MediaKind::Jpeg), ("raf", MediaKind::Raw)] {
        for path in real_files(ext) {
            let loaded = match focus::load(&path, kind) {
                Ok(l) => l,
                Err(e) => {
                    println!("{}: {e:?}", path.display());
                    continue;
                }
            };
            let mut line = format!(
                "{:<14} {:>4}x{:<4}",
                path.file_name().unwrap().to_string_lossy(),
                loaded.size.0,
                loaded.size.1
            );
            for (k, sigma) in sigmas.iter().enumerate() {
                let o = outcome(&gaussian(&loaded.work, *sigma));
                let m = o.measure.as_ref().unwrap();
                if k == 0 {
                    line.push_str(&format!(
                        " mean={:.2} σn={:.2} σg={:.2} tex={} c={:.1} ns={:.2} {:?} |",
                        m.mean,
                        m.noise,
                        m.noise_global,
                        m.textured,
                        m.top_contrast,
                        m.noise_share,
                        o.unsure
                    ));
                }
                line.push_str(&format!(" {:.3}", o.score.unwrap()));
                if kind == MediaKind::Jpeg {
                    by_sigma[k].push(o.score.unwrap());
                }
            }
            println!("{line}");
        }
    }
    for (k, sigma) in sigmas.iter().enumerate() {
        let v = &mut by_sigma[k];
        v.sort_by(f64::total_cmp);
        println!(
            "σ={sigma}: min={:.4} median={:.4} max={:.4}",
            v[0],
            v[v.len() / 2],
            v[v.len() - 1]
        );
    }
}

// ---------- 合成图像 ----------

fn texture(seed: u64) -> Work {
    dead_leaves(W, H, seed, 20.0, 235.0)
}

#[test]
fn whole_frame_blur_is_soft_and_monotonic() {
    let sharp = texture(1);
    let mut last = f64::INFINITY;
    for sigma in LADDER {
        let o = outcome(&gaussian(&sharp, sigma));
        assert_eq!(o.unsure, None, "σ={sigma}");
        let s = o.score.unwrap();
        assert!(s < last, "σ={sigma}: {s} ≥ {last}");
        last = s;
    }
    assert_eq!(outcome(&sharp).class(LEVEL_STANDARD), Class::Sharp);
    assert_eq!(
        outcome(&gaussian(&sharp, 4.0)).class(LEVEL_LOOSE),
        Class::Soft
    );
    // 亮暗、反差不影响分数（对比度归一化）。
    let dim = squeeze(&sharp, 40.0, 140.0);
    let ratio = score(&dim) / score(&sharp);
    assert!((0.8..1.25).contains(&ratio), "{ratio}");
}

#[test]
fn dof_and_panning() {
    // 浅景深：中间清晰的主体，其余强烈虚化。
    let sharp = texture(2);
    let dof = paste(&gaussian(&sharp, 6.0), &sharp, (0.35, 0.65, 0.3, 0.75));
    let o = outcome(&dof);
    assert_eq!(o.unsure, None);
    assert_eq!(o.class(LEVEL_STANDARD), Class::Sharp, "S={:?}", o.score);
    // 追随拍摄：主体清晰，背景水平拖影。
    let background = motion_horizontal(&texture(3), 41);
    let panning = paste(&background, &sharp, (0.4, 0.62, 0.25, 0.8));
    let o = outcome(&panning);
    assert_eq!(o.unsure, None);
    assert_eq!(o.class(LEVEL_STANDARD), Class::Sharp, "S={:?}", o.score);
    // 对照：整张都虚化的同一画面会被挑出。
    let all = outcome(&gaussian(&sharp, 6.0));
    assert_eq!(all.class(LEVEL_STANDARD), Class::Soft, "S={:?}", all.score);
}

#[test]
fn hard_cases() {
    let cases = [
        (
            "全黑加噪",
            noisy(
                &Work {
                    width: W,
                    height: H,
                    data: vec![8.0; W * H],
                },
                4.0,
                7,
            ),
        ),
        (
            "均匀灰",
            Work {
                width: W,
                height: H,
                data: vec![128.0; W * H],
            },
        ),
        (
            "低对比雾状",
            noisy(&squeeze(&texture(4), 168.0, 176.0), 1.0, 8),
        ),
        (
            "强噪声",
            noisy(&squeeze(&gaussian(&texture(5), 2.0), 90.0, 170.0), 30.0, 9),
        ),
        // 反差够大、但最锐的地方梯度也主要是噪声（暗光高感 + 跑焦）。
        ("高感噪点", noisy(&gaussian(&texture(5), 4.0), 12.0, 11)),
    ];
    for (name, work) in cases {
        let o = outcome(&work);
        assert!(o.unsure.is_some(), "{name}：应为无法判断，S={:?}", o.score);
        for level in [LEVEL_LOOSE, LEVEL_STANDARD, LEVEL_STRICT] {
            assert_eq!(o.class(level), Class::Unsure, "{name}");
        }
        println!("{name}: {:?}", o.unsure);
    }
    // 适度的噪声（正常感光度）不影响判断。
    let o = outcome(&noisy(&texture(6), 2.0, 10));
    assert_eq!(o.unsure, None);
    assert_eq!(o.class(LEVEL_STANDARD), Class::Sharp);
    assert_eq!(
        outcome(&noisy(&squeeze(&texture(4), 168.0, 176.0), 1.0, 8))
            .unsure
            .as_deref(),
        Some(code::FEW_DETAILS)
    );
    assert_eq!(
        outcome(&noisy(&gaussian(&texture(5), 4.0), 12.0, 11))
            .unsure
            .as_deref(),
        Some(code::NOISY)
    );
}
