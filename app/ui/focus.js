// 失焦照片筛查（第二轮 P11，R15，**试验性**）：面板、后台分析的进度、严格程度、复核、保留
// （K）和一键删除。分类规则见 focus-rules.js，后端见 app/src-tauri/src/service/focus.rs。
//
// 约定：
// - 分析结果按列表号存（本软件打标改写文件时号不变，结果仍然有效；外部改了内容号会变，
//   就成了「没分析」）。保留标记按路径存。
// - 严格程度只在这里重新分类（不调用后端，R15.4）；一键删除时把严格程度带给后端，由后端
//   用现读的结果、标记和保留重算要删哪些。
// - 一键删除的范围是现在看得见的（筛选结果，R11.7）；面板里选「选中的」时是看得见并选中的。
'use strict';

const focusUi = {
  /** 列表号 → 分析结果 { score, sharpness, unsure, unsure_text }。 */
  results: new Map(),
  /** 按 K 标了保留的路径。 */
  kept: new Set(),
  /** { loose, standard, strict }；还没从后端拿到时为 null。 */
  thresholds: null,
  strictness: FocusRules.LEVELS.standard,
  /** 这个文件夹正在分析时的进度 { done, total, failed, eta_ms }。 */
  running: null,
  /** 复核：只看疑似失焦、最糊的在前。 */
  review: false,
  keepError: null,
  turn: 0,
  refreshTimer: null,
};

/** 列表条目加上失焦信息（marks.js 的 shownEntry 调用）。 */
function focusDecorate(entry) {
  if (!focusUi.thresholds) return entry;
  return FocusRules.decorate(entry, focusUi.results.get(entry.id), focusUi.kept.has(entry.path), focusUi.thresholds, focusUi.strictness);
}

/** 复核时的顺序（cull-view.js 的 visibleEntries 调用）。 */
function focusOrder(entries) {
  return focusReviewing() ? FocusRules.reviewOrder(entries) : entries;
}

const focusReviewing = () => focusUi.review && cull.filter.focus.has('soft');

// ---------- 打开 / 关闭文件夹 ----------

function focusReset() {
  focusUi.turn += 1;
  focusUi.results.clear();
  focusUi.kept.clear();
  focusUi.running = null;
  focusUi.review = false;
  focusUi.keepError = null;
  clearTimeout(focusUi.refreshTimer);
  focusUi.refreshTimer = null;
  renderFocusPanel();
}

/** 打开了一个文件夹：读已有的结果和保留标记。 */
async function focusFolderOpened(generation) {
  const turn = ++focusUi.turn;
  let state;
  const stale = () => turn !== focusUi.turn || generation !== cull.generation;
  // 这次请求到后端时那边可能已经换了文件夹（用户点了别的文件夹，或正在看的文件夹被改名 / 删除，
  // 后端关掉它），会返回「打开的文件夹变了，请重试」。前者前端已经换走（closeCurrentFolder →
  // focusReset 加了 turn）；后者后端的 cull-closed 事件可能比这个错误晚一点到。所以出错时：已过期
  // 就静默丢掉；还没过期就稍等一下再看，过期了同样丢掉，仍是当前文件夹就重试一次，再失败才算真的出错。
  for (let attempt = 0; ; attempt++) {
    try {
      state = await api.focusState(generation);
      break;
    } catch (e) {
      if (stale()) return;
      if (attempt >= 1) {
        console.warn(`focus_state: ${e}`);
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 500));
      if (stale()) return;
    }
  }
  if (stale()) return;
  focusUi.thresholds = state.thresholds;
  focusUi.keepError = state.keep_error;
  for (const r of state.results) focusUi.results.set(r.id, r);
  focusUi.kept = new Set(state.kept);
  focusUi.running = state.running;
  applyOrder();
  renderFocusPanel();
}

function scheduleFocusRefresh() {
  if (focusUi.refreshTimer) return;
  focusUi.refreshTimer = setTimeout(() => {
    focusUi.refreshTimer = null;
    refreshAfterMarks();
    renderFocusPanel();
  }, 150);
}

// ---------- 事件 ----------

function onFocusProgress(event) {
  if (event.generation !== cull.generation) return;
  for (const r of event.results) focusUi.results.set(r.id, r);
  focusUi.running = event.progress;
  scheduleFocusRefresh();
  renderFocusProgress();
}

function onFocusFinished(event) {
  if (event.generation !== cull.generation) return;
  focusUi.running = null;
  renderFocusPanel();
  scheduleFocusRefresh();
  if (event.cancelled) {
    if (event.reason === 'user') notify(T('focus.cancelled', { done: event.done, total: event.total }), 'info');
    return;
  }
  const failed = event.failed ? T('focus.finished_failed', { count: event.failed }) : '';
  notify(`${T('focus.finished', { count: event.done - event.failed })}${failed}`, event.failed ? 'warn' : 'info');
}

// ---------- 分析 ----------

const focusChoice = (name) => document.querySelector(`input[name="${name}"]:checked`)?.value;

/** 面板里选的范围对应的文件。 */
function focusScopeEntries() {
  const scope = focusChoice('focus-scope');
  if (scope === 'selected') return markTargets();
  if (scope === 'filtered') return cull.grid.items;
  return [...cull.entries.values()];
}

