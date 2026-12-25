// 选片内容区的周边（第二轮 P8）：查看方式、排序、筛选面板和提示条、拍摄信息面板、大图视图。
// 状态在 cull.js 的 `cull` 里；排序和筛选的规则在 sort.js、filter.js；全屏预览在 viewer.js。
'use strict';

// ---------- 当前应该显示哪些、按什么顺序 ----------

/** 按现在的排序和筛选得出的有序列表。网格、缩略图条、全屏翻页都用它（R12.3）。 */
function visibleEntries() {
  const sorted = CullSort.sort(shownEntries(), cull.sort, cull.sortDesc);
  // 失焦复核时最糊的在前（第二轮 P11）。
  return focusOrder(CullFilter.apply(sorted, cull.filter));
}

/** 重新排序、筛选并交给列表。用户改了条件时让焦点文件留在眼前。 */
function applyOrder({ byUser = false } = {}) {
  clearTimeout(cull.reorderTimer);
  cull.reorderTimer = null;
  const items = visibleEntries();
  const same = items.length === cull.grid.items.length && items.every((it, i) => it.path === cull.grid.items[i].path);
  if (same) cull.grid.updateItems(items);
  else cull.grid.setItems(items);
  if (byUser) {
    const at = cull.grid.focus === null ? undefined : cull.grid.indexOf.get(cull.grid.focus);
    if (at !== undefined) {
      cull.grid.scrollTo(at);
    } else {
      cull.grid.view.scrollTop = 0;
      cull.grid.view.scrollLeft = 0;
      cull.grid.render();
    }
  }
  refreshGrid(false);
  viewerOnListing();
}

/** 后台一批批补来拍摄信息和标记时，合并起来重排。 */
function scheduleReorder() {
  if (cull.reorderTimer) return;
  cull.reorderTimer = setTimeout(() => {
    cull.reorderTimer = null;
    applyOrder();
  }, 60);
}

// ---------- 工具栏 ----------

function renderToolbar() {
  for (const button of document.querySelectorAll('#cull-views .view-btn')) {
    button.setAttribute('aria-pressed', String(button.dataset.view === cull.view));
  }
  $('cull-sort').value = cull.sort;
  const direction = $('cull-sort-dir');
  // 只显示图标（界面 v2），文字在无障碍名称和提示里。
  const label = T(cull.sortDesc ? 'cull.sort.desc' : 'cull.sort.asc');
  direction.setAttribute('aria-label', label);
  direction.title = label;
  if (direction.dataset.desc !== String(cull.sortDesc)) {
    direction.querySelector('.sort-icon').replaceChildren(icon(cull.sortDesc ? 'sort-desc' : 'sort-asc'));
  }
  direction.dataset.desc = String(cull.sortDesc);
  $('cull-size').classList.toggle('hidden', cull.view !== 'grid');
  $('cull-filter-toggle').setAttribute('aria-pressed', String(cull.filterPanel));
  $('cull-info-toggle').setAttribute('aria-pressed', String(cull.infoPanel));
  renderListHead();
}

/** 排序下拉的选项文字（启动和换语言时）。 */
function renderSortOptions() {
  const select = $('cull-sort');
  select.replaceChildren(...CullSort.KEYS.map((key) => el('option', { value: key }, T(`cull.sort.${key}`))));
  select.value = cull.sort;
}

function renderListHead() {
  const head = $('cull-list-head');
  head.classList.toggle('hidden', cull.view !== 'list');
  if (cull.view !== 'list') return;
  const cells = [el('span', { class: 'col-thumb' })];
  for (const [name, key, sort] of LIST_COLUMNS) {
    const active = sort !== null && sort === cull.sort;
    const mark = active ? (cull.sortDesc ? ' ↓' : ' ↑') : '';
    const cell = sort
      ? el('button', { class: `${name}${active ? ' active' : ''}`, type: 'button', 'data-sort': sort, onclick: () => setSort(sort, active ? !cull.sortDesc : false) }, T(key) + mark)
      : el('span', { class: name }, T(key));
    cells.push(cell);
  }
  $('cull-list-row').replaceChildren(...cells);
}

const VIEWS = ['grid', 'list', 'loupe'];

function showView(name) {
  cull.view = VIEWS.includes(name) ? name : 'grid';
  $('cull-center').dataset.view = cull.view;
  $('cull-loupe').classList.toggle('hidden', cull.view !== 'loupe');
  cull.grid.setLayout(cull.view === 'loupe' ? 'strip' : cull.view);
  $('cull-list-row').style.transform = '';
  renderToolbar();
  if (cull.view === 'loupe') {
    if (cull.grid.focus === null && cull.grid.items.length) cull.grid.choose(cull.grid.items[0].path);
    renderLoupe(true);
  } else {
    releaseLoupe();
  }
}

function setView(name) {
  showView(name);
  cull.grid.view.focus({ preventScroll: true });
  saveCullState();
}

