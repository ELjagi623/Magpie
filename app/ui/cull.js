// 选片栏目（第二轮 P7）：栏目切换、选片根目录、文件夹树、打开文件夹和状态记忆。
// 文件列表见 grid.js；查看方式、排序、筛选、信息面板见 cull-view.js；全屏见 viewer.js；
// 任务进度见 taskbar.js。
//
// 切换栏目只是显示和隐藏（后台任务不受影响）。文件夹一律用相对选片根目录的路径，空串是根；
// 能不能浏览由后端决定。
'use strict';

const cull = {
  section: 'copy',
  started: false, // 第一次进选片栏目时才读取，不拖慢启动
  ready: false,
  rootSig: null,
  folder: '',
  includeSub: true,
  thumbSize: 168,
  view: 'grid',
  sort: 'capture',
  sortDesc: false,
  filter: CullFilter.empty(), // 筛选条件不记到下次启动；换文件夹时清掉，免得以为照片丢了
  filterPanel: false,
  infoPanel: false,
  focusPanel: false, // 失焦筛查面板（第二轮 P11），不记到下次启动
  reorderTimer: null,
  facetTimer: null,
  loupeShown: '',
  loupeTurn: 0,
  expanded: new Set(),
  nodes: new Map(), // 路径 → { name, hasChildren, children: null | [路径] }
  request: Date.now() * 1000, // 递增的打开请求号（页面重载后仍然比以前的大）
  generation: null,
  entries: new Map(), // path → 条目
  early: [], // 打开命令返回前就到了的事件
  opening: false,
  complete: true,
  info: { orphan: 0, unreadable: [], onCard: false },
  grid: null,
  reloads: 0, // 从头重读的次数：根目录又变了时，上一次没读完的就放弃
  menuOpen: false,
  saveTimer: null,
  message: null, // 中间提示的文案键 { key, params }（错误原文时为空）
};

// ---------- 栏目切换 ----------

function showSection(name) {
  if (name === cull.section) return;
  cull.section = name;
  $('view-copy').classList.toggle('hidden', name !== 'copy');
  $('view-cull').classList.toggle('hidden', name !== 'cull');
  for (const id of ['copy', 'cull']) $(`nav-${id}`).setAttribute('aria-current', id === name ? 'page' : 'false');
  // 提示条跟着当前栏目走。
  const wrap = document.querySelector('.notice-wrap');
  if (name === 'cull') $('cull-notice-slot').append(wrap);
  else $('copy-notice-slot').after(wrap);
  taskbarSectionChanged(name);
  if (name === 'cull') {
    if (!cull.started) startCull();
    else cull.grid.relayout();
  }
}

/** 选片时插卡：只提示，不跳转（R8.3）。 */
function cullCardsArrived(cards) {
  if (cull.section !== 'cull' || !cards.length) return;
  notify(T('cull.card_inserted', { name: cards.map(cardName).join('、') }), 'info');
}

// ---------- 根目录 ----------

const cullRoot = () => storageUi.dto.cull || { current: null, follows_copy: true };

function rootSignature() {
  const c = cullRoot().current;
  return c ? `${c.preset_id}|${c.path}|${c.state}` : 'none';
}

function renderCullRoot() {
  const { current, follows_copy: follows } = cullRoot();
  const name = $('cull-root-name');
  name.classList.toggle('hidden', !current || current.kind !== 'preset');
  name.textContent = current && current.kind === 'preset' ? current.name : '';
  $('cull-root-path').textContent = current ? current.path : T('cull.root.none');
  $('cull-root-path').title = current ? current.path : '';
  const note = $('cull-root-note');
  const bad = current && current.state !== 'connected';
  note.textContent = bad ? storageStateText(current) : T(follows ? 'cull.root.follows' : 'cull.root.own');
  note.classList.toggle('bad', !!bad);
}

function renderCullMenu() {
  const list = $('cull-root-menu-list');
  const { presets } = storageUi.dto;
  const { current, follows_copy: follows } = cullRoot();
  list.replaceChildren();
  if (!presets.length) list.append(el('p', { class: 'root-menu-empty' }, T('storage.menu.empty')));
  for (const p of presets) {
    const chosen = !follows && current?.preset_id === p.id;
    const item = el('button', {
      class: `root-menu-item${chosen ? ' selected' : ''}`,
      type: 'button',
      role: 'menuitemradio',
      'aria-checked': String(chosen),
      'data-preset': p.id,
      title: p.path,
      onclick: () => changeCullRoot(() => api.selectCullPreset(p.id)),
    },
    el('span', { class: 'root-menu-check' }, chosen ? icon('check') : null),
    el('span', { class: 'root-menu-texts' },
      el('span', { class: 'root-menu-name' }, p.name),
      el('span', { class: 'root-menu-path mono' }, shortPath(p.path)),
      el('span', { class: 'root-menu-state' }, storageStateText(p))));
    item.disabled = p.state !== 'connected';
    list.append(item);
  }
  $('cull-root-follow').classList.toggle('selected', follows);
}

