//! 系统回收站（第二轮 P10，R14.2）。**全软件只有这里删除用户存储位置里的文件。**
//!
//! # 不变量
//!
//! - 只删**单个普通文件**：目录、链接 / 联接点、超过传统路径长度、名字以点或空格结尾
//!   （Shell 会把它解释成另一个名字）的一律拒绝；Shell 解析出来的路径必须和要删的逐字
//!   一致（不分大小写）。
//! - 删除用 `IFileOperation`（`FOFX_RECYCLEONDELETE`、`FOF_ALLOWUNDO`、
//!   `FOF_WANTNUKEWARNING`）。进度接收器在动手**之前**看系统打算怎么删：没有
//!   「放进回收站」标志（`TSF_DELETE_RECYCLE_IF_POSSIBLE`）就否决这次删除。
//! - 只有系统报告了回收站里新生成的项、它在 `$Recycle.Bin` 里、并且原处的文件确实没了，
//!   才算成功。原处没了却拿不到证据时报 [`RecycleError::Unconfirmed`]，调用方必须停下
//!   整批。
//! - 带 `FOF_NO_CONNECTED_ELEMENTS`：删一个文件不会顺带删掉系统认为和它「相连」的东西。
//! - 能不能用回收站（本地固定盘、容量、设置）由调用方先查（[`query`] 只报告事实）。
//! - 这里从不清空回收站，也不删回收站里的任何东西。

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, PCWSTR, Ref, implement};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};

use crate::{RecycleBinState, RecycleError, VolumeInfo};

/// Shell 和回收站处理不了超过传统上限的路径。
const MAX_PATH_UNITS: usize = 259;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket";
const POLICY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 注册表里的一个 DWORD；没有这个键或值返回 `Ok(None)`，别的读取错误返回错误。
fn dword(root: HKEY, key: &str, value: &str) -> io::Result<Option<u32>> {
    let (key, value) = (wide_str(key), wide_str(value));
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: 缓冲区和长度匹配，字符串以 0 结尾。
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    match status {
        0 => Ok(Some(data)),
        // ERROR_FILE_NOT_FOUND
        2 => Ok(None),
        other => Err(io::Error::from_raw_os_error(other as i32)),
    }
}

/// `\\?\Volume{…}\` 里的 `{…}`。
fn guid_of(volume_guid: &str) -> Option<&str> {
    let from = volume_guid.find('{')?;
    let to = volume_guid[from..].find('}')? + from;
    Some(&volume_guid[from..=to])
}

pub(crate) fn query(volume: &VolumeInfo) -> io::Result<RecycleBinState> {
    let root = wide_str(&volume.root.to_string_lossy());
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    // SAFETY: 结构体按大小初始化，路径以 0 结尾。只读查询。
    let status = unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) };
    if status < 0 {
        return Err(io::Error::other(format!(
            "SHQueryRecycleBinW 0x{:08X}",
            status as u32
        )));
    }
    let policy = |hive| dword(hive, POLICY, "NoRecycleFiles");
    let mut disabled = policy(HKEY_CURRENT_USER)? == Some(1)
        || policy(HKEY_LOCAL_MACHINE)? == Some(1)
        || dword(HKEY_CURRENT_USER, SETTINGS, "NukeOnDelete")? == Some(1);
    let mut capacity = None;
    if let Some(guid) = volume.volume_guid.as_deref().and_then(guid_of) {
        let key = format!(r"{SETTINGS}\Volume\{guid}");
        disabled |= dword(HKEY_CURRENT_USER, &key, "NukeOnDelete")? == Some(1);
        capacity = dword(HKEY_CURRENT_USER, &key, "MaxCapacity")?
            .map(|mb| u64::from(mb).saturating_mul(1 << 20));
    }
    Ok(RecycleBinState {
        used_bytes: info.i64Size.max(0) as u64,
        capacity_bytes: capacity,
        disabled,
    })
}

/// 进度接收器看到的情况。
#[derive(Default)]
struct Seen {
    /// 系统打算不经回收站删除，已经否决。
    vetoed: bool,
    /// 删完以后报告的结果和回收站里新生成的项。
    done: Option<(HRESULT, Option<String>)>,
}

#[implement(IFileOperationProgressSink)]
struct Sink {
    seen: Arc<Mutex<Seen>>,
}

fn file_system_path(item: &IShellItem) -> Option<String> {
    // SAFETY: 返回的字符串由调用方用 CoTaskMemFree 释放。
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let out = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        out
    }
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 {
            return Ok(());
        }
        // 系统不打算放进回收站（会变成永久删除）：否决。
        self.seen.lock().unwrap_or_else(|p| p.into_inner()).vetoed = true;
        Err(E_ABORT.into())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        created: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        let created = created.as_ref().and_then(file_system_path);
        self.seen.lock().unwrap_or_else(|p| p.into_inner()).done = Some((result, created));
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

fn io_error(code: HRESULT) -> io::Error {
    let raw = code.0 as u32;
    match raw {
        // HRESULT_FROM_WIN32
        _ if raw & 0xFFFF_0000 == 0x8007_0000 => {
            io::Error::from_raw_os_error((raw & 0xFFFF) as i32)
        }
        // COPYENGINE_E_SHARING_VIOLATION_SRC / _DEST：文件被别的程序占着。
        0x8027_0027 | 0x8027_0028 => io::Error::from_raw_os_error(32),
        // COPYENGINE_E_ACCESS_DENIED_SRC
        0x8027_0021 | 0x8027_0022 => io::Error::from_raw_os_error(5),
        _ => io::Error::other(format!("0x{raw:08X}")),
    }
}

