//! 素材卡：识别规则、已记住的卡、虚拟卡，以及插拔检测。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cardcopy_platform::{DriveKind, Platform, VolumeInfo, format_serial};

use crate::config::{Config, KnownCard};
use crate::fs_util::{comparable_path, simplify_verbatim};
use crate::identity::media_changed;
pub use crate::identity::{CardIdentity, CardSession, WeakReason};
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    /// 真实的卷（读卡器里的卡）。
    Volume,
    /// 虚拟卡：把一个文件夹当作卡（开发 / 测试用）。
    Virtual,
}

/// 一张识别出的素材卡。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub kind: CardKind,
    /// 卡的根目录：真实卡为卷根（如 `E:\`），虚拟卡为文件夹。
    pub root: PathBuf,
    pub label: String,
    /// 卷序列号；虚拟卡为 `None`。
    pub serial: Option<u32>,
    /// 真实卡的卷信息；虚拟卡为 `None`。
    pub volume: Option<VolumeInfo>,
    /// 命中的识别规则名称（或「已记住的卡」）。
    pub matched_by: Vec<String>,
    /// 识别时记下的身份（含强弱）；虚拟卡为 `None`。
    pub identity: Option<CardIdentity>,
    /// 本次插入的卡会话，由 [`Detector`]（或界面服务为虚拟卡）分配；
    /// 命令行一次性拷贝等场景为 `None`。
    pub session: Option<CardSession>,
}

/// 识别依据（[`Card::matched_by`]）里除了识别规则名称，还可能是下面三个固定值。它们是
/// 语言文件的键，显示时用 [`basis_text`] 翻译成当前语言；规则名称原样保存，显示时只翻译
/// 内置规则的默认名称（见 [`crate::config::display_rule_name`]）。
pub const MATCHED_KNOWN: &str = "card.basis.known";

impl Card {
    /// 卡的指纹，用于续传日志的文件名、manifest 等。与盘符无关。
    pub fn fingerprint(&self) -> String {
        match self.serial {
            Some(s) => format!("vol-{s:08X}"),
            None => {
                let key = self.root.to_string_lossy().to_lowercase();
                let h = blake3::hash(key.as_bytes()).to_hex();
                format!("virtual-{}", &h[..16])
            }
        }
    }

    /// 为什么这张卡没有唯一身份；强身份返回 `None`。
    pub fn weak_reason(&self) -> Option<WeakReason> {
        self.identity
            .as_ref()
            .and_then(|i| i.weak)
            .or_else(|| self.session.as_ref().and_then(|s| s.weak_reason()))
    }

    /// 弱身份：序列号为 0 或可能与其它卡混淆（见 [`crate::identity`]）。
    pub fn identity_weak(&self) -> bool {
        self.weak_reason().is_some()
    }

    pub fn session_id(&self) -> Option<u64> {
        self.session.as_ref().map(CardSession::id)
    }

    /// 同一个根目录上「还是同一次插卡」吗：身份字段没变，介质变化计数也没变。
    fn same_insertion(&self, now: &Card) -> bool {
        if self.root != now.root || self.fingerprint() != now.fingerprint() {
            return false;
        }
        match (&self.identity, &now.volume) {
            (Some(id), Some(vol)) => {
                let before = self.volume.as_ref().and_then(|v| v.media_change_count);
                id.matches(vol) && !media_changed(before, vol.media_change_count)
            }
            _ => self.label == now.label,
        }
    }

    /// 一行描述，用于日志，如 `E:\ 「SONY」 1A2B-3C4D exFAT 64.0 GB`。
    pub fn describe(&self) -> String {
        match &self.volume {
            Some(v) => crate::t!(
                "card.text.describe",
                root = v.root.display(),
                label = v.label,
                serial = format_serial(v.serial),
                fs = v.fs_type,
                total = human_bytes(v.total_bytes),
                used = human_bytes(v.used_bytes()),
            ),
            None => crate::t!("card.text.virtual", root = self.root.display()),
        }
    }

