// 打标（第二轮 P9，R12.6–R12.9、R12.14）：星级、颜色标签、拒绝、撤销，右键菜单和 DNG 确认。
// 快捷键见 keys.js（markAction），规则见 mark-rules.js。
//
// 约定：
// - 按键后先改画面（`marking.pending` 里的值盖在条目上），再把指令发给后端；真正写没写成
//   看 `mark-status` 事件。**没收到 saved 之前只显示「正在保存」，不说已保存。**
// - 一个文件有几条指令没写完就盖几层；最后一条有结果后撤掉，显示后端报来的文件里的真实值
//   （失败时就是原来的值）。
// - 筛选视图里打标后焦点文件不再符合条件时停到它后面那一张（R12.9）。
'use strict';

const marking = {
  /** path → { marks, count }：已经发出去、还没有结果的值。 */
  pending: new Map(),
  /** path → 失败原因（下次写成功或换文件夹时清掉）。 */
  failed: new Map(),
  /** 队列里还没写完的文件数。 */
  remaining: 0,
  /** 发出去还没收到回执的撤销、重做。 */
  stepping: 0,
  /** 已经有结果事件到达的操作号（结果可能比回执先到）。 */
  reported: new Set(),
  /** 本批失败的个数（给状态行）。 */
  failures: 0,
  /** 结果事件引起的重排合并着做（一次给几百个文件打标时事件很密）。 */
  refreshTimer: null,
  /** 等用户回答 DNG 问题的那次指令。 */
  asking: null,
};

/** 列表里实际显示的样子（加上失焦筛查的结果和保留，见 focus.js）。 */
function shownEntry(entry) {
  const pending = marking.pending.get(entry.path);
  const failed = marking.failed.get(entry.path);
  if (!pending && !failed) return focusDecorate(entry);
  return focusDecorate({ ...entry, ...(pending ? pending.marks : {}), mark_state: pending ? 'pending' : 'failed', mark_error: pending ? '' : failed });
}

const shownEntries = () => [...cull.entries.values()].map(shownEntry);

function resetMarking() {
  marking.pending.clear();
  marking.failed.clear();
  marking.asking = null;
  clearTimeout(marking.refreshTimer);
  marking.refreshTimer = null;
  $('mark-dng').classList.add('hidden');
  closeMarkMenu();
}

/** 打标作用的对象：全屏里是正在看的这张；列表里是看得见并且选中的（R11.7）。 */
function markTargets() {
  if (cull.generation == null) return [];
  if (viewer.open) {
    const entry = viewerEntry();
    return entry ? [entry] : [];
  }
  return cull.grid.items.filter((it) => cull.grid.selected.has(it.path));
}

function applyMarkAction(action) {
  if (action.type === 'undo' || action.type === 'redo') {
    stepHistory(action.type);
    return;
  }
  const targets = markTargets().filter((e) => e.kind !== 'other');
  const changes = MarkRules.changes(targets, action);
  if (changes.length) sendMarks(changes);
}

const isDng = (entry) => /\.dng$/i.test(entry.name);

function hold(path, marks) {
  const old = marking.pending.get(path);
  marking.pending.set(path, { marks, count: (old?.count || 0) + 1 });
  marking.failed.delete(path);
}

/** 撤掉一层。 */
function release(path) {
  const pending = marking.pending.get(path);
  if (!pending) return;
  pending.count -= 1;
  if (pending.count <= 0) marking.pending.delete(path);
}

async function sendMarks(changes) {
  const generation = cull.generation;
  // DNG 可能要先问用户：等回执再改画面。
  const held = changes.filter((c) => !isDng(c.entry));
  for (const c of held) hold(c.entry.path, c.marks);
  if (held.length) {
    marking.remaining += held.length;
    refreshAfterMarks();
  }
  const unhold = () => {
    for (const c of held) release(c.entry.path);
    marking.remaining = Math.max(0, marking.remaining - held.length);
    refreshAfterMarks();
  };
  let ack;
  try {
    ack = await api.setMarks(generation, changes.map((c) => c.item));
  } catch (e) {
    unhold();
    markNotice(String(e), 'error');
    return;
  }
  if (generation !== cull.generation) return;
  if (ack.needs_dng_consent) {
    unhold();
    askDng(() => sendMarks(changes), ack.dng_count);
    return;
  }
  const accepted = new Set(ack.accepted);
  let changed = false;
  for (const c of held) {
    if (accepted.has(c.entry.path)) continue;
    release(c.entry.path);
    marking.remaining = Math.max(0, marking.remaining - 1);
    changed = true;
  }
  if (changed) refreshAfterMarks();
  reportSkipped(ack.skipped);
  renderMarkStatus();
}

