//! 性能测试素材（第二轮 P4）：一个很大的历史库和一张与它对得上的素材卡。内容完全由
//! 序号决定，每次生成都一样。
//!
//! 文件是带最小 EXIF 的小 JPEG，大小 2–8 KB（同大小的文件很多，对「同大小才读内容」的
//! 筛选来说是偏难的情况）。库里与卡的关系：
//!
//! - 卡上第 0..[`SAME_CONTENT`] 个文件在库里有内容相同的同名副本；
//! - 之后的 [`SAME_NAME`] 个在库里只有同名、内容不同（拍摄时间不同）的文件；
//! - 卡上其余文件库里没有；库的其余部分是无关的填充文件。

use std::fs;
use std::path::Path;

use chrono::{Duration, NaiveDate};

use super::media::{ExifSpec, jpeg};
use crate::{CoreError, Result};

/// 库里与卡内容相同的文件数（卡不够大时按卡的大小）。
pub const SAME_CONTENT: usize = 1000;
/// 库里与卡同名但内容不同的文件数。
pub const SAME_NAME: usize = 500;
/// 库里每个项目文件夹放这么多文件。
pub const PER_FOLDER: usize = 500;

#[derive(Clone, Copy)]
enum Kind {
    Card,
    OtherShot,
    Filler,
}

/// 生成一个文件的内容。
fn content(kind: Kind, i: usize) -> Vec<u8> {
    let (year, tag) = match kind {
        Kind::Card => (2026, 0u8),
        Kind::OtherShot => (2025, 1),
        Kind::Filler => (2024, 2),
    };
    let time = NaiveDate::from_ymd_opt(year, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .expect("valid date")
        + Duration::seconds(i as i64 * 7);
    let mut data = jpeg(&ExifSpec::fuji(
        &time.format("%Y:%m:%d %H:%M:%S").to_string(),
    ));
    let mut seed = blake3::Hasher::new();
    seed.update(&[tag]);
    seed.update(&(i as u64).to_le_bytes());
    let mut stream = seed.finalize_xof();
    let mut pick = [0u8; 8];
    stream.fill(&mut pick);
    let target = 2048 + (u64::from_le_bytes(pick) % 6144) as usize;
    let mut tail = vec![0u8; target.saturating_sub(data.len()).max(16)];
    stream.fill(&mut tail);
    data.extend(tail);
    data
}

/// 卡上第 `i` 个文件的文件名。
fn card_name(i: usize) -> String {
    format!("DSCF{:04}.JPG", i + 1)
}

fn require_empty(dir: &Path) -> Result<()> {
    if dir.exists()
        && fs::read_dir(dir)
            .map_err(|e| CoreError::io(dir, e))?
            .next()
            .is_some()
    {
        return Err(CoreError::InvalidCard(crate::t!(
            "fixture.not_empty",
            path = dir.display(),
        )));
    }
    Ok(())
}

fn write(path: &Path, data: &[u8]) -> Result<()> {
    fs::write(path, data).map_err(|e| CoreError::io(path, e))
}

/// 在空文件夹里生成有 `files` 个照片的素材卡。
pub fn make_perf_card(dir: &Path, files: usize) -> Result<usize> {
    require_empty(dir)?;
    let media = dir.join("DCIM").join("100PERF");
    fs::create_dir_all(&media).map_err(|e| CoreError::io(&media, e))?;
    for i in 0..files {
        write(&media.join(card_name(i)), &content(Kind::Card, i))?;
    }
    Ok(files)
}

/// 在空文件夹里生成有 `files` 个文件的历史库。
pub fn make_perf_library(dir: &Path, files: usize) -> Result<usize> {
    require_empty(dir)?;
    let same = SAME_CONTENT.min(files);
    let renamed = SAME_NAME.min(files - same);
    let mut folder = dir.to_path_buf();
    for k in 0..files {
        if k % PER_FOLDER == 0 {
            folder = dir.join(format!("project {:03}", k / PER_FOLDER));
            fs::create_dir_all(&folder).map_err(|e| CoreError::io(&folder, e))?;
        }
        let (name, data) = if k < same {
            (card_name(k), content(Kind::Card, k))
        } else if k < same + renamed {
            (card_name(k), content(Kind::OtherShot, k))
        } else {
            (format!("LIB{k:06}.JPG"), content(Kind::Filler, k))
        };
        write(&folder.join(name), &data)?;
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_and_card_relate_as_documented() {
        let tmp = tempfile::tempdir().unwrap();
        let card = tmp.path().join("card");
        let library = tmp.path().join("lib");
        make_perf_card(&card, 20).unwrap();
        make_perf_library(&library, 30).unwrap();
        let first = fs::read(card.join("DCIM/100PERF/DSCF0001.JPG")).unwrap();
        assert_eq!(
            fs::read(library.join("project 000/DSCF0001.JPG")).unwrap(),
            first
        );
        assert!((2048..=8192).contains(&first.len()), "{}", first.len());
        assert!(make_perf_card(&card, 1).is_err(), "不往非空文件夹里写");
    }
}
