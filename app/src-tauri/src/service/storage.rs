//! 存储位置与预设在界面层的部分（第二轮 P6）。认盘规则见 [`cardcopy_core::presets`]。
//!
//! - 状态由自己的线程按卡检测同样的间隔轮询（单独一个线程：网络位置查询可能卡几秒，
//!   不能拖住插拔卡检测）。接上后自动恢复，状态变了发 `storage-changed`。
//! - **开始拷贝前当场重新解析**（[`AppService::require_copy_root`]），不看轮询的缓存。
//! - 现在的位置不是「已连接」时：没有任何地方拿得到可写的路径，备份索引关掉（同时
//!   释放对那块盘的目录监视），不会换到别的预设或别的路径。
//! - 预设的增、改名、删只改配置。删掉正在用的预设时，当前位置变成同一个文件夹的
//!   直接选择（盘的身份照旧核对），不切换到别处。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cardcopy_core::config::{self, Config, RootChoice};
use cardcopy_core::presets::{self, Resolution, RootState, refusal};
use cardcopy_core::t;

use super::{AppService, emit, events, lock};
use crate::dto::storage::{StorageDto, coarse, preset_dto, root_status_dto};

#[derive(Default)]
pub(super) struct StorageState {
    /// 让一次轮询（解析、记录、通知）整体串行。
    poll: Mutex<()>,
    /// 上次通知界面时的样子。
    last: Mutex<Option<StorageDto>>,
}

impl AppService {
    /// 当场解析现在选的存储根目录。返回（名字, 状态）；还没选过返回 `None`。
    pub(super) fn resolve_copy_root(&self) -> Option<(String, Resolution)> {
        let cfg = lock(&self.config).clone();
        let choice = cfg.copy_choice()?;
        presets::resolve_choice(&cfg, &choice, self.platform.as_ref())
    }

    /// 现在能写入的存储根目录；不是「已连接」时为 `None`。
    pub(super) fn connected_copy_root(&self) -> Option<PathBuf> {
        self.resolve_copy_root().and_then(|(_, r)| r.path)
    }

    /// 开始拷贝前：当场重新解析并校验身份，不通过就带着原因拒绝（R9.9、R9.10）。
    /// 同时让备份索引跟上现在的位置——位置变过的话旧分类结果作废。
    pub(super) fn require_copy_root(self: &Arc<Self>) -> Result<PathBuf, String> {
        self.sync_library();
        let Some((name, resolved)) = self.resolve_copy_root() else {
            return Err(t!(refusal::NO_ROOT));
        };
        if let Some((code, message)) = resolved.refusal(&name) {
            tracing::warn!("{code}: {message}");
            return Err(message);
        }
        resolved.path.ok_or_else(|| t!(refusal::NO_ROOT))
    }

    fn storage_of(&self, cfg: &Config) -> StorageDto {
        let platform = self.platform.as_ref();
        let choice = cfg.copy_choice();
        let selected = match &choice {
            Some(RootChoice::Preset { preset }) => Some(preset.as_str()),
            _ => None,
        };
        let resolved: Vec<(&config::StoragePreset, Resolution)> = cfg
            .storage_presets
            .iter()
            .map(|p| (p, presets::resolve_preset(p, platform)))
            .collect();
        let current = match &choice {
            Some(RootChoice::Preset { preset }) => resolved
                .iter()
                .find(|(p, _)| &p.id == preset)
                .map(|(p, r)| root_status_dto(Some(p.id.clone()), p.name.clone(), r)),
            Some(choice) => presets::resolve_choice(cfg, choice, platform)
                .map(|(name, r)| root_status_dto(None, name, &r)),
            None => None,
        };
        StorageDto {
            current,
            presets: resolved
                .iter()
                .map(|(p, r)| preset_dto(&p.id, &p.name, selected == Some(&p.id), r))
                .collect(),
            cull: self.cull_root_dto(cfg),
        }
    }

    /// 全部位置此刻的状态（当场查，不发事件）。
    pub fn storage_snapshot(&self) -> StorageDto {
        let cfg = lock(&self.config).clone();
        self.storage_of(&cfg)
    }

    /// 查一遍全部位置：记下换了盘符的预设的新路径，让备份索引跟上，有变化通知界面。
    pub fn poll_storage(self: &Arc<Self>) -> StorageDto {
        let _polling = lock(&self.storage.poll);
        let dto = self.storage_snapshot();
        self.remember_paths(&dto);
        // 选片的根目录换了或断开时放开对原盘的监视。
        self.sync_cull();
        self.sync_library();
        let changed = {
            let mut last = lock(&self.storage.last);
            let next = coarse(&dto);
            let before = last.replace(next.clone());
            let current = |d: &StorageDto| {
                d.current
                    .as_ref()
                    .map(|c| (c.name.clone(), c.path.clone(), c.state))
            };
            if before.as_ref().and_then(current) != current(&next)
                && let Some(c) = &next.current
            {
                tracing::info!(
                    "{}",
                    t!(
                        "storage.log.state",
                        name = c.name,
                        path = c.path,
                        state =
                            cardcopy_core::i18n::tr(&format!("storage.log.state_{}", c.state), &[]),
                    )
                );
            }
            before.as_ref() != Some(&next)
        };
        if changed {
            emit(self.sink.as_ref(), events::STORAGE_CHANGED, &dto);
        }
        dto
    }

