//! Windows 实现。

use std::alloc::{self, Layout};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use crate::text::Message;

use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_NO_BUFFERING, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileBasicInfo, GetDiskFreeSpaceExW, GetDiskFreeSpaceW,
    GetDriveTypeW, GetFileAttributesW, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetLogicalDrives, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    GetVolumePathNamesForVolumeNameW, INVALID_FILE_ATTRIBUTES, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, MoveFileExW, OPEN_EXISTING, ReplaceFileW, SetFileAttributesW,
};
use windows_sys::Win32::Storage::Vhd::{
    GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES, GetStorageDependencyInformation,
    STORAGE_DEPENDENCY_INFO, STORAGE_DEPENDENCY_INFO_TYPE_2, STORAGE_DEPENDENCY_INFO_VERSION_2,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX, SetThreadErrorMode,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};

use crate::{
    BusType, DriveKind, FileStat, FormatRequest, Platform, RecycleBinState, RecycleError,
    VolumeBacking, VolumeInfo, nearest_existing,
};

pub(crate) fn file_stat(path: &Path) -> io::Result<FileStat> {
    // FILE_FLAG_BACKUP_SEMANTICS 让目录也能打开；只要「读属性」权限。
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let handle = file.as_raw_handle() as HANDLE;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let got_basic = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    let meta = file.metadata()?;
    Ok(FileStat {
        is_dir: meta.is_dir(),
        size: meta.len(),
        modified: meta.modified()?,
        change_time: if got_basic == 0 { 0 } else { basic.ChangeTime },
        file_id: (index != 0).then(|| format!("{:08x}:{index:016x}", info.dwVolumeSerialNumber)),
    })
}

pub(crate) fn peak_memory_bytes() -> Option<u64> {
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.PeakWorkingSetSize as u64)
}

/// 当前线程进入 / 退出后台模式（降低处理器、读盘和内存的优先级）。
pub(crate) fn set_thread_background(on: bool) -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    };
    let mode = if on {
        THREAD_MODE_BACKGROUND_BEGIN
    } else {
        THREAD_MODE_BACKGROUND_END
    };
    unsafe { SetThreadPriority(GetCurrentThread(), mode) != 0 }
}

// GetDriveTypeW 返回值（定义在 WindowsProgramming 中，这里直接写出以少引入一个 feature）。
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;

pub struct WindowsPlatform {
    /// 系统盘根目录（大写），如 `C:\`。
    system_root: Option<String>,
}

impl WindowsPlatform {
    pub fn new() -> Self {
        WindowsPlatform {
            system_root: windows_dir().map(|d| root_key(&d)),
        }
    }

