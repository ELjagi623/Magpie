// 按拍摄时间分组的界面（第二轮 P3）。分组状态只在后端：这里发操作、拿回视图再显示。
// 依赖 app.js 里的 $ / el / bytes / debounce / notify / selectedCard / state。
'use strict';

const grouping = {
  sig: null,        // 哪张卡的哪次插卡、哪批文件
  cardKey: null,
  status: 'none',   // none / running / ready / failed / cancelled
  error: null,
  done: 0,
  total: 0,
  view: null,
  seq: 0,
  appendFor: {},    // 分组 id → 用户同意追加的目标路径（路径变了要重新同意）
  merge: new Set(), // 勾选待合并的分组
  picked: new Set(), // 「单独处理」区勾选的拍摄组
  open: new Set(),  // 展开了照片清单的分组
  shots: {},        // 分组 id → 照片清单
  queue: Promise.resolve(), // 操作按顺序执行
};

const TZ_CHOICES = ['-12:00', '-11:00', '-10:00', '-09:30', '-09:00', '-08:00', '-07:00', '-06:00', '-05:00',
  '-04:00', '-03:30', '-03:00', '-02:00', '-01:00', '+00:00', '+01:00', '+02:00', '+03:00', '+03:30', '+04:00',
  '+04:30', '+05:00', '+05:30', '+05:45', '+06:00', '+06:30', '+07:00', '+08:00', '+08:45', '+09:00', '+09:30',
  '+10:00', '+10:30', '+11:00', '+12:00', '+12:45', '+13:00', '+14:00'];

function multiMode() {
  return state.mode === 'multi';
}

function currentPolicy() {
  const unknown = state.scan.preview ? state.scan.preview.unknown.count : 0;
  return unknown > 0 ? state.unknownChoice : 'copy';
}

/** 间隔分钟数的文字。 */
function spanText(minutes) {
  const abs = Math.abs(minutes);
  const days = Math.floor(abs / 1440);
  const hours = Math.floor((abs % 1440) / 60);
  const rest = abs % 60;
  const parts = [];
  if (days) parts.push(T('time.days', { count: days }));
  if (hours) parts.push(T('time.hours', { count: hours }));
  if (rest || !parts.length) parts.push(T('time.minutes', { count: rest }));
  return parts.join(' ');
}

// ---------- 取数据 ----------

/** 选中的卡变了或它的内容变了：开始（或沿用）分析。 */
function syncAnalysis() {
  const c = selectedCard();
  const sig = c && c.file_count != null ? `${c.key}|${c.card_session_id}|${c.file_count}|${c.files_bytes}` : null;
  if (sig === grouping.sig) return;
  const sameCard = !!(sig && grouping.sig && grouping.sig.split('|').slice(0, 2).join('|') === sig.split('|').slice(0, 2).join('|'));
  // 从一张卡换到另一张（或拔掉了）才恢复自动日期；第一次插卡不覆盖用户先填好的日期。
  const switched = !!grouping.cardKey && (!c || grouping.cardKey !== c.key || !sameCard);
  Object.assign(grouping, { sig, cardKey: c ? c.key : null, status: 'none', error: null, view: null, shots: {} });
  grouping.seq++;
  grouping.merge.clear();
  grouping.picked.clear();
  grouping.open.clear();
  grouping.appendFor = {};
  if (!sameCard) resetStructure();
  if (switched) resetAutoDate();
  renderGrouping();
  // 同一次插卡里文件变了（例如清过卡）要重新分析。
  if (sig) startAnalysis(sameCard);
}

async function startAnalysis(force) {
  const key = grouping.cardKey;
  if (!key) return;
  grouping.status = 'running';
  grouping.done = 0;
  grouping.total = 0;
  grouping.view = null;
  grouping.shots = {};
  renderGrouping();
  try {
    await api.analyzeCard(key, force);
  } catch (e) {
    if (grouping.cardKey !== key) return;
    grouping.status = 'failed';
    grouping.error = String(e);
    renderGrouping();
    return;
  }
  await loadGrouping();
}