    /// 识别依据（当前语言），给界面和日志用。
    pub fn basis_texts(&self) -> Vec<String> {
        self.matched_by.iter().map(|m| basis_text(m)).collect()
    }

    /// 识别依据连成一行（当前语言的分隔符）。
    pub fn basis_line(&self) -> String {
        self.basis_texts()
            .join(&crate::t!("card.text.basis_separator"))
    }
}

/// 一条识别依据的显示文字（当前语言）：固定值翻译，内置规则的默认名称翻译，
/// 用户自己起的规则名称原样显示。
pub fn basis_text(entry: &str) -> String {
    if [MATCHED_KNOWN, MATCHED_MANUAL, MATCHED_MANUAL_ONCE].contains(&entry) {
        crate::i18n::tr(entry, &[])
    } else {
        crate::config::display_rule_name(entry)
    }
}

/// 判断卷根目录命中了哪些已启用的识别规则。
pub fn matching_rules(root: &Path, cfg: &Config) -> Vec<String> {
    cfg.detection_rules
        .iter()
        .filter(|r| r.enabled && root.join(&r.path).is_dir())
        .map(|r| r.name.clone())
        .collect()
}

/// 从卷列表中识别素材卡。
///
/// 对**所有非系统卷**检查识别规则（有些读卡器显示为「本地磁盘」，不能只看可移动标志）；
/// 指纹（序列号 + 卷标）与已记住的卡一致的卷也算。
pub fn detect_cards(volumes: &[VolumeInfo], cfg: &Config) -> Vec<Card> {
    let mut cards = Vec::new();
    for v in volumes {
        if v.is_system || matches!(v.kind, DriveKind::Remote | DriveKind::CdRom) {
            continue;
        }
        let mut matched = matching_rules(&v.root, cfg);
        if cfg
            .known_cards
            .iter()
            .any(|k| k.volume_serial == v.serial && k.label == v.label)
        {
            matched.push(MATCHED_KNOWN.to_string());
        }
        if !matched.is_empty() {
            cards.push(Card {
                kind: CardKind::Volume,
                root: v.root.clone(),
                label: v.label.clone(),
                serial: Some(v.serial),
                volume: Some(v.clone()),
                matched_by: matched,
                identity: Some(CardIdentity::of(v, volumes, cfg)),
                session: None,
            });
        }
    }
    cards
}

/// 把一个文件夹作为虚拟卡。不检查识别规则（由用户明确指定）。
pub fn virtual_card(path: &Path, cfg: &Config) -> Result<Card> {
    if !path.is_dir() {
        return Err(CoreError::InvalidCard(crate::t!(
            "card.text.virtual_missing",
            path = path.display()
        )));
    }
    let root = simplify_verbatim(std::fs::canonicalize(path).map_err(|e| CoreError::io(path, e))?);
    let label = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Card {
        kind: CardKind::Virtual,
        matched_by: matching_rules(&root, cfg),
        root,
        label,
        serial: None,
        volume: None,
        identity: None,
        session: None,
    })
}

pub const MATCHED_MANUAL: &str = "card.basis.manual";
pub const MATCHED_MANUAL_ONCE: &str = "card.basis.manual_once";

/// 用户手动指定的素材来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualSource {
    /// 整张卡：记住它的指纹，以后插入自动识别。
    WholeCard {
        card: Card,
        known: KnownCard,
        /// 系统报告为固定磁盘（「本地磁盘」型读卡器或硬盘），界面应额外提醒。
        fixed_disk: bool,
    },
    /// 固定盘 / 系统盘上的文件夹：只作为这一次的来源，不记指纹。
    OneTimeFolder(Card),
}

