//! 哈希计算（BLAKE3 / XXH3-128 / SHA-256），统一输出小写十六进制。

use std::io::Read;

use sha2::Digest;

use crate::config::HashAlgorithm;

impl HashAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            HashAlgorithm::Blake3 => "blake3",
            HashAlgorithm::Xxh3 => "xxh3",
            HashAlgorithm::Sha256 => "sha256",
        }
    }

    /// 给人看的名字（算法名不翻译）。
    pub fn display_name(self) -> &'static str {
        match self {
            HashAlgorithm::Blake3 => "BLAKE3",
            HashAlgorithm::Xxh3 => "XXH3-128",
            HashAlgorithm::Sha256 => "SHA-256",
        }
    }

    pub fn parse(name: &str) -> Option<HashAlgorithm> {
        [Self::Blake3, Self::Xxh3, Self::Sha256]
            .into_iter()
            .find(|a| a.as_str() == name)
    }
}

pub enum Hasher {
    Blake3(Box<blake3::Hasher>),
    Xxh3(Box<xxhash_rust::xxh3::Xxh3>),
    Sha256(sha2::Sha256),
}

impl Hasher {
    pub fn new(alg: HashAlgorithm) -> Self {
        match alg {
            HashAlgorithm::Blake3 => Hasher::Blake3(Box::new(blake3::Hasher::new())),
            HashAlgorithm::Xxh3 => Hasher::Xxh3(Box::new(xxhash_rust::xxh3::Xxh3::new())),
            HashAlgorithm::Sha256 => Hasher::Sha256(sha2::Sha256::new()),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Blake3(h) => {
                h.update(data);
            }
            Hasher::Xxh3(h) => h.update(data),
            Hasher::Sha256(h) => h.update(data),
        }
    }

    pub fn finish_hex(self) -> String {
        match self {
            Hasher::Blake3(h) => h.finalize().to_hex().to_string(),
            Hasher::Xxh3(h) => format!("{:032x}", h.digest128()),
            Hasher::Sha256(h) => h.finalize().iter().map(|b| format!("{b:02x}")).collect(),
        }
    }
}

/// 读取整个流并计算哈希，返回 `(哈希, 字节数)`。`on_bytes` 在每读一块后调用。
pub fn hash_reader(
    mut r: impl Read,
    alg: HashAlgorithm,
    buf: &mut [u8],
    mut on_bytes: impl FnMut(u64) -> std::io::Result<()>,
) -> std::io::Result<(String, u64)> {
    let mut h = Hasher::new(alg);
    let mut total = 0u64;
    loop {
        let n = match r.read(buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        h.update(&buf[..n]);
        total += n as u64;
        on_bytes(n as u64)?;
    }
    Ok((h.finish_hex(), total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(alg: HashAlgorithm, data: &[u8]) -> String {
        let mut buf = [0u8; 7]; // 故意用很小的缓冲，覆盖分块路径
        hash_reader(data, alg, &mut buf, |_| Ok(())).unwrap().0
    }

    #[test]
    fn known_vectors() {
        assert_eq!(
            hex(HashAlgorithm::Sha256, b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(HashAlgorithm::Blake3, b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
        assert_eq!(hex(HashAlgorithm::Xxh3, b"").len(), 32);
    }

    #[test]
    fn chunked_equals_oneshot() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
        for alg in [
            HashAlgorithm::Blake3,
            HashAlgorithm::Xxh3,
            HashAlgorithm::Sha256,
        ] {
            let mut h = Hasher::new(alg);
            h.update(&data);
            assert_eq!(hex(alg, &data), h.finish_hex(), "{alg:?}");
        }
    }
}