/** 没排进队列的文件：按原因合并说明。 */
function reportSkipped(skipped) {
  if (!skipped.length) return;
  const groups = new Map();
  for (const s of skipped) {
    const group = groups.get(s.message) || [];
    group.push(s.name);
    groups.set(s.message, group);
  }
  const lines = [...groups].map(([reason, names]) => T('mark.skipped', {
    count: names.length, name: names[0], reason,
  }));
  markNotice(lines.join(' '), 'warn');
}

function markNotice(message, kind) {
  notify(message, kind);
}

async function stepHistory(kind) {
  marking.stepping += 1;
  marking.reported.clear();
  renderMarkStatus();
  try {
    const ack = await (kind === 'undo' ? api.undoMarks() : api.redoMarks());
    if (ack.op == null) markNotice(T(kind === 'undo' ? 'mark.nothing_to_undo' : 'mark.nothing_to_redo'), 'info');
    else if (!marking.reported.has(ack.op)) marking.remaining += ack.accepted.length;
  } catch (e) {
    markNotice(String(e), 'error');
  }
  marking.stepping -= 1;
  renderMarkStatus();
}

/** `mark-status`：一个文件的写入结束了。 */
function onMarkStatus(event) {
  marking.remaining = event.remaining;
  marking.reported.add(event.op);
  const here = event.generation === cull.generation;
  if (here) {
    if (event.action === 'apply') release(event.path);
    const entry = cull.entries.get(event.path);
    if (entry && event.marks) cull.entries.set(event.path, { ...entry, ...event.marks });
    if (event.status === 'failed') marking.failed.set(event.path, event.message);
    else marking.failed.delete(event.path);
  }
  if (event.status === 'failed') {
    marking.failures += 1;
    // R12.14：写失败一定要说出来。
    markNotice(T('mark.failed', { name: event.name, reason: event.message }), 'error');
    if (viewer.open) viewerNote(T('mark.failed', { name: event.name, reason: event.message }), 'error');
  }
  if (here && !marking.refreshTimer) {
    marking.refreshTimer = setTimeout(refreshAfterMarks, 30);
  }
  renderMarkStatus();
}

/** 标记变了：重排、重筛。焦点文件被筛掉时停到它后面那一张，不跳回开头（R12.9）。 */
function refreshAfterMarks() {
  clearTimeout(marking.refreshTimer);
  marking.refreshTimer = null;
  const grid = cull.grid;
  const before = grid.items;
  const focus = grid.focus ?? before.find((it) => grid.selected.has(it.path))?.path ?? null;
  const at = focus === null ? -1 : before.findIndex((it) => it.path === focus);
  applyOrder();
  if (!viewer.open && at >= 0 && !grid.indexOf.has(focus) && grid.items.length) {
    const stays = (it) => grid.indexOf.has(it.path);
    const next = before.slice(at + 1).find(stays) ?? before.slice(0, at).reverse().find(stays);
    if (next) {
      if (grid.selected.size) {
        grid.focus = next.path;
        grid.anchor = next.path;
        grid.scrollTo(grid.indexOf.get(next.path));
        grid.refreshSelection();
      } else {
        grid.choose(next.path);
      }
    }
  }
  scheduleFacets();
  renderCullSelection();
  if (viewer.open) renderViewerBar();
  if (cull.view === 'loupe') renderLoupe();
  renderMarkStatus();
}

/** 待保存 / 已保存 / 失败（R12.14）。 */
function renderMarkStatus() {
  let text = '';
  let state = '';
  const waiting = marking.pending.size > 0 || marking.remaining > 0 || marking.stepping > 0;
  if (waiting) {
    text = T('mark.status.saving', { count: Math.max(marking.remaining, marking.pending.size) });
    state = 'saving';
  } else if (marking.failed.size) {
    text = T('mark.status.failed', { count: marking.failed.size });
    state = 'failed';
  } else if ($('cull-mark-status').dataset.state === 'saving' || $('cull-mark-status').dataset.state === 'saved') {
    text = T('mark.status.saved');
    state = 'saved';
  }
  for (const id of ['cull-mark-status', 'viewer-mark-status']) {
    const node = $(id);
    node.textContent = text;
    node.dataset.state = state;
  }
}