function setSort(key, descending) {
  cull.sort = CullSort.KEYS.includes(key) ? key : 'capture';
  cull.sortDesc = descending;
  renderToolbar();
  applyOrder({ byUser: true });
  saveCullState();
}

function setPanel(which, open) {
  cull[which] = open;
  renderPanels();
  saveCullState();
}

function renderPanels() {
  $('cull-panels').classList.toggle('hidden', !cull.filterPanel && !cull.infoPanel && !cull.focusPanel);
  $('cull-filter-panel').classList.toggle('hidden', !cull.filterPanel);
  $('cull-info-panel').classList.toggle('hidden', !cull.infoPanel);
  $('cull-focus-panel').classList.toggle('hidden', !cull.focusPanel);
  renderToolbar();
  renderFacets();
  renderInfoPanel();
  renderFocusPanel();
}

// ---------- 筛选 ----------

function toggleFilter(category, value) {
  CullFilter.toggle(cull.filter, category, value);
  applyOrder({ byUser: true });
  renderFacets();
}

function clearFilter() {
  cull.filter = CullFilter.empty();
  focusUi.review = false;
  applyOrder({ byUser: true });
  renderFacets();
  cull.grid.view.focus({ preventScroll: true });
}

function facetName(category, value) {
  if (value === CullFilter.UNKNOWN) return T('cull.filter.unknown');
  switch (category) {
    case 'type': return T(`cull.filter.type.${value}`);
    case 'stars': return value === '0' ? T('cull.filter.stars_none') : T('cull.filter.stars', { n: value });
    case 'minStars': return T('cull.filter.min', { n: value });
    case 'label':
      if (value === 'none') return T('cull.filter.no_label');
      return value.startsWith('text:') ? value.slice(5) : T(`cull.label.${value}`);
    case 'reject': return T(`cull.filter.reject.${value}`);
    case 'focus': return T(`focus.filter.${value}`);
    case 'keep': return T(`focus.filter.keep.${value}`);
    case 'shape': return T(`cull.filter.shape.${value}`);
    case 'aperture': return `f/${value}`;
    case 'focal': return `${value} mm`;
    default: return value;
  }
}

/** 提示条：筛选生效时一直显示在顶部（R11.6）。 */
function renderFilterBanner() {
  const active = CullFilter.isActive(cull.filter) && cull.generation != null;
  $('cull-filter-banner').classList.toggle('hidden', !active);
  if (!active) return;
  const visible = cull.grid.items.length;
  const text = T('cull.filter.banner', { visible, hidden: cull.entries.size - visible });
  $('cull-filter-text').textContent = focusReviewing() ? `${T('focus.review_banner')} ${text}` : text;
}

/** 数量要看全部文件，合并着重画。 */
function scheduleFacets() {
  if (!cull.filterPanel || cull.facetTimer) return;
  cull.facetTimer = setTimeout(() => {
    cull.facetTimer = null;
    renderFacets();
  }, 200);
}

function renderFacets() {
  if (!cull.filterPanel) return;
  const box = $('cull-facets');
  const { options } = CullFilter.facets(shownEntries(), cull.filter);
  const item = (category, { value, count }) => {
    const checked = category === 'minStars' ? cull.filter.minStars === Number(value) : cull.filter[category].has(value);
    const input = el('input', { type: 'checkbox', 'data-category': category, 'data-value': value, onchange: () => toggleFilter(category, value) });
    input.checked = checked;
    const swatch = category === 'label' && value !== 'none'
      ? el('span', { class: 'swatch', 'data-color': value.startsWith('text:') ? 'other' : value }) : null;
    return el('label', { class: `facet${count || checked ? '' : ' zero'}` }, input, swatch,
      el('span', { class: 'facet-name' }, facetName(category, value)),
      el('span', { class: 'facet-count num' }, String(count)));
  };
  const groups = [];
  for (const category of CullFilter.CATEGORIES) {
    const list = options[category].map((o) => item(category, o));
    if (category === 'stars') list.push(...options.minStars.map((o) => item('minStars', o)));
    if (!list.length) continue;
    groups.push(el('div', { class: 'facet-group', 'data-group': category },
      el('h4', {}, T(`cull.filter.cat.${category}`)), ...list));
  }
  const top = box.scrollTop;
  const focused = document.activeElement?.closest?.('#cull-facets') ? { ...document.activeElement.dataset } : null;
  box.replaceChildren(...groups);
  box.scrollTop = top;
  // 重画后把焦点放回原来的选项上（用键盘操作时）。
  if (focused?.category) {
    [...box.querySelectorAll('input')].find((i) => i.dataset.category === focused.category && i.dataset.value === focused.value)
      ?.focus({ preventScroll: true });
  }
}

// ---------- 拍摄信息 ----------

/** 焦点文件；没有焦点但只选了一个时是它。 */
function currentEntry() {
  const grid = cull.grid;
  const path = grid.focus ?? (grid.selected.size === 1 ? [...grid.selected][0] : null);
  const at = path === null ? undefined : grid.indexOf.get(path);
  return at === undefined ? null : grid.items[at];
}

