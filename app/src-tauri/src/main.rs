//! Magpie 桌面程序（Tauri 2）。这里只是界面层的外壳：把前端命令转给
//! [`service::AppService`]，把服务发出的事件广播给窗口。

// 发布构建不弹出控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dto;
mod service;

use std::sync::Arc;

use cardcopy_core::config::{ConfigStore, LoadStatus};
use cardcopy_core::logging::{self, LogOptions};
use cardcopy_core::paths::AppPaths;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

use cardcopy_core::thumbs::service::ThumbReply;
use cardcopy_core::viewer::service::{ViewReply, Want};

use crate::dto::clearing::{ClearExpectation, ScopeInput, VerifyDto};
use crate::dto::copying::CancelPreviewDto;
use crate::dto::cull::{
    CullFolderDto, CullStateDto, FullSourceDto, SubDirDto, ThumbCacheDto, WriteLockDto,
};
use crate::dto::focus::{
    FocusDeletePreviewDto, FocusKeepDto, FocusStartDto, FocusStartInput, FocusStateDto,
};
use crate::dto::grouping::{GroupOpInput, GroupedCopyInput, GroupingDto, ShotDto};
use crate::dto::library::{ClassFilesDto, ClassificationDto, IndexStatusDto};
use crate::dto::marks::{MarkAckDto, MarkItemInput};
use crate::dto::removal::{DeleteExpectation, DeletePreviewDto, DeleteRefusalDto, DeleteResultDto};
use crate::dto::storage::StorageDto;
use crate::dto::structure::{FolderTemplateDto, StructureInput};
use crate::dto::sync::{SyncPreviewDto, SyncRequestInput};
use crate::dto::{
    CardDto, ClearErrorDto, ClearPreviewDto, InitDto, LogDto, ManualAddDto, PreviewDto,
    ScanPreviewDto, SessionSummaryDto, SettingsDto, SettingsInput,
};
use crate::service::{AppService, EventSink};

struct TauriSink(AppHandle);

impl EventSink for TauriSink {
    fn emit_json(&self, event: &str, payload: serde_json::Value) {
        if let Err(e) = self.0.emit(event, payload) {
            // 不能用 tracing（log 事件本身也走这里，会递归）。
            eprintln!(
                "{}",
                cardcopy_core::t!("app.text.emit_failed", event = event, error = e)
            );
        }
    }
}

type Svc<'a> = State<'a, Arc<AppService>>;

/// 要查各个存储位置所在的盘（网络位置可能慢），和下面几个涉及存储位置的命令一样用
/// async，不占用界面线程。
#[tauri::command]
async fn init_state(svc: Svc<'_>) -> Result<InitDto, String> {
    Ok(svc.inner().init_state())
}

#[tauri::command]
fn recent_logs(svc: Svc) -> Vec<LogDto> {
    svc.recent_logs()
}

/// 弹出文件夹选择框。必须是 async 命令：阻塞式对话框不能在主线程上等待。
#[tauri::command]
async fn pick_folder(app: AppHandle, title: String) -> Option<String> {
    app.dialog()
        .file()
        .set_title(title)
        .blocking_pick_folder()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.display().to_string())
}

#[tauri::command]
async fn set_default_root(svc: Svc<'_>, path: String) -> Result<String, String> {
    svc.inner().set_default_root(&path)
}

/// 查存储位置要访问各块盘（网络位置可能慢），这几个命令用 async。
#[tauri::command]
async fn get_storage(svc: Svc<'_>) -> Result<StorageDto, String> {
    Ok(svc.inner().poll_storage())
}

#[tauri::command]
async fn select_storage_preset(svc: Svc<'_>, id: String) -> Result<StorageDto, String> {
    svc.inner().select_storage_preset(&id)
}

#[tauri::command]
async fn add_storage_preset(
    svc: Svc<'_>,
    name: String,
    path: String,
) -> Result<StorageDto, String> {
    svc.inner().add_storage_preset(&name, &path)
}

#[tauri::command]
async fn rename_storage_preset(
    svc: Svc<'_>,
    id: String,
    name: String,
) -> Result<StorageDto, String> {
    svc.inner().rename_storage_preset(&id, &name)
}

