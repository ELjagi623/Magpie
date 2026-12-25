// 备份对比与索引状态（第二轮 P4）。分类结果只在后端算和保存，这里只读取、显示。
// 依赖 app.js 里的 $ / el / bytes / notify / selectedCard / state 和 grouping.js 里的 grouping。
'use strict';

const CLASS_PAGE = 200; // 每次最多往页面里加这么多行

const backup = {
  sig: null,           // 哪张卡的哪次插卡、哪批文件
  cardKey: null,
  dto: null,
  error: null,
  seq: 0,
  open: new Set(),     // 展开了的分类
  groupingStatus: null,
  indexState: null,
  indexRoot: null,
};

// ---------- 取数据 ----------

/** 卡列表变了：选中的卡或它的内容变了就重新取。 */
function syncBackup() {
  const c = selectedCard();
  const sig = c && c.file_count != null ? `${c.key}|${c.card_session_id}|${c.file_count}|${c.files_bytes}` : null;
  if (sig === backup.sig) return;
  if (!c || backup.cardKey !== c.key) backup.open.clear();
  Object.assign(backup, { sig, cardKey: sig ? c.key : null, dto: null, error: null });
  renderBackupList();
  loadBackup();
}

async function loadBackup() {
  const key = backup.cardKey;
  const seq = ++backup.seq;
  if (!key) {
    renderBackup();
    return;
  }
  let dto = null;
  let error = null;
  try {
    dto = await api.getClassification(key);
  } catch (e) {
    error = String(e);
  }
  if (seq !== backup.seq || key !== backup.cardKey) return;
  const changed = listSignature(dto) !== listSignature(backup.dto) || !dto?.refreshing;
  backup.dto = dto;
  backup.error = error;
  renderBackup();
  if (changed) renderBackupList();
  renderScope();
  updateStartButton();
  syncScopeView();
}

function listSignature(dto) {
  return dto && dto.status === 'ready' ? JSON.stringify([dto.root, dto.categories]) : '';
}

function onClassificationChanged(event) {
  if (event.card_key === backup.cardKey) loadBackup();
  onClassesReadyForClear(event.card_key);
}

/** 素材信息读取状态变了（开始重新读取时后端会丢掉旧的分类结果）。 */
function onGroupingStatus(status) {
  if (status === backup.groupingStatus) return;
  backup.groupingStatus = status;
  if (backup.cardKey) loadBackup();
}

// ---------- 对比结果 ----------

function backupStatusText() {
  if (backup.error) return backup.error;
  const dto = backup.dto;
  if (!dto || dto.status === 'none') {
    if (grouping.status === 'running') return T('class.status.reading', { done: grouping.done, total: grouping.total });
    if (grouping.status === 'failed' || grouping.status === 'cancelled') return T('class.status.no_analysis');
    return T('class.status.waiting');
  }
  if (dto.status === 'running') return T('class.status.running');
  const text = T(dto.root ? 'class.status.ready' : 'class.status.no_root',
    { count: dto.total_files, size: bytes(dto.total_bytes), root: dto.root });
  return dto.refreshing ? `${text} ${T('class.status.refreshing')}` : text;
}

function renderBackup() {
  $('class-box').classList.toggle('hidden', !backup.cardKey);
  if (!backup.cardKey) return;
  $('class-status').textContent = backupStatusText();
  const dto = backup.dto;
  const ready = !!dto && dto.status === 'ready';
  $('class-incomplete').classList.toggle('hidden', !ready || dto.complete);
  const reasons = $('class-reasons');
  reasons.replaceChildren();
  if (ready) {
    for (const r of dto.incomplete) {
      reasons.append(el('li', { 'data-code': r.code }, r.detail ? `${r.message} (${r.detail})` : r.message));
    }
  }
  // 「已备份 ≠ 可以清卡」的说明常驻（界面 v2，安全规则 6.1）。
}

