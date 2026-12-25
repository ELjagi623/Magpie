//! 「这个本地文件能不能算素材卡之外的一份副本」（第二轮 P5）。完整核实、清卡预检、
//! 执行前复核和删除每个文件之前都用这里的同一套判断。
//!
//! # 不变量
//!
//! **素材卡上的东西永远不能当成自己的备份。** 下面任何一条成立就不算副本：
//! 1. 路径是符号链接，或不是普通文件。
//! 2. 解析掉联接点、链接、替换盘符之后的真实路径在素材卡（或来源文件夹）里面。
//! 3. 它所在的卷就是素材卡那个卷（按原路径和真实路径各查一次）；文件夹来源在可移动介质
//!    上时，和它在同一个卷的一切都算在卡上。
//! 4. 文件系统给出的文件编号里的卷序列号等于素材卡的序列号（挡住换个路径访问同一张卡
//!    的写法，例如网络回环共享）。
//! 5. 和正要清除的那个卡上文件是同一个物理文件（文件编号相同）。
//! 6. 它所在的卷是一个虚拟磁盘，而那个磁盘文件（直接或层层嵌套地）放在素材卡上——例如
//!    卡上挂载出来的 VHD / VHDX。清卡会把它整个带走。见 [`hosted_on_card`]。
//!
//! **任何一项查不出来（拿不到文件编号、查不到所在卷、解析不了路径、说不清一个卷的数据
//! 实际放在哪里——例如加密容器、第三方虚拟盘、指向本机的网络共享）一律按不算处理。**

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cardcopy_platform::{BusType, DriveKind, Platform, VolumeBacking, VolumeInfo, file_stat};

use crate::card::{Card, CardKind};
use crate::fs_util::{comparable_path, simplify_verbatim};

/// 一份本地副本在被确认（读过全部内容）那一刻的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCopy {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    /// 文件系统记录的元数据最后变化时间（NTFS）；内容被改后即使把修改时间改回去它也会变。
    pub change_time: i64,
    /// `卷序列号:文件索引`。
    pub file_id: String,
}

impl LocalCopy {
    /// 现在看到的 `now` 是不是还是当初确认过内容的那个文件、而且之后没动过。
    pub fn unchanged(&self, now: &LocalCopy) -> bool {
        self.size == now.size
            && self.modified == now.modified
            && self.change_time == now.change_time
            && self.file_id == now.file_id
    }
}

/// 一个本地路径为什么现在不能算副本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotACopy {
    /// 不在了，或不再是普通文件。
    Gone,
    /// 和确认时不一样了。
    Changed,
    /// 在素材卡上，或就是卡上那个文件本身。
    OnCard,
    /// 查不清它是不是卡上的东西；附原因。
    Unidentifiable(String),
}

/// 针对一张卡的副本判定器。卷信息在一个判定器的生命周期里按目录缓存，所以每一轮检查
/// 应当新建一个；文件本身的状态每次都当场查。
pub struct CardGuard<'a> {
    platform: &'a dyn Platform,
    card: Card,
    kind: CardKind,
    /// 卡（来源文件夹）根目录，可比较形式。
    root: PathBuf,
    /// 真实卡的序列号。
    serial: Option<u32>,
    /// 来源文件夹所在的卷（只有文件夹来源需要）。
    source: Option<VolumeInfo>,
    /// 目录 → 所在卷的挂载根；查不到记错误说明。
    volumes: RefCell<HashMap<PathBuf, Result<PathBuf, String>>>,
    /// 卷的挂载根 → 它的数据是不是放在素材卡上；查不清记错误说明。
    backings: RefCell<HashMap<PathBuf, Result<bool, String>>>,
}

/// 虚拟磁盘套虚拟磁盘最多查这么多层。
const MAX_BACKING_DEPTH: usize = 4;

fn removable(v: &VolumeInfo) -> bool {
    v.kind == DriveKind::Removable
        || v.removable_media
        || matches!(v.bus, BusType::Sd | BusType::Mmc)
}

