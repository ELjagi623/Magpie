// 浏览器模拟后端的完整演示（第二轮 P12）：在无头 Edge 里直接打开 app/ui/index.html（没有 Tauri，
// 用 api.js 的模拟后端），中英文各走一遍拷卡、分组、备份对比、只拷新素材、完整核实、清卡确认 / 拒绝、
// 选片（缩略图、三种视图、排序、筛选、全屏、视频、打标、DNG、同步、删除、失焦筛查与一键删除）、
// 设置（预设、语言切换）。逐项输出 PASS / FAIL，有 FAIL 或页面里有未捕获的异常时退出码非 0。
//
// 用法：node app/ui-test/mock-demo.mjs [--lang en|zh|both|none]（默认 both）[--scenes] [--sizes] [--guides]
//   --guides 只跑「开始拷贝」不可用时的引导检查（默认包含在各语言里；截图在 guide-<语言>\ 下）。
//   --scenes 另外把模拟后端的每个 ?scene= 打开一次（英文），等它点到位后截图（截图在 scenes\ 下）。
//   --structure 只走项目文件夹结构那一段。
//   --sizes 把专注视图的各状态在 820×620 等窗口、中英文、浅深色下各看一遍（截图在 sizes\ 下）。
// 截图：.pipeline\testdata\walk-out\mock-demo\<语言>\
// Edge：自己启动一个（--headless=new，独立的用户数据目录在 .pipeline\testdata 下），结束时只按它的 PID
// 结束它自己的进程树，不碰别的 msedge / msedgewebview2 进程。可用环境变量 EDGE_PATH 指定 msedge.exe。
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const OUT = path.join(ROOT, '.pipeline', 'testdata', 'walk-out', 'mock-demo');
const PAGE = pathToFileURL(path.join(ROOT, 'app', 'ui', 'index.html')).href;
const langArg = (() => {
  const i = process.argv.indexOf('--lang');
  return i > 0 ? process.argv[i + 1] : 'both';
})();
const LANGS = langArg === 'both' ? ['en', 'zh'] : langArg === 'none' ? [] : [langArg];
// 英文界面里允许出现的中文：模拟后端里故意放的用户数据（项目名、文件名、路径），用来看字体回退。
// 另外「中文」是语言下拉框里中文选项的名字（自称），两种界面里都这样写。
const USER_DATA_HAN = ['\u5f00\u5b66\u5178\u793c', '\u5408\u5f71', '\u5907\u4efd\u7d20\u6750', '\u6d3b\u52a8\u7d20\u6750', '\u4e2d\u6587'];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
let passes = 0;

function findEdge() {
  const list = [process.env.EDGE_PATH, 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
    'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe'].filter(Boolean);
  const found = list.find((p) => fs.existsSync(p));
  if (!found) throw new Error('msedge.exe not found (set EDGE_PATH)');
  return found;
}
const anyPort = () => new Promise((resolve, reject) => {
  const srv = net.createServer();
  srv.once('error', reject);
  srv.listen(0, '127.0.0.1', () => {
    const { port } = srv.address();
    srv.close(() => resolve(port));
  });
});
// fetch 拒绝 WHATWG「bad ports」名单上的端口（如 4190、6000）：系统随机给到时换一个（同 run-walk.ps1）。
const BAD_PORTS = new Set([1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103, 104,
  109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512, 513, 514, 515, 526, 530, 531, 532, 540,
  548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665,
  6666, 6667, 6668, 6669, 6679, 6697, 10080]);
const freePort = async () => {
  for (;;) {
    const port = await anyPort();
    if (!BAD_PORTS.has(port)) return port;
  }
};

async function launchEdge() {
  const port = await freePort();
  const profile = path.join(ROOT, '.pipeline', 'testdata', `edge-mock-demo-${process.pid}-${Date.now()}`);
  fs.mkdirSync(profile, { recursive: true });
  const child = spawn(findEdge(), ['--headless=new', `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`,
    '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--disable-sync', '--window-size=1280,860',
    '--autoplay-policy=no-user-gesture-required', '--allow-file-access-from-files', 'about:blank'], { stdio: 'ignore' });
  console.log(`Edge started: PID ${child.pid}, port ${port}`);
  const stop = () => {
    try {
      execFileSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' });
    } catch { /* already gone */ }
    for (let i = 0; i < 10; i++) {
      try {
        fs.rmSync(profile, { recursive: true, force: true });
        break;
      } catch { execFileSync(process.execPath, ['-e', 'setTimeout(()=>{},300)']); }
    }
  };
  for (let i = 0; i < 100; i++) {
    try {
      await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
      return { port, stop };
    } catch { await sleep(150); }
  }
  stop();
  throw new Error('Edge did not open its debugging port');
}

async function connect(port) {
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(targets.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => ws.addEventListener('open', r, { once: true }));
  let id = 0;
  const pending = new Map();
  const pageErrors = [];
  ws.addEventListener('message', (m) => {
    const msg = JSON.parse(m.data);
    if (msg.method === 'Runtime.exceptionThrown') {
      const d = msg.params.exceptionDetails;
      pageErrors.push(`exception: ${d.exception?.description || d.text}`);
    } else if (msg.method === 'Runtime.consoleAPICalled') {
      const text = msg.params.args.map((a) => a.value ?? a.description).join(' ');
      if (msg.params.type === 'error' || /missing i18n key|mock scene/.test(text)) pageErrors.push(`console.${msg.params.type}: ${text}`);
    }
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(JSON.stringify(msg.error)));
      else resolve(msg.result);
    }
  });
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const mid = ++id;
    pending.set(mid, { resolve, reject });
    ws.send(JSON.stringify({ id: mid, method, params }));
  });
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 860, deviceScaleFactor: 1, mobile: false });
  return { ws, send, pageErrors };
}

function driver(cdp, outDir) {
  const { send } = cdp;
  fs.mkdirSync(outDir, { recursive: true });
  async function js(expr) {
    const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(`JS error: ${expr.slice(0, 120)}\n${r.exceptionDetails.exception?.description || r.exceptionDetails.text}`);
    return r.result.value;
  }
  async function waitFor(expr, ms = 30000, what = expr) {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (await js(`(() => { try { return !!(${expr}); } catch { return false; } })()`)) return;
      await sleep(80);
    }
    throw new Error(`timed out waiting for: ${what}`);
  }
  async function point(selector) {
    await js(`document.querySelector(${JSON.stringify(selector)})?.scrollIntoView({ block: 'center', inline: 'center' })`);
    await sleep(120); // 虚拟列表在滚动、面板开合后会重新排版：等它排好再量位置
    const rect = await js(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
      if (!e) return null; const r = e.getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2, disabled: !!e.disabled }; })()`);
    if (!rect) throw new Error(`element not found: ${selector}`);
    if (rect.disabled) throw new Error(`element disabled: ${selector}`);
    return rect;
  }
  async function click(selector, count = 1) {
    const { x, y } = await point(selector);
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    for (let n = 1; n <= count; n++) {
      await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: n });
      await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: n });
    }
  }
  const KEYS = {
    Escape: [27, 'Escape'], Enter: [13, 'Enter'], Delete: [46, 'Delete'], ArrowRight: [39, 'ArrowRight'], ArrowLeft: [37, 'ArrowLeft'], ' ': [32, 'Space'],
  };
  async function key(k, modifiers = 0) {
    let vk;
    let code;
    let text;
    if (KEYS[k]) [vk, code] = KEYS[k];
    else if (/^[0-9]$/.test(k)) { vk = 48 + Number(k); code = `Digit${k}`; text = k; }
    else { vk = k.toUpperCase().charCodeAt(0); code = `Key${k.toUpperCase()}`; text = k; }
    if (k === ' ') text = ' ';
    await send('Input.dispatchKeyEvent', { type: 'keyDown', key: k, code, windowsVirtualKeyCode: vk, modifiers, ...(text && !modifiers ? { text } : {}) });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: vk, modifiers });
  }
  async function typeInto(selector, value) {
    await click(selector);
    await js(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.select && e.select(); })()`);
    await send('Input.insertText', { text: value });
  }
  const select = (selector, value) => js(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
    e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event('change', { bubbles: true })); return e.value; })()`);
  let shotNo = 0;
  async function shot(name) {
    await sleep(250);
    const r = await send('Page.captureScreenshot', { format: 'png' });
    const file = path.join(outDir, `${String(++shotNo).padStart(2, '0')}-${name}.png`);
    fs.writeFileSync(file, Buffer.from(r.data, 'base64'));
    return file;
  }
  /** 真实鼠标拖动：从一个元素的中间拖到另一个元素的中间。 */
  async function drag(from, to, pause) {
    const a = await point(from);
    const b = await js(`(() => { const r = document.querySelector(${JSON.stringify(to)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: a.x, y: a.y });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: a.x, y: a.y, button: 'left', clickCount: 1 });
    for (let i = 1; i <= 6; i++) await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: a.x + ((b.x - a.x) * i) / 6, y: a.y + ((b.y - a.y) * i) / 6, button: 'left', buttons: 1 });
    if (pause) await pause();
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: b.x, y: b.y, button: 'left', clickCount: 1 });
    await sleep(120);
  }
  return { js, waitFor, click, key, typeInto, select, shot, sleep, drag };
}

function check(cond, msg) {
  if (!cond) throw new Error(`check failed: ${msg}`);
}

