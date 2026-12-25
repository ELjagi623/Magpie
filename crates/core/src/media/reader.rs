//! 有界读取：解析拍摄信息时只读文件里需要的几小段，累计不超过 [`READ_BUDGET`]。
//!
//! 开头的 [`HEAD_BYTES`] 字节一次读入并保留（P4 的快速指纹要用它）；之后按需 seek 读取。
//! 任何超出文件末尾、超出预算或读取出错的请求都返回 `None`，解析代码不需要处理越界。

use std::io::{self, Read, Seek, SeekFrom};

/// 每个文件一开始读入的字节数。
pub const HEAD_BYTES: usize = 64 * 1024;
/// 解析一个文件最多读取的字节数（含开头那一段）。
pub const READ_BUDGET: u64 = 256 * 1024;

pub(crate) struct BoundedReader<'a, R: Read + Seek> {
    inner: &'a mut R,
    len: u64,
    head: Vec<u8>,
    bytes_read: u64,
    /// 读取过程中的第一个 I/O 错误（解析代码只看到 `None`，由调用方事后检查）。
    error: Option<io::Error>,
}

impl<'a, R: Read + Seek> BoundedReader<'a, R> {
    /// `len` 是文件长度。读不出开头就返回错误。
    pub fn new(inner: &'a mut R, len: u64) -> io::Result<Self> {
        let want = len.min(HEAD_BYTES as u64) as usize;
        let mut head = vec![0u8; want];
        inner.seek(SeekFrom::Start(0))?;
        let mut filled = 0;
        while filled < want {
            match inner.read(&mut head[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        head.truncate(filled);
        Ok(BoundedReader {
            inner,
            len,
            bytes_read: filled as u64,
            head,
            error: None,
        })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn head(&self) -> &[u8] {
        &self.head
    }

    pub fn into_head(self) -> Vec<u8> {
        self.head
    }

    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    pub fn take_error(&mut self) -> Option<io::Error> {
        self.error.take()
    }

    /// 读一整段 XMP 包用：不计入预算，但长度有上限。
    pub fn read_packet(&mut self, offset: u64, n: u64) -> Option<Vec<u8>> {
        const MAX_PACKET: u64 = 4 * 1024 * 1024;
        let end = offset.checked_add(n)?;
        if n == 0 || n > MAX_PACKET || end > self.len {
            return None;
        }
        let mut buf = vec![0u8; usize::try_from(n).ok()?];
        let read = self
            .inner
            .seek(SeekFrom::Start(offset))
            .and_then(|_| self.inner.read_exact(&mut buf));
        if let Err(e) = read {
            self.error.get_or_insert(e);
            return None;
        }
        Some(buf)
    }

    /// 读 `[offset, offset + n)`，必须完整读到。
    pub fn read(&mut self, offset: u64, n: usize) -> Option<Vec<u8>> {
        let end = offset.checked_add(n as u64)?;
        if end > self.len {
            return None;
        }
        if end <= self.head.len() as u64 {
            return Some(self.head[offset as usize..end as usize].to_vec());
        }
        // 与开头重叠的部分不重复读。
        let mut out = Vec::new();
        let mut from = offset;
        if offset < self.head.len() as u64 {
            out.extend_from_slice(&self.head[offset as usize..]);
            from = self.head.len() as u64;
        }
        let rest = (end - from) as usize;
        if self.bytes_read + rest as u64 > READ_BUDGET {
            return None;
        }
        let mut buf = vec![0u8; rest];
        let read = self
            .inner
            .seek(SeekFrom::Start(from))
            .and_then(|_| self.inner.read_exact(&mut buf));
        if let Err(e) = read {
            self.error.get_or_insert(e);
            return None;
        }
        self.bytes_read += rest as u64;
        out.extend_from_slice(&buf);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_are_bounded_and_never_past_the_end() {
        let data: Vec<u8> = (0..1_000_000u32).map(|i| i as u8).collect();
        let mut cur = Cursor::new(data.clone());
        let mut r = BoundedReader::new(&mut cur, data.len() as u64).unwrap();
        assert_eq!(r.bytes_read(), HEAD_BYTES as u64);
        assert_eq!(r.read(10, 4).unwrap(), data[10..14]);
        assert_eq!(r.bytes_read(), HEAD_BYTES as u64, "开头缓存不重复计数");
        // 跨过开头缓存的边界。
        let start = HEAD_BYTES as u64 - 2;
        assert_eq!(
            r.read(start, 6).unwrap(),
            data[start as usize..start as usize + 6]
        );
        assert_eq!(r.bytes_read(), HEAD_BYTES as u64 + 4);
        assert!(r.read(999_999, 2).is_none(), "超出文件末尾");
        assert!(r.read(u64::MAX, 2).is_none(), "偏移溢出");
        assert!(r.read(500_000, 300_000).is_none(), "超出预算");
        assert!(r.read(500_000, 100_000).is_some());
        assert!(r.read(700_000, 100_000).is_none(), "累计超出预算");
        assert!(r.bytes_read() <= READ_BUDGET);
    }
}
