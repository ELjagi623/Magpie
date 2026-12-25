// 存储位置与预设（第二轮 P6）：侧边栏根目录旁的 ▾ 下拉（两下切换）、当前位置的状态行、
// 设置页里的预设管理。能不能写入由后端决定，这里只照着 StorageDto 画。
'use strict';

const storageUi = { dto: { current: null, presets: [] }, menuOpen: false, armedDelete: null };

/** 开始按钮为什么现在点不了（存储位置接不上）；可以时返回 null。 */
function storageBlocker() {
  const c = storageUi.dto.current;
  if (!c || c.state === 'connected') return null;
  return T(`storage.blocker.${c.state}`, { name: c.name, reason: c.reason || '' });
}

function storageStateText(item) {
  if (item.state === 'connected') {
    return item.free_bytes == null
      ? T('storage.state.connected')
      : T('storage.state.connected_free', { free: bytes(item.free_bytes) });
  }
  return T(`storage.state.${item.state}_why`, { reason: item.reason || '' });
}

/** 下拉里放不下长路径时省掉中间：开头的盘符和末尾的文件夹名最有用（完整路径在提示里）。 */
function shortPath(path) {
  return path.length <= 64 ? path : `${path.slice(0, 20)}…${path.slice(-42)}`;
}

/** 后端给了新的状态（轮询事件或某个命令的返回值）。 */
function applyStorage(dto) {
  const key = (c) => (c ? `${c.preset_id}|${c.path}|${c.state}` : '');
  const moved = key(dto.current) !== key(storageUi.dto.current);
  storageUi.dto = dto;
  state.defaultRoot = dto.current ? dto.current.path : null;
  renderRoot();
  renderStorageCurrent();
  if (storageUi.menuOpen) renderRootMenu();
  if (!$('settings').classList.contains('hidden')) renderPresets();
  if (moved) {
    updatePreview();
    if (grouping.view) loadGrouping(); // 分组里的目标路径跟着根目录变
  }
  updateStartButton();
  cullOnStorage(); // 选片的根目录可能跟着变
}

/** 根目录控件上的预设名和「接不上」的说明。 */
function renderStorageCurrent() {
  const c = storageUi.dto.current;
  const name = $('root-name');
  const isPreset = !!c && c.kind === 'preset';
  name.classList.toggle('hidden', !isPreset);
  name.textContent = isPreset ? c.name : '';
  // 存储根目录和它的状态始终可见（界面 v2：已连接时也显示剩余空间）；没设根目录时不显示。
  const line = $('root-state');
  const bad = !!c && c.state !== 'connected';
  line.classList.toggle('hidden', !c);
  line.classList.toggle('bad', bad);
  line.dataset.state = c ? c.state : '';
  line.replaceChildren(...(c ? [el('span', { class: 'state-dot', 'aria-hidden': 'true' }), el('span', { class: 'state-text' }, storageStateText(c))] : []));
  line.title = c ? storageStateText(c) : '';
  $('root-path').classList.toggle('offline', bad);
}

function setRootMenu(open) {
  storageUi.menuOpen = open;
  $('root-menu').classList.toggle('hidden', !open);
  $('btn-root-menu').setAttribute('aria-expanded', String(open));
}

function renderRootMenu() {
  const list = $('root-menu-list');
  const { presets, current } = storageUi.dto;
  list.replaceChildren();
  if (!presets.length) list.append(el('p', { class: 'root-menu-empty' }, T('storage.menu.empty')));
  for (const p of presets) {
    const item = el('button', {
      class: `root-menu-item${p.selected ? ' selected' : ''}`,
      type: 'button',
      role: 'menuitemradio',
      'aria-checked': String(p.selected),
      'data-preset': p.id,
      'data-state': p.state,
      title: p.path,
      onclick: () => selectPreset(p.id),
    },
    el('span', { class: 'root-menu-check' }, p.selected ? icon('check') : null),
    el('span', { class: 'root-menu-texts' },
      el('span', { class: 'root-menu-name' }, p.name),
      el('span', { class: 'root-menu-path mono' }, shortPath(p.path)),
      el('span', { class: 'root-menu-state' }, storageStateText(p))));
    // 没接上或说不清的不能选。
    item.disabled = p.state !== 'connected';
    list.append(item);
  }
  const other = $('btn-change-root');
  other.classList.toggle('selected', !!current && current.kind === 'custom');
}