#[tauri::command]
async fn delete_storage_preset(svc: Svc<'_>, id: String) -> Result<StorageDto, String> {
    svc.inner().delete_storage_preset(&id)
}

// ---------- 选片 ----------
// 这一组命令都要访问磁盘，用 async 不占用界面线程。

#[tauri::command]
async fn select_cull_preset(svc: Svc<'_>, id: String) -> Result<StorageDto, String> {
    svc.inner().select_cull_preset(&id)
}

#[tauri::command]
async fn set_cull_root(svc: Svc<'_>, path: String) -> Result<StorageDto, String> {
    svc.inner().set_cull_root(&path)
}

#[tauri::command]
async fn follow_copy_root(svc: Svc<'_>) -> Result<StorageDto, String> {
    svc.inner().follow_copy_root()
}

#[tauri::command]
async fn list_subdirs(svc: Svc<'_>, path: String) -> Result<Vec<SubDirDto>, String> {
    svc.inner().list_subdirs(&path)
}

#[tauri::command]
async fn open_folder(
    svc: Svc<'_>,
    path: String,
    include_sub: bool,
    request: u64,
) -> Result<CullFolderDto, String> {
    svc.inner().open_folder(&path, include_sub, request)
}

#[tauri::command]
async fn close_folder(svc: Svc<'_>) -> Result<(), String> {
    svc.inner().close_folder();
    Ok(())
}

#[tauri::command]
async fn set_visible(
    svc: Svc<'_>,
    generation: u64,
    visible: Vec<u64>,
    prefetch: Vec<u64>,
) -> Result<(), String> {
    svc.inner().set_visible(generation, &visible, &prefetch);
    Ok(())
}

#[tauri::command]
async fn get_ui_state(svc: Svc<'_>) -> Result<CullStateDto, String> {
    Ok(svc.inner().get_ui_state())
}

#[tauri::command]
async fn save_ui_state(svc: Svc<'_>, state: CullStateDto) -> Result<(), String> {
    svc.inner().save_ui_state(state)
}

#[tauri::command]
async fn thumb_cache_status(svc: Svc<'_>) -> Result<ThumbCacheDto, String> {
    Ok(svc.inner().thumb_cache_status())
}

#[tauri::command]
async fn set_thumb_cache_limit(svc: Svc<'_>, limit_mb: u32) -> Result<ThumbCacheDto, String> {
    svc.inner().set_thumb_cache_limit(limit_mb)
}

#[tauri::command]
async fn clear_thumb_cache(svc: Svc<'_>) -> Result<ThumbCacheDto, String> {
    Ok(svc.inner().clear_thumb_cache())
}

#[tauri::command]
async fn is_write_locked(svc: Svc<'_>, path: String) -> Result<WriteLockDto, String> {
    svc.inner().is_write_locked(&path)
}

#[tauri::command]
async fn viewer_focus(
    svc: Svc<'_>,
    generation: u64,
    ids: Vec<u64>,
    edge: u32,
) -> Result<(), String> {
    svc.inner().viewer_focus(generation, &ids, edge);
    Ok(())
}

/// 准备 100% 图（可能要调系统解码器），用 async。
#[tauri::command]
async fn full_source(svc: Svc<'_>, id: u64) -> Result<FullSourceDto, String> {
    svc.inner().full_source(id)
}

/// 返回要播放的视频的完整路径，同时**只对这一个文件**开放资源协议。
#[tauri::command]
async fn video_source(app: AppHandle, svc: Svc<'_>, id: u64) -> Result<String, String> {
    let path = svc.inner().video_source(id)?;
    app.asset_protocol_scope()
        .allow_file(&path)
        .map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

#[tauri::command]
async fn open_externally(svc: Svc<'_>, id: u64) -> Result<(), String> {
    svc.inner().open_externally(id)
}

/// 打标（第二轮 P9）。要查写保护（刚插上的卡也要认得），用 async 不占界面线程。
#[tauri::command]
async fn set_marks(
    svc: Svc<'_>,
    generation: u64,
    items: Vec<MarkItemInput>,
) -> Result<MarkAckDto, String> {
    svc.inner().set_marks(generation, &items)
}

#[tauri::command]
fn undo_marks(svc: Svc) -> MarkAckDto {
    svc.inner().undo_marks()
}

#[tauri::command]
fn redo_marks(svc: Svc) -> MarkAckDto {
    svc.inner().redo_marks()
}

/// 删除确认框的内容（第二轮 P10）。只读，但要读文件和查回收站，不占界面线程。
#[tauri::command]
async fn preview_delete(
    svc: Svc<'_>,
    generation: u64,
    ids: Vec<u64>,
    include_pairs: bool,
) -> Result<DeletePreviewDto, String> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || {
        svc.preview_delete(generation, &ids, include_pairs)
    })
    .await
    .map_err(|e| e.to_string())
}