async function loadGrouping() {
  const key = grouping.cardKey;
  if (!key) return;
  const seq = ++grouping.seq;
  let dto;
  try {
    dto = await api.getGrouping(key, currentPolicy(), scopeRequest());
  } catch (e) {
    dto = { status: 'failed', error: String(e), done: 0, total: 0, view: null };
  }
  if (seq !== grouping.seq || key !== grouping.cardKey) return;
  applyGrouping(dto);
  renderGrouping();
  renderScope(); // 拍摄日期列表来自分组视图
  updateStartButton();
  syncScopeView();
}

function applyGrouping(dto) {
  grouping.status = dto.status;
  grouping.error = dto.error;
  if (dto.status !== 'running' || dto.total > grouping.total) {
    grouping.done = dto.done;
    grouping.total = dto.total;
  }
  grouping.view = dto.view;
  if (dto.view) {
    const ids = new Set(dto.view.groups.map((g) => g.id));
    for (const set of [grouping.merge, grouping.open]) for (const id of [...set]) if (!ids.has(id)) set.delete(id);
    applyAutoDate();
    dropStaleDates(dto.view);
  }
  // 打字改名只局部刷新、不整体重画，重试按钮在这里跟着分组版本走。
  updateRetryButton();
}

/** 发一个分组操作。`rebuild` 为 false 时只更新派生内容（输入框里正在打字）。 */
function groupingOp(op, rebuild = true) {
  const key = grouping.cardKey;
  const run = async () => {
    if (key !== grouping.cardKey) return;
    const seq = ++grouping.seq;
    try {
      const dto = await api.groupingOp(key, op, currentPolicy(), scopeRequest());
      if (seq !== grouping.seq || key !== grouping.cardKey) return;
      grouping.shots = {};
      applyGrouping(dto);
    } catch (e) {
      notify(String(e), 'error');
    }
    if (rebuild) renderGrouping();
    else updateGroupingDerived();
  };
  grouping.queue = grouping.queue.then(run, run);
  return grouping.queue;
}

// ---------- 单文件夹模式的默认日期 ----------

function resetAutoDate() {
  state.dateTouched = false;
  if (state.today) $('date').value = state.today;
  invalidatePreview();
}

/** 选中的日期里真的读到了拍摄时间的，文件多的在前。日期列表不受「拷不拷」影响，一个要拷的都没有时也有。 */
function captureDays(view) {
  const timed = (d) => d.files - d.by_modified;
  return view.days.filter((d) => dayPicked(d.date) && timed(d) > 0).sort((a, b) => timed(b) - timed(a));
}

/**
 * 主要拍摄日（只看要拷的文件）；一个要拷的都没有时按选中的拍摄日期。
 * 选中的日期里全是读不到拍摄时间的文件时，用文件最多的那一天。
 */
function defaultDay(view) {
  if (view.main_day) return view.main_day;
  const timed = captureDays(view);
  if (timed.length) return timed[0].date;
  if (!scope.dates) return null;
  const picked = view.days.filter((d) => dayPicked(d.date)).sort((a, b) => b.files - a.files);
  return picked.length ? picked[0].date : null;
}

function applyAutoDate() {
  const view = grouping.view;
  const day = view && defaultDay(view);
  if (!state.dateTouched && !(state.running && jobVisible()) && day && $('date').value !== day) {
    $('date').value = day;
    invalidatePreview();
  }
}