function setCullMenu(open) {
  cull.menuOpen = open;
  $('cull-root-menu').classList.toggle('hidden', !open);
  $('cull-root-button').setAttribute('aria-expanded', String(open));
}

async function changeCullRoot(run) {
  setCullMenu(false);
  try {
    applyStorage(await run());
  } catch (e) {
    notify(String(e), 'error');
  }
}

/** 存储位置状态变了（storage.js 调用）。 */
function cullOnStorage() {
  if (!cull.ready) return;
  renderCullRoot();
  if (cull.menuOpen) renderCullMenu();
  const sig = rootSignature();
  if (sig === cull.rootSig) return;
  reloadCull().catch((e) => notify(String(e), 'error'));
}

// ---------- 启动与重新读取 ----------

async function startCull() {
  cull.started = true;
  await reloadCull().catch((e) => showCullMessage(String(e)));
  cull.ready = true;
  // 读取期间根目录又变了。
  cullOnStorage();
}

/** 按现在的根目录从头读树和上次的文件夹。 */
async function reloadCull() {
  cull.reloads += 1;
  const turn = cull.reloads;
  const superseded = () => turn !== cull.reloads;
  clearTimeout(cull.saveTimer); // 还没写的状态属于上一个根目录
  cull.rootSig = rootSignature();
  renderCullRoot();
  closeCurrentFolder();
  cull.nodes.clear();
  cull.expanded.clear();
  renderTree();
  const current = cullRoot().current;
  if (!current || current.state !== 'connected') {
    showCullMessageKey(current ? 'cull.root.offline' : 'cull.root.none_hint', { name: current?.name });
    return;
  }
  const saved = await api.getUiState();
  if (superseded()) return;
  cull.includeSub = saved.include_sub;
  cull.thumbSize = saved.thumb_size;
  cull.sort = CullSort.KEYS.includes(saved.sort) ? saved.sort : 'capture';
  cull.sortDesc = saved.sort_desc;
  cull.infoPanel = saved.info_panel;
  cull.filterPanel = saved.filter_panel;
  cull.filter = CullFilter.empty();
  $('cull-include-sub').checked = cull.includeSub;
  $('cull-size').value = String(cull.thumbSize);
  cull.grid.setSize(cull.thumbSize);
  showView(saved.view);
  renderPanels();

  const parts = current.path.split(/[\\/]+/).filter(Boolean);
  cull.nodes.set('', {
    name: current.kind === 'preset' ? current.name : parts[parts.length - 1] || current.path,
    hasChildren: true,
    children: null,
  });
  cull.expanded = new Set(['', ...saved.expanded]);
  await loadChildren('');
  if (superseded()) return;
  // 按层级从浅到深恢复展开的节点；已经不在了的忘掉。
  const wanted = [...cull.expanded].filter(Boolean).sort((a, b) => a.split('/').length - b.split('/').length);
  for (const path of wanted) {
    if (cull.nodes.has(path)) await loadChildren(path);
    else cull.expanded.delete(path);
    if (superseded()) return;
  }
  renderTree();
  await openCullFolder(cull.nodes.has(saved.folder) ? saved.folder : existingAncestor(saved.folder));
}

function existingAncestor(path) {
  let p = path;
  while (p && !cull.nodes.has(p)) p = parentOf(p);
  return p;
}

const parentOf = (path) => (path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '');

function saveCullState() {
  clearTimeout(cull.saveTimer);
  cull.saveTimer = setTimeout(() => {
    api.saveUiState({
      folder: cull.folder,
      expanded: [...cull.expanded].filter(Boolean),
      include_sub: cull.includeSub,
      view: cull.view,
      sort: cull.sort,
      sort_desc: cull.sortDesc,
      thumb_size: cull.thumbSize,
      info_panel: cull.infoPanel,
      filter_panel: cull.filterPanel,
    }).catch((e) => console.warn(`save ui state: ${e}`));
  }, 250);
}

// ---------- 文件夹树 ----------