/// 移到系统回收站（第二轮 P10）。服务层重算清单并重做全部检查；被删文件要读一遍内容，
/// 放到阻塞线程上。
#[tauri::command]
async fn delete_files(
    svc: Svc<'_>,
    generation: u64,
    ids: Vec<u64>,
    include_pairs: bool,
    expected: DeleteExpectation,
) -> Result<DeleteResultDto, DeleteRefusalDto> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || {
        svc.delete_files(generation, &ids, include_pairs, expected)
    })
    .await
    .unwrap_or_else(|e| {
        Err(DeleteRefusalDto {
            code: "app.internal",
            message: e.to_string(),
        })
    })
}

/// 同步标记前的预览（第二轮 P10）。只读。
#[tauri::command]
async fn preview_sync(
    svc: Svc<'_>,
    generation: u64,
    request: SyncRequestInput,
) -> Result<SyncPreviewDto, String> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || svc.preview_sync(generation, &request))
        .await
        .map_err(|e| e.to_string())?
}

/// 执行标记同步：排进打标队列，回执和 `set_marks` 一样。
#[tauri::command]
async fn apply_sync(
    svc: Svc<'_>,
    generation: u64,
    request: SyncRequestInput,
    overwrite: Vec<String>,
    token: String,
) -> Result<MarkAckDto, String> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || {
        svc.apply_sync(generation, &request, &overwrite, &token)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 失焦筛查（第二轮 P11）：打开着的文件夹里已有的结果和保留标记。要查缓存，不占界面线程。
#[tauri::command]
async fn focus_state(svc: Svc<'_>, generation: u64) -> Result<FocusStateDto, String> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || svc.focus_state(generation))
        .await
        .map_err(|e| e.to_string())?
}

/// 开始失焦分析（后台进行，进度随 `focus-progress` 到达）。
#[tauri::command]
async fn start_focus(
    svc: Svc<'_>,
    generation: u64,
    request: FocusStartInput,
) -> Result<FocusStartDto, String> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || svc.start_focus(generation, &request))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_focus(svc: Svc) {
    svc.cancel_focus();
}

/// 标上 / 去掉「保留」（只记在数据目录）。
#[tauri::command]
async fn set_focus_keep(
    svc: Svc<'_>,
    generation: u64,
    ids: Vec<u64>,
    keep: bool,
) -> Result<FocusKeepDto, String> {
    svc.inner().set_focus_keep(generation, &ids, keep)
}

/// 一键删除疑似失焦的确认框内容。只读。
#[tauri::command]
async fn preview_focus_delete(
    svc: Svc<'_>,
    generation: u64,
    ids: Vec<u64>,
    strictness: f64,
    include_pairs: bool,
) -> Result<FocusDeletePreviewDto, String> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || {
        svc.preview_focus_delete(generation, &ids, strictness, include_pairs)
    })
    .await
    .map_err(|e| e.to_string())
}

/// 执行一键删除（移到回收站，走和 `delete_files` 一样的流程）。
#[tauri::command]
async fn delete_focus(
    svc: Svc<'_>,
    generation: u64,
    ids: Vec<u64>,
    strictness: f64,
    include_pairs: bool,
    candidates: Vec<u64>,
    expected: DeleteExpectation,
) -> Result<DeleteResultDto, DeleteRefusalDto> {
    let svc = Arc::clone(svc.inner());
    tauri::async_runtime::spawn_blocking(move || {
        svc.delete_focus(
            generation,
            &ids,
            strictness,
            include_pairs,
            &candidates,
            expected,
        )
    })
    .await
    .unwrap_or_else(|e| {
        Err(DeleteRefusalDto {
            code: "app.internal",
            message: e.to_string(),
        })
    })
}