async function startFocus() {
  if (cull.generation == null || focusUi.running) return;
  const ids = focusScopeEntries().map((e) => e.id);
  if (!ids.length) {
    notify(T('focus.nothing_in_scope'), 'info');
    return;
  }
  const generation = cull.generation;
  try {
    const ack = await api.startFocus(generation, { ids, kinds: $('focus-kinds').value, force: $('focus-force').checked });
    if (generation !== cull.generation) return;
    if (!ack.queued) {
      notify(T('focus.nothing_to_do', { already: ack.already }), 'info');
    } else if (!focusUi.running) {
      focusUi.running = { done: 0, total: ack.queued, failed: 0, eta_ms: null };
    }
  } catch (e) {
    notify(String(e), 'error');
  }
  renderFocusPanel();
}

async function cancelFocus() {
  try {
    await api.cancelFocus();
  } catch (e) {
    notify(String(e), 'error');
  }
}

function setStrictness(value) {
  focusUi.strictness = Math.min(100, Math.max(0, Number(value) || 0));
  $('focus-strictness').value = String(focusUi.strictness);
  applyOrder();
  renderFocusPanel();
}

function toggleReview() {
  if (focusReviewing()) {
    focusUi.review = false;
    cull.filter.focus.delete('soft');
  } else {
    cull.filter = CullFilter.empty();
    cull.filter.focus.add('soft');
    focusUi.review = true;
  }
  applyOrder({ byUser: true });
  renderFacets();
  renderFocusPanel();
  cull.grid.view.focus({ preventScroll: true });
}

// ---------- 保留（K） ----------

/** 按 K：作用于全屏里正在看的或看得见并选中的照片（R11.7）。 */
async function toggleKeep() {
  if (cull.generation == null) return;
  const plan = FocusRules.keepToggle(markTargets());
  if (!plan) return;
  const generation = cull.generation;
  const paths = markTargets().filter(FocusRules.isPhoto).map((e) => e.path);
  const before = new Set(focusUi.kept);
  for (const p of paths) {
    if (plan.keep) focusUi.kept.add(p);
    else focusUi.kept.delete(p);
  }
  refreshAfterMarks();
  renderFocusPanel();
  try {
    const ack = await api.setFocusKeep(generation, plan.ids, plan.keep);
    if (generation !== cull.generation) return;
    for (const p of ack.kept) focusUi.kept.add(p);
    for (const p of ack.unkept) focusUi.kept.delete(p);
  } catch (e) {
    if (generation === cull.generation) focusUi.kept = before;
    notify(String(e), 'error');
  }
  refreshAfterMarks();
  renderFocusPanel();
}

// ---------- 一键删除 ----------

function openFocusDelete() {
  if (cull.generation == null || tidy.del || tidy.sync) return;
  const entries = focusChoice('focus-scope') === 'selected' ? markTargets() : cull.grid.items;
  openDeleteDialog({ ids: entries.map((e) => e.id), strictness: focusUi.strictness });
}

// ---------- 面板 ----------

function setFocusPanel(open) {
  cull.focusPanel = open;
  renderPanels();
}

function renderFocusProgress() {
  const r = focusUi.running;
  $('focus-progress').classList.toggle('hidden', !r);
  $('focus-start').classList.toggle('hidden', !!r);
  $('focus-cancel').classList.toggle('hidden', !r);
  if (!r) return;
  $('focus-fill').style.width = `${r.total ? Math.round((r.done / r.total) * 100) : 0}%`;
  const eta = r.eta_ms != null ? T('focus.eta', { time: duration(Math.ceil(r.eta_ms / 1000)) }) : '';
  $('focus-progress-text').textContent = `${T('focus.progress', { done: r.done, total: r.total })}${eta ? ` · ${eta}` : ''}`;
}

function renderFocusPanel() {
  $('cull-focus-toggle')?.setAttribute('aria-pressed', String(!!cull.focusPanel));
  if (!cull.focusPanel) return;
  const n = FocusRules.counts(shownEntries());
  for (const [key, value] of Object.entries(n)) {
    const row = document.querySelector(`#focus-counts [data-count="${key}"] .num`);
    if (row) row.textContent = String(value);
  }
  const p = focusUi.strictness;
  for (const button of document.querySelectorAll('#focus-levels button')) {
    button.setAttribute('aria-pressed', String(Number(button.dataset.level) === p));
  }
  $('focus-strictness').value = String(p);
  $('focus-strictness-value').textContent = String(Math.round(p));
  const open = cull.generation != null;
  $('focus-start').disabled = !open || !!focusUi.running;
  $('focus-review').disabled = !open;
  $('focus-review').setAttribute('aria-pressed', String(focusReviewing()));
  $('focus-review').textContent = T(focusReviewing() ? 'focus.review_off' : 'focus.review', { count: n.soft });
  $('focus-delete').disabled = !open || !n.deletable || !!focusUi.keepError;
  $('focus-delete').textContent = T('focus.delete', { count: n.deletable });
  $('focus-keep-error').classList.toggle('hidden', !focusUi.keepError);
  $('focus-keep-error').textContent = focusUi.keepError || '';
  renderFocusProgress();
}

async function bindFocus() {
  $('cull-focus-toggle').addEventListener('click', () => setFocusPanel(!cull.focusPanel));
  $('focus-start').addEventListener('click', startFocus);
  $('focus-cancel').addEventListener('click', cancelFocus);
  $('focus-strictness').addEventListener('input', () => setStrictness($('focus-strictness').value));
  for (const button of document.querySelectorAll('#focus-levels button')) {
    button.addEventListener('click', () => setStrictness(button.dataset.level));
  }
  $('focus-review').addEventListener('click', toggleReview);
  $('focus-delete').addEventListener('click', openFocusDelete);
  await api.on('focus-progress', onFocusProgress);
  await api.on('focus-finished', onFocusFinished);
}
