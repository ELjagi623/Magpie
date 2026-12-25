//! 拷贝途中的暂停、继续和取消。
//!
//! 界面线程通过 [`CopyControl`] 提要求，拷贝线程在每个数据块之间、每个文件之间看一次
//! （[`crate::import`] 的检查点）。
//!
//! - **暂停**：拷贝线程停在检查点上等，什么都不丢，任务位置照样占着。等的时候定期确认
//!   卡还在（见 [`crate::import`]）。
//! - **取消**：停下来并删掉这次任务写进电脑的文件（见 [`crate::discard`]）。
//! - 全部校验完、开始保存结果的那一刻起任务算完成（[`CopyControl::commit`]），之后的取消
//!   一律拒绝：结果已经在保存，不能再说「当没拷过」。取消和完成谁先谁后由同一把锁决定。

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// 这次任务到目前为止写进电脑、取消时会去删的文件。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Written {
    pub files: usize,
    pub bytes: u64,
    /// 其中有多少个是同一个任务上次中断前拷的。
    pub earlier_files: usize,
}

#[derive(Debug, Default)]
struct State {
    paused: bool,
    /// 拷贝线程确实停在检查点上了。
    holding: bool,
    cancelled: bool,
    committed: bool,
    written: Written,
}

/// 一次拷贝任务的控制器。
#[derive(Debug, Default)]
pub struct CopyControl {
    state: Mutex<State>,
    changed: Condvar,
}

impl CopyControl {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 请求暂停。任务已经完成或正在取消时返回 `false`。
    pub fn pause(&self) -> bool {
        let mut s = self.lock();
        if s.committed || s.cancelled {
            return false;
        }
        s.paused = true;
        self.changed.notify_all();
        true
    }

    /// 继续。任务已经完成或正在取消时返回 `false`。
    pub fn resume(&self) -> bool {
        let mut s = self.lock();
        if s.committed || s.cancelled {
            return false;
        }
        s.paused = false;
        self.changed.notify_all();
        true
    }

    /// 取消并删除。任务已经完成时返回 `false`，什么都不做。
    pub fn cancel(&self) -> bool {
        let mut s = self.lock();
        if s.committed {
            return false;
        }
        s.cancelled = true;
        s.paused = false;
        self.changed.notify_all();
        true
    }

    pub fn is_paused(&self) -> bool {
        self.lock().paused
    }

    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    pub fn is_committed(&self) -> bool {
        self.lock().committed
    }

    pub fn written(&self) -> Written {
        self.lock().written
    }

    /// 等拷贝线程真的停在检查点上（暂停是在一个数据块写完后才生效的），最多等 `timeout`。
    /// 停住了、或任务不在暂停状态时立即返回。
    pub fn wait_held(&self, timeout: Duration) {
        let s = self.lock();
        drop(
            self.changed
                .wait_timeout_while(s, timeout, |s| s.paused && !s.holding && !s.committed),
        );
    }

    // ---------- 拷贝线程用 ----------

    /// 停在检查点上，直到不再暂停（返回 `false`）或等满 `timeout`（返回 `true`，还在暂停）。
    pub(crate) fn hold(&self, timeout: Duration) -> bool {
        let mut s = self.lock();
        s.holding = true;
        self.changed.notify_all();
        let (mut s, _) = self
            .changed
            .wait_timeout_while(s, timeout, |s| s.paused)
            .unwrap_or_else(|p| p.into_inner());
        if !s.paused {
            s.holding = false;
        }
        s.paused
    }

    /// 任务算完成了。已经要求取消时返回 `false`。
    pub(crate) fn commit(&self) -> bool {
        let mut s = self.lock();
        if s.cancelled {
            return false;
        }
        s.committed = true;
        s.paused = false;
        self.changed.notify_all();
        true
    }

    pub(crate) fn set_written(&self, written: Written) {
        self.lock().written = written;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn cancel_and_commit_exclude_each_other() {
        let c = CopyControl::new();
        assert!(c.cancel());
        assert!(!c.commit(), "已经取消的任务不能再算完成");
        let c = CopyControl::new();
        assert!(c.pause());
        assert!(c.commit());
        assert!(!c.is_paused());
        assert!(!c.cancel() && !c.pause() && !c.resume(), "完成之后不能取消");
        assert!(!c.is_cancelled());
    }

    #[test]
    fn hold_lasts_until_resumed() {
        let c = Arc::new(CopyControl::new());
        assert!(!c.hold(Duration::from_secs(5)), "没有暂停就不等");
        c.pause();
        assert!(c.hold(Duration::from_millis(20)));
        c.wait_held(Duration::from_secs(5));
        let other = Arc::clone(&c);
        let t = std::thread::spawn(move || while other.hold(Duration::from_millis(20)) {});
        c.resume();
        t.join().unwrap();
    }
}
