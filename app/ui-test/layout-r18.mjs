// 第二轮 P13 验收 2、3、7（R18.5–R18.7、R18.9、R18.11）：界面 v2 的布局结构，按元素位置断言。
//   2 布局结构 —— 最左侧是栏目切换且能切换；存储根目录控件右侧有 ▾，点开弹出预设；
//                 选片界面从左到右依次是 栏目切换 → 文件夹树 → 预览区。
//   3 首屏可达 —— 1080×800 与 820×620、中英文下，拷卡主界面的目标路径 #preview 和「开始拷贝」#btn-start
//                 不滚动就看得见：在标题栏下面、日志面板上面、窗口里面，且没有被别的东西盖住。
//                 分别在日志收起（默认）、日志拉到最高（35vh），以及「同名文件夹已存在」提示出现时检查。
//   7 照片区中性 —— 网格、列表、大图、缩略图条与全屏的背景计算颜色 HSL 饱和度 < 10%（浅色、深色各一遍）。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk layout-r18 [-Lang en|zh]
// 安全：只在本次运行的存储根目录（.pipeline\testdata\walk-work\…）里建文件夹；不拷贝、不清卡、不删除、不打标。
import fs from 'node:fs';
import path from 'node:path';
import { connect } from './cdp.mjs';
import { prepareCullFolders, walkPaths, watchdog, progress } from './i18n-states.mjs';

const START = process.env.CARDCOPY_WALK_LANG || 'zh';
const LANGS = [START, START === 'en' ? 'zh' : 'en'];
const SIZES = [[1080, 800], [820, 620]];
const p = walkPaths();
const dog = watchdog();
const ui = await connect(p.OUT);
const { js, waitFor, click, typeInto, send, sleep, shot, pageErrors } = ui;
const q = (s) => JSON.stringify(s);

const results = [];
function record(id, ok, what) {
  results.push({ id, ok, what });
  progress.at = Date.now();
  progress.what = what;
  console.log(`${ok ? 'PASS' : 'FAIL'}  [${id}] ${what}`);
}
const rect = (sel) => js(`(() => { const e = document.querySelector(${q(sel)}); if (!e) return null; const r = e.getBoundingClientRect();
  return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width, height: r.height }; })()`);
async function size(w, h) {
  await send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
  await sleep(400);
}
async function switchLanguage(lang) {
  if (await js(`I18N.language()`) === lang) return;
  await js(`changeLanguage(${q(lang)}).then(() => true)`);
  await waitFor(`I18N.language() === ${q(lang)} && !state.scan.loading`, 30000, `切到 ${lang}`);
  await sleep(600);
}

/** 元素在首屏里：在标题栏下、日志上、窗口内，中心点那里最上面的就是它（没被盖住），所在滚动容器不用滚。 */
const FIRST_SCREEN = (sel) => `(() => {
  const e = document.querySelector(${q(sel)});
  const r = e.getBoundingClientRect();
  const head = document.querySelector('#view-copy .main-head').getBoundingClientRect();
  const log = document.querySelector('#log-panel').getBoundingClientRect();
  const x = r.left + Math.min(r.width / 2, 20), y = r.top + r.height / 2;
  const top = document.elementFromPoint(x, y);
  const covered = !(top && (top === e || e.contains(top)));
  let scroller = null;
  for (let a = e.parentElement; a; a = a.parentElement) {
    const cs = getComputedStyle(a);
    if (/auto|scroll/.test(cs.overflowY) && a.scrollHeight > a.clientHeight) { scroller = a; break; }
  }
  return { top: Math.round(r.top), bottom: Math.round(r.bottom), headBottom: Math.round(head.bottom), logTop: Math.round(log.top),
    inWindow: r.top >= 0 && r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth && r.width > 0 && r.height > 0,
    covered, inScroller: !!scroller,
    ok: r.width > 0 && r.top >= head.bottom - 0.5 && r.bottom <= log.top + 0.5 && r.top >= 0 && r.bottom <= innerHeight && !covered && !scroller };
})()`;