function renderDateNote() {
  const note = $('date-note');
  const view = grouping.view;
  let text = '';
  if (grouping.status === 'running') text = T('date.reading');
  else if (view && scope.dates && !scope.dates.length) text = ''; // 还没选日期，开始按钮旁有说明
  else if (view && (view.main_day || captureDays(view).length)) {
    const count = view.main_day ? view.day_count : captureDays(view).length;
    const parts = [];
    if (!state.dateTouched) parts.push(T('date.from_capture'));
    if (count > 1) parts.push(T('date.multi_day', { count }));
    text = parts.join(' ');
  } else if (view || grouping.status === 'failed' || grouping.status === 'cancelled') text = T('date.no_capture');
  note.textContent = text;
  note.title = text; // 底部操作区里只占一行，完整文字在提示里
  note.classList.toggle('hidden', !text);
}

// ---------- 开始按钮 ----------

/** 多文件夹模式下不能开始的原因（见 start-guide.js）；可以开始返回 null。 */
function groupingBlocker() {
  if (grouping.status === 'running') return blocked('grouping_reading', T('group.status.running_short'));
  const view = grouping.view;
  if (!view) {
    const text = grouping.error || T(grouping.status === 'cancelled' ? 'group.status.cancelled' : 'group.status.not_ready');
    return blocked('grouping_unavailable', text, 'warn', [
      guideAction('start.action.reread', () => startAnalysis(true), {}, true),
      guideAction('start.action.single', () => setMode('single')),
    ]);
  }
  if (view.problems.length) return problemBlocker(view, view.problems[0]);
  const waiting = view.groups.find((g) => !g.skip && g.exists && grouping.appendFor[g.id] !== g.path);
  if (!waiting) return null;
  return blocked('group_exists', T('group.exists.blocker', { folder: waiting.folder_name }), 'warn', [
    guideAction('start.action.append', () => {
      grouping.appendFor[waiting.id] = waiting.path;
      updateGroupingDerived();
    }, {}, true),
    guideAction('start.action.rename', () => focusGroup(waiting.id, '.group-name')),
  ]);
}

/** 分组里的问题：带用户到出问题的那一组、那个输入框。 */
function problemBlocker(view, problem) {
  const id = problem.group_id;
  const kind = problem.code.replace('grouping.problem.', '');
  const go = (key, run) => blocked(`group_${kind}`, problem.message, 'todo', [guideAction(key, run)]);
  if (kind === 'unassigned') return go('start.action.unassigned', () => spotlight($('loose-box'), $('loose-all')));
  if (kind === 'name_empty') return go('start.action.project', () => focusGroup(id, '.group-name'));
  if (kind === 'name_invalid') return go('start.action.rename', () => focusGroup(id, '.group-name'));
  if (kind === 'duplicate_folder') return go('start.action.rename', () => focusGroup(id, '.group-name'));
  if (kind === 'date_missing') return go('start.action.date', () => focusGroup(id, '.group-date'));
  if (kind === 'nothing_selected') {
    const first = view.groups[0];
    return go('start.action.groups', () => (first ? focusGroup(first.id, '.group-skip') : spotlight($('loose-box'), $('loose-all'))));
  }
  return go('group.reanalyze', () => startAnalysis(true));
}

function groupedRequest() {
  const view = grouping.view;
  return {
    cardKey: grouping.cardKey,
    project: '',
    date: '',
    append: false,
    unknownPolicy: currentPolicy(),
    // 和分组视图依据的是同一版分类结果。
    scope: startScope(),
    structure: structureRequest(),
    grouped: {
      revision: view.revision,
      append: view.groups.filter((g) => g.exists && grouping.appendFor[g.id] === g.path).map((g) => g.id),
    },
  };
}

/**
 * 「重新拷贝这些文件」：只在分组和上次一模一样时可用；只对上次任务写过的文件夹用追加，
 * 不会不经确认写进别的现有文件夹。分组改过就走「开始拷贝」重新确认。
 */
async function groupedRetry(lastRequest, lastTargets) {
  await loadGrouping();
  const view = grouping.view;
  if (!view || view.revision !== lastRequest.grouped.revision) {
    notify(T('group.retry.changed'), 'error');
    return null;
  }
  return {
    ...lastRequest,
    grouped: {
      revision: view.revision,
      append: view.groups.filter((g) => g.exists && lastTargets.includes(g.path)).map((g) => g.id),
    },
  };
}