/// 传给 Shell 的写法；不适合交给 Shell 删除的路径返回原因。
fn shell_path(path: &Path) -> io::Result<String> {
    let refuse = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, why.to_string()));
    let Some(text) = path.to_str() else {
        return refuse("path is not valid unicode");
    };
    let text = text.replace('/', "\\");
    if path.as_os_str().encode_wide().count() > MAX_PATH_UNITS {
        return refuse("path too long for the recycle bin");
    }
    let bytes = text.as_bytes();
    if !(bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\") {
        return refuse("not a plain drive path");
    }
    if text[3..]
        .split('\\')
        .any(|part| part.is_empty() || part.ends_with('.') || part.ends_with(' '))
    {
        return refuse("a path component the shell would reinterpret");
    }
    Ok(text)
}

fn on_com_thread(text: &str, seen: &Arc<Mutex<Seen>>) -> io::Result<()> {
    let wide = wide_str(text);
    let com = |e: windows::core::Error| io_error(e.code());
    // SAFETY: 本线程专门做这一次删除，COM 对象都在返回前释放。
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).map_err(com)?;
        let resolved = file_system_path(&item);
        if !resolved.is_some_and(|r| r.to_lowercase() == text.to_lowercase()) {
            return Err(io::Error::other("the shell resolved a different path"));
        }
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(com)?;
        operation
            .SetOperationFlags(
                FOFX_RECYCLEONDELETE
                    | FOF_ALLOWUNDO
                    | FOF_NOCONFIRMATION
                    | FOF_SILENT
                    | FOF_NOERRORUI
                    | FOF_WANTNUKEWARNING
                    | FOF_NO_CONNECTED_ELEMENTS
                    | FOFX_EARLYFAILURE,
            )
            .map_err(com)?;
        let sink: IFileOperationProgressSink = Sink {
            seen: Arc::clone(seen),
        }
        .into();
        operation.DeleteItem(&item, &sink).map_err(com)?;
        operation.PerformOperations().map_err(com)?;
        if operation.GetAnyOperationsAborted().map_err(com)?.as_bool() {
            return Err(io::Error::other("operation aborted"));
        }
    }
    Ok(())
}

pub(crate) fn recycle(path: &Path) -> Result<PathBuf, RecycleError> {
    let text = shell_path(path).map_err(RecycleError::Failed)?;
    let meta = std::fs::symlink_metadata(path).map_err(RecycleError::Failed)?;
    if !meta.is_file()
        || meta.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
    {
        return Err(RecycleError::Failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        )));
    }
    let seen = Arc::new(Mutex::new(Seen::default()));
    let shared = Arc::clone(&seen);
    let performed = thread::Builder::new()
        .name("recycle".into())
        .spawn(move || {
            // SAFETY: 配对的初始化和反初始化。
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                    .ok()
                    .map_err(|e| io_error(e.code()))?;
                let result = on_com_thread(&text, &shared);
                CoUninitialize();
                result
            }
        })
        .map_err(RecycleError::Failed)?
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("recycle thread panicked")));

    let seen = std::mem::take(&mut *seen.lock().unwrap_or_else(|p| p.into_inner()));
    // 查不清原文件在不在时当它不在：宁可报「无法确认」。
    let still_there = std::fs::symlink_metadata(path).is_ok();
    if seen.vetoed {
        return Err(if still_there {
            RecycleError::WouldNotRecycle
        } else {
            RecycleError::Unconfirmed("vetoed but the file is gone".into())
        });
    }
    if still_there {
        let why = match (&seen.done, performed) {
            (Some((code, _)), _) if code.is_err() => io_error(*code),
            (_, Err(e)) => e,
            _ => io::Error::other("the file was left in place"),
        };
        return Err(RecycleError::Failed(why));
    }
    match seen.done {
        Some((code, Some(in_bin)))
            if code.is_ok() && in_bin.to_lowercase().contains("\\$recycle.bin\\") =>
        {
            Ok(PathBuf::from(in_bin))
        }
        Some((code, created)) => Err(RecycleError::Unconfirmed(format!(
            "0x{:08X} {}",
            code.0 as u32,
            created.unwrap_or_default()
        ))),
        None => Err(RecycleError::Unconfirmed(
            performed.err().map(|e| e.to_string()).unwrap_or_default(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只验证拒绝：这些情况在调用 Shell 之前就返回，不会删任何东西。
    #[test]
    fn unsuitable_paths_are_refused_before_touching_anything() {
        for bad in [
            r"\\server\share\a.jpg",
            r"\\?\C:\a.jpg",
            r"relative\a.jpg",
            r"C:\dir\name.",
            r"C:\dir \a.jpg",
        ] {
            assert!(shell_path(Path::new(bad)).is_err(), "{bad}");
        }
        let long = format!(r"C:\{}\a.jpg", "x".repeat(300));
        assert!(shell_path(Path::new(&long)).is_err());
        assert_eq!(
            shell_path(Path::new("C:/dir/a.jpg")).unwrap(),
            r"C:\dir\a.jpg"
        );
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(recycle(tmp.path()), Err(RecycleError::Failed(_))));
        assert!(tmp.path().is_dir());
    }

    #[test]
    fn volume_guid_braces() {
        assert_eq!(guid_of(r"\\?\Volume{ab-1}\"), Some("{ab-1}"));
        assert_eq!(guid_of("nothing"), None);
    }
}
