// 拷贝范围（第二轮 P5）：只拷新素材 / 全部拷贝，再按拍摄日期收窄。范围在后端执行，这里只负责
// 选择和说明。依赖 app.js 里的 $ / el / state / bytes / selectedCard，start-guide.js 里的 updateStartButton / blocked，grouping.js
// 里的 grouping / loadGrouping，backup.js 里的 backup。
'use strict';

const SCOPE_DEFAULTS = {
  mode: 'new_only', // new_only / all
  suspect: false,   // 疑似的也一起拷
  culled: false,    // 选片里删掉的拷回来
  gone: false,      // 以前拷过、电脑上现在找不到的也拷
  dates: null,      // 选中的拍摄日期（YYYY-MM-DD）；null 为全部
};
const scope = { ...SCOPE_DEFAULTS, card: null }; // card：卡 key|卡会话号；换卡后恢复默认

/** 发给后端的范围参数。`revision` 只有开始拷贝时需要。 */
function scopeRequest(revision = null) {
  return { mode: scope.mode, include_suspect: scope.suspect, include_culled: scope.culled, include_copied_before: scope.gone, dates: scope.dates, revision };
}

/** 开始拷贝用：带上用户看到的那一版分类结果。 */
function startScope() {
  const seen = multiMode() ? grouping.view?.class_revision : backup.dto?.revision;
  return scopeRequest(scope.mode === 'new_only' ? seen ?? null : null);
}

// ---------- 数量 ----------

const scopeDays = () => grouping.view?.days || [];
const dayPicked = (date) => !scope.dates || scope.dates.includes(date);

function sumCategories(list) {
  const by = {};
  for (const c of list) {
    const t = by[c.code] || (by[c.code] = { files: 0, bytes: 0 });
    t.files += c.files;
    t.bytes += c.bytes;
  }
  return by;
}

/** 每一类现在拷不拷。 */
function categoryIncluded(code) {
  if (scope.mode === 'all' || code === 'new') return true;
  if (code === 'suspect_unverified' || code === 'suspect_differs') return scope.suspect;
  if (code === 'culled') return scope.culled;
  return code === 'copied_before' && scope.gone;
}

/** 选中日期里各类的数量；还没有备份对比结果时为 null。 */
function classCounts() {
  const dto = backup.dto;
  if (!dto || dto.status !== 'ready') return null;
  // 日期列表比分类结果先到时，里面还没有各类的数量。
  const picked = scopeDays().filter((d) => dayPicked(d.date));
  if (scope.dates && picked.some((d) => d.files) && !picked.some((d) => d.categories.length)) return null;
  const by = sumCategories(scope.dates ? scopeDays().filter((d) => dayPicked(d.date)).flatMap((d) => d.categories) : dto.categories);
  const files = (code) => by[code]?.files || 0;
  const included = Object.keys(by).filter(categoryIncluded);
  return {
    included: included.reduce((n, code) => n + by[code].files, 0),
    includedBytes: included.reduce((n, code) => n + by[code].bytes, 0),
    suspect: files('suspect_unverified') + files('suspect_differs'),
    unverified: files('suspect_unverified'), differs: files('suspect_differs'),
    culled: files('culled'), gone: files('copied_before'), backed: files('backed_up'), fresh: files('new'),
  };
}

/** 「全部拷贝」时选中日期的合计。 */
function dayTotals() {
  const days = scopeDays().filter((d) => dayPicked(d.date));
  return { files: days.reduce((n, d) => n + d.files, 0), bytes: days.reduce((n, d) => n + d.bytes, 0) };
}

/** 现在的范围会不会排除掉一部分素材。 */
function scopeLimits() {
  if (scope.dates) return true;
  if (scope.mode !== 'new_only') return false;
  const counts = classCounts();
  return !!counts && counts.included < backup.dto.total_files;
}

/** 把默认排除、又不在本次范围里的几类都勾上。 */
function includeExcluded(counts) {
  if (counts.gone) scope.gone = true;
  if (counts.suspect) scope.suspect = true;
  if (counts.culled) scope.culled = true;
  onScopeChanged();
}

