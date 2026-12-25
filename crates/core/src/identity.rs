//! 认卡：身份强度与卡会话（第二轮 R6）。
//!
//! 背景：有些卡的卷序列号是 `0000-0000`、卷标为空，两张这样的卡在系统看来完全一样。
//! 因此「序列号 + 卷标」不能当作唯一身份。
//!
//! # 不变量
//!
//! 1. **弱身份**（[`WeakReason`]）：序列号为 0；或另有已挂载的卷序列号相同；或序列号 + 卷标
//!    匹配到多条已记住的卡。弱身份卡在拷贝、续传、清卡时都走保守路径。
//! 2. **卷 GUID 不参与区分素材卡**：可移动介质的卷 GUID 往往跟读卡器槽位走而不是跟卡走。
//!    它只在「变了」的时候结束会话（多结束一次是安全的），相同不代表是同一张卡。
//! 3. **卡会话**（[`CardSession`]）：每次检测到插入分配一个单调递增的号。卷消失、身份字段
//!    变化、介质变化计数变化都结束会话。会话一旦结束**永远不会复活**，插回同一张卡也是新会话。
//! 4. 清卡资格只属于产生它的那个会话：[`crate::clear`] 对已结束的会话一律拒绝。
//! 5. 会话内一旦被判为弱身份就一直是弱身份（例如曾经同时插着两个同序列号的盘）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use cardcopy_platform::VolumeInfo;

use crate::config::Config;

/// 身份不能唯一确定一张卡的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeakReason {
    ZeroSerial,
    DuplicateSerial,
    AmbiguousKnownCard,
}

impl WeakReason {
    const ALL: [WeakReason; 3] = [
        WeakReason::ZeroSerial,
        WeakReason::DuplicateSerial,
        WeakReason::AmbiguousKnownCard,
    ];

    /// 稳定的代码（DTO、测试用）。
    pub fn code(self) -> &'static str {
        match self {
            WeakReason::ZeroSerial => "zero_serial",
            WeakReason::DuplicateSerial => "duplicate_serial",
            WeakReason::AmbiguousKnownCard => "ambiguous_known",
        }
    }

    /// 给用户看的说明。
    pub fn describe(self) -> String {
        match self {
            WeakReason::ZeroSerial => crate::t!("card.weak.zero_serial"),
            WeakReason::DuplicateSerial => crate::t!("card.weak.duplicate_serial"),
            WeakReason::AmbiguousKnownCard => crate::t!("card.weak.ambiguous_known"),
        }
    }
}

/// 同一个根目录以外还有没有卷用着相同的序列号。
pub fn serial_is_duplicated(vol: &VolumeInfo, volumes: &[VolumeInfo]) -> bool {
    volumes
        .iter()
        .any(|other| other.root != vol.root && other.serial == vol.serial)
}

/// 判断一个卷是否只能算弱身份，`volumes` 为当前全部已挂载的卷。
pub fn weak_reason(vol: &VolumeInfo, volumes: &[VolumeInfo], cfg: &Config) -> Option<WeakReason> {
    if vol.serial == 0 {
        return Some(WeakReason::ZeroSerial);
    }
    if serial_is_duplicated(vol, volumes) {
        return Some(WeakReason::DuplicateSerial);
    }
    let known = cfg
        .known_cards
        .iter()
        .filter(|k| k.volume_serial == vol.serial && k.label == vol.label)
        .count();
    (known > 1).then_some(WeakReason::AmbiguousKnownCard)
}

/// 检测到插入那一刻记下的卡身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardIdentity {
    pub serial: u32,
    pub label: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub volume_guid: Option<String>,
    /// `None` 为强身份。
    pub weak: Option<WeakReason>,
}

impl CardIdentity {
    pub fn of(vol: &VolumeInfo, volumes: &[VolumeInfo], cfg: &Config) -> Self {
        CardIdentity {
            serial: vol.serial,
            label: vol.label.clone(),
            fs_type: vol.fs_type.clone(),
            total_bytes: vol.total_bytes,
            volume_guid: vol.volume_guid.clone(),
            weak: weak_reason(vol, volumes, cfg),
        }
    }

    pub fn is_weak(&self) -> bool {
        self.weak.is_some()
    }

    /// 卷现在报告的身份字段是否仍与记录一致（不含介质变化计数，见 [`media_changed`]）。
    /// 一致**不代表**一定是同一张卡。
    pub fn matches(&self, vol: &VolumeInfo) -> bool {
        self.serial == vol.serial
            && self.label == vol.label
            && self.fs_type == vol.fs_type
            && self.total_bytes == vol.total_bytes
            && !both_differ(&self.volume_guid, &vol.volume_guid)
    }
}