async function runLanguage(port, lang) {
  const cdp = await connect(port);
  fs.rmSync(path.join(OUT, lang), { recursive: true, force: true });
  const d = driver(cdp, path.join(OUT, lang));
  const { js, waitFor, click, key, typeInto, select, shot } = d;
  const prefix = `[${lang}]`;
  async function step(name, fn) {
    try {
      await fn();
      passes++;
      console.log(`${prefix} PASS ${name}`);
    } catch (e) {
      failures++;
      console.log(`${prefix} FAIL ${name}: ${String(e.message || e).split('\n')[0]}`);
      try { await shot(`FAIL-${name.replace(/[^a-z0-9]+/gi, '-')}`); } catch { /* ignore */ }
      // 关掉留下的对话框和全屏，免得挡住后面的步骤。
      try {
        await js(`(() => { for (const f of ['closeViewer', 'closeSyncDialog', 'closeDeleteDialog', 'closeClear', 'closeSettings']) {
          try { if (typeof window[f] === 'function') window[f](); } catch { /* ignore */ } }
          document.querySelector('#mark-dng')?.classList.add('hidden'); })()`);
      } catch { /* ignore */ }
    }
  }
  /** 模拟后端面板里的按钮（按文字找）和下拉框。 */
  const panelButton = (textKey) => js(`(() => { const b = [...document.querySelectorAll('.mock-panel button')].find((x) => x.textContent === T('${textKey}'));
    if (!b) return false; b.click(); return true; })()`);
  const panelSelect = (key, value) => js(`(() => { const s = document.querySelector('.mock-panel select[data-mock="${key}"]');
    s.value = ${JSON.stringify(value)}; s.dispatchEvent(new Event('change')); return s.value; })()`);
  /** 看得见的文字里不该有的另一种语言。 */
  async function noOtherLanguage(where) {
    // 日志面板除外：后端已经发出的日志行不会重译（和真实程序一样），切换语言时会留下另一种语言的行。
    const text = await js(`(() => { const log = document.querySelector('#log-panel'); const d = log.style.display;
      log.style.display = 'none'; const t = document.body.innerText; log.style.display = d; return t; })()`);
    if (lang === 'en') {
      let rest = text;
      for (const w of USER_DATA_HAN) rest = rest.split(w).join('');
      const han = rest.match(/\p{Script=Han}+/gu);
      check(!han, `${where}: Chinese text left in the English UI: ${han ? han.slice(0, 5).join(' / ') : ''}`);
    }
  }
  const T = (k, p) => js(`T(${JSON.stringify(k)}, ${JSON.stringify(p || {})})`);

  await cdp.send('Page.navigate', { url: `${PAGE}?lang=${lang}` });
  await step('page loads with the mock backend', async () => {
    await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== '' && api.mockBackend === true`, 30000, 'init');
    check(await js(`I18N.language()`) === lang, 'initial language from ?lang=');
    await panelSelect('speed', 'fast');
  });

  // ---------------- 拷卡 ----------------
  await step('card inserted, counted, scanned', async () => {
    await waitFor(`state.cards.length && state.cards[0].file_count != null && state.scan.preview`, 20000, 'card counted');
    await waitFor(`grouping.status === 'ready' && backup.dto && backup.dto.status === 'ready'`, 30000, 'analysis + classification');
    await shot('copy-ready');
  });
  await step('grouping: groups, thumbnails, gaps, near-midnight hint', async () => {
    await click('input[name=copy-mode][value=multi]');
    await waitFor(`!document.querySelector('#grouping-box').classList.contains('hidden') && document.querySelectorAll('.group-card').length >= 2`);
    check(await js(`document.querySelectorAll('.edge-thumbs img').length`) > 3, 'group thumbnails are images');
    check(await js(`document.querySelectorAll('.gap-split').length`) >= 1, 'a >3 h gap is offered for splitting');
    check(await js(`document.querySelectorAll('.merge-previous').length`) >= 1, 'near-midnight group offers merging');
    check(await js(`!document.querySelector('#loose-box').classList.contains('hidden')`), 'unknown-time shots listed');
    await shot('grouping');
  });
  await step('grouping: split, merge, rename, skip unknown, time zone, camera offset', async () => {
    const before = await js(`grouping.view.groups.length`);
    await click('.gap-split');
    await waitFor(`grouping.view.groups.length === ${before + 1}`, 10000, 'split');
    await click('.merge-previous');
    await waitFor(`grouping.view.groups.length === ${before}`, 10000, 'merge');
    const names = ['Robotics Finals', 'Robotics Awards', 'Extra'];
    const count = await js(`document.querySelectorAll('.group-name').length`);
    for (let i = 0; i < count; i++) {
      await typeInto(`.group-card:nth-child(${i + 1}) .group-name`, names[i] || `Session ${i + 1}`);
    }
    await click('#loose-all');
    await select('#loose-target', 'skip');
    await click('#loose-apply');
    await waitFor(`grouping.view.problems.length === 0`, 10000, 'no grouping problems');
    await select('#tz-select', '+08:00');
    await waitFor(`grouping.view.timezone.setting === '+08:00'`, 10000, 'time zone');
    await js(`(() => { const i = document.querySelector('.camera-offset'); i.value = '-30'; })()`);
    await click('.camera-apply');
    await waitFor(`grouping.view.cameras.some((c) => c.offset_minutes === -30)`, 10000, 'camera offset');
    check(await js(`grouping.view.groups.filter((g) => g.name).length`) >= 2, 'names follow the photos after re-grouping');
    await shot('grouping-edited');
    await select('#tz-select', '');
    await waitFor(`grouping.view.timezone.setting === null`, 10000, 'tz back');
    await click('input[name=copy-mode][value=single]');
  });
  await step('backup comparison: six categories and file list', async () => {
    const codes = await js(`backup.dto.categories.map((c) => c.code + ':' + c.files).join(',')`);
    check(/backed_up:[1-9]/.test(codes) && /suspect_unverified:[1-9]/.test(codes) && /suspect_differs:[1-9]/.test(codes)
      && /culled:[1-9]/.test(codes) && /copied_before:[1-9]/.test(codes) && /new:[1-9]/.test(codes), `all six categories have files (${codes})`);
    await click('#class-list [data-category="backed_up"] summary');
    await waitFor(`document.querySelectorAll('#class-list [data-category="backed_up"] .class-files li').length > 0`);
    await shot('backup-comparison');
  });
  await step('new-only scope with suspect / culled options', async () => {
    check(await js(`!document.querySelector('#scope-box').classList.contains('hidden')`), 'scope box shown');
    const before = await js(`document.querySelector('#scope-summary').textContent`);
    await click('#scope-suspect');
    await waitFor(`document.querySelector('#scope-summary').textContent !== ${JSON.stringify(before)}`, 5000, 'scope summary changes');
    await click('#scope-suspect');
    await shot('scope');
  });
  await step('copied-before files: left out by default, one click to include', async () => {
    const gone = await js(`backup.dto.categories.find((c) => c.code === 'copied_before').files`);
    check(await js(`!document.querySelector('#scope-gone-box').classList.contains('hidden')`), 'the note about copied-before files is shown');
    const before = await js(`classCounts().included`);
    await click('#scope-gone');
    check(await js(`classCounts().included`) === before + gone, 'ticking the box adds exactly those files');
    await click('#scope-gone');
  });
  await step('capture dates: pick days, counts and default date follow', async () => {
    const days = await js(`scopeDays().map((d) => d.date)`);
    check(days.length > 1 && await js(`scope.dates === null && [...document.querySelectorAll('#scope-date-list input')].every((x) => x.checked)`), 'all days selected by default');
    const all = await js(`classCounts().included`);
    await click('#dates-latest');
    check(await js(`JSON.stringify(scope.dates)`) === JSON.stringify(days.slice(-1)), 'latest day only');
    check(await js(`classCounts().included`) < all, 'fewer files to copy');
    await click(`#scope-date-list input[value="${days[0]}"]`);
    await click(`#scope-date-list input[value="${days.at(-1)}"]`);
    await waitFor(`document.querySelector('#date').value === ${JSON.stringify(days[0])}`, 5000, 'project date follows the selected day');
    await shot('dates');
    await click(`#scope-date-list input[value="${days[0]}"]`);
    check(await js(`document.querySelector('#btn-start').disabled && scopeBlocker().code === 'no_dates'`), 'no day selected blocks the start');
    await click('#dates-all');
    check(await js(`scope.dates === null && classCounts().included`) === all, 'back to all days');
  });
  await step('pause, continue and cancel a copy', async () => {
    const files = await js(`api.listSubdirs('').then((r) => JSON.stringify(r).includes('Cancel Me') ? 1 : 0)`);
    check(files === 0, 'nothing there before');
    await typeInto('#project', 'Cancel Me');
    await click('#dates-latest');
    // 项目日期跟着变，目标路径会重新检查一次：等它按新日期查完。
    await waitFor(`state.preview && state.preview.folder_name.startsWith(document.querySelector('#date').value.replaceAll('-', '.')) && scope.dates.includes(document.querySelector('#date').value)`, 10000, 'destination follows the date');
    await sleep(300);
    await waitFor(`!document.querySelector('#btn-start').disabled`, 10000, 'start enabled');
    await js(`document.querySelector('[data-mock=speed]').value = 'slow'; document.querySelector('[data-mock=speed]').dispatchEvent(new Event('change'))`);
    await click('#btn-start');
    await waitFor(`copyJob.progress && copyJob.progress.files_done > 2`, 15000, 'copying');
    check(await js(`document.querySelector('#setup-view').classList.contains('hidden') && document.querySelector('#btn-card-clear').classList.contains('hidden')`), 'steps and Clear card are gone');
    await click('#btn-pause');
    await waitFor(`copyJob.paused`, 5000, 'paused');
    const at = await js(`copyJob.progress.bytes_done`);
    await sleep(500);
    check(await js(`copyJob.progress.bytes_done`) === at, 'nothing is copied while paused');
    await click('#btn-pause');
    await waitFor(`!copyJob.paused && copyJob.progress.bytes_done > ${at}`, 5000, 'continued');
    await click('#btn-cancel');
    await waitFor(`!document.querySelector('#cancel-confirm').disabled`, 5000, 'counted');
    check(await js(`copyJob.paused`), 'the dialog holds the copy');
    await click('#cancel-back');
    await waitFor(`!copyJob.paused && !cancelDialog.open`, 5000, 'running again after going back');
    await click('#btn-pause');
    await waitFor(`copyJob.paused`, 5000, 'paused again');
    await click('#btn-cancel');
    await waitFor(`!document.querySelector('#cancel-confirm').disabled`, 5000, 'counted again');
    await click('#cancel-back');
    await sleep(300);
    check(await js(`copyJob.paused`), 'stays paused when it was paused before');
    await click('#btn-cancel');
    await waitFor(`!document.querySelector('#cancel-confirm').disabled`, 5000, 'counted once more');
    await click('#cancel-confirm');
    await waitFor(`!state.running && !copyJob.open && !document.querySelector('#setup-view').classList.contains('hidden') && document.querySelector('#job-view').classList.contains('hidden')`, 20000, 'back to the steps');
    check(await js(`document.querySelector('#project').value === 'Cancel Me' && scope.dates && scope.dates.length === 1`), 'project and dates kept');
    check(await js(`!document.querySelector('#notice').classList.contains('hidden')`), 'a short notice says what was deleted');
    check(await js(`api.listSubdirs('').then((r) => JSON.stringify(r).includes('Cancel Me') ? 1 : 0)`) === 0, 'no copied file is left');
    await js(`document.querySelector('[data-mock=speed]').value = 'normal'; document.querySelector('[data-mock=speed]').dispatchEvent(new Event('change'))`);
    await click('#dates-all');
  });
  await step('full verification with failures', async () => {
    await click('#btn-verify');
    await waitFor(`state.verifying === null && verification.dto && verification.dto.status === 'done'`, 30000, 'verify done');
    check(await js(`verification.dto.failed.length`) > 0, 'some files fail (content differs)');
    check(await js(`document.querySelectorAll('#verify-failures li').length`) > 0, 'failures listed');
    await waitFor(`backup.dto.categories.find((c) => c.code === 'suspect_unverified').files === 0`, 10000, 'classification updated after verify');
    await shot('verify-done');
  });
  await step('copy new files only: progress and result', async () => {
    await typeInto('#project', 'Robotics Day');
    await waitFor(`!document.querySelector('#btn-start').disabled`, 10000, 'start enabled');
    await click('#btn-start');
    await waitFor(`!document.querySelector('#progress-box').classList.contains('hidden')`, 5000, 'progress shown');
    await sleep(500);
    await shot('copying');
    await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 40000, 'copy result');
    check(await js(`document.querySelector('#result-icon').classList.contains('ok')`), 'all verified');
    check(await js(`!document.querySelector('#result-excluded').classList.contains('hidden')`), 'out-of-scope files listed as not copied');
    await shot('copy-result');
  });
  await step('clear dialog: counts, verification, kept files', async () => {
    await click('#btn-clear');
    await waitFor(`clearing.preview && document.querySelector('#clear-checking').classList.contains('hidden') && !state.verifying`, 30000, 'clear preview');
    await waitFor(`clearing.preview.allowed === true && clearing.preview.verify.pending_files === 0`, 30000, 'allowed after auto verify');
    check(await js(`clearing.preview.breakdown.kept.some((k) => k.kind === 'verify_failed')`), 'content-differs files kept');
    check(await js(`!document.querySelector('#clear-culled').classList.contains('hidden')`), 'culled option shown');
    await shot('clear-delete');
  });
  const formatReady = `clearing.preview && clearing.preview.mode === 'format' && document.querySelector('#clear-checking').classList.contains('hidden')`;
  const confirmOff = `document.querySelector('#clear-confirm').disabled`;
  await step('quick format: files without a backup only need a tick', async () => {
    await click('input[name=clear-mode][value=format]');
    await waitFor(formatReady);
    check(await js(`clearing.preview.allowed`), 'backup state does not refuse formatting');
    const unbacked = await js(`clearing.preview.breakdown.unbacked`);
    check(unbacked.files > 0, `${unbacked.files} files without a confirmed backup`);
    check(await js(`document.querySelector('#clear-unbacked-label').textContent === T('clear.unbacked.ack', { count: ${unbacked.files}, size: bytes(${unbacked.bytes}) })`), 'the tick names count and size');
    check(await js(`document.querySelector('#clear-kept-title').textContent`).then((t) => t.includes(String(unbacked.files))), 'count listed');
    check(await js(`document.querySelector('#clear-culled').classList.contains('hidden')`), 'no separate culled tick when formatting');
    check(await js(confirmOff) && await js(`document.querySelector('#clear-foot-note').textContent === T('clear.ack_first')`), 'cannot confirm before ticking, and says why');
    check(await js(`(() => { const b = document.querySelector('.clear-sheet .sheet-body'); return b.scrollHeight <= b.clientHeight + 1; })()`), 'fits on one screen');
    await shot('clear-format');
    await click('#clear-unbacked-ack');
    check(!(await js(confirmOff)), 'ticked: can confirm');
    await shot('clear-format-ticked');
    // 后端自己也要求勾选和数量一致。
    const code = (ack, extra) => js(`(() => { const b = clearing.preview.breakdown; return api.startClear(clearing.key, 'format', false, true, ${ack}, { clear_files: b.clear.files, clear_bytes: b.clear.bytes,
      copied_files: b.copied.files, verified_files: b.verified.files, culled_files: 0, unbacked_files: b.unbacked.files + ${extra}, unbacked_bytes: b.unbacked.bytes }).then(() => 'started', (e) => e.code); })()`);
    check(await code(false, 0) === 'clear.refused.unbacked_ack_required', 'mock backend refuses without the tick');
    check(await code(true, 1) === 'clear.refused.changed_since_preview', 'mock backend refuses other counts');
  });
  await step('counts changed while the dialog is open: must confirm again', async () => {
    await panelSelect('clearCheck', 'added');
    await click('#clear-confirm');
    await waitFor(`document.querySelector('#clear-refused').textContent === T('clear.changed')`, 10000, 'asked to confirm again');
    check(await js(confirmOff) && !(await js(`document.querySelector('#clear-unbacked-ack').checked`)), 'tick is cleared');
    await shot('clear-format-changed');
    await panelSelect('clearCheck', 'auto');
    await click('input[name=clear-mode][value=delete]');
    await waitFor(`clearing.preview && clearing.preview.mode === 'delete' && clearing.preview.allowed`);
  });
  await step('clear including culled, then clear finishes', async () => {
    await click('#clear-culled-check');
    await waitFor(`clearing.preview && clearing.preview.breakdown && clearing.preview.breakdown.culled_included`, 10000, 'culled ticked');
    await waitFor(`!document.querySelector('#clear-confirm').disabled`);
    await click('#clear-confirm');
    await waitFor(`document.querySelector('#result-title').textContent === T('clear.result.done') && !state.running`, 30000, 'cleared');
    await shot('clear-done');
  });
  await step('forced clear refusal codes show the backend text', async () => {
    for (const [code, textKey] of [['clear.refused.system_disk', 'mock.be.clear.guard.system_disk'], ['clear.refused.pagefile', 'mock.be.clear.guard.pagefile']]) {
      await panelSelect('clearCheck', code);
      await click('#btn-card-clear');
      await waitFor(`clearing.preview && document.querySelector('#clear-checking').classList.contains('hidden')`);
      check(await js(`clearing.preview.reason_code`) === code, `code ${code}`);
      const root = await js(`clearing.preview.root`);
      const want = await T(textKey, { root });
      check((await js(`document.querySelector('#clear-refused').textContent`)).includes(want), `text for ${code}`);
      if (code === 'clear.refused.pagefile') await shot('clear-refused');
      await click('#clear-cancel');
    }
    await panelSelect('clearCheck', 'auto');
  });
  await step('backup index: first-time preparation, cancel, resume', async () => {
    check(await panelButton('mock.panel.index_first'), 'panel button');
    await waitFor(`document.querySelector('#index-bar').dataset.state === 'preparing'`, 5000, 'preparing');
    await shot('index-preparing');
    await click('#index-cancel');
    await waitFor(`document.querySelector('#index-bar').dataset.state === 'cancelled'`, 5000, 'cancelled');
    await click('#index-resume');
    await waitFor(`document.querySelector('#index-bar').classList.contains('hidden')`, 30000, 'ready again');
  });
  await step('storage presets: menu, add, switch, offline', async () => {
    await click('#btn-root-menu');
    await waitFor(`!document.querySelector('#root-menu').classList.contains('hidden') && document.querySelectorAll('.root-menu-item').length >= 3`);
    check(await js(`document.querySelectorAll('.root-menu-item:disabled').length`) >= 2, 'offline / unconfirmed presets disabled');
    await shot('root-menu');
    await click('#btn-root-menu');
    check(await panelButton('mock.panel.storage_offline'), 'offline button');
    // P13：#root-state 已连接时也显示，用状态（data-state / .bad）判断。
    await waitFor(`!document.querySelector('#root-state').classList.contains('hidden') && document.querySelector('#root-state').classList.contains('bad') && document.querySelector('#root-state').dataset.state !== 'connected' && document.querySelector('#btn-start').disabled`, 5000, 'offline state');
    await shot('storage-offline');
    check(await panelButton('mock.panel.storage_online'), 'online button');
    await waitFor(`document.querySelector('#root-state').dataset.state === 'connected' && !document.querySelector('#root-state').classList.contains('bad')`, 5000, 'back online');
  });
  await step('settings: presets and the setting page', async () => {
    await click('#btn-settings');
    await waitFor(`!document.querySelector('#settings').classList.contains('hidden') && document.querySelectorAll('.preset-row').length >= 3`);
    await typeInto('#set-preset-name', 'Archive 2026');
    await click('#set-preset-add');
    await waitFor(`[...document.querySelectorAll('.preset-name')].some((i) => i.value === 'Archive 2026')`, 5000, 'preset added');
    await shot('settings');
    await noOtherLanguage('settings');
  });
  await step('language switch and back', async () => {
    const other = lang === 'en' ? 'zh' : 'en';
    await select('#set-language', other);
    await waitFor(`I18N.language() === '${other}' && document.documentElement.lang.startsWith('${other}')`, 10000, 'switched');
    check(await js(`state.cards.length === 0 || state.cards[0].matched_by.length > 0`), 'cards re-sent');
    await shot(`settings-${other}`);
    await select('#set-language', lang);
    await waitFor(`I18N.language() === '${lang}'`, 10000, 'switched back');
    await click('#set-cancel');
  });
  await step('copy screens have no text in the other language', async () => { await sleep(1500); await noOtherLanguage('copy'); });

  // ---------------- 选片 ----------------
  await step('cull: folder tree and grid of real thumbnails', async () => {
    await click('#nav-cull');
    await waitFor(`cull.generation != null && cull.complete && cull.grid.items.length > 100`, 20000, 'folder listed');
    await waitFor(`[...cull.entries.values()].every((e) => e.info_ready)`, 20000, 'info read');
    await waitFor(`document.querySelectorAll('#cull-grid .cell.loaded').length >= 10`, 20000, 'thumbnails loaded');
    const size = await js(`(() => { const i = document.querySelector('#cull-grid .cell.loaded img.thumb'); return i ? i.naturalWidth : 0; })()`);
    check(size >= 200, `thumbnail decoded (${size}px)`);
    check(await js(`document.querySelectorAll('#cull-tree .tree-row').length`) >= 4, 'tree shows folders');
    check(await js(`document.querySelectorAll('#cull-grid .cell[data-pair]:not([data-pair=""])').length`) > 0, 'RAW+JPEG pairs marked');
    await shot('cull-grid');
  });
  await step('cull: problem files and sub-folders', async () => {
    await js(`cull.grid.view.scrollTop = cull.grid.view.scrollHeight`);
    await waitFor(`document.querySelectorAll('#cull-grid .cell.failed').length > 0`, 10000, 'unreadable files shown as failed');
    await shot('cull-problems');
    await js(`cull.grid.view.scrollTop = 0`);
    await click(`#cull-tree .tree-row[data-path^="2026.11.29"] .tree-name`);
    await waitFor(`cull.folder.startsWith('2026.11.29') && cull.complete && cull.grid.items.some((e) => e.path.includes('/'))`, 10000, 'sub-folder files');
    check(await js(`!document.querySelector('#cull-banner').classList.contains('hidden')`), 'unreadable sub-folder noted');
    await shot('cull-subfolders');
    await click(`#cull-tree .tree-row[data-path="2026.11.28 - Robotics Finals"] .tree-name`);
    await waitFor(`cull.folder === '2026.11.28 - Robotics Finals' && cull.complete && cull.grid.items.length > 100`, 10000, 'back');
    await waitFor(`[...cull.entries.values()].every((e) => e.info_ready)`, 20000, 'info');
  });
  await step('cull: list and loupe views, sorting', async () => {
    await click('#cull-views .view-btn[data-view="list"]');
    await waitFor(`cull.view === 'list' && document.querySelectorAll('#cull-grid .cell-row').length > 5`);
    await shot('cull-list');
    await click('#cull-views .view-btn[data-view="loupe"]');
    await waitFor(`cull.view === 'loupe' && document.querySelector('#loupe-stage img')`, 10000, 'loupe image');
    await shot('cull-loupe');
    await click('#cull-views .view-btn[data-view="grid"]');
    await select('#cull-sort', 'name');
    await waitFor(`cull.sort === 'name'`);
    const names = await js(`cull.grid.items.slice(0, 5).map((e) => e.name)`);
    check(names.join() === [...names].sort((a, b) => a.localeCompare(b, undefined, { numeric: true })).join(), 'sorted by name');
    await select('#cull-sort', 'capture');
  });
  await step('cull: filter panel', async () => {
    await click('#cull-filter-toggle');
    await js(`toggleFilter('type', 'raw')`);
    await waitFor(`cull.grid.items.length > 0 && cull.grid.items.every((e) => e.kind === 'raw')`, 5000, 'only RAW');
    await shot('cull-filter');
    await js(`clearFilter()`);
    await click('#cull-filter-toggle');
  });
  await step('full screen photo and 100% view', async () => {
    const p = await js(`cull.grid.items.find((e) => e.kind === 'raw' && e.pair).path`);
    await js(`cull.grid.scrollTo(cull.grid.indexOf.get(${JSON.stringify(p)}))`);
    await click(`#cull-grid .cell[data-path="${p}"]`, 2);
    await waitFor(`viewer.open && document.querySelector('#viewer-stage').dataset.clear === ${JSON.stringify(p)}`, 10000, 'clear picture');
    await shot('viewer');
    await click('#viewer-stage');
    await waitFor(`viewer.zoomed && !viewer.zoomBusy`, 15000, '100%');
    check(await js(`document.querySelector('#viewer-note').textContent.length > 0`), 'paired JPEG note shown');
    await shot('viewer-100');
    await key('ArrowRight');
    await waitFor(`viewer.open && !viewer.zoomed`, 5000, 'next photo');
    await key('Escape');
    await waitFor(`!viewer.open`, 5000, 'closed');
  });
  await step('full screen video (mock video)', async () => {
    const p = await js(`cull.grid.items.find((e) => e.kind === 'video').path`);
    await js(`cull.grid.scrollTo(cull.grid.indexOf.get(${JSON.stringify(p)}))`);
    await click(`#cull-grid .cell[data-path="${p}"]`, 2);
    await waitFor(`viewer.open && (!document.querySelector('#viewer-video').classList.contains('hidden') || !document.querySelector('#viewer-message').classList.contains('hidden'))`, 15000, 'video or message');
    await sleep(1200);
    const playing = await js(`(() => { const v = document.querySelector('#viewer-video'); return !v.classList.contains('hidden') && v.readyState >= 1; })()`);
    check(playing || await js(`!document.querySelector('#viewer-message').classList.contains('hidden')`), 'video shown or handled message');
    await shot('viewer-video');
    await key('Escape');
    await waitFor(`!viewer.open`, 5000, 'closed');
  });
  await step('marks: rate, label, undo, failed write', async () => {
    const p = await js(`cull.grid.items.find((e) => e.kind === 'jpeg' && !e.rating && !e.label && !e.rejected).path`);
    await js(`cull.grid.scrollTo(cull.grid.indexOf.get(${JSON.stringify(p)}))`);
    await click(`#cull-grid .cell[data-path="${p}"]`);
    await key('4');
    await waitFor(`cull.entries.get(${JSON.stringify(p)}).rating === 4 && marking.remaining === 0 && !marking.pending.size`, 10000, 'rating saved');
    await key('6');
    await waitFor(`cull.entries.get(${JSON.stringify(p)}).label === 'Red' && !marking.pending.size`, 10000, 'label saved');
    await key('z', 2);
    await waitFor(`cull.entries.get(${JSON.stringify(p)}).label === null && marking.remaining === 0`, 10000, 'undo');
    const ro = 'IMG_4013.CR3';
    await js(`cull.grid.scrollTo(cull.grid.indexOf.get(${JSON.stringify(ro)}))`);
    await click(`#cull-grid .cell[data-path="${ro}"]`);
    await key('2');
    await waitFor(`marking.failed.has(${JSON.stringify(ro)})`, 10000, 'read-only write failed');
    check(await js(`document.querySelector('#notice').classList.contains('error-notice')`), 'failure announced');
    await shot('marks-failed');
  });
  await step('DNG marking question', async () => {
    const p = 'IMG_4192.DNG';
    await js(`cull.grid.scrollTo(cull.grid.indexOf.get(${JSON.stringify(p)}))`);
    await click(`#cull-grid .cell[data-path="${p}"]`);
    await key('5');
    await waitFor(`!document.querySelector('#mark-dng').classList.contains('hidden')`, 5000, 'DNG dialog');
    await shot('mark-dng');
    await click('#mark-dng-allow');
    await waitFor(`cull.entries.get(${JSON.stringify(p)}).rating === 5`, 10000, 'DNG rated');
  });
  await step('sync marks preview and apply', async () => {
    await click('#cull-sync');
    await waitFor(`tidy.sync && tidy.sync.preview`, 10000, 'sync preview');
    const counts = await js(`(({ will_sync, conflicts, unpaired, no_marks }) => [will_sync.length, conflicts.length, unpaired.length, no_marks])(tidy.sync.preview)`);
    check(counts[0] + counts[1] > 0 && counts[2] > 0, `will sync / conflicts / unpaired (${counts})`);
    await shot('sync');
    if (!(await js(`document.querySelector('#sync-confirm').disabled`))) {
      await click('#sync-confirm');
      await waitFor(`!tidy.sync && marking.remaining === 0 && !marking.stepping`, 15000, 'synced');
    } else await click('#sync-cancel');
  });
  await step('delete to Recycle Bin with pair option', async () => {
    const p = await js(`cull.grid.items.find((e) => e.kind === 'jpeg' && e.pair).path`);
    await js(`cull.grid.scrollTo(cull.grid.indexOf.get(${JSON.stringify(p)}))`);
    await click(`#cull-grid .cell[data-path="${p}"]`);
    await key('Delete');
    await waitFor(`tidy.del && tidy.del.preview`, 5000, 'delete preview');
    check(await js(`!document.querySelector('#del-pairs-row').classList.contains('hidden')`), 'pair option offered');
    await click('#del-pairs');
    await waitFor(`tidy.del.preview && tidy.del.preview.include_pairs && tidy.del.preview.files === 2`, 5000, 'pair included');
    await shot('delete');
    await click('#del-confirm');
    await waitFor(`!tidy.del && !cull.entries.has(${JSON.stringify(p)})`, 10000, 'deleted');
  });
  await step('delete refused (Recycle Bin disabled)', async () => {
    await panelSelect('deleteRefuse', 'delete.refused.bin_disabled');
    await click('#cull-grid .cell');
    await key('Delete');
    await waitFor(`tidy.del && tidy.del.preview && tidy.del.preview.refused`, 5000, 'refused');
    check(await js(`document.querySelector('#del-refused').dataset.code`) === 'delete.refused.bin_disabled', 'refusal code');
    await shot('delete-refused');
    await click('#del-cancel');
    await panelSelect('deleteRefuse', '');
  });
  await step('focus check: progress, strictness, review, one-click delete', async () => {
    await panelSelect('speed', 'normal');
    await click('#cull-focus-toggle');
    await click('#focus-start');
    await waitFor(`!document.querySelector('#focus-progress').classList.contains('hidden') && focusUi.running && focusUi.running.done > 0`, 10000, 'progress');
    await shot('focus-progress');
    await panelSelect('speed', 'fast');
    await waitFor(`!focusUi.running && focusUi.results.size > 50`, 60000, 'finished');
    const soft = async (level) => {
      await click(`#focus-levels button[data-level="${level}"]`);
      return js(`Number(document.querySelector('#focus-counts [data-count="soft"] .num').textContent)`);
    };
    const loose = await soft(0);
    const strict = await soft(100);
    check(strict > loose, `stricter finds more (${loose} → ${strict})`);
    await soft(50);
    await click('#focus-review');
    await waitFor(`focusReviewing() && cull.grid.items.every((e) => e.focus_state === 'soft')`, 5000, 'review view');
    await shot('focus-review');
    await click('#focus-review');
    await click('#focus-delete');
    await waitFor(`tidy.del && tidy.del.preview && tidy.del.focus && tidy.del.focus.plan`, 5000, 'one-click preview');
    check(await js(`!tidy.del.preview.refused && tidy.del.preview.files > 0`), 'candidates to delete');
    await shot('focus-delete');
    const before = await js(`cull.entries.size`);
    await click('#del-confirm');
    await waitFor(`!tidy.del && cull.entries.size < ${before}`, 10000, 'deleted soft photos');
  });
  await step('cull screens have no text in the other language', async () => noOtherLanguage('cull'));
  await step('mock panel opens', async () => {
    await click('.mock-toggle');
    await waitFor(`!document.querySelector('.mock-panel').hidden`);
    await shot('mock-panel');
    await noOtherLanguage('mock panel');
    await click('.mock-toggle');
  });
  await step('no uncaught exceptions or console errors', async () => {
    check(cdp.pageErrors.length === 0, cdp.pageErrors.slice(0, 5).join(' | '));
  });
  cdp.ws.close();
}