// ---------- 重试按钮 ----------

/** 「重新拷贝这些文件」能不能用：分组拷贝时要求还是那张卡、分组和上次一模一样。 */
function retryAllowed() {
  const last = state.lastRequest;
  if (!last || !last.grouped) return true;
  return grouping.cardKey === last.cardKey && !!grouping.view && grouping.view.revision === last.grouped.revision;
}

/** 分组一改动就收起按钮并说明原因（分组改过要用「开始拷贝」重新确认）。 */
function updateRetryButton() {
  const offered = !!state.retryOffered;
  const allowed = retryAllowed();
  $('btn-retry').classList.toggle('hidden', !(offered && allowed));
  // 分组视图正在重新读取时先不下结论。
  $('retry-note').classList.toggle('hidden', !(offered && !allowed && grouping.status !== 'running'));
}

// ---------- 显示 ----------

function renderGrouping() {
  updateRetryButton();
  onGroupingStatus(grouping.status);
  $('grouping-box').classList.toggle('hidden', !multiMode());
  renderDateNote();
  renderStructure();
  updateStartButton();
  renderDockSummary();
  if (!multiMode()) return;
  const { status, view } = grouping;
  const line = $('group-status');
  line.classList.toggle('error', status === 'failed');
  if (!grouping.cardKey) line.textContent = T('group.status.no_card');
  else if (status === 'running') line.textContent = T('group.status.running', { done: grouping.done, total: grouping.total });
  else if (status === 'failed') line.textContent = T('group.status.failed', { error: grouping.error });
  else if (status === 'cancelled') line.textContent = T('group.status.cancelled');
  else if (view) line.textContent = T('group.status.ready', { count: view.groups.length });
  else line.textContent = T('group.status.not_ready');
  $('group-cancel').classList.toggle('hidden', status !== 'running');
  $('group-reanalyze').classList.toggle('hidden', !grouping.cardKey || status === 'running');
  $('group-body').classList.toggle('hidden', !view);
  if (!view) return;
  renderTimezone(view);
  renderCameras(view);
  $('group-list').replaceChildren(...view.groups.map((g, i) => groupCard(view, g, i)));
  renderLooseShots(view);
  updateGroupingDerived();
}

function renderTimezone(view) {
  const select = $('tz-select');
  const setting = view.timezone.setting || '';
  const system = setting ? T('group.tz.system_plain') : T('group.tz.system', { offset: view.timezone.offset });
  const choices = TZ_CHOICES.includes(setting) || !setting ? TZ_CHOICES : [...TZ_CHOICES, setting];
  select.replaceChildren(el('option', { value: '' }, system),
    ...choices.map((o) => el('option', { value: o }, `UTC${o}`)));
  select.value = setting;
  $('tz-note').textContent = T('group.tz.note', { offset: view.timezone.offset });
}

function renderCameras(view) {
  $('camera-list').replaceChildren(...view.cameras.map((c) => {
    const notes = [];
    if (c.with_offset) notes.push(T('group.camera.with_offset', { count: c.with_offset }));
    if (c.without_offset) notes.push(T('group.camera.without_offset', { count: c.without_offset }));
    if (c.without_time) notes.push(T('group.camera.without_time', { count: c.without_time }));
    const input = el('input', { type: 'number', step: '1', class: 'camera-offset', value: String(c.offset_minutes), 'aria-label': T('group.camera.offset_label') });
    const apply = el('button', { type: 'button', class: 'btn small camera-apply', onclick: () => applyCameraOffset(c.key, input.value) }, T('group.camera.apply'));
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter') applyCameraOffset(c.key, input.value); });
    const shifted = c.offset_minutes
      ? T(c.offset_minutes > 0 ? 'group.camera.later' : 'group.camera.earlier', { span: spanText(c.offset_minutes) })
      : '';
    return el('li', { class: 'camera-row', 'data-camera': c.key },
      el('div', { class: 'camera-main' },
        el('b', {}, c.label || T('group.camera.unknown')),
        el('span', { class: 'camera-range num' }, c.first ? `${c.first} ~ ${c.last}` : T('group.camera.no_range')),
        el('span', { class: 'reason' }, `${T('group.files', { count: c.files })} · ${notes.join(' · ')}`)),
      el('div', { class: 'camera-fix' },
        el('span', {}, T('group.camera.offset_label')), input, apply,
        el('span', { class: 'reason' }, [shifted, c.remembered ? '' : T('group.camera.not_remembered')].filter(Boolean).join(' · '))));
  }));
}

