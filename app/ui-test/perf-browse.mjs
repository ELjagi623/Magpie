// P7 性能（R16）：启动到可操作、打开 2004 个文件的文件夹首屏缩略图（第一次 / 再次 /
// 清空缓存后 / 大窗口）、滚动帧间隔、内存占用。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk perf-browse -Release
// 素材：先 scripts\make-fixtures.ps1 -PerfOnly。本脚本把 perf2000 再硬链接一份到本次走查
// 的存储根目录下（全新的路径，缩略图缓存肯定是空的），只读不写。
//
// 计时口径：从点击事件到达页面起，到首屏里每个格子的正式缩略图 `complete && naturalWidth>0`
// 为止（占位小图出现的时间另外记录，不算数）。系统文件缓存冷热无法在不要管理员权限的情况下
// 控制，报告时要注明。
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { connect } from './cdp.mjs';

const [OUT, , ROOT] = process.argv.slice(2);
const SOURCE = process.env.CARDCOPY_WALK_PERF_SOURCE;
const START = Number(process.env.CARDCOPY_WALK_START_MS);
const PID = Number(process.env.CARDCOPY_WALK_PID);
const RELEASE = process.env.CARDCOPY_WALK_RELEASE === '1';
if (!ROOT || !SOURCE || !START || !PID) throw new Error('请用 scripts\\run-walk.ps1 运行');

const TOTAL = 2004;
const big = path.join(ROOT, 'perf2000');
/** 本次建的硬链接。它们和 realcard-full 是同一份数据，跑完就删掉链接，免得以后有人往里写。 */
const links = [];
let linked = 0;
for (const sub of ['111D7200', 'A', 'B']) {
  fs.mkdirSync(path.join(big, sub), { recursive: true });
  for (const name of fs.readdirSync(path.join(SOURCE, sub))) {
    fs.linkSync(path.join(SOURCE, sub, name), path.join(big, sub, name));
    links.push(path.join(big, sub, name));
    linked++;
  }
}
fs.mkdirSync(path.join(ROOT, 'empty'));

const ui = await connect(OUT, { reload: false });
const { js, waitFor, click, shot, check, sleep, send } = ui;
const q = (s) => JSON.stringify(s);
const results = {};
const failures = [];
/** 性能指标不达标时记下来、继续量完，最后一起报。 */
function limit(ok, message) {
  console.log(`${ok ? '✔' : '✘'} ${message}`);
  if (!ok) failures.push(message);
}

function memory() {
  const script = `$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, WorkingSetSize, PrivatePageCount;
    $ids = @(${PID}); do { $n = $ids.Count; $ids = @($ids + @($all | Where-Object { $ids -contains $_.ParentProcessId } | ForEach-Object ProcessId) | Sort-Object -Unique) } while ($ids.Count -ne $n);
    $mine = @($all | Where-Object { $ids -contains $_.ProcessId });
    $app = @($mine | Where-Object { $_.ProcessId -eq ${PID} });
    '{0};{1};{2};{3};{4}' -f $mine.Count, ($mine | Measure-Object WorkingSetSize -Sum).Sum, ($mine | Measure-Object PrivatePageCount -Sum).Sum, $app[0].WorkingSetSize, $app[0].PrivatePageCount`;
  const out = execFileSync('powershell', ['-NoProfile', '-Command', script], { encoding: 'utf8' }).trim();
  const [processes, working, priv, appWorking, appPrivate] = out.split(';').map(Number);
  const mb = (n) => Math.round(n / 1048576);
  return { processes, total_working_set_mb: mb(working), total_private_mb: mb(priv), app_working_set_mb: mb(appWorking), app_private_mb: mb(appPrivate) };
}

const row = (p) => `#cull-tree .tree-row[data-path=${q(p)}] .tree-name`;

/** 点文件夹树里的 `folder`，量到首屏出现为止。 */
async function openAndMeasure(folder, count) {
  await js(`(() => {
    window.__measure = new Promise((resolve) => {
      let start = null;
      const out = {};
      const onClick = () => { start = performance.now(); requestAnimationFrame(tick); };
      document.addEventListener('click', onClick, { capture: true, once: true });
      const ready = (img) => !!img && img.complete && img.naturalWidth > 0;
      function tick() {
        const now = performance.now() - start;
        if (cull.folder === ${q(folder)} && !cull.opening && cull.grid.items.length === ${count}) {
          const view = cull.grid.view.getBoundingClientRect();
          const cells = [...document.querySelectorAll('#cull-grid .cell')].filter((c) => {
            const r = c.querySelector('.cell-box').getBoundingClientRect();
            return r.bottom > view.top && r.top < view.bottom;
          });
          if (cells.length) {
            out.list_ms ??= now;
            const any = cells.every((c) => c.classList.contains('failed') || ready(c.querySelector('img.thumb')) || ready(c.querySelector('img.thumb-placeholder')));
            if (any) out.something_ms ??= now;
            const done = cells.every((c) => c.classList.contains('failed') || (c.classList.contains('loaded') && ready(c.querySelector('img.thumb'))));
            if (done) {
              out.final_ms = now;
              out.visible = cells.length;
              out.failed = cells.filter((c) => c.classList.contains('failed')).length;
              out.kinds = cells.reduce((m, c) => (m[c.dataset.kind] = (m[c.dataset.kind] || 0) + 1, m), {});
              resolve(out);
              return;
            }
          }
        }
        if (now > 30000) { resolve({ ...out, timeout: true }); return; }
        requestAnimationFrame(tick);
      }
    });
    return true;
  })()`);
  await click(row(folder));
  const r = await js('window.__measure');
  for (const k of ['list_ms', 'something_ms', 'final_ms']) if (r[k] != null) r[k] = Math.round(r[k]);
  return r;
}

