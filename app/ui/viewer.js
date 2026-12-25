// 全屏预览（第二轮 P8，R12.1–R12.5）：照片适应屏幕 / 100% 拖动查看、视频播放、按当前排序和
// 筛选结果翻页。大图视图也用这里的图片缓存。快捷键见 keys.js。
//
// 约定：
// - 翻页范围和顺序就是列表现在显示的（cull.grid.items）。
// - 退出后选择和滚动位置与进入前一样：全屏期间不动列表（`grid.frozen`）。
// - 「清晰画面」是后端生成的屏幕档预览；它没到之前先用缩略图顶着。`dataset.clear` 记着
//   正在显示清晰画面的文件（走查和性能测量看它）。
'use strict';

const IMAGE_CACHE_LIMIT = 8;
/** 前后各预取几张。 */
const PREFETCH = 2;
const images = new Map(); // 地址 → { img, ok, promise }

const screenEdge = () => Math.min(4096, Math.max(640, Math.round(Math.max(screen.width, screen.height) * window.devicePixelRatio)));
const isPhoto = (e) => (e.kind === 'jpeg' || e.kind === 'raw') && e.size > 0;

/** 解码好的图片，按地址缓存最近几张。 */
function loadImage(url) {
  let record = images.get(url);
  if (record) {
    images.delete(url);
    images.set(url, record);
    return record;
  }
  const img = new Image();
  img.alt = '';
  img.draggable = false;
  record = { img, ok: false };
  img.src = url;
  record.promise = img.decode().then(
    () => { record.ok = true; return record; },
    (e) => {
      // 失败的（含被后端取消的）不记，下次重新要。
      if (images.get(url) === record) images.delete(url);
      throw e;
    },
  );
  record.promise.catch(() => {});
  images.set(url, record);
  for (const [key, old] of images) {
    if (images.size <= IMAGE_CACHE_LIMIT) break;
    if (old.img.isConnected) continue;
    images.delete(key);
    old.img.removeAttribute('src');
  }
  return record;
}

const screenUrl = (entry) => api.viewUrl(entry.id, 'screen', screenEdge());

/** 告诉后端现在看哪张（它和前后各两张先生成），并让页面把它们解码好。 */
function prepareImages(items, index) {
  const wanted = [index];
  for (let d = 1; d <= PREFETCH; d++) wanted.push(index + d, index - d);
  const entries = wanted.map((i) => items[i]).filter((e) => e && isPhoto(e));
  if (!entries.length || cull.generation == null) return;
  api.viewerFocus(cull.generation, entries.map((e) => e.id), screenEdge()).catch((e) => console.warn(`viewer_focus: ${e}`));
  for (const e of entries) loadImage(screenUrl(e));
}

/** 在 `stage` 里显示一个文件的适应屏幕画面。`current()` 为假时放弃。 */
function showPicture(stage, entry, current, onClear, onFail) {
  stage.dataset.clear = '';
  if (!isPhoto(entry)) {
    // 视频和别的文件：有缩略图就显示缩略图。
    if (entry.kind === 'video' && entry.size > 0) {
      stage.replaceChildren(el('img', { class: 'viewer-image fit', alt: '', draggable: 'false', src: api.thumbUrl(entry.id, 512) }));
    } else {
      stage.replaceChildren(el('p', { class: 'viewer-text' }, entry.problem ? T(entry.problem) : T('viewer.no_preview')));
    }
    return;
  }
  const url = screenUrl(entry);
  const clear = (record) => {
    record.img.className = 'viewer-image fit';
    record.img.removeAttribute('style');
    stage.replaceChildren(record.img);
    stage.dataset.clear = entry.path;
    onClear?.();
  };
  const attempt = (retries) => {
    const record = loadImage(url);
    if (record.ok) {
      clear(record);
      return;
    }
    record.promise.then(
      () => { if (current()) clear(record); },
      () => {
        if (!current()) return;
        if (retries > 0) {
          setTimeout(() => { if (current()) attempt(retries - 1); }, 120);
          return;
        }
        const reason = entry.problem ? T(entry.problem) : T('thumb.decode_failed');
        stage.replaceChildren(el('p', { class: 'viewer-text' }, T('viewer.image_failed', { reason })));
        onFail?.();
      },
    );
  };
  if (!images.get(url)?.ok) {
    stage.replaceChildren(el('img', { class: 'viewer-image fit placeholder', alt: '', draggable: 'false', src: api.thumbUrl(entry.id, 512) }));
  }
  attempt(2);
}

// ---------- 全屏 ----------

