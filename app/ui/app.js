// Magpie 界面。只负责展示和发指令：所有逻辑在 Rust 端（core），所有后端调用都经过 api.js。
// 与后端的约定：命令见 app/src-tauri/src/main.rs，事件与数据结构见 dto.rs / service.rs。
'use strict';

const $ = (id) => document.getElementById(id);

const state = {
  cards: [],
  selectedKey: null,
  defaultRoot: null,
  today: '',
  running: false,
  preview: null,
  previewPath: null,
  previewSeq: 0,
  existsChoice: null,
  lastRequest: null,
  starting: false,
  startingCard: null, // 正在开始拷贝的那张卡
  finishedEarly: false,
  maxLogSeq: 0,
  // 开始拷贝前的扫描预览：sig 标识是哪张卡的哪次插卡、哪个文件数。
  scan: { sig: null, loading: false, preview: null, error: null },
  unknownChoice: 'copy',
  scanSeq: 0,
  lastSessionId: null,
  mode: 'single', // single：全部进一个文件夹；multi：按拍摄时间分组
  dateTouched: false, // 用户手动选过日期后不再用拍摄日期覆盖
  lastTargets: [], // 上次拷贝写过的项目文件夹
  resultCardKey: null, // 结果面板说的是哪张卡
  verifying: null, // 正在完整核实的卡
  result: null, // 重画结果区的函数（换语言时用）
  cardInfoOpen: false, // 卡片信息展开着（默认收起，本次运行内记住）
};

// ---------- 工具 ----------

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null) continue;
    if (k === 'class') node.className = v;
    else if (k.startsWith('on')) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v);
  }
  for (const c of children) {
    if (c == null) continue;
    node.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return node;
}

// 内联 SVG 图标（静态路径数据，不含任何后端数据）。
const ICONS = {
  'arrow-down': ['M12 5v14M6 13l6 6 6-6'],
  sd: ['M7 3h8l4 4v13a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z', 'M10 7v3M13 7v3M16 8v2'],
  folder: ['M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'],
  plus: ['M12 5v14M5 12h14'],
  sliders: ['M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12', 'circle:16,6,2', 'circle:10,12,2', 'circle:18,18,2'],
  chevron: ['M6 9l6 6 6-6'],
  x: ['M6 6l12 12M18 6L6 18'],
  check: ['M6 12.5l4 4L18 8'],
  stop: ['M8 8h8v8H8z'],
  warn: ['M12 4l9 16H3z', 'M12 10v4M12 17v.5'],
  info: ['circle:12,12,9', 'M12 11v5M12 8v.5'],
  error: ['circle:12,12,9', 'M9 9l6 6M15 9l-6 6'],
  eject: ['M12 5l7 8H5z', 'M5 18h14'],
  grid: ['M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z'],
  minus: ['circle:12,12,9', 'M8 12h8'],
  // 界面 v2（第二轮 P13）新增的图标。
  drive: ['M3 8a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z', 'M7 14h.01M11 14h6'],
  list: ['M8 6h12M8 12h12M8 18h12', 'M4 6h.01M4 12h.01M4 18h.01'],
  loupe: ['M4 5h16v11H4z', 'M4 19h3M9 19h3M14 19h3'],
  filter: ['M4 5h16l-6 8v5l-4 2v-7z'],
  focus: ['circle:12,12,3', 'M12 3v3M12 18v3M3 12h3M18 12h3', 'M5 5l2 2M17 17l2 2M19 5l-2 2M5 19l2-2'],
  sync: ['M4 12a8 8 0 0 1 14-5.3L20 9', 'M20 4v5h-5', 'M20 12a8 8 0 0 1-14 5.3L4 15', 'M4 20v-5h5'],
  back: ['M19 12H5M11 6l-6 6 6 6'],
  undo: ['M9 7L4 12l5 5', 'M4 12h10a6 6 0 0 1 6 6'],
  pencil: ['M5 19l1-4L16 5l3 3L9 18z', 'M14 7l3 3'],
  trash: ['M4 7h16', 'M10 11v6M14 11v6', 'M6 7l1 13h10l1-13', 'M9 7V4h6v3'],
  'sort-asc': ['M7 18V6M4 9l3-3 3 3', 'M13 8h7M13 12h5M13 16h3'],
  'sort-desc': ['M7 6v12M4 15l3 3 3-3', 'M13 8h3M13 12h5M13 16h7'],
};
const SVG_NS = 'http://www.w3.org/2000/svg';

function icon(name) {
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', 'icon');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of ICONS[name] || []) {
    let shape;
    if (d.startsWith('circle:')) {
      const [cx, cy, r] = d.slice(7).split(',');
      shape = document.createElementNS(SVG_NS, 'circle');
      shape.setAttribute('cx', cx); shape.setAttribute('cy', cy); shape.setAttribute('r', r);
    } else {
      shape = document.createElementNS(SVG_NS, 'path');
      shape.setAttribute('d', d);
    }
    svg.append(shape);
  }
  return svg;
}

function setIcon(node, name) {
  node.replaceChildren(icon(name));
}

/** 与 core::card::human_bytes 一致（1024 进制）。 */
function bytes(n) {
  if (n == null) return '—';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return i === 0 ? `${n} B` : `${v.toFixed(1)} ${units[i]}`;
}

function duration(secs) {
  if (secs == null || !isFinite(secs)) return '--:--';
  const s = Math.round(secs);
  const hh = Math.floor(s / 3600), mm = Math.floor(s / 60) % 60, ss = s % 60;
  const p = (x) => String(x).padStart(2, '0');
  return hh > 0 ? `${hh}:${p(mm)}:${p(ss)}` : `${p(mm)}:${p(ss)}`;
}

function debounce(fn, ms) {
  let t;
  return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
}

const DRIVE_KINDS = ['removable', 'fixed', 'remote', 'cdrom', 'ramdisk', 'unknown'];

/** 盘的类型名；后端给了认不出的代码时原样显示。 */
function driveKindText(kind) {
  return DRIVE_KINDS.includes(kind) ? T(`drive.${kind}`) : kind;
}

// ---------- 提示条（代替 alert） ----------

let noticeTimer = null;

/** kind：info / warn / error。信息类几秒后自动收起，警告和错误要手动关闭。 */
function notify(message, kind = 'info') {
  const box = $('notice');
  box.classList.remove('hidden', 'warn-notice', 'error-notice');
  if (kind === 'warn') box.classList.add('warn-notice');
  if (kind === 'error') box.classList.add('error-notice');
  setIcon($('notice-icon'), kind === 'info' ? 'info' : kind === 'warn' ? 'warn' : 'error');
  $('notice-text').textContent = message;
  viewerAlert(message, kind);
  clearTimeout(noticeTimer);
  if (kind === 'info') noticeTimer = setTimeout(() => box.classList.add('hidden'), 8000);
}

