//! 测试用的模拟平台：卷列表由测试代码设定，卷根目录通常是临时文件夹。
//! 格式化和弹出不会碰真实磁盘，只记录调用并修改模拟的卷列表。
//!
//! 换卡的模拟方式：同一个根目录（同一盘符）上用 [`MockPlatform::swap_media`] 换掉目录内容，
//! 序列号、卷标、容量、卷 GUID（跟读卡器槽位走）都可以保持不变，只有介质变化计数递增——
//! 这正是序列号为 `0000-0000` 的同型号卡在真实读卡器里的样子。把卷的
//! `media_change_count` 设为 `None` 可以模拟读不到计数的读卡器。
//! 在拷贝过程中换卡：在拷贝引擎的事件回调里调用 [`MockPlatform::swap_media`]
//! （回调在拷贝线程上同步执行，发生在两个文件之间）。

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use crate::{
    BusType, DriveKind, FormatRequest, Platform, RecycleBinState, RecycleError, ShellImage,
    VolumeBacking, VolumeInfo, open_uncached,
};

pub type VerifyReadHook = Box<dyn FnMut(usize) + Send>;

#[derive(Default)]
pub struct MockPlatform {
    volumes: Mutex<Vec<VolumeInfo>>,
    /// 已执行的格式化请求。
    pub formatted: Mutex<Vec<FormatRequest>>,
    /// 已弹出的卷。
    pub ejected: Mutex<Vec<PathBuf>>,
    /// 设置后，下一次格式化返回这个错误（模拟用户取消 UAC 等）。
    pub fail_format: Mutex<Option<io::ErrorKind>>,
    /// 清卡前核对时读过的卡上文件（见 [`Platform::open_card_file`]）。
    pub card_reads: Mutex<Vec<PathBuf>>,
    /// 完整核实读过的文件（见 [`Platform::open_for_verify`]）。
    pub verify_reads: Mutex<Vec<PathBuf>>,
    /// 模拟「不支持绕过缓存读取」的位置：这些目录下的文件核实时返回 `uncached = false`。
    pub cached_only: Mutex<Vec<PathBuf>>,
    /// 每次核实读取打开文件之前调用，参数是这是第几次（从 1 开始）。用来在核实途中的
    /// 确定时刻换卡或取消。
    pub on_verify_read: Mutex<Option<VerifyReadHook>>,
    /// 请求在文件管理器里定位过的路径（不会真的打开窗口）。
    pub revealed: Mutex<Vec<PathBuf>>,
    /// 卷根 → 数据实际放在哪些卷上（模拟挂载的虚拟磁盘）；`None` 表示查不清。
    /// 没列出的卷是普通卷。
    backing: Mutex<HashMap<PathBuf, Option<Vec<PathBuf>>>>,
    /// 系统缩略图接口的闸门：`Some(false)` 关着（调用卡住），`Some(true)` 放行并给出
    /// 一张纯灰图；`None`（默认）表示不支持。
    shell_gate: Mutex<Option<bool>>,
    shell_open: Condvar,
    /// 系统图像解码器能解的文件和结果；没列出的文件按「没有解码器」处理。
    decodable: Mutex<HashMap<PathBuf, ShellImage>>,
    /// 系统图像解码器被要求解过的文件。
    pub decode_calls: Mutex<Vec<PathBuf>>,
    /// 请求用默认程序打开过的文件（不会真的打开）。
    pub opened: Mutex<Vec<PathBuf>>,
    /// 模拟的回收站。**从不碰系统回收站。**
    recycle: Mutex<MockRecycle>,
    /// 放进模拟回收站的文件：`(原路径, 现在的位置)`。
    pub recycled: Mutex<Vec<(PathBuf, PathBuf)>>,
}