const viewer = {
  open: false,
  path: null,
  id: null,
  index: 0,
  /** 每换一张加一：迟到的结果据此丢掉。 */
  turn: 0,
  zoomed: false,
  zoomBusy: false,
  /** 进入前列表的位置。 */
  saved: null,
  restoring: 0,
  drag: null,
};

const viewerEntry = () => {
  const at = cull.grid.indexOf.get(viewer.path);
  return at === undefined ? null : cull.grid.items[at];
};

function openViewer(path) {
  if (viewer.open || cull.generation == null) return;
  const index = cull.grid.indexOf.get(path);
  if (index === undefined) return;
  if (!viewer.saved) {
    viewer.saved = {
      top: cull.grid.view.scrollTop,
      left: cull.grid.view.scrollLeft,
      width: window.innerWidth,
      height: window.innerHeight,
    };
  }
  viewer.restoring += 1;
  viewer.open = true;
  cull.grid.frozen = true;
  releaseLoupe();
  $('viewer').classList.remove('hidden');
  $('viewer').focus({ preventScroll: true });
  api.setFullscreen(true).catch((e) => console.warn(`set_fullscreen: ${e}`));
  viewerShow(index);
}

function closeViewer() {
  if (!viewer.open) return;
  viewer.open = false;
  viewer.turn += 1;
  stopVideo();
  setZoomed(false);
  $('viewer').classList.add('hidden');
  $('viewer-stage').replaceChildren();
  $('viewer-stage').dataset.clear = '';
  api.setFullscreen(false).catch((e) => console.warn(`set_fullscreen: ${e}`));
  restoreList();
}

/** 列表要换内容了：退出全屏后别把原来的滚动位置套到新列表上。 */
function forgetViewerPosition() {
  if (viewer.saved) viewer.saved = { ...viewer.saved, top: 0, left: 0 };
}

/** 全屏盖住了提示条：警告和错误在画面上也显示一份（R8.3 任务出错要马上看到）。 */
function viewerAlert(message, kind) {
  if (viewer.open && kind !== 'info') viewerNote(message, 'error');
}

/** 等窗口变回原来的大小再恢复列表，滚动位置才对得上。 */
function restoreList() {
  const token = ++viewer.restoring;
  const saved = viewer.saved;
  const deadline = performance.now() + 800;
  const attempt = () => {
    if (token !== viewer.restoring || viewer.open) return;
    const back = window.innerWidth === saved.width && window.innerHeight === saved.height;
    if (!back && performance.now() < deadline) {
      setTimeout(attempt, 16);
      return;
    }
    viewer.saved = null;
    const grid = cull.grid;
    grid.frozen = false;
    grid.relayout();
    grid.view.scrollTop = saved.top;
    grid.view.scrollLeft = saved.left;
    grid.render();
    grid.view.focus({ preventScroll: true });
    renderCullSelection();
    renderLoupe(true);
  };
  attempt();
}

function viewerNote(text, kind = '') {
  const note = $('viewer-note');
  note.textContent = text || '';
  note.dataset.kind = kind;
  note.classList.toggle('hidden', !text);
}

function viewerMessage(text, external = false) {
  $('viewer-message').classList.toggle('hidden', !text);
  $('viewer-message-text').textContent = text || '';
  $('viewer-open-external').classList.toggle('hidden', !external);
}

function renderViewerBar() {
  const entry = viewerEntry();
  if (!entry) return;
  $('viewer-name').textContent = entry.name;
  $('viewer-position').textContent = T('viewer.position', { index: viewer.index + 1, total: cull.grid.items.length });
  const rating = $('viewer-rating');
  rating.textContent = ratingText(entry);
  rating.classList.toggle('rejected', !!entry.rejected);
  rating.dataset.rating = entry.rejected ? '-1' : String(entry.rating || 0);
  const label = $('viewer-label');
  label.textContent = labelText(entry);
  label.dataset.color = entry.label ? entry.label_color || 'other' : '';
  // 失焦筛查的结果和保留（第二轮 P11）。
  $('viewer-focus').textContent = focusInfoText(entry);
  $('viewer-focus').dataset.state = entry.focus_state || '';
  const rows = Object.fromEntries(infoRows(entry));
  $('viewer-capture').textContent = [rows.exposure, rows.aperture, rows.iso && `ISO ${rows.iso}`, rows.focal, rows.camera]
    .filter(Boolean).join(' · ');
  $('viewer-hint').textContent = T(entry.kind === 'video' ? 'viewer.hint_video' : 'viewer.hint');
  renderZoomPill();
}