/// 挂载在 `volume_root` 的卷，数据是不是（直接或层层地）放在素材卡 `card` 上的文件里。
/// 卡本身那个卷不在这里判断。查不清返回错误。
///
/// 承载卷「就是素材卡」的认法从宽（宁可错认成卡）：挂载根相同，或序列号和卡相同；
/// 文件夹来源则是和来源文件夹在同一个卷（那个磁盘文件可能就在来源文件夹里）。
pub fn hosted_on_card(
    card: &Card,
    platform: &dyn Platform,
    volume_root: &Path,
) -> Result<bool, String> {
    let source = match card.kind {
        CardKind::Virtual => Some(platform.volume_of(&card.root).map_err(|e| e.to_string())?),
        CardKind::Volume => None,
    };
    let card_root = comparable_path(&card.root);
    let is_card = |host: &VolumeInfo| match &source {
        Some(source) => comparable_path(&source.root) == comparable_path(&host.root),
        None => {
            comparable_path(&host.root) == card_root
                || card.serial.is_some_and(|s| s != 0 && s == host.serial)
        }
    };
    let mut pending = vec![(volume_root.to_path_buf(), 0)];
    while let Some((root, depth)) = pending.pop() {
        match platform.volume_backing(&root).map_err(|e| e.to_string())? {
            VolumeBacking::Direct => {}
            VolumeBacking::HostedOn(hosts) => {
                if depth >= MAX_BACKING_DEPTH || hosts.is_empty() {
                    return Err(crate::t!("localcopy.backing_unclear"));
                }
                for host in hosts {
                    let volume = platform.volume_of(&host).map_err(|e| e.to_string())?;
                    if is_card(&volume) {
                        return Ok(true);
                    }
                    pending.push((volume.root, depth + 1));
                }
            }
        }
    }
    Ok(false)
}

impl<'a> CardGuard<'a> {
    pub fn new(card: &Card, platform: &'a dyn Platform) -> Self {
        let source = match card.kind {
            CardKind::Virtual => platform.volume_of(&card.root).ok(),
            CardKind::Volume => None,
        };
        CardGuard {
            platform,
            card: card.clone(),
            kind: card.kind,
            root: comparable_path(&card.root),
            serial: card.serial,
            source,
            volumes: RefCell::new(HashMap::new()),
            backings: RefCell::new(HashMap::new()),
        }
    }

    fn volume_root(&self, path: &Path) -> Result<PathBuf, String> {
        let dir = path.parent().unwrap_or(path).to_path_buf();
        self.volumes
            .borrow_mut()
            .entry(dir)
            .or_insert_with_key(|dir| {
                self.platform
                    .volume_of(dir)
                    .map(|v| v.root)
                    .map_err(|e| e.to_string())
            })
            .clone()
    }

    fn hosted_here(&self, volume_root: &Path) -> Result<bool, String> {
        self.backings
            .borrow_mut()
            .entry(volume_root.to_path_buf())
            .or_insert_with_key(|root| hosted_on_card(&self.card, self.platform, root))
            .clone()
    }

