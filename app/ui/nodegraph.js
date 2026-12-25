// 文件夹结构的节点图：左边虚线框是素材卡，框里是文件类型；右边是文件夹树；箭头表示「这类文件写到这个文件夹」。
// 第 3 步（这次拷贝）和设置里的模板共用，都在全屏编辑器里（structure.js）。版式和走线在 graph-layout.js，
// 文件夹规则在 structure-rules.js。节点是普通 DOM，线是 SVG；不用第三方库。依赖 app.js 的 el / icon / SVG_NS。
//
// 操作：
// - 点一个类型（或框的标题：全部类型），再点一个文件夹，就连上；反过来先点文件夹也行。也可以从类型右边的圆点拖过去。
// - 点或右键箭头：移除，这类文件改存项目文件夹。每个类型始终有一条箭头，没有「不拷贝」的状态。
// - 拖动节点、框；拖空白处或滚轮平移，Ctrl + 滚轮缩放。位置不保存。
// - 文件夹：新建子文件夹、改名（也可双击）、删除。Ctrl + Z 撤销。
'use strict';

/**
 * @param host 空容器
 * @param on {
 *   describe(path, doc) → { sub, title }  文件夹节点第二行的说明,
 *   changed(doc)                          结构变了,
 *   hint(文字)                            该做什么 }
 *
 * 数据：doc = { folders: [路径], links: Map(键 → 路径), choice }。卡：{ id, title, sub, foot, types: [{ id, keys, tone, name, ext, extAll, sub }] }。
 */
