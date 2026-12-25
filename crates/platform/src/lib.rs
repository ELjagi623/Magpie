//! 平台相关实现：卷枚举、卷信息、绕过缓存的读取、不覆盖的重命名、
//! 快速格式化、安全弹出。
//!
//! core 只通过 [`Platform`] 接口和本 crate 的几个函数访问平台能力，
//! 测试时用 [`mock::MockPlatform`] 替换。

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub mod identity;
pub mod mock;
#[cfg(windows)]
mod recycle_bin;
#[cfg(windows)]
mod shell_thumb;
pub mod text;
#[cfg(windows)]
mod wic;
#[cfg(windows)]
mod windows;

/// 系统报告的驱动器类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveKind {
    Removable,
    Fixed,
    Remote,
    CdRom,
    RamDisk,
    Unknown,
}

/// 存储设备所在的总线（取自 STORAGE_DEVICE_DESCRIPTOR）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusType {
    Sd,
    Mmc,
    Usb,
    Sata,
    Nvme,
    Other,
    /// 查询失败或无法判断。
    Unknown,
}

/// 一个已挂载卷的信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    /// 卷根目录，如 `E:\`。
    pub root: PathBuf,
    pub label: String,
    /// 卷序列号（`vol` 命令显示的 XXXX-XXXX）。
    pub serial: u32,
    /// 文件系统，如 `exFAT`、`FAT32`、`NTFS`。
    pub fs_type: String,
    pub total_bytes: u64,
    /// 当前用户可用的剩余空间。
    pub free_bytes: u64,
    pub kind: DriveKind,
    /// 是否为系统盘（Windows 所在卷）。
    pub is_system: bool,
    /// 设备总线类型。
    pub bus: BusType,
    /// 设备报告为可移动介质（读卡器即使显示为「本地磁盘」，有时也会报告此标志）。
    pub removable_media: bool,
    /// 卷根目录下有页面文件（pagefile.sys / swapfile.sys）。
    pub has_pagefile: bool,
    /// 簇（分配单元）大小，字节；0 表示未知。用于估算拷贝实际占用的空间。
    pub cluster_size: u64,
    /// 卷的 GUID 路径，如 `\\?\Volume{…}\`；查询不到为 `None`。
    ///
    /// 可移动介质的卷 GUID 往往跟读卡器槽位走而不是跟卡走，**不能用来区分素材卡**，
    /// 只用于辨认硬盘。
    pub volume_guid: Option<String>,
    /// 介质变化计数（每换一次介质递增）。取不到为 `None`，只作为额外信号。
    pub media_change_count: Option<u32>,
}

/// 快速格式化请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatRequest {
    /// 卷根目录，如 `E:\`。
    pub root: PathBuf,
    /// 文件系统：`FAT32` / `exFAT` / `FAT` / `NTFS`。
    pub fs_type: String,
    /// 新卷标（保留原卷标）。
    pub label: String,
    /// 执行格式化的瞬间再核对一次序列号，不一致则不格式化。
    pub expected_serial: u32,
}

impl VolumeInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }
}

/// 以 `XXXX-XXXX` 形式显示卷序列号（与 Windows `vol` 命令一致）。
pub fn format_serial(serial: u32) -> String {
    format!("{:04X}-{:04X}", serial >> 16, serial & 0xFFFF)
}

/// 认盘用的卷身份（第二轮 P6）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeIdentity {
    /// 卷 GUID 路径（`\\?\Volume{…}\`）；查不到为 `None`。
    pub volume_guid: Option<String>,
    pub serial: u32,
    pub label: String,
    pub fs_type: String,
    pub total_bytes: u64,
    /// 现在的挂载点，如 `E:\`。
    pub mount_root: PathBuf,
}

impl From<&VolumeInfo> for VolumeIdentity {
    fn from(v: &VolumeInfo) -> Self {
        VolumeIdentity {
            volume_guid: v.volume_guid.clone(),
            serial: v.serial,
            label: v.label.clone(),
            fs_type: v.fs_type.clone(),
            total_bytes: v.total_bytes,
            mount_root: v.root.clone(),
        }
    }
}