/// 模拟回收站的设置。
#[derive(Default)]
pub struct MockRecycle {
    /// 文件挪到这个目录里；没设置时 [`Platform::recycle`] 一律失败。
    pub dir: Option<PathBuf>,
    /// 查询回收站时返回错误。
    pub query_fails: bool,
    /// `None` 表示默认情况：可用、空的、容量很大。
    pub state: Option<RecycleBinState>,
    /// 删这些路径时模拟「系统不肯放进回收站」。
    pub would_not_recycle: Vec<PathBuf>,
    /// 删这些路径时模拟「文件没了，但回收站里没有」。
    pub vanish: Vec<PathBuf>,
}

impl MockPlatform {
    /// 之后对 `path` 的系统解码返回这张图。
    pub fn set_decodable(&self, path: &Path, image: ShellImage) {
        self.decodable
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), image);
    }

    /// 之后对系统缩略图接口的调用卡住，直到 [`Self::release_shell_thumbnails`]。
    pub fn hold_shell_thumbnails(&self) {
        *self.shell_gate.lock().unwrap() = Some(false);
    }

    pub fn release_shell_thumbnails(&self) {
        *self.shell_gate.lock().unwrap() = Some(true);
        self.shell_open.notify_all();
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// 改模拟回收站的设置。
    pub fn set_recycle(&self, f: impl FnOnce(&mut MockRecycle)) {
        f(&mut self.recycle.lock().unwrap());
    }

    /// 插入（或替换同根目录的）卷。
    pub fn insert(&self, vol: VolumeInfo) {
        let mut v = self.volumes.lock().unwrap();
        v.retain(|x| x.root != vol.root);
        v.push(vol);
    }

    /// 移除卷（模拟拔卡）。
    pub fn remove(&self, root: &Path) {
        self.volumes.lock().unwrap().retain(|x| x.root != root);
    }

    /// 修改某个卷的属性。
    pub fn update_volume(&self, root: &Path, f: impl FnOnce(&mut VolumeInfo)) {
        let mut vols = self.volumes.lock().unwrap();
        let vol = vols
            .iter_mut()
            .find(|v| v.root == root)
            .expect("mock volume exists");
        f(vol);
    }

    /// 让 `root` 卷变成一个虚拟磁盘：它的数据是 `hosts` 这些卷上的文件。
    pub fn set_hosted_on(&self, root: &Path, hosts: Vec<PathBuf>) {
        self.backing
            .lock()
            .unwrap()
            .insert(root.to_path_buf(), Some(hosts));
    }

    /// 让「`root` 卷的数据实际放在哪」查不出来。
    pub fn set_backing_unknown(&self, root: &Path) {
        self.backing
            .lock()
            .unwrap()
            .insert(root.to_path_buf(), None);
    }

    /// 介质变化计数加一（卷一直在，但系统报告换过介质）。计数不可用时什么都不做。
    pub fn bump_media_change(&self, root: &Path) {
        self.update_volume(root, |v| {
            v.media_change_count = v.media_change_count.map(|n| n + 1);
        });
    }

    /// 换卡：把 `root` 目录的内容整个换成 `new_content` 目录的内容（保留修改时间），
    /// 并让介质变化计数加一。卷信息的其它字段保持不变。
    pub fn swap_media(&self, root: &Path, new_content: &Path) -> io::Result<()> {
        clear_dir(root)?;
        copy_tree(new_content, root)?;
        if self.volumes.lock().unwrap().iter().any(|v| v.root == root) {
            self.bump_media_change(root);
        }
        Ok(())
    }

    /// 构造一个可移动卷（读卡器里的卡）。
    pub fn removable(root: impl Into<PathBuf>, label: &str, serial: u32) -> VolumeInfo {
        let root = root.into();
        // 卷 GUID 跟「读卡器槽位」（这里就是根目录）走，换卡不变。
        let slot: u64 = root
            .to_string_lossy()
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325, |h, b| {
                (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
            });
        VolumeInfo {
            root,
            label: label.to_string(),
            serial,
            fs_type: "exFAT".into(),
            total_bytes: 64 << 30,
            free_bytes: 32 << 30,
            kind: DriveKind::Removable,
            is_system: false,
            bus: BusType::Usb,
            removable_media: true,
            has_pagefile: false,
            cluster_size: 0,
            volume_guid: Some(format!(r"\\?\Volume{{mock-{slot:016x}}}\")),
            media_change_count: Some(1),
        }
    }

    /// 构造一个固定硬盘卷。
    pub fn fixed(root: impl Into<PathBuf>, label: &str, serial: u32) -> VolumeInfo {
        VolumeInfo {
            kind: DriveKind::Fixed,
            bus: BusType::Sata,
            removable_media: false,
            fs_type: "NTFS".into(),
            media_change_count: None,
            ..Self::removable(root, label, serial)
        }
    }
}

fn clear_dir(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if p.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            let modified = entry.metadata()?.modified()?;
            fs::copy(&src, &dst)?;
            fs::File::options()
                .write(true)
                .open(&dst)?
                .set_modified(modified)?;
        }
    }
    Ok(())
}