function viewerShow(index) {
  const entry = cull.grid.items[index];
  if (!entry) return;
  viewer.turn += 1;
  const turn = viewer.turn;
  viewer.index = index;
  viewer.path = entry.path;
  viewer.id = entry.id;
  stopVideo();
  setZoomed(false);
  viewerNote('');
  viewerMessage('');
  renderViewerBar();
  $('viewer').dataset.kind = entry.kind;
  const stage = $('viewer-stage');
  const current = () => viewer.open && viewer.turn === turn;
  if (entry.kind === 'video' && entry.size > 0) {
    stage.replaceChildren();
    stage.dataset.clear = '';
    playVideo(entry, current);
  } else {
    showPicture(stage, entry, current);
  }
  prepareImages(cull.grid.items, index);
}

function viewerStep(delta) {
  if (!viewer.open) return;
  const next = viewer.index + delta;
  if (next >= 0 && next < cull.grid.items.length) viewerShow(next);
}

/** 列表变了（排序结果、筛选、磁盘变化）：跟着现在这一张；它不见了就停到原位置上的那张。 */
function viewerOnListing() {
  if (!viewer.open) return;
  const count = cull.grid.items.length;
  if (!count) {
    closeViewer();
    return;
  }
  const at = cull.grid.indexOf.get(viewer.path);
  if (at === undefined) {
    viewerShow(Math.min(viewer.index, count - 1));
    return;
  }
  const entry = cull.grid.items[at];
  if (entry.id !== viewer.id) {
    viewerShow(at);
    return;
  }
  const moved = at !== viewer.index;
  viewer.index = at;
  renderViewerBar();
  if (moved) prepareImages(cull.grid.items, at);
}

// ---------- 100% 查看 ----------

function setZoomed(on) {
  viewer.zoomed = on;
  viewer.zoomBusy = false;
  viewer.drag = null;
  $('viewer-stage').classList.toggle('zoomed', on);
  renderZoomPill();
}

/** 顶栏右侧的缩放状态「适应 / 100%」（界面 v2）；视频不显示。 */
function renderZoomPill() {
  const entry = viewerEntry();
  const pill = $('viewer-zoom');
  const photo = !!entry && isPhoto(entry);
  pill.classList.toggle('hidden', !photo);
  pill.textContent = photo ? (viewer.zoomed ? '100%' : T('viewer.zoom.fit')) : '';
}

/** 点击在「适应屏幕」和 100%（图片一个像素对屏幕一个像素）之间切换。 */
async function toggleZoom(x, y) {
  const entry = viewerEntry();
  if (!entry || !isPhoto(entry) || viewer.zoomBusy) return;
  const stage = $('viewer-stage');
  const turn = viewer.turn;
  const current = () => viewer.open && viewer.turn === turn;
  if (viewer.zoomed) {
    setZoomed(false);
    viewerNote('');
    showPicture(stage, entry, current);
    return;
  }
  const shown = stage.querySelector('img');
  if (!shown) return;
  // 记住点在画面的哪个位置，放大后那里转到屏幕中间。
  const box = shown.getBoundingClientRect();
  const clamp = (v) => Math.min(1, Math.max(0, v));
  const fx = clamp((x - box.left) / (box.width || 1));
  const fy = clamp((y - box.top) / (box.height || 1));
  viewer.zoomBusy = true;
  viewerNote(T('viewer.loading_full'), 'busy');
  try {
    const source = await api.fullSource(entry.id);
    if (!current()) return;
    const record = loadImage(api.viewUrl(entry.id, 'orig'));
    await record.promise;
    if (!current()) return;
    const img = record.img;
    const width = img.naturalWidth / window.devicePixelRatio;
    const height = img.naturalHeight / window.devicePixelRatio;
    img.className = 'viewer-image actual';
    img.style.width = `${width}px`;
    img.style.height = `${height}px`;
    setZoomed(true);
    stage.replaceChildren(img);
    stage.dataset.source = source.source;
    stage.scrollLeft = fx * width - stage.clientWidth / 2;
    stage.scrollTop = fy * height - stage.clientHeight / 2;
    viewerNote(source.note_code ? T(source.note_code, { name: source.paired || '' }) : '', source.source);
  } catch (e) {
    if (!current()) return;
    viewer.zoomBusy = false;
    viewerNote(T('viewer.image_failed', { reason: String(e?.message || e) }), 'error');
  }
}