/// 一个卷的数据实际放在哪里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeBacking {
    /// 直接在物理磁盘上（或在网络上的另一台机器上）。
    Direct,
    /// 数据是别的卷上的文件（挂载的 VHD / VHDX 等）；列出承载它的各卷的挂载根。
    HostedOn(Vec<PathBuf>),
}

/// 系统给出的一张缩略图：`rgb` 是自上而下、逐像素 R G B 的数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// 一个卷的回收站现在的情况（只报告事实，能不能用由 core 判断）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecycleBinState {
    /// 回收站里现在已经占用的字节数。
    pub used_bytes: u64,
    /// 系统设置里这个卷的回收站容量上限；系统里没有记录为 `None`。
    pub capacity_bytes: Option<u64>,
    /// 被设置（本卷、全局或组策略）成删除时不进回收站。
    pub disabled: bool,
}

/// [`Platform::recycle`] 没有成功。
#[derive(Debug)]
pub enum RecycleError {
    /// 没删成，原文件还在原处。
    Failed(io::Error),
    /// 系统表示这次删除不会进回收站（会变成永久删除）：动手前已经否决，原文件还在。
    WouldNotRecycle,
    /// 原处的文件没了，但没有它进了回收站的证据。调用方必须停下来。
    Unconfirmed(String),
}

/// core 使用的平台能力。
pub trait Platform: Send + Sync {
    /// 向系统要一个文件的缩略图（选片里的视频用）。只读该文件。拿不到返回错误；
    /// 默认实现是「不支持」。
    fn shell_thumbnail(&self, _path: &Path, _edge: u32) -> io::Result<ShellImage> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// 用系统自带的图像解码器解一张图（选片里内嵌预览不够大的 RAW 用，Windows 上是
    /// WIC，能解哪些 RAW 取决于装没装 RAW 图像扩展）。只读该文件；默认实现是「不支持」。
    fn decode_image(&self, _path: &Path) -> io::Result<ShellImage> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// 用系统默认程序打开一个文件（视频放不了时交给系统播放器）。调用方负责只传视频等
    /// 安全的文件类型；默认实现是「不支持」。
    fn open_file(&self, _path: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// 路径所在卷的身份（[`Platform::volume_of`] 的身份部分）。
    fn volume_identity(&self, path: &Path) -> io::Result<VolumeIdentity> {
        self.volume_of(path).map(|v| VolumeIdentity::from(&v))
    }

    /// 按卷 GUID 找现在挂载着的卷（不论挂在哪个盘符）。没有挂载返回 `Ok(None)`。
    fn find_volume_by_guid(&self, guid: &str) -> io::Result<Option<VolumeInfo>>;

    /// 一个卷（按挂载根）的数据实际放在哪里。**查不清必须返回错误**，调用方按
    /// 「不能确定它在素材卡之外」处理。
    fn volume_backing(&self, root: &Path) -> io::Result<VolumeBacking>;

    /// 列出当前已挂载、可读取的本地卷。
    ///
    /// 不包括网络驱动器和光驱（网络盘断开时查询可能长时间卡住）；
    /// 没插卡的读卡器空槽位读不到卷信息，会被跳过。
    fn list_volumes(&self) -> io::Result<Vec<VolumeInfo>>;

    /// 查询某个路径所在的卷。路径不必存在，会使用其最近的已存在上级目录。
    fn volume_of(&self, path: &Path) -> io::Result<VolumeInfo>;

    /// 快速格式化一个卷。调用前所有安全检查必须已由 core 完成；
    /// 实现方在执行前还要核对 `expected_serial`。Windows 上会弹出 UAC 请求管理员权限。
    fn format_volume(&self, req: &FormatRequest) -> io::Result<()>;

    /// 安全弹出卷（锁定、卸载、弹出介质）。
    fn eject(&self, root: &Path) -> io::Result<()>;

    /// 只查询卷序列号（很快，拷贝时每个文件都会调用，用来发现中途换卡）。
    /// 卷不存在或未就绪时返回错误。
    fn volume_serial(&self, root: &Path) -> io::Result<u32>;

    /// 只查询介质变化计数（很快）。取不到（不支持、卷不存在等）返回 `None`。
    fn media_change_count(&self, root: &Path) -> Option<u32>;

    /// 打开卡上文件做「清卡前核对」读取：尽量绕过系统缓存，确保读到的是卡上现在的内容。
    /// 单独成一个接口，也便于测试统计核对时读了哪些文件。
    fn open_card_file(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        open_uncached(path).map(|(reader, _)| reader)
    }

    /// 打开一个文件做「完整核实」读取（卡上文件和本地副本都走这里）。返回
    /// `(reader, uncached)`；`uncached = false` 表示这个位置不支持绕过系统缓存，读到的
    /// 不一定是介质上现在的内容，核实不能据此下结论。
    fn open_for_verify(&self, path: &Path) -> io::Result<(Box<dyn Read + Send>, bool)> {
        open_uncached(path)
    }

    /// 查一个卷的回收站。查不出来返回错误（调用方按不能删处理）；默认实现是「不支持」。
    fn recycle_bin(&self, _volume: &VolumeInfo) -> io::Result<RecycleBinState> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// 把**一个普通文件**放进系统回收站，成功时返回它在回收站里的位置。**绝不永久删除**：
    /// 做不到放进回收站就返回错误。调用方要先用 [`Platform::recycle_bin`] 做预检。
    fn recycle(&self, _path: &Path) -> Result<PathBuf, RecycleError> {
        Err(RecycleError::Failed(io::Error::from(
            io::ErrorKind::Unsupported,
        )))
    }

    /// 打开系统文件管理器并选中 `path`（用于查看校验清单）。只读操作。
    fn reveal_in_file_manager(&self, path: &Path) -> io::Result<()>;
}

/// 在存在期间阻止系统自动睡眠（长时间拷贝时读卡器不会被断电）。
/// Windows 的执行状态按线程生效：必须在执行任务的线程里创建，任务结束时丢弃。
pub struct KeepAwake {
    _private: (),
}

impl KeepAwake {
    pub fn new() -> Self {
        #[cfg(windows)]
        windows::set_keep_awake(true);
        KeepAwake { _private: () }
    }
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        #[cfg(windows)]
        windows::set_keep_awake(false);
    }
}

