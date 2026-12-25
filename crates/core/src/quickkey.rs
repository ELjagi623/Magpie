//! 快速指纹（第二轮 P4）：不读整个文件就能找到「可能是同一份内容」的本地文件。
//!
//! 定义：`quick_key = (大小, BLAKE3(开头 min(64 KB, 大小) 字节 ‖ 结尾 min(64 KB, 大小) 字节))`。
//! 小于 128 KB 的文件两段有重叠，定义不变。
//!
//! 快速指纹相同**不代表**内容相同（中间部分没有读）。它只用来找候选和做界面上的分类；
//! 清卡的依据只能是实际读出两侧完整内容算出的哈希（见 [`crate::clear`]）。

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// 开头和结尾各取这么多字节。
pub const QUICK_SPAN: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QuickKey {
    pub size: u64,
    pub hash: [u8; 32],
}

impl QuickKey {
    pub fn new(size: u64, head: &[u8], tail: &[u8]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(head);
        h.update(tail);
        QuickKey {
            size,
            hash: *h.finalize().as_bytes(),
        }
    }

    /// 指纹部分的十六进制（记录文件里用）。
    pub fn hex(&self) -> String {
        blake3::Hash::from_bytes(self.hash).to_hex().to_string()
    }
}

/// 长度为 `len` 的文件开头（或结尾）那一段应有多长。
pub fn span_len(len: u64) -> usize {
    len.min(QUICK_SPAN as u64) as usize
}

/// 读结尾那一段。必须恰好读满，读不满（文件变短了）返回错误。
pub fn read_tail<R: Read + Seek>(source: &mut R, len: u64) -> io::Result<Vec<u8>> {
    let n = span_len(len);
    let mut tail = vec![0u8; n];
    source.seek(SeekFrom::Start(len - n as u64))?;
    source.read_exact(&mut tail)?;
    Ok(tail)
}

/// 算一个流的快速指纹，返回（指纹, 实际读取字节数）。
pub fn quick_key_from<R: Read + Seek>(source: &mut R, len: u64) -> io::Result<(QuickKey, u64)> {
    let n = span_len(len);
    let mut head = vec![0u8; n];
    source.seek(SeekFrom::Start(0))?;
    source.read_exact(&mut head)?;
    let tail = read_tail(source, len)?;
    Ok((QuickKey::new(len, &head, &tail), 2 * n as u64))
}

/// 算一个文件的快速指纹（只读）。
pub fn quick_key_of_file(path: &Path) -> io::Result<(QuickKey, u64)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    quick_key_from(&mut file, len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn key(data: &[u8]) -> QuickKey {
        quick_key_from(&mut Cursor::new(data), data.len() as u64)
            .unwrap()
            .0
    }

    #[test]
    fn covers_head_and_tail_only() {
        let mut data: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
        let base = key(&data);
        data[200_000] ^= 1;
        assert_eq!(key(&data), base, "中间部分不在指纹里");
        for at in [0, QUICK_SPAN - 1, 400_000 - QUICK_SPAN, 399_999] {
            let mut changed = data.clone();
            changed[at] ^= 1;
            assert_ne!(key(&changed), base, "位置 {at}");
        }
    }

    #[test]
    fn small_and_empty_files_overlap_consistently() {
        assert_eq!(key(b"abc"), QuickKey::new(3, b"abc", b"abc"));
        assert_eq!(key(b""), QuickKey::new(0, b"", b""));
        assert_ne!(key(b"abc"), key(b"abd"));
    }

    #[test]
    fn short_file_is_an_error() {
        let data = vec![1u8; 100];
        assert!(quick_key_from(&mut Cursor::new(&data), 200).is_err());
    }
}
