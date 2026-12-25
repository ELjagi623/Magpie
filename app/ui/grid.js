// 文件列表（第二轮 P7 缩略图网格；P8 加了详细信息列表和缩略图条两种排法）：虚拟滚动（只有
// 看得见的和少量缓冲在页面里）和与资源管理器一致的选择操作。数据和后端调用由 cull.js 提供。
//
// 三种排法是同一个组件换布局，切换时选择和焦点不变：
// - `grid`：缩略图网格，竖向滚动；
// - `list`：详细信息列表，一行一个，竖向滚动；
// - `strip`：大图视图底部的缩略图条，一行，横向滚动。
//
// 全屏预览打开时 `frozen` 为真：窗口大小在变，这期间不重新排版，退出后滚动位置原样。
//
// 一个文件在打开的文件夹里按 path 认（内容变了 id 会换，path 不变），选择因此能在列表更新
// 后保留。
'use strict';

const GRID_GAP = 8;
const GRID_NAME_HEIGHT = 22;
const GRID_BUFFER_ROWS = 2;
/** 向前、向后各预取几屏。 */
const GRID_PREFETCH_SCREENS = 2;
const LIST_ROW_HEIGHT = 34;
const STRIP_SIZE = 96;
/** 详细信息列表的各列：[类名, 表头文字的键, 点表头时的排序字段]。第一列是缩略图。 */
const LIST_COLUMNS = [
  ['col-name', 'cull.col.name', 'name'],
  ['col-taken', 'cull.col.taken', 'capture'],
  ['col-type', 'cull.col.type', 'type'],
  ['col-dims', 'cull.col.dims', null],
  ['col-size', 'cull.col.size', 'size'],
  ['col-rating', 'cull.col.rating', 'rating'],
  ['col-label', 'cull.col.label', null],
  ['col-camera', 'cull.col.camera', null],
];

/** 星级的写法；拒绝和未打星另有写法。 */
const ratingText = (e) => (e.rejected ? T('cull.mark.rejected') : '★'.repeat(e.rating || 0));
/** 颜色标签的显示名：认得出颜色的用颜色名，其它照原文。 */
const labelText = (e) => (!e.label ? '' : e.label_color ? T(`cull.label.${e.label_color}`) : e.label);
const typeText = (e) => (e.name.includes('.') ? e.name.slice(e.name.lastIndexOf('.') + 1).toUpperCase() : '');
const dimsText = (e) => (e.width && e.height ? `${e.width} × ${e.height}` : '');