// ---------- 存储根目录 ----------

function renderRoot() {
  const node = $('root-path');
  node.textContent = state.defaultRoot || T('root.unset');
  node.title = state.defaultRoot || '';
  node.classList.toggle('unset', !state.defaultRoot);
  $('first-run').classList.toggle('hidden', !!state.defaultRoot);
}

async function chooseRoot(errorTarget) {
  const path = await window.pickFolder(T('root.pick'));
  if (!path) return;
  try {
    await api.setDefaultRoot(path);
    if (errorTarget) errorTarget.textContent = '';
    applyStorage(await api.getStorage());
  } catch (e) {
    if (errorTarget) errorTarget.textContent = String(e);
    else notify(String(e), 'error');
  }
}

// ---------- 卡列表 ----------

function selectedCard() {
  return state.cards.find((c) => c.key === state.selectedKey) || null;
}

function setCards(cards) {
  const before = new Set(state.cards.map((c) => c.key));
  // 选片时插了卡：只提示（启动时本来就插着的不算）。
  if (state.cardsKnown) cullCardsArrived(cards.filter((c) => !before.has(c.key)));
  state.cardsKnown = true;
  state.cards = cards;
  if (state.selectedKey && !cards.some((c) => c.key === state.selectedKey)) {
    state.selectedKey = null; // 选中的卡被拔出
  }
  if (!state.selectedKey && copyJob.open) {
    // 任务的卡拔掉后专注视图留着；同一张卡插回来就接着选中它。
    if (cards.some((c) => c.key === copyJob.cardKey)) state.selectedKey = copyJob.cardKey;
  } else if (!state.selectedKey && !state.running) {
    // 自动选中新插入的卡；只有一张时直接选中。
    const fresh = cards.find((c) => !before.has(c.key));
    if (fresh) state.selectedKey = fresh.key;
    else if (cards.length === 1) state.selectedKey = cards[0].key;
  }
  renderCards();
}

function selectCard(key) {
  if (state.starting || key === state.selectedKey) return;
  state.selectedKey = key;
  renderCards();
  if (key === copyJob.cardKey) restoreForm();
}

function cardName(c) {
  return c.kind === 'virtual' ? T('card.folder_name', { name: c.label || c.root }) : `${c.root} ${c.label || T('card.no_label')}`;
}

function renderCards() {
  const list = $('card-list');
  list.replaceChildren();
  for (const c of state.cards) {
    const selected = c.key === state.selectedKey;
    const pending = c.file_count == null && !c.stats_error;
    const sub = c.file_count != null
      ? T('card.files', { count: c.file_count, size: bytes(c.files_bytes) })
      : T(c.stats_error ? 'card.stats_failed' : 'card.counting');
    const btn = el('button', { class: 'card-btn', type: 'button', 'aria-pressed': String(selected), title: c.root, onclick: () => selectCard(c.key) },
      el('span', { class: 'card-icon' }, icon(c.kind === 'virtual' ? 'folder' : 'sd')),
      el('span', { class: 'card-text' },
        el('span', { class: 'card-name' }, cardName(c)),
        el('span', { class: 'card-sub' + (pending ? ' pending' : '') + (c.stats_error ? ' error' : '') }, sub),
        copyJob.open && c.key === copyJob.cardKey ? el('span', { id: 'card-job', class: 'card-job num' }) : null,
        c.identity_weak ? el('span', { class: 'card-weak', title: T('card.weak.hint') }, T('card.weak.badge')) : null));
    const row = el('div', { class: 'card-row' + (selected ? ' selected' : '') }, btn);
    if (c.kind === 'virtual' && !state.running) {
      row.append(el('button', {
        class: 'card-remove', type: 'button', 'aria-label': T('card.remove'), title: T('card.remove'),
        onclick: () => api.removeVirtualCard(c.key).catch((e) => notify(String(e), 'error')),
      }, icon('x')));
    }
    list.append(row);
  }
  // 任务的卡已经拔掉：留一行，看过别的卡之后还能回到进度或结果。
  if (copyJob.open && state.cards.length && !state.cards.some((c) => c.key === copyJob.cardKey)) {
    const selected = state.selectedKey == null;
    list.append(el('div', { class: 'card-row gone' + (selected ? ' selected' : '') },
      el('button', { class: 'card-btn', type: 'button', 'aria-pressed': String(selected), onclick: () => selectCard(null) },
        el('span', { class: 'card-icon' }, icon('sd')),
        el('span', { class: 'card-text' },
          el('span', { class: 'card-name' }, [copyJob.root, copyJob.label].filter(Boolean).join(' ') || T('card.no_label')),
          el('span', { class: 'card-sub' }, T('job.card_gone')),
          el('span', { id: 'card-job', class: 'card-job num' })))));
  }
  renderJobBadge();
  $('card-count').textContent = state.cards.length ? String(state.cards.length) : '';
  $('card-empty').classList.toggle('hidden', state.cards.length > 0);
  renderCardInfo();
  refreshScan();
  updateStartButton();
  syncAnalysis();
  syncBackup();
  renderScope();
  if ((selectedCard()?.key ?? null) !== verification.key) loadVerification();
  else renderCardActions();
  onCardsChangedForClear();
  syncJobView();
}