/** 编辑器的画面：节点不重叠，箭头不穿过别的节点，文字不超出节点。返回问题清单。 */
const GRAPH_PROBLEMS = `(() => {
  const out = [];
  const nodes = [...document.querySelectorAll('.ng-card, .ng-folder')];
  const box = (n) => n.getBoundingClientRect();
  const name = (n) => n.dataset.card ?? (n.dataset.path || 'root');
  nodes.forEach((a, i) => nodes.slice(i + 1).forEach((b) => {
    const p = box(a); const q = box(b);
    if (p.left < q.right && q.left < p.right && p.top < q.bottom && q.top < p.bottom) out.push('overlap: ' + name(a) + ' / ' + name(b));
  }));
  const world = document.querySelector('.ng-wires').getScreenCTM();
  const folders = [...document.querySelectorAll('.ng-folder')].map((n) => [name(n), box(n)]);
  for (const w of document.querySelectorAll('.ng-wire')) {
    const len = w.getTotalLength();
    for (let k = 0; k <= 60; k++) {
      const m = w.getPointAtLength((len * k) / 60).matrixTransform(world);
      for (const [id, q] of folders) if (m.x > q.left + 1 && m.x < q.right - 1 && m.y > q.top + 1 && m.y < q.bottom - 1) { out.push('arrow through ' + id); k = 99; break; }
    }
  }
  for (const n of document.querySelectorAll('.ng-foot, .ng-line, .ng-head')) if (n.scrollWidth > n.clientWidth + 1) out.push('clipped: ' + n.textContent);
  const f = box(document.querySelector('#flow-editor'));
  for (const b of document.querySelectorAll('.flow-bar > *, .flow-bar .select, .flow-bar input, .flow-foot > *')) {
    const q = box(b);
    if (q.width && (q.left < f.left || q.right > f.right || q.bottom > f.bottom)) out.push('outside: ' + (b.id || b.className));
  }
  return [...new Set(out)];
})()`;

