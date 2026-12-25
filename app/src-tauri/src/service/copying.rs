//! 正在进行的拷贝：给界面看的概况，以及暂停、继续、取消。
//!
//! - 暂停期间任务位置照样占着：不能清卡、核实、弹出，也不能开始另一个拷贝。
//! - 取消 = 停下并删掉这次写进电脑的文件（规则见 [`cardcopy_core::discard`]）。界面先暂停、
//!   用 [`AppService::preview_cancel_copy`] 问清楚会删多少，用户确认后才调
//!   [`AppService::cancel_copy`]。只想先停一停用暂停；直接关掉程序则保留已拷的，下次续传。

use std::sync::Arc;
use std::time::Duration;

use cardcopy_core::card::Card;
use cardcopy_core::control::CopyControl;
use cardcopy_core::discard::already_finished;
use cardcopy_core::import::ImportEvent;
use cardcopy_core::plan::CopyPlan;
use cardcopy_core::t;

use super::{AppService, JobKind, emit, events, lock};
use crate::dto::copying::{CancelPreviewDto, CopyJobDto, CopyTargetDto};
use crate::dto::{self, ImportEventDto};

/// 等拷贝线程写完手上的数据块、真的停下来，最多等这么久。
const HOLD_WAIT: Duration = Duration::from_secs(5);

impl AppService {
    /// 计划定下来了：记下概况并告诉界面（专注视图靠它显示从哪拷到哪）。
    pub(super) fn copy_planned(&self, card: &Card, plan: &CopyPlan) {
        let targets = plan
            .targets
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let mine = plan.items.iter().filter(|i| i.target == index);
                CopyTargetDto {
                    path: path.display().to_string(),
                    files: mine.clone().count(),
                    bytes: mine.map(|i| i.src.size).sum(),
                }
            })
            .collect();
        let job = CopyJobDto {
            card_key: dto::card_key(card),
            card_root: card.root.display().to_string(),
            card_label: card.label.clone(),
            targets,
            files: plan.items.len(),
            bytes: plan.total_bytes(),
            paused: false,
            cancelling: false,
            failed_files: 0,
            phase: None,
            progress: None,
        };
        if let Some(running) = lock(&self.job).as_mut() {
            running.copy = Some(job.clone());
        }
        emit(
            self.sink.as_ref(),
            events::IMPORT_EVENT,
            &ImportEventDto::Started { job },
        );
    }

    /// 让概况跟上进度：界面重新加载时从这里恢复。
    pub(super) fn note_copy_event(&self, event: &ImportEvent, sent: &ImportEventDto) {
        let mut job = lock(&self.job);
        let Some(copy) = job.as_mut().and_then(|j| j.copy.as_mut()) else {
            return;
        };
        match event {
            ImportEvent::PhaseStarted(_) => {
                if let ImportEventDto::Phase { phase } = sent {
                    copy.phase = Some(phase);
                }
            }
            ImportEvent::Progress(_) => copy.progress = Some(Box::new(sent.clone())),
            ImportEvent::FileFailed { .. } => copy.failed_files += 1,
            ImportEvent::Paused(_) => {}
        }
    }

    /// 正在进行的拷贝；没有时为 `None`。
    pub fn copy_job(&self) -> Option<CopyJobDto> {
        let job = lock(&self.job);
        let running = job.as_ref()?;
        let mut copy = running.copy.clone()?;
        copy.paused = running.control.is_paused();
        copy.cancelling = running.control.is_cancelled();
        Some(copy)
    }

    fn copy_control(&self) -> Result<Arc<CopyControl>, String> {
        lock(&self.job)
            .as_ref()
            .filter(|j| j.kind == JobKind::Copy)
            .map(|j| Arc::clone(&j.control))
            .ok_or_else(|| t!("app.text.no_copy_running"))
    }

    pub fn pause_copy(&self) -> Result<(), String> {
        let control = self.copy_control()?;
        if control.pause() {
            tracing::info!("{}", t!("app.text.copy_pause_requested"));
            Ok(())
        } else {
            Err(t!("app.text.copy_ending"))
        }
    }

    pub fn resume_copy(&self) -> Result<(), String> {
        if self.copy_control()?.resume() {
            Ok(())
        } else {
            Err(t!("app.text.copy_ending"))
        }
    }

    /// 取消的话会删多少。已经要求暂停时先等它真的停下，数字才不会再变。
    pub fn preview_cancel_copy(&self) -> Result<CancelPreviewDto, String> {
        let control = self.copy_control()?;
        control.wait_held(HOLD_WAIT);
        if control.is_committed() {
            return Err(already_finished().to_string());
        }
        let written = control.written();
        Ok(CancelPreviewDto {
            files: written.files,
            bytes: written.bytes,
            earlier_files: written.earlier_files,
        })
    }

    /// 取消拷贝，并删掉这次写进电脑的文件。任务已经完成时拒绝，什么都不删。
    pub fn cancel_copy(&self) -> Result<(), String> {
        let control = self.copy_control()?;
        if control.cancel() {
            tracing::info!("{}", t!("app.text.copy_cancel_requested"));
            Ok(())
        } else {
            Err(already_finished().to_string())
        }
    }
}