/// DNG 打标的选择（`ask` / `allow` / `deny`）。
#[tauri::command]
fn set_dng_choice(svc: Svc, choice: String) -> Result<(), String> {
    svc.set_dng_choice(&choice)
}

/// 全屏预览时让窗口铺满屏幕。
#[tauri::command]
fn set_fullscreen(window: tauri::Window, on: bool) -> Result<(), String> {
    window.set_fullscreen(on).map_err(|e| e.to_string())
}

/// 缩略图协议 `thumb`（Windows 上页面用 `http://thumb.localhost/<号>?t=256`）。全屏预览
/// 也走这里：`?t=screen&e=<屏幕长边像素>` 和 `?t=orig`（100% 查看用的图）。只认
/// 打开着的文件夹里的号；生成放在后台线程，这里立即返回。
fn serve_thumbnail(app: &AppHandle, uri: &tauri::http::Uri, responder: tauri::UriSchemeResponder) {
    let id = uri.path().trim_start_matches('/').parse::<u64>().ok();
    let param = |name: &str| {
        uri.query()
            .and_then(|q| q.split('&').find_map(|p| p.strip_prefix(name)))
    };
    let (Some(id), Some(svc)) = (id, app.try_state::<Arc<AppService>>()) else {
        responder.respond(thumb_response(ThumbReply::Cancelled));
        return;
    };
    let want = match param("t=") {
        Some("orig") => Some(Want::Full),
        Some("screen") => Some(Want::Screen(
            param("e=").and_then(|e| e.parse().ok()).unwrap_or(1920),
        )),
        _ => None,
    };
    match want {
        Some(want) => svc.inner().viewer_image(
            id,
            want,
            Box::new(move |reply| responder.respond(thumb_response(view_reply(reply)))),
        ),
        None => svc.inner().thumbnail(
            id,
            param("t=").and_then(|t| t.parse().ok()).unwrap_or(256),
            Box::new(move |reply| responder.respond(thumb_response(reply))),
        ),
    }
}

fn view_reply(reply: ViewReply) -> ThumbReply {
    match reply {
        ViewReply::Screen(data) => ThumbReply::Image(data.to_vec()),
        ViewReply::Full(image) => ThumbReply::Image(image.jpeg.clone()),
        ViewReply::Failed(e) => ThumbReply::Failed(e),
        ViewReply::Cancelled => ThumbReply::Cancelled,
    }
}