/// 当前操作系统的平台实现。
pub fn system() -> Box<dyn Platform> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsPlatform::new())
    }
    #[cfg(not(windows))]
    {
        compile_error!("only the Windows platform is implemented so far");
    }
}

/// 以**绕过系统文件缓存**的方式打开文件用于校验读取，确保读到的是磁盘上的真实数据。
///
/// 返回 `(reader, uncached)`：若当前文件系统不支持无缓存读取（如部分网络盘），
/// 会退回普通读取并返回 `uncached = false`，由调用方记录警告。
pub fn open_uncached(path: &Path) -> io::Result<(Box<dyn Read + Send>, bool)> {
    #[cfg(windows)]
    {
        match windows::UncachedReader::open(path) {
            Ok(r) => return Ok((Box::new(r), true)),
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
            Err(e) => return Err(e),
        }
    }
    Ok((Box::new(std::fs::File::open(path)?), false))
}

/// 用 `replacement` 的内容原子替换已经存在的 `target`（Windows 上是 `ReplaceFileW`：
/// 保留原文件的创建时间、权限和附加数据流）。原来的内容改名成 `backup` 留着，由调用方
/// 复核通过后删除。
///
/// **失败时磁盘上可能处于中间状态**（`ReplaceFileW` 的个别错误码下原名暂时不存在），
/// 调用方必须查看三个路径的实际情况后再决定删什么。
pub fn replace_file(target: &Path, replacement: &Path, backup: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::replace_file(target, replacement, backup)
    }
    #[cfg(not(windows))]
    {
        std::fs::copy(target, backup)?;
        std::fs::rename(replacement, target)
    }
}

/// 把 `from` 改名为 `to` 并覆盖已有的 `to`，落盘后才返回（`MoveFileExW` 带
/// `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`）。
pub fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::rename_over(from, to)
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

/// 设上或去掉「隐藏」属性。别的属性不动。非 Windows 平台什么也不做。
pub fn set_hidden(path: &Path, hidden: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::set_hidden(path, hidden)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, hidden);
        Ok(())
    }
}

