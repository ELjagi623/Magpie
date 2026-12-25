//! 把系统 I/O 错误翻译成用户看得懂的说明（同时保留原始错误信息，方便排查）。

use std::io;

/// 例如：`文件正被其它程序占用（另一个程序正在使用此文件，进程无法访问。 (os error 32)）`
pub fn describe_io(e: &io::Error) -> String {
    match hint(e) {
        Some(key) => crate::t!(
            "diag.with_detail",
            hint = crate::i18n::tr(key, &[]),
            error = e
        ),
        None => e.to_string(),
    }
}

/// 说明在语言文件里的键（`diag.*`）。
fn hint(e: &io::Error) -> Option<&'static str> {
    // Windows 错误码：https://learn.microsoft.com/windows/win32/debug/system-error-codes
    let by_code = match e.raw_os_error() {
        Some(32 | 33) => Some("diag.in_use"),
        Some(5) => Some("diag.access_denied"),
        Some(23 | 1117 | 483) => Some("diag.read_error"),
        Some(21 | 55 | 1110 | 1167) => Some("diag.not_ready"),
        Some(39 | 112) => Some("diag.disk_full"),
        Some(206) => Some("diag.path_too_long"),
        Some(2 | 3) => Some("diag.not_found"),
        _ => None,
    };
    by_code.or(match e.kind() {
        io::ErrorKind::PermissionDenied => Some("diag.permission_denied"),
        io::ErrorKind::NotFound => Some("diag.not_found"),
        io::ErrorKind::StorageFull => Some("diag.disk_full"),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_windows_errors_get_hints() {
        // 不断言说明文字（随进程语言变化），只看选中的说明和原始错误都在。
        let cases = [
            (32, "diag.in_use"),
            (5, "diag.access_denied"),
            (23, "diag.read_error"),
            (1167, "diag.not_ready"),
            (112, "diag.disk_full"),
            (206, "diag.path_too_long"),
        ];
        for (code, key) in cases {
            let e = io::Error::from_raw_os_error(code);
            assert_eq!(hint(&e), Some(key), "{code}");
            let s = describe_io(&e);
            let either = [crate::i18n::Lang::Zh, crate::i18n::Lang::En]
                .map(|l| crate::i18n::tr_in(l, key, &[]));
            assert!(either.iter().any(|h| s.contains(h.as_str())), "{code}: {s}");
            assert!(s.contains(&format!("os error {code}")), "保留原始错误：{s}");
        }
        let other = io::Error::other("奇怪的错误");
        assert_eq!(describe_io(&other), "奇怪的错误");
    }
}