async function openRootMenu() {
  if (storageUi.menuOpen) {
    setRootMenu(false);
    return;
  }
  renderRootMenu();
  setRootMenu(true);
  // 打开时当场查一次（剩余空间、刚插上的盘）。
  try {
    applyStorage(await api.getStorage());
  } catch (e) {
    notify(String(e), 'error');
  }
}

async function selectPreset(id) {
  setRootMenu(false);
  try {
    const dto = await api.selectStoragePreset(id);
    applyStorage(dto);
    if (dto.current) notify(T('storage.toast.selected', { name: dto.current.name }));
  } catch (e) {
    notify(String(e), 'error');
  }
}

async function refreshStorage() {
  try {
    applyStorage(await api.getStorage());
  } catch (e) {
    notify(String(e), 'error');
  }
}

// ---------- 设置页：预设管理（改动立即生效，不属于「保存」的草稿） ----------

async function presetAction(run) {
  try {
    const dto = await run();
    storageUi.armedDelete = null;
    $('set-preset-error').textContent = '';
    applyStorage(dto);
    return true;
  } catch (e) {
    $('set-preset-error').textContent = String(e);
    return false;
  }
}

function renderPresets() {
  const body = $('set-presets');
  // 正在改名时不重画，免得打到一半的字被轮询刷掉。
  if (body.contains(document.activeElement) && document.activeElement.tagName === 'INPUT') return;
  const { presets } = storageUi.dto;
  $('set-presets-empty').classList.toggle('hidden', presets.length > 0);
  body.replaceChildren();
  for (const p of presets) {
    const name = el('input', {
      type: 'text', class: 'preset-name', maxlength: '60', 'aria-label': T('storage.settings.name'),
    });
    name.value = p.name;
    const rename = () => {
      const next = name.value.trim();
      if (next && next !== p.name) presetAction(() => api.renameStoragePreset(p.id, next)).then((ok) => { if (!ok) name.value = p.name; });
      else name.value = p.name;
    };
    name.addEventListener('change', rename);
    name.addEventListener('keydown', (e) => { if (e.key === 'Enter') name.blur(); });
    const armed = storageUi.armedDelete === p.id;
    const remove = el('button', {
      class: `forget-btn preset-delete${armed ? ' armed' : ''}`,
      type: 'button',
      onclick: () => {
        // 两步确认：第一次点只说明后果。
        if (storageUi.armedDelete !== p.id) {
          storageUi.armedDelete = p.id;
          renderPresets();
          return;
        }
        presetAction(() => api.deleteStoragePreset(p.id));
      },
    }, T(armed ? 'storage.settings.delete_confirm' : 'storage.settings.delete'));
    const row = el('li', { class: 'preset-row', 'data-preset': p.id },
      el('div', { class: 'preset-main' },
        name,
        el('span', { class: 'preset-path mono', title: p.path }, p.path),
        el('span', { class: 'preset-state', 'data-state': p.state }, storageStateText(p))),
      remove);
    if (armed) row.append(el('p', { class: 'preset-warning' }, T('storage.settings.delete_note')));
    body.append(row);
  }
}

async function addPreset() {
  const input = $('set-preset-name');
  const path = await window.pickFolder(T('storage.settings.pick'));
  if (!path) return;
  // 没填名字时用文件夹名。
  const parts = path.split(/[\\/]+/).filter(Boolean);
  const name = input.value.trim() || parts[parts.length - 1] || path;
  if (await presetAction(() => api.addStoragePreset(name, path))) input.value = '';
}

function openPresetSettings() {
  storageUi.armedDelete = null;
  $('set-preset-error').textContent = '';
  $('set-preset-name').value = '';
  renderPresets();
  refreshStorage();
}

function bindStorage() {
  $('btn-root-menu').addEventListener('click', openRootMenu);
  document.addEventListener('click', (e) => {
    if (storageUi.menuOpen && !e.target.closest('.root-box')) setRootMenu(false);
  });
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && storageUi.menuOpen) setRootMenu(false); });
  $('set-preset-add').addEventListener('click', addPreset);
}