function createNodeGraph(host, on) {
  const DRAG_PX = 5; // 移动超过这么多才算拖动，否则是点击
  const ZOOM = { fit: 0.75, min: 0.5, max: 1.4 };
  const MARGIN = 20;
  const G = GraphLayout;
  const R = StructureRules;

  const svg = (cls) => {
    const n = document.createElementNS(SVG_NS, 'svg');
    n.setAttribute('class', cls);
    n.setAttribute('aria-hidden', 'true');
    return n;
  };
  const cardLayer = el('div', { class: 'ng-layer' });
  const wires = svg('ng-wires');
  const folderLayer = el('div', { class: 'ng-layer' });
  const cut = el('span', { class: 'ng-cut hidden', 'aria-hidden': 'true' }, icon('x'));
  const world = el('div', { class: 'ng-world' }, cardLayer, wires, folderLayer, cut);
  host.classList.add('nodegraph');
  host.replaceChildren(world);

  let cards = [];
  let doc = { folders: [], links: new Map(), choice: null };
  let rootName = '';
  let cardAt = new Map(); // 框 id → { x, y }
  let folderAt = new Map(); // 文件夹路径 → { x, y }
  let moved = false; // 用户拖过节点：之后不再自动排版
  let rootAfter = null; // 自动排版时「项目文件夹」排在哪个一级子文件夹后面；null 为重新挑
  let view = { x: 0, y: 0, s: 1 };
  let viewMoved = false;
  let picked = null; // 先点的那个：{ types: [id], name } 或 { path }
  let hot = null; // 鼠标所在：{ type } / { path } / { type, path, wire: true }
  let editing = null; // 正在改名：{ path, fresh, problem }
  let press = null;
  let pointer = null; // 画布坐标，画跟着鼠标的线
  let undo = [];

  // ---------- 数据 ----------

  const width = () => host.clientWidth || 1200;
  const allTypes = () => cards.flatMap((c) => c.types);
  const typeById = (id) => allTypes().find((t) => t.id === id);
  const foldersOf = (t) => [...new Set(t.keys.map((k) => doc.links.get(k) ?? ''))];
  const folderName = (path) => (path === '' ? rootName : R.nameOf(path));
  const paths = () => ['', ...R.treeOrder(doc.folders)];
  const inboundTo = (path) => allTypes().filter((t) => foldersOf(t).includes(path)).length;

  function cardRects() {
    const m = G.metrics(width());
    return new Map(cards.map((c) => [c.id, { ...cardAt.get(c.id), w: m.cardW, h: G.cardHeight({ types: c.types.length, foot: c.foot }) }]));
  }
  function folderRects() {
    const m = G.metrics(width());
    return new Map(paths().map((f) => [f, { ...folderAt.get(f), w: m.nodeW, h: G.nodeHeight(inboundTo(f)) }]));
  }

  const snapshot = () => ({
    doc: { ...doc, folders: [...doc.folders], links: new Map(doc.links) }, cardAt: new Map(cardAt), folderAt: new Map(folderAt), moved, rootAfter,
  });

  /** 改结构：先记下现在的样子（撤销用），改完重新排版（没拖过节点时）或只安排新节点。 */
  function edit(run, { choice = 'custom', remember = true } = {}) {
    if (remember) undo.push(snapshot());
    run();
    doc.choice = choice;
    picked = null;
    hot = null;
    settle();
    render();
    on.changed(doc);
  }

  function place(fresh = false) {
    if (fresh || (rootAfter && !doc.folders.includes(rootAfter))) rootAfter = null;
    const at = G.layout({
      cards: cards.map((c) => ({ id: c.id, types: c.types.length, foot: c.foot })), folders: paths().slice(1), links: allTypes().flatMap(foldersOf), rootAfter, width: width(),
    });
    cardAt = at.cards;
    folderAt = at.folders;
    rootAfter = at.rootAfter;
  }
  function settle() {
    if (!moved) {
      place();
      return;
    }
    folderAt = new Map([...folderAt].filter(([f]) => f === '' || doc.folders.includes(f)));
    for (const f of paths()) {
      if (folderAt.has(f)) continue;
      const known = [...folderAt.keys()].map((k) => ({ ...folderAt.get(k), w: G.metrics(width()).nodeW, h: G.nodeHeight(inboundTo(k)) }));
      const up = R.parentOf(f);
      const parent = { ...folderAt.get(up), w: G.metrics(width()).nodeW, h: G.nodeHeight(inboundTo(up)) };
      folderAt.set(f, G.placeNew([...known, ...cardRects().values()], parent, width()));
    }
  }

  // ---------- 操作 ----------

  function connect(typeIds, path) {
    const types = typeIds.map(typeById).filter(Boolean);
    if (types.every((t) => foldersOf(t).every((f) => f === path))) {
      picked = null;
      render();
      return;
    }
    edit(() => { for (const t of types) for (const k of t.keys) doc.links.set(k, path); });
  }

  /** 移除箭头：从这个文件夹改存项目文件夹。 */
  function disconnect(id, path) {
    const t = typeById(id);
    if (!t || path === '') return;
    edit(() => { for (const k of t.keys) if ((doc.links.get(k) ?? '') === path) doc.links.set(k, ''); });
  }

  function reshape({ folders, map }) {
    const next = new Map();
    for (const [f, at] of folderAt) if (f === '' || map(f) !== '') next.set(map(f), at);
    folderAt = next;
    if (rootAfter) rootAfter = map(rootAfter) || null;
    doc.folders = folders;
    doc.links = new Map([...doc.links].map(([k, f]) => [k, map(f)]));
  }

  function addFolder(parent) {
    let path;
    edit(() => { path = R.ensure(doc.folders, [parent, R.freeName(doc.folders, parent, T('structure.new_folder'))].filter(Boolean).join('/')); });
    startRename(path, true);
    if (!viewMoved) fit();
    reveal(path);
  }
  const removeFolder = (path) => edit(() => reshape(R.remove(doc.folders, path)));

  function startRename(path, fresh = false) {
    editing = { path, fresh, problem: null };
    picked = null;
    render();
  }

  /** 结束改名。名字不能用时留在输入框里并写明原因，返回 false。 */
  function finishRename(save = true) {
    if (!editing) return true;
    const { path, fresh } = editing;
    const input = folderLayer.querySelector('.ng-name');
    const value = input ? input.value : R.nameOf(path);
    if (save && value !== R.nameOf(path)) {
      const problem = R.nameProblem(doc.folders, path, value);
      if (problem) {
        editing.problem = problem;
        input.classList.add('bad');
        input.setAttribute('aria-invalid', 'true');
        const note = folderLayer.querySelector('.ng-problem');
        note.textContent = T(`structure.graph.${problem}`);
        note.classList.remove('hidden');
        input.focus({ preventScroll: true });
        return false;
      }
      editing = null;
      // 刚新建的：新建和起名算一步，一次撤销。
      edit(() => reshape(R.rename(doc.folders, path, value)), { remember: !fresh });
      return true;
    }
    editing = null;
    render();
    return true;
  }

  /** 按下节点上的按钮时可能正在给（它的上级）改名：先收尾，再按改过的路径执行。 */
  function afterRename(path, run) {
    const before = editing && editing.path;
    const value = before && folderLayer.querySelector('.ng-name')?.value;
    if (!finishRename()) return;
    const known = doc.folders.includes(path) || path === '';
    run(known ? path : [R.parentOf(before), R.cleanName(value)].filter(Boolean).join('/') + path.slice(before.length));
  }

  function pickTypes(types, name) {
    if (picked && picked.path != null) {
      connect(types, picked.path);
      return;
    }
    const again = picked && picked.types.join() === types.join();
    picked = again ? null : { types, name };
    render();
  }
  function pickFolder(path) {
    if (picked && picked.types) {
      connect(picked.types, path);
      return;
    }
    picked = picked && picked.path === path ? null : { path };
    render();
  }

  // ---------- 画 ----------

  function typeRow(t) {
    const on_ = picked && picked.types && picked.types.includes(t.id);
    return el('div', {
      class: `ng-type ng-tone-${t.tone}${on_ ? ' picked' : ''}`, 'data-type': t.id, tabindex: '0', role: 'button', 'aria-pressed': String(!!on_),
      'aria-label': `${t.name}: ${foldersOf(t).map((f) => (f ? f.replaceAll('/', ' / ') : rootName)).join(', ')}`, title: t.extAll,
    },
    el('span', { class: 'ng-line' }, el('b', {}, t.name), t.ext ? el('span', { class: 'ng-ext ellipsis' }, t.ext) : null),
    el('span', { class: 'ng-sub num ellipsis' }, t.sub),
    el('span', { class: 'ng-port', 'data-port': t.id }));
  }

  function cardNode(c) {
    const all = c.types.map((t) => t.id);
    const on_ = picked && picked.types && picked.types.join() === all.join();
    return el('div', { class: `ng-card${picked && picked.path != null ? ' wanted' : ''}`, 'data-card': c.id, role: 'group', 'aria-label': c.title },
      el('div', { class: `ng-card-head${on_ ? ' picked' : ''}`, 'data-all': c.id, tabindex: '0', role: 'button', title: T('structure.card_all') },
        icon('sd'), el('b', { class: 'ellipsis' }, c.title), c.sub ? el('span', { class: 'ng-sub num' }, c.sub) : null),
      ...c.types.map(typeRow),
      c.foot ? el('p', { class: 'ng-foot' }, c.foot) : null);
  }

  function tool(key, name, folder, run) {
    const text = T(key, { folder });
    return el('button', { type: 'button', class: 'ng-tool', 'data-tool': name, 'aria-label': text, title: text, onclick: run },
      icon({ add: 'plus', rename: 'pencil', remove: 'trash' }[name]));
  }

  function folderNode(path) {
    const root = path === '';
    const name = folderName(path);
    const { sub, title } = on.describe(path, doc);
    const edited = editing && editing.path === path;
    const n = inboundTo(path);
    const cls = ['ng-folder', root ? 'root' : '', n ? '' : 'empty', picked && picked.path === path ? 'picked' : '', picked && picked.types ? 'wanted' : ''];
    const node = el('div', { class: cls.filter(Boolean).join(' '), 'data-path': path, tabindex: '0', role: 'group', 'aria-label': `${name}: ${sub}` },
      el('div', { class: 'ng-head' }, icon('folder'),
        edited ? nameInput(path) : el('b', { class: 'ellipsis', title: name }, name),
        root || edited ? null : tool('structure.graph.rename', 'rename', name, () => afterRename(path, startRename)),
        root || edited ? null : tool('structure.graph.remove', 'remove', name, () => afterRename(path, removeFolder))),
      edited ? el('span', { class: 'ng-problem hidden', role: 'alert' }) : null,
      el('span', { class: 'ng-sub num ellipsis', title: title || sub }, sub),
      R.canAdd(doc.folders, path) ? tool('structure.graph.add', 'add', name, () => afterRename(path, addFolder)) : null);
    return node;
  }

  function nameInput(path) {
    const input = el('input', { type: 'text', class: 'ng-name', maxlength: '100', spellcheck: 'false', autocomplete: 'off', 'aria-label': T('structure.graph.name') });
    input.value = R.nameOf(path);
    input.addEventListener('keydown', (e) => {
      if (e.isComposing || (e.key !== 'Enter' && e.key !== 'Escape')) return;
      e.preventDefault();
      e.stopPropagation(); // Esc 只取消改名，不离开编辑器
      finishRename(e.key === 'Enter');
    });
    input.addEventListener('blur', (e) => {
      if (e.relatedTarget && e.relatedTarget.closest('.ng-tool')) return; // 由按钮自己收尾
      // 重画时输入框被移走也会触发 blur；切到别的窗口时不结束。
      if (input.isConnected && document.hasFocus() && editing && editing.path === path) finishRename();
    });
    return input;
  }

  const setBox = (node, r) => {
    node.style.left = `${r.x}px`;
    node.style.top = `${r.y}px`;
    node.style.width = `${r.w}px`;
    node.style.height = `${r.h}px`;
  };
  const cardEl = (id) => [...cardLayer.children].find((n) => n.dataset.card === id);
  const folderEl = (path) => [...folderLayer.children].find((n) => n.dataset.path === path);

  function render() {
    // 重画后焦点回到同一个控件上。
    const active = host.contains(document.activeElement) ? document.activeElement : null;
    const focus = active && { type: active.dataset.type, all: active.dataset.all, path: active.closest('.ng-folder')?.dataset.path, tool: active.dataset.tool };
    editing = editing && doc.folders.includes(editing.path) ? editing : null;
    cardLayer.replaceChildren(...cards.map(cardNode));
    folderLayer.replaceChildren(...paths().map(folderNode));
    host.classList.toggle('picking', !!picked);
    arrange();
    hint();
    const input = folderLayer.querySelector('.ng-name');
    if (input) {
      input.focus({ preventScroll: true });
      input.select();
    } else if (focus) {
      const node = focus.type != null ? [...cardLayer.querySelectorAll('.ng-type')].find((n) => n.dataset.type === focus.type)
        : focus.all != null ? [...cardLayer.querySelectorAll('.ng-card-head')].find((n) => n.dataset.all === focus.all)
          : focus.path != null ? folderEl(focus.path) : null;
      const control = node && focus.tool ? node.querySelector(`[data-tool="${focus.tool}"]`) || node : node;
      if (control) control.focus({ preventScroll: true });
    }
  }

  /** 只更新位置和线（拖动时每次移动都调用）。 */
  function arrange() {
    for (const [id, r] of cardRects()) setBox(cardEl(id), r);
    for (const [f, r] of folderRects()) setBox(folderEl(f), r);
    draw();
  }

  function shape(cls, d, data = {}) {
    const p = document.createElementNS(SVG_NS, 'path');
    p.setAttribute('class', cls);
    p.setAttribute('d', d);
    Object.assign(p.dataset, data);
    return p;
  }

  const isHot = (id, path) => !!hot && (hot.type == null || hot.type === id) && (hot.path == null || hot.path === path);

  function draw() {
    const cr = cardRects();
    const fr = folderRects();
    const w = width();
    const shapes = doc.folders.map((f) => shape('ng-branch', G.branch(fr.get(R.parentOf(f)), fr.get(f))));

    const links = [];
    for (const c of cards) c.types.forEach((t, i) => { for (const f of foldersOf(t)) links.push({ t, f, a: G.typePort(cr.get(c.id), i) }); });
    for (const f of paths()) {
      const into = links.filter((l) => l.f === f).sort((x, y) => x.a.y - y.a.y || x.a.x - y.a.x);
      into.forEach((l, i) => { l.b = G.folderPort(fr.get(f), i, into.length); });
    }
    // 指着的画在最上面，其余的淡下去。
    const lit = links.some((l) => isHot(l.t.id, l.f));
    links.sort((x, y) => isHot(x.t.id, x.f) - isHot(y.t.id, y.f));
    for (const { t, f, a, b } of links) {
      const cls = `ng-tone-${t.tone}${lit ? (isHot(t.id, f) ? ' hot' : ' dim') : ''}`;
      shapes.push(shape(`ng-wire ${cls}`, G.arrow(a, b, w)), shape(`ng-tip ${cls}`, G.arrowHead(b)));
    }
    for (const { t, f, a, b } of links) if (f !== '') shapes.push(shape('ng-hit', G.arrow(a, b, w), { wire: t.id, to: f }));

    // 正在连：线跟着鼠标。
    if (pointer && (press?.kind === 'port' || picked)) {
      const from = press?.kind === 'port' ? [press.id] : picked.types;
      if (from) {
        for (const c of cards) {
          c.types.forEach((t, i) => {
            if (from.includes(t.id)) shapes.push(shape(`ng-wire ghost ng-tone-${t.tone}`, G.arrow(G.typePort(cr.get(c.id), i), pointer, w)));
          });
        }
      } else {
        const r = fr.get(picked.path);
        shapes.push(shape('ng-wire ghost ng-tone-pick', G.arrow(pointer, G.folderPort(r, 0, 1), w)));
      }
    }
    wires.replaceChildren(...shapes);
    const armed = !!hot && !!hot.wire && !!pointer;
    cut.classList.toggle('hidden', !armed);
    if (armed) {
      cut.style.left = `${pointer.x}px`;
      cut.style.top = `${pointer.y}px`;
    }
  }

  function hint() {
    const name = (path) => folderName(path);
    if (press?.kind === 'port') on.hint(T('structure.hint.pick_folder', { source: typeById(press.id).name }));
    else if (picked && picked.types) on.hint(T('structure.hint.pick_folder', { source: picked.name }));
    else if (picked) on.hint(T('structure.hint.pick_type', { folder: name(picked.path) }));
    else if (hot && hot.wire) on.hint(T('structure.hint.cut', { source: typeById(hot.type).name }));
    else on.hint(T('structure.hint.idle'));
  }

  // ---------- 视图 ----------

  function applyView() {
    world.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.s})`;
    const step = 20 * view.s;
    host.style.backgroundSize = `${step}px ${step}px`;
    host.style.backgroundPosition = `${view.x}px ${view.y}px`;
  }
  function bounds() {
    const all = [...cardRects().values(), ...folderRects().values()];
    const x = Math.min(...all.map((r) => r.x));
    const y = Math.min(...all.map((r) => r.y));
    // 右边给「＋」按钮留位置。
    return { x, y, w: Math.max(...all.map((r) => r.x + r.w)) + 12 - x, h: Math.max(...all.map((r) => r.y + r.h)) - y };
  }
  function fit() {
    const b = bounds();
    const w = host.clientWidth - MARGIN * 2;
    const h = host.clientHeight - MARGIN * 2;
    if (w <= 0 || h <= 0) return;
    const s = Math.max(ZOOM.fit, Math.min(1, w / b.w, h / b.h));
    view = {
      s,
      x: MARGIN - b.x * s + Math.max(0, (w - b.w * s) / 2),
      y: MARGIN - b.y * s + Math.max(0, (h - b.h * s) * 0.4),
    };
    viewMoved = false;
    applyView();
  }
  /** 平移后至少留一部分内容在画面里。 */
  function pan(x, y) {
    const b = bounds();
    const keep = 90;
    const clamp = (v, from, size, room) => Math.min(room - keep - from * view.s, Math.max(keep - (from + size) * view.s, v));
    view.x = clamp(x, b.x, b.w, host.clientWidth);
    view.y = clamp(y, b.y, b.h, host.clientHeight);
    viewMoved = true;
    applyView();
  }
  /** 新节点在画面外时移进来。 */
  function reveal(path) {
    const r = folderRects().get(path);
    const over = (from, size, room) => {
      if (from < MARGIN) return MARGIN - from;
      return from + size > room - MARGIN ? room - MARGIN - from - size : 0;
    };
    const dx = over(view.x + r.x * view.s, (r.w + 12) * view.s, host.clientWidth);
    const dy = over(view.y + r.y * view.s, r.h * view.s, host.clientHeight);
    const byUser = viewMoved;
    if (dx || dy) pan(view.x + dx, view.y + dy);
    viewMoved = byUser;
  }
  const toWorld = (e) => {
    const box = host.getBoundingClientRect();
    return { x: (e.clientX - box.left - view.x) / view.s, y: (e.clientY - box.top - view.y) / view.s };
  };

  // ---------- 鼠标 ----------

  function targetAt(x, y) {
    const n = document.elementFromPoint(x, y);
    if (!n || !host.contains(n)) return { kind: 'none' };
    if (n.dataset.wire != null) return { kind: 'wire', id: n.dataset.wire, path: n.dataset.to };
    if (n.dataset.port != null) return { kind: 'port', id: n.dataset.port };
    if (n.closest('button, input')) return { kind: 'control' };
    const type = n.closest('.ng-type');
    const card = n.closest('.ng-card');
    if (type) return { kind: 'type', id: type.dataset.type, card: card.dataset.card };
    if (n.closest('.ng-card-head')) return { kind: 'all', card: card.dataset.card };
    if (card) return { kind: 'card', card: card.dataset.card };
    const folder = n.closest('.ng-folder');
    if (folder) return { kind: 'folder', path: folder.dataset.path };
    return { kind: 'blank' };
  }

  function setHot(next) {
    if (JSON.stringify(next) === JSON.stringify(hot)) return false;
    hot = next;
    hint();
    return true;
  }
  function hover(e) {
    const t = targetAt(e.clientX, e.clientY);
    if (picked) return setHot(null);
    if (t.kind === 'wire') return setHot({ type: t.id, path: t.path, wire: true });
    if (t.kind === 'type' || t.kind === 'port') return setHot({ type: t.id });
    return setHot(t.kind === 'folder' ? { path: t.path } : null);
  }
  const markDrop = (path) => { for (const n of folderLayer.children) n.classList.toggle('over', n.dataset.path === path); };

  host.addEventListener('pointerdown', (e) => {
    if ((e.button !== 0 && e.button !== 1) || press) return;
    // 正在改名时先收尾：名字不能用就停在输入框里。
    if (editing && !e.target.closest('.ng-name, .ng-tool') && !finishRename()) {
      e.preventDefault();
      return;
    }
    const t = targetAt(e.clientX, e.clientY);
    if (t.kind === 'control' || t.kind === 'none') return;
    if (e.button === 1) e.preventDefault();
    host.setPointerCapture(e.pointerId);
    press = { ...t, kind: e.button === 1 ? 'blank' : t.kind, pointerId: e.pointerId, sx: e.clientX, sy: e.clientY, view: { ...view }, moved: false };
  });

  host.addEventListener('pointermove', (e) => {
    pointer = toWorld(e);
    if (!press) {
      if (hover(e) || picked || (hot && hot.wire)) draw();
      return;
    }
    if (e.pointerId !== press.pointerId) return;
    const dx = e.clientX - press.sx;
    const dy = e.clientY - press.sy;
    if (!press.moved) {
      if (Math.hypot(dx, dy) < DRAG_PX) return;
      press.moved = true;
      hot = null;
      if (press.kind === 'port') {
        picked = null;
        host.classList.add('linking');
      } else if (press.card != null || press.kind === 'folder') {
        undo.push(snapshot());
        press.at = { ...(press.card != null ? cardAt.get(press.card) : folderAt.get(press.path)) };
        moved = true;
        (press.card != null ? cardEl(press.card) : folderEl(press.path)).style.zIndex = '1';
        host.classList.add('dragging');
      } else host.classList.add('panning');
      hint();
    }
    if (press.kind === 'port') {
      const t = targetAt(e.clientX, e.clientY);
      markDrop(t.kind === 'folder' ? t.path : null);
      draw();
    } else if (press.at) {
      const at = { x: press.at.x + dx / view.s, y: press.at.y + dy / view.s };
      if (press.card != null) cardAt.set(press.card, at);
      else folderAt.set(press.path, at);
      arrange();
    } else pan(press.view.x + dx, press.view.y + dy);
  });

  function release(e) {
    if (!press || e.pointerId !== press.pointerId) return;
    const p = press;
    press = null;
    host.classList.remove('linking', 'dragging', 'panning');
    if (e.type === 'pointercancel') {
      render();
      return;
    }
    if (p.moved) {
      if (p.kind === 'port') {
        const t = targetAt(e.clientX, e.clientY);
        markDrop(null);
        if (t.kind === 'folder') connect([p.id], t.path);
        else render();
      } else if (p.at) on.changed(doc);
      hint();
      return;
    }
    if (p.kind === 'wire') {
      if (e.button === 0) disconnect(p.id, p.path);
    } else if (p.kind === 'type' || p.kind === 'port') pickTypes([p.id], typeById(p.id).name);
    else if (p.kind === 'all') pickCard(p.card);
    else if (p.kind === 'folder') pickFolder(p.path);
    else cancel();
  }
  const pickCard = (id) => {
    const c = cards.find((x) => x.id === id);
    pickTypes(c.types.map((t) => t.id), c.title);
  };
  host.addEventListener('pointerup', release);
  host.addEventListener('pointercancel', release);
  host.addEventListener('pointerleave', () => {
    if (press) return;
    pointer = null;
    setHot(null);
    draw();
  });
  host.addEventListener('contextmenu', (e) => {
    if (e.target.closest('input')) return;
    e.preventDefault();
    const t = targetAt(e.clientX, e.clientY);
    if (t.kind === 'wire') disconnect(t.id, t.path);
    else cancel();
  });
  host.addEventListener('dblclick', (e) => {
    const t = targetAt(e.clientX, e.clientY);
    if (t.kind === 'folder' && t.path !== '' && !editing) startRename(t.path);
  });
  host.addEventListener('wheel', (e) => {
    e.preventDefault();
    if (e.ctrlKey) {
      const s = Math.min(ZOOM.max, Math.max(ZOOM.min, view.s * Math.exp(-e.deltaY / 500)));
      const at = toWorld(e);
      view.s = s;
      const box = host.getBoundingClientRect();
      pan(e.clientX - box.left - at.x * s, e.clientY - box.top - at.y * s);
    } else {
      const [dx, dy] = e.shiftKey && !e.deltaX ? [e.deltaY, 0] : [e.deltaX, e.deltaY];
      pan(view.x - dx, view.y - dy);
    }
  }, { passive: false });

  // ---------- 键盘 ----------

  host.addEventListener('keydown', (e) => {
    const n = e.target;
    if (n.tagName === 'INPUT' || n.tagName === 'BUTTON') return;
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      if (n.dataset.type != null) pickTypes([n.dataset.type], typeById(n.dataset.type).name);
      else if (n.dataset.all != null) pickCard(n.dataset.all);
      else if (n.dataset.path != null) pickFolder(n.dataset.path);
    } else if (e.key === 'Delete') {
      if (n.dataset.type != null) for (const f of foldersOf(typeById(n.dataset.type))) disconnect(n.dataset.type, f);
      else if (n.dataset.path) removeFolder(n.dataset.path);
    } else if (e.key === 'F2' && n.dataset.path) {
      e.preventDefault();
      startRename(n.dataset.path);
    }
  });

  /** 取消选着的那一个。没有可取消的返回 false。 */
  function cancel() {
    if (!picked) return false;
    picked = null;
    render();
    return true;
  }

  new ResizeObserver(() => {
    if (!host.clientWidth || !cards.length) return;
    if (!moved) {
      place();
      arrange();
    }
    if (!viewMoved) fit();
  }).observe(host);

  function setCards(next) {
    cards = next;
    picked = null;
    hot = null;
    moved = false;
    place(true);
    render();
    fit();
  }

  return {
    /** 打开：总是自动排版。 */
    load(next) {
      doc = { choice: null, ...next.doc, folders: [...next.doc.folders], links: new Map(next.doc.links) };
      rootName = next.rootName;
      undo = [];
      editing = null;
      press = null;
      pointer = null;
      setCards(next.cards);
      on.changed(doc);
    },
    setCards,
    /** 换成一整套预设。 */
    replace(next) {
      edit(() => {
        doc = { ...next, folders: [...next.folders], links: new Map(next.links) };
        moved = false;
        rootAfter = null;
      }, { choice: next.choice });
      fit();
    },
    tidy() {
      undo.push(snapshot());
      moved = false;
      picked = null;
      place(true);
      render();
      fit();
      on.changed(doc);
    },
    undo() {
      const last = undo.pop();
      if (!last) return;
      ({ doc, cardAt, folderAt, moved, rootAfter } = last);
      // 拆分日期后框变了：旧位置对不上就重新排。
      if (cards.some((c) => !cardAt.has(c.id))) place(true);
      picked = null;
      hot = null;
      editing = null;
      render();
      on.changed(doc);
    },
    canUndo: () => undo.length > 0,
    commit: () => finishRename(),
    cancel,
    doc: () => doc,
  };
}