async function openEmpty() {
  await click(row('empty'));
  await waitFor(`cull.folder === 'empty' && !cull.opening`, 10000, '回到空文件夹');
  await sleep(1500); // 让上一个文件夹正在解码的收尾
}

const describe = (r) => `列表 ${r.list_ms} ms，首屏有画面 ${r.something_ms} ms，首屏缩略图全部出现 ${r.final_ms} ms（${r.visible} 格，${JSON.stringify(r.kinds)}，打不开 ${r.failed}）`;

async function measureFolder(label, folder, count, budget) {
  const r = await openAndMeasure(folder, count);
  results[label] = r;
  limit(!r.timeout && r.failed === 0 && r.final_ms <= budget, `${label}：${describe(r)}；目标 ≤ ${budget} ms`);
}

/** 在页面里记录每一帧的间隔，同时执行 `drive`。 */
async function frames(label, drive) {
  await js(`(() => { window.__frames = []; let last = performance.now(); window.__recording = true;
    const tick = () => { const now = performance.now(); window.__frames.push(now - last); last = now; if (window.__recording) requestAnimationFrame(tick); };
    requestAnimationFrame(tick); return true; })()`);
  await drive();
  const r = await js(`(() => { window.__recording = false; const f = window.__frames.slice(1).sort((a, b) => a - b);
    return { frames: f.length, max_ms: Math.round(f[f.length - 1] || 0), p99_ms: Math.round(f[Math.floor(f.length * 0.99)] || 0),
      median_ms: Math.round((f[Math.floor(f.length / 2)] || 0) * 10) / 10, over_50ms: f.filter((x) => x > 50).length, over_100ms: f.filter((x) => x > 100).length }; })()`);
  results[label] = r;
  limit(r.over_100ms === 0 && r.frames > 30, `${label}：${r.frames} 帧，中位 ${r.median_ms} ms，p99 ${r.p99_ms} ms，最长 ${r.max_ms} ms，超过 50 ms ${r.over_50ms} 帧，超过 100 ms ${r.over_100ms} 帧`);
}

/** 每帧往下滚一段，直到底部。 */
const smoothScroll = (step) => js(`new Promise((resolve) => { const v = cull.grid.view;
  const tick = () => { const before = v.scrollTop; v.scrollTop += ${step}; if (v.scrollTop === before) resolve(true); else requestAnimationFrame(tick); };
  requestAnimationFrame(tick); })`);