async function applyCameraOffset(camera, value) {
  const minutes = Number(value || 0);
  if (!Number.isInteger(minutes)) {
    notify(T('group.camera.bad_number'), 'error');
    return;
  }
  try {
    await api.setCameraOffset(grouping.cardKey, camera, minutes);
  } catch (e) {
    notify(String(e), 'error');
  }
  grouping.shots = {};
  await loadGrouping();
}

function thumbNode(t) {
  const box = el('figure', { class: `thumb ${t.kind}`, title: `${t.name}${t.time ? `  ${t.time}` : ''}` });
  if (t.data) box.append(el('img', { src: t.data, alt: t.name, class: `o${t.orientation}` }));
  else box.append(el('span', { class: 'thumb-empty' }, T(t.kind === 'video' ? 'group.thumb.video' : 'group.thumb.none')));
  if (t.data && t.kind === 'video') box.append(el('span', { class: 'thumb-badge' }, T('group.thumb.video')));
  box.append(el('figcaption', {}, t.time ? t.time.slice(11) : t.name));
  return box;
}

function thumbStrip(list, cls = '') {
  return el('div', { class: `thumbs ${cls}` }, ...list.map(thumbNode));
}

function groupCard(view, g, index) {
  const number = index + 1;
  const select = el('input', { type: 'checkbox', class: 'group-pick', 'aria-label': T('group.pick', { number }) });
  select.checked = grouping.merge.has(g.id);
  select.addEventListener('change', () => {
    if (select.checked) grouping.merge.add(g.id);
    else grouping.merge.delete(g.id);
    updateGroupingDerived();
  });

  const name = el('input', { type: 'text', class: 'group-name', placeholder: T('group.name.placeholder'), autocomplete: 'off', spellcheck: 'false', 'aria-label': T('group.name.label') });
  name.value = g.name;
  const sendName = () => {
    if (name.dataset.sent === name.value) return;
    name.dataset.sent = name.value;
    groupingOp({ op: 'rename', group: g.id, name: name.value }, false);
  };
  name.dataset.sent = g.name;
  name.addEventListener('input', debounce(sendName, 250));
  name.addEventListener('change', sendName);
  name.flush = sendName;

  const date = el('input', { type: 'date', class: 'group-date', 'aria-label': T('group.date.label') });
  date.value = g.date || '';
  date.addEventListener('change', () => groupingOp({ op: 'set_date', group: g.id, date: date.value || null }));

  const skip = el('input', { type: 'checkbox', class: 'group-skip' });
  skip.checked = g.skip;
  skip.addEventListener('change', () => groupingOp({ op: 'set_skip', group: g.id, skip: skip.checked }));

  const card = el('div', { class: `group-card${g.skip ? ' skipped' : ''}`, 'data-group': g.id });
  card.append(
    el('div', { class: 'group-head' }, select, el('b', {}, T('group.title', { number })), date, name,
      el('label', { class: 'check' }, skip, T('group.skip'))),
    el('p', { class: 'group-meta num' }, [
      g.start ? `${g.start} ~ ${g.end}` : T('group.camera.no_range'),
      g.cameras.map((c) => c || T('group.camera.unknown')).join(', '),
      T('group.files', { count: g.files }), T('group.shots', { count: g.shots }), bytes(g.bytes),
    ].join(' · ')),
    el('p', { class: 'group-path mono' }),
    el('label', { class: 'check group-exists hidden' }, appendBox(g.id), el('span', {})),
    el('p', { class: 'group-problem error-text hidden' }));

  if (g.near_previous_minutes != null && index > 0) {
    const previous = view.groups[index - 1].id;
    card.append(el('p', { class: 'group-hint' }, T('group.near_previous', { span: spanText(g.near_previous_minutes) }), ' ',
      el('button', { type: 'button', class: 'btn small merge-previous', onclick: () => groupingOp({ op: 'merge', groups: [previous, g.id] }) }, T('group.merge_previous'))));
  }

  const shownFirst = new Set(g.first_thumbs.map((t) => t.shot_id));
  const lastOnly = g.last_thumbs.filter((t) => !shownFirst.has(t.shot_id));
  const edge = el('div', { class: 'edge-thumbs' }, thumbStrip(g.first_thumbs, 'first'));
  if (lastOnly.length) edge.append(el('span', { class: 'ellipsis-mark', 'aria-hidden': 'true' }, '…'), thumbStrip(lastOnly, 'last'));
  card.append(edge);

  for (const gap of g.gaps) {
    card.append(el('div', { class: 'gap-box' },
      el('p', { class: 'group-hint' }, T('group.gap', { span: spanText(gap.minutes), time: gap.after.length ? gap.after[0].time : '' }), ' ',
        el('button', { type: 'button', class: 'btn small gap-split', onclick: () => groupingOp({ op: 'split', group: g.id, shot: gap.shot_id }) }, T('group.split_here'))),
      el('div', { class: 'edge-thumbs' }, thumbStrip(gap.before, 'before'),
        el('span', { class: 'gap-mark', 'aria-hidden': 'true' }), thumbStrip(gap.after, 'after'))));
  }

  const list = el('details', { class: 'group-photos' }, el('summary', {}, T('group.all_photos')));
  const body = el('div', { class: 'group-photos-body' });
  list.append(body);
  list.open = grouping.open.has(g.id);
  list.addEventListener('toggle', () => {
    if (list.open) {
      grouping.open.add(g.id);
      fillShotList(view, g, body);
    } else grouping.open.delete(g.id);
  });
  if (list.open) fillShotList(view, g, body);
  card.append(list);
  return card;
}