function renderCardInfo() {
  const c = selectedCard();
  $('card-info').classList.toggle('hidden', !c);
  $('form').classList.toggle('hidden', !c); // 没有卡时不露出第 3 步
  $('copy-empty').classList.toggle('hidden', !!c || state.cards.length > 0);
  $('main-title').textContent = c ? (c.kind === 'virtual' ? c.label || c.root : `${c.root} ${c.label || T('card.no_label')}`)
    : (jobVisible() && [copyJob.root, copyJob.label].filter(Boolean).join(' ')) || T('app.title');
  const chip = $('main-chip');
  chip.classList.toggle('hidden', !c);
  // 弱身份：标题栏一个警告胶囊（卡信息里另有不随收起隐藏的说明）。
  $('main-weak').classList.toggle('hidden', !(c && c.identity_weak));
  // 清卡入口在标题栏（不放在「已备份」数字旁边，避免暗示已备份就能清）。
  $('btn-card-clear').classList.toggle('hidden', !c || (copyJob.running && jobVisible()));
  renderWeakBox(c);
  renderCardInfoToggle();
  const sub = $('main-sub');
  sub.classList.toggle('hidden', !c);
  if (!c) {
    sub.textContent = '';
    $('card-info-summary').textContent = '';
    return;
  }
  chip.textContent = c.kind === 'virtual'
    ? T('card.chip.folder')
    : [driveKindText(c.drive_kind), c.fs_type].filter(Boolean).join(' · ');

  const count = c.file_count ?? (c.stats_error ? '—' : T('card.counting'));
  const basis = c.matched_by.join(T('card.detail.basis_join'));
  // 标题栏第二行：识别依据 · 文件数 · 大小（卡的关键信息不用展开就看得到）。
  sub.textContent = T('main.sub', {
    basis: basis || T('card.detail.user_given'),
    files: count,
    size: c.file_count != null ? bytes(c.files_bytes) : '—',
  });
  sub.title = sub.textContent;
  // 卡片信息收起时的一行摘要。
  const summary = c.kind === 'virtual'
    ? c.root
    : T('card.info.summary', {
      label: c.label || T('card.detail.none'), serial: c.serial || '—', fs: c.fs_type || '—',
      capacity: bytes(c.total_bytes), used: bytes(c.used_bytes),
    });
  $('card-info-summary').textContent = summary;
  $('card-info-summary').title = summary;
  // [标签的键, 值, 样式]
  const rows = c.kind === 'virtual'
    ? [['path', c.root, 'mono wide'], ['files', count], ['size', bytes(c.files_bytes)],
      ['basis', basis || T('card.detail.user_given'), 'wide']]
    : [['drive', c.root, 'mono'], ['label', c.label || T('card.detail.none')], ['fs', c.fs_type],
      ['capacity', bytes(c.total_bytes)], ['used', bytes(c.used_bytes)], ['serial', c.serial, 'mono'],
      ['files', count], ['size', bytes(c.files_bytes)], ['kind', driveKindText(c.drive_kind)],
      ['basis', basis, 'wide']];
  const dl = $('card-details');
  dl.replaceChildren();
  for (const [k, v, cls] of rows) appendDetail(dl, T(`card.detail.${k}`), v, cls);
  if (c.stats_error) appendDetail(dl, T('card.detail.error'), c.stats_error, 'error wide');
}

/** 弱身份卡的提示（卡信息面板下方）。 */
function renderWeakBox(c) {
  const weak = !!(c && c.identity_weak);
  $('weak-box').classList.toggle('hidden', !weak);
  $('weak-title').textContent = weak ? T('card.weak.hint') : '';
  $('weak-detail').textContent = weak && c.identity_weak_reason
    ? T('card.weak.detail', { reason: T(`card.weak.${c.identity_weak_reason}`) })
    : '';
}

/** 卡片信息默认收起；展开状态在本次运行内记住（state.cardInfoOpen）。 */
function renderCardInfoToggle() {
  const open = !!state.cardInfoOpen;
  $('card-info').classList.toggle('collapsed', !open);
  const toggle = $('card-info-toggle');
  toggle.setAttribute('aria-expanded', String(open));
  toggle.querySelector('.info-toggle-text').textContent = T(open ? 'card.info.less' : 'card.info.more');
}

/** 一行详情；cls 含 wide 时独占一行（标签从第一列开始，内容占满其余列）。 */
function appendDetail(dl, label, value, cls) {
  const wide = !!cls && cls.split(' ').includes('wide');
  dl.append(el('dt', { class: wide ? 'wide' : null }, label), el('dd', { class: cls }, value ?? '—'));
}

async function addManualCard() {
  const path = await window.pickFolder(T('card.add.pick'));
  if (!path) return;
  try {
    const r = await api.addManualCard(path);
    state.selectedKey = r.card_key;
    renderCards();
    if (r.fixed_disk) {
      notify(`${r.message}\n${T('card.add.fixed_disk')}`, 'warn');
    } else {
      notify(r.message);
    }
  } catch (e) {
    notify(String(e), 'error');
  }
}

// ---------- 扫描预览（开始拷贝前看哪些会拷、哪些不拷） ----------

/** 文件清单最多渲染多少条（完整清单在校验清单文件里）。 */
const FILE_LIST_MAX = 200;

function renderFileList(ul, items, note) {
  ul.replaceChildren(...items.slice(0, FILE_LIST_MAX).map((x) => el('li', {},
    el('span', { class: 'mono' }, x.source), el('span', { class: 'reason' }, note(x)))));
  if (items.length > FILE_LIST_MAX) {
    ul.append(el('li', {}, el('span', { class: 'reason' }, T('list.more', { count: items.length - FILE_LIST_MAX }))));
  }
}

/** 选中的卡或它的内容变了就重新扫描。`force` 用于设置改了分类规则之后。 */
async function refreshScan(force = false) {
  const c = selectedCard();
  const sig = c && c.file_count != null ? `${c.key}|${c.card_session_id}|${c.file_count}` : null;
  if (!force && sig === state.scan.sig) return;
  const cardChanged = !state.scan.sig || !sig || state.scan.sig.split('|')[0] !== c.key
    || state.scan.sig.split('|')[1] !== String(c.card_session_id);
  if (cardChanged) state.unknownChoice = 'copy'; // 换了卡重新决定，默认全部拷贝
  const seq = ++state.scanSeq;
  state.scan = { sig, loading: !!sig, preview: null, error: null };
  renderScan();
  if (!sig) return;
  let preview = null;
  let error = null;
  try {
    preview = await api.scanPreview(c.key);
  } catch (e) {
    error = String(e);
  }
  if (seq !== state.scanSeq) return;
  state.scan = { sig, loading: false, preview, error };
  renderScan();
  updateStartButton();
  // 分组视图依赖「认不出的文件」清单。
  if (grouping.view) loadGrouping();
}

function renderScan() {
  const { loading, preview, error, sig } = state.scan;
  $('scan-box').classList.toggle('hidden', !sig);
  const unknown = preview ? preview.unknown : null;
  $('unknown-box').classList.toggle('hidden', !(unknown && unknown.count > 0));
  const excluded = preview ? [...preview.management.files, ...preview.system.files] : [];
  $('scan-excluded').classList.toggle('hidden', excluded.length === 0);
  const summary = $('scan-summary');
  summary.classList.toggle('error', !!error);
  if (loading) summary.textContent = T('scan.checking');
  else if (error) summary.textContent = T('scan.failed', { error });
  else if (preview) {
    const skip = state.unknownChoice === 'skip';
    // 只拷一部分时，数量已写在上方的拷贝范围里，这里不再重复。
    summary.textContent = scopeLimits() ? '' : T('scan.summary', {
      count: preview.media.count + (skip ? 0 : unknown.count),
      size: bytes(preview.media.bytes + (skip ? 0 : unknown.bytes)),
    });
  } else summary.textContent = '';
  for (const r of document.querySelectorAll('input[name=unknown]')) {
    r.checked = r.value === state.unknownChoice;
  }
  summary.classList.toggle('hidden', !summary.textContent);
  if (!preview) return;
  $('unknown-title').textContent = T('scan.unknown.title', { count: unknown.count });
  renderFileList($('unknown-list'), unknown.files, (x) => bytes(x.size));
  $('scan-excluded-title').textContent = T('scan.excluded.title', { count: excluded.length });
  renderFileList($('scan-excluded-list'), excluded, (x) => x.reason || '');
}