try {
  // connect() 只等到 #version 有字（main() 中途就填了），这时 main() 可能还没走到最后设就绪标记，
  // 直接读会得到 undefined → 启动时间 NaN（B5 偶发失败的原因）。先等就绪标记本身。
  await waitFor(`typeof window.cardcopyReadyAt === 'number'`, 60000, '界面就绪标记');
  const readyAt = await js('window.cardcopyReadyAt');
  results.startup_ms = readyAt - START;
  limit(results.startup_ms <= 3000, `启动到可以操作：${results.startup_ms} ms（含 WebView2 用全新用户数据目录首次启动）；目标 ≤ 3000 ms`);
  console.log(`素材：${linked} 个硬链接；构建：${RELEASE ? 'release' : 'debug'}`);
  check(linked === TOTAL, `性能素材有 ${TOTAL} 个文件`);

  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  // 上次打开的文件夹设为空文件夹：进选片时不会提前读到性能素材。
  await js(`api.saveUiState({ folder: 'empty', expanded: [], include_sub: true, view: 'grid', sort: 'capture', sort_desc: false, thumb_size: 168 }).then(() => true)`);
  // 等备份索引准备完（真实使用时索引早就建好了，不让它和缩略图抢）。
  await waitFor(`api.indexStatus().then((s) => s.state === 'ready')`, 120000, '备份索引就绪');
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening && cull.folder === 'empty'`, 10000, '进入选片');
  await sleep(500);
  const size = await js(`({ w: innerWidth, h: innerHeight, dpr: devicePixelRatio, cols: cull.grid.cols })`);
  console.log(`默认窗口：${size.w}×${size.h}（缩放 ${size.dpr}）`);

  await measureFolder('第一次打开 2004 个文件（缓存为空）', 'perf2000', TOTAL, 2000);
  await shot('first-open');
  await openEmpty();
  await measureFolder('再次打开（有缓存）', 'perf2000', TOTAL, 1000);
  await openEmpty();
  await js(`api.clearThumbCache().then(() => true)`);
  await measureFolder('清理缓存后打开', 'perf2000', TOTAL, 2000);

  // 富士文件夹：JPG 和 RAF（内嵌预览）混排。
  await click(`#cull-tree .tree-row[data-path="perf2000"] .tree-toggle`).catch(() => {});
  await js(`cull.expanded.has('perf2000') ? true : toggleNode('perf2000').then(() => true)`);
  await waitFor(`!!document.querySelector(${q(row('perf2000/A'))})`, 10000, '展开 perf2000');
  await openEmpty();
  await js(`api.clearThumbCache().then(() => true)`);
  await measureFolder('富士 JPG+RAF 867 个（缓存为空）', 'perf2000/A', 867, 2000);
  await openEmpty();
  await measureFolder('富士 867 个再次打开', 'perf2000/A', 867, 1000);

  // 大窗口（1920×1080）：首屏格子多得多。
  await send('Emulation.setDeviceMetricsOverride', { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
  await openEmpty();
  await js(`api.clearThumbCache().then(() => true)`);
  await measureFolder('1920×1080 清理缓存后打开 2004 个', 'perf2000', TOTAL, 2000);
  await shot('large-window');
  await openEmpty();
  await measureFolder('1920×1080 再次打开', 'perf2000', TOTAL, 1000);
  await send('Emulation.clearDeviceMetricsOverride');
  await sleep(500);

  // ---------- 滚动 ----------
  await openEmpty();
  await js(`api.clearThumbCache().then(() => true)`);
  await openAndMeasure('perf2000', TOTAL);
  await frames('从头滚到底（缩略图边生成边滚）', () => smoothScroll(140));
  await js(`(() => { cull.grid.view.scrollTop = 0; return true; })()`);
  await sleep(500);
  await frames('拖滚动条式跳转 40 次', async () => {
    for (let i = 0; i < 40; i++) {
      await js(`(() => { const v = cull.grid.view; v.scrollTop = (v.scrollHeight - v.clientHeight) * ${((i * 37) % 41) / 40}; return true; })()`);
      await sleep(120);
    }
  });
  await js(`(() => { cull.grid.view.scrollTop = 0; return true; })()`);
  await sleep(500);
  const at = await js(`(() => { const r = cull.grid.view.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  await frames('鼠标滚轮 120 次', async () => {
    for (let i = 0; i < 120; i++) {
      await send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: at.x, y: at.y, deltaX: 0, deltaY: 400 });
      await sleep(30);
    }
  });
  // 停下后眼前的缩略图很快补齐（可见优先）。
  const settled = Date.now();
  await waitFor(`[...document.querySelectorAll('#cull-grid .cell')].every((c) => c.classList.contains('failed') || c.classList.contains('loaded'))`, 20000, '停下后补齐');
  results['滚动停下后可见缩略图补齐'] = Date.now() - settled;
  console.log(`滚动停下后可见缩略图补齐：${results['滚动停下后可见缩略图补齐']} ms`);
  check(await js(`document.querySelectorAll('#cull-grid .cell').length < 120`), '页面里只有看得见的几行格子（虚拟滚动）');
  await shot('after-scrolling');
  await frames('第二遍滚动（大部分已缓存）', async () => {
    await js(`(() => { cull.grid.view.scrollTop = 0; return true; })()`);
    await smoothScroll(220);
  });

  results.memory = memory();
  console.log(`内存：${JSON.stringify(results.memory)}`);
  results.cache = await js(`api.thumbCacheStatus()`);
  console.log(`缩略图缓存：${results.cache.files} 个文件，${Math.round(results.cache.bytes / 1048576)} MB`);
  fs.writeFileSync(path.join(OUT, `results-${RELEASE ? 'release' : 'debug'}.json`), JSON.stringify({ window: size, ...results }, null, 2));

  const real = ui.pageErrors;
  check(real.length === 0, `页面没有异常和控制台错误${real.length ? `：${real.slice(0, 5).join('；')}` : ''}`);
  if (failures.length) throw new Error(`性能指标未达标 ${failures.length} 项：\n${failures.join('\n')}`);
  console.log('性能指标全部达标');
} catch (e) {
  console.error(e.message);
  console.error(ui.pageErrors.slice(0, 10).join('\n'));
  await shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  ui.close();
  // 只删本次自己建的链接（删链接不动原文件的内容）。
  for (const link of links) fs.rmSync(link, { force: true });
}
