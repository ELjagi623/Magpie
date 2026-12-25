// P7 界面走查：选择操作与资源管理器一致（R10.7）：单击、Ctrl 点选、Shift 连选、Ctrl+A、
// 方向键，以及已选数量和大小。用真实的鼠标和键盘事件。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-cull-select
import fs from 'node:fs';
import path from 'node:path';
import { connect } from './cdp.mjs';

const [OUT, , ROOT] = process.argv.slice(2);
const GROUP_CARD = process.env.CARDCOPY_WALK_GROUP_CARD;
if (!ROOT || !GROUP_CARD) throw new Error('请用 scripts\\run-walk.ps1 运行');

// 43 个大小各不相同的文件（最后一行故意不满）。
const COUNT = 43;
const base = fs.readFileSync(path.join(GROUP_CARD, 'DCIM', '104_FUJI', 'DSCF0001.JPG'));
const dir = path.join(ROOT, 'pick');
fs.mkdirSync(dir, { recursive: true });
const names = Array.from({ length: COUNT }, (_, i) => `f${String(i).padStart(2, '0')}.jpg`);
const sizes = names.map((name, i) => {
  const data = Buffer.concat([base, Buffer.alloc(1000 * (i + 1))]);
  fs.writeFileSync(path.join(dir, name), data);
  return data.length;
});

const ui = await connect(OUT);
const { js, waitFor, click, shot, text, check, sleep, send } = ui;
const q = (s) => JSON.stringify(s);

const CTRL = 2;
const SHIFT = 8;
const KEYS = {
  ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Home: 36, End: 35, PageUp: 33, PageDown: 34,
};

async function key(name, modifiers = 0) {
  const info = name === 'a' ? { key: 'a', code: 'KeyA', windowsVirtualKeyCode: 65 }
    : name === ' ' ? { key: ' ', code: 'Space', windowsVirtualKeyCode: 32 }
      : { key: name, code: name, windowsVirtualKeyCode: KEYS[name] };
  await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', modifiers, ...info });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', modifiers, ...info });
  await sleep(40);
}

/** 用真实鼠标点第 i 个文件（需要时先滚到它那里）。 */
async function pick(i, modifiers = 0) {
  const rect = await js(`(() => { cull.grid.scrollTo(${i});
    const c = document.querySelector('#cull-grid .cell[data-path=${q(names[i])}] .cell-box');
    const r = c.getBoundingClientRect(), v = cull.grid.view.getBoundingClientRect();
    const top = Math.max(r.top, v.top), bottom = Math.min(r.bottom, v.bottom);
    return { x: r.x + r.width / 2, y: (top + bottom) / 2 }; })()`);
  for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
    await send('Input.dispatchMouseEvent', { type, x: rect.x, y: rect.y, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1, modifiers });
  }
  await sleep(40);
}

const selected = () => js(`[...cull.grid.selected].sort()`);
const focus = () => js(`cull.grid.focus`);
const range = (a, b) => Array.from({ length: b - a + 1 }, (_, k) => a + k);

/** 已选集合、状态栏里的数量和大小、页面上高亮的格子三者都对。 */
async function expect(indices, what) {
  const want = [...indices].sort((a, b) => a - b);
  const got = (await selected()).map((p) => names.indexOf(p));
  const total = want.reduce((sum, i) => sum + sizes[i], 0);
  const expectedText = want.length
    ? await js(`T('cull.selected', { count: ${want.length}, size: bytes(${total}) })`)
    : await js(`T('cull.selected_none')`);
  const shown = await text('#cull-selection');
  const highlighted = await js(`[...document.querySelectorAll('#cull-grid .cell')].every((c) =>
    c.classList.contains('selected') === cull.grid.selected.has(c.dataset.path)
    && c.getAttribute('aria-selected') === String(cull.grid.selected.has(c.dataset.path)))`);
  check(got.join() === want.join() && shown === expectedText && highlighted,
    `${what}：选中 [${want.length > 8 ? `${want.length} 个` : want}]，状态栏「${shown}」${got.join() === want.join() ? '' : `（实际 [${got}]）`}`);
}