function renderResultExcluded(items) {
  const box = $('result-excluded');
  box.classList.toggle('hidden', items.length === 0);
  const chosen = (x) => x.category === 'unknown_skipped' || x.category === 'group_skipped';
  box.open = items.some(chosen);
  if (!items.length) return;
  $('result-excluded-title').textContent = T('result.excluded.title', { count: items.length });
  // 用户自己选择不拷的排在前面。
  const ordered = [...items].sort((a, b) => chosen(b) - chosen(a));
  renderFileList($('result-excluded-list'), ordered, (x) => x.reason);
}

// ---------- 设置 ----------

let draft = null; // 设置页编辑中的副本，点「保存」才提交

async function openSettings() {
  try {
    draft = await api.getSettings();
  } catch (e) {
    notify(String(e), 'error');
    return;
  }
  $('set-error').textContent = '';
  $('set-language-error').textContent = '';
  renderSettings();
  $('settings').classList.remove('hidden');
  openPresetSettings();
  renderSessions();
}

function closeSettings() {
  $('settings').classList.add('hidden');
}

function renderSettings() {
  $('set-root').textContent = draft.default_root || T('root.unset');
  $('set-language').value = I18N.language();
  renderTemplates();
  $('set-hash').value = draft.hash_algorithm;
  $('set-dng').value = draft.dng_sidecar;

  const rules = $('set-rules');
  rules.replaceChildren();
  draft.detection_rules.forEach((rule, i) => {
    const enabled = el('input', { type: 'checkbox', class: 'switch', 'aria-label': T('settings.rules.enabled'), onchange: (e) => { rule.enabled = e.target.checked; } });
    enabled.checked = rule.enabled;
    const name = el('input', { type: 'text', placeholder: T('settings.rules.name_placeholder'), 'aria-label': T('settings.rules.name'), oninput: (e) => { rule.name = e.target.value; } });
    name.value = rule.name;
    const p = el('input', { type: 'text', class: 'mono', placeholder: T('settings.rules.path_placeholder'), 'aria-label': T('settings.rules.path'), spellcheck: 'false', oninput: (e) => { rule.path = e.target.value; } });
    p.value = rule.path;
    rules.append(el('tr', {},
      el('td', {}, enabled), el('td', {}, name), el('td', {}, p),
      el('td', {}, el('button', {
        class: 'icon-btn', type: 'button', 'aria-label': T('settings.rules.remove'), title: T('settings.rules.remove'),
        onclick: () => { draft.detection_rules.splice(i, 1); renderSettings(); },
      }, icon('minus')))));
  });

  const known = $('set-known');
  known.replaceChildren();
  for (const k of draft.known_cards) {
    const btn = el('button', { class: 'forget-btn', type: 'button' }, T('settings.known.remove'));
    btn.addEventListener('click', async () => {
      // 两步确认：第一次点击只改变按钮文字。
      if (!btn.dataset.armed) { btn.dataset.armed = '1'; btn.classList.add('armed'); btn.textContent = T('settings.known.remove_confirm'); return; }
      try {
        const fresh = await api.forgetKnownCard(k.serial_raw, k.label);
        draft.known_cards = fresh.known_cards; // 只更新这一部分，保留其它未保存的修改
        renderSettings();
      } catch (e) {
        $('set-error').textContent = String(e);
      }
    });
    known.append(el('tr', {},
      el('td', {}, k.label || T('card.no_label')), el('td', { class: 'mono' }, k.serial),
      el('td', {}, k.added_at ? k.added_at.replace('T', ' ').slice(0, 16) : '—'), el('td', {}, btn)));
  }
  $('set-known-empty').classList.toggle('hidden', draft.known_cards.length > 0);

  renderManagementRules();
}

function renderManagementRules() {
  const body = $('set-mgmt');
  body.replaceChildren();
  draft.management_rules.forEach((rule, i) => {
    const enabled = el('input', { type: 'checkbox', class: 'switch', 'aria-label': T('settings.management.enabled'), onchange: (e) => { rule.enabled = e.target.checked; } });
    enabled.checked = rule.enabled;
    const pattern = el('input', { type: 'text', class: 'mono', placeholder: T('settings.management.placeholder'), 'aria-label': T('settings.management.pattern'), spellcheck: 'false' });
    pattern.value = rule.pattern;
    // 改过模式的内置规则就不再算内置规则。
    pattern.addEventListener('input', () => { rule.pattern = pattern.value; });
    const why = el('span', {}, rule.reason || T('settings.management.custom'));
    const cell = el('td', {}, why);
    if (rule.verified === false) cell.append(' ', el('span', { class: 'unverified' }, T('settings.management.unverified')));
    body.append(el('tr', {},
      el('td', {}, enabled), el('td', {}, pattern), cell,
      el('td', {}, el('button', {
        class: 'icon-btn', type: 'button', 'aria-label': T('settings.management.remove'), title: T('settings.management.remove'),
        onclick: () => { draft.management_rules.splice(i, 1); renderManagementRules(); },
      }, icon('minus')))));
  });
}

/** 设置页底部的拷贝记录（只读，不属于要保存的设置）。 */
async function renderSessions() {
  const list = $('set-sessions');
  list.replaceChildren();
  $('set-sessions-empty').classList.add('hidden');
  let sessions;
  try {
    sessions = await api.listSessions();
  } catch (e) {
    $('set-error').textContent = String(e);
    return;
  }
  $('set-sessions-empty').classList.toggle('hidden', sessions.length > 0);
  for (const s of sessions.slice(0, 20)) {
    list.append(el('li', {},
      el('span', { class: 'session-when' }, s.started_at.replace('T', ' ').slice(0, 16)),
      el('span', { class: 'session-what' },
        el('span', { class: 'mono ellipsis', title: s.targets.join('\n') }, s.targets.join(' , ')),
        el('span', { class: 'reason' }, `${T('settings.records.row', { files: s.files, size: bytes(s.bytes) })} · ${T(s.status === 'verified' ? 'settings.records.verified' : 'settings.records.failed')}`)),
      el('button', { class: 'btn small', type: 'button', onclick: () => revealManifest(s.session_id) }, T('settings.records.reveal'))));
  }
}