/** 读（或重读）一个节点的子文件夹。读不到时当作没有。 */
async function loadChildren(path) {
  const node = cull.nodes.get(path);
  if (!node) return;
  let list;
  try {
    list = await api.listSubdirs(path);
  } catch (e) {
    console.warn(`list_subdirs: ${e}`);
    list = [];
  }
  const next = new Set(list.map((d) => d.path));
  for (const old of node.children || []) if (!next.has(old)) forgetNode(old);
  for (const d of list) {
    const known = cull.nodes.get(d.path);
    if (known) {
      known.name = d.name;
      known.hasChildren = d.has_children;
    } else {
      cull.nodes.set(d.path, { name: d.name, hasChildren: d.has_children, children: null });
    }
  }
  node.children = list.map((d) => d.path);
  node.hasChildren = list.length > 0;
}

function forgetNode(path) {
  for (const child of cull.nodes.get(path)?.children || []) forgetNode(child);
  cull.nodes.delete(path);
  cull.expanded.delete(path);
}

async function toggleNode(path) {
  if (cull.expanded.has(path)) {
    cull.expanded.delete(path);
  } else {
    cull.expanded.add(path);
    await loadChildren(path);
  }
  renderTree();
  saveCullState();
}

/** 点一个文件夹：右边显示内容，左边露出它的子文件夹。 */
async function chooseNode(path) {
  const node = cull.nodes.get(path);
  if (node?.hasChildren && !cull.expanded.has(path)) {
    cull.expanded.add(path);
    await loadChildren(path);
  }
  renderTree();
  await openCullFolder(path);
}

function renderTree() {
  const box = $('cull-tree');
  const rows = [];
  const walk = (path, depth) => {
    const node = cull.nodes.get(path);
    if (!node) return;
    const open = cull.expanded.has(path);
    const toggle = el('button', {
      class: `tree-toggle${node.hasChildren ? '' : ' leaf'}${open ? ' open' : ''}`,
      type: 'button',
      tabindex: node.hasChildren ? '0' : '-1',
      'aria-label': T(open ? 'cull.tree.collapse' : 'cull.tree.expand'),
      onclick: (e) => { e.stopPropagation(); if (node.hasChildren) toggleNode(path); },
    }, node.hasChildren ? icon('chevron') : null);
    const row = el('div', {
      class: `tree-row${path === cull.folder ? ' current' : ''}`,
      role: 'treeitem',
      'aria-level': String(depth + 1),
      'aria-expanded': node.hasChildren ? String(open) : null,
      'aria-selected': String(path === cull.folder),
      'data-path': path,
    }, toggle, el('button', { class: 'tree-name', type: 'button', title: node.name, onclick: () => chooseNode(path) }, node.name));
    row.style.paddingLeft = `${6 + depth * 14}px`;
    rows.push(row);
    if (open) for (const child of node.children || []) walk(child, depth + 1);
  };
  walk('', 0);
  const scroll = box.scrollTop;
  box.replaceChildren(...rows);
  box.scrollTop = scroll;
}

/** 目录结构变了：重读受影响的、已经读过的节点。 */
async function onCullTreeChanged({ paths }) {
  const targets = new Set();
  // 一个目录里多了或少了文件夹，它上一级里「它有没有子文件夹」也可能变。
  for (const p of paths) {
    targets.add(p);
    targets.add(parentOf(p));
  }
  let changed = false;
  for (const path of [...targets].sort((a, b) => a.length - b.length)) {
    if (cull.nodes.get(path)?.children) {
      await loadChildren(path);
      changed = true;
    }
  }
  if (changed) renderTree();
}

// ---------- 打开文件夹 ----------

function showCullMessage(text) {
  cull.message = null;
  const node = $('cull-message');
  node.textContent = text || '';
  node.classList.toggle('hidden', !text);
}

/** 用文案键显示提示（换语言时能照着重写）；key 为空时收起。 */
function showCullMessageKey(key, params) {
  showCullMessage(key ? T(key, params) : '');
  cull.message = key ? { key, params } : null;
}

/** 换语言后重画选片栏目里已经显示的文字（app.js 的 relocalize 调用）。 */
function relocalizeCull() {
  if (!cull.started) return;
  renderCullRoot();
  if (cull.menuOpen) renderCullMenu();
  renderTree();
  renderPanels(); // 工具栏、列表表头、筛选、信息和失焦面板
  if (cull.message) showCullMessageKey(cull.message.key, cull.message.params);
  if (cull.generation != null) refreshGrid(false);
  renderCullHead();
  renderFilterBanner();
  renderCullSelection();
  // 缩略图上的文字：栏目隐藏着时画不了，显示出来时 relayout 会整页重画。
  cull.grid.render();
  renderMarkStatus();
}