function copyEverything() {
  scope.mode = 'all';
  onScopeChanged();
}

function selectAllDates() {
  scope.dates = null;
  onScopeChanged();
}

/** 「只拷新素材」一个要拷的都没有：说清为什么，并给出能直接解决的操作。 */
function nothingBlocker(counts) {
  // 走到这里时下面三类都没勾，否则就有要拷的了。
  const kinds = ['gone', 'suspect', 'culled'].filter((k) => counts[k] > 0);
  const count = kinds.reduce((n, k) => n + counts[k], 0);
  if (count) {
    const text = kinds.length === 1
      ? T(`scope.blocked.${kinds[0]}`, { count })
      : T('scope.blocked.mixed', { list: kinds.map((k) => T(`scope.left.${k}`, { count: counts[k] })).join(T('scope.left.separator')) });
    return blocked(`only_${kinds.length === 1 ? kinds[0] : 'excluded'}`, text, 'warn', [
      guideAction('scope.action.include', () => includeExcluded(counts), { count }, true),
      kinds.length > 1 ? guideAction('scope.action.review', () => spotlight([$('scope-suspect-row'), $('scope-culled-row'), $('scope-gone-box')])) : null,
    ]);
  }
  if (!counts.backed) return blocked('card_empty', T('scope.blocked.empty'), 'todo');
  const newElsewhere = scope.dates && backup.dto.categories.some((c) => c.code === 'new' && c.files > 0);
  return blocked('all_backed', T('scope.blocked.backed', { count: counts.backed }), 'warn', [
    newElsewhere ? guideAction('scope.action.all_dates', selectAllDates) : null,
    guideAction('scope.action.all', copyEverything, {}, true),
  ]);
}

/** 因为范围不能开始的原因（见 start-guide.js）；可以开始返回 null。 */
function scopeBlocker() {
  const stopped = grouping.status === 'failed' || grouping.status === 'cancelled';
  const reread = () => guideAction('start.action.reread', () => startAnalysis(true), {}, true);
  if (scope.dates && !scope.dates.length) {
    return blocked('no_dates', T('scope.no_dates'), 'warn', [
      guideAction('scope.action.pick_dates', () => spotlight($('scope-dates'), $('scope-date-list').querySelector('input'))),
      guideAction('scope.action.all_dates', selectAllDates, {}, true),
    ]);
  }
  if (scope.dates && !grouping.view) {
    return stopped
      ? blocked('dates_unavailable', T('scope.blocked.dates_unavailable'), 'warn', [guideAction('scope.action.all_dates', selectAllDates), reread()])
      : blocked('dates_reading', T('scope.waiting_dates'));
  }
  if (scope.mode !== 'new_only') return null;
  const counts = classCounts();
  if (!counts) {
    const all = guideAction('scope.action.all', copyEverything);
    if (backup.error) {
      return blocked('compare_failed', backup.error, 'warn', [all, guideAction('scope.action.retry', loadBackup, {}, true)]);
    }
    return stopped
      ? blocked('compare_unavailable', T('scope.blocked.compare_unavailable'), 'warn', [all, reread()])
      : blocked('comparing', T('scope.waiting'), 'wait', [all]);
  }
  if (!counts.included) return nothingBlocker(counts);
  // 分组视图要和分类结果是同一版；还没有分组视图时由 groupingBlocker 说明。
  if (multiMode() && grouping.view && grouping.view.class_revision !== backup.dto.revision) return blocked('comparing', T('scope.waiting'));
  return null;
}

// ---------- 显示 ----------