/// 两边都查到了且不同才算「不同」：某次查询取不到不当作变化。
fn both_differ<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

/// 介质变化计数是否变了（任一侧取不到时无法判断，返回 false）。
pub fn media_changed(before: Option<u32>, now: Option<u32>) -> bool {
    both_differ(&before, &now)
}

#[derive(Debug)]
struct SessionState {
    ended: AtomicBool,
    /// 0 = 强身份；否则为 [`WeakReason::ALL`] 下标 + 1。
    weak: AtomicU8,
}

/// 一次插卡。克隆出来的副本共享同一份状态：检测器结束会话时，
/// 拷贝报告里保存的那一份也立即知道。
#[derive(Debug, Clone)]
pub struct CardSession {
    id: u64,
    state: Arc<SessionState>,
}

impl CardSession {
    /// 开始一个新会话，会话号在进程内单调递增。
    pub fn start() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        CardSession {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            state: Arc::new(SessionState {
                ended: AtomicBool::new(false),
                weak: AtomicU8::new(0),
            }),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn is_live(&self) -> bool {
        !self.state.ended.load(Ordering::SeqCst)
    }

    /// 结束会话（不可撤销）。
    pub fn end(&self) {
        self.state.ended.store(true, Ordering::SeqCst);
    }

    /// 记下本会话里出现过弱身份（只记第一个原因，不会再变回强身份）。
    pub fn mark_weak(&self, reason: WeakReason) {
        let code = WeakReason::ALL
            .iter()
            .position(|r| *r == reason)
            .map_or(1, |i| i as u8 + 1);
        let _ = self
            .state
            .weak
            .compare_exchange(0, code, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub fn weak_reason(&self) -> Option<WeakReason> {
        match self.state.weak.load(Ordering::SeqCst) {
            0 => None,
            n => WeakReason::ALL.get(n as usize - 1).copied(),
        }
    }
}

impl PartialEq for CardSession {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && Arc::ptr_eq(&self.state, &other.state)
    }
}

impl Eq for CardSession {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::KnownCard;
    use cardcopy_platform::mock::MockPlatform;

    #[test]
    fn weak_conditions() {
        let mut cfg = Config::default();
        let a = MockPlatform::removable("A:\\", "", 7);
        let b = MockPlatform::removable("B:\\", "X", 8);
        let all = [a.clone(), b.clone()];
        assert_eq!(weak_reason(&a, &all, &cfg), None);

        let zero = MockPlatform::removable("A:\\", "NAMED", 0);
        assert_eq!(
            weak_reason(&zero, &all, &cfg),
            Some(WeakReason::ZeroSerial),
            "有卷标也一样"
        );

        let twin = MockPlatform::fixed("D:\\", "DATA", 7);
        assert_eq!(
            weak_reason(&a, &[a.clone(), twin], &cfg),
            Some(WeakReason::DuplicateSerial),
            "任何已挂载的卷序列号相同都算"
        );

        let known = KnownCard {
            volume_serial: 7,
            label: String::new(),
            added_at: String::new(),
        };
        cfg.known_cards.push(known.clone());
        assert_eq!(weak_reason(&a, &all, &cfg), None, "匹配到一条是正常的");
        cfg.known_cards.push(known); // 只可能来自手工编辑的配置
        assert_eq!(
            weak_reason(&a, &all, &cfg),
            Some(WeakReason::AmbiguousKnownCard)
        );
    }

    #[test]
    fn session_ids_increase_and_ended_sessions_stay_ended() {
        let a = CardSession::start();
        let b = CardSession::start();
        assert!(b.id() > a.id());
        let copy = a.clone();
        a.end();
        assert!(!copy.is_live() && b.is_live());

        assert_eq!(b.weak_reason(), None);
        b.mark_weak(WeakReason::DuplicateSerial);
        b.mark_weak(WeakReason::ZeroSerial);
        assert_eq!(b.weak_reason(), Some(WeakReason::DuplicateSerial));
    }

    #[test]
    fn unknown_values_are_not_treated_as_changes() {
        let cfg = Config::default();
        let v = MockPlatform::removable("A:\\", "", 0);
        let id = CardIdentity::of(&v, std::slice::from_ref(&v), &cfg);
        let mut now = v.clone();
        now.volume_guid = None;
        assert!(id.matches(&now));
        now.total_bytes += 1;
        assert!(!id.matches(&now));
        assert!(!media_changed(None, Some(1)) && !media_changed(Some(1), None));
        assert!(media_changed(Some(1), Some(2)));
    }
}