function appendBox(id) {
  const box = el('input', { type: 'checkbox', class: 'group-append' });
  box.addEventListener('change', () => {
    const g = grouping.view && grouping.view.groups.find((x) => x.id === id);
    if (g && box.checked) grouping.appendFor[id] = g.path;
    else delete grouping.appendFor[id];
    updateStartButton();
  });
  return box;
}

/** 「把选中的移到」下拉框的选项。 */
function targetOptions(view, { except, unassigned }) {
  const options = view.groups.map((g, i) => (g.id === except ? null
    : el('option', { value: `group:${g.id}` }, `${T('group.title', { number: i + 1 })} · ${g.date || ''} ${g.name}`)));
  options.push(el('option', { value: 'new_group' }, T('group.move.new_group')), el('option', { value: 'skip' }, T('group.move.skip')));
  if (unassigned) options.push(el('option', { value: 'unassigned' }, T('group.move.unassigned')));
  return options.filter(Boolean);
}

function moveShots(shots, value) {
  const [to, id] = value.split(':');
  return groupingOp({ op: 'move', shots, to, group: id ? Number(id) : null });
}

async function fillShotList(view, g, body) {
  let shots = grouping.shots[g.id];
  if (!shots) {
    body.textContent = T('scan.checking');
    try {
      shots = await api.getGroupShots(grouping.cardKey, g.id, scopeRequest());
    } catch (e) {
      body.textContent = String(e);
      return;
    }
    grouping.shots[g.id] = shots;
  }
  const picked = new Set();
  const target = el('select', { class: 'move-target' }, ...targetOptions(view, { except: g.id, unassigned: false }));
  const move = el('button', {
    type: 'button', class: 'btn small', onclick: () => {
      if (!picked.size) notify(T('group.move.nothing'), 'error');
      else moveShots([...picked], target.value);
    },
  }, T('group.move.apply'));
  const ul = el('ul', { class: 'shot-list' }, ...shots.map((s, i) => {
    const box = el('input', { type: 'checkbox' });
    box.addEventListener('change', () => (box.checked ? picked.add(s.shot_id) : picked.delete(s.shot_id)));
    return el('li', { 'data-shot': s.shot_id },
      el('label', { class: 'check' }, box, el('span', { class: 'num' }, s.time || T('group.camera.no_range')), el('span', { class: 'mono' }, s.names.join('  '))),
      i === 0 ? null : el('button', { type: 'button', class: 'btn small shot-split', onclick: () => groupingOp({ op: 'split', group: g.id, shot: s.shot_id }) }, T('group.split_here')));
  }));
  body.replaceChildren(el('div', { class: 'move-bar' }, el('span', {}, T('group.move.label')), target, move), ul);
}

