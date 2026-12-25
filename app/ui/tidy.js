// 删除废片（第二轮 P10，R14）和标记同步（R13）的对话框。
//
// 约定：
// - 删除和「同步选中 / 筛选结果」只作用于 markTargets() 给的对象：看得见并且选中的
//   （R11.7），全屏里是正在看的这张。
// - 一键删除疑似失焦（第二轮 P11，R15.14）用同一个对话框：openDeleteDialog({ ids, strictness })。
//   要删哪些由后端按严格程度、分析结果、保留和标记现算（只删疑似失焦、没保留、没打星的），
//   确认时把预览里的候选号带回去。
// - 能不能删、删哪些、能同步哪些全由后端决定；确认时把预览里的数量（删除）或指纹（同步）
//   带回去，后端现算的不一样就拒绝。
'use strict';

const tidy = {
  /** 删除对话框：{ generation, ids, preview, turn, busy, focus: null | { strictness, plan } } */
  del: null,
  /** 同步对话框：{ generation, selectedIds, filteredIds, preview, turn, busy } */
  sync: null,
  turn: 0,
};

const deleteDialogFocusBack = () => (viewer.open ? $('viewer') : cull.grid.view).focus({ preventScroll: true });

// ---------- 删除 ----------

/** 普通删除删看得见并选中的；ocus（{ ids, strictness }）时是一键删除疑似失焦。 */
function openDeleteDialog(focus = null) {
  if (cull.generation == null || tidy.del || tidy.sync) return;
  const ids = focus ? focus.ids : markTargets().map((e) => e.id);
  if (!ids.length) {
    notify(T(focus ? 'focus.nothing_in_scope' : 'delete.nothing_selected'), 'info');
    return;
  }
  tidy.del = {
    generation: cull.generation, ids, preview: null, turn: 0, busy: false,
    focus: focus ? { strictness: focus.strictness, plan: null } : null,
  };
  $('del-title').textContent = T(focus ? 'focus.delete_title' : 'delete.title');
  $('del-pairs').checked = false; // 默认不连带删配对文件（R14.4）
  $('del-list').classList.add('hidden');
  $('del-list').replaceChildren();
  $('del-result').classList.add('hidden');
  $('del-confirm').classList.remove('hidden');
  $('del-cancel').textContent = T('delete.cancel');
  $('del-modal').classList.remove('hidden');
  $('del-cancel').focus();
  refreshDeletePreview();
}

function closeDeleteDialog() {
  if (!tidy.del || tidy.del.busy) return;
  tidy.del = null;
  $('del-modal').classList.add('hidden');
  $('del-list').replaceChildren();
  deleteDialogFocusBack();
}

async function refreshDeletePreview() {
  const state = tidy.del;
  state.turn = ++tidy.turn;
  const turn = state.turn;
  state.preview = null;
  renderDeletePreview();
  let preview;
  try {
    if (state.focus) {
      const plan = await api.previewFocusDelete(state.generation, state.ids, state.focus.strictness, $('del-pairs').checked);
      if (tidy.del !== state || state.turn !== turn) return;
      state.focus.plan = plan;
      preview = plan.delete;
    } else {
      preview = await api.previewDelete(state.generation, state.ids, $('del-pairs').checked);
    }
  } catch (e) {
    preview = { refused: { code: '', message: String(e) }, files: 0, sidecars: 0, bytes: 0, pair_extra: 0, ignored: 0, items: [] };
  }
  if (tidy.del !== state || state.turn !== turn) return;
  state.preview = preview;
  renderDeletePreview();
}