function onStagePointerDown(e) {
  if (e.button !== 0) return;
  const stage = $('viewer-stage');
  viewer.drag = { x: e.clientX, y: e.clientY, left: stage.scrollLeft, top: stage.scrollTop, moved: false };
  stage.setPointerCapture(e.pointerId);
  e.preventDefault();
}

function onStagePointerMove(e) {
  const drag = viewer.drag;
  if (!drag) return;
  const dx = e.clientX - drag.x;
  const dy = e.clientY - drag.y;
  // 手抖几个像素仍算点击。
  if (Math.abs(dx) > 4 || Math.abs(dy) > 4) drag.moved = true;
  if (drag.moved && viewer.zoomed) {
    const stage = $('viewer-stage');
    stage.scrollLeft = drag.left - dx;
    stage.scrollTop = drag.top - dy;
    stage.classList.add('dragging');
  }
}

function onStagePointerUp(e) {
  const drag = viewer.drag;
  viewer.drag = null;
  $('viewer-stage').classList.remove('dragging');
  if (drag && !drag.moved && e.type === 'pointerup') toggleZoom(e.clientX, e.clientY);
}

// ---------- 视频 ----------

const VIDEO_ERRORS = { 1: 'aborted', 2: 'network', 3: 'decode', 4: 'unsupported' };

function videoFailed(reason) {
  const video = $('viewer-video');
  video.classList.add('hidden');
  $('viewer-video-bar').classList.add('hidden');
  viewerMessage(T('viewer.video_failed', { reason }), true);
}

function stopVideo() {
  const video = $('viewer-video');
  video.classList.add('hidden');
  $('viewer-video-bar').classList.add('hidden');
  if (!video.getAttribute('src')) return;
  video.pause();
  // 拿掉地址再 load，放开文件。
  video.removeAttribute('src');
  video.load();
}

async function playVideo(entry, current) {
  const video = $('viewer-video');
  let path;
  try {
    path = await api.videoSource(entry.id);
  } catch (e) {
    if (current()) videoFailed(String(e));
    return;
  }
  if (!current()) return;
  video.muted = false;
  video.src = api.videoUrl(path);
  video.dataset.path = entry.path;
  video.classList.remove('hidden');
  $('viewer-video-bar').classList.remove('hidden');
  renderVideoProgress();
  try {
    await video.play();
  } catch (e) {
    if (!current() || e.name !== 'NotAllowedError') return; // 解不了的情况走 error 事件
    // 系统不允许带声音自动播放：静音播。
    video.muted = true;
    viewerNote(T('viewer.muted'), 'muted');
    video.play().catch((err) => console.warn(`video play: ${err}`));
  }
}

function renderVideoProgress() {
  const video = $('viewer-video');
  const total = Number.isFinite(video.duration) ? video.duration : 0;
  $('viewer-video-fill').style.width = total ? `${(video.currentTime / total) * 100}%` : '0';
  const state = video.paused && video.currentTime > 0 && !video.ended ? ` · ${T('viewer.paused')}` : '';
  $('viewer-video-time').textContent = `${duration(video.currentTime)} / ${duration(total)}${state}`;
}

function bindViewer() {
  const stage = $('viewer-stage');
  stage.addEventListener('pointerdown', onStagePointerDown);
  stage.addEventListener('pointermove', onStagePointerMove);
  stage.addEventListener('pointerup', onStagePointerUp);
  stage.addEventListener('pointercancel', onStagePointerUp);
  const video = $('viewer-video');
  video.addEventListener('click', () => {
    if (video.paused) video.play().catch((e) => console.warn(`video play: ${e}`));
    else video.pause();
  });
  video.addEventListener('error', () => {
    if (!viewer.open || !video.getAttribute('src')) return;
    videoFailed(T(`viewer.video_error.${VIDEO_ERRORS[video.error?.code] || 'unknown'}`));
  });
  // 能读文件但画面解不出来时（只有声音）。
  video.addEventListener('loadeddata', () => {
    if (viewer.open && video.getAttribute('src') && !video.videoWidth) videoFailed(T('viewer.video_error.no_picture'));
  });
  for (const type of ['timeupdate', 'durationchange', 'play', 'pause']) video.addEventListener(type, renderVideoProgress);
  $('viewer-video-track').addEventListener('click', (e) => {
    const box = e.currentTarget.getBoundingClientRect();
    if (Number.isFinite(video.duration)) video.currentTime = ((e.clientX - box.left) / box.width) * video.duration;
  });
  $('viewer-open-external').addEventListener('click', async () => {
    try {
      await api.openExternally(viewer.id);
    } catch (e) {
      viewerNote(String(e), 'error');
    }
  });
}