function revealManifest(sessionId) {
  api.revealManifest(sessionId).catch((e) => notify(String(e), 'error'));
}

async function saveSettings() {
  const settings = {
    default_root: draft.default_root,
    layout: draft.layout,
    folder_templates: draft.folder_templates,
    default_template: draft.default_template,
    hash_algorithm: $('set-hash').value,
    detection_rules: draft.detection_rules,
    management_rules: draft.management_rules,
    dng_sidecar: $('set-dng').value,
  };
  try {
    // 没在这里改过根目录时原样带回现在的值：设置页开着的时候备份盘可能换了盘符。
    if (!draft.root_picked) settings.default_root = (await api.getSettings()).default_root;
    await api.saveSettings(settings);
    closeSettings();
    applyStorage(await api.getStorage());
    structure.choice = null; // 默认结构可能改了：没开始的这次也按新的来
    await loadStructureSettings();
    updatePreview();
    refreshScan(true); // 分类规则可能变了
    grouping.sig = null; // 后端保存设置时丢掉了分析结果
    syncAnalysis();
    notify(T('settings.saved'));
  } catch (e) {
    $('set-error').textContent = String(e);
    $('set-error').scrollIntoView({ block: 'nearest' });
  }
}

function bindSettings() {
  $('btn-settings').addEventListener('click', openSettings);
  // 左侧小节导航：滚动到对应小节（不是标签页，所有控件一直在页面里）。
  for (const item of document.querySelectorAll('#set-nav .set-nav-item')) {
    item.addEventListener('click', () => {
      const target = document.querySelector(`#settings [data-section="${item.dataset.target}"]`);
      if (target) target.scrollIntoView({ block: 'start', behavior: 'smooth' });
      for (const other of document.querySelectorAll('#set-nav .set-nav-item')) other.classList.toggle('current', other === item);
    });
  }
  $('set-cancel').addEventListener('click', closeSettings);
  $('set-save').addEventListener('click', saveSettings);
  // 改动立即写进草稿：之后重绘设置页（删规则、移除已记住的卡）不会丢掉这些未保存的修改。
  $('set-hash').addEventListener('change', () => { draft.hash_algorithm = $('set-hash').value; });
  $('set-root-btn').addEventListener('click', async () => {
    const path = await window.pickFolder(T('root.pick'));
    if (path) { draft.default_root = path; draft.root_picked = true; renderSettings(); }
  });
  $('set-language').addEventListener('change', () => changeLanguage($('set-language').value));
  $('set-rule-add').addEventListener('click', () => {
    draft.detection_rules.push({ name: '', path: '', enabled: true });
    renderSettings();
    const inputs = $('set-rules').querySelectorAll('input[type=text]');
    inputs[inputs.length - 2].focus();
  });
  $('set-rule-reset').addEventListener('click', () => {
    draft.detection_rules = draft.default_rules.map((r) => ({ ...r }));
    renderSettings();
  });
  $('set-mgmt-add').addEventListener('click', () => {
    draft.management_rules.push({ pattern: '', reason_key: 'custom', enabled: true, reason: '', verified: null });
    renderManagementRules();
    const inputs = $('set-mgmt').querySelectorAll('input[type=text]');
    inputs[inputs.length - 1].focus();
  });
  $('set-mgmt-reset').addEventListener('click', () => {
    draft.management_rules = draft.default_management_rules.map((r) => ({ ...r }));
    renderManagementRules();
  });
}

// ---------- 界面语言（R17.1） ----------

/**
 * 设置页里换语言：后端先存进配置并切换（之后新产生的错误、日志用新语言），成功后就地重画整个界面。
 *
 * 不用重新载入页面：重载会丢掉结果区、表单里还没用的输入、选片里的选择和打开着的设置页，
 * 而且 init_state 只说「有拷贝或清卡任务」，正在清卡时重载会被当成拷贝显示。
 * 切换失败时下拉框退回原来的语言并显示原因，界面文字不动。
 */
async function changeLanguage(code) {
  const select = $('set-language');
  const before = I18N.language();
  if (code === before) return;
  select.disabled = true;
  $('set-language-error').textContent = '';
  let now;
  try {
    now = await api.setLanguage(code);
  } catch (e) {
    select.value = before;
    select.disabled = false;
    $('set-language-error').textContent = T('settings.language.failed', { error: String(e) });
    return;
  }
  I18N.setLanguage(now === 'en' || now === 'zh' ? now : code);
  try {
    await relocalize();
  } finally {
    select.disabled = false;
    select.value = I18N.language();
  }
}

/** 换语言后按新语言重画已经显示的内容。后端已经发来的文字（日志、错误）不会重译。 */
async function relocalize() {
  I18N.apply();
  applyLayoutLabels();
  renderSortOptions();
  // 拷卡栏目
  renderRoot();
  renderStorageCurrent();
  if (storageUi.menuOpen) renderRootMenu();
  renderCards(); // 卡列表、卡信息、开始按钮、拷贝范围、核实结果
  refreshScan(true); // 扫描预览里不拷贝的原因是后端文字：重新取（分组视图随后跟着重取）
  if (!grouping.view) renderGrouping();
  updatePreview(); // 目标路径不合法的说明也是后端文字
  loadBackup().then(renderBackupList);
  api.indexStatus().then(onIndexStatus).catch(() => {});
  relocalizeJob();
  if (state.result && !$('result-box').classList.contains('hidden')) state.result();
  renderLogCount();
  // 选片栏目和任务条
  relocalizeCull();
  renderTaskbar();
  if (!$('settings').classList.contains('hidden')) await relocalizeSettings();
}

/** 打开着的设置页：草稿里没提交的修改保留，只把后端给的默认文字换成新语言的。 */
async function relocalizeSettings() {
  renderSettings();
  renderPresets();
  renderSessions();
  thumbCacheAction(() => api.thumbCacheStatus());
  let fresh;
  try {
    fresh = await api.getSettings();
  } catch {
    return;
  }
  if (!draft || $('settings').classList.contains('hidden')) return;
  // 还是默认名称的识别规则换成新语言的默认名称；用户自己起的名字不动（R17.5）。
  const oldNames = new Map(draft.default_rules.map((r) => [r.path, r.name]));
  const newNames = new Map(fresh.default_rules.map((r) => [r.path, r.name]));
  for (const rule of draft.detection_rules) {
    if (oldNames.get(rule.path) === rule.name && newNames.has(rule.path)) rule.name = newNames.get(rule.path);
  }
  draft.default_rules = fresh.default_rules;
  // 管理规则的说明按规则代码换。
  const reasons = new Map(fresh.default_management_rules.map((r) => [r.reason_key, r.reason]));
  for (const rule of draft.management_rules) {
    if (rule.reason && reasons.has(rule.reason_key)) rule.reason = reasons.get(rule.reason_key);
  }
  draft.default_management_rules = fresh.default_management_rules;
  renderSettings();
}