function clearMarkStatus() {
  for (const id of ['cull-mark-status', 'viewer-mark-status']) {
    $(id).textContent = '';
    $(id).dataset.state = '';
  }
}

// ---------- DNG ----------

/** `retry`：用户回答以后重发那次指令。 */
function askDng(retry, count) {
  marking.asking = { retry, generation: cull.generation };
  $('mark-dng-text').textContent = T('mark.dng.text', { count });
  $('mark-dng').classList.remove('hidden');
  $('mark-dng-cancel').focus();
}

/** `choice`：'allow' / 'deny' 记住并继续；null 是取消（什么都不写、也不记）。 */
async function answerDng(choice) {
  const asking = marking.asking;
  marking.asking = null;
  $('mark-dng').classList.add('hidden');
  (viewer.open ? $('viewer') : cull.grid.view).focus({ preventScroll: true });
  if (!asking || choice === null || asking.generation !== cull.generation) return;
  try {
    await api.setDngChoice(choice);
  } catch (e) {
    markNotice(String(e), 'error');
    return;
  }
  asking.retry();
}

// ---------- 右键菜单 ----------

function closeMarkMenu() {
  $('mark-menu').classList.add('hidden');
}

const markMenuOpen = () => !$('mark-menu').classList.contains('hidden');

function openMarkMenu(x, y) {
  const targets = markTargets();
  if (!targets.length) return;
  const menu = $('mark-menu');
  const item = (text, action, extra = {}) => el('button', {
    class: 'mark-menu-item', type: 'button', role: 'menuitem',
    onclick: () => { closeMarkMenu(); applyMarkAction(action); }, ...extra,
  }, text);
  const swatch = (name) => el('span', { class: 'swatch', 'data-color': name.toLowerCase() });
  menu.replaceChildren(
    el('p', { class: 'mark-menu-head' }, T('mark.menu.head', { count: targets.length })),
    el('div', { class: 'mark-menu-stars' }, ...[1, 2, 3, 4, 5].map((n) => item('★'.repeat(n), { type: 'rate', n }, { 'data-mark': `rate-${n}` }))),
    item(T('mark.menu.clear_rating'), { type: 'rate', n: 0 }, { 'data-mark': 'rate-0' }),
    el('hr', {}),
    ...MarkRules.LABELS.map((name) => {
      const button = item(T(`cull.label.${name.toLowerCase()}`), { type: 'label', name }, { 'data-mark': `label-${name}` });
      button.prepend(swatch(name));
      return button;
    }),
    item(T('mark.menu.clear_label'), { type: 'label', name: null }, { 'data-mark': 'label-none' }),
    el('hr', {}),
    item(T('mark.menu.reject'), { type: 'reject' }, { 'data-mark': 'reject' }),
    el('hr', {}),
    item(T('mark.menu.undo'), { type: 'undo' }, { 'data-mark': 'undo' }),
    item(T('mark.menu.redo'), { type: 'redo' }, { 'data-mark': 'redo' }),
    el('hr', {}),
    ...[['keep', 'focus.menu.keep', toggleKeep], ['sync', 'sync.button', openSyncDialog], ['delete', 'delete.menu', () => openDeleteDialog()]].map(([key, text, open]) => el('button', {
      class: 'mark-menu-item', type: 'button', role: 'menuitem', 'data-menu': key,
      onclick: () => { closeMarkMenu(); open(); },
    }, T(text))),
  );
  menu.classList.remove('hidden');
  const box = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(4, Math.min(x, window.innerWidth - box.width - 4))}px`;
  menu.style.top = `${Math.max(4, Math.min(y, window.innerHeight - box.height - 4))}px`;
}

async function bindMarks() {
  cull.grid.view.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    if (e.target.closest('.cell')) openMarkMenu(e.clientX, e.clientY);
  });
  $('viewer-stage').addEventListener('contextmenu', (e) => {
    e.preventDefault();
    openMarkMenu(e.clientX, e.clientY);
  });
  document.addEventListener('pointerdown', (e) => {
    if (markMenuOpen() && !e.target.closest('#mark-menu')) closeMarkMenu();
  }, true);
  $('mark-dng-allow').addEventListener('click', () => answerDng('allow'));
  $('mark-dng-deny').addEventListener('click', () => answerDng('deny'));
  $('mark-dng-cancel').addEventListener('click', () => answerDng(null));
  $('mark-dng').addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    e.stopPropagation();
    answerDng(null);
  });
  await api.on('mark-status', onMarkStatus);
}