    fn info_for_root(&self, root: &Path) -> io::Result<VolumeInfo> {
        let _guard = QuietErrors::new();
        let wroot = wide(root);
        let kind = match unsafe { GetDriveTypeW(wroot.as_ptr()) } {
            DRIVE_REMOVABLE => DriveKind::Removable,
            DRIVE_FIXED => DriveKind::Fixed,
            DRIVE_REMOTE => DriveKind::Remote,
            DRIVE_CDROM => DriveKind::CdRom,
            DRIVE_RAMDISK => DriveKind::RamDisk,
            _ => DriveKind::Unknown,
        };

        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        let mut serial = 0u32;
        let mut max_component = 0u32;
        let mut flags = 0u32;
        let ok = unsafe {
            GetVolumeInformationW(
                wroot.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                &mut serial,
                &mut max_component,
                &mut flags,
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(wroot.as_ptr(), &mut free_avail, &mut total, &mut total_free)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let root_str = root_key(root);
        // 查询失败（如权限不足、虚拟盘）按「未知」处理：清卡护栏会把未知视为不安全。
        let (bus, removable_media) = query_storage(root).unwrap_or((BusType::Unknown, false));
        Ok(VolumeInfo {
            root: root.to_path_buf(),
            label: from_wide_nul(&label),
            serial,
            fs_type: from_wide_nul(&fs),
            total_bytes: total,
            free_bytes: free_avail,
            kind,
            is_system: self.system_root.as_deref() == Some(root_str.as_str()),
            bus,
            removable_media,
            has_pagefile: has_pagefile(root),
            cluster_size: cluster_size(&wroot),
            volume_guid: volume_guid(&wroot),
            media_change_count: media_change_count(root),
        })
    }
}

fn cluster_size(wroot: &[u16]) -> u64 {
    let (mut spc, mut bps, mut free, mut total) = (0u32, 0u32, 0u32, 0u32);
    let ok =
        unsafe { GetDiskFreeSpaceW(wroot.as_ptr(), &mut spc, &mut bps, &mut free, &mut total) };
    if ok == 0 { 0 } else { spc as u64 * bps as u64 }
}

fn volume_serial(root: &Path) -> io::Result<u32> {
    let _guard = QuietErrors::new();
    let wroot = wide(root);
    let mut serial = 0u32;
    let ok = unsafe {
        GetVolumeInformationW(
            wroot.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(serial)
}

/// 卷挂载点对应的卷 GUID 路径（`\\?\Volume{…}\`）。`wroot` 必须以反斜杠结尾。
fn volume_guid(wroot: &[u16]) -> Option<String> {
    let mut buf = [0u16; 64];
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(wroot.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
    };
    (ok != 0)
        .then(|| from_wide_nul(&buf))
        .filter(|s| !s.is_empty())
}

/// 介质变化计数。只用「读属性」权限打开卷，不需要管理员；查询不到返回 `None`。
fn media_change_count(root: &Path) -> Option<u32> {
    let _guard = QuietErrors::new();
    let h = open_volume(root, FILE_READ_ATTRIBUTES).ok()?;
    let mut out = [0u8; 4];
    let n = ioctl(&h, IOCTL_STORAGE_CHECK_VERIFY2, &[], &mut out).ok()?;
    (n >= 4).then(|| u32::from_le_bytes(out))
}

/// 打开 / 关闭当前线程的「需要系统保持运行」状态。
pub(crate) fn set_keep_awake(on: bool) {
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe { SetThreadExecutionState(flags) };
}

/// 转为 `\\?\` 长路径形式，让原生 API 也能处理超过 260 字符的路径。
/// 只处理普通盘符路径和 UNC 路径；已是该形式或是相对路径时原样返回。
fn verbatim(p: &Path) -> PathBuf {
    use std::path::{Component, Prefix};
    let mut comps = p.components();
    let prefix = match comps.next() {
        Some(Component::Prefix(pre)) => pre,
        _ => return p.to_path_buf(),
    };
    let mut out = match prefix.kind() {
        Prefix::Disk(letter) => format!(r"\\?\{}:", letter as char),
        Prefix::UNC(server, share) => format!(
            r"\\?\UNC\{}\{}",
            server.to_string_lossy(),
            share.to_string_lossy()
        ),
        _ => return p.to_path_buf(), // 已是 \\?\ 形式或其它特殊前缀
    };
    // 长路径形式不会再规范化，这里自己处理 `.` 和 `..`，并统一用反斜杠。
    let mut parts: Vec<String> = Vec::new();
    for c in comps {
        match c {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::Prefix(_) => {}
        }
    }
    for part in parts {
        out.push('\\');
        out.push_str(&part);
    }
    if out.ends_with(':') {
        out.push('\\');
    }
    PathBuf::from(out)
}

// ---------- 设备查询、弹出 ----------

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
/// 功能与 IOCTL_STORAGE_CHECK_VERIFY 相同，但打开句柄时不需要读权限。
const IOCTL_STORAGE_CHECK_VERIFY2: u32 = 0x002D_0800;
const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
const IOCTL_STORAGE_MEDIA_REMOVAL: u32 = 0x002D_4804;
const IOCTL_STORAGE_EJECT_MEDIA: u32 = 0x002D_4808;
const ERROR_CANCELLED: i32 = 1223;

/// 自动关闭的句柄。
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// 打开卷设备 `\\.\E:`。`access` 为 0 时只能查询属性，不需要管理员权限。
fn open_volume(root: &Path, access: u32) -> io::Result<Handle> {
    let letter = root_key(root);
    let letter = letter.trim_end_matches('\\');
    open_device(&format!(r"\\.\{letter}"), access)
}

fn open_device(name: &str, access: u32) -> io::Result<Handle> {
    let dev = wide(Path::new(name));
    let h = unsafe {
        CreateFileW(
            dev.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(h))
}

fn ioctl(h: &Handle, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<u32> {
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            h.0,
            code,
            if input.is_empty() {
                std::ptr::null()
            } else {
                input.as_ptr().cast()
            },
            input.len() as u32,
            if output.is_empty() {
                std::ptr::null_mut()
            } else {
                output.as_mut_ptr().cast()
            },
            output.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(returned)
}

/// 读取 STORAGE_DEVICE_DESCRIPTOR 中的总线类型和「可移动介质」标志。
fn query_storage(root: &Path) -> io::Result<(BusType, bool)> {
    let _guard = QuietErrors::new();
    let h = open_volume(root, 0)?;
    let (bus, removable) = storage_descriptor(&h)?;
    let bus = match bus {
        0x07 => BusType::Usb,
        0x0B => BusType::Sata,
        0x0C => BusType::Sd,
        0x0D => BusType::Mmc,
        0x11 => BusType::Nvme,
        0x00 => BusType::Unknown,
        _ => BusType::Other,
    };
    Ok((bus, removable))
}

/// 原始的 STORAGE_BUS_TYPE 和「可移动介质」标志。
fn storage_descriptor(h: &Handle) -> io::Result<(u32, bool)> {
    // STORAGE_PROPERTY_QUERY { PropertyId = StorageDeviceProperty(0), QueryType = PropertyStandardQuery(0), AdditionalParameters[1] }
    let query = [0u8; 12];
    let mut out = [0u8; 1024];
    let n = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &query, &mut out)? as usize;
    if n < 32 {
        return Err(io::Error::other("STORAGE_DEVICE_DESCRIPTOR too short"));
    }
    // 字段偏移：RemovableMedia @10（BOOLEAN），BusType @28（STORAGE_BUS_TYPE）
    let removable = out[10] != 0;
    let bus = u32::from_le_bytes([out[28], out[29], out[30], out[31]]);
    Ok((bus, removable))
}

// ---------- 按 GUID 找卷、卷的数据放在哪里 ----------

/// 一个卷现在的全部挂载点。卷没有挂载（或不存在）返回空列表。
fn mount_points(guid: &str) -> io::Result<Vec<PathBuf>> {
    let _guard = QuietErrors::new();
    let wguid = wide(Path::new(guid));
    let mut buf = vec![0u16; 4096];
    let mut len = 0u32;
    let ok = unsafe {
        GetVolumePathNamesForVolumeNameW(
            wguid.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut len,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        // 找不到这个卷：文件 / 路径不存在、参数无效（GUID 不认识）、设备未就绪。
        return match e.raw_os_error() {
            Some(2 | 3 | 21 | 87 | 433 | 1168) => Ok(Vec::new()),
            _ => Err(e),
        };
    }
    Ok(buf[..(len as usize).min(buf.len())]
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(OsString::from_wide(s)))
        .collect())
}

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const ERROR_MORE_DATA: i32 = 234;

/// 卷是不是建在磁盘上的（能说出它占了哪些磁盘区段）。
fn has_disk_extents(h: &Handle) -> io::Result<()> {
    let mut out = [0u8; 256];
    match ioctl(h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut out) {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(ERROR_MORE_DATA) => Ok(()),
        Err(e) => Err(e),
    }
}

unsafe fn wide_ptr_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

/// 虚拟磁盘（VHD / VHDX）上的卷：承载那个磁盘文件的各卷的挂载根。
fn host_volumes(h: &Handle) -> io::Result<Vec<PathBuf>> {
    // 返回值里的字符串和条目都在同一块缓冲区里；用 u64 保证对齐。
    let mut buf = vec![0u64; 8 * 1024];
    let bytes = (buf.len() * 8) as u32;
    let info = buf.as_mut_ptr().cast::<STORAGE_DEPENDENCY_INFO>();
    let mut used = 0u32;
    let status = unsafe {
        (*info).Version = STORAGE_DEPENDENCY_INFO_VERSION_2;
        GetStorageDependencyInformation(
            h.0,
            GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES,
            bytes,
            info,
            &mut used,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let count = unsafe { (*info).NumberEntries } as usize;
    let entries =
        unsafe { std::ptr::addr_of!((*info).Anonymous) }.cast::<STORAGE_DEPENDENCY_INFO_TYPE_2>();
    let limit = bytes as usize / size_of::<STORAGE_DEPENDENCY_INFO_TYPE_2>();
    let mut hosts = Vec::new();
    for i in 0..count.min(limit) {
        let name = unsafe { wide_ptr_string((*entries.add(i)).HostVolumeName) };
        if !name.starts_with(r"\\?\Volume{") {
            return Err(io::Error::other(format!(
                "unrecognised host volume name: {name:?}"
            )));
        }
        let name = format!("{}\\", name.trim_end_matches('\\'));
        let mount = mount_points(&name)?
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::other(format!("host volume has no mount point: {name}")))?;
        if !hosts.contains(&mount) {
            hosts.push(mount);
        }
    }
    if hosts.is_empty() {
        return Err(io::Error::other(
            "no host volume reported for the virtual disk",
        ));
    }
    Ok(hosts)
}

/// 网络路径指向的是不是本机（本机共享背后可能就是素材卡或卡上的虚拟盘）。
/// **拿不准时按本机处理**：本机共享不能当清卡依据，认错成本机只是多一次拒绝。
fn is_this_machine(server: &str) -> bool {
    let resolve = |name: &str| -> io::Result<Vec<IpAddr>> {
        Ok((name, 445u16).to_socket_addrs()?.map(|a| a.ip()).collect())
    };
    server_is_local(server, &own_names(), &resolve, &is_local_address)
}

fn own_names() -> Vec<String> {
    ["COMPUTERNAME", "_CLUSTER_NETWORK_NAME_"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .map(|v| v.to_ascii_lowercase())
        .filter(|v| !v.is_empty())
        .collect()
}

/// 这个地址是不是本机某块网卡上的。系统只允许把套接字绑定到本机自己的地址上；
/// 除「地址不是本机的」以外的任何错误都算说不清，按本机处理。
fn is_local_address(ip: IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    match UdpSocket::bind((ip, 0)) {
        Ok(_) => true,
        Err(e) => e.kind() != io::ErrorKind::AddrNotAvailable,
    }
}

/// UNC 里写的 IPv6 地址（`fe80--1s4.ipv6-literal.net`）。
fn ipv6_literal(server: &str) -> Option<Result<IpAddr, ()>> {
    let body = server.strip_suffix(".ipv6-literal.net")?;
    // `s` 后面是网卡编号：链路本地地址离开它说不清是哪一个。
    if body.contains('s') {
        return Some(Err(()));
    }
    Some(body.replace('-', ":").parse().map_err(|_| ()))
}

fn server_is_local(
    server: &str,
    own: &[String],
    resolve: &dyn Fn(&str) -> io::Result<Vec<IpAddr>>,
    local: &dyn Fn(IpAddr) -> bool,
) -> bool {
    let server = server.trim_end_matches('.').to_ascii_lowercase();
    if server == "localhost"
        || server.ends_with(".localhost")
        || own
            .iter()
            .any(|own| server == *own || server.starts_with(&format!("{own}.")))
    {
        return true;
    }
    if let Some(address) = ipv6_literal(&server) {
        return address.map_or(true, local);
    }
    let literal = server.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = literal.parse::<IpAddr>() {
        return local(ip);
    }
    // 别名、hosts 里自己起的名字：看它指向哪里；解析不出来就是说不清。
    match resolve(&server) {
        Ok(list) if !list.is_empty() => list.into_iter().any(local),
        _ => true,
    }
}

fn unc_server(path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
                Some(server.to_string_lossy().into_owned())
            }
            _ => None,
        },
        _ => None,
    }
}

// STORAGE_BUS_TYPE 里的虚拟磁盘：Virtual、FileBackedVirtual。
const BUS_VIRTUAL: [u32; 2] = [0x0E, 0x0F];

/// 认得出的「数据就在这块设备上」的总线。别的值（包括未知和各种第三方虚拟盘常见的 0）
/// 一律按查不清处理。
fn is_device_bus(bus: u32) -> bool {
    matches!(bus, 0x01..=0x0D | 0x10..=0x14)
}

fn volume_backing(root: &Path) -> io::Result<VolumeBacking> {
    let _guard = QuietErrors::new();
    let wroot = wide(root);
    if unsafe { GetDriveTypeW(wroot.as_ptr()) } == DRIVE_REMOTE {
        let real = std::fs::canonicalize(root)?;
        let server = unc_server(&real)
            .or_else(|| unc_server(root))
            .ok_or_else(|| {
                io::Error::other("cannot tell which machine the network location is on")
            })?;
        if is_this_machine(&server) {
            return Err(io::Error::other("network location points at this machine"));
        }
        return Ok(VolumeBacking::Direct);
    }
    let guid = volume_guid(&wroot).ok_or_else(io::Error::last_os_error)?;
    let h = open_device(guid.trim_end_matches('\\'), 0)?;
    let (bus, removable) = storage_descriptor(&h)?;
    if BUS_VIRTUAL.contains(&bus) {
        return host_volumes(&h).map(VolumeBacking::HostedOn);
    }
    if !is_device_bus(bus) {
        return Err(io::Error::other(format!(
            "unrecognised storage bus type {bus}"
        )));
    }
    if !removable {
        has_disk_extents(&h)?;
    }
    Ok(VolumeBacking::Direct)
}

/// 卷根目录下是否有页面文件。无法确定时（如拒绝访问）按「有」处理，宁可多拒绝。
fn has_pagefile(root: &Path) -> bool {
    ["pagefile.sys", "swapfile.sys"].iter().any(|name| {
        match std::fs::symlink_metadata(root.join(name)) {
            Ok(_) => true,
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    })
}

fn eject_volume(root: &Path) -> io::Result<()> {
    let h = open_volume(root, GENERIC_READ | GENERIC_WRITE).map_err(|e| {
        Message::new(
            "platform.eject_open_failed",
            "Couldn't open the drive (you may need to use Safely Remove Hardware in the system tray): {error}",
        )
        .with("error", &e)
        .into_io(e.kind())
    })?;
    // 卷上有打开的文件时锁定会失败，稍等重试几次。
    let mut locked = Err(io::Error::other("lock not attempted"));
    for _ in 0..10 {
        locked = ioctl(&h, FSCTL_LOCK_VOLUME, &[], &mut []);
        if locked.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    locked.map_err(|e| {
        Message::new(
            "platform.eject_in_use",
            "A file on the card is in use by another program, so it can't be ejected: {error}",
        )
        .with("error", &e)
        .into_io(e.kind())
    })?;
    ioctl(&h, FSCTL_DISMOUNT_VOLUME, &[], &mut [])?;
    // PREVENT_MEDIA_REMOVAL { PreventMediaRemoval: FALSE }
    let _ = ioctl(&h, IOCTL_STORAGE_MEDIA_REMOVAL, &[0u8], &mut []);
    ioctl(&h, IOCTL_STORAGE_EJECT_MEDIA, &[], &mut [])?;
    Ok(())
}

// ---------- 快速格式化 ----------

/// 允许的文件系统（与 PowerShell Format-Volume 的 -FileSystem 取值一致）。
const FORMAT_FS: &[&str] = &["FAT32", "exFAT", "FAT", "NTFS"];

/// 生成在管理员 PowerShell 中执行的格式化脚本。执行前再次核对卷序列号。
/// 退出码：0 成功；3 序列号不一致（未格式化）；4 格式化出错（信息写入 `err_file`）。
pub(crate) fn format_script(
    letter: char,
    req: &FormatRequest,
    err_file: &Path,
) -> io::Result<String> {
    if !letter.is_ascii_alphabetic() {
        return Err(
            Message::new("platform.bad_drive_letter", "Invalid drive letter")
                .into_io(io::ErrorKind::InvalidInput),
        );
    }
    let fs = FORMAT_FS
        .iter()
        .find(|f| f.eq_ignore_ascii_case(&req.fs_type))
        .ok_or_else(|| {
            Message::new(
                "platform.unsupported_fs",
                "Formatting as {fs} isn't supported",
            )
            .with("fs", &req.fs_type)
            .into_io(io::ErrorKind::InvalidInput)
        })?;
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let label = if req.label.is_empty() {
        String::new()
    } else {
        format!(" -NewFileSystemLabel {}", quote(&req.label))
    };
    let letter = letter.to_ascii_uppercase();
    Ok(format!(
        "$ErrorActionPreference = 'Stop'\n\
         try {{\n\
         \x20 $v = Get-CimInstance -ClassName Win32_Volume -Filter \"DriveLetter='{letter}:'\"\n\
         \x20 if ($null -eq $v -or [uint32]$v.SerialNumber -ne {serial}) {{ exit 3 }}\n\
         \x20 Format-Volume -DriveLetter '{letter}' -FileSystem '{fs}'{label} -Force -Confirm:$false | Out-Null\n\
         \x20 exit 0\n\
         }} catch {{\n\
         \x20 Set-Content -LiteralPath {err} -Value $_.Exception.Message -Encoding UTF8\n\
         \x20 exit 4\n\
         }}\n",
        serial = req.expected_serial,
        err = quote(&err_file.display().to_string()),
    ))
}

/// PowerShell -EncodedCommand 需要 UTF-16LE 再 Base64。
pub(crate) fn encode_command(script: &str) -> String {
    let bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    base64(&bytes)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn format_volume(req: &FormatRequest) -> io::Result<()> {
    let letter = root_key(&req.root).chars().next().ok_or_else(|| {
        Message::new("platform.bad_drive_letter", "Invalid drive letter")
            .into_io(io::ErrorKind::InvalidInput)
    })?;
    let err_file = std::env::temp_dir().join(format!(
        "cardcopy-format-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let script = format_script(letter, req, &err_file)?;
    let params = format!(
        "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -EncodedCommand {}",
        encode_command(&script)
    );
    let verb = wide(Path::new("runas"));
    let file = wide(Path::new("powershell.exe"));
    let wparams = wide(Path::new(&params));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = wparams.as_ptr();
    info.nShow = 0; // SW_HIDE
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_CANCELLED) {
            return Err(Message::new(
                "platform.uac_cancelled",
                "Administrator permission (UAC) was cancelled. Nothing was formatted",
            )
            .into_io(io::ErrorKind::Interrupted));
        }
        return Err(e);
    }
    let process = Handle(info.hProcess);
    unsafe { WaitForSingleObject(process.0, INFINITE) };
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let detail = std::fs::read_to_string(&err_file).unwrap_or_default();
    let _ = std::fs::remove_file(&err_file);
    match code {
        0 => Ok(()),
        3 => Err(Message::new(
            "platform.format_swapped",
            "A final check before formatting found a different card at this drive letter. Nothing was formatted",
        )
        .into_io(io::ErrorKind::Other)),
        _ => Err(Message::new(
            "platform.format_failed",
            "Format failed (exit code {code}): {detail}",
        )
        .with("code", code)
        .with("detail", detail.trim().trim_start_matches('\u{feff}'))
        .into_io(io::ErrorKind::Other)),
    }
}

impl Platform for WindowsPlatform {
    fn shell_thumbnail(&self, path: &Path, edge: u32) -> io::Result<crate::ShellImage> {
        crate::shell_thumb::thumbnail(path, edge)
    }

    fn decode_image(&self, path: &Path) -> io::Result<crate::ShellImage> {
        crate::wic::decode(path)
    }

    fn recycle_bin(&self, volume: &VolumeInfo) -> io::Result<RecycleBinState> {
        crate::recycle_bin::query(volume)
    }

    fn recycle(&self, path: &Path) -> Result<PathBuf, RecycleError> {
        crate::recycle_bin::recycle(path)
    }

    fn open_file(&self, path: &Path) -> io::Result<()> {
        let verb = wide(Path::new("open"));
        // ShellExecute 要反斜杠。
        let file = wide(Path::new(&path.to_string_lossy().replace('/', "\\")));
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.nShow = 1; // SW_SHOWNORMAL
        // SAFETY: 结构体已按大小初始化，字符串在调用期间有效。
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn list_volumes(&self) -> io::Result<Vec<VolumeInfo>> {
        let mask = unsafe { GetLogicalDrives() };
        if mask == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = PathBuf::from(format!("{letter}:\\"));
            let drive_type = unsafe { GetDriveTypeW(wide(&root).as_ptr()) };
            if drive_type == DRIVE_REMOTE || drive_type == DRIVE_CDROM {
                continue;
            }
            // 空读卡器槽位、未就绪的设备会失败，属于正常情况，直接跳过。
            if let Ok(info) = self.info_for_root(&root) {
                out.push(info);
            }
        }
        Ok(out)
    }

    fn volume_of(&self, path: &Path) -> io::Result<VolumeInfo> {
        let existing = nearest_existing(path).ok_or_else(|| {
            Message::new(
                "platform.path_missing",
                "Neither the path nor any of its parent folders exists: {path}",
            )
            .with("path", path.display())
            .into_io(io::ErrorKind::NotFound)
        })?;
        // GetVolumePathNameW 不接受超长路径；挂载点不会藏在这么深的目录里，取一个足够短的上级即可。
        let probe = existing
            .ancestors()
            .find(|p| p.as_os_str().len() < 240)
            .unwrap_or(existing);
        let wpath = wide(probe);
        let mut buf = [0u16; 1024];
        let ok = unsafe { GetVolumePathNameW(wpath.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let root = PathBuf::from(from_wide_nul(&buf));
        self.info_for_root(&root)
    }

    fn find_volume_by_guid(&self, guid: &str) -> io::Result<Option<VolumeInfo>> {
        // 有盘符时用盘符那个挂载点。
        let mut mounts = mount_points(guid)?;
        mounts.sort_by_key(|p| p.as_os_str().len());
        let Some(root) = mounts.into_iter().next() else {
            return Ok(None);
        };
        let info = self.info_for_root(&root)?;
        // 查挂载点和读卷信息之间换了盘就当没找到。
        Ok(info
            .volume_guid
            .as_deref()
            .is_some_and(|g| g.eq_ignore_ascii_case(guid))
            .then_some(info))
    }

    fn volume_backing(&self, root: &Path) -> io::Result<VolumeBacking> {
        volume_backing(root)
    }

    fn format_volume(&self, req: &FormatRequest) -> io::Result<()> {
        format_volume(req)
    }

    fn eject(&self, root: &Path) -> io::Result<()> {
        eject_volume(root)
    }

    fn volume_serial(&self, root: &Path) -> io::Result<u32> {
        volume_serial(root)
    }

    fn media_change_count(&self, root: &Path) -> Option<u32> {
        media_change_count(root)
    }

    fn reveal_in_file_manager(&self, path: &Path) -> io::Result<()> {
        // explorer 要求反斜杠；Windows 路径里不会有引号，整个路径加引号即可。
        let path = path.to_string_lossy().replace('/', "\\");
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()
            .map(|_| ())
    }
}

/// 在作用域内关闭「驱动器未就绪，请插入磁盘」之类的系统弹窗。
struct QuietErrors {
    old: u32,
}

impl QuietErrors {
    fn new() -> Self {
        let mut old = 0u32;
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX, &mut old) };
        QuietErrors { old }
    }
}

impl Drop for QuietErrors {
    fn drop(&mut self) {
        unsafe { SetThreadErrorMode(self.old, std::ptr::null_mut()) };
    }
}

pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let (wf, wt) = (wide(&verbatim(from)), wide(&verbatim(to)));
    // 不带 MOVEFILE_REPLACE_EXISTING：目标存在时失败。
    let ok = unsafe { MoveFileExW(wf.as_ptr(), wt.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn replace_file(target: &Path, replacement: &Path, backup: &Path) -> io::Result<()> {
    let (wt, wr, wb) = (
        wide(&verbatim(target)),
        wide(&verbatim(replacement)),
        wide(&verbatim(backup)),
    );
    // 不带任何「忽略合并错误」的标志：权限、附加数据流合并不过去就失败。
    let ok = unsafe {
        ReplaceFileW(
            wt.as_ptr(),
            wr.as_ptr(),
            wb.as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    let (wf, wt) = (wide(&verbatim(from)), wide(&verbatim(to)));
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    if unsafe { MoveFileExW(wf.as_ptr(), wt.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn set_hidden(path: &Path, hidden: bool) -> io::Result<()> {
    let wide_path = wide(&verbatim(path));
    let now = unsafe { GetFileAttributesW(wide_path.as_ptr()) };
    if now == INVALID_FILE_ATTRIBUTES {
        return Err(io::Error::last_os_error());
    }
    let mut next = if hidden {
        now | FILE_ATTRIBUTE_HIDDEN
    } else {
        now & !FILE_ATTRIBUTE_HIDDEN
    };
    if next == now {
        return Ok(());
    }
    if next == 0 {
        next = FILE_ATTRIBUTE_NORMAL;
    }
    if unsafe { SetFileAttributesW(wide_path.as_ptr(), next) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// 读缓冲大小与对齐。无缓存读取要求缓冲区地址、读取长度、文件偏移都是扇区大小的整数倍；
/// 4096 覆盖了 512 字节和 4K 扇区的磁盘。
const UNCACHED_ALIGN: usize = 4096;
const UNCACHED_BUF: usize = 1024 * 1024;

pub struct UncachedReader {
    file: File,
    buf: AlignedBuf,
    pos: usize,
    len: usize,
    eof: bool,
}

impl UncachedReader {
    /// 文件系统不支持无缓存读取时返回 `InvalidInput`，调用方据此退回普通读取。
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(path)
            .map_err(|e| {
                // ERROR_INVALID_PARAMETER (87)：该卷不支持无缓存打开。
                if e.raw_os_error() == Some(87) {
                    io::Error::new(io::ErrorKind::InvalidInput, e)
                } else {
                    e
                }
            })?;
        Ok(UncachedReader {
            file,
            buf: AlignedBuf::new(UNCACHED_BUF, UNCACHED_ALIGN),
            pos: 0,
            len: 0,
            eof: false,
        })
    }

    fn fill(&mut self) -> io::Result<()> {
        // 必须一次请求整块；只要上次没到文件末尾，文件偏移就一直保持块对齐。
        let mut filled = 0;
        while filled < UNCACHED_BUF {
            let n = self.file.read(&mut self.buf.as_mut_slice()[filled..])?;
            if n == 0 {
                self.eof = true;
                break;
            }
            filled += n;
            if n % UNCACHED_ALIGN != 0 {
                // 读到了不足一个扇区的尾部，说明已到文件末尾。
                self.eof = true;
                break;
            }
        }
        self.pos = 0;
        self.len = filled;
        Ok(())
    }
}

impl Read for UncachedReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.len {
            if self.eof {
                return Ok(0);
            }
            self.fill()?;
            if self.len == 0 {
                return Ok(0);
            }
        }
        let n = out.len().min(self.len - self.pos);
        out[..n].copy_from_slice(&self.buf.as_slice()[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct AlignedBuf {
    ptr: *mut u8,
    layout: Layout,
}

// 缓冲区只由持有者独占使用。
unsafe impl Send for AlignedBuf {}

impl AlignedBuf {
    fn new(size: usize, align: usize) -> Self {
        let layout = Layout::from_size_align(size, align).expect("valid alignment");
        let ptr = unsafe { alloc::alloc_zeroed(layout) };
        if ptr.is_null() {
            alloc::handle_alloc_error(layout);
        }
        AlignedBuf { ptr, layout }
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.layout.size()) }
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.layout.size()) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        unsafe { alloc::dealloc(self.ptr, self.layout) };
    }
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn from_wide_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end])
        .to_string_lossy()
        .into_owned()
}

fn windows_dir() -> Option<PathBuf> {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize >= buf.len() {
        return None;
    }
    Some(PathBuf::from(from_wide_nul(&buf)))
}

/// 取路径的盘符根目录并大写，用于比较，如 `c:\windows` → `C:\`。
fn root_key(p: &Path) -> String {
    let s = p.to_string_lossy();
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(l), Some(':')) => format!("{}:\\", l.to_ascii_uppercase()),
        _ => s.to_uppercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        // PowerShell: [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('abc'))
        assert_eq!(encode_command("abc"), "YQBiAGMA");
    }

    #[test]
    fn format_script_checks_serial_and_quotes_label() {
        let req = FormatRequest {
            root: "e:\\".into(),
            fs_type: "exfat".into(),
            label: "O'Brien".into(),
            expected_serial: 0x1A2B_3C4D,
        };
        let s = format_script('e', &req, Path::new(r"C:\t\err.txt")).unwrap();
        assert!(s.contains("DriveLetter='E:'"));
        assert!(s.contains(&format!("-ne {}", 0x1A2B_3C4Du32)), "{s}");
        assert!(s.contains("-FileSystem 'exFAT'"));
        assert!(s.contains("-NewFileSystemLabel 'O''Brien'"));
        assert!(s.contains("exit 3"));
        assert!(!s.contains("-Full"), "必须是快速格式化");

        let no_label = FormatRequest {
            label: String::new(),
            ..req.clone()
        };
        assert!(
            !format_script('E', &no_label, Path::new("x"))
                .unwrap()
                .contains("NewFileSystemLabel")
        );
        let bad = FormatRequest {
            fs_type: "ReFS".into(),
            ..req
        };
        assert!(format_script('E', &bad, Path::new("x")).is_err());
    }

    #[test]
    fn system_volume_has_storage_info() {
        let p = WindowsPlatform::new();
        let sys = p
            .list_volumes()
            .unwrap()
            .into_iter()
            .find(|v| v.is_system)
            .unwrap();
        // 系统盘不会是 SD 卡；查询可能因环境不同返回 Unknown，但不能出错崩溃。
        assert!(!matches!(sys.bus, BusType::Sd | BusType::Mmc), "{sys:?}");
        assert!(sys.cluster_size >= 512, "{sys:?}");
        assert_eq!(p.volume_serial(&sys.root).unwrap(), sys.serial);
    }

    #[test]
    fn own_machine_names_are_recognised() {
        for own in ["localhost", "LOCALHOST", "127.0.0.1", "127.1.2.3", "::1"] {
            assert!(is_this_machine(own), "{own}");
        }
        assert!(is_this_machine("0--1.ipv6-literal.net"));
        // 文档用的保留网段，不会是任何一块网卡的地址。
        assert!(!is_this_machine("192.0.2.77"));
        assert_eq!(
            unc_server(Path::new(r"\\?\UNC\localhost\c$\x")).as_deref(),
            Some("localhost")
        );
        assert!(is_device_bus(0x07) && !is_device_bus(0) && !is_device_bus(0x0E));
    }

    #[test]
    fn every_adapter_address_of_this_machine_is_local() {
        // 不发任何数据：连接一个 UDP 套接字只是让系统选出出口网卡的地址。
        let mut addresses: Vec<IpAddr> = std::env::var("COMPUTERNAME")
            .ok()
            .and_then(|n| (n.as_str(), 0u16).to_socket_addrs().ok())
            .map(|list| list.map(|a| a.ip()).collect())
            .unwrap_or_default();
        if let Ok(socket) = UdpSocket::bind("0.0.0.0:0")
            && socket.connect("192.0.2.1:9").is_ok()
            && let Ok(local) = socket.local_addr()
        {
            addresses.push(local.ip());
        }
        for ip in addresses {
            // 链路本地的 IPv6 离开网卡编号绑不了，按「说不清」处理，也算本机。
            assert!(is_local_address(ip), "{ip}");
            if let IpAddr::V4(v4) = ip {
                assert!(is_this_machine(&v4.to_string()), "{v4}");
            }
        }
    }

    #[test]
    fn unsure_servers_are_treated_as_this_machine() {
        let own = vec!["mybox".to_string()];
        let local = |ip: IpAddr| ip == IpAddr::from([192, 168, 1, 20]);
        let nas = |name: &str| -> io::Result<Vec<IpAddr>> {
            match name {
                "nas" => Ok(vec![IpAddr::from([192, 168, 1, 50])]),
                "alias" => Ok(vec![
                    IpAddr::from([10, 0, 0, 1]),
                    IpAddr::from([192, 168, 1, 20]),
                ]),
                _ => Err(io::Error::other("unknown host")),
            }
        };
        let check = |server: &str| server_is_local(server, &own, &nas, &local);
        assert!(check("MyBox") && check("mybox.lan") && check("192.168.1.20"));
        // 别名指向本机的某块网卡；解析不了；带网卡编号的链路本地地址。
        assert!(check("alias") && check("mystery"));
        assert!(check("fe80--1s4.ipv6-literal.net"));
        assert!(!check("nas") && !check("192.168.1.50"));
    }

    #[test]
    fn verbatim_paths() {
        assert_eq!(verbatim(Path::new(r"C:\a\b")), PathBuf::from(r"\\?\C:\a\b"));
        assert_eq!(
            verbatim(Path::new("C:/a/./x/../b")),
            PathBuf::from(r"\\?\C:\a\b")
        );
        assert_eq!(verbatim(Path::new(r"C:\")), PathBuf::from(r"\\?\C:\"));
        assert_eq!(
            verbatim(Path::new(r"\\srv\share\d")),
            PathBuf::from(r"\\?\UNC\srv\share\d")
        );
        assert_eq!(verbatim(Path::new(r"\\?\C:\x")), PathBuf::from(r"\\?\C:\x"));
        assert_eq!(verbatim(Path::new(r"rel\x")), PathBuf::from(r"rel\x"));
    }

    #[test]
    fn rename_no_replace_handles_long_paths() {
        let dir = tempfile::tempdir().unwrap();
        let mut deep = dir.path().to_path_buf();
        for i in 0..6 {
            deep.push(format!("{i}-{}", "长路径目录".repeat(8)));
        }
        std::fs::create_dir_all(&deep).unwrap();
        let from = deep.join("a.bin");
        let to = deep.join("b.bin");
        assert!(to.as_os_str().len() > 300);
        std::fs::write(&from, b"x").unwrap();
        rename_no_replace(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"x");
        std::fs::write(&from, b"y").unwrap();
        assert_eq!(
            rename_no_replace(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