/** 计算背景色的 HSL 饱和度（0–100）。透明时往上找第一个不透明的祖先。 */
const SATURATION = (sel) => `(() => {
  let e = document.querySelector(${q(sel)});
  let c = null;
  for (; e; e = e.parentElement) {
    const v = getComputedStyle(e).backgroundColor;
    const m = v.match(/rgba?\\(([^)]+)\\)/);
    if (!m) continue;
    const parts = m[1].split(',').map((s) => parseFloat(s));
    if (parts.length === 4 && parts[3] === 0) continue;
    c = { v, rgb: parts.slice(0, 3) };
    break;
  }
  if (!c) return { v: 'none', s: 100 };
  const [r, g, b] = c.rgb.map((x) => x / 255);
  const max = Math.max(r, g, b), min = Math.min(r, g, b), l = (max + min) / 2;
  const s = max === min ? 0 : (l > 0.5 ? (max - min) / (2 - max - min) : (max - min) / (max + min));
  return { v: c.v, s: Math.round(s * 1000) / 10 };
})()`;

let failed = false;
try {
  // ---------- 准备：首次运行选存储根目录 ----------
  if (await js(`!document.querySelector('#first-run').classList.contains('hidden')`)) {
    await ui.nextPick(p.ROOT);
    await click('#btn-first-root');
    await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  }
  const logCollapsed = await js(`document.querySelector('#log-panel').classList.contains('collapsed') && document.querySelector('#log-toggle').getAttribute('aria-expanded') === 'false'`);
  record('P13-2', logCollapsed, '日志面板默认收起（界面 v2，收起时显示最新一行）');

  // 一个预设：用设置页加（和用户一样操作）。
  const presetDir = path.join(p.ROOT, 'presetR18');
  fs.mkdirSync(presetDir, { recursive: true });
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页');
  await ui.nextPick(presetDir);
  await typeInto('#set-preset-name', 'R18 preset');
  await click('#set-preset-add');
  await waitFor(`storageUi.dto.presets.some((x) => x.name === 'R18 preset')`, 8000, '添加预设');
  await click('#set-cancel');
  await waitFor(`document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页关闭');

  // 一张卡（非系统盘的虚拟卡），填项目名。
  await ui.nextPick(p.CARD2);
  await click('#btn-add-manual');
  await waitFor(`selectedCard() && selectedCard().root === ${q(p.CARD2)} && selectedCard().file_count != null && !state.scan.loading
    && backup.dto && backup.dto.status === 'ready' && grouping.status !== 'running'`, 60000, '卡统计、扫描预览和备份对比');
  if (await js(`!document.querySelector('input[name=scope][value=all]').checked`)) await click('input[name=scope][value=all] + span');
  await typeInto('#project', 'LayoutR18');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 30000, '可以开始拷贝');

  for (const lang of LANGS) {
    await switchLanguage(lang);
    await waitFor(`!document.querySelector('#btn-start').disabled`, 30000, `${lang}：可以开始拷贝`);
    for (const [w, h] of SIZES) {
      await size(w, h);
      const tag = `${lang} ${w}×${h}`;

      // ---------- 2. 最左侧栏目切换 ----------
      const rail = await rect('.rail');
      const nav = await js(`(() => { const r = document.querySelector('.rail'); return r.contains(document.querySelector('#nav-copy')) && r.contains(document.querySelector('#nav-cull')); })()`);
      const leftMost = await js(`[...document.querySelectorAll('#view-copy *')].filter((e) => e.getClientRects().length).every((e) => e.getBoundingClientRect().left >= ${rail.right} - 1)`);
      record('P13-2', rail.left === 0 && rail.width > 0 && nav && leftMost, `${tag}：栏目切换在最左侧（left ${rail.left}，宽 ${rail.width}），拷卡内容都在它右边`);

      // ---------- 2. 根目录控件旁的 ▾ ----------
      const path_ = await rect('#root-path');
      const btn = await rect('#btn-root-menu');
      const sameRow = btn.top < path_.bottom && btn.bottom > path_.top;
      record('P13-2', btn.left >= path_.right - 1 && sameRow, `${tag}：存储根目录路径右侧有 ▾ 按钮（路径右边 ${Math.round(path_.right)}，按钮左边 ${Math.round(btn.left)}）`);
      await click('#btn-root-menu');
      await waitFor(`!document.querySelector('#root-menu').classList.contains('hidden') && document.querySelectorAll('#root-menu-list .root-menu-item').length > 0`, 5000, '预设下拉');
      const menu = await js(`(() => { const m = document.querySelector('#root-menu').getBoundingClientRect();
        return { items: document.querySelectorAll('#root-menu-list .root-menu-item').length, other: !!document.querySelector('#root-menu #btn-change-root'),
          inside: m.top >= 0 && m.bottom <= innerHeight && m.left >= 0 && m.right <= innerWidth,
          names: [...document.querySelectorAll('#root-menu-list .root-menu-name')].map((n) => n.textContent) }; })()`);
      record('P13-2', menu.items >= 1 && menu.other && menu.inside && menu.names.includes('R18 preset'),
        `${tag}：点 ▾ 弹出预设下拉（${menu.items} 个预设 + 选择其它文件夹，整个在窗口内）`);
      await shot(`${lang}-${w}x${h}-root-menu`);
      await click('#btn-root-menu');
      await waitFor(`document.querySelector('#root-menu').classList.contains('hidden')`, 5000, '下拉收起');

      // ---------- 3. 首屏可达：日志收起 / 日志拉到最高 / 同名文件夹已存在 ----------
      let made = null;
      for (const variant of ['log-collapsed', 'log-max', 'exists']) {
        if (variant === 'log-max') {
          await click('#log-toggle');
          await js(`document.querySelector('#log-panel').style.setProperty('--log-h', Math.round(innerHeight * 0.35) + 'px'); true`);
          await sleep(300);
        }
        if (variant === 'exists') {
          // 让目标文件夹已经存在（只在本次的存储根目录里新建一个空文件夹）。
          const target = await js(`state.preview && state.preview.path`);
          if (!target || !path.resolve(target).toLowerCase().startsWith(path.resolve(p.ROOT).toLowerCase() + path.sep)) throw new Error(`目标不在本次的存储根目录里：${target}`);
          if (fs.existsSync(target)) throw new Error(`目标文件夹已经存在，不动它：${target}`);
          fs.mkdirSync(target);
          made = target;
          await js(`updatePreview(); true`);
          await waitFor(`!document.querySelector('#exists-box').classList.contains('hidden')`, 10000, '同名文件夹提示');
          await sleep(300);
        }
        const start = await js(FIRST_SCREEN('#btn-start'));
        const preview = await js(FIRST_SCREEN('#preview'));
        record('P13-3', start.ok && preview.ok,
          `${tag}（${variant}）：「开始拷贝」${start.top}–${start.bottom}、目标路径 ${preview.top}–${preview.bottom} 都在标题栏（${start.headBottom}）与日志（${start.logTop}）之间，未被遮挡、不用滚动`
          + (start.ok && preview.ok ? '' : ` ${JSON.stringify({ start, preview })}`));
        await shot(`${lang}-${w}x${h}-first-screen-${variant}`);
        if (variant === 'exists') {
          fs.rmdirSync(made); // 只删本次新建的空文件夹
          made = null;
          await js(`updatePreview(); true`);
          await waitFor(`document.querySelector('#exists-box').classList.contains('hidden')`, 10000, '同名提示消失');
        }
      }
      await click('#log-toggle');
      await js(`document.querySelector('#log-panel').style.removeProperty('--log-h'); true`);
      await waitFor(`document.querySelector('#log-panel').classList.contains('collapsed')`, 3000, '日志收起');
    }
  }

  // ---------- 2 / 7. 选片 ----------
  prepareCullFolders(p);
  await size(1080, 800);
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening && !document.querySelector('#view-cull').classList.contains('hidden')`, 30000, '进入选片');
  const switched = await js(`document.querySelector('#nav-cull').getAttribute('aria-current') === 'page' && document.querySelector('#view-copy').classList.contains('hidden')`);
  record('P13-2', switched, '点「选片」切换到选片栏目（拷卡栏目隐藏、按钮标为当前）');
  await waitFor(`!!document.querySelector('#cull-tree .tree-row[data-path="shoot"]')`, 30000, '目录树里有 shoot');
  await click('#cull-tree .tree-row[data-path="shoot"] .tree-name');
  await waitFor(`cull.folder === 'shoot' && !cull.opening && cull.complete && cull.entries.size >= 5`, 60000, '打开 shoot');
  await waitFor(`document.querySelectorAll('#cull-grid .cell').length > 0`, 10000, '网格出格子');

  for (const lang of LANGS) {
    await switchLanguage(lang);
    for (const [w, h] of SIZES) {
      await size(w, h);
      const tag = `${lang} ${w}×${h}`;
      const r = await js(`(() => { const g = (s) => document.querySelector(s).getBoundingClientRect();
        const rail = g('.rail'), side = g('.cull-side'), tree = g('#cull-tree'), main = g('.cull-main'), grid = g('#cull-grid');
        return { rail: [rail.left, rail.right], side: [side.left, side.right], tree: [tree.left, tree.right], main: [main.left, main.right], grid: [grid.left, grid.right],
          treeInSide: document.querySelector('.cull-side').contains(document.querySelector('#cull-tree')),
          gridInMain: document.querySelector('.cull-main').contains(document.querySelector('#cull-grid')) }; })()`);
      const order = r.rail[0] === 0 && r.rail[1] <= r.tree[0] + 1 && r.tree[1] <= r.main[0] + 1 && r.main[0] <= r.grid[0] + 1
        && r.treeInSide && r.gridInMain && r.tree[1] - r.tree[0] > 100 && r.grid[1] - r.grid[0] > 200;
      record('P13-2', order, `${tag}：选片从左到右 栏目切换 [${r.rail.map(Math.round)}] → 文件夹树 [${r.tree.map(Math.round)}] → 预览区 [${r.main.map(Math.round)}]`);
      await shot(`${lang}-${w}x${h}-cull`);
    }
  }
  await size(1080, 800);

  // ---------- 7. 照片区中性灰（浅色、深色） ----------
  const views = [['grid', ['#cull-grid', '.cull-grid-wrap', '#cull-center']], ['list', ['#cull-grid', '.cull-grid-wrap']],
    ['loupe', ['#cull-loupe', '#loupe-stage', '#cull-grid']]];
  for (const scheme of ['light', 'dark']) {
    await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }] });
    await sleep(300);
    for (const [view, sels] of views) {
      await click(`#cull-views .view-btn[data-view="${view}"]`);
      await waitFor(`cull.view === ${q(view)}`, 5000, `视图 ${view}`);
      await sleep(400);
      const got = [];
      for (const s of sels) got.push([s, await js(SATURATION(s))]);
      record('P13-7', got.every(([, x]) => x.s < 10), `${scheme} ${view}：照片区背景 ${got.map(([s, x]) => `${s} ${x.v} 饱和度 ${x.s}%`).join('；')}`);
    }
    // 全屏：选中第一个格子，按空格。
    await click(`#cull-views .view-btn[data-view="grid"]`);
    await waitFor(`cull.view === 'grid' && document.querySelectorAll('#cull-grid .cell').length > 0`, 5000, '回到网格');
    await click('#cull-grid .cell .cell-box');
    for (const type of ['rawKeyDown', 'keyUp']) await send('Input.dispatchKeyEvent', { type, code: 'Space', key: ' ', windowsVirtualKeyCode: 32 });
    await waitFor(`viewer.open && !document.querySelector('#viewer').classList.contains('hidden')`, 10000, '全屏');
    await sleep(300);
    const v = await js(SATURATION('#viewer'));
    const stage = await js(SATURATION('#viewer-stage'));
    record('P13-7', v.s < 10 && stage.s < 10, `${scheme} 全屏：背景 ${v.v} 饱和度 ${v.s}%（画面区 ${stage.v} ${stage.s}%）`);
    if (scheme === 'dark') await shot('viewer');
    for (const type of ['rawKeyDown', 'keyUp']) await send('Input.dispatchKeyEvent', { type, code: 'Escape', key: 'Escape', windowsVirtualKeyCode: 27 });
    await waitFor(`!viewer.open`, 10000, '退出全屏');
  }
  await send('Emulation.setEmulatedMedia', { features: [] });

  // 回到拷卡（栏目可来回切换）。
  await click('#nav-copy');
  const back = await js(`document.querySelector('#nav-copy').getAttribute('aria-current') === 'page' && !document.querySelector('#view-copy').classList.contains('hidden') && document.querySelector('#view-cull').classList.contains('hidden')`);
  record('P13-2', back, '点「拷卡」切回拷卡栏目');
  record('P13-2', pageErrors.length === 0, `页面没有异常和控制台错误${pageErrors.length ? '：' + pageErrors.slice(0, 3).join(' | ') : ''}`);
} catch (e) {
  console.error(String(e.stack || e));
  for (const line of pageErrors) console.error(line);
  await shot('failure').catch(() => {});
  failed = true;
} finally {
  await send('Emulation.clearDeviceMetricsOverride').catch(() => {});
  ui.close();
}

const bad = results.filter((r) => !r.ok);
const count = (id) => results.filter((r) => r.id === id).length;
const ok = !failed && bad.length === 0 && count('P13-2') >= 10 && count('P13-3') >= 12 && count('P13-7') >= 8;
console.log(`\nlayout-r18：P13-2 ${count('P13-2')} 项、P13-3 ${count('P13-3')} 项、P13-7 ${count('P13-7')} 项，${bad.length} 项失败${failed ? '，走查中途出错' : ''} → ${ok ? 'PASS' : 'FAIL'}`);
clearInterval(dog);
process.exitCode = ok ? 0 : 1;