/// 判断用户手动指定的路径该如何处理（不修改配置）。
///
/// - 可移动卷上的任何位置、或任意非系统卷的根目录 → 整张卡（卷根目录），记住指纹；
/// - 固定盘上的文件夹、系统盘上的文件夹、网络盘 / 光驱 → 一次性来源，不记指纹，
///   避免整块硬盘以后被当成素材卡；
/// - 系统盘根目录 → 拒绝。
pub fn resolve_manual(path: &Path, platform: &dyn Platform, cfg: &Config) -> Result<ManualSource> {
    if !path.is_dir() {
        return Err(CoreError::InvalidCard(crate::t!(
            "card.text.folder_missing",
            path = path.display()
        )));
    }
    let vol = platform
        .volume_of(path)
        .map_err(|e| CoreError::io(path, e))?;
    let is_root = comparable_path(path) == comparable_path(&vol.root);
    let one_time = || -> Result<ManualSource> {
        let mut card = virtual_card(path, cfg)?;
        card.matched_by = vec![MATCHED_MANUAL_ONCE.to_string()];
        Ok(ManualSource::OneTimeFolder(card))
    };

    if vol.is_system {
        if is_root {
            return Err(CoreError::InvalidCard(crate::t!(
                "card.text.system_root",
                root = vol.root.display()
            )));
        }
        return one_time();
    }
    match vol.kind {
        DriveKind::Remote | DriveKind::CdRom => return one_time(),
        DriveKind::Removable => {}
        _ if is_root => {}
        _ => return one_time(),
    }
    let known = KnownCard {
        volume_serial: vol.serial,
        label: vol.label.clone(),
        added_at: chrono::Local::now().to_rfc3339(),
    };
    // 列不出全部卷时只按这一个卷判断（之后插拔检测还会重新判断）。
    let all = platform
        .list_volumes()
        .unwrap_or_else(|_| vec![vol.clone()]);
    Ok(ManualSource::WholeCard {
        fixed_disk: vol.kind != DriveKind::Removable,
        card: Card {
            kind: CardKind::Volume,
            root: vol.root.clone(),
            label: vol.label.clone(),
            serial: Some(vol.serial),
            identity: Some(CardIdentity::of(&vol, &all, cfg)),
            session: None,
            volume: Some(vol),
            matched_by: vec![MATCHED_MANUAL.to_string()],
        },
        known,
    })
}

/// 插拔变化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardEvent {
    Inserted(Card),
    Removed(Card),
}

/// 对比前后两次识别结果，得出插入 / 拔出事件，并管理卡会话。
#[derive(Debug, Default)]
pub struct Detector {
    /// 按根目录（盘符）记录在场的卡。
    present: BTreeMap<PathBuf, Card>,
}

impl Detector {
    pub fn new() -> Self {
        Self::default()
    }

    /// 用最新识别结果更新状态，返回变化（并写日志）。第一次调用会把已插着的卡都报为插入。
    ///
    /// 每次插入分配一个新的卡会话；卡消失、身份字段变化或介质变化计数变化时结束旧会话
    /// （同一盘符上换卡会依次报告「移除」和「插入」）。
    pub fn update(&mut self, cards: Vec<Card>) -> Vec<CardEvent> {
        let mut previous = std::mem::take(&mut self.present);
        let mut removed = Vec::new();
        let mut inserted = Vec::new();
        for mut card in cards {
            match previous.remove(&card.root) {
                Some(old) if old.same_insertion(&card) => {
                    // 已在场的卡只更新信息（如剩余空间），不重复报插入。
                    card.session = old.session.clone();
                    keep_known_values(&old, &mut card);
                    if let (Some(s), Some(reason)) = (&card.session, card.weak_reason()) {
                        s.mark_weak(reason);
                    }
                }
                old => {
                    removed.extend(old);
                    let session = CardSession::start();
                    if let Some(reason) = card.identity.as_ref().and_then(|i| i.weak) {
                        session.mark_weak(reason);
                    }
                    card.session = Some(session);
                    inserted.push(card.clone());
                }
            }
            self.present.insert(card.root.clone(), card);
        }
        removed.extend(previous.into_values());
        removed.sort_by(|a, b| a.root.cmp(&b.root));
        inserted.sort_by(|a, b| a.root.cmp(&b.root));

        let mut events = Vec::new();
        for card in removed {
            tracing::info!(
                "{}",
                crate::t!("card.event.removed", card = card.describe())
            );
            if let Some(s) = &card.session {
                s.end();
                tracing::info!(
                    "{}",
                    crate::t!(
                        "card.log.session_ended",
                        session = s.id(),
                        root = card.root.display(),
                    )
                );
            }
            events.push(CardEvent::Removed(card));
        }
        for card in inserted {
            tracing::info!(
                "{}",
                crate::t!(
                    "card.event.inserted",
                    card = card.describe(),
                    basis = card.basis_line(),
                )
            );
            if let Some(reason) = card.weak_reason() {
                log_weak(&card, reason);
            }
            events.push(CardEvent::Inserted(card));
        }
        events
    }