function renderScope() {
  const c = selectedCard();
  const card = c ? `${c.key}|${c.card_session_id}` : null;
  if (card !== scope.card) Object.assign(scope, SCOPE_DEFAULTS, { card });
  $('scope-box').classList.toggle('hidden', !c);
  for (const r of document.querySelectorAll('input[name=scope]')) r.checked = r.value === scope.mode;
  const only = scope.mode === 'new_only';
  const counts = classCounts();
  const summary = $('scope-summary');
  const blocker = c ? scopeBlocker() : null;
  const nothing = !!blocker && blocker.tone !== 'wait';
  let text = '';
  if (blocker) text = blocker.text;
  else if (only) text = counts ? T('scope.will_copy', { count: counts.included, size: bytes(counts.includedBytes) }) : '';
  else if (scope.dates) {
    const t = dayTotals();
    text = `${T('scope.will_copy', { count: t.files, size: bytes(t.bytes) })} ${T('scope.identical_note')}`;
  } else text = T('scope.all_note');
  summary.textContent = text;
  summary.classList.toggle('scope-empty', nothing);

  const suspects = only && counts && counts.suspect > 0;
  $('scope-suspect-row').classList.toggle('hidden', !suspects);
  $('scope-suspect').checked = scope.suspect;
  $('scope-suspect-text').textContent = suspects ? T('scope.include_suspect', { count: counts.suspect }) : '';
  const why = [];
  if (suspects && counts.unverified) why.push(T('scope.suspect_unverified', { count: counts.unverified }));
  if (suspects && counts.differs) why.push(T('scope.suspect_differs', { count: counts.differs }));
  $('scope-suspect-why').replaceChildren(...why.map((w) => el('li', {}, w)));
  $('scope-suspect-why').classList.toggle('hidden', !why.length);

  const culled = only && counts && counts.culled > 0;
  $('scope-culled-row').classList.toggle('hidden', !culled);
  $('scope-culled').checked = scope.culled;
  $('scope-culled-text').textContent = culled ? T('scope.include_culled', { count: counts.culled }) : '';

  // 以前拷过、现在找不到的：没有备份，默认不拷，所以要醒目。
  const gone = only && counts && counts.gone > 0;
  $('scope-gone-box').classList.toggle('hidden', !gone);
  $('scope-gone').checked = scope.gone;
  $('scope-gone-title').textContent = gone ? T('scope.gone_title', { count: counts.gone }) : '';
  $('scope-gone-text').textContent = gone ? T('scope.include_gone', { count: counts.gone }) : '';

  const left = [];
  if (only && counts) {
    if (counts.backed) left.push(T('scope.left.backed', { count: counts.backed }));
    if (counts.suspect && !scope.suspect) left.push(T('scope.left.suspect', { count: counts.suspect }));
    if (counts.culled && !scope.culled) left.push(T('scope.left.culled', { count: counts.culled }));
    if (counts.gone && !scope.gone) left.push(T('scope.left.gone', { count: counts.gone }));
  }
  const total = scopeDays().reduce((n, d) => n + d.files, 0);
  if (scope.dates && total > dayTotals().files) left.push(T('scope.left.dates', { count: total - dayTotals().files }));
  $('scope-left').textContent = left.length ? T('scope.left', { list: left.join(T('scope.left.separator')) }) : '';
  $('scope-left').classList.toggle('hidden', !left.length);
  renderDates();
  if (state.scan.preview) renderScan();
}

// ---------- 拍摄日期 ----------

function weekday(date) {
  const [y, m, d] = date.split('-').map(Number);
  return new Date(y, m - 1, d).toLocaleDateString(I18N.language() === 'zh' ? 'zh-CN' : 'en-US', { weekday: 'short' });
}

/**
 * 日期卡片右上角：选中的写这次拷多少；没选中的不写「拷」，只说里面有多少新素材，供选择时参考。
 * 「全部拷贝」或还没有对比结果时不写。
 */
function dateBadge(d) {
  if (scope.mode !== 'new_only' || !d.categories.length) return null;
  const count = (test) => d.categories.filter((c) => test(c.code)).reduce((n, c) => n + c.files, 0);
  const picked = dayPicked(d.date);
  const n = picked ? count(categoryIncluded) : count((code) => code === 'new');
  if (picked && n === d.files) return null;
  const key = picked ? 'scope.dates.to_copy' : n ? 'scope.dates.new' : 'scope.dates.no_new';
  return el('span', { class: `date-new num${picked && n ? '' : ' none'}` }, T(key, { count: n }));
}