/// 重命名文件，但**目标已存在时失败**（`ErrorKind::AlreadyExists`），绝不覆盖。
/// Windows 上同时要求重命名操作写透到磁盘后才返回。
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows::rename_no_replace(from, to)
    }
    #[cfg(not(windows))]
    {
        // 非 Windows 平台后续用 renameat2(RENAME_NOREPLACE) / renamex_np 实现。
        if to.exists() {
            return Err(text::Message::new(
                "platform.target_exists",
                "The destination already exists",
            )
            .into_io(io::ErrorKind::AlreadyExists));
        }
        std::fs::rename(from, to)
    }
}

/// 一个文件或目录此刻的元数据（见 [`file_stat`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStat {
    pub is_dir: bool,
    pub size: u64,
    pub modified: SystemTime,
    /// 文件系统记录的「元数据最后变化时间」（NTFS 的 ChangeTime，Windows FILETIME 单位）。
    /// 改内容后即使把修改时间改回去它也会变；取不到为 0。
    pub change_time: i64,
    /// `卷序列号:文件索引`。同一卷内改名、移动后不变；取不到为 `None`。
    pub file_id: Option<String>,
}

/// 读一个文件或目录的元数据。只用「读属性」权限打开，不读内容、不写任何东西。
pub fn file_stat(path: &Path) -> io::Result<FileStat> {
    #[cfg(windows)]
    {
        windows::file_stat(path)
    }
    #[cfg(not(windows))]
    {
        let m = std::fs::metadata(path)?;
        Ok(FileStat {
            is_dir: m.is_dir(),
            size: m.len(),
            modified: m.modified()?,
            change_time: 0,
            file_id: None,
        })
    }
}