/** 项目文件夹结构：第 3 步的摘要和全屏编辑器（连接、移除、新建、改名、拖动、撤销、整理），拷贝结果，设置里的模板。 */
async function runStructure(port, lang) {
  const cdp = await connect(port);
  const d = driver(cdp, path.join(OUT, lang, 'structure'));
  const { js, waitFor, click, key, typeInto, select, shot, drag } = d;
  fs.rmSync(path.join(OUT, lang, 'structure'), { recursive: true, force: true });
  fs.mkdirSync(path.join(OUT, lang, 'structure'), { recursive: true });
  const step = async (name, fn) => {
    try {
      await fn();
      passes++;
      console.log(`[${lang}] PASS structure: ${name}`);
    } catch (e) {
      failures++;
      console.log(`[${lang}] FAIL structure: ${name}: ${String(e.message || e).split('\n')[0]}`);
      try { await shot(`FAIL-${name.replace(/[^a-z0-9]+/gi, '-')}`); } catch { /* ignore */ }
    }
  };
  const open = async (query, ready) => {
    await cdp.send('Page.navigate', { url: `${PAGE}?${query}&lang=${lang}` });
    await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 30000, 'init');
    await waitFor(ready, 15000, query);
    // 备份对比出来时上面会多出几行：等版面定下来再点。
    await waitFor(`backup.dto && backup.dto.status === 'ready'`, 15000, 'classification');
    await sleep(300);
  };
  const mouse = (type, at, extra = {}) => cdp.send('Input.dispatchMouseEvent', { type, x: at.x, y: at.y, button: 'left', clickCount: 1, ...extra });
  const press = async (at, button = 'left') => {
    await mouse('mouseMoved', at, { button: 'none' });
    await mouse('mousePressed', at, { button });
    await mouse('mouseReleased', at, { button });
    await sleep(60);
  };
  const dragBy = async (from, dx, dy) => {
    await mouse('mouseMoved', from, { button: 'none' });
    await mouse('mousePressed', from);
    for (let i = 1; i <= 5; i++) await mouse('mouseMoved', { x: from.x + (dx * i) / 5, y: from.y + (dy * i) / 5 }, { buttons: 1 });
    await mouse('mouseReleased', { x: from.x + dx, y: from.y + dy });
    await sleep(60);
  };
  /** 一个节点上不是按钮的地方。 */
  const at = async (selector, fx = 0.3, fy = 0.75) => {
    const p = await js(`(() => { const n = document.querySelector(${JSON.stringify(selector)}); if (!n) return null; const q = n.getBoundingClientRect(); return { x: q.x + q.width * ${fx}, y: q.y + q.height * ${fy} }; })()`);
    if (!p) throw new Error(`element not found: ${selector}`);
    return p;
  };
  const box = (selector) => js(`(() => { const q = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: q.x, y: q.y }; })()`);
  const folder = (p) => `.ng-folder[data-path="${p}"]`;
  const type = (n) => `.ng-card:nth-child(${n[0]}) .ng-type:nth-child(${n[1] + 1})`;
  /** 类型 → 文件夹：['raw=RAW', …]（第 3 步的键是 相机、日期、类型）。 */
  const links = () => js(`[...new Set([...flowEditor.graph.doc().links].map(([k, f]) => k.split('\\n').filter((x) => !/^\\d{4}-/.test(x)).map((x) => x.split('|').pop().trim() || x).join('/') + '=' + f))]`);
  const goes = (kind) => js(`flowEditor.graph.doc().links.get('${kind}')`);
  const doc = () => js(`JSON.stringify([flowEditor.graph.doc().folders, [...flowEditor.graph.doc().links]])`);
  const editorOpen = () => js(`!document.querySelector('#flow-editor').classList.contains('hidden')`);
  const openEditor = async () => {
    await js(`document.querySelector('#structure-box').scrollIntoView({ block: 'end' })`);
    await click('#structure-edit');
    await waitFor(`!document.querySelector('#flow-editor').classList.contains('hidden')`, 3000, 'editor open');
    await sleep(200);
  };
  const back = async () => {
    await click('#flow-back');
    await waitFor(`document.querySelector('#flow-editor').classList.contains('hidden')`, 3000, 'editor closed');
  };
  const tidyPicture = async () => { const bad = await js(GRAPH_PROBLEMS); check(!bad.length, bad.join(', ')); };
  const wireMiddle = (id, to) => js(`(() => { const p = [...document.querySelectorAll('.ng-hit')].find((n) => n.dataset.wire === ${JSON.stringify(id)} && n.dataset.to === ${JSON.stringify(to)});
    const m = p.getPointAtLength(p.getTotalLength() * 0.75).matrixTransform(p.getScreenCTM()); return { x: m.x, y: m.y }; })()`);
  const summary = () => js(`[...document.querySelectorAll('#structure-summary li')].map((n) => n.textContent)`);
  const choice = () => js(`document.querySelector('#structure-choice').value`);

  await step('one camera: a line and a button; every type still has an arrow', async () => {
    await open('scene=ready', `grouping.view && document.querySelector('#structure-choice').value`);
    check(await choice() === 'flat', 'flat by default');
    check(await js(`document.querySelector('#structure-summary').classList.contains('hidden')`), 'no summary without subfolders');
    await openEditor();
    const n = await js(`document.querySelectorAll('.ng-type').length`);
    check(n > 0 && await js(`document.querySelectorAll('.ng-wire').length`) === n, 'one arrow per type');
    check(await js(`document.querySelectorAll('.ng-hit').length`) === 0, 'arrows to the project folder cannot be removed');
    await tidyPicture();
    await shot('single-camera');
    await key('Escape');
    check(!(await editorOpen()) && await choice() === 'flat', 'Esc goes back, nothing changed');
  });
  await step('two cameras: summary and one box per camera', async () => {
    await open('scene=structure', `document.querySelector('#structure-choice').value === 'camera'`);
    check((await summary()).length === 2 && /^Fuji\D*\d+/.test((await summary())[0]), `summary ${await summary()}`);
    await shot('summary');
    await openEditor();
    check(await js(`document.querySelectorAll('.ng-card').length`) === 2, 'two boxes');
    check((await links()).every((x) => /FUJI.*=Fuji$|NIKON.*=Nikon$|1.*=(Fuji|Nikon)$/.test(x)), `links ${await links()}`);
    await tidyPicture();
    await shot('two-cameras');
  });
  await step('presets in the editor: keep together, by type, undo', async () => {
    await select('#flow-choice', 'flat');
    check(await js(`[...flowEditor.graph.doc().links.values()].every((f) => f === '')`), 'all in the project folder');
    await select('#flow-choice', 'type');
    check(await js(`flowEditor.graph.doc().folders.join()`) === 'RAW,JPEG,VIDEO', 'by type');
    await click('#flow-undo');
    await click('#flow-undo');
    check(await js(`document.querySelector('#flow-choice').value === 'camera' && document.querySelector('#flow-undo').disabled`), 'back to the start');
  });
  await step('click a type, then a folder; the total stays the same', async () => {
    const total = await js(`structureSources().reduce((n, x) => n + x.files, 0)`);
    await press(await at(type([2, 1])));
    check(await js(`document.querySelectorAll('.ng-type.picked').length`) === 1, 'type picked');
    check(await js(`document.querySelector('#flow-hint').textContent === T('structure.hint.pick_folder', { source: 'RAW' })`), 'the hint says what to do next');
    await mouse('mouseMoved', await at('.nodegraph', 0.45, 0.8), { button: 'none' });
    await shot('picked');
    await press(await at(folder('Fuji')));
    check(await js(`structureSources().filter((x) => /NIKON/.test(x.camera) && x.kind === 'raw').every((x) => flowEditor.graph.doc().links.get(StructureRules.keyOf(x)) === 'Fuji')`), 'Nikon RAW goes to Fuji');
    check(await js(`document.querySelector('#flow-choice').value`) === 'custom', 'becomes custom');
    const sum = await js(`[...StructureRules.counts(structureSources(), flowEditor.graph.doc().links).values()].reduce((n, c) => n + c.files, 0)`);
    check(sum === total, `counts add up (${sum} / ${total})`);
  });
  await step('the other way round, a whole camera, and dragging from the port', async () => {
    await press(await at(folder('')));
    check(await js(`!!document.querySelector('.ng-folder.root.picked')`), 'folder picked first');
    await press(await at(type([2, 1])));
    check(await js(`document.querySelectorAll('.ng-hit').length`) === await js(`document.querySelectorAll('.ng-type').length`) - 1, 'one type in the project folder');
    await press(await at('.ng-card:nth-child(2) .ng-card-head', 0.4, 0.5));
    await press(await at(folder('Fuji')));
    check(await js(`[...flowEditor.graph.doc().links.values()].every((f) => f === 'Fuji')`), 'the whole camera is linked at once');
    await drag(`${type([2, 1])} .ng-port`, `${folder('Nikon')} b`, () => shot('dragging-arrow'));
    check(await js(`[...flowEditor.graph.doc().links.values()].includes('Nikon')`), 'dragging from the port links too');
  });
  await step('new folders inside each other, bad names, rename', async () => {
    await click(`${folder('')} [data-tool=add]`);
    await waitFor(`document.activeElement.classList.contains('ng-name')`, 3000, 'name field focused');
    await cdp.send('Input.insertText', { text: 'fuji' });
    await key('Enter');
    check(await js(`document.querySelector('.ng-problem').textContent === T('structure.graph.name_used') && document.activeElement.classList.contains('ng-name')`), 'duplicate name is explained in place');
    await shot('name-used');
    await js(`document.activeElement.select()`);
    await cdp.send('Input.insertText', { text: 'EXPORTED' });
    await key('Enter');
    await click(`${folder('EXPORTED')} [data-tool=add]`);
    await cdp.send('Input.insertText', { text: 'Web' });
    await key('Enter');
    check(await js(`flowEditor.graph.doc().folders.includes('EXPORTED/Web')`), 'nested folder');
    await click(`${folder('EXPORTED')} [data-tool=rename]`);
    await cdp.send('Input.insertText', { text: 'Never' });
    await key('Escape');
    check(await editorOpen() && await js(`flowEditor.graph.doc().folders.includes('EXPORTED')`), 'Esc only cancels renaming');
    await click(`${folder('EXPORTED')} [data-tool=rename]`);
    await cdp.send('Input.insertText', { text: 'Final' });
    // 改到一半直接点下级的按钮：先改好名字，再执行。
    await click(`${folder('EXPORTED/Web')} [data-tool=add]`);
    await cdp.send('Input.insertText', { text: 'Small' });
    await key('Enter');
    check(await js(`flowEditor.graph.doc().folders.includes('Final/Web/Small')`), `renamed with its subfolders ${await js(`flowEditor.graph.doc().folders.join()`)}`);
    check(await js(`!document.querySelector('${folder('Final/Web/Small')} [data-tool=add]')`), 'no deeper than three levels');
    await tidyPicture();
    await shot('nested');
  });
  await step('drag nodes: links stay, positions change, tidy up and undo', async () => {
    const before = await doc();
    const [f0, c0] = [await box(folder('Nikon')), await box('.ng-card:nth-child(1)')];
    await dragBy(await at(folder('Nikon')), 60, 90);
    await dragBy(await at(`${type([1, 1])} .ng-line`, 0.8, 0.5), 10, 40);
    const [f1, c1] = [await box(folder('Nikon')), await box('.ng-card:nth-child(1)')];
    check(Math.abs(f1.x - f0.x - 60) < 2 && Math.abs(f1.y - f0.y - 90) < 2, 'folder moved');
    check(Math.abs(c1.y - c0.y - 40) < 2, 'dragging a type moves the whole box');
    check(await doc() === before && await js(`!document.querySelector('.picked')`), 'dragging does not link anything');
    await shot('dragged');
    await click(`${folder('')} [data-tool=add]`);
    await key('Enter');
    check(await js(`(() => { const r = [...document.querySelectorAll('.ng-folder')].map((n) => n.getBoundingClientRect()); const n = r.pop();
      return r.every((q) => q.right <= n.left || n.right <= q.left || q.bottom <= n.top || n.bottom <= q.top); })()`), 'a new folder finds a free place');
    check(Math.abs((await box(folder('Nikon'))).y - f1.y) < 80, 'the others stay where they were');
    await click('#flow-tidy');
    await tidyPicture();
    for (let i = 0; i < 4; i++) await click('#flow-undo');
    check(await doc() === before, 'undo brings the structure back');
  });
  await step('remove arrows: click and right click; delete a folder', async () => {
    const fuji = await js(`document.querySelector('.ng-type').dataset.type`);
    const first = await wireMiddle(fuji, 'Fuji');
    await mouse('mouseMoved', first, { button: 'none' });
    await sleep(80);
    check(await js(`!document.querySelector('.ng-cut').classList.contains('hidden') && document.querySelector('#flow-hint').textContent === T('structure.hint.cut', { source: 'RAW' })`), 'pointing at an arrow offers to remove it');
    await shot('arrow-hover');
    await press(first);
    const inRoot = () => js(`document.querySelectorAll('.ng-type').length - document.querySelectorAll('.ng-hit').length`);
    check(await inRoot() === 1, 'click removes it: the files go to the project folder');
    const second = await js(`document.querySelectorAll('.ng-type')[1].dataset.type`);
    await press(await wireMiddle(second, 'Fuji'), 'right');
    check(await inRoot() === 2, 'right click removes it too');
    check(await js(`document.querySelectorAll('.ng-wire').length === document.querySelectorAll('.ng-type').length`), 'still one arrow per type');
    await click(`${folder('Fuji')} [data-tool=remove]`);
    check(await js(`!flowEditor.graph.doc().folders.includes('Fuji') && [...flowEditor.graph.doc().links.values()].every((f) => f === '' || f === 'Nikon')`), 'its types go to the project folder');
    await click('#flow-undo');
  });
  await step('go back: used for this copy; open again: tidy', async () => {
    const before = await doc();
    await back();
    check(await choice() === 'custom', 'custom');
    check((await summary()).some((x) => x.startsWith('Final / Web / Small')), `summary lists empty folders: ${await summary()}`);
    await openEditor();
    check(await doc() === before, 'same structure');
    await tidyPicture();
    await key('Escape');
  });
  await step('copy: files land in the chosen folders, empty folders included', async () => {
    await js(`document.querySelector('[data-mock=speed]').value = 'fast'; document.querySelector('[data-mock=speed]').dispatchEvent(new Event('change'))`);
    await waitFor(`!document.querySelector('#btn-start').disabled`, 15000, 'start enabled');
    const request = await js(`structureRequest()`);
    check(request.folders.includes('Final/Web/Small'), `folders ${request.folders}`);
    await click('#btn-start');
    await waitFor(`document.querySelector('#result-icon').classList.contains('ok') && !document.querySelector('#result-box').classList.contains('hidden')`, 40000, 'copied');
    const dirs = await js(`api.listSubdirs(state.lastTargets[0].split('\\\\').pop()).then((r) => r.map((x) => x.name))`);
    check(dirs.includes('Fuji') && dirs.includes('Nikon'), `folders ${dirs}`);
  });
  await step('several projects: the same structure, dates left to the groups', async () => {
    await open('scene=structure', `document.querySelector('#structure-choice').value === 'camera'`);
    await openEditor();
    await click('#flow-date');
    check(await js(`document.querySelectorAll('.ng-card').length`) === 3, 'one box per camera and day');
    await tidyPicture();
    await shot('by-date');
    await back();
    await click('input[name=copy-mode][value=multi]');
    await openEditor();
    check(await js(`document.querySelector('.ng-folder.root b').textContent === T('structure.root_each')`), 'root node says each project');
    check(await js(`document.querySelector('#flow-date-row').classList.contains('hidden') && document.querySelectorAll('.ng-card').length === 2`), 'no split by date');
    await shot('several-projects');
    await back();
  });
  await step('settings: new template, already linked; names are checked in place', async () => {
    await open('scene=structure', `document.querySelector('#structure-choice').value === 'camera'`);
    await click('#btn-settings');
    await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`);
    await select('#set-hash', 'sha256'); // 没保存的改动：编辑模板时不能丢，也不能顺带保存
    await click('#set-template-add');
    check(await editorOpen(), 'full window editor');
    check(await js(`(() => { const q = document.querySelector('#flow-editor').getBoundingClientRect(); return q.width === innerWidth && q.height === innerHeight; })()`), 'covers the whole window');
    check(JSON.stringify(await Promise.all(['raw', 'jpeg', 'heif', 'mov', 'mp4', 'video', 'audio', 'other'].map(goes))) === '["RAW","JPEG","JPEG","VIDEO","VIDEO","VIDEO","",""]', 'default links');
    await tidyPicture();
    await shot('new-template');
    await typeInto('#flow-name', ' ');
    await click('#flow-back');
    check(await editorOpen() && await js(`document.querySelector('#flow-error').textContent === T('structure.template.name_empty')`), 'an empty name is explained, the editor stays');
    await shot('name-empty');
    await typeInto('#flow-name', 'Standard');
    await press(await at('.ng-type[data-type=mov]'));
    await press(await at(folder('')));
    await click(`${folder('')} [data-tool=add]`);
    await cdp.send('Input.insertText', { text: 'EXPORTED' });
    await key('Enter');
    check(await js(`document.querySelector('${folder('EXPORTED')} .ng-sub').textContent === T('structure.template.empty_folder')`), 'an empty folder says so');
    await select('#flow-camera', 'outer');
    const scroll = await js(`document.querySelector('#settings .sheet-scroll').scrollTop`);
    await back();
    check(await js(`document.querySelector('#settings .sheet-scroll').scrollTop`) === scroll && await js(`document.activeElement.classList.contains('template-edit')`), 'back at the same place in Settings');
    const saved = await js(`api.getSettings()`);
    const t = saved.folder_templates[0];
    check(saved.folder_templates.length === 1 && t.name === 'Standard' && t.mov === '' && t.mp4 === 'VIDEO' && t.by_camera === 'outer' && t.folders.includes('EXPORTED'), `saved at once ${JSON.stringify(t)}`);
    check(saved.hash_algorithm === 'blake3' && await js(`draft.hash_algorithm`) === 'sha256', 'other changes are neither saved nor lost');
    await shot('settings');
  });
  await step('settings: edit again, duplicate name, use as default', async () => {
    await click('#set-template-add');
    await typeInto('#flow-name', 'standard');
    check(await js(`!document.querySelector('#flow-error').classList.contains('hidden')`), 'duplicate name shown while typing');
    await typeInto('#flow-name', 'Second');
    check(await js(`document.querySelector('#flow-error').classList.contains('hidden')`), 'the message goes away');
    await back();
    await click('.structure-row:nth-child(3) .template-edit');
    check(await goes('mov') === '' && await js(`document.querySelector('#flow-name').value`) === 'Standard', 'opens as saved');
    await tidyPicture();
    await typeInto('#flow-name', 'Other');
    await key('Escape');
    check(await editorOpen() && await js(`document.querySelector('#flow-name').value`) === 'Standard', 'Esc in the name only restores the name');
    await key('Escape');
    check(!(await editorOpen()) && await js(`!document.querySelector('#settings').classList.contains('hidden')`), 'Esc goes back to Settings, not further');
    await click('#set-structure .structure-row:nth-child(3) input');
    await click('#set-save');
    await waitFor(`document.querySelector('#settings').classList.contains('hidden')`, 5000, 'saved');
    await waitFor(`grouping.view && document.querySelector('#structure-choice').value.startsWith('template:')`, 15000, 'template is the default');
    const now = await js(`[...new Set(currentStructure().assign.values())]`);
    check(['Fuji/RAW', 'Fuji/JPEG', 'Fuji', 'Nikon/RAW', 'Nikon/JPEG'].every((x) => now.includes(x)), `links ${now}`);
    await js(`document.querySelector('#structure-box').scrollIntoView({ block: 'end' })`);
    await shot('template-applied');
  });
  await step('no page errors', async () => check(!cdp.pageErrors.length, cdp.pageErrors.slice(0, 3).join(' | ')));
  cdp.ws.close();
}

/** --scenes：每个 ?scene= 都打开一次，等它点到位后截图，并确认没有报错。 */
const SCENE_WAIT = {
  // [最长等待毫秒, 到位的条件]
  ready: [8000, `document.querySelector('#project').value === 'Dt.Walk'`],
  exists: [10000, `!document.querySelector('#exists-box').classList.contains('hidden')`],
  copying: [15000, `copyJob.percent > 8`],
  verifying: [15000, `document.querySelector('#bar-fill').classList.contains('verifying')`],
  already: [12000, `!document.querySelector('#result-box').classList.contains('hidden')`],
  success: [15000, `document.querySelector('#result-icon').classList.contains('ok')`],
  'verify-fail': [15000, `document.querySelector('#result-icon').classList.contains('fail')`],
  error: [25000, `document.querySelector('#result-icon').classList.contains('warn')`],
  'copying-multi': [25000, `copyJob.running && copyJob.targets.length > 1 && copyJob.progress && copyJob.percent > 3`],
  'copying-other': [25000, `copyJob.running && state.selectedKey !== copyJob.cardKey && !document.querySelector('#setup-view').classList.contains('hidden') && document.querySelectorAll('#scope-date-list li').length > 0`],
  paused: [15000, `copyJob.paused`],
  'cancel-confirm': [15000, `cancelDialog.open && !document.querySelector('#cancel-confirm').disabled`],
  discarding: [20000, `copyJob.phase === 'discarding' && copyJob.percent > 20`],
  cancelled: [30000, `!copyJob.open && !document.querySelector('#notice').classList.contains('hidden') && document.querySelector('#job-view').classList.contains('hidden')`],
  'cancel-kept': [30000, `document.querySelectorAll('#result-failures li').length === 3`],
  dates: [10000, `scope.dates && scope.dates.length === 1`],
  grouping: [10000, `document.querySelectorAll('.group-card').length > 1`],
  'grouping-fixed': [12000, `grouping.view && grouping.view.cameras.some((c) => c.offset_minutes === -30)`],
  backup: [10000, `document.querySelectorAll('#class-list .class-files li').length > 0`],
  'blocked-gone': [10000, `document.querySelector('#start-guide').dataset.code === 'only_gone'`],
  'blocked-mixed': [10000, `document.querySelector('#start-guide').dataset.code === 'only_excluded'`],
  'blocked-backed': [10000, `document.querySelector('#start-guide').dataset.code === 'all_backed'`],
  'blocked-dates': [10000, `document.querySelector('#start-guide').dataset.code === 'no_dates'`],
  'blocked-analysis': [10000, `document.querySelector('#start-guide').dataset.code === 'compare_unavailable'`],
  scope: [10000, `document.querySelector('#scope-suspect').checked`],
  index: [5000, `document.querySelector('#index-bar').dataset.state === 'preparing'`],
  'storage-offline': [8000, `!document.querySelector('#root-state').classList.contains('hidden') && document.querySelector('#root-state').classList.contains('bad')`],
  verify: [10000, `!!state.verifying`],
  'verify-done': [15000, `verification.dto && verification.dto.status === 'done'`],
  clear: [20000, `!document.querySelector('#clear-modal').classList.contains('hidden') && clearing.preview && clearing.preview.allowed`],
  'clear-refused': [20000, `clearing.preview && clearing.preview.reason_code === 'clear.refused.pagefile'`],
  'clear-format': [25000, `clearing.preview && clearing.preview.mode === 'format' && clearing.preview.breakdown?.unbacked.files > 0`],
  'clear-format-refused': [25000, `clearing.preview && clearing.preview.mode === 'format' && clearing.preview.reason_code === 'clear.refused.fat32_too_large'`],
  'clear-warn': [20000, `!document.querySelector('#clear-warn').classList.contains('hidden')`],
  clearing: [25000, `document.querySelector('#progress-box').dataset.kind === 'clear-delete' && !document.querySelector('#progress-box').classList.contains('hidden')`],
  'clear-done': [30000, `document.querySelector('#result-title').textContent === T('clear.result.done')`],
  structure: [15000, `document.querySelectorAll('#structure-summary li').length === 2`],
  'structure-editor': [15000, `document.querySelectorAll('#flow-graph .ng-card').length === 2`],
  'structure-types': [15000, `document.querySelectorAll('#flow-graph .ng-card').length === 3`],
  'structure-template': [15000, `document.querySelectorAll('#structure-summary li').length > 3`],
  'settings-structure': [15000, `document.querySelectorAll('#flow-graph .ng-type').length === 8`],
  settings: [8000, `!document.querySelector('#settings').classList.contains('hidden')`],
  cull: [15000, `cull.grid && document.querySelectorAll('#cull-grid .cell.loaded').length > 5`],
  'cull-list': [15000, `cull.view === 'list'`],
  'cull-loupe': [15000, `cull.view === 'loupe' && document.querySelector('#loupe-stage img')`],
  'cull-filter': [15000, `CullFilter.isActive(cull.filter)`],
  'cull-info': [15000, `cull.infoPanel`],
  'cull-viewer': [15000, `viewer.open && document.querySelector('#viewer-stage').dataset.clear`],
  'cull-video': [15000, `viewer.open && !document.querySelector('#viewer-video').classList.contains('hidden')`],
  'cull-marks': [15000, `marking.failed.size > 0`],
  'cull-dng': [15000, `!document.querySelector('#mark-dng').classList.contains('hidden')`],
  'cull-sync': [15000, `tidy.sync && tidy.sync.preview`],
  'cull-delete': [15000, `tidy.del && tidy.del.preview && !tidy.del.preview.refused`],
  'cull-delete-refused': [15000, `tidy.del && tidy.del.preview && tidy.del.preview.refused`],
  'cull-focus': [15000, `focusUi.running && focusUi.running.done > 0`],
  'cull-focus-review': [30000, `focusReviewing()`],
  'cull-focus-delete': [30000, `tidy.del && tidy.del.focus && tidy.del.preview`],
  'cull-offline': [10000, `cull.started && !document.querySelector('#cull-message').classList.contains('hidden')`],
  'cull-task': [15000, `cull.section === 'cull' && document.querySelector('#task-bar').dataset.status === 'running'`],
};
async function runScenes(port) {
  const cdp = await connect(port);
  fs.rmSync(path.join(OUT, 'scenes'), { recursive: true, force: true });
  const d = driver(cdp, path.join(OUT, 'scenes'));
  const names = await (async () => {
    await cdp.send('Page.navigate', { url: `${PAGE}?lang=en` });
    await d.waitFor(`typeof state !== 'undefined' && document.querySelector('.mock-panel')`, 30000, 'init');
    return d.js(`[...document.querySelectorAll('.mock-panel a')].map((a) => new URLSearchParams(a.search).get('scene'))`);
  })();
  for (const name of names) {
    const before = cdp.pageErrors.length;
    try {
      await cdp.send('Page.navigate', { url: `${PAGE}?scene=${name}&lang=en` });
      await d.waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 30000, 'init');
      const [ms, cond] = SCENE_WAIT[name] || [3000, 'true'];
      await d.waitFor(cond, ms, `scene ${name}`);
      await d.shot(name);
      check(cdp.pageErrors.length === before, cdp.pageErrors.slice(before).join(' | '));
      passes++;
      console.log(`[scene] PASS ${name}`);
    } catch (e) {
      failures++;
      console.log(`[scene] FAIL ${name}: ${String(e.message || e).split('\n')[0]}`);
      try { await d.shot(`FAIL-${name}`); } catch { /* ignore */ }
    }
  }
  cdp.ws.close();
}

/** --sizes：专注视图和拍摄日期在最小窗口 / 常用窗口、中英文、浅深色下各看一遍：按钮都在窗口里、没有横向溢出。 */
async function runSizes(port) {
  const cdp = await connect(port);
  fs.rmSync(path.join(OUT, 'sizes'), { recursive: true, force: true });
  const d = driver(cdp, path.join(OUT, 'sizes'));
  const names = ['structure', 'structure-editor', 'structure-types', 'structure-template', 'settings-structure', 'dates', 'scope', 'copying', 'copying-multi', 'copying-other', 'paused', 'cancel-confirm', 'discarding', 'cancel-kept', 'cancelled', 'success', 'verify-fail', 'error'];
  for (const [w, h, lang, colors] of [[820, 620, 'en', 'light'], [820, 620, 'zh', 'dark'], [1080, 800, 'zh', 'light']]) {
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: colors }] });
    for (const name of names) {
      const label = `${w}x${h}-${lang}-${colors}-${name}`;
      try {
        await cdp.send('Page.navigate', { url: `${PAGE}?scene=${name}&lang=${lang}` });
        await d.waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 30000, 'init');
        await d.waitFor(SCENE_WAIT[name][1], SCENE_WAIT[name][0], name);
        await sleep(450);
        if (name === 'dates') await d.js(`document.querySelector('#scope-box').scrollIntoView()`);
        if (name === 'structure' || name === 'structure-template') await d.js(`document.querySelector('#structure-box').scrollIntoView({ block: 'end' })`);
        await d.shot(label);
        const bad = await d.js(`(() => {
          const out = [];
          const view = document.querySelector('#job-view');
          const dock = view.classList.contains('hidden') ? '#copy-dock' : '#job-view .job-dock:not(.hidden)';
          for (const b of document.querySelectorAll(dock + ' button, #cancel-modal:not(.hidden) button')) {
            const r = b.getBoundingClientRect();
            if (r.width && (r.left < 0 || r.right > innerWidth || r.top < 0 || r.bottom > innerHeight)) out.push('outside: ' + b.id);
          }
          for (const s of ['#job-scroll', '#setup-view .scroll', '#settings .sheet-scroll', 'html']) {
            const n = document.querySelector(s);
            if (n.scrollWidth > n.clientWidth + 1) out.push('overflow: ' + s);
          }
          return out;
        })()`);
        if (await d.js(`!document.querySelector('#flow-editor').classList.contains('hidden')`)) bad.push(...await d.js(GRAPH_PROBLEMS));
        check(!bad.length, bad.join(', '));
        passes++;
        console.log(`[sizes] PASS ${label}`);
      } catch (e) {
        failures++;
        console.log(`[sizes] FAIL ${label}: ${String(e.message || e).split('\n')[0]}`);
      }
    }
  }
  cdp.ws.close();
}

/**
 * 「开始拷贝」不可用时的引导（V3-7）：原因旁边的操作真的能解决问题，按钮在最小窗口和默认窗口里都看得见。
 * 每个状态：[场景, 名字, 原因代码, 做什么]。
 */
async function runGuides(port, lang) {
  const cdp = await connect(port);
  const out = path.join(OUT, `guide-${lang}`);
  fs.rmSync(out, { recursive: true, force: true });
  const d = driver(cdp, out);
  const { js, waitFor, click, typeInto, shot } = d;
  const code = () => js(`document.querySelector('#start-guide').dataset.code`);
  const waitCode = (c) => waitFor(`document.querySelector('#start-guide').dataset.code === ${JSON.stringify(c)}`, 15000, `guide ${c}`);
  const act = (n = 1) => click(`#start-actions button:nth-child(${n})`);
  const enabled = () => waitFor(`!document.querySelector('#btn-start').disabled`, 10000, 'start enabled');
  const idle = async () => { await sleep(400); check(await js(`!state.running && !state.starting`), 'the copy does not start by itself'); };
  /** 说明和按钮完整可见、不溢出、没有被裁掉。 */
  async function visible() {
    const bad = await js(`(() => {
      const out = [];
      const dock = document.querySelector('#copy-dock').getBoundingClientRect();
      const modal = !document.querySelector('#first-run').classList.contains('hidden');
      for (const n of [...document.querySelectorAll('#start-actions button, #start-hint, #btn-start')]) {
        if (n.id === 'start-hint' && !n.textContent) continue; // 可以开始且没什么要说的
        const r = n.getBoundingClientRect();
        if (!r.width) out.push('not shown: ' + (n.id || n.textContent));
        if (r.left < dock.left || r.right > dock.right + 1 || r.top < dock.top || r.bottom > innerHeight) out.push('outside: ' + (n.id || n.textContent));
        const top = r.width && document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
        if (!modal && r.width && !n.contains(top)) out.push('covered: ' + (n.id || n.textContent));
        if (n.scrollHeight > n.clientHeight + 1) out.push('clipped: ' + (n.id || n.textContent));
      }
      const dockNode = document.querySelector('#copy-dock');
      if (dockNode.scrollWidth > dockNode.clientWidth + 1) out.push('dock overflows');
      if (document.querySelector('#setup-view .scroll').clientHeight < 150) out.push('no room left for the steps');
      return out;
    })()`);
    check(!bad.length, bad.join(', '));
  }
  const cases = [
    ['blocked-gone', 'only_gone', async () => {
      const count = await js(`classCounts().gone`);
      check(await js(`scope.dates.length === 1 && document.querySelector('#date').value === scope.dates[0]`), 'project date follows the selected day with nothing to copy');
      check(!(await js(`document.querySelector('#date-note').textContent`)).includes(await js(`T('date.no_capture')`)), 'no "capture time missing" note');
      await act();
      check(await js(`document.querySelector('#scope-gone').checked && classCounts().included`) === count, 'same as ticking the box');
      await enabled();
      await idle();
      check((await js(`document.querySelector('#start-hint').textContent`)).includes(String(count)), 'the hint says how many files will be copied');
    }],
    ['blocked-mixed', 'only_excluded', async () => {
      await act(2);
      await sleep(600);
      check(await js(`document.querySelectorAll('.spotlight').length`) === 3, 'all three choices are highlighted');
      await act(1);
      check(await js(`scope.gone && scope.suspect && scope.culled`), 'all left-out categories are included');
      await enabled();
      await idle();
    }],
    ['blocked-backed', 'all_backed', async () => {
      await act();
      check(await js(`scope.mode`) === 'all', 'switched to copy everything');
      await enabled();
      await idle();
    }],
    ['blocked-dates', 'no_dates', async () => {
      check(await js(`document.querySelector('#date-note').classList.contains('hidden')`), 'no misleading date note');
      await act(1);
      await sleep(600);
      check(await js(`document.querySelector('#scope-date-list').contains(document.activeElement)`), 'focus is on the date list');
      await act(2);
      await enabled();
    }],
    ['blocked-analysis', 'compare_unavailable', async () => {
      await js(`document.querySelector('[data-mock=analysis]').value = 'ok'; document.querySelector('[data-mock=analysis]').dispatchEvent(new Event('change'))`);
      await act(2);
      await enabled();
    }],
    ['storage-offline', 'storage', async () => {
      await act();
      await waitFor(`!document.querySelector('#root-menu').classList.contains('hidden') && document.querySelector('#root-menu').contains(document.activeElement)`, 5000, 'storage menu open and focused');
    }],
    ['first-run', 'need_root', null],
    ['exists', 'exists', async () => {
      await click('input[name=exists][value=rename]');
      await waitCode('rename');
      await visible();
      await act();
      check(await js(`document.activeElement.id`) === 'project', 'focus in the project name');
    }],
    ['copying-other', 'running', async () => {
      await act();
      await waitFor(`jobVisible()`, 5000, 'back to the progress');
    }],
    ['grouping', 'group_unassigned', async () => {
      await act();
      await sleep(600);
      check(await js(`document.activeElement.id`) === 'loose-all', 'at the unassigned files');
      await click('#loose-all');
      await d.select('#loose-target', 'skip');
      await click('#loose-apply');
      await waitCode('group_name_empty');
      await visible();
      await act();
      await sleep(600);
      check(await js(`document.activeElement.classList.contains('group-name')`), 'focus in the first empty name');
      await typeInto('.group-card:nth-child(1) .group-name', 'Robotics Finals');
      await waitFor(`grouping.view.groups[0].name === 'Robotics Finals'`, 5000, 'name sent');
      const n = await js(`document.querySelectorAll('.group-name').length`);
      for (let i = 2; i <= n; i++) await typeInto(`.group-card:nth-child(${i}) .group-name`, `Session ${i}`);
      await waitCode('group_exists');
      await visible();
      await shot('group-exists');
      await act(1);
      await enabled();
    }],
  ];
  for (const [w, h] of [[820, 620], [1080, 800]]) {
    await cdp.send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
    for (const [scene, want, run] of cases) {
      const label = `[guide ${lang} ${w}x${h}] ${scene}`;
      try {
        const before = cdp.pageErrors.length;
        await cdp.send('Page.navigate', { url: `${PAGE}?scene=${scene}&lang=${lang}` });
        await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 30000, 'init');
        if (scene === 'copying-other') await waitFor(SCENE_WAIT[scene][1], SCENE_WAIT[scene][0], scene);
        await waitCode(want);
        await sleep(300);
        check(await js(`document.querySelector('#btn-start').disabled`), 'start is disabled');
        await visible();
        await shot(`${w}x${h}-${scene}`);
        if (run) await run();
        if (scene === 'blocked-gone') await shot(`${w}x${h}-${scene}-included`);
        if (scene !== 'copying-other') await visible(); // 那里已经换成进度视图
        check(cdp.pageErrors.length === before, cdp.pageErrors.slice(before).join(' | '));
        passes++;
        console.log(`${label}: PASS`);
      } catch (e) {
        failures++;
        console.log(`${label}: FAIL ${String(e.message || e).split('\n')[0]} (now: ${await code().catch(() => '?')})`);
        try { await shot(`FAIL-${w}x${h}-${scene}`); } catch { /* ignore */ }
      }
    }
  }
  cdp.ws.close();
}

const edge = await launchEdge();
try {
  const only = (flag) => process.argv.includes(flag);
  if (!only('--guides')) for (const lang of LANGS) {
    if (!only('--structure')) await runLanguage(edge.port, lang);
    await runStructure(edge.port, lang);
  }
  if (!only('--structure')) for (const lang of LANGS) await runGuides(edge.port, lang);
  if (process.argv.includes('--scenes')) await runScenes(edge.port);
  if (process.argv.includes('--sizes')) await runSizes(edge.port);
} catch (e) {
  failures++;
  console.log(`FAIL harness: ${e.stack || e}`);
} finally {
  edge.stop();
}
console.log(`${failures ? 'FAIL' : 'PASS'} mock-demo: ${passes} passed, ${failures} failed (screenshots in ${OUT})`);
process.exit(failures ? 1 : 0);