function renderDeletePreview() {
  const p = tidy.del.preview;
  const show = (id, on) => $(id).classList.toggle('hidden', !on);
  $('del-confirm').disabled = !p || !!p.refused || !p.files || tidy.del.busy;
  $('del-confirm').textContent = p && p.files && !p.refused ? T('delete.confirm_count', { count: p.files }) : T('delete.confirm');
  $('del-summary').textContent = !p ? T('delete.checking')
    : p.files ? T('delete.summary', { count: p.files, size: bytes(p.bytes) }) : '';
  $('del-modal').dataset.state = !p ? 'checking' : p.refused ? 'refused' : 'ready';
  show('del-refused', !!p?.refused);
  $('del-refused').textContent = p?.refused?.message || '';
  $('del-refused').dataset.code = p?.refused?.code || '';
  show('del-pairs-row', !!p && p.pair_extra > 0);
  $('del-pairs-label').textContent = p ? T('delete.pairs', { count: p.pair_extra }) : '';
  show('del-sidecars', !!p && p.sidecars > 0);
  $('del-sidecars').textContent = p ? T('delete.sidecars', { count: p.sidecars }) : '';
  show('del-ignored', !!p && p.ignored > 0);
  $('del-ignored').textContent = p ? T('delete.ignored', { count: p.ignored }) : '';
  show('del-list-toggle', !!p && p.items.length > 0);
  const plan = tidy.del.focus?.plan;
  show('del-focus', !!plan);
  $('del-focus').textContent = plan ? T('focus.delete_summary', { soft: plan.soft, kept: plan.kept, marked: plan.marked, unsure: plan.unsure, none: plan.unanalyzed }) : '';
  $('del-list-toggle').textContent = T($('del-list').classList.contains('hidden') ? 'delete.show_list' : 'delete.hide_list');
  if (!$('del-list').classList.contains('hidden')) renderDeleteList();
}

/** 将要删除的清单，带缩略图（R14.3）。 */
function renderDeleteList() {
  const items = tidy.del?.preview?.items || [];
  $('del-list').replaceChildren(...items.map((it) => el('li', { class: 'del-item', 'data-path': it.path, 'data-role': it.role },
    it.id != null
      ? el('img', { class: 'del-thumb', alt: '', loading: 'lazy', src: api.thumbUrl(it.id, 256) })
      : el('span', { class: 'del-thumb del-thumb-file' }, 'XMP'),
    el('span', { class: 'del-name ellipsis', title: it.path }, it.path),
    it.role === 'selected' ? '' : el('span', { class: 'del-role' }, T(`delete.role.${it.role}`)),
    el('span', { class: 'del-size num' }, bytes(it.size)))));
}

async function confirmDelete() {
  const state = tidy.del;
  const p = state?.preview;
  if (!p || p.refused || state.busy) return;
  state.busy = true;
  $('del-modal').dataset.state = 'deleting';
  $('del-confirm').disabled = true;
  $('del-cancel').disabled = true;
  $('del-pairs').disabled = true;
  $('del-summary').textContent = T('delete.deleting');
  // 看着的视频先放开，免得删不掉。
  if (viewer.open) closeViewer();
  releaseLoupe();
  let result = null;
  let refused = null;
  try {
    const expected = { files: p.files, sidecars: p.sidecars, bytes: p.bytes, token: p.token };
    result = state.focus
      ? await api.deleteFocus(state.generation, state.ids, state.focus.strictness, $('del-pairs').checked, state.focus.plan.candidates, expected)
      : await api.deleteFiles(state.generation, state.ids, $('del-pairs').checked, expected);
  } catch (e) {
    refused = e?.message || String(e);
  }
  state.busy = false;
  $('del-cancel').disabled = false;
  $('del-pairs').disabled = false;
  if (refused !== null) {
    // 一个都没删：说明原因，重新算一遍给用户看。
    await refreshDeletePreview();
    if (tidy.del !== state) return;
    $('del-modal').dataset.state = 'refused';
    $('del-refused').textContent = refused;
    $('del-refused').classList.remove('hidden');
    $('del-confirm').disabled = true;
    renderCullSelection();
    return;
  }
  if (state.generation === cull.generation && result.deleted_paths.length) {
    for (const path of result.deleted_paths) cull.entries.delete(path);
    applyOrder();
    scheduleFacets();
    renderCullSelection();
  } else if (cull.view === 'loupe') {
    renderLoupe(true);
  }
  const done = T('delete.done', { count: result.deleted, size: bytes(result.deleted_bytes) });
  if (!result.problems.length && !result.aborted && !result.record_failures) {
    tidy.del = null;
    $('del-modal').classList.add('hidden');
    deleteDialogFocusBack();
    notify(done, 'info');
    return;
  }
  // 部分失败：逐个列出（R14.7）。
  $('del-modal').dataset.state = 'done';
  $('del-summary').textContent = done;
  for (const id of ['del-pairs-row', 'del-sidecars', 'del-ignored', 'del-focus', 'del-list-toggle', 'del-list', 'del-refused', 'del-confirm']) $(id).classList.add('hidden');
  $('del-cancel').textContent = T('delete.close');
  const notes = [];
  if (result.aborted) notes.push(T('delete.aborted'));
  if (result.record_failures) notes.push(T('delete.record_failures', { count: result.record_failures }));
  $('del-result-note').textContent = notes.join(' ');
  $('del-result-list').replaceChildren(...result.problems.map((it) => el('li', { 'data-path': it.path, 'data-code': it.code || '' },
    T(it.status === 'kept' ? 'delete.problem.kept' : 'delete.problem.failed', { name: it.path, reason: it.message || '' }))));
  $('del-result').classList.remove('hidden');
}