function closeCurrentFolder() {
  closeViewer();
  forgetViewerPosition();
  clearTimeout(cull.reorderTimer);
  cull.reorderTimer = null;
  releaseLoupe();
  cull.request += 1;
  cull.generation = null;
  cull.entries.clear();
  resetMarking();
  clearMarkStatus();
  focusReset();
  cull.early = [];
  cull.complete = true;
  cull.info = { orphan: 0, unreadable: [], onCard: false };
  cull.grid.reset();
  renderCullHead();
  renderFilterBanner();
  scheduleFacets();
}

async function openCullFolder(path) {
  if (path !== cull.folder) cull.filter = CullFilter.empty();
  closeCurrentFolder();
  cull.folder = path;
  cull.opening = true;
  const request = cull.request;
  renderTree();
  renderCullHead();
  showCullMessageKey('cull.loading');
  saveCullState();
  let dto;
  try {
    dto = await api.openFolder(path, cull.includeSub, request);
  } catch (e) {
    if (request === cull.request) {
      cull.opening = false;
      showCullMessage(String(e));
    }
    return;
  }
  if (request !== cull.request) return; // 又点了别的文件夹
  cull.opening = false;
  cull.generation = dto.generation;
  cull.complete = dto.complete;
  cull.info = { orphan: dto.orphan_sidecars, unreadable: dto.unreadable_dirs, onCard: dto.on_card };
  $('cull-path').title = dto.full_path;
  for (const e of dto.entries) cull.entries.set(e.path, e);
  refreshGrid(true);
  focusFolderOpened(dto.generation);
  if (cull.view === 'loupe' && cull.grid.focus === null && cull.grid.items.length) {
    cull.grid.choose(cull.grid.items[0].path);
  }
  const early = cull.early.splice(0);
  for (const event of early) onCullListing(event);
}

/** 刷新列表周边的显示。`reorder` 时先按当前排序和筛选重建列表。 */
function refreshGrid(reorder) {
  if (reorder) cull.grid.setItems(visibleEntries());
  const filtered = CullFilter.isActive(cull.filter) && cull.entries.size > 0 && !cull.grid.items.length;
  showCullMessageKey(filtered ? 'cull.filter.nothing' : cull.entries.size || !cull.complete ? '' : 'cull.empty');
  renderCullHead();
  renderFilterBanner();
  scheduleFacets();
  renderCullSelection();
  renderFocusPanel();
}

function onCullListing(event) {
  if (event.generation !== cull.generation) {
    if (cull.opening) cull.early.push(event);
    return;
  }
  if (event.orphan_sidecars != null) cull.info.orphan = event.orphan_sidecars;
  if (event.unreadable_dirs != null) cull.info.unreadable = event.unreadable_dirs;
  if (event.kind === 'added') cull.complete = event.complete;
  for (const path of event.removed) cull.entries.delete(path);
  for (const e of event.added) cull.entries.set(e.path, e);
  const updated = event.updated.filter((e) => cull.entries.has(e.path));
  for (const e of updated) cull.entries.set(e.path, e);
  const repaired = applyPairs(event.pairs);
  if (event.added.length || event.removed.length) {
    applyOrder();
  } else {
    // 先把新内容填上，顺序和筛选结果可能跟着变，合并着重排。
    cull.grid.updateItems([...new Set([...updated, ...repaired].map((e) => e.path))].map((path) => shownEntry(cull.entries.get(path))));
    refreshGrid(false);
    if (updated.length) scheduleReorder();
    viewerOnListing();
  }
}

async function onCullClosed({ generation, reason }) {
  if (generation !== cull.generation) return;
  closeCurrentFolder();
  if (reason === 'card') {
    showCullMessageKey('cull.closed.card');
    return;
  }
  // 根目录换了或断开：等随后的存储状态事件重读。文件夹没了：退到还在的上级。
  if (reason !== 'gone') return;
  await onCullTreeChanged({ paths: [parentOf(cull.folder)] });
  if (!cull.folder) {
    showCullMessageKey('cull.closed.gone');
    return;
  }
  notify(T('cull.closed.moved_up'), 'warn');
  await openCullFolder(existingAncestor(parentOf(cull.folder)));
}