// ---------- 目标路径预览 ----------

const updatePreview = debounce(async () => {
  const seq = ++state.previewSeq;
  const project = $('project').value;
  const date = $('date').value;
  let p;
  try {
    p = await api.previewTarget(project, date);
  } catch (e) {
    p = { ok: false, exists: false, error: String(e) };
  }
  if (seq !== state.previewSeq) return; // 已有更新的请求
  state.preview = p;
  if (p.path !== state.previewPath) state.existsChoice = null; // 换了目标就重新选择
  state.previewPath = p.path || null;
  const singleExists = !multiMode() && p.ok && p.exists;
  const node = $('preview');
  // 没填项目名称时，底部提示已写明要做什么，这里只留占位。
  node.textContent = p.ok ? p.path : ((project.trim() && p.error) || '—');
  node.classList.toggle('ok', p.ok);
  node.classList.toggle('bad', !p.ok && !!p.error && project.trim() !== '');
  $('exists-box').classList.toggle('hidden', !singleExists);
  for (const r of document.querySelectorAll('input[name=exists]')) r.checked = r.value === state.existsChoice;
  renderStructure(); // 摘要里写着项目文件夹的名字
  updateStartButton();
}, 120);

function invalidatePreview() {
  state.preview = null;
  state.previewPath = null;
  updateStartButton();
  updatePreview();
}

function onExistsChoice(ev) {
  state.existsChoice = ev.target.value;
  if (state.existsChoice === 'rename') {
    $('project').focus();
    $('project').select();
  }
  updateStartButton();
}

// ---------- 拷贝 ----------

async function startCopy(request) {
  state.starting = true;
  state.startingCard = request.cardKey;
  state.finishedEarly = false;
  // 分组拷贝开始前要重新扫描卡，可能要几秒：期间不让再点开始，也不让改分组。
  $('grouping-box').disabled = true;
  $('structure-box').disabled = true;
  updateStartButton();
  try {
    await api.startCopy(request);
  } catch (e) {
    state.starting = false;
    $('grouping-box').disabled = false;
    $('structure-box').disabled = false;
    updateStartButton();
    notify(String(e), 'error');
    // 常见原因是分组或目标文件夹已经和界面上看到的不一样了。
    if (request.grouped) loadGrouping();
    return;
  }
  state.starting = false;
  $('grouping-box').disabled = false;
  $('structure-box').disabled = false;
  updateStartButton();
  state.lastRequest = request;
  $('notice').classList.add('hidden');
  // 事件可能先于命令返回到达：全部文件此前已校验时任务几毫秒就结束，这时不要再盖住结果。
  if (!state.finishedEarly && !copyJob.running) openCopyJob(unknownJob(request.cardKey));
}

async function onStartClick() {
  await flushGrouping();
  if (startBlocker()) return;
  if (multiMode()) {
    startCopy(groupedRequest());
    return;
  }
  const unknown = state.scan.preview ? state.scan.preview.unknown.count : 0;
  startCopy({
    cardKey: state.selectedKey,
    project: $('project').value,
    date: $('date').value,
    append: !!(state.preview && state.preview.exists && state.existsChoice === 'append'),
    unknownPolicy: unknown > 0 ? state.unknownChoice : 'copy',
    scope: startScope(),
    structure: structureRequest(),
  });
}

function setRunning(running) {
  state.running = running;
  // 任务的那张卡显示的是专注视图；别的卡照常可以看、可以先填好，只是不能开始。
  for (const id of ['btn-change-root', 'btn-root-menu', 'btn-add-manual', 'copy-empty-add', 'btn-settings']) $(id).disabled = running;
  if (running) setRootMenu(false);
  renderCards();
}

function setResult(variant, title) {
  $('progress-box').classList.add('hidden');
  $('result-box').classList.remove('hidden');
  $('job-actions').classList.add('hidden');
  $('result-actions').classList.remove('hidden');
  $('job-scroll').scrollTop = 0;
  const ic = $('result-icon');
  ic.className = `res-icon ${variant}`;
  setIcon(ic, { ok: 'check', fail: 'x', warn: 'warn', neutral: 'stop' }[variant]);
  $('result-title').textContent = title;
  $('result-summary').replaceChildren();
  $('result-failures').replaceChildren();
  renderResultExcluded([]);
  renderResultFolders(null);
  for (const id of ['btn-retry', 'btn-clear', 'btn-eject', 'btn-manifest', 'btn-open-folder']) $(id).classList.add('hidden');
  state.retryOffered = false;
  updateRetryButton();
}

function tile(label, value, cls) {
  // DOM 顺序「标签 数字」（文字可读、可检索），视觉上数字在上。
  return el('div', { class: 'tile' + (cls ? ` ${cls}` : '') },
    el('span', { class: 'tile-label' }, label), ' ', el('span', { class: 'tile-num' }, value));
}

function failureItem(x, skip) {
  return el('li', { class: skip ? 'skip' : null },
    el('span', { class: 'mono' }, x.source), el('span', { class: 'reason' }, x.reason));
}

/** 分成多个文件夹时按文件夹查看结果。 */
function renderResultFolders(report) {
  const box = $('result-folders');
  const targets = report && report.targets.length > 1 ? report.targets : [];
  box.classList.toggle('hidden', !targets.length);
  box.replaceChildren(...targets.map((t, index) => {
    const failures = report.failures.filter((x) => x.target === index);
    const ok = !t.failed && t.verified_files === t.files;
    const details = el('details', {}, el('summary', {}, T('result.folder.files', { count: t.file_list.length })));
    details.addEventListener('toggle', () => {
      if (details.open && !details.querySelector('ul')) {
        const ul = el('ul', { class: 'file-list' });
        renderFileList(ul, t.file_list.map((source) => ({ source })), () => '');
        details.append(ul);
      }
    });
    return el('div', { class: `result-folder ${ok ? 'good' : 'bad'}` },
      el('p', { class: 'mono' }, t.path),
      el('p', { class: 'num' }, T('result.folder.summary', { files: t.files, size: bytes(t.bytes), verified: t.verified_files, failed: failures.length })),
      failures.length ? el('ul', { class: 'failures' }, ...failures.map((x) => failureItem(x))) : null,
      details);
  }));
}