/// 本进程到目前为止占用内存（工作集）的峰值，字节。取不到为 `None`。性能测试用。
pub fn peak_memory_bytes() -> Option<u64> {
    #[cfg(windows)]
    {
        windows::peak_memory_bytes()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// 让**当前线程**进入（`true`）或退出后台模式：处理器、读盘、内存优先级都降低，给拷贝
/// 和核实让路（R16.5）。成功返回 `true`；已经在该模式里时 Windows 报失败，无害。
pub fn set_thread_background(on: bool) -> bool {
    #[cfg(windows)]
    {
        windows::set_thread_background(on)
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        false
    }
}

/// 找到路径本身或最近的已存在上级目录。
pub(crate) fn nearest_existing(path: &Path) -> Option<&Path> {
    path.ancestors()
        .find(|p| !p.as_os_str().is_empty() && p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_format_matches_vol_command() {
        assert_eq!(format_serial(0x1A2B_3C4D), "1A2B-3C4D");
        assert_eq!(format_serial(0x0000_00FF), "0000-00FF");
    }

    #[test]
    fn rename_no_replace_refuses_to_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, b"new").unwrap();
        std::fs::write(&b, b"old").unwrap();
        let err = rename_no_replace(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&b).unwrap(), b"old");
        assert!(a.exists());

        let c = dir.path().join("c");
        rename_no_replace(&a, &c).unwrap();
        assert_eq!(std::fs::read(&c).unwrap(), b"new");
        assert!(!a.exists());
    }

    #[test]
    fn uncached_read_returns_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        // 选一个不是扇区整数倍的长度，覆盖末尾不足一块的情况。
        for len in [0usize, 1, 4095, 4096, 1_048_577, 3_000_001] {
            let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            let p = dir.path().join(format!("f{len}"));
            std::fs::write(&p, &data).unwrap();
            let (mut r, uncached) = open_uncached(&p).unwrap();
            assert!(uncached || cfg!(not(windows)), "本地 NTFS 应支持无缓存读取");
            let mut got = Vec::new();
            r.read_to_end(&mut got).unwrap();
            assert_eq!(got.len(), data.len());
            assert!(got == data, "长度 {len} 内容不一致");
        }
    }

    /// 真实平台只读检查：本机固定盘能查到卷 GUID。只查询卷信息，不写任何东西。
    #[test]
    fn volume_guid_present() {
        let p = system();
        let mut paths = vec![std::env::current_dir().unwrap()];
        for root in ["C:\\", "D:\\"] {
            if Path::new(root).is_dir() {
                paths.push(PathBuf::from(root));
            }
        }
        for path in paths {
            let v = p.volume_of(&path).unwrap();
            let guid = v.volume_guid.clone().unwrap_or_default();
            println!(
                "{} guid={guid} serial={} media_change_count={:?}",
                v.root.display(),
                format_serial(v.serial),
                v.media_change_count
            );
            assert!(
                guid.starts_with(r"\\?\Volume{") && guid.ends_with(r"}\"),
                "{}: {guid:?}",
                v.root.display()
            );
            // 轻量查询与完整查询一致（取不到时两边都是 None）。
            assert_eq!(p.media_change_count(&v.root), v.media_change_count);
        }
    }

    /// 真实平台只读检查（P6）：预设指向项目 `.pipeline\testdata\` 下的目录时认得出来、
    /// GUID 非空；C: 和 D: 是不同的身份；本机硬盘的数据直接在物理盘上（否则清卡时
    /// 任何本地备份都会被当成「查不清」）。只查询，不写任何东西。
    #[test]
    fn real_preset_identity() {
        use crate::identity::{
            Location, Match, VolumeStamp, check_path, compare, locate, real_path, relative_to,
        };
        let p = system();
        // 项目里的 testdata；不在时用 crate 自己的目录（同一个卷）。
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let testdata = crate_dir.join(r"..\..\.pipeline\testdata");
        let folder = real_path(if testdata.is_dir() {
            &testdata
        } else {
            crate_dir
        })
        .unwrap();
        let volume = p.volume_of(&folder).unwrap();
        let stamp = VolumeStamp::from(&volume);
        let identity = p.volume_identity(&folder).unwrap();
        assert_eq!(identity.mount_root, volume.root);
        assert!(stamp.guid.is_some(), "{volume:?}");
        let rel = relative_to(&volume.root, &folder).unwrap();
        println!("{} rel={rel} stamp={stamp:?}", folder.display());
        match locate(&stamp, &rel, &folder, p.as_ref()) {
            Location::Connected { path, volume } => {
                assert!(volume.volume_guid.is_some() && volume.free_bytes > 0);
                assert_eq!(
                    path.to_string_lossy().to_lowercase(),
                    folder.to_string_lossy().to_lowercase()
                );
            }
            other => panic!("应为已连接：{other:?}"),
        }
        assert!(matches!(
            check_path(&folder, Some(&stamp), p.as_ref()),
            Location::Connected { .. }
        ));
        let by_guid = p
            .find_volume_by_guid(stamp.guid.as_deref().unwrap())
            .unwrap()
            .expect("按 GUID 找得到本机硬盘");
        assert_eq!(by_guid.serial, volume.serial);
        // 不存在的 GUID：没有挂载，不是错误。
        let none = p
            .find_volume_by_guid(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\")
            .unwrap();
        assert!(none.is_none(), "{none:?}");

        let mut roots = vec![volume.root.clone()];
        for root in ["C:\\", "D:\\"] {
            if Path::new(root).is_dir() {
                roots.push(PathBuf::from(root));
            }
        }
        for root in &roots {
            let backing = p.volume_backing(root);
            println!("{} backing={backing:?}", root.display());
            assert!(
                matches!(backing, Ok(VolumeBacking::Direct)),
                "{}: {backing:?}",
                root.display()
            );
        }
        if Path::new("C:\\").is_dir() && Path::new("D:\\").is_dir() {
            let c = p.volume_of(Path::new("C:\\")).unwrap();
            let d = p.volume_of(Path::new("D:\\")).unwrap();
            assert_eq!(compare(&VolumeStamp::from(&c), &d), Match::Different);
            assert_eq!(compare(&VolumeStamp::from(&d), &c), Match::Different);
            assert_eq!(compare(&VolumeStamp::from(&c), &c), Match::Same);
        }
    }

    #[test]
    fn system_platform_lists_system_volume() {
        let p = system();
        let vols = p.list_volumes().unwrap();
        assert!(vols.iter().any(|v| v.is_system), "{vols:?}");
        let here = p.volume_of(&std::env::current_dir().unwrap()).unwrap();
        assert!(here.total_bytes > 0);
    }
}