    /// 当前在场的卡，按根目录排序。
    pub fn cards(&self) -> Vec<Card> {
        self.present.values().cloned().collect()
    }
}

/// 记下一张卡为什么按弱身份处理。
fn log_weak(card: &Card, reason: WeakReason) {
    tracing::warn!(
        "{}",
        crate::t!(
            "card.log.weak",
            root = card.root.display(),
            reason = reason.describe(),
        )
    );
}

/// 同一次插卡里，某次查询偶尔取不到的值沿用之前查到的，之后才能继续比较。
fn keep_known_values(old: &Card, new: &mut Card) {
    if let (Some(before), Some(now)) = (&old.volume, &mut new.volume) {
        now.media_change_count = now.media_change_count.or(before.media_change_count);
        if now.volume_guid.is_none() {
            now.volume_guid = before.volume_guid.clone();
        }
    }
    if let (Some(before), Some(now)) = (&old.identity, &mut new.identity) {
        if now.volume_guid.is_none() {
            now.volume_guid = before.volume_guid.clone();
        }
        now.weak = now.weak.or(before.weak);
    }
}

/// 字节数转为易读形式（1024 进制），如 `1.5 GB`。
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DetectionRule, KnownCard};
    use cardcopy_platform::mock::MockPlatform;

    fn vol(dir: &Path, serial: u32) -> VolumeInfo {
        MockPlatform::removable(dir, "CARD", serial)
    }

    #[test]
    fn dcim_card_is_detected_system_is_not() {
        let a = tempfile::tempdir().unwrap();
        std::fs::create_dir(a.path().join("DCIM")).unwrap();
        let mut sys = vol(a.path(), 1);
        sys.is_system = true;
        let cfg = Config::default();
        assert!(
            detect_cards(&[sys], &cfg).is_empty(),
            "系统盘即使有 DCIM 也不能识别为卡"
        );

        let mut fixed = vol(a.path(), 2);
        fixed.kind = DriveKind::Fixed;
        let cards = detect_cards(&[fixed], &cfg);
        assert_eq!(cards.len(), 1, "显示为本地磁盘的读卡器也要识别");
        // 存的是内置规则的默认名称（与界面语言无关），显示时才翻译。
        assert_eq!(
            cards[0].matched_by,
            vec![crate::config::default_detection_rules()[0].name.clone()]
        );
    }

    #[test]
    fn video_rule_and_disabled_rule() {
        let a = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(a.path().join("PRIVATE/M4ROOT")).unwrap();
        let mut cfg = Config::default();
        assert_eq!(detect_cards(&[vol(a.path(), 1)], &cfg).len(), 1);
        for r in &mut cfg.detection_rules {
            r.enabled = false;
        }
        assert!(detect_cards(&[vol(a.path(), 1)], &cfg).is_empty());
        cfg.detection_rules.push(DetectionRule {
            name: "自定义".into(),
            path: "PRIVATE".into(),
            enabled: true,
        });
        assert_eq!(
            detect_cards(&[vol(a.path(), 1)], &cfg)[0].matched_by,
            ["自定义"]
        );
    }

    #[test]
    fn known_card_matches_serial_and_label() {
        let a = tempfile::tempdir().unwrap(); // 没有任何识别目录
        let mut cfg = Config::default();
        cfg.known_cards.push(KnownCard {
            volume_serial: 7,
            label: "CARD".into(),
            added_at: String::new(),
        });
        assert_eq!(detect_cards(&[vol(a.path(), 7)], &cfg).len(), 1);
        assert!(detect_cards(&[vol(a.path(), 8)], &cfg).is_empty());
        let mut other_label = vol(a.path(), 7);
        other_label.label = "OTHER".into();
        assert!(detect_cards(&[other_label], &cfg).is_empty());
    }

    #[test]
    fn detector_reports_insert_and_remove_once() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for d in [&a, &b] {
            std::fs::create_dir(d.path().join("DCIM")).unwrap();
        }
        let cfg = Config::default();
        let mut det = Detector::new();

        let ev = det.update(detect_cards(&[vol(a.path(), 1)], &cfg));
        assert!(matches!(ev.as_slice(), [CardEvent::Inserted(_)]));
        assert!(
            det.update(detect_cards(&[vol(a.path(), 1)], &cfg))
                .is_empty()
        );

        let ev = det.update(detect_cards(&[vol(a.path(), 1), vol(b.path(), 2)], &cfg));
        assert_eq!(ev.len(), 1);
        assert_eq!(det.cards().len(), 2, "多张卡同时在场");

        let ev = det.update(detect_cards(&[vol(b.path(), 2)], &cfg));
        assert!(matches!(&ev[..], [CardEvent::Removed(c)] if c.serial == Some(1)));
    }

    #[test]
    fn media_change_or_identity_change_starts_a_new_session() {
        let a = tempfile::tempdir().unwrap();
        std::fs::create_dir(a.path().join("DCIM")).unwrap();
        let cfg = Config::default();
        let mut det = Detector::new();
        let base = vol(a.path(), 0);
        let session = |det: &Detector| det.cards()[0].session.clone().unwrap();
        let mut update = |v: VolumeInfo| {
            let events = det.update(detect_cards(&[v], &cfg));
            (events.len(), session(&det))
        };

        let (_, first) = update(base.clone());
        // 剩余空间变化、某次读不到介质计数 / GUID：仍是同一次插卡。
        let mut same = base.clone();
        same.free_bytes -= 1;
        same.media_change_count = None;
        same.volume_guid = None;
        let (n, s) = update(same);
        assert_eq!((n, &s), (0, &first));
        assert!(first.is_live());

        // 计数变化（卷一直在）：旧会话结束，开始新会话。
        let mut changed = base.clone();
        changed.media_change_count = Some(2);
        let (n, second) = update(changed.clone());
        assert_eq!(n, 2, "先报移除再报插入");
        assert!(!first.is_live() && second.is_live() && second.id() > first.id());

        // 身份字段变化同样换会话。
        changed.total_bytes += 1;
        let (_, third) = update(changed);
        assert!(!second.is_live() && third.id() > second.id());
        det.update(Vec::new());
        assert!(!third.is_live());
    }

    #[test]
    fn weakness_is_sticky_within_a_session() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap(); // 没有识别目录，不是素材卡
        std::fs::create_dir(a.path().join("DCIM")).unwrap();
        let cfg = Config::default();
        let mut det = Detector::new();
        det.update(detect_cards(&[vol(a.path(), 9)], &cfg));
        assert!(!det.cards()[0].identity_weak());
        // 另一个同序列号的盘接上了（它本身不是卡）。
        det.update(detect_cards(&[vol(a.path(), 9), vol(b.path(), 9)], &cfg));
        assert_eq!(
            det.cards()[0].weak_reason(),
            Some(WeakReason::DuplicateSerial)
        );
        det.update(detect_cards(&[vol(a.path(), 9)], &cfg));
        assert!(det.cards()[0].identity_weak(), "同一次插卡内不再变回强身份");
    }

    #[test]
    fn fingerprint_ignores_drive_letter() {
        let a = Card {
            kind: CardKind::Volume,
            root: "E:\\".into(),
            label: "X".into(),
            serial: Some(0xAB),
            volume: None,
            matched_by: vec![],
            identity: None,
            session: None,
        };
        let b = Card {
            root: "F:\\".into(),
            ..a.clone()
        };
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_eq!(a.fingerprint(), "vol-000000AB");
    }

    #[test]
    fn human_bytes_format() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(64 << 30), "64.0 GB");
    }
}