function onImportFinished(f) {
  if (state.starting) state.finishedEarly = true;
  const cardKey = copyJob.running ? copyJob.cardKey : state.startingCard;
  const mine = state.selectedKey == null || state.selectedKey === cardKey;
  finishJob('copy', cardKey);
  if (f.cancelled && !(f.discard && f.discard.kept.length)) {
    // 都删干净了：直接回到设置界面，一条提示说明结果。
    const d = f.discard;
    closeJob();
    setRunning(false);
    notify(d && d.deleted_files ? T('cancel.done', { count: d.deleted_files, size: bytes(d.deleted_bytes) }) : T('cancel.done_none'));
    invalidatePreview();
    if (grouping.view) loadGrouping();
    return;
  }
  if (f.report) {
    state.lastSessionId = f.report.session_id;
    state.lastTargets = f.report.targets.map((t) => t.path);
    state.resultCardKey = cardKey;
  }
  // 结果区记住怎么画，换语言时重画（clearing.js 的清卡结果同样）。
  state.result = () => renderImportResult(f);
  state.result();
  setRunning(false);
  if (!mine) notify(T('job.finished_elsewhere', { card: [copyJob.root, copyJob.label].filter(Boolean).join(' ') }));
  // 目标文件夹刚被创建，旧的预览已过期：刷新完成前不允许再次开始。
  invalidatePreview();
  if (mine) grouping.appendFor = {};
  if (grouping.view) loadGrouping();
}

/** 取消后没有删掉的文件：为什么留着，由用户自己处理。 */
function renderDiscardResult(d) {
  setResult('warn', T('cancel.kept_title', { count: d.kept.length }));
  $('result-summary').append(
    el('p', { class: 'res-text' }, d.deleted_files
      ? T('cancel.done', { count: d.deleted_files, size: bytes(d.deleted_bytes) }) : T('cancel.done_none')),
    el('p', { class: 'res-text' }, T('cancel.kept_note')));
  for (const x of d.kept.slice(0, FILE_LIST_MAX)) $('result-failures').append(failureItem({ source: x.path, reason: x.reason }, true));
  if (d.kept.length > FILE_LIST_MAX) {
    $('result-failures').append(el('li', { class: 'skip' }, el('span', { class: 'reason' }, T('list.more', { count: d.kept.length - FILE_LIST_MAX }))));
  }
}

/** 拷贝结果区（只画，不改别的状态）。 */
function renderImportResult(f) {
  const summary = $('result-summary');

  if (f.cancelled) {
    renderDiscardResult(f.discard);
  } else if (f.error) {
    setResult('warn', T('result.aborted'));
    summary.append(el('p', { class: 'res-text error' }, f.error), el('p', { class: 'res-text' }, T('result.aborted_note')));
  } else if (f.report) {
    const r = f.report;
    if (r.all_verified) setResult('ok', T('result.all_verified'));
    else setResult('fail', T('result.verify_failed', { count: r.failures.length }));
    summary.append(
      el('p', {}, T('result.total', { count: r.source_files, size: bytes(r.source_bytes) })),
      el('div', { class: 'tiles' },
        tile(T('result.tile.copied'), r.copied),
        tile(T('result.tile.identical'), r.skipped_identical),
        tile(T('result.tile.resumed'), r.resumed),
        tile(T('result.tile.already'), r.already_verified),
        tile(T('result.tile.verified', { total: r.source_files }), r.verified_files, r.all_verified ? 'good' : 'bad')),
      r.targets.length > 1
        ? el('p', { class: 'res-where' }, T('result.folder.saved', { count: r.targets.length }))
        : el('p', { class: 'res-where' }, T('result.saved_in'), el('span', { class: 'mono' }, r.project_dir)));
    renderResultFolders(r);
    renderResultExcluded(r.excluded || []);
    for (const id of ['btn-manifest', 'btn-open-folder']) $(id).classList.toggle('hidden', !r.session_id);
    if (r.all_verified) {
      // 校验全部通过才在这里给「清卡」入口（能清哪些由后端按整张卡判断）。
      $('btn-clear').classList.remove('hidden');
    } else {
      // 多文件夹时失败项列在各自的文件夹下面。
      if (r.targets.length <= 1) for (const x of r.failures) $('result-failures').append(failureItem(x));
      state.retryOffered = true;
      updateRetryButton();
    }
  } else {
    setResult('warn', T('result.unfinished'));
  }
}

// ---------- 日志面板 ----------

const LOG_MAX = 1000;

function appendLog(log) {
  if (log.seq <= state.maxLogSeq) return; // 去重
  state.maxLogSeq = log.seq;
  const box = $('log');
  box.append(el('div', { class: log.level },
    el('span', { class: 't' }, log.time),
    el('span', { class: 'lv' }, log.level),
    log.message));
  while (box.childElementCount > LOG_MAX) box.firstElementChild.remove();
  // 收起时：最新一行一直在变；新来的警告 / 错误记成未读，展开即清零（界面 v2）。
  $('log-last').replaceChildren(
    el('span', { class: 't' }, log.time),
    el('span', { class: `lv ${log.level}` }, log.level),
    log.message);
  $('log-last').title = log.message;
  if ($('log-panel').classList.contains('collapsed')) {
    if (log.level === 'WARN') logUnseen.warn += 1;
    if (log.level === 'ERROR') logUnseen.error += 1;
  }
  renderLogCount();
  if ($('log-follow').checked) box.scrollTop = box.scrollHeight;
}

/** 日志收起期间来的、还没看过的警告和错误条数。 */
const logUnseen = { warn: 0, error: 0 };

function renderLogCount() {
  const n = $('log').childElementCount;
  $('log-count').textContent = n ? T('log.count', { count: n }) : '';
  $('log-warn').textContent = logUnseen.warn ? T('log.unseen_warn', { count: logUnseen.warn }) : '';
  $('log-warn').classList.toggle('hidden', !logUnseen.warn);
  $('log-error').textContent = logUnseen.error ? T('log.unseen_error', { count: logUnseen.error }) : '';
  $('log-error').classList.toggle('hidden', !logUnseen.error);
}

/** 日志高度：可拖动到 96 px – 35% 窗口高（界面 v2）。 */
const LOG_MIN_H = 96;
const logMaxHeight = () => Math.round(window.innerHeight * 0.35);