impl Platform for MockPlatform {
    fn decode_image(&self, path: &Path) -> io::Result<ShellImage> {
        self.decode_calls.lock().unwrap().push(path.to_path_buf());
        self.decodable
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))
    }

    fn open_file(&self, path: &Path) -> io::Result<()> {
        self.opened.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }

    fn shell_thumbnail(&self, _path: &Path, _edge: u32) -> io::Result<ShellImage> {
        let mut gate = self.shell_gate.lock().unwrap();
        while *gate == Some(false) {
            gate = self.shell_open.wait(gate).unwrap();
        }
        match *gate {
            Some(_) => Ok(ShellImage {
                width: 64,
                height: 36,
                rgb: vec![128; 64 * 36 * 3],
            }),
            None => Err(io::Error::from(io::ErrorKind::Unsupported)),
        }
    }

    fn recycle_bin(&self, _volume: &VolumeInfo) -> io::Result<RecycleBinState> {
        let mock = self.recycle.lock().unwrap();
        if mock.query_fails {
            return Err(io::Error::other("mock: recycle bin query failed"));
        }
        Ok(mock.state.clone().unwrap_or(RecycleBinState {
            used_bytes: 0,
            capacity_bytes: Some(1 << 40),
            disabled: false,
        }))
    }

    fn recycle(&self, path: &Path) -> Result<PathBuf, RecycleError> {
        let mock = self.recycle.lock().unwrap();
        if mock.would_not_recycle.iter().any(|p| p == path) {
            return Err(RecycleError::WouldNotRecycle);
        }
        if mock.vanish.iter().any(|p| p == path) {
            fs::remove_file(path).map_err(RecycleError::Failed)?;
            return Err(RecycleError::Unconfirmed("mock: not in the bin".into()));
        }
        let Some(dir) = mock.dir.clone() else {
            return Err(RecycleError::Failed(io::Error::other(
                "mock: no recycle bin directory",
            )));
        };
        fs::create_dir_all(&dir).map_err(RecycleError::Failed)?;
        let mut recycled = self.recycled.lock().unwrap();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let to = dir.join(format!("{}-{name}", recycled.len()));
        fs::rename(path, &to).map_err(RecycleError::Failed)?;
        recycled.push((path.to_path_buf(), to.clone()));
        Ok(to)
    }

    fn list_volumes(&self) -> io::Result<Vec<VolumeInfo>> {
        Ok(self.volumes.lock().unwrap().clone())
    }

    /// 返回根目录是该路径前缀的、最长的那个卷；都不匹配时返回一个空间充足的固定盘。
    fn volume_of(&self, path: &Path) -> io::Result<VolumeInfo> {
        let vols = self.volumes.lock().unwrap();
        if let Some(v) = vols
            .iter()
            .filter(|v| path.starts_with(&v.root))
            .max_by_key(|v| v.root.as_os_str().len())
        {
            return Ok(v.clone());
        }
        Ok(VolumeInfo {
            label: "MockDisk".into(),
            total_bytes: 1 << 40,
            free_bytes: 1 << 39,
            ..Self::fixed(
                path.ancestors().last().unwrap_or(path),
                "MockDisk",
                0xDEAD_BEEF,
            )
        })
    }

    /// 只认设定过的卷。同一个 GUID 换根目录（换盘符）后从这里找得到。
    fn find_volume_by_guid(&self, guid: &str) -> io::Result<Option<VolumeInfo>> {
        Ok(self
            .volumes
            .lock()
            .unwrap()
            .iter()
            .find(|v| {
                v.volume_guid
                    .as_deref()
                    .is_some_and(|g| g.eq_ignore_ascii_case(guid))
            })
            .cloned())
    }

    fn volume_backing(&self, root: &Path) -> io::Result<VolumeBacking> {
        match self.backing.lock().unwrap().get(root) {
            None => Ok(VolumeBacking::Direct),
            Some(Some(hosts)) => Ok(VolumeBacking::HostedOn(hosts.clone())),
            Some(None) => Err(io::Error::other("mock: volume backing unknown")),
        }
    }

    /// 模拟格式化：核对序列号，清空卷根目录下的内容，换一个新序列号。
    fn format_volume(&self, req: &FormatRequest) -> io::Result<()> {
        if let Some(kind) = self.fail_format.lock().unwrap().take() {
            return Err(io::Error::new(kind, "mock: format failed"));
        }
        let mut vols = self.volumes.lock().unwrap();
        let vol = vols
            .iter_mut()
            .find(|v| v.root == req.root)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "mock: volume not found"))?;
        if vol.serial != req.expected_serial {
            return Err(io::Error::other("mock: serial mismatch, not formatted"));
        }
        clear_dir(&req.root)?;
        vol.serial = vol.serial.wrapping_add(0x1111);
        vol.label = req.label.clone();
        vol.fs_type = req.fs_type.clone();
        self.formatted.lock().unwrap().push(req.clone());
        Ok(())
    }

    fn eject(&self, root: &Path) -> io::Result<()> {
        let mut vols = self.volumes.lock().unwrap();
        let before = vols.len();
        vols.retain(|v| v.root != root);
        if vols.len() == before {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "mock: volume not found",
            ));
        }
        self.ejected.lock().unwrap().push(root.to_path_buf());
        Ok(())
    }

    fn volume_serial(&self, root: &Path) -> io::Result<u32> {
        self.volumes
            .lock()
            .unwrap()
            .iter()
            .find(|v| v.root == root)
            .map(|v| v.serial)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "mock: volume not found (card removed)",
                )
            })
    }

    fn media_change_count(&self, root: &Path) -> Option<u32> {
        self.volumes
            .lock()
            .unwrap()
            .iter()
            .find(|v| v.root == root)
            .and_then(|v| v.media_change_count)
    }

    fn open_card_file(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        self.card_reads.lock().unwrap().push(path.to_path_buf());
        open_uncached(path).map(|(reader, _)| reader)
    }

    fn open_for_verify(&self, path: &Path) -> io::Result<(Box<dyn Read + Send>, bool)> {
        let count = {
            let mut reads = self.verify_reads.lock().unwrap();
            reads.push(path.to_path_buf());
            reads.len()
        };
        // 钩子里要能操作这个模拟平台：先取出来，调用时不持锁。
        let hook = self.on_verify_read.lock().unwrap().take();
        if let Some(mut hook) = hook {
            hook(count);
            *self.on_verify_read.lock().unwrap() = Some(hook);
        }
        let (reader, uncached) = open_uncached(path)?;
        let cached_only = self.cached_only.lock().unwrap();
        let forced = cached_only.iter().any(|dir| path.starts_with(dir));
        Ok((reader, uncached && !forced))
    }

    fn reveal_in_file_manager(&self, path: &Path) -> io::Result<()> {
        self.revealed.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
}