/** 时间未知和单独设为不拷的拍摄组：勾选后指定去处。 */
function renderLooseShots(view) {
  const loose = [...view.unknown_time, ...view.skipped_shots];
  const box = $('loose-box');
  box.classList.toggle('hidden', loose.length === 0);
  const known = new Set(loose.map((s) => s.shot_id));
  for (const id of [...grouping.picked]) if (!known.has(id)) grouping.picked.delete(id);
  const unassigned = view.unknown_time.filter((s) => s.slot === 'unassigned').length;
  $('loose-title').textContent = T('group.unknown.title', { count: view.unknown_time.length, unassigned, skipped: view.skipped_shots.length });
  const number = (id) => view.groups.findIndex((g) => g.id === id) + 1;
  const where = (s) => {
    if (s.slot === 'unassigned') return T('group.unknown.unassigned');
    if (s.slot === 'skip') return T('group.move.skip');
    return `→ ${T('group.title', { number: number(s.group_id) })}`;
  };
  $('loose-list').replaceChildren(...loose.map((s) => {
    const check = el('input', { type: 'checkbox' });
    check.checked = grouping.picked.has(s.shot_id);
    check.addEventListener('change', () => (check.checked ? grouping.picked.add(s.shot_id) : grouping.picked.delete(s.shot_id)));
    return el('li', { 'data-shot': s.shot_id, class: s.slot },
      el('label', { class: 'check' }, check, el('span', { class: 'mono' }, `${s.dir}/${s.names.join('  ')}`),
        el('span', { class: 'reason' }, s.reason || s.time || ''), el('b', { class: 'loose-where' }, where(s))));
  }));
  const target = $('loose-target');
  const before = target.value;
  target.replaceChildren(...targetOptions(view, { except: null, unassigned: true }));
  if ([...target.options].some((o) => o.value === before)) target.value = before;
}

