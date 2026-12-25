//! 选片栏目在界面层的部分（第二轮 P7）：选片根目录、文件夹树、打开文件夹、缩略图、
//! 界面状态记忆、缓存管理和写保护查询。浏览本身见 [`cardcopy_core::browse`]。
//!
//! # 不变量
//!
//! - **和拷卡互不影响**（R9.4）：选片根目录单独存在 `cull_root`（没有就跟随拷卡），这里
//!   的任何操作都不改拷卡的当前位置，也不碰进行中的任务。
//! - 界面只能用**相对选片根目录**的路径；根目录必须解析成「已连接」（[`super::storage`]）
//!   才拿得到完整路径。缩略图只按打开着的文件夹里的号取。
//! - **不占着盘**：选片根目录换了或断开（[`AppService::sync_cull`]）、要弹出或清一张卡
//!   （[`AppService::cull_release_card`]）时，先关掉打开的文件夹和目录监视、取消缩略图
//!   任务并等正在读的读完。素材卡上的文件夹从不挂目录监视。
//! - **不写被浏览的位置**：缓存和状态都在数据目录。
//! - 写保护（R8.4、R8.5）由 [`AppService::write_lock`] 回答；第二轮 P9、P10 改任何文件
//!   前必须查。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::thread;
use std::time::Duration;

use cardcopy_core::browse::session::{BrowseEvent, BrowseOptions, Browser, OpenRequest, Rewrite};
use cardcopy_core::browse::ui_state::{self, CullUiState};
use cardcopy_core::browse::{self, Entry, write_lock};
use cardcopy_core::card::Card;
use cardcopy_core::config::{self, Config, RootChoice};
use cardcopy_core::media::MediaKind;
use cardcopy_core::presets::{self, Resolution, RootState, refusal};
use cardcopy_core::thumbs::cache::ThumbCache;
use cardcopy_core::thumbs::service::{Callback, ThumbService};
use cardcopy_core::thumbs::{self, Tier};
use cardcopy_core::viewer::SCREEN_EDGE_RANGE;
use cardcopy_core::viewer::service::{ViewCallback, ViewReply, ViewerService, Want};
use cardcopy_core::{i18n, t};

use super::{AppService, JobKind, emit, events, lock};
use crate::dto::cull::{
    CullClosedEvent, CullFolderDto, CullRootDto, CullStateDto, CullTreeEvent, FullSourceDto,
    SubDirDto, ThumbCacheDto, TimeView, WriteLockDto, cache_dto, full_source_dto, state_dto,
};
use crate::dto::storage::{StorageDto, root_status_dto};

/// 关闭打开的文件夹时最多等正在解码的缩略图多久。
const RELEASE_WAIT: Duration = Duration::from_secs(5);
const MB: u64 = 1024 * 1024;
/// 正在看的加前后各两张。
const MAX_FOCUS: usize = 5;
/// 准备 100% 图最多等多久（系统解码器可能很慢）。
const FULL_WAIT: Duration = Duration::from_secs(90);

fn screen_edge(edge: u32) -> u32 {
    edge.clamp(SCREEN_EDGE_RANGE.0, SCREEN_EDGE_RANGE.1)
}

/// 第一次用到时建立。
struct Runtime {
    thumbs: Arc<ThumbService>,
    /// 全屏和大图视图的图片（第二轮 P8）。
    viewer: ViewerService,
    browser: Arc<Browser>,
}

/// 打开着的文件夹是在哪个根目录下打开的。
#[derive(Debug, Clone, PartialEq)]
struct OpenedAt {
    root: PathBuf,
    volume_key: Option<String>,
}

#[derive(Default)]
pub(super) struct CullState {
    runtime: OnceLock<Runtime>,
    /// 打开、关闭整体串行。
    guard: Mutex<()>,
    opened: Mutex<Option<OpenedAt>>,
    /// 见过的最大打开请求号：更早的请求晚到时丢掉。
    last_request: AtomicU64,
    /// 最近一次发给界面的配对关系：`(打开代号, 对照表)`。
    pairs: Mutex<(u64, BTreeMap<String, String>)>,
}

