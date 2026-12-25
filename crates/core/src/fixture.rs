//! 生成「虚拟卡」测试素材：在一个空文件夹里造出相机卡的目录结构和假文件。

pub mod focus;
pub mod media;
pub mod perf;

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::scan::join_rel;
use crate::{CoreError, Result};

#[derive(Debug, Clone)]
pub struct FakeCardSpec {
    /// 照片数量（每张生成 ARW + JPG，每 5 张带一个 XMP）。
    pub photos: usize,
    pub photo_bytes: usize,
    /// 视频数量（每段生成 MP4 + XML）。
    pub videos: usize,
    pub video_bytes: usize,
    /// 随机内容的种子；不同种子生成的内容不同。
    pub seed: u64,
}

impl Default for FakeCardSpec {
    fn default() -> Self {
        FakeCardSpec {
            photos: 20,
            photo_bytes: 256 * 1024,
            videos: 2,
            video_bytes: 2 * 1024 * 1024,
            seed: 1,
        }
    }
}

/// 在 `dir` 中生成虚拟卡，返回生成的素材文件数（不含系统垃圾目录）。
/// `dir` 必须不存在或为空，避免把假文件混进真实文件夹。
pub fn generate_fake_card(dir: &Path, spec: &FakeCardSpec) -> Result<usize> {
    if dir.exists() {
        let mut it = fs::read_dir(dir).map_err(|e| CoreError::io(dir, e))?;
        if it.next().is_some() {
            return Err(CoreError::InvalidCard(crate::t!(
                "fixture.not_empty",
                path = dir.display()
            )));
        }
    }
    let mut rng = Rng(spec.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut count = 0;
    let put = |rel: &str, len: usize, rng: &mut Rng| -> Result<()> {
        let path = join_rel(dir, rel);
        fs::create_dir_all(path.parent().expect("joined path has a parent"))
            .map_err(|e| CoreError::io(&path, e))?;
        let mut f = fs::File::create(&path).map_err(|e| CoreError::io(&path, e))?;
        let mut chunk = vec![0u8; 64 * 1024];
        let mut left = len;
        while left > 0 {
            let n = left.min(chunk.len());
            rng.fill(&mut chunk[..n]);
            f.write_all(&chunk[..n])
                .map_err(|e| CoreError::io(&path, e))?;
            left -= n;
        }
        Ok(())
    };

    for i in 1..=spec.photos {
        put(
            &format!("DCIM/100TEST/DSC{i:05}.ARW"),
            spec.photo_bytes,
            &mut rng,
        )?;
        put(
            &format!("DCIM/100TEST/DSC{i:05}.JPG"),
            spec.photo_bytes / 4,
            &mut rng,
        )?;
        count += 2;
        if i % 5 == 0 {
            put(&format!("DCIM/100TEST/DSC{i:05}.XMP"), 2048, &mut rng)?;
            count += 1;
        }
    }
    for i in 1..=spec.videos {
        put(
            &format!("PRIVATE/M4ROOT/CLIP/C{i:04}.MP4"),
            spec.video_bytes,
            &mut rng,
        )?;
        put(
            &format!("PRIVATE/M4ROOT/CLIP/C{i:04}M01.XML"),
            4096,
            &mut rng,
        )?;
        count += 2;
    }
    if spec.videos > 0 {
        put("PRIVATE/M4ROOT/MEDIAPRO.XML", 1024, &mut rng)?;
        count += 1;
    }
    // 系统垃圾目录：拷贝时应被跳过。
    put("System Volume Information/IndexerVolumeGuid", 76, &mut rng)?;
    Ok(count)
}

/// xorshift64*：足够做测试数据，不引入随机数依赖。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
}