function renderBackupList() {
  const list = $('class-list');
  list.replaceChildren();
  const stack = $('class-stack');
  stack.replaceChildren();
  const dto = backup.dto;
  stack.classList.toggle('hidden', !dto || dto.status !== 'ready' || !dto.total_files);
  if (!dto || dto.status !== 'ready') return;
  // 各类按数量占宽的分段条（只是示意，数字在下面的列表里）。
  const total = dto.categories.reduce((n, c) => n + c.files, 0);
  for (const c of dto.categories) {
    if (c.files && total) stack.append(el('i', { 'data-category': c.code, style: `flex-grow:${c.files}` }));
  }
  for (const c of dto.categories) {
    const name = T(`class.category.${c.code}`);
    const head = [
      el('span', { class: 'class-swatch', 'aria-hidden': 'true' }),
      el('span', { class: 'class-name', title: name }, name),
      el('span', { class: 'class-count' }, T('class.count', { count: c.files, size: bytes(c.bytes) })),
    ];
    if (!c.files) {
      list.append(el('div', { class: 'class-row empty', 'data-category': c.code }, el('div', { class: 'class-head' }, ...head)));
      continue;
    }
    const body = el('div', { class: 'class-body' });
    const row = el('details', { class: 'class-row', 'data-category': c.code }, el('summary', {}, ...head), body);
    row.addEventListener('toggle', () => {
      if (row.open) {
        backup.open.add(c.code);
        if (!body.childElementCount) fillCategory(c, body);
      } else {
        backup.open.delete(c.code);
      }
    });
    list.append(row);
    if (backup.open.has(c.code)) row.open = true;
  }
}

/** 展开一类：先列匹配到的文件夹，再分页列文件。 */
async function fillCategory(category, body) {
  const files = el('ul', { class: 'class-files' });
  const more = el('button', { class: 'btn small hidden', type: 'button' });
  if (category.folders.length) {
    body.append(
      el('p', { class: 'class-subtitle' }, T('class.folders')),
      el('ul', { class: 'class-folders' }, ...category.folders.map((f) => el('li', {},
        el('span', { class: 'mono' }, f.path),
        el('span', { class: 'class-reason' }, T('class.folder_row', { count: f.files }))))));
  }
  body.append(files, more);
  const key = backup.cardKey;
  const append = async () => {
    more.disabled = true;
    let page;
    try {
      page = await api.getClassFiles(key, category.code, files.childElementCount, CLASS_PAGE);
    } catch (e) {
      // 结果刚好被丢掉（正在重新计算）时，新结果到了会重画。
      if (body.isConnected) body.append(el('p', { class: 'class-reason' }, String(e)));
      return;
    }
    if (!body.isConnected || key !== backup.cardKey) return;
    for (const f of page.files) {
      files.append(el('li', {},
        el('div', { class: 'class-file-head' }, el('span', { class: 'mono' }, f.rel), el('span', {}, bytes(f.size))),
        el('div', { class: 'class-reason' }, f.reason),
        ...f.matches.map((m) => el('div', { class: 'class-match' }, T('class.matches', { path: m })))));
    }
    const left = page.total - files.childElementCount;
    more.classList.toggle('hidden', left <= 0 || !page.files.length);
    more.disabled = false;
    more.textContent = T('class.more', { count: Math.min(left, CLASS_PAGE), total: page.total });
  };
  more.addEventListener('click', append);
  await append();
}

// ---------- 索引状态 ----------

function onIndexStatus(status) {
  const changed = status.state !== backup.indexState || status.root !== backup.indexRoot;
  backup.indexState = status.state;
  backup.indexRoot = status.root;
  renderIndex(status);
  // 换根目录时后端会马上丢掉旧结果。
  if (changed && backup.cardKey) loadBackup();
}

function renderIndex(status) {
  const state_ = status.state;
  const params = { files: status.files, pending: status.pending_folders, error: status.error };
  let text = '';
  if (state_ === 'opening') text = T('index.opening');
  else if (state_ === 'preparing') text = T(status.first_run ? 'index.preparing' : 'index.reconciling', params);
  else if (state_ === 'cancelled') text = T('index.cancelled');
  else if (state_ === 'unavailable') text = T('index.unavailable');
  else if (state_ === 'error') text = T('index.error', params);
  $('index-bar').classList.toggle('hidden', !text);
  $('index-bar').dataset.state = state_;
  $('index-text').textContent = text;
  $('index-cancel').classList.toggle('hidden', state_ !== 'preparing');
  $('index-resume').classList.toggle('hidden', state_ !== 'cancelled');
}

function bindBackup() {
  $('index-cancel').addEventListener('click', () => api.cancelIndex().catch((e) => notify(String(e), 'error')));
  $('index-resume').addEventListener('click', () => api.resumeIndex().catch((e) => notify(String(e), 'error')));
  api.indexStatus().then(onIndexStatus).catch(() => {});
}