class CullGrid {
  /** hooks：thumbUrl(id, tier)、onSelection()、onVisible(visibleIds, prefetchIds)、
   *  onOpen(path)（双击）、onScroll(scrollLeft)（可选） */
  constructor(view, canvas, hooks) {
    this.view = view;
    this.canvas = canvas;
    this.hooks = hooks;
    this.items = [];
    this.indexOf = new Map(); // path → 在 items 里的位置
    this.cells = new Map(); // path → 节点
    this.selected = new Set();
    this.focus = null;
    this.anchor = null;
    this.size = 168;
    this.layout = 'grid';
    this.frozen = false;
    /** 网格和列表是每行几个；缩略图条是一共几个。 */
    this.cols = 1;
    this.frame = 0;
    this.reported = '';
    view.addEventListener('scroll', () => {
      this.hooks.onScroll?.(view.scrollLeft);
      this.schedule();
    }, { passive: true });
    view.addEventListener('dblclick', (e) => {
      const cell = e.target.closest('.cell');
      if (cell && e.button === 0 && !e.ctrlKey && !e.shiftKey) this.hooks.onOpen?.(cell.dataset.path);
    });
    view.addEventListener('mousedown', (e) => this.onMouseDown(e));
    // 缩略图条只能横向滚：把鼠标滚轮的竖向滚动转过来。
    view.addEventListener('wheel', (e) => {
      if (this.layout !== 'strip' || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
      e.preventDefault();
      view.scrollLeft += e.deltaY;
    }, { passive: false });
    view.addEventListener('keydown', (e) => this.onKey(e));
    new ResizeObserver(() => this.relayout()).observe(view);
  }

  // ---------- 内容 ----------

  /** 换了一个文件夹：清掉选择，回到顶部。 */
  reset() {
    this.selected.clear();
    this.focus = null;
    this.anchor = null;
    this.reported = '';
    this.clearCells();
    this.setItems([]);
    this.view.scrollTop = 0;
    this.view.scrollLeft = 0;
    this.hooks.onSelection();
  }

  clearCells() {
    for (const node of this.cells.values()) node.remove();
    this.cells.clear();
  }

  setLayout(layout) {
    if (layout === this.layout) return;
    const top = this.focus ?? this.items[this.firstVisible()]?.path ?? null;
    this.layout = layout;
    this.clearCells();
    this.reported = '';
    this.canvas.style.width = '';
    this.canvas.style.height = '';
    this.view.dataset.layout = layout;
    this.view.scrollTop = 0;
    this.view.scrollLeft = 0;
    this.relayout();
    if (top !== null && this.indexOf.has(top)) this.scrollTo(this.indexOf.get(top));
  }

  /** 换上新的有序列表。还在的文件保持选中。 */
  setItems(items) {
    this.items = items;
    this.indexOf = new Map(items.map((it, i) => [it.path, i]));
    let dropped = false;
    for (const path of this.selected) {
      if (!this.indexOf.has(path)) {
        this.selected.delete(path);
        dropped = true;
      }
    }
    if (this.focus && !this.indexOf.has(this.focus)) this.focus = null;
    if (this.anchor && !this.indexOf.has(this.anchor)) this.anchor = null;
    this.relayout();
    if (dropped) this.hooks.onSelection();
  }

  /** 只有内容更新（顺序没变）。 */
  updateItems(entries) {
    for (const entry of entries) {
      const i = this.indexOf.get(entry.path);
      if (i === undefined) continue;
      this.items[i] = entry;
      const node = this.cells.get(entry.path);
      if (node) this.fill(node, entry);
    }
    this.schedule();
  }

  setSize(size) {
    if (size === this.size) return;
    if (this.layout !== 'grid') {
      this.size = size;
      return;
    }
    // 缩放后让原来最上面的那个文件仍在上面。
    const top = this.firstVisible();
    this.size = size;
    this.clearCells();
    this.relayout();
    this.view.scrollTop = Math.floor(top / this.cols) * this.rowHeight();
  }

  selectAll() {
    this.selected = new Set(this.items.map((it) => it.path));
    this.refreshSelection();
  }

  /** 只选这一个并滚到它。 */
  choose(path) {
    if (!this.indexOf.has(path)) return;
    this.selected = new Set([path]);
    this.focus = path;
    this.anchor = path;
    this.scrollTo(this.indexOf.get(path));
    this.refreshSelection();
  }

  selectionSummary() {
    let bytesTotal = 0;
    for (const path of this.selected) bytesTotal += this.items[this.indexOf.get(path)]?.size || 0;
    return { count: this.selected.size, bytes: bytesTotal };
  }

  // ---------- 布局与渲染 ----------

  rowHeight() {
    return this.layout === 'list' ? LIST_ROW_HEIGHT : this.size + GRID_NAME_HEIGHT + GRID_GAP;
  }

  /** 第 i 个格子左上角的位置。 */
  position(i) {
    if (this.layout === 'list') return [0, i * LIST_ROW_HEIGHT];
    if (this.layout === 'strip') return [GRID_GAP + i * (STRIP_SIZE + GRID_GAP), GRID_GAP / 2];
    return [GRID_GAP + (i % this.cols) * (this.size + GRID_GAP), GRID_GAP + Math.floor(i / this.cols) * this.rowHeight()];
  }

  relayout() {
    if (this.frozen) return;
    const width = this.view.clientWidth;
    if (!width) return; // 栏目没显示着；显示出来时 ResizeObserver 会再调用
    if (this.layout === 'strip') {
      this.cols = Math.max(1, this.items.length);
      this.canvas.style.width = `${this.items.length * (STRIP_SIZE + GRID_GAP) + GRID_GAP}px`;
      this.canvas.style.height = '100%';
    } else if (this.layout === 'list') {
      this.cols = 1;
      this.canvas.style.height = `${this.items.length * LIST_ROW_HEIGHT}px`;
    } else {
      this.cols = Math.max(1, Math.floor((width - GRID_GAP) / (this.size + GRID_GAP)));
      const rows = Math.ceil(this.items.length / this.cols);
      this.canvas.style.height = `${rows * this.rowHeight() + GRID_GAP}px`;
    }
    this.render();
  }

  schedule() {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.render();
    });
  }

  /** 看得见的行（含只露出一部分的）。 */
  visibleRows() {
    const h = this.rowHeight();
    const pad = this.layout === 'list' ? 0 : GRID_GAP;
    const first = Math.max(0, Math.floor((this.view.scrollTop - pad) / h));
    const last = Math.max(first, Math.ceil((this.view.scrollTop + this.view.clientHeight - pad) / h) - 1);
    return [first, last];
  }

  /** 看得见的文件范围 [from, to)。 */
  visibleRange() {
    const n = this.items.length;
    if (this.layout === 'strip') {
      const w = STRIP_SIZE + GRID_GAP;
      const from = Math.max(0, Math.floor((this.view.scrollLeft - GRID_GAP) / w));
      const to = Math.ceil((this.view.scrollLeft + this.view.clientWidth - GRID_GAP) / w);
      return [Math.min(n, from), Math.min(n, Math.max(from + 1, to))];
    }
    const [first, last] = this.visibleRows();
    return [Math.min(n, first * this.cols), Math.min(n, (last + 1) * this.cols)];
  }

  firstVisible() {
    return this.visibleRange()[0];
  }

  tier() {
    if (this.layout !== 'grid') return 256;
    return this.size * (window.devicePixelRatio || 1) > 272 ? 512 : 256;
  }

  render() {
    if (this.frozen || !this.view.clientHeight) return;
    const [visibleFrom, visibleTo] = this.visibleRange();
    const line = this.layout === 'grid' ? this.cols : 1;
    const buffer = GRID_BUFFER_ROWS * (this.layout === 'grid' ? line : 4);
    const from = Math.max(0, visibleFrom - buffer);
    const to = Math.min(this.items.length, visibleTo + buffer);
    const keep = new Set();
    // 先装看得见的再装缓冲的：图片请求按装的先后发出去，眼前的先发。
    const order = [];
    for (let i = visibleFrom; i < visibleTo; i++) order.push(i);
    for (let i = visibleTo; i < to; i++) order.push(i);
    for (let i = from; i < visibleFrom; i++) order.push(i);
    for (const i of order) {
      const entry = this.items[i];
      keep.add(entry.path);
      let node = this.cells.get(entry.path);
      if (!node) {
        node = this.createCell();
        this.cells.set(entry.path, node);
        this.canvas.append(node);
      }
      this.fill(node, entry);
      const [x, y] = this.position(i);
      node.style.transform = `translate(${x}px, ${y}px)`;
    }
    for (const [path, node] of this.cells) {
      if (!keep.has(path)) {
        node.remove();
        this.cells.delete(path);
      }
    }
    this.report(visibleFrom, visibleTo);
  }

  /** 告诉后端哪些看得见、哪些接下来可能看到。 */
  report(from, to) {
    const n = this.items.length;
    const ids = (a, b) => this.items.slice(Math.max(0, a), Math.max(0, Math.min(n, b))).map((it) => it.id);
    const visible = ids(from, to);
    const span = (to - from) * GRID_PREFETCH_SCREENS;
    const after = ids(to, to + span);
    const before = ids(from - span, from).reverse();
    const sig = `${visible.join()}|${after.length}|${before.length}`;
    if (sig === this.reported) return;
    this.reported = sig;
    this.hooks.onVisible(visible, after.concat(before));
  }

  createCell() {
    const box = el('div', { class: 'cell-box' },
      el('span', { class: 'cell-fallback' }, el('span', { class: 'cell-ext' }), el('span', { class: 'cell-why' })),
      el('span', { class: 'cell-images' }),
      // 星级、颜色标签、拒绝标记（缩略图上直接显示，R10.6）。
      el('span', { class: 'badge badge-rating hidden' }),
      el('span', { class: 'badge badge-label hidden' }),
      el('span', { class: 'badge badge-reject hidden' }),
      el('span', { class: 'badge badge-video hidden' }),
      el('span', { class: 'badge badge-problem hidden' }),
      // 打标正在保存 / 没存上（第二轮 P9）。
      el('span', { class: 'badge badge-mark hidden' }),
      // 同一次拍摄有 RAW + JPEG（第二轮 P10，R13.9）。
      el('span', { class: 'badge badge-pair hidden' }),
      // 失焦筛查（第二轮 P11）：疑似失焦（带模糊程度条）/ 无法判断，和「保留」。
      el('span', { class: 'badge badge-focus hidden' }, el('span', { class: 'focus-text' }), el('span', { class: 'focus-meter' }, el('span', { class: 'focus-bar' }))),
      el('span', { class: 'badge badge-keep hidden' }));
    if (this.layout === 'list') {
      const node = el('div', { class: 'cell cell-row', role: 'option' }, box);
      for (const [name] of LIST_COLUMNS) {
        node.append(el('span', { class: name === 'col-name' ? 'cell-name col-name' : name }));
      }
      return node;
    }
    const node = el('div', { class: 'cell', role: 'option' }, box, el('div', { class: 'cell-name' }));
    const size = this.layout === 'strip' ? STRIP_SIZE : this.size;
    node.style.width = `${size}px`;
    box.style.height = `${size}px`;
    return node;
  }

  fillColumns(node, entry) {
    const values = {
      'col-taken': entry.taken || '',
      'col-type': typeText(entry),
      'col-dims': dimsText(entry),
      'col-size': bytes(entry.size),
      'col-rating': ratingText(entry),
      'col-label': labelText(entry),
      'col-camera': entry.camera || '',
    };
    for (const [name, value] of Object.entries(values)) {
      const cell = node.querySelector(`.${name}`);
      if (cell.textContent !== value) cell.textContent = value;
      cell.title = value;
    }
    node.querySelector('.col-rating').classList.toggle('rejected', !!entry.rejected);
    const label = node.querySelector('.col-label');
    label.dataset.color = entry.label ? entry.label_color || 'other' : '';
  }

  fill(node, entry) {
    const part = (sel) => node.querySelector(sel);
    const selected = this.selected.has(entry.path);
    node.classList.toggle('selected', selected);
    node.classList.toggle('focused', this.focus === entry.path);
    node.setAttribute('aria-selected', String(selected));
    node.dataset.path = entry.path;
    node.dataset.kind = entry.kind;
    node.title = [entry.path, entry.problem ? T(entry.problem) : '', entry.pair ? T('pair.title', { name: entry.pair }) : ''].filter(Boolean).join('\n');
    const pair = part('.badge-pair');
    pair.classList.toggle('hidden', !entry.pair);
    pair.textContent = entry.pair ? 'R+J' : '';
    node.dataset.pair = entry.pair || '';
    part('.cell-name').textContent = entry.name;

    const video = part('.badge-video');
    video.classList.toggle('hidden', entry.kind !== 'video');
    // 时长单独一个 span：列表行里地方小，只显示 ▶（style.css 的 .cell-row .badge-dur）。
    video.replaceChildren('▶', ...(entry.duration_ms != null ? [el('span', { class: 'badge-dur' }, ` ${duration(entry.duration_ms / 1000)}`)] : []));

    const problem = part('.badge-problem');
    problem.classList.toggle('hidden', !entry.problem);
    problem.textContent = entry.problem ? '!' : '';
    node.dataset.problem = entry.problem || '';
    const ext = entry.name.includes('.') ? entry.name.slice(entry.name.lastIndexOf('.') + 1) : '';
    part('.cell-ext').textContent = entry.kind === 'video' ? '▶' : ext.toUpperCase().slice(0, 6);
    part('.cell-why').textContent = entry.problem ? T(entry.problem) : '';

    const rating = part('.badge-rating');
    rating.classList.toggle('hidden', !entry.rating);
    rating.textContent = entry.rating ? '★'.repeat(entry.rating) : '';
    const label = part('.badge-label');
    // 问题标记也在右上角，有问题时让它优先。
    label.classList.toggle('hidden', !entry.label || !!entry.problem);
    label.dataset.color = entry.label ? entry.label_color || 'other' : '';
    label.title = labelText(entry);
    const reject = part('.badge-reject');
    reject.classList.toggle('hidden', !entry.rejected);
    reject.textContent = entry.rejected ? `✕ ${T('cull.mark.rejected')}` : '';
    node.dataset.rating = entry.rejected ? '-1' : String(entry.rating || 0);
    node.dataset.label = entry.label || '';
    node.dataset.mark = entry.mark_state || '';
    const state = part('.badge-mark');
    state.classList.toggle('hidden', !entry.mark_state);
    state.textContent = entry.mark_state ? T(`mark.badge.${entry.mark_state}`) : '';
    state.title = entry.mark_error || '';
    this.fillFocus(node, entry);
    if (this.layout === 'list') this.fillColumns(node, entry);

    // 图片只在号变了（内容变了）或缩略图档位变了时重新装。
    const wanted = entry.size > 0 && entry.kind !== 'other' ? `${entry.id}:${this.tier()}` : '';
    if (node.dataset.thumb !== wanted) {
      node.dataset.thumb = wanted;
      this.loadImages(node, entry, wanted);
    }
  }

  /** 失焦筛查的标记（第二轮 P11）。 */
  fillFocus(node, entry) {
    const state = entry.focus_state || '';
    const badge = node.querySelector('.badge-focus');
    const shown = state === 'soft' || state === 'unsure';
    badge.classList.toggle('hidden', !shown);
    badge.dataset.state = state;
    node.dataset.focus = state;
    if (shown) {
      const sharp = entry.focus_sharpness ?? 0;
      badge.querySelector('.focus-text').textContent = T(state === 'soft' ? 'focus.badge.soft' : 'focus.badge.unsure');
      badge.querySelector('.focus-bar').style.width = state === 'soft' ? `${Math.max(4, 100 - sharp)}%` : '0';
      badge.title = state === 'soft' ? T('focus.badge.soft_title', { n: sharp }) : entry.focus_why || '';
    }
    const keep = node.querySelector('.badge-keep');
    keep.classList.toggle('hidden', !entry.keep);
    keep.textContent = entry.keep ? T('focus.badge.keep') : '';
    node.dataset.keep = entry.keep ? '1' : '';
  }

  loadImages(node, entry, wanted) {
    const holder = node.querySelector('.cell-images');
    holder.replaceChildren();
    node.classList.remove('loaded', 'failed');
    if (!wanted) {
      node.classList.add('failed');
      return;
    }
    const main = el('img', { class: 'thumb', alt: '', draggable: 'false' });
    // 缓存里还没有：先放文件内嵌的小图占位。
    let placeholder = null;
    if (!entry.thumb_cached && entry.kind !== 'video') {
      placeholder = el('img', { class: 'thumb-placeholder', alt: '', draggable: 'false' });
      placeholder.onerror = () => placeholder.remove();
      placeholder.src = this.hooks.thumbUrl(entry.id, 0);
      holder.append(placeholder);
    }
    main.onload = () => {
      node.classList.add('loaded');
      placeholder?.remove();
    };
    // 滚得快时请求可能被后端当作「滚过去了」取消：格子还在、又没有失败原因的话重要一次。
    let retries = 2;
    const url = this.hooks.thumbUrl(entry.id, this.tier());
    main.onerror = () => {
      const current = this.items[this.indexOf.get(node.dataset.path)];
      if (retries > 0 && node.isConnected && node.dataset.thumb === wanted && !current?.problem) {
        retries -= 1;
        setTimeout(() => {
          if (node.isConnected && node.dataset.thumb === wanted) main.src = `${url}&r=${retries}`;
        }, 200);
        return;
      }
      node.classList.add('failed');
      main.remove();
    };
    main.src = url;
    holder.append(main);
  }

  // ---------- 选择（与资源管理器一致） ----------

  refreshSelection() {
    for (const [path, node] of this.cells) {
      const selected = this.selected.has(path);
      node.classList.toggle('selected', selected);
      node.classList.toggle('focused', this.focus === path);
      node.setAttribute('aria-selected', String(selected));
    }
    this.hooks.onSelection();
  }

  selectRange(fromPath, toPath, additive) {
    const a = this.indexOf.get(fromPath) ?? 0;
    const b = this.indexOf.get(toPath) ?? 0;
    if (!additive) this.selected.clear();
    for (let i = Math.min(a, b); i <= Math.max(a, b); i++) this.selected.add(this.items[i].path);
  }

  onMouseDown(e) {
    if (e.button !== 0 && e.button !== 2) return;
    const cell = e.target.closest('.cell');
    // 点滚动条不动选择。
    if (!cell && e.target === this.view && (e.offsetX >= this.view.clientWidth || e.offsetY >= this.view.clientHeight)) return;
    this.view.focus({ preventScroll: true });
    e.preventDefault();
    const ctrl = e.ctrlKey || e.metaKey;
    if (!cell) {
      if (!ctrl && !e.shiftKey) {
        this.selected.clear();
        this.refreshSelection();
      }
      return;
    }
    const path = cell.dataset.path;
    // 右键点在已选中的上面不改变选择。
    if (e.button === 2 && this.selected.has(path)) return;
    if (e.shiftKey) {
      const anchor = this.anchor ?? this.focus ?? path;
      this.selectRange(anchor, path, ctrl);
      this.anchor = anchor;
    } else if (ctrl) {
      if (this.selected.has(path)) this.selected.delete(path);
      else this.selected.add(path);
      this.anchor = path;
    } else {
      this.selected.clear();
      this.selected.add(path);
      this.anchor = path;
    }
    this.focus = path;
    this.refreshSelection();
  }

  onKey(e) {
    const ctrl = e.ctrlKey || e.metaKey;
    if (ctrl && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      this.selectAll();
      return;
    }
    if (ctrl && e.key === ' ') {
      e.preventDefault();
      if (!this.focus) return;
      if (this.selected.has(this.focus)) this.selected.delete(this.focus);
      else this.selected.add(this.focus);
      this.anchor = this.focus;
      this.refreshSelection();
      return;
    }
    const next = this.targetOf(e.key);
    if (next === null) return;
    e.preventDefault();
    const path = this.items[next].path;
    this.focus = path;
    if (e.shiftKey) {
      this.anchor = this.anchor ?? path;
      this.selectRange(this.anchor, path, ctrl);
    } else if (!ctrl) {
      // Ctrl + 方向键只移动焦点，不改选择。
      this.selected = new Set([path]);
      this.anchor = path;
    }
    this.scrollTo(next);
    this.refreshSelection();
  }

  /** 方向键、Home / End、翻页后焦点应在的位置；不是这些键返回 null。 */
  targetOf(key) {
    const n = this.items.length;
    const keys = ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown'];
    if (!n || !keys.includes(key)) return null;
    const at = this.focus === null ? null : this.indexOf.get(this.focus);
    if (key === 'Home') return 0;
    if (key === 'End') return n - 1;
    if (at == null) return 0;
    // 缩略图条只有一行：上下键和左右键一样。
    if (this.layout === 'strip') {
      const across = Math.max(1, Math.floor(this.view.clientWidth / (STRIP_SIZE + GRID_GAP)));
      const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1, PageUp: -across, PageDown: across }[key];
      return Math.min(n - 1, Math.max(0, at + step));
    }
    const cols = this.cols;
    const page = Math.max(1, Math.floor(this.view.clientHeight / this.rowHeight())) * cols;
    if (key === 'ArrowLeft') return Math.max(0, at - 1);
    if (key === 'ArrowRight') return Math.min(n - 1, at + 1);
    if (key === 'ArrowUp') return at - cols >= 0 ? at - cols : at;
    if (key === 'ArrowDown') {
      if (at + cols < n) return at + cols;
      // 下面是不满的最后一行：落到最后一个。
      return Math.floor(at / cols) < Math.floor((n - 1) / cols) ? n - 1 : at;
    }
    if (key === 'PageUp') return at - page >= 0 ? at - page : at % cols;
    return Math.min(n - 1, at + page);
  }

  scrollTo(index) {
    if (this.layout === 'strip') {
      const [left] = this.position(index);
      const right = left + STRIP_SIZE + GRID_GAP;
      if (left - GRID_GAP < this.view.scrollLeft) this.view.scrollLeft = left - GRID_GAP;
      else if (right > this.view.scrollLeft + this.view.clientWidth) this.view.scrollLeft = right - this.view.clientWidth;
    } else {
      const pad = this.layout === 'list' ? 0 : GRID_GAP;
      const top = pad + Math.floor(index / this.cols) * this.rowHeight();
      const bottom = top + this.rowHeight();
      if (top - pad < this.view.scrollTop) this.view.scrollTop = top - pad;
      else if (bottom > this.view.scrollTop + this.view.clientHeight) this.view.scrollTop = bottom - this.view.clientHeight;
    }
    this.render();
  }
}