function renderCullHead() {
  const node = cull.nodes.get(cull.folder);
  $('cull-path').textContent = cull.folder ? cull.folder : node?.name || '';
  const total = cull.entries.size;
  const shown = cull.grid.items.length;
  $('cull-count').textContent = cull.generation == null ? ''
    : CullFilter.isActive(cull.filter) ? T('cull.count_filtered', { visible: shown, total })
      : T(cull.complete ? 'cull.count' : 'cull.count_loading', { count: total });
  const notes = [];
  if (cull.info.onCard) notes.push(T('cull.note.card'));
  if (cull.info.orphan) notes.push(T('cull.note.orphan', { count: cull.info.orphan }));
  if (cull.info.unreadable.length) notes.push(T('cull.note.unreadable', { count: cull.info.unreadable.length }));
  const banner = $('cull-banner');
  banner.textContent = notes.join(' ');
  banner.classList.toggle('hidden', !notes.length);
}

function renderCullSelection() {
  const { count, bytes: size } = cull.grid.selectionSummary();
  $('cull-selection').textContent = count ? T('cull.selected', { count, size: bytes(size) }) : T('cull.selected_none');
  renderInfoPanel();
  renderLoupe();
}

let visibleTimer = null;
let visiblePending = null;

/** 滚动时合并上报，最多每 40 毫秒一次。 */
function reportVisible(visible, prefetch) {
  visiblePending = { generation: cull.generation, visible, prefetch };
  if (visibleTimer) return;
  const send = () => {
    const next = visiblePending;
    visiblePending = null;
    if (!next || next.generation == null) {
      visibleTimer = null;
      return;
    }
    api.setVisible(next.generation, next.visible, next.prefetch).catch((e) => console.warn(`set_visible: ${e}`));
    visibleTimer = setTimeout(() => {
      visibleTimer = null;
      if (visiblePending) reportVisible(visiblePending.visible, visiblePending.prefetch);
    }, 40);
  };
  send();
}

// ---------- 设置页：缩略图缓存 ----------

function renderThumbCache(dto) {
  $('set-cache-usage').textContent = T('cull.cache.usage', { size: bytes(dto.bytes), count: dto.files, limit: dto.limit_mb });
  $('set-cache-path').textContent = dto.path;
  $('set-cache-limit').value = String(dto.limit_mb);
}

async function thumbCacheAction(run) {
  try {
    renderThumbCache(await run());
    $('set-cache-error').textContent = '';
  } catch (e) {
    $('set-cache-error').textContent = String(e);
  }
}

// ---------- 绑定 ----------

async function bindCull() {
  cull.grid = new CullGrid($('cull-grid'), $('cull-canvas'), {
    thumbUrl: api.thumbUrl,
    onSelection: renderCullSelection,
    onVisible: reportVisible,
    onOpen: openViewer,
    onScroll: (left) => { $('cull-list-row').style.transform = cull.view === 'list' ? `translateX(${-left}px)` : ''; },
  });
  bindCullView();
  bindViewer();
  bindCullKeys();
  bindTidy();
  await bindMarks();
  await bindFocus();
  $('nav-copy').addEventListener('click', () => showSection('copy'));
  $('nav-cull').addEventListener('click', () => showSection('cull'));
  $('cull-include-sub').addEventListener('change', () => {
    cull.includeSub = $('cull-include-sub').checked;
    openCullFolder(cull.folder);
  });
  $('cull-size').addEventListener('input', () => {
    cull.thumbSize = Number($('cull-size').value);
    cull.grid.setSize(cull.thumbSize);
    saveCullState();
  });
  $('cull-root-button').addEventListener('click', async () => {
    if (cull.menuOpen) {
      setCullMenu(false);
      return;
    }
    renderCullMenu();
    setCullMenu(true);
    try { applyStorage(await api.getStorage()); } catch (e) { notify(String(e), 'error'); }
  });
  $('cull-root-follow').addEventListener('click', () => changeCullRoot(() => api.followCopyRoot()));
  $('cull-root-other').addEventListener('click', async () => {
    setCullMenu(false);
    const path = await window.pickFolder(T('cull.root.pick'));
    if (path) changeCullRoot(() => api.setCullRoot(path));
  });
  document.addEventListener('click', (e) => {
    if (cull.menuOpen && !e.target.closest('.cull-root')) setCullMenu(false);
  });
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && cull.menuOpen) setCullMenu(false); });
  $('btn-settings').addEventListener('click', () => thumbCacheAction(() => api.thumbCacheStatus()));
  $('set-cache-apply').addEventListener('click', () => thumbCacheAction(() => api.setThumbCacheLimit(Math.round(Number($('set-cache-limit').value) || 0))));
  $('set-cache-clear').addEventListener('click', () => thumbCacheAction(() => api.clearThumbCache()));
  await api.on('cull-listing', onCullListing);
  await api.on('cull-tree-changed', onCullTreeChanged);
  await api.on('cull-closed', onCullClosed);
}