function bindLogPanel() {
  const panel = $('log-panel');
  const remember = (k, v) => { try { localStorage.setItem(k, v); } catch { /* 无存储时忽略 */ } };
  const recall = (k) => { try { return localStorage.getItem(k); } catch { return null; } };

  const setCollapsed = (on) => {
    panel.classList.toggle('collapsed', on);
    $('log-toggle').setAttribute('aria-expanded', String(!on));
    remember('cardcopy.log.collapsed', on ? '1' : '0');
    if (!on) {
      logUnseen.warn = 0;
      logUnseen.error = 0;
      renderLogCount();
      if ($('log-follow').checked) $('log').scrollTop = $('log').scrollHeight;
    }
  };
  $('log-toggle').addEventListener('click', () => setCollapsed(!panel.classList.contains('collapsed')));
  // 默认收起（界面 v2）；用户展开过就记住。
  setCollapsed(recall('cardcopy.log.collapsed') !== '0');

  const h = parseInt(recall('cardcopy.log.height'), 10);
  if (h > 0) panel.style.setProperty('--log-h', `${Math.max(LOG_MIN_H, h)}px`);
  $('log-resizer').addEventListener('pointerdown', (e) => {
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const move = (ev) => {
      const height = Math.round(Math.min(logMaxHeight(), Math.max(LOG_MIN_H, window.innerHeight - ev.clientY)));
      panel.style.setProperty('--log-h', `${height}px`);
    };
    const up = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', up);
      remember('cardcopy.log.height', String(panel.offsetHeight));
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', up);
  });
  $('log-follow').addEventListener('change', () => {
    if ($('log-follow').checked) $('log').scrollTop = $('log').scrollHeight;
  });
}

// ---------- 启动 ----------

function hydrateIcons() {
  for (const n of document.querySelectorAll('[data-icon]')) n.replaceChildren(icon(n.dataset.icon));
}

/**
 * 不能用 data-i18n-label 的提示文字（按钮自己有文字，aria-label 会盖掉它）：启动和换语言时填。
 * 「手动添加素材卡…」的长说明不再常驻侧栏，有卡时作为按钮的提示（没卡时侧栏的空状态里照常显示）。
 */
function applyLayoutLabels() {
  $('btn-add-manual').title = T('sidebar.add_hint');
  $('copy-empty-add').title = T('sidebar.add_hint');
}

function bindKeys() {
  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    if (flowEditor.mode) escapeFlowEditor();
    else if (cancelDialog.open) backFromCancel();
    else if (!$('clear-modal').classList.contains('hidden')) closeClear();
    else if (!$('settings').classList.contains('hidden')) closeSettings();
  });
}

async function main() {
  hydrateIcons();
  // 先订阅事件，再取初始状态，避免中间的变化丢失。
  await api.on('log', appendLog);
  await api.on('cards-changed', setCards);
  await api.on('import-event', onImportEvent);
  await api.on('import-finished', onImportFinished);
  await api.on('clear-progress', onClearProgress);
  await api.on('clear-finished', onClearFinished);
  await api.on('classification-changed', onClassificationChanged);
  await api.on('verify-progress', onVerifyProgress);
  await api.on('verify-finished', onVerifyFinished);
  await api.on('index-status', onIndexStatus);
  await api.on('storage-changed', applyStorage);
  await bindCull();

  const init = await api.initState();
  I18N.setLanguage(init.language);
  I18N.apply();
  renderSortOptions(); // bindCull 在知道语言之前就建好了
  for (const log of await api.recentLogs()) appendLog(log);

  $('version').textContent = `v${init.version}`;
  state.defaultRoot = init.default_root;
  state.today = init.today;
  $('date').value = init.today;
  storageUi.dto = init.storage;
  bindStructure(); // setCards 就要画结构了
  await loadStructureSettings();
  renderRoot();
  renderStorageCurrent();
  setCards(init.cards);
  setRunning(init.job_running);
  await bindTaskbar(init.job_running);
  // 页面是在拷贝进行中载入的：从后端的概况恢复。
  if (init.copy) {
    if (state.cards.some((c) => c.key === init.copy.card_key)) state.selectedKey = init.copy.card_key;
    openCopyJob(init.copy);
  }

  bindStorage();
  $('btn-change-root').addEventListener('click', () => { setRootMenu(false); chooseRoot(null); });
  $('btn-first-root').addEventListener('click', () => chooseRoot($('first-run-error')));
  $('btn-add-manual').addEventListener('click', addManualCard);
  $('copy-empty-add').addEventListener('click', addManualCard);
  $('card-info-toggle').addEventListener('click', () => {
    state.cardInfoOpen = !state.cardInfoOpen;
    renderCardInfoToggle();
  });
  applyLayoutLabels();
  $('notice-close').addEventListener('click', () => $('notice').classList.add('hidden'));
  bindSettings();
  bindClear();
  bindLogPanel();
  bindKeys();
  $('project').addEventListener('input', updatePreview);
  $('date').addEventListener('input', () => { state.dateTouched = true; renderDateNote(); updateStartButton(); updatePreview(); });
  $('btn-today').addEventListener('click', () => { state.dateTouched = true; $('date').value = state.today; renderDateNote(); updateStartButton(); updatePreview(); });
  bindGrouping();
  bindBackup();
  bindScope();
  for (const r of document.querySelectorAll('input[name=exists]')) r.addEventListener('change', onExistsChoice);
  $('btn-start').addEventListener('click', onStartClick);
  for (const r of document.querySelectorAll('input[name=unknown]')) {
    r.addEventListener('change', () => { if (r.checked) { state.unknownChoice = r.value; renderScan(); loadGrouping(); } });
  }
  $('btn-manifest').addEventListener('click', () => revealManifest(state.lastSessionId));
  $('btn-open-folder').addEventListener('click', () => api.revealCopyFolder(state.lastSessionId).catch((e) => notify(String(e), 'error')));
  bindCopying();
  $('btn-retry').addEventListener('click', async () => {
    const request = state.lastRequest.grouped
      ? await groupedRetry(state.lastRequest, state.lastTargets)
      : { ...state.lastRequest, append: true };
    // 重试时分类结果已经更新过：带上现在这一版。
    if (request) startCopy({ ...request, scope: startScope() });
  });
  updatePreview();
  window.cardcopyReadyAt = Date.now(); // 性能走查用：到这里可以操作了
  document.dispatchEvent(new Event('cardcopy:ready'));
}

main().catch((e) => {
  I18N.apply(); // 没取到语言时按默认语言给静态文字填字
  document.body.prepend(el('p', { class: 'form-error' }, T('app.init_failed', { error: String(e) })));
});