const withUnit = (value, show) => (value === null || value === undefined || value === '' ? '' : show(value));

/** [字段名, 显示值]。读不到的显示为空。 */
function infoRows(e) {
  return [
    ['name', e.name],
    ['taken', e.taken || ''],
    ['camera', e.camera || ''],
    ['lens', e.lens || ''],
    ['focal', withUnit(e.focal_length, (v) => `${CullFilter.number(v)} mm`)],
    ['aperture', withUnit(e.f_number, (v) => `f/${CullFilter.number(v)}`)],
    ['exposure', withUnit(e.exposure, (v) => `${v} s`)],
    ['iso', withUnit(e.iso, String)],
    ['dims', dimsText(e)],
    ['duration', withUnit(e.duration_ms, (v) => duration(v / 1000))],
    ['size', bytes(e.size)],
    ['rating', ratingText(e)],
    ['label', labelText(e)],
    ['pair', e.pair || ''],
    ['focus', focusInfoText(e)],
  ];
}

function renderInfoPanel() {
  if (!cull.infoPanel) return;
  const entry = currentEntry();
  const list = $('cull-info-list');
  $('cull-info-empty').classList.toggle('hidden', !!entry);
  $('cull-info-empty').textContent = T('cull.info.none');
  if (!entry) {
    list.replaceChildren();
    return;
  }
  const nodes = [];
  for (const [field, value] of infoRows(entry)) {
    if (field === 'duration' && entry.kind !== 'video') continue;
    if (field === 'focus' && !FocusRules.isPhoto(entry)) continue;
    nodes.push(el('dt', {}, T(`cull.info.${field}`)),
      el('dd', { 'data-field': field }, value || (entry.info_ready ? '—' : T('cull.info.reading'))));
  }
  if (entry.problem) nodes.push(el('dt', {}, T('cull.info.problem')), el('dd', { 'data-field': 'problem' }, T(entry.problem)));
  list.replaceChildren(...nodes);
}

/** 信息面板和全屏里的失焦一行（第二轮 P11）。照片以外为空。 */
function focusInfoText(e) {
  if (e.kind !== 'jpeg' && e.kind !== 'raw') return '';
  const parts = [];
  if (e.focus_state === 'soft') parts.push(T('focus.info.soft', { n: e.focus_sharpness ?? 0 }));
  else if (e.focus_state === 'sharp') parts.push(T('focus.info.sharp', { n: e.focus_sharpness ?? 0 }));
  else if (e.focus_state === 'unsure') parts.push(T('focus.info.unsure', { why: e.focus_why || '' }));
  else parts.push(T('focus.info.none'));
  if (e.keep) parts.push(T('focus.info.kept'));
  else if (FocusRules.isKept(e)) parts.push(T('focus.info.kept_by_marks'));
  return parts.join(' · ');
}

// ---------- 大图视图 ----------

function releaseLoupe() {
  cull.loupeShown = '';
  cull.loupeTurn += 1;
  $('loupe-stage').replaceChildren();
  $('loupe-stage').dataset.clear = '';
}

/** 大图视图上半部分：焦点文件。`force` 时即使是同一张也重新装。 */
function renderLoupe(force = false) {
  if (cull.view !== 'loupe' || viewer.open) return;
  const grid = cull.grid;
  const entry = currentEntry() ?? grid.items[0] ?? null;
  const caption = $('loupe-caption');
  caption.textContent = entry
    ? [entry.name, ratingText(entry), labelText(entry), entry.kind === 'video' ? T('cull.loupe.video') : ''].filter(Boolean).join(' · ')
    : '';
  const wanted = entry ? `${entry.id}` : '';
  if (!force && wanted === cull.loupeShown) return; // 只有标记变了时上面的说明已经更新
  releaseLoupe();
  cull.loupeShown = wanted;
  if (!entry) return;
  showPicture($('loupe-stage'), entry, () => cull.loupeShown === wanted && cull.view === 'loupe' && !viewer.open);
  prepareImages(grid.items, grid.indexOf.get(entry.path) ?? 0);
}

function bindCullView() {
  for (const button of document.querySelectorAll('#cull-views .view-btn')) {
    button.addEventListener('click', () => setView(button.dataset.view));
  }
  renderSortOptions();
  $('cull-sort').addEventListener('change', () => setSort($('cull-sort').value, cull.sortDesc));
  $('cull-sort-dir').addEventListener('click', () => setSort(cull.sort, !cull.sortDesc));
  $('cull-filter-toggle').addEventListener('click', () => setPanel('filterPanel', !cull.filterPanel));
  $('cull-info-toggle').addEventListener('click', () => setPanel('infoPanel', !cull.infoPanel));
  $('cull-filter-clear').addEventListener('click', clearFilter);
  $('cull-filter-reset').addEventListener('click', clearFilter);
  $('loupe-stage').addEventListener('dblclick', () => {
    const entry = currentEntry() ?? cull.grid.items[0];
    if (entry) openViewer(entry.path);
  });
}