fn thumb_response(reply: ThumbReply) -> tauri::http::Response<Vec<u8>> {
    let (status, kind, body) = match reply {
        ThumbReply::Image(data) => (200, "image/jpeg", data),
        ThumbReply::Failed(e) => (415, "text/plain", e.code.as_bytes().to_vec()),
        ThumbReply::Cancelled => (404, "text/plain", Vec::new()),
    };
    let mut response = tauri::http::Response::new(body);
    *response.status_mut() =
        tauri::http::StatusCode::from_u16(status).unwrap_or(tauri::http::StatusCode::NOT_FOUND);
    let headers = response.headers_mut();
    headers.insert(
        tauri::http::header::CONTENT_TYPE,
        tauri::http::HeaderValue::from_static(kind),
    );
    headers.insert(
        tauri::http::header::CACHE_CONTROL,
        tauri::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[tauri::command]
fn add_virtual_card(svc: Svc, path: String) -> Result<CardDto, String> {
    svc.add_virtual_card(&path)
}

#[tauri::command]
fn remove_virtual_card(svc: Svc, key: String) {
    svc.remove_virtual_card(&key)
}

#[tauri::command]
fn add_manual_card(svc: Svc, path: String) -> Result<ManualAddDto, String> {
    svc.add_manual_card(&path)
}

#[tauri::command]
fn get_settings(svc: Svc) -> SettingsDto {
    svc.get_settings()
}

/// 切换界面语言（`en` / `zh`），记住选择；返回新的语言代码。
#[tauri::command]
fn set_language(svc: Svc, language: String) -> Result<String, String> {
    svc.set_language(&language)
}

#[tauri::command]
async fn save_settings(svc: Svc<'_>, settings: SettingsInput) -> Result<SettingsDto, String> {
    svc.inner().save_settings(settings)
}

#[tauri::command]
fn save_folder_template(svc: Svc, template: FolderTemplateDto) -> Result<SettingsDto, String> {
    svc.save_folder_template(template)
}

/// 清卡的两个命令要重新扫描整张卡，用 async 让它们不占用界面线程。
/// `card_key` 为空时指最近一次拷贝的那张卡。
#[tauri::command]
async fn prepare_clear(
    svc: Svc<'_>,
    card_key: Option<String>,
    mode: String,
    include_culled: bool,
) -> Result<ClearPreviewDto, String> {
    svc.inner()
        .preview_clear(card_key.as_deref(), &mode, include_culled)
}

#[tauri::command]
async fn start_clear(
    svc: Svc<'_>,
    card_key: Option<String>,
    mode: String,
    include_culled: bool,
    acknowledged: bool,
    unbacked_acknowledged: bool,
    expected: ClearExpectation,
) -> Result<(), ClearErrorDto> {
    svc.inner().start_card_clear(
        card_key.as_deref(),
        &mode,
        include_culled,
        acknowledged,
        unbacked_acknowledged,
        Some(expected),
    )
}

/// 开始核实要逐个查本地文件，用 async。
#[tauri::command]
async fn start_verify(svc: Svc<'_>, card_key: String, retry: bool) -> Result<(), String> {
    svc.inner().start_verify(&card_key, retry)
}

#[tauri::command]
fn cancel_verify(svc: Svc) {
    svc.inner().cancel_verify()
}

#[tauri::command]
fn get_verify(svc: Svc, card_key: String) -> VerifyDto {
    svc.inner().get_verify(&card_key)
}

#[tauri::command]
fn eject_card(svc: Svc, key: String) -> Result<(), String> {
    svc.eject_card(&key)
}

#[tauri::command]
fn forget_known_card(svc: Svc, serial: u32, label: String) -> Result<SettingsDto, String> {
    svc.forget_known_card(serial, &label)
}

#[tauri::command]
async fn preview_target(svc: Svc<'_>, project: String, date: String) -> Result<PreviewDto, String> {
    Ok(svc.inner().preview_target(&project, &date))
}

/// 开始拷贝。带 `grouped` 时按后端保存的分组拷进多个文件夹（此时忽略项目名、日期和
/// `append`）。分组拷贝要先重新扫描卡，所以是 async，不占用界面线程。
// 参数就是前端传的那些字段，拆成结构体反而要改接口。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn start_copy(
    svc: Svc<'_>,
    card_key: String,
    project: String,
    date: String,
    append: bool,
    unknown_policy: Option<String>,
    grouped: Option<GroupedCopyInput>,
    scope: Option<ScopeInput>,
    structure: Option<StructureInput>,
) -> Result<(), String> {
    match grouped {
        Some(grouped) => svc.inner().start_scoped_grouped_copy(
            &card_key,
            &grouped,
            unknown_policy.as_deref(),
            scope.as_ref(),
            structure.as_ref(),
        ),
        None => svc.inner().start_structured_copy(
            &card_key,
            &project,
            &date,
            append,
            unknown_policy.as_deref(),
            scope.as_ref(),
            structure.as_ref(),
        ),
    }
}

#[tauri::command]
fn analyze_card(svc: Svc, card_key: String, force: bool) -> Result<(), String> {
    svc.inner().analyze_card(&card_key, force)
}

#[tauri::command]
fn cancel_analysis(svc: Svc, card_key: String) {
    svc.cancel_analysis(&card_key)
}

/// 生成分组视图要从卡上读缩略图，用 async。
#[tauri::command]
async fn get_grouping(
    svc: Svc<'_>,
    card_key: String,
    unknown_policy: Option<String>,
    scope: Option<ScopeInput>,
) -> Result<GroupingDto, String> {
    svc.inner()
        .get_scoped_grouping(&card_key, unknown_policy.as_deref(), scope.as_ref())
}

#[tauri::command]
async fn grouping_op(
    svc: Svc<'_>,
    card_key: String,
    op: GroupOpInput,
    unknown_policy: Option<String>,
    scope: Option<ScopeInput>,
) -> Result<GroupingDto, String> {
    svc.inner()
        .scoped_grouping_op(&card_key, op, unknown_policy.as_deref(), scope.as_ref())
}

#[tauri::command]
fn get_group_shots(
    svc: Svc,
    card_key: String,
    group: u32,
    scope: Option<ScopeInput>,
) -> Result<Vec<ShotDto>, String> {
    svc.get_scoped_group_shots(&card_key, group, scope.as_ref())
}

#[tauri::command]
fn set_display_tz(svc: Svc, timezone: Option<String>) -> Result<(), String> {
    svc.set_display_tz(timezone.as_deref())
}

#[tauri::command]
fn set_camera_offset(
    svc: Svc,
    card_key: String,
    camera: String,
    minutes: i64,
) -> Result<(), String> {
    svc.set_camera_offset(&card_key, &camera, minutes)
}

/// 扫描整张卡需要时间，用 async 让它不占用界面线程。
#[tauri::command]
async fn scan_preview(svc: Svc<'_>, card_key: String) -> Result<ScanPreviewDto, String> {
    svc.inner().scan_preview(&card_key)
}

#[tauri::command]
async fn list_sessions(svc: Svc<'_>) -> Result<Vec<SessionSummaryDto>, String> {
    svc.inner().list_sessions()
}

#[tauri::command]
fn reveal_manifest(svc: Svc, session_id: String) -> Result<(), String> {
    svc.reveal_manifest(&session_id)
}

#[tauri::command]
fn reveal_copy_folder(svc: Svc, session_id: String) -> Result<(), String> {
    svc.reveal_copy_folder(&session_id)
}

#[tauri::command]
fn pause_copy(svc: Svc) -> Result<(), String> {
    svc.pause_copy()
}

#[tauri::command]
fn resume_copy(svc: Svc) -> Result<(), String> {
    svc.resume_copy()
}

/// 要等拷贝线程停下来，用 async 让它不占用界面线程。
#[tauri::command]
async fn preview_cancel_copy(svc: Svc<'_>) -> Result<CancelPreviewDto, String> {
    svc.inner().preview_cancel_copy()
}

#[tauri::command]
fn cancel_copy(svc: Svc) -> Result<(), String> {
    svc.cancel_copy()
}

#[tauri::command]
fn index_status(svc: Svc) -> IndexStatusDto {
    svc.index_status()
}

#[tauri::command]
fn cancel_index(svc: Svc) {
    svc.cancel_index()
}

#[tauri::command]
fn resume_index(svc: Svc) {
    svc.resume_index()
}

/// 汇总几千个文件的结果，用 async 让它不占用界面线程。
#[tauri::command]
async fn get_classification(svc: Svc<'_>, card_key: String) -> Result<ClassificationDto, String> {
    Ok(svc.inner().get_classification(&card_key))
}

#[tauri::command]
async fn get_class_files(
    svc: Svc<'_>,
    card_key: String,
    category: String,
    offset: usize,
    limit: usize,
) -> Result<ClassFilesDto, String> {
    svc.inner()
        .get_class_files(&card_key, &category, offset, limit)
}

fn main() {
    let paths = match AppPaths::resolve(None) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", cardcopy_core::t!("app.text.no_config_dir", error = e));
            std::process::exit(1);
        }
    };
    let hub = match logging::init(&LogOptions::new(&paths.log_dir)) {
        Ok(h) => h,
        Err(e) => {
            eprintln!(
                "{}",
                cardcopy_core::t!("app.text.logging_failed", error = e)
            );
            std::process::exit(1);
        }
    };
    // 先按配置里的语言设好，启动日志和「已读取设置」才是用户选的语言。
    if let Some(language) = ConfigStore::new(&paths.config_file).peek_language() {
        cardcopy_core::i18n::set_language(&language);
    }
    tracing::info!(
        "{}",
        cardcopy_core::t!("app.text.started", version = cardcopy_core::VERSION)
    );

    let (config, outcome) = match ConfigStore::new(&paths.config_file).load() {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(
                "{}",
                cardcopy_core::t!("app.text.config_load_failed", error = e)
            );
            std::process::exit(1);
        }
    };
    // 进程语言按配置设置（之后只由 set_language 命令切换）。
    cardcopy_core::i18n::set_language(&config.language);
    if let LoadStatus::RecoveredFromCorrupt { backup, .. } = &outcome.status {
        tracing::warn!(
            "{}",
            cardcopy_core::t!("app.text.config_corrupt", path = backup.display())
        );
    }
    if let Err(e) = paths.ensure_data_dir() {
        tracing::warn!("{e}");
    }

    let result = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, request, responder| {
            serve_thumbnail(ctx.app_handle(), request.uri(), responder);
        })
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let sink = Arc::new(TauriSink(app.handle().clone()));
            let svc = AppService::new(paths, config, Arc::from(cardcopy_platform::system()), sink);
            svc.start_log_forwarder(&hub);
            svc.start_card_watcher();
            svc.start_storage_watcher();
            // 后台建备份索引，不阻塞启动。
            svc.start_library();
            svc.start_cull();
            svc.start_marks();
            app.manage(svc);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            init_state,
            recent_logs,
            pick_folder,
            set_default_root,
            get_storage,
            select_storage_preset,
            add_storage_preset,
            rename_storage_preset,
            delete_storage_preset,
            select_cull_preset,
            set_cull_root,
            follow_copy_root,
            list_subdirs,
            open_folder,
            close_folder,
            set_visible,
            get_ui_state,
            save_ui_state,
            thumb_cache_status,
            set_thumb_cache_limit,
            clear_thumb_cache,
            is_write_locked,
            viewer_focus,
            full_source,
            video_source,
            open_externally,
            set_fullscreen,
            add_virtual_card,
            remove_virtual_card,
            add_manual_card,
            get_settings,
            set_language,
            save_settings,
            save_folder_template,
            forget_known_card,
            prepare_clear,
            start_clear,
            start_verify,
            cancel_verify,
            get_verify,
            eject_card,
            preview_target,
            start_copy,
            pause_copy,
            resume_copy,
            preview_cancel_copy,
            cancel_copy,
            scan_preview,
            list_sessions,
            reveal_manifest,
            reveal_copy_folder,
            analyze_card,
            cancel_analysis,
            get_grouping,
            grouping_op,
            get_group_shots,
            set_display_tz,
            set_camera_offset,
            index_status,
            cancel_index,
            resume_index,
            get_classification,
            get_class_files,
            set_marks,
            undo_marks,
            redo_marks,
            set_dng_choice,
            preview_delete,
            delete_files,
            preview_sync,
            apply_sync,
            focus_state,
            start_focus,
            cancel_focus,
            set_focus_keep,
            preview_focus_delete,
            delete_focus,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let svc = window.state::<Arc<AppService>>();
                // 还有标记没写完：先写完再关，不然排队的那些会悄悄丢掉。
                if svc.marks_pending() > 0 {
                    api.prevent_close();
                    let svc = Arc::clone(svc.inner());
                    let window = window.clone();
                    std::thread::spawn(move || {
                        if !svc.wait_marks_idle(std::time::Duration::from_secs(60)) {
                            tracing::warn!("{}", cardcopy_core::t!("mark.log.closed_early"));
                        }
                        let _ = window.destroy();
                    });
                }
                if svc.job_running() {
                    // 直接退出也安全（续传会接上），这里记一笔方便排查。
                    tracing::warn!("{}", cardcopy_core::t!("app.text.closed_while_copying"));
                }
            }
        })
        .run(tauri::generate_context!());
    match result {
        Ok(()) => tracing::info!("{}", cardcopy_core::t!("app.text.exit")),
        Err(e) => {
            tracing::error!("{}", cardcopy_core::t!("app.text.run_failed", error = e));
            std::process::exit(1);
        }
    }
}