    /// 查看 `local` 现在能不能算 `card_file` 在卡之外的一份副本；能就返回它现在的样子。
    /// 只读元数据，不读内容。
    pub fn inspect(&self, local: &Path, card_file: &Path) -> Result<LocalCopy, NotACopy> {
        let unknown = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => NotACopy::Gone,
            _ => NotACopy::Unidentifiable(e.to_string()),
        };
        let meta = fs::symlink_metadata(local).map_err(unknown)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(NotACopy::Gone);
        }
        let real = fs::canonicalize(local).map_err(unknown)?;
        if comparable_path(&real).starts_with(&self.root) {
            return Err(NotACopy::OnCard);
        }
        let real = simplify_verbatim(real);
        for path in [local, real.as_path()] {
            if comparable_path(path).starts_with(&self.root) {
                return Err(NotACopy::OnCard);
            }
            let volume_root = self.volume_root(path).map_err(NotACopy::Unidentifiable)?;
            let volume = comparable_path(&volume_root);
            match self.kind {
                CardKind::Volume => {
                    if volume == self.root {
                        return Err(NotACopy::OnCard);
                    }
                }
                CardKind::Virtual => {
                    let source = self
                        .source
                        .as_ref()
                        .ok_or_else(|| NotACopy::Unidentifiable("source volume".into()))?;
                    // 来源在一张可移动介质上，副本又在同一个卷上：清的就是这个介质。
                    if removable(source) && volume == comparable_path(&source.root) {
                        return Err(NotACopy::OnCard);
                    }
                }
            }
            // 另一个卷：它的数据本身是不是放在卡上。和来源同一个卷的（固定盘上的文件夹
            // 来源）不用查承载关系——那就是同一块盘上的普通文件。
            let same_as_source = self
                .source
                .as_ref()
                .is_some_and(|s| volume == comparable_path(&s.root));
            if !same_as_source
                && self
                    .hosted_here(&volume_root)
                    .map_err(NotACopy::Unidentifiable)?
            {
                return Err(NotACopy::OnCard);
            }
        }
        let stat = file_stat(local).map_err(unknown)?;
        if stat.is_dir {
            return Err(NotACopy::Gone);
        }
        let id = stat
            .file_id
            .ok_or_else(|| NotACopy::Unidentifiable("no file id".into()))?;
        if let (CardKind::Volume, Some(serial)) = (self.kind, self.serial)
            && id.starts_with(&format!("{serial:08x}:"))
        {
            return Err(NotACopy::OnCard);
        }
        match file_stat(card_file) {
            Ok(card) => match card.file_id {
                Some(card_id) if card_id == id => return Err(NotACopy::OnCard),
                Some(_) => {}
                None => return Err(NotACopy::Unidentifiable("no card file id".into())),
            },
            Err(e) => return Err(NotACopy::Unidentifiable(e.to_string())),
        }
        Ok(LocalCopy {
            path: local.to_path_buf(),
            size: stat.size,
            modified: stat.modified,
            change_time: stat.change_time,
            file_id: id,
        })
    }

    /// 确认过的那份副本现在还在、没动过、仍然不是卡上的东西。
    pub fn still_there(&self, copy: &LocalCopy, card_file: &Path) -> Result<(), NotACopy> {
        let now = self.inspect(&copy.path, card_file)?;
        if copy.unchanged(&now) {
            Ok(())
        } else {
            Err(NotACopy::Changed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::virtual_card;
    use crate::config::Config;
    use cardcopy_platform::mock::MockPlatform;

    struct Dirs {
        _tmp: tempfile::TempDir,
        card: PathBuf,
        local: PathBuf,
    }

    fn dirs() -> Dirs {
        let tmp = tempfile::tempdir().unwrap();
        let card = tmp.path().join("card");
        let local = tmp.path().join("local");
        for d in [&card, &local] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(card.join("a.jpg"), b"photo").unwrap();
        fs::write(local.join("a.jpg"), b"photo").unwrap();
        Dirs {
            card,
            local,
            _tmp: tmp,
        }
    }

    #[test]
    fn a_separate_file_outside_the_card_counts() {
        let d = dirs();
        let platform = MockPlatform::new();
        let card = virtual_card(&d.card, &Config::default()).unwrap();
        let guard = CardGuard::new(&card, &platform);
        let copy = guard
            .inspect(&d.local.join("a.jpg"), &d.card.join("a.jpg"))
            .unwrap();
        assert_eq!(copy.size, 5);
        guard.still_there(&copy, &d.card.join("a.jpg")).unwrap();
    }

    #[test]
    fn the_card_never_backs_up_itself() {
        let d = dirs();
        let card_file = d.card.join("a.jpg");
        let platform = MockPlatform::new();
        let card = virtual_card(&d.card, &Config::default()).unwrap();
        let guard = CardGuard::new(&card, &platform);
        // 卡里面的文件。
        fs::write(d.card.join("b.jpg"), b"photo").unwrap();
        assert_eq!(
            guard.inspect(&d.card.join("b.jpg"), &card_file),
            Err(NotACopy::OnCard)
        );
        // 卡外面的硬链接：同一个物理文件。
        let link = d.local.join("link.jpg");
        fs::hard_link(&card_file, &link).unwrap();
        assert_eq!(guard.inspect(&link, &card_file), Err(NotACopy::OnCard));
        // 经过大小写不同、带 `..` 的路径绕回卡里。
        let around = d.local.join("..").join("CARD").join("b.jpg");
        assert_eq!(guard.inspect(&around, &card_file), Err(NotACopy::OnCard));
    }

    #[test]
    fn same_removable_volume_or_same_serial_is_on_the_card() {
        let d = dirs();
        let card_file = d.card.join("a.jpg");
        let local = d.local.join("a.jpg");
        let tmp_root = d.card.parent().unwrap().to_path_buf();

        // 文件夹来源和「备份」在同一张可移动介质上。
        let platform = MockPlatform::new();
        platform.insert(MockPlatform::removable(&tmp_root, "SD", 7));
        let card = virtual_card(&d.card, &Config::default()).unwrap();
        assert_eq!(
            CardGuard::new(&card, &platform).inspect(&local, &card_file),
            Err(NotACopy::OnCard)
        );

        // 真实卡：本地文件的文件编号显示它在卡的那个卷上（换了路径访问）。
        let real = file_stat(&local).unwrap().file_id.unwrap();
        let serial = u32::from_str_radix(&real[..8], 16).unwrap();
        let platform = MockPlatform::new();
        platform.insert(MockPlatform::removable(&d.card, "SD", serial));
        let mut card = virtual_card(&d.card, &Config::default()).unwrap();
        card.kind = CardKind::Volume;
        card.serial = Some(serial);
        assert_eq!(
            CardGuard::new(&card, &platform).inspect(&local, &card_file),
            Err(NotACopy::OnCard)
        );
        card.serial = Some(serial ^ 1);
        assert!(
            CardGuard::new(&card, &platform)
                .inspect(&local, &card_file)
                .is_ok()
        );
    }

    #[test]
    fn a_volume_whose_data_lives_on_the_card_is_not_off_the_card() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| {
            let dir = tmp.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("a.jpg"), b"photo").unwrap();
            dir
        };
        let (card_dir, vhd, nested, other, outside) = (
            at("card"),
            at("vhd"),
            at("nested"),
            at("other"),
            at("outside"),
        );
        let platform = MockPlatform::new();
        platform.insert(MockPlatform::removable(&card_dir, "SD", 0x1234));
        platform.insert(MockPlatform::fixed(&vhd, "VHD", 11));
        platform.insert(MockPlatform::fixed(&nested, "NESTED", 12));
        platform.insert(MockPlatform::fixed(&other, "DISK", 13));
        platform.insert(MockPlatform::fixed(&outside, "VHD2", 14));
        let mut card = virtual_card(&card_dir, &Config::default()).unwrap();
        card.kind = CardKind::Volume;
        card.serial = Some(0x1234);
        let card_file = card_dir.join("a.jpg");
        let check =
            |dir: &Path| CardGuard::new(&card, &platform).inspect(&dir.join("a.jpg"), &card_file);
        // 普通硬盘：算副本。
        check(&vhd).unwrap();
        // 卡上的 VHD 挂载成了另一个卷。
        platform.set_hosted_on(&vhd, vec![card_dir.clone()]);
        assert_eq!(check(&vhd), Err(NotACopy::OnCard));
        // 套两层：VHD 里的 VHD。
        platform.set_hosted_on(&nested, vec![vhd.clone()]);
        assert_eq!(check(&nested), Err(NotACopy::OnCard));
        // 放在别的硬盘上的 VHD：算。
        platform.set_hosted_on(&outside, vec![other.clone()]);
        check(&outside).unwrap();
        // 说不清数据放在哪（加密容器、第三方虚拟盘）：不算。
        platform.set_backing_unknown(&outside);
        assert!(matches!(check(&outside), Err(NotACopy::Unidentifiable(_))));
        // 承载关系成环：说不清。
        platform.set_hosted_on(&outside, vec![outside.clone()]);
        assert!(matches!(check(&outside), Err(NotACopy::Unidentifiable(_))));
    }

    #[test]
    fn restoring_the_mtime_does_not_hide_a_rewrite() {
        let d = dirs();
        let card_file = d.card.join("a.jpg");
        let local = d.local.join("a.jpg");
        let platform = MockPlatform::new();
        let card = virtual_card(&d.card, &Config::default()).unwrap();
        let guard = CardGuard::new(&card, &platform);
        let copy = guard.inspect(&local, &card_file).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&local, b"PHOTO").unwrap();
        fs::File::options()
            .write(true)
            .open(&local)
            .unwrap()
            .set_modified(copy.modified)
            .unwrap();
        assert_eq!(guard.still_there(&copy, &card_file), Err(NotACopy::Changed));
        fs::remove_file(&local).unwrap();
        assert_eq!(guard.still_there(&copy, &card_file), Err(NotACopy::Gone));
    }
}