// ---------- 标记同步 ----------

const syncChoice = (name) => document.querySelector(`input[name="${name}"]:checked`)?.value;

function openSyncDialog() {
  if (cull.generation == null || tidy.del || tidy.sync) return;
  const selected = markTargets().map((e) => e.id);
  const filtered = cull.grid.items.map((e) => e.id);
  tidy.sync = { generation: cull.generation, selected, filtered, preview: null, turn: 0, busy: false };
  const scope = selected.length > 1 ? 'selected' : CullFilter.isActive(cull.filter) ? 'filtered' : 'folder';
  for (const input of document.querySelectorAll('input[name="sync-scope"]')) {
    input.checked = input.value === scope;
    input.disabled = (input.value === 'selected' && !selected.length) || (input.value === 'filtered' && !filtered.length);
  }
  document.querySelector('input[name="sync-direction"][value="jpeg_to_raw"]').checked = true;
  $('sync-include-sub').checked = cull.includeSub;
  $('sync-overwrite-all').checked = false;
  $('sync-modal').classList.remove('hidden');
  $('sync-cancel').focus();
  refreshSyncPreview();
}

function closeSyncDialog() {
  if (!tidy.sync || tidy.sync.busy) return;
  tidy.sync = null;
  $('sync-modal').classList.add('hidden');
  deleteDialogFocusBack();
}

function syncRequest() {
  const state = tidy.sync;
  const scope = syncChoice('sync-scope');
  return {
    direction: syncChoice('sync-direction'),
    scope,
    ids: scope === 'selected' ? state.selected : scope === 'filtered' ? state.filtered : [],
    include_sub: $('sync-include-sub').checked,
  };
}

async function refreshSyncPreview() {
  const state = tidy.sync;
  state.turn = ++tidy.turn;
  const turn = state.turn;
  state.preview = null;
  state.error = '';
  $('sync-overwrite-all').checked = false;
  $('sync-include-sub-row').classList.toggle('hidden', syncChoice('sync-scope') !== 'folder');
  renderSyncPreview();
  try {
    const preview = await api.previewSync(state.generation, syncRequest());
    if (tidy.sync !== state || state.turn !== turn) return;
    state.preview = preview;
  } catch (e) {
    if (tidy.sync !== state || state.turn !== turn) return;
    state.error = String(e);
  }
  renderSyncPreview();
}

/** 一组标记的文字说明。 */
function marksText(m) {
  const parts = [];
  if (m.rejected) parts.push(T('cull.mark.rejected'));
  else if (m.rating) parts.push('★'.repeat(m.rating));
  if (m.label) parts.push(T('sync.label_text', { label: m.label }));
  return parts.join(' · ') || T('sync.no_marks_text');
}

const chosenOverwrites = () => [...document.querySelectorAll('#sync-conflict-list input:checked')].map((i) => i.value);

function renderSyncConfirm() {
  const state = tidy.sync;
  const p = state.preview;
  const count = p ? p.will_sync.length + chosenOverwrites().length : 0;
  $('sync-confirm').disabled = !count || state.busy;
  $('sync-confirm').textContent = count ? T('sync.confirm_count', { count }) : T('sync.confirm');
}

