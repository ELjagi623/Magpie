//! P11 验收 7（R15.16）：后台分析有进度和预计剩余时间、可以取消；取消后已完成的结果
//! 保留，再次运行只分析剩下的；分析前后所有图片的哈希不变；分析期间文件变了不记结果。
//! 全部用临时目录里的合成照片。

mod p11_common;

use std::fs;

use cardcopy_core::browse::catalog::Catalog;
use cardcopy_core::focus::runner::{self, CHANGED, Control, Task};

use p11_common::{flat, hash_all, photo, task, wanted, write_jpeg};

fn folder(dir: &std::path::Path, n: usize) -> Vec<Task> {
    let mut tasks = Vec::new();
    for i in 0..n {
        let work = if i == 0 {
            flat()
        } else {
            photo(i as u64, (i % 4) as f32)
        };
        let path = write_jpeg(dir, &format!("IMG_{i:03}.JPG"), &work);
        tasks.push(task(i as u64, &path));
    }
    // 视频和别的文件不该交给分析（服务层过滤）；放在目录里核对它们也一个字节没变。
    fs::write(dir.join("CLIP.MOV"), vec![7u8; 4096]).unwrap();
    fs::write(dir.join("notes.txt"), b"x").unwrap();
    tasks
}

#[test]
fn cancel_keeps_finished_results_and_rerun_does_only_the_rest() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("shoot");
    let tasks = folder(&dir, 10);
    let hashes = hash_all(&dir);
    let catalog = Catalog::new(&tmp.path().join("data"));

    // 第一次：第一批进度到了就取消。
    let control = Control::default();
    let mut reports = Vec::new();
    let first = runner::run(&tasks, 1, &control, &catalog, &mut |p| {
        reports.push((p.done, p.total, p.eta, p.batch.len()));
        control.cancel();
    });
    assert!(first.cancelled, "{first:?}");
    assert!(first.done >= 1 && first.done < tasks.len(), "{first:?}");
    let (done, total, eta, batch) = reports[0];
    assert_eq!(total, tasks.len());
    assert!(done >= 1 && batch >= 1);
    assert!(eta.is_some(), "做完一张后就有预计剩余时间");
    let saved = catalog.focus_get(&wanted(&tasks));
    assert_eq!(saved.len(), first.done, "取消前做完的都留着");

    // 第二次：只分析剩下的，全部做完。
    let rest: Vec<Task> = tasks
        .iter()
        .filter(|t| !saved.contains_key(&t.key))
        .cloned()
        .collect();
    assert_eq!(rest.len(), tasks.len() - first.done);
    let mut last = (0, 0);
    let second = runner::run(&rest, 2, &Control::default(), &catalog, &mut |p| {
        assert!(p.done >= last.0, "进度只增不减");
        last = (p.done, p.total);
    });
    assert!(!second.cancelled);
    assert_eq!((second.done, second.total), (rest.len(), rest.len()));
    assert_eq!(last, (rest.len(), rest.len()));
    assert_eq!(catalog.focus_get(&wanted(&tasks)).len(), tasks.len());
    // 均匀灰的那张是「无法判断」，照样记下（再分析也一样）。
    let all = catalog.focus_get(&wanted(&tasks));
    assert!(all[&tasks[0].key].unsure.is_some());

    assert_eq!(hash_all(&dir), hashes, "分析不改任何文件");
}

#[test]
fn throttled_runs_finish_and_changed_files_are_not_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("shoot");
    let mut tasks = folder(&dir, 4);
    let catalog = Catalog::new(&tmp.path().join("data"));
    // 第 2 张在列出来以后被改了（大小不同）。
    tasks[2].size += 1;
    let control = Control::default();
    control.set_throttled(true);
    let mut failures = Vec::new();
    let summary = runner::run(&tasks, 4, &control, &catalog, &mut |p| {
        for f in p.batch {
            if let Some((code, _)) = &f.failure {
                failures.push((f.id, *code));
            }
        }
    });
    assert_eq!((summary.done, summary.failed), (4, 1));
    assert_eq!(failures, [(2, CHANGED)]);
    let saved = catalog.focus_get(&wanted(&tasks));
    assert_eq!(saved.len(), 3);
    assert!(!saved.contains_key(&tasks[2].key));
    // 不存在的文件：读不了，不记。
    let gone = Task {
        path: dir.join("missing.jpg"),
        key: "missing".into(),
        ..tasks[1].clone()
    };
    let summary = runner::run(&[gone], 1, &Control::default(), &catalog, &mut |_| {});
    assert_eq!(summary.failed, 1);
}