function renderDates() {
  const days = scopeDays();
  const reading = grouping.status === 'running';
  $('scope-dates').classList.toggle('hidden', !days.length && !reading);
  const list = $('scope-date-list');
  // 重画时保住键盘焦点。
  const focused = list.contains(document.activeElement) ? document.activeElement.value : null;
  list.replaceChildren(...days.map((d) => {
    const box = el('input', { type: 'checkbox', value: d.date, onchange: () => toggleDate(d.date) });
    box.checked = dayPicked(d.date);
    return el('li', {}, el('label', { class: 'date-chip' }, box,
      el('span', { class: 'date-day num' }, `${d.date} ${weekday(d.date)}`),
      el('span', { class: 'date-count num' }, T('scope.dates.count', { count: d.files, size: bytes(d.bytes) })),
      dateBadge(d)));
  }));
  if (focused) list.querySelector(`input[value="${focused}"]`)?.focus({ preventScroll: true });
  const has = days.some((d) => d.date === state.today);
  $('dates-today').disabled = !has;
  $('dates-today').title = has ? '' : T('scope.dates.none_today');
  $('dates-latest').disabled = !days.length;
  $('dates-all').disabled = !scope.dates;
  const guessed = days.reduce((n, d) => n + d.by_modified, 0);
  const note = reading && !days.length ? T('scope.waiting_dates') : guessed ? T('scope.dates.by_modified', { count: guessed }) : '';
  $('scope-dates-note').textContent = note;
  $('scope-dates-note').classList.toggle('hidden', !note);
}

/** 选中的日期；全选时记成 null（之后新读到的日期也算在内）。 */
function setDates(dates) {
  const all = scopeDays().map((d) => d.date);
  const picked = all.filter((d) => dates.includes(d));
  scope.dates = picked.length === all.length ? null : picked;
  onScopeChanged();
}

function toggleDate(date) {
  const now = scopeDays().map((d) => d.date).filter(dayPicked);
  setDates(now.includes(date) ? now.filter((d) => d !== date) : [...now, date]);
}

/** 换了时区或校正了相机时间后日期会变：选过的日期不在了就回到全选，并说明。 */
function dropStaleDates(view) {
  if (!scope.dates || scope.dates.every((d) => view.days.some((x) => x.date === d))) return;
  scope.dates = null;
  notify(T('scope.dates.reset'), 'warn');
  loadGrouping();
}

/** 分类结果或范围变了：分组视图要按同一版结果重新取。 */
function syncScopeView() {
  if (!grouping.view || grouping.status !== 'ready') return;
  const want = scope.mode === 'new_only' && backup.dto?.status === 'ready' ? backup.dto.revision : null;
  if ((grouping.view.class_revision ?? null) !== want) {
    grouping.shots = {};
    loadGrouping();
  }
}

function onScopeChanged() {
  renderScope();
  updateStartButton();
  grouping.shots = {};
  if (grouping.view) loadGrouping();
}

function bindScope() {
  for (const r of document.querySelectorAll('input[name=scope]')) {
    r.addEventListener('change', () => { if (r.checked) { scope.mode = r.value; onScopeChanged(); } });
  }
  $('scope-suspect').addEventListener('change', () => { scope.suspect = $('scope-suspect').checked; onScopeChanged(); });
  $('scope-gone').addEventListener('change', () => { scope.gone = $('scope-gone').checked; onScopeChanged(); });
  $('dates-today').addEventListener('click', () => setDates([state.today]));
  $('dates-latest').addEventListener('click', () => setDates(scopeDays().map((d) => d.date).sort().slice(-1)));
  $('dates-all').addEventListener('click', selectAllDates);
  $('scope-culled').addEventListener('change', () => { scope.culled = $('scope-culled').checked; onScopeChanged(); });
}