try {
  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening && cull.grid.items.length === ${COUNT}`, 10000, '打开');
  check((await js(`cull.grid.items.map((i) => i.path.split('/').pop())`)).join() === names.join(), '列表按名称排列');
  await js(`(() => { cull.grid.view.scrollTop = 0; return true; })()`);
  // 打开的是根目录（含子文件夹），进到子文件夹里让 path 就是文件名。
  await click('#cull-tree .tree-row[data-path="pick"] .tree-name');
  await waitFor(`cull.folder === 'pick' && !cull.opening && cull.grid.items.length === ${COUNT}`, 10000, '打开 pick');
  const cols = await js(`cull.grid.cols`);
  check(cols >= 3 && cols < 10 && COUNT % cols !== 0, `每行 ${cols} 个，最后一行不满`);
  await expect([], '刚打开');

  // ---------- 鼠标 ----------
  await pick(2);
  await expect([2], '单击');
  await pick(5, CTRL);
  await pick(7, CTRL);
  await expect([2, 5, 7], 'Ctrl 点选添加');
  await pick(5, CTRL);
  await expect([2, 7], 'Ctrl 点已选中的取消');
  await pick(3);
  await expect([3], '单击清掉其它选择');
  await pick(8, SHIFT);
  await expect(range(3, 8), 'Shift 从锚点连选');
  await pick(1, SHIFT);
  await expect(range(1, 3), '再次 Shift 以原锚点重新连选');
  await pick(10, CTRL);
  await pick(12, CTRL | SHIFT);
  await expect([1, 2, 3, 10, 11, 12], 'Ctrl+Shift 追加一段');
  await shot('mixed-selection');

  // ---------- Ctrl+A、点空白 ----------
  await key('a', CTRL);
  await expect(range(0, COUNT - 1), 'Ctrl+A 全选');
  const blank = await js(`(() => { cull.grid.view.scrollTop = cull.grid.view.scrollHeight; return true; })()`).then(() => sleep(150)).then(() => js(`(() => {
    const v = cull.grid.view.getBoundingClientRect(); return { x: v.right - 40, y: v.bottom - 20, hit: !!document.elementFromPoint(v.right - 40, v.bottom - 20)?.closest('.cell') }; })()`));
  check(!blank.hit, '最后一行右下角是空白处');
  for (const type of ['mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x: blank.x, y: blank.y, button: 'left', clickCount: 1 });
  await sleep(40);
  await expect([], '点空白处清除选择');

  // ---------- 方向键 ----------
  await pick(0);
  await key('ArrowRight');
  await expect([1], '右');
  await key('ArrowDown');
  await expect([1 + cols], '下移一行');
  await key('ArrowUp');
  await expect([1], '上移一行');
  await key('ArrowLeft');
  await expect([0], '左');
  await key('ArrowLeft');
  await expect([0], '在第一个上再按左不动');
  await key('ArrowUp');
  await expect([0], '第一行按上不动');
  await pick(cols - 1);
  await key('ArrowRight');
  await expect([cols], '行末按右到下一行开头');
  await pick(0);
  for (let i = 0; i < 3; i++) await key('ArrowRight', SHIFT);
  await expect(range(0, 3), 'Shift+右连选');
  await key('ArrowDown', SHIFT);
  await expect(range(0, 3 + cols), 'Shift+下连选');
  await key('ArrowUp', SHIFT);
  await expect(range(0, 3), 'Shift+上缩回');
  await pick(4);
  await key('ArrowRight', CTRL);
  await key('ArrowRight', CTRL);
  await expect([4], 'Ctrl+方向键只移动焦点');
  check((await focus()) === names[6], '焦点到了第 7 个');
  await key(' ', CTRL);
  await expect([4, 6], 'Ctrl+空格把焦点项加进选择');
  await key(' ', CTRL);
  await expect([4], '再按一次取消');

  await key('End');
  await expect([COUNT - 1], 'End 到最后一个');
  check(await js(`(() => { const c = document.querySelector('#cull-grid .cell.focused'); if (!c) return false;
    const r = c.getBoundingClientRect(), v = cull.grid.view.getBoundingClientRect();
    return r.bottom <= v.bottom + 1 && r.top >= v.top - 1; })()`), '焦点项滚进了视野');
  await key('Home');
  await expect([0], 'Home 到第一个');
  // 最后一行不满时，从上一行靠右的位置按下，落到最后一个。
  const lastRowStart = Math.floor((COUNT - 1) / cols) * cols;
  await pick(lastRowStart - 1);
  await key('ArrowDown');
  await expect([COUNT - 1], '下面没有对应格子时落到最后一个');
  await key('ArrowDown');
  await expect([COUNT - 1], '最后一行按下不动');
  await key('Home');
  await key('PageDown');
  const page = await js(`Math.max(1, Math.floor(cull.grid.view.clientHeight / cull.grid.rowHeight())) * cull.grid.cols`);
  await expect([Math.min(COUNT - 1, page)], 'PageDown 翻一屏');

  // 列表变化后选择保留；删掉的从选择里去掉。
  await pick(1);
  await pick(3, SHIFT);
  fs.writeFileSync(path.join(dir, 'zz-new.jpg'), base);
  await waitFor(`cull.entries.has('zz-new.jpg')`, 5000, '新增');
  await expect(range(1, 3), '列表更新后选择保留');
  fs.rmSync(path.join(dir, names[2]));
  await waitFor(`!cull.entries.has(${q(names[2])})`, 5000, '删除');
  await expect([1, 3], '删掉的文件从选择里去掉');
  await shot('after-external-delete');

  await sleep(300);
  check(ui.pageErrors.length === 0, `页面没有异常和控制台错误${ui.pageErrors.length ? `：${ui.pageErrors.join('；')}` : ''}`);
  console.log(`共 ${ui.checkCount()} 项检查通过`);
} catch (e) {
  console.error(e.message);
  console.error(ui.pageErrors.join('\n'));
  await shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  ui.close();
}