function renderSyncPreview() {
  const state = tidy.sync;
  const p = state.preview;
  $('sync-modal').dataset.state = p ? 'ready' : state.error ? 'error' : 'checking';
  $('sync-status').textContent = p ? '' : state.error || T('sync.checking');
  $('sync-status').classList.toggle('hidden', !!p);
  $('sync-result').classList.toggle('hidden', !p);
  renderSyncConfirm();
  if (!p) return;
  const counts = {
    will: p.will_sync.length, conflicts: p.conflicts.length, unpaired: p.unpaired.length, none: p.no_marks, same: p.same,
  };
  $('sync-counts').replaceChildren(...Object.entries(counts).map(([key, n]) => el('li', { 'data-count': key, 'data-value': String(n) },
    el('span', {}, T(`sync.count.${key}`)), el('span', { class: 'num' }, String(n)))));
  const section = (id, on) => $(id).classList.toggle('hidden', !on);
  const pairLine = (it) => T('sync.pair_line', { source: it.source, target: it.target, marks: marksText(it.source_marks) });
  section('sync-will', counts.will);
  $('sync-will-list').replaceChildren(...p.will_sync.map((it) => el('li', { 'data-path': it.target }, pairLine(it))));
  section('sync-conflicts', counts.conflicts);
  $('sync-conflict-list').replaceChildren(...p.conflicts.map((it) => el('li', {},
    el('label', { class: 'check' },
      el('input', { type: 'checkbox', value: it.target, onchange: () => {
        $('sync-overwrite-all').checked = chosenOverwrites().length === p.conflicts.length;
        renderSyncConfirm();
      } }),
      el('span', {}, T('sync.conflict_line', { target: it.target, now: marksText(it.target_marks), next: marksText(it.source_marks) }))))));
  const skips = (id, listId, rows) => {
    section(id, rows.length);
    $(listId).replaceChildren(...rows.map((it) => el('li', { 'data-path': it.path, 'data-code': it.code },
      T('sync.skip_line', { name: it.path, reason: it.message }))));
  };
  skips('sync-unpaired', 'sync-unpaired-list', p.unpaired);
  skips('sync-locked', 'sync-locked-list', p.locked);
  renderSyncConfirm();
}

async function confirmSync() {
  const state = tidy.sync;
  const p = state?.preview;
  if (!p || state.busy) return;
  const request = syncRequest();
  const overwrite = chosenOverwrites();
  state.busy = true;
  renderSyncConfirm();
  tidy.sync = null;
  $('sync-modal').classList.add('hidden');
  deleteDialogFocusBack();
  await runSync(state.generation, request, overwrite, p.token);
}

/** 执行同步：和打标共用写入队列、状态行、撤销和 DNG 提问。 */
async function runSync(generation, request, overwrite, token) {
  if (generation !== cull.generation) return;
  marking.stepping += 1;
  marking.reported.clear();
  renderMarkStatus();
  try {
    const ack = await api.applySync(generation, request, overwrite, token);
    if (ack.needs_dng_consent) {
      askDng(() => runSync(generation, request, overwrite, token), ack.dng_count);
    } else {
      if (ack.op != null && !marking.reported.has(ack.op)) marking.remaining += ack.accepted.length;
      reportSkipped(ack.skipped);
      if (ack.op != null) notify(T('sync.started', { count: ack.accepted.length }), 'info');
    }
  } catch (e) {
    notify(String(e), 'error');
  }
  marking.stepping -= 1;
  renderMarkStatus();
}

// ---------- RAW + JPEG 配对（R13.9） ----------

/** 列表事件带来的整张配对对照表：改过配对关系的条目换成新对象。返回它们。 */
function applyPairs(pairs) {
  const changed = [];
  if (!pairs) return changed;
  for (const [path, entry] of cull.entries) {
    const pair = pairs[path] ?? null;
    if ((entry.pair ?? null) === pair) continue;
    const next = { ...entry, pair };
    cull.entries.set(path, next);
    changed.push(next);
  }
  return changed;
}

function bindTidy() {
  $('cull-delete').addEventListener('click', () => openDeleteDialog());
  $('cull-sync').addEventListener('click', openSyncDialog);
  $('del-cancel').addEventListener('click', closeDeleteDialog);
  $('del-confirm').addEventListener('click', confirmDelete);
  $('del-pairs').addEventListener('change', () => { if (tidy.del) refreshDeletePreview(); });
  $('del-list-toggle').addEventListener('click', () => {
    $('del-list').classList.toggle('hidden');
    renderDeletePreview();
  });
  $('sync-cancel').addEventListener('click', closeSyncDialog);
  $('sync-confirm').addEventListener('click', confirmSync);
  $('sync-overwrite-all').addEventListener('change', (e) => {
    for (const input of document.querySelectorAll('#sync-conflict-list input')) input.checked = e.target.checked;
    renderSyncConfirm();
  });
  for (const input of document.querySelectorAll('input[name="sync-direction"], input[name="sync-scope"], #sync-include-sub')) {
    input.addEventListener('change', () => { if (tidy.sync) refreshSyncPreview(); });
  }
  const onEscape = (id, close) => $(id).addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    e.stopPropagation();
    close();
  });
  onEscape('del-modal', closeDeleteDialog);
  onEscape('sync-modal', closeSyncDialog);
}