    /// 已连接的预设换了盘符时记下新路径，下次启动和断开时显示的是最新的。
    fn remember_paths(&self, dto: &StorageDto) {
        let moved: Vec<(String, PathBuf)> = {
            let cfg = lock(&self.config);
            dto.presets
                .iter()
                .filter(|p| p.state == RootState::Connected.code())
                .filter(|p| {
                    cfg.preset(&p.id)
                        .is_some_and(|c| c.last_known_path.as_path() != Path::new(&p.path))
                })
                .map(|p| (p.id.clone(), PathBuf::from(&p.path)))
                .collect()
        };
        if moved.is_empty() {
            return;
        }
        // 保存失败只影响断开时显示的路径。
        let _ = self.update_config(|c| {
            for (id, path) in &moved {
                if let Some(p) = c.storage_presets.iter_mut().find(|p| &p.id == id) {
                    p.last_known_path = path.clone();
                }
            }
            Ok(())
        });
    }

    /// 后台线程按卡检测同样的间隔持续查看存储位置。
    pub fn start_storage_watcher(self: &Arc<Self>) {
        let this = Arc::clone(self);
        thread::Builder::new()
            .name("storage-watcher".into())
            .spawn(move || {
                loop {
                    if catch_unwind(AssertUnwindSafe(|| this.poll_storage())).is_err() {
                        tracing::error!("storage watcher: internal error, will retry");
                    }
                    let ms = lock(&this.config).poll_interval_ms;
                    thread::sleep(Duration::from_millis(ms));
                }
            })
            .expect("spawn storage watcher");
    }

    /// 直接选一个文件夹作存储根目录（「选择其它文件夹…」和首次设置）。
    pub fn set_default_root(self: &Arc<Self>, path: &str) -> Result<String, String> {
        let path = PathBuf::from(path.trim());
        config::validate_root(&path).map_err(|e| e.to_string())?;
        let choice = presets::custom_choice(&path, self.platform.as_ref());
        self.update_config(|c| {
            c.set_copy_root(Some(choice));
            Ok(())
        })?;
        let shown = path.display().to_string();
        tracing::info!("{}", t!("storage.log.selected", name = shown, path = shown));
        self.poll_storage();
        Ok(shown)
    }

    /// 切换到一个预设。现在不是「已连接」的不能选。
    pub fn select_storage_preset(self: &Arc<Self>, id: &str) -> Result<StorageDto, String> {
        let preset = lock(&self.config)
            .preset(id)
            .cloned()
            .ok_or_else(|| t!("storage.preset.not_found"))?;
        let resolved = presets::resolve_preset(&preset, self.platform.as_ref());
        if resolved.state != RootState::Connected {
            let why = resolved
                .reason
                .map(presets::reason_text)
                .unwrap_or_default();
            return Err(t!(
                "storage.preset.not_selectable",
                name = preset.name,
                reason = why,
            ));
        }
        self.update_config(|c| {
            if c.preset(id).is_none() {
                return Err(t!("storage.preset.not_found"));
            }
            c.set_copy_root(Some(RootChoice::Preset {
                preset: id.to_string(),
            }));
            Ok(())
        })?;
        tracing::info!(
            "{}",
            t!(
                "storage.log.selected",
                name = preset.name,
                path = resolved.shown.display(),
            )
        );
        Ok(self.poll_storage())
    }

    /// 用一个现在存在的文件夹添加预设（只读该文件夹所在盘的信息）。不改变当前选择。
    pub fn add_storage_preset(
        self: &Arc<Self>,
        name: &str,
        path: &str,
    ) -> Result<StorageDto, String> {
        let preset =
            presets::capture_preset(name, &PathBuf::from(path.trim()), self.platform.as_ref())
                .map_err(|e| e.to_string())?;
        self.update_config(|c| {
            unique_name(c, &preset.name, None)?;
            c.storage_presets.push(preset.clone());
            Ok(())
        })?;
        tracing::info!(
            "{}",
            t!(
                "storage.log.added",
                name = preset.name,
                path = preset.last_known_path.display(),
            )
        );
        Ok(self.poll_storage())
    }

    pub fn rename_storage_preset(
        self: &Arc<Self>,
        id: &str,
        name: &str,
    ) -> Result<StorageDto, String> {
        let name = presets::clean_name(name).map_err(|e| e.to_string())?;
        let old = self.update_config(|c| {
            unique_name(c, &name, Some(id))?;
            let preset = c
                .storage_presets
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or_else(|| t!("storage.preset.not_found"))?;
            Ok(std::mem::replace(&mut preset.name, name.clone()))
        })?;
        tracing::info!("{}", t!("storage.log.renamed", old = old, name = name));
        Ok(self.poll_storage())
    }

    /// 删除预设：只删快捷方式，不碰硬盘。正在用它时，当前位置仍是同一个文件夹。
    pub fn delete_storage_preset(self: &Arc<Self>, id: &str) -> Result<StorageDto, String> {
        let preset = lock(&self.config)
            .preset(id)
            .cloned()
            .ok_or_else(|| t!("storage.preset.not_found"))?;
        let keep = presets::choice_after_delete(&preset, self.platform.as_ref());
        self.update_config(|c| {
            let is_this = |choice: &Option<RootChoice>| matches!(choice, Some(RootChoice::Preset { preset }) if preset == id);
            if is_this(&c.copy_root) {
                c.set_copy_root(Some(keep.clone()));
            }
            if is_this(&c.cull_root) {
                c.cull_root = Some(keep.clone());
            }
            c.storage_presets.retain(|p| p.id != id);
            Ok(())
        })?;
        tracing::info!("{}", t!("storage.log.deleted", name = preset.name));
        Ok(self.poll_storage())
    }
}

fn unique_name(cfg: &Config, name: &str, except: Option<&str>) -> Result<(), String> {
    let taken = cfg
        .storage_presets
        .iter()
        .any(|p| Some(p.id.as_str()) != except && p.name.to_lowercase() == name.to_lowercase());
    if taken {
        Err(t!("storage.preset.name_taken", name = name))
    } else {
        Ok(())
    }
}