/// 现在的选片根目录。
struct CullRoot {
    name: String,
    /// 界面状态按它记（预设 id 或直接选的路径）。
    key: String,
    resolved: Resolution,
}

fn root_key(choice: &RootChoice) -> String {
    match choice {
        RootChoice::Preset { preset } => format!("preset:{preset}"),
        RootChoice::Custom { path, .. } => {
            format!("path:{}", path.display().to_string().to_lowercase())
        }
    }
}

/// 完整路径相对根目录的写法（`/` 分隔）；不在根目录里返回 `None`。
fn rel_of(root: &Path, path: &Path) -> Option<String> {
    let mut parts = path.components();
    for expected in root.components() {
        let got = parts.next()?;
        let same = got.as_os_str().to_string_lossy().to_lowercase()
            == expected.as_os_str().to_string_lossy().to_lowercase();
        if !same {
            return None;
        }
    }
    Some(
        parts
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

impl AppService {
    fn cull(self: &Arc<Self>) -> &Runtime {
        self.cull.runtime.get_or_init(|| {
            let limit = u64::from(lock(&self.config).thumb_cache_limit_mb) * MB;
            let cache = Arc::new(ThumbCache::new(&self.paths.data_dir, limit));
            let weak = Arc::downgrade(self);
            let browser = Arc::new(Browser::new(
                &self.paths.data_dir,
                Arc::clone(&cache),
                BrowseOptions::default(),
                Arc::new(move |event| {
                    if let Some(this) = Weak::upgrade(&weak) {
                        this.on_browse(event);
                    }
                }),
            ));
            let failed = Arc::downgrade(&browser);
            let viewer = ViewerService::new(Arc::clone(&cache), Arc::clone(&self.platform));
            let thumbs = Arc::new(ThumbService::new(
                cache,
                Arc::clone(&self.platform),
                thumbs::Options::default(),
                Box::new(move |id, e| {
                    if let Some(browser) = Weak::upgrade(&failed) {
                        browser.mark_problem(id, e.code);
                    }
                }),
            ));
            Runtime {
                thumbs,
                viewer,
                browser,
            }
        })
    }

    /// 启动时在后台统计缩略图缓存，不耽误启动。
    pub fn start_cull(self: &Arc<Self>) {
        let cache = Arc::clone(self.cull().thumbs.cache());
        let _ = thread::Builder::new()
            .name("thumb-cache-scan".into())
            .spawn(move || cache.load());
    }

    /// 拷贝 / 核实进行中让缩略图生成让路。
    pub(super) fn cull_throttle(&self, on: bool) {
        if let Some(runtime) = self.cull.runtime.get() {
            runtime.thumbs.set_throttled(on);
        }
        // 失焦分析同样让路（第二轮 P11）。
        self.throttle_focus(on);
    }

    fn on_browse(self: &Arc<Self>, event: BrowseEvent) {
        let sink = self.sink.as_ref();
        match &event {
            BrowseEvent::Tree { dirs } => {
                let Some(root) = lock(&self.cull.opened).as_ref().map(|o| o.root.clone()) else {
                    return;
                };
                let mut paths: Vec<String> = dirs.iter().filter_map(|d| rel_of(&root, d)).collect();
                paths.sort();
                paths.dedup();
                if !paths.is_empty() {
                    emit(sink, events::CULL_TREE_CHANGED, &CullTreeEvent { paths });
                }
            }
            BrowseEvent::Gone { generation } => emit(
                sink,
                events::CULL_CLOSED,
                &CullClosedEvent {
                    generation: *generation,
                    reason: "gone",
                },
            ),
            _ => {
                let view = TimeView::of(&lock(&self.config));
                let Some(mut payload) = view.listing_event(&event) else {
                    return;
                };
                let Some(runtime) = self.cull.runtime.get() else {
                    return;
                };
                // 配对关系变了才把整张对照表发给界面。发送也在锁里：后算的后到。
                let mut sent = lock(&self.cull.pairs);
                let pairs = runtime.browser.pairs();
                for entry in payload.added.iter_mut().chain(&mut payload.updated) {
                    entry.pair = pairs.get(&entry.path).cloned();
                }
                if sent.0 != payload.generation || sent.1 != pairs {
                    *sent = (payload.generation, pairs.clone());
                    payload.pairs = Some(pairs);
                }
                emit(sink, events::CULL_LISTING, &payload);
            }
        }
    }

    // ---------- 根目录 ----------

    fn resolve_cull_root(&self, cfg: &Config) -> Option<CullRoot> {
        let choice = cfg.cull_choice()?;
        let (name, resolved) = presets::resolve_choice(cfg, &choice, self.platform.as_ref())?;
        Some(CullRoot {
            name,
            key: root_key(&choice),
            resolved,
        })
    }

    pub(super) fn cull_root_dto(&self, cfg: &Config) -> CullRootDto {
        let current = self.resolve_cull_root(cfg).map(|root| {
            let preset = match cfg.cull_choice() {
                Some(RootChoice::Preset { preset }) => Some(preset),
                _ => None,
            };
            root_status_dto(preset, root.name, &root.resolved)
        });
        CullRootDto {
            current,
            follows_copy: cfg.cull_root.is_none(),
        }
    }

    /// 现在能浏览的根目录；不是「已连接」时带着原因拒绝。
    fn require_cull_root(&self) -> Result<(PathBuf, Option<String>, String), String> {
        let cfg = lock(&self.config).clone();
        let root = self
            .resolve_cull_root(&cfg)
            .ok_or_else(|| t!(refusal::NO_ROOT))?;
        if let Some((_, message)) = root.resolved.refusal(&root.name) {
            return Err(message);
        }
        let path = root.resolved.path.ok_or_else(|| t!(refusal::NO_ROOT))?;
        Ok((path, root.resolved.volume_key, root.key))
    }

    /// 打开着的文件夹所在的根目录现在还是不是那一个；换了、断开了就关掉。
    pub(super) fn sync_cull(self: &Arc<Self>) {
        let Some(opened) = lock(&self.cull.opened).clone() else {
            return;
        };
        let now = self
            .require_cull_root()
            .ok()
            .map(|(root, volume_key, _)| OpenedAt { root, volume_key });
        if now.as_ref() == Some(&opened) {
            return;
        }
        let _guard = lock(&self.cull.guard);
        // 等锁的时候可能已经重新打开过。
        if lock(&self.cull.opened).as_ref() == Some(&opened) {
            self.release_folder(Some("root"));
        }
    }

    /// 关掉打开的文件夹，放开盘上的一切句柄。调用方持有 `cull.guard`。
    fn release_folder(self: &Arc<Self>, reason: Option<&'static str>) {
        let Some(runtime) = self.cull.runtime.get() else {
            return;
        };
        let generation = runtime.browser.generation();
        // 失焦分析读的是这个文件夹里的文件：先停下（第二轮 P11）。
        self.stop_focus("folder", true);
        runtime.thumbs.cancel_all();
        runtime.viewer.cancel_all();
        runtime.browser.close();
        if !runtime.thumbs.wait_idle(RELEASE_WAIT) {
            tracing::warn!("thumbnail workers are still busy after closing the folder");
        }
        if !runtime.viewer.wait_idle(RELEASE_WAIT) {
            tracing::warn!("preview workers are still busy after closing the folder");
        }
        *lock(&self.cull.opened) = None;
        if let (Some(generation), Some(reason)) = (generation, reason) {
            emit(
                self.sink.as_ref(),
                events::CULL_CLOSED,
                &CullClosedEvent { generation, reason },
            );
        }
    }

    /// 要弹出或清这张卡了：打开着的文件夹在它上面就先关掉。
    pub(super) fn cull_release_card(self: &Arc<Self>, card: &Card) {
        let Some(runtime) = self.cull.runtime.get() else {
            return;
        };
        let _guard = lock(&self.cull.guard);
        let on_it = runtime.browser.folder().is_some_and(|folder| {
            write_lock::on_card(&folder, std::slice::from_ref(card), self.platform.as_ref())
                .is_some()
        });
        if on_it {
            self.release_folder(Some("card"));
        }
    }

    fn set_cull_choice(self: &Arc<Self>, choice: Option<RootChoice>) -> Result<StorageDto, String> {
        self.update_config(|c| {
            c.cull_root = choice;
            Ok(())
        })?;
        let dto = self.poll_storage();
        Ok(dto)
    }

    /// 选片切换到一个预设（只影响选片）。
    pub fn select_cull_preset(self: &Arc<Self>, id: &str) -> Result<StorageDto, String> {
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
        tracing::info!("{}", t!("cull.log.root", name = preset.name));
        self.set_cull_choice(Some(RootChoice::Preset {
            preset: id.to_string(),
        }))
    }

    /// 选片直接选一个文件夹（只影响选片）。
    pub fn set_cull_root(self: &Arc<Self>, path: &str) -> Result<StorageDto, String> {
        let path = PathBuf::from(path.trim());
        config::validate_root(&path).map_err(|e| e.to_string())?;
        if !path.is_dir() {
            return Err(t!("cull.not_a_folder", path = path.display()));
        }
        tracing::info!("{}", t!("cull.log.root", name = path.display()));
        self.set_cull_choice(Some(presets::custom_choice(&path, self.platform.as_ref())))
    }

    /// 选片重新跟随拷卡的根目录。
    pub fn follow_copy_root(self: &Arc<Self>) -> Result<StorageDto, String> {
        tracing::info!("{}", t!("cull.log.follow"));
        self.set_cull_choice(None)
    }

    // ---------- 文件夹树与内容 ----------

    /// 一个文件夹直接的子文件夹。`path` 相对选片根目录。
    pub fn list_subdirs(&self, path: &str) -> Result<Vec<SubDirDto>, String> {
        let (root, _, _) = self.require_cull_root()?;
        let dir = browse::resolve_rel(&root, path).ok_or_else(|| t!("cull.bad_path"))?;
        let list = browse::list_subdirs(&dir)
            .map_err(|e| t!("cull.cannot_list", path = dir.display(), error = e))?;
        Ok(list
            .into_iter()
            .map(|d| SubDirDto {
                path: if path.is_empty() {
                    d.name.clone()
                } else {
                    format!("{path}/{}", d.name)
                },
                name: d.name,
                has_children: d.has_children,
            })
            .collect())
    }

    fn card_snapshot(&self) -> Vec<Card> {
        lock(&self.cards).all().map(|e| e.card.clone()).collect()
    }

    /// 打开一个文件夹。`request` 由界面递增：比已经处理过的旧的请求直接拒绝，免得先点
    /// 的文件夹后到、盖掉后点的。
    pub fn open_folder(
        self: &Arc<Self>,
        path: &str,
        include_sub: bool,
        request: u64,
    ) -> Result<CullFolderDto, String> {
        self.cull.last_request.fetch_max(request, Ordering::SeqCst);
        let _guard = lock(&self.cull.guard);
        if self.cull.last_request.load(Ordering::SeqCst) != request {
            return Err(t!("cull.stale_request"));
        }
        let (root, volume_key, _) = self.require_cull_root()?;
        let folder = browse::resolve_rel(&root, path).ok_or_else(|| t!("cull.bad_path"))?;
        let cards = self.card_snapshot();
        let platform = self.platform.as_ref();
        let on_card = write_lock::on_card(&folder, &cards, platform);
        let root_on_card = write_lock::on_card(&root, &cards, platform).is_some();
        // 正在清卡时不去读卡。
        if on_card.is_some()
            && lock(&self.job)
                .as_ref()
                .is_some_and(|j| j.kind == JobKind::Clear)
        {
            return Err(t!("app.busy.clear"));
        }
        let runtime = self.cull();
        self.release_folder(None);
        // 监视整个根目录，让文件夹树跟着变；素材卡上不挂监视（不占着卡）。
        let watch_root = (on_card.is_none() && !root_on_card).then(|| root.clone());
        *lock(&self.cull.opened) = Some(OpenedAt {
            root: root.clone(),
            volume_key,
        });
        runtime.thumbs.set_throttled(
            lock(&self.job)
                .as_ref()
                .is_some_and(|j| j.kind != JobKind::Clear),
        );
        let opened = runtime
            .browser
            .open(OpenRequest {
                folder: folder.clone(),
                include_sub,
                watch_root,
            })
            .map_err(|e| {
                *lock(&self.cull.opened) = None;
                t!("cull.cannot_list", path = folder.display(), error = e)
            })?;
        // 上次打标中途被打断留下的临时文件：在后台清掉（素材卡上不动）。
        if on_card.is_none() && !root_on_card {
            let this = Arc::clone(self);
            let folder = folder.clone();
            let _ = thread::Builder::new()
                .name("mark-leftovers".into())
                .spawn(move || this.clean_mark_leftovers(&folder, include_sub));
        }
        let view = TimeView::of(&lock(&self.config));
        let pairs = cardcopy_core::pairing::pair_map(&opened.entries);
        let mut entries = view.entries(&opened.entries);
        for entry in &mut entries {
            entry.pair = pairs.get(&entry.path).cloned();
        }
        Ok(CullFolderDto {
            generation: opened.generation,
            path: path.to_string(),
            full_path: folder.display().to_string(),
            entries,
            complete: opened.complete,
            orphan_sidecars: opened.summary.orphan_sidecars,
            unreadable_dirs: opened.summary.unreadable_dirs,
            on_card: on_card == Some(write_lock::code::CARD),
        })
    }

    /// 关掉打开的文件夹。
    pub fn close_folder(self: &Arc<Self>) {
        let _guard = lock(&self.cull.guard);
        self.release_folder(None);
    }

    /// 界面报告现在看得见的和前后几屏的文件号。
    pub fn set_visible(&self, generation: u64, visible: &[u64], prefetch: &[u64]) {
        let Some(runtime) = self.cull.runtime.get() else {
            return;
        };
        if runtime.browser.generation() != Some(generation) {
            return;
        }
        runtime.browser.set_priority(visible);
        runtime.thumbs.set_wanted(
            &runtime.browser.sources(visible),
            &runtime.browser.sources(prefetch),
        );
    }

    /// 取缩略图。`tier` 是 256、512，或 0（文件内嵌的占位小图）。`done` 恰好调用一次。
    pub fn thumbnail(self: &Arc<Self>, id: u64, tier: u32, done: Callback) {
        let runtime = self.cull();
        let Some(source) = runtime.browser.source(id) else {
            done(cardcopy_core::thumbs::service::ThumbReply::Cancelled);
            return;
        };
        match tier {
            0 => runtime.thumbs.placeholder(source, done),
            t if t <= Tier::Small.edge() => runtime.thumbs.request(source, Tier::Small, done),
            _ => runtime.thumbs.request(source, Tier::Large, done),
        }
    }

    // ---------- 全屏预览与视频（第二轮 P8） ----------

    /// 界面现在要看的文件号，按重要性排（第一个是正在看的，后面是预取的）。`edge` 是屏幕
    /// 长边的物理像素数。
    pub fn viewer_focus(&self, generation: u64, ids: &[u64], edge: u32) {
        let Some(runtime) = self.cull.runtime.get() else {
            return;
        };
        if runtime.browser.generation() != Some(generation) {
            return;
        }
        // 拷贝、核实进行中少预取一些，让出读盘（R16.5）。
        let busy = lock(&self.job)
            .as_ref()
            .is_some_and(|j| j.kind != JobKind::Clear);
        let limit = if busy { 2 } else { MAX_FOCUS };
        let sources: Vec<_> = runtime
            .browser
            .view_sources(&ids[..ids.len().min(limit)])
            .into_iter()
            .filter(|s| matches!(s.file.kind, MediaKind::Jpeg | MediaKind::Raw) && s.file.size > 0)
            .collect();
        runtime.viewer.set_focus(&sources, screen_edge(edge));
    }

    /// 取全屏预览用的图。只认打开着的文件夹里的号。`done` 恰好调用一次。
    pub fn viewer_image(self: &Arc<Self>, id: u64, want: Want, done: ViewCallback) {
        let runtime = self.cull();
        let Some(source) = runtime.browser.view_sources(&[id]).pop() else {
            done(ViewReply::Cancelled);
            return;
        };
        let want = match want {
            Want::Screen(edge) => Want::Screen(screen_edge(edge)),
            Want::Full => Want::Full,
        };
        runtime.viewer.request(source, want, done);
    }

    /// 100% 查看会用哪张图（顺带把它准备好）。
    pub fn full_source(self: &Arc<Self>, id: u64) -> Result<FullSourceDto, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.viewer_image(
            id,
            Want::Full,
            Box::new(move |reply| {
                let _ = tx.send(reply);
            }),
        );
        match rx.recv_timeout(FULL_WAIT) {
            Ok(ViewReply::Full(image)) => Ok(full_source_dto(&image)),
            Ok(ViewReply::Failed(e)) => Err(i18n::tr(e.code, &[])),
            _ => Err(t!("viewer.cancelled")),
        }
    }

    /// 打开着的文件夹里的一个视频的完整路径。别的文件一律拒绝。
    fn video_path(self: &Arc<Self>, id: u64) -> Result<PathBuf, String> {
        let runtime = self.cull();
        let video = runtime
            .browser
            .entry(id)
            .is_some_and(|e| e.kind == MediaKind::Video);
        runtime
            .browser
            .source(id)
            .filter(|_| video)
            .map(|s| s.path)
            .ok_or_else(|| t!("viewer.not_a_video"))
    }

    /// 要在界面里播放的视频。调用方（`main.rs`）只对返回的这一个文件开放资源协议。
    pub fn video_source(self: &Arc<Self>, id: u64) -> Result<PathBuf, String> {
        let path = self.video_path(id)?;
        if !path.is_file() {
            return Err(t!("viewer.file_gone"));
        }
        Ok(path)
    }

    /// 界面里放不了时交给系统播放器。只对视频开放：页面不能借它打开别的东西。
    pub fn open_externally(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let path = self.video_source(id)?;
        self.platform
            .open_file(&path)
            .map_err(|e| t!("viewer.cannot_open", error = e))
    }

    /// 显示时区或相机校正改了：打开着的文件夹里的拍摄时间重算一遍发给界面。
    pub(super) fn cull_retime(&self) {
        if let Some(runtime) = self.cull.runtime.get() {
            runtime.browser.resend();
        }
    }

    // ---------- 打标要用的（第二轮 P9） ----------

    /// 现在打开着的是不是第 `generation` 次打开的文件夹；是就返回它。
    pub(super) fn opened_folder(&self, generation: u64) -> Option<PathBuf> {
        let browser = &self.cull.runtime.get()?.browser;
        (browser.generation() == Some(generation))
            .then(|| browser.folder())
            .flatten()
    }

    /// 打开着的文件夹里的一个文件和它的完整路径。
    pub(super) fn opened_file(&self, id: u64) -> Option<(Entry, PathBuf)> {
        let browser = &self.cull.runtime.get()?.browser;
        let entry = browser.entry(id)?;
        let path = browser.source(id)?.path;
        Some((entry, path))
    }

    /// 打开着的第 `generation` 次文件夹里这些号的文件（完整路径、缓存键、大小、时间）。
    /// 不是这一次打开的返回 `None`；不在列表里的号略过。
    pub(super) fn opened_sources(
        &self,
        generation: u64,
        ids: &[u64],
    ) -> Option<Vec<cardcopy_core::thumbs::service::ThumbSource>> {
        let browser = &self.cull.runtime.get()?.browser;
        (browser.generation() == Some(generation)).then(|| browser.sources(ids))
    }

    /// 打开着的第 `generation` 次文件夹和它现在列出的文件。
    pub(super) fn opened_listing(&self, generation: u64) -> Option<(PathBuf, Vec<Entry>, bool)> {
        self.cull.runtime.get()?.browser.listing(generation)
    }

    pub(super) fn begin_rewrite(&self, path: &Path) -> Option<Rewrite> {
        self.cull.runtime.get()?.browser.begin_rewrite(path)
    }

    pub(super) fn end_rewrite(&self, rewrite: Rewrite) {
        if let Some(runtime) = self.cull.runtime.get() {
            runtime.browser.end_rewrite(rewrite);
        }
    }

    /// 打标记录按哪些根目录记相对位置：拷卡的（备份对比用它）在前。
    pub(super) fn mark_roots(&self) -> Vec<PathBuf> {
        let selected = lock(&self.cull.opened).as_ref().map(|o| o.root.clone());
        self.connected_copy_root()
            .into_iter()
            .chain(selected)
            .collect()
    }

    // ---------- 界面状态记忆 ----------

    /// 上次的界面状态。记下的文件夹属于别的根目录时，文件夹和展开节点从头开始。
    pub fn get_ui_state(&self) -> CullStateDto {
        let mut saved = ui_state::load(&self.paths.data_dir).cull;
        let cfg = lock(&self.config).clone();
        let key = cfg.cull_choice().map(|c| root_key(&c)).unwrap_or_default();
        if saved.root_key != key {
            saved.folder.clear();
            saved.expanded.clear();
        }
        state_dto(&saved)
    }

    pub fn save_ui_state(&self, state: CullStateDto) -> Result<(), String> {
        let cfg = lock(&self.config).clone();
        let mut all = ui_state::load(&self.paths.data_dir);
        all.cull = CullUiState {
            root_key: cfg.cull_choice().map(|c| root_key(&c)).unwrap_or_default(),
            folder: state.folder,
            expanded: state.expanded,
            include_sub: state.include_sub,
            view: state.view,
            sort: state.sort,
            sort_desc: state.sort_desc,
            thumb_size: state.thumb_size,
            info_panel: state.info_panel,
            filter_panel: state.filter_panel,
        };
        ui_state::save(&self.paths.data_dir, &all).map_err(|e| e.to_string())
    }

    // ---------- 缩略图缓存 ----------

    fn thumb_cache_dto(&self, cache: &ThumbCache) -> ThumbCacheDto {
        cache_dto(cache.status(), cache.dir().display().to_string())
    }

    pub fn thumb_cache_status(self: &Arc<Self>) -> ThumbCacheDto {
        let cache = Arc::clone(self.cull().thumbs.cache());
        self.thumb_cache_dto(&cache)
    }

    pub fn set_thumb_cache_limit(self: &Arc<Self>, limit_mb: u32) -> Result<ThumbCacheDto, String> {
        let (low, high) = config::THUMB_CACHE_RANGE_MB;
        if !(low..=high).contains(&limit_mb) {
            return Err(t!("cull.cache.bad_limit", low = low, high = high));
        }
        self.update_config(|c| {
            c.thumb_cache_limit_mb = limit_mb;
            Ok(())
        })?;
        let cache = Arc::clone(self.cull().thumbs.cache());
        cache.set_limit(u64::from(limit_mb) * MB);
        Ok(self.thumb_cache_dto(&cache))
    }

    pub fn clear_thumb_cache(self: &Arc<Self>) -> ThumbCacheDto {
        let cache = Arc::clone(self.cull().thumbs.cache());
        let removed = cache.clear();
        tracing::info!("{}", t!("cull.log.cache_cleared", count = removed));
        self.thumb_cache_dto(&cache)
    }

    // ---------- 写保护 ----------

    /// 这个完整路径现在能不能改；不能时返回原因代码。
    pub fn write_lock(self: &Arc<Self>, path: &Path) -> Option<&'static str> {
        // 刚插上的卡也要认得。
        self.poll_cards();
        let job_folders = lock(&self.job)
            .as_ref()
            .map(|j| j.folders.clone())
            .unwrap_or_default();
        if write_lock::overlaps(path, &job_folders) {
            return Some(write_lock::code::JOB);
        }
        write_lock::on_card(path, &self.card_snapshot(), self.platform.as_ref())
    }

    /// [`Self::write_lock`] 的界面版本；`path` 相对选片根目录。
    pub fn is_write_locked(self: &Arc<Self>, path: &str) -> Result<WriteLockDto, String> {
        let (root, _, _) = self.require_cull_root()?;
        let full = browse::resolve_rel(&root, path).ok_or_else(|| t!("cull.bad_path"))?;
        let code = self.write_lock(&full);
        Ok(WriteLockDto {
            locked: code.is_some(),
            reason_code: code,
            reason: code.map(|c| i18n::tr(c, &[])),
        })
    }
}