/** 只更新随名称、勾选变化的内容，不重建输入框。 */
function updateGroupingDerived() {
  const view = grouping.view;
  updateStartButton();
  renderDockSummary();
  if (!view || !multiMode()) return;
  const t = view.totals;
  $('group-totals').textContent = T('group.totals', {
    total: t.card_files, copy: t.copy_files, size: bytes(t.copy_bytes),
    skipped: t.skipped_files + t.ignored_files, unassigned: t.unassigned_files,
  }) + (t.out_of_scope_files ? T('group.totals.out_of_scope', { count: t.out_of_scope_files, size: bytes(t.out_of_scope_bytes) }) : '');
  for (const g of view.groups) {
    const card = $('group-list').querySelector(`[data-group="${g.id}"]`);
    if (!card) continue;
    const path = card.querySelector('.group-path');
    if (g.skip) path.textContent = T('group.path.skipped');
    else path.textContent = g.path || T(state.defaultRoot ? 'group.path.need_name' : 'group.path.need_root');
    const exists = card.querySelector('.group-exists');
    exists.classList.toggle('hidden', !g.exists);
    exists.querySelector('input').checked = g.exists && grouping.appendFor[g.id] === g.path;
    exists.querySelector('span').textContent = T('group.exists.append');
    const problem = card.querySelector('.group-problem');
    problem.classList.toggle('hidden', !g.problem);
    problem.textContent = g.problem || '';
  }
  $('group-merge').disabled = grouping.merge.size < 2;
}

/** 多文件夹模式下底部操作区的汇总行（界面 v2）：几个文件夹、多少文件、多大。 */
function renderDockSummary() {
  const view = grouping.view;
  const box = $('dock-summary');
  const show = multiMode() && !!view;
  box.classList.toggle('hidden', !show);
  if (!show) return;
  const folders = view.groups.filter((g) => !g.skip).length;
  box.textContent = T('dock.multi_summary', { groups: folders, files: view.totals.copy_files, size: bytes(view.totals.copy_bytes) });
  box.title = box.textContent;
}

/** 点「开始」时，把还在输入框里没发出去的名称发掉并等它生效。 */
function flushGrouping() {
  if (multiMode()) for (const input of document.querySelectorAll('.group-name')) input.flush();
  return grouping.queue;
}

function setMode(mode) {
  state.mode = mode;
  for (const r of document.querySelectorAll('input[name=copy-mode]')) r.checked = r.value === mode;
  $('single-fields').classList.toggle('hidden', mode === 'multi');
  if (mode === 'multi') $('exists-box').classList.add('hidden');
  else invalidatePreview();
  renderGrouping();
}

function bindGrouping() {
  for (const r of document.querySelectorAll('input[name=copy-mode]')) {
    r.addEventListener('change', () => { if (r.checked) setMode(r.value); });
  }
  $('group-cancel').addEventListener('click', () => api.cancelAnalysis(grouping.cardKey).catch((e) => notify(String(e), 'error')));
  $('group-reanalyze').addEventListener('click', () => startAnalysis(true));
  $('tz-select').addEventListener('change', async () => {
    try {
      await api.setDisplayTz($('tz-select').value || null);
    } catch (e) {
      notify(String(e), 'error');
    }
    grouping.shots = {};
    await loadGrouping();
  });
  $('group-merge').addEventListener('click', () => {
    const groups = [...grouping.merge];
    grouping.merge.clear();
    groupingOp({ op: 'merge', groups });
  });
  $('group-reset').addEventListener('click', () => { grouping.merge.clear(); groupingOp({ op: 'reset' }); });
  $('loose-all').addEventListener('click', () => {
    const view = grouping.view;
    if (!view) return;
    for (const s of view.unknown_time) if (s.slot === 'unassigned') grouping.picked.add(s.shot_id);
    renderLooseShots(view);
  });
  $('loose-apply').addEventListener('click', () => {
    if (!grouping.picked.size) {
      notify(T('group.move.nothing'), 'error');
      return;
    }
    const shots = [...grouping.picked];
    grouping.picked.clear();
    moveShots(shots, $('loose-target').value);
  });
  api.on('analysis-progress', (p) => {
    if (p.card_key !== grouping.cardKey || grouping.status !== 'running') return;
    grouping.done = p.done;
    grouping.total = p.total;
    if (multiMode()) $('group-status').textContent = T('group.status.running', { done: p.done, total: p.total });
  });
  api.on('analysis-finished', (p) => { if (p.card_key === grouping.cardKey) loadGrouping(); });
}
