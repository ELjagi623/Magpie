// P8 几个走查的公共部分：准备素材、真实的键盘和鼠标事件、进入选片。
//
// 素材来自 .pipeline\testdata\fixtures，用**硬链接**放进本次走查的存储根目录（省时间和磁盘）。
// 硬链接和原文件是同一份数据：走查只能读它们，不能改写内容；结束时用 cleanup() 删掉链接
// （删链接不影响原文件）。需要改内容的文件一律另外复制。
import fs from 'node:fs';
import path from 'node:path';
import { connect } from './cdp.mjs';

export const [OUT, , ROOT] = process.argv.slice(2);
if (!ROOT) throw new Error('请用 scripts\\run-walk.ps1 运行');
export const FIXTURES = path.resolve(ROOT, '..', '..', '..', 'fixtures');

const links = [];

/** 把 fixtures 里的一个目录（递归）硬链接到存储根目录的 `to` 下。`keep` 过滤文件。 */
export function linkTree(from, to, keep = () => true) {
  const source = path.join(FIXTURES, from);
  if (!fs.existsSync(source)) throw new Error(`缺少测试素材：${source}`);
  const walk = (dir, rel) => {
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
      const next = rel ? `${rel}/${e.name}` : e.name;
      if (e.isDirectory()) walk(path.join(dir, e.name), next);
      else if (keep(next)) {
        const target = path.join(ROOT, to, next);
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.linkSync(path.join(dir, e.name), target);
        links.push(target);
      }
    }
  };
  walk(source, '');
  return links.length;
}

export function cleanup() {
  for (const link of links.splice(0)) {
    try { fs.rmSync(link, { force: true }); } catch (e) { console.log(`没删掉链接 ${link}：${e.message}`); }
  }
}

const KEYS = {
  ArrowLeft: ['ArrowLeft', 37], ArrowUp: ['ArrowUp', 38], ArrowRight: ['ArrowRight', 39], ArrowDown: ['ArrowDown', 40],
  Escape: ['Escape', 27], ' ': ['Space', 32], a: ['KeyA', 65], Home: ['Home', 36], End: ['End', 35],
};

export async function start(options) {
  const ui = await connect(OUT, options);
  const { js, waitFor, click, send, sleep } = ui;

  /** 真实键盘事件。modifiers：2 = Ctrl，8 = Shift。 */
  ui.key = async (key, modifiers = 0) => {
    const [code, windowsVirtualKeyCode] = KEYS[key];
    const info = { key, code, windowsVirtualKeyCode, modifiers };
    await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...info });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...info });
    await sleep(40);
  };
  const mouse = (type, x, y, extra = {}) => send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1, ...extra });
  /** 在屏幕坐标上点一下。 */
  ui.clickAt = async (x, y, modifiers = 0) => {
    await mouse('mouseMoved', x, y, { button: 'none', modifiers });
    await mouse('mousePressed', x, y, { modifiers, buttons: 1 });
    await mouse('mouseReleased', x, y, { modifiers });
    await sleep(60);
  };
  ui.doubleClickAt = async (x, y) => {
    await mouse('mouseMoved', x, y, { button: 'none' });
    for (const clickCount of [1, 2]) {
      await mouse('mousePressed', x, y, { clickCount, buttons: 1 });
      await mouse('mouseReleased', x, y, { clickCount });
    }
    await sleep(60);
  };
  ui.drag = async (x, y, dx, dy) => {
    await mouse('mouseMoved', x, y, { button: 'none' });
    await mouse('mousePressed', x, y, { buttons: 1 });
    for (let i = 1; i <= 8; i++) await mouse('mouseMoved', x + (dx * i) / 8, y + (dy * i) / 8, { buttons: 1 });
    await mouse('mouseReleased', x + dx, y + dy);
    await sleep(80);
  };
  /** 列表里某个文件的格子中心（先滚到它）。 */
  ui.cellCenter = (file) => js(`(() => { const g = cull.grid; g.scrollTo(g.indexOf.get(${JSON.stringify(file)}));
    const box = document.querySelector('#cull-grid .cell[data-path=${JSON.stringify(JSON.stringify(file)).slice(1, -1)}] .cell-box').getBoundingClientRect();
    const v = g.view.getBoundingClientRect();
    return { x: box.x + box.width / 2, y: (Math.max(box.top, v.top) + Math.min(box.bottom, v.bottom)) / 2 }; })()`);
  ui.pick = async (file, modifiers = 0) => {
    const at = await ui.cellCenter(file);
    await ui.clickAt(at.x, at.y, modifiers);
  };

  /** 设好存储根目录、进选片、打开 `folder`，等拍摄信息读完。 */
  ui.openCull = async (folder, minimum = 1) => {
    await ui.nextPick(ROOT);
    await click('#btn-first-root');
    await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 10000, '首次运行对话框关闭');
    await click('#nav-cull');
    await waitFor(`cull.ready && !cull.opening`, 30000, '进入选片');
    await ui.chooseFolder(folder, minimum);
  };
  ui.chooseFolder = async (folder, minimum = 1) => {
    await click(`#cull-tree .tree-row[data-path=${JSON.stringify(folder)}] .tree-name`);
    await waitFor(`cull.folder === ${JSON.stringify(folder)} && !cull.opening && cull.complete
      && cull.entries.size >= ${minimum}`, 60000, `打开 ${folder}`);
    await ui.settled();
  };
  /** 拍摄信息和标记都读完、列表按它们排好。 */
  ui.settled = () => waitFor(`cull.complete && [...cull.entries.values()].every((e) => e.info_ready)
    && !cull.reorderTimer`, 600000, '读完拍摄信息');

  ui.paths = () => js(`cull.grid.items.map((e) => e.path)`);
  ui.viewerState = () => js(`({ open: viewer.open, path: viewer.path, index: viewer.index, zoomed: viewer.zoomed })`);
  /** 全屏里清晰画面到了。 */
  ui.waitClear = (file) => waitFor(`viewer.open && viewer.path === ${JSON.stringify(file)}
    && document.querySelector('#viewer-stage').dataset.clear === ${JSON.stringify(file)}`, 30000, `清晰画面 ${file}`);
  ui.waitClosed = () => waitFor(`!viewer.open && !viewer.saved && !cull.grid.frozen`, 10000, '退出全屏');

  return ui;
}

/** 走查的收尾：页面不能有异常和控制台错误。 */
export async function run(ui, body) {
  try {
    await body();
    const real = ui.pageErrors;
    ui.check(real.length === 0, `页面没有异常和控制台错误${real.length ? `：${real.slice(0, 5).join('；')}` : ''}`);
    console.log(`通过 ${ui.checkCount()} 项检查`);
  } catch (e) {
    console.error(e.message);
    console.error(ui.pageErrors.slice(0, 10).join('\n'));
    await ui.shot('failure').catch(() => {});
    process.exitCode = 1;
  } finally {
    await ui.js(`typeof closeViewer === 'function' && closeViewer()`).catch(() => {});
    ui.close();
    cleanup();
  }
}
