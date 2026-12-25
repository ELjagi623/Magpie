// P8 验收 9（R16）：全屏里切到相邻照片看到清晰画面、切换排序和筛选。2004 个文件。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk perf-fullscreen -Release
// 素材：perf2000（和 realcard-full 是同一份数据）再硬链接一份到本次的存储根目录，**只读**，
// 跑完删掉链接。屏幕档预览的缓存在本次全新的配置目录里，开始时是空的。
//
// 计时口径：
// - 翻页：从按键事件到达页面起（监听挂在 window 的捕获阶段，早于软件的任何处理），到新照片
//   的清晰画面（屏幕档预览，不是缩略图占位）已经解码并挂到页面上、之后画过一帧为止（在
//   看到它的那一帧之后再等两次 requestAnimationFrame）。
// - 排序 / 筛选：从控件的事件到达页面起，到列表按新结果排好并画过一帧为止；另外记录眼前
//   缩略图补齐的时间（缩略图生成的指标在 perf-browse）。
// 系统文件缓存冷热无法在不要管理员权限的情况下控制。
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { OUT, linkTree, start, run } from './p8-common.mjs';

const PID = Number(process.env.CARDCOPY_WALK_PID);
const RELEASE = process.env.CARDCOPY_WALK_RELEASE === '1';
const TOTAL = 2004;
linkTree('perf2000', 'perf2000');

const ui = await start();
const { js, waitFor, click, shot, check, sleep } = ui;
const results = {};
const failures = [];
function limit(ok, message) {
  console.log(`${ok ? '✔' : '✘'} ${message}`);
  if (!ok) failures.push(message);
}

function memory() {
  const script = `$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, WorkingSetSize, PrivatePageCount;
    $ids = @(${PID}); do { $n = $ids.Count; $ids = @($ids + @($all | Where-Object { $ids -contains $_.ParentProcessId } | ForEach-Object ProcessId) | Sort-Object -Unique) } while ($ids.Count -ne $n);
    $mine = @($all | Where-Object { $ids -contains $_.ProcessId });
    '{0};{1};{2}' -f $mine.Count, ($mine | Measure-Object WorkingSetSize -Sum).Sum, ($mine | Measure-Object PrivatePageCount -Sum).Sum`;
  const [processes, working, priv] = execFileSync('powershell', ['-NoProfile', '-Command', script], { encoding: 'utf8' }).trim().split(';').map(Number);
  return { processes, total_working_set_mb: Math.round(working / 1048576), total_private_mb: Math.round(priv / 1048576) };
}

const percentile = (values, p) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.max(0, Math.ceil((p / 100) * sorted.length) - 1)];
};
const summary = (values) => ({
  count: values.length, median_ms: Math.round(percentile(values, 50)), p95_ms: Math.round(percentile(values, 95)), max_ms: Math.round(Math.max(...values)),
});

/** 按一下方向键，量到下一张的清晰画面画出来。 */
async function pageOnce(key) {
  const expected = await js(`cull.grid.items[viewer.index + ${key === 'ArrowRight' ? 1 : -1}].path`);
  await js(`(() => {
    window.__page = new Promise((resolve) => {
      window.addEventListener('keydown', () => {
        const begin = performance.now();
        const tick = () => {
          const stage = document.querySelector('#viewer-stage');
          const img = stage.querySelector('img');
          if (stage.dataset.clear === ${JSON.stringify(expected)} && img && img.complete && img.naturalWidth > 1000) {
            requestAnimationFrame(() => requestAnimationFrame(() => resolve(performance.now() - begin)));
          } else if (performance.now() - begin > 15000) resolve(-1);
          else requestAnimationFrame(tick);
        };
        tick();
      }, { capture: true, once: true });
    });
    return true;
  })()`);
  await ui.key(key);
  const ms = await js(`window.__page`);
  if (ms < 0) throw new Error(`15 秒内没有看到清晰画面：${expected}`);
  return ms;
}

/** 全屏里连续翻页。`dwell` 是看一张停多久（毫秒）。 */
async function paging(name, keys, dwell) {
  const times = [];
  for (const key of keys) {
    await sleep(dwell);
    times.push(await pageOnce(key));
  }
  const out = { ...summary(times), dwell_ms: dwell, all_ms: times.map((t) => Math.round(t)) };
  results[name] = out;
  return out;
}

/** 在列表里选中第 index 个并进全屏。 */
async function enterAt(index) {
  const file = await js(`(() => { cull.grid.choose(cull.grid.items[${index}].path); return cull.grid.focus; })()`);
  const begin = Date.now();
  await ui.key(' ');
  await ui.waitClear(file);
  return Date.now() - begin;
}

/** 在页面里做一次排序 / 筛选操作，量到画出来。 */
async function change(name, action, ready) {
  const out = await js(`new Promise((resolve) => {
    const begin = performance.now();
    ${action};
    const tick = () => {
      if (${ready}) requestAnimationFrame(() => requestAnimationFrame(() => resolve({ list: performance.now() - begin, begin })));
      else if (performance.now() - begin > 10000) resolve({ list: -1, begin });
      else requestAnimationFrame(tick);
    };
    tick();
  })`);
  await waitFor(`[...document.querySelectorAll('#cull-grid .cell')].every((c) => c.classList.contains('loaded') || c.classList.contains('failed'))`, 30000, `${name} 缩略图`);
  const thumbs = await js(`performance.now() - ${out.begin}`);
  return { name, list_ms: Math.round(out.list), thumbs_ms: Math.round(thumbs) };
}

await run(ui, async () => {
  const opened = Date.now();
  await ui.openCull('perf2000', TOTAL);
  results['读完全部拍摄信息和标记_ms'] = Date.now() - opened;
  console.log(`打开 ${TOTAL} 个文件并读完拍摄信息和标记：${results['读完全部拍摄信息和标记_ms']} ms`);
  const photos = await js(`cull.grid.items.filter((e) => e.kind !== 'video').length`);
  check(await js(`cull.grid.items.length`) === TOTAL, `${TOTAL} 个文件（照片 ${photos}）`);

  // 找一段连续的照片（视频不算「清晰画面」）。
  const run30 = (from) => js(`(() => { for (let i = ${from}; i < cull.grid.items.length - 40; i++) {
      if (cull.grid.items.slice(i, i + 40).every((e) => e.kind !== 'video')) return i; } return -1; })()`);
  const starts = [await run30(100), await run30(700), await run30(1300)];
  check(starts.every((s) => s >= 0), `三段连续照片：从第 ${starts.map((s) => s + 1).join('、')} 个起`);
  results.window = await js(`({ screenEdge: screenEdge(), dpr: devicePixelRatio, screen: [screen.width, screen.height] })`);

  results['进入全屏到清晰画面_ms'] = await enterAt(starts[0]);
  console.log(`进入全屏到清晰画面（缓存为空）：${results['进入全屏到清晰画面_ms']} ms`);
  const forward = await paging('相邻翻页：向后 30 次（缓存为空，每张停 500 ms）', Array(30).fill('ArrowRight'), 500);
  limit(forward.p95_ms <= 150, `向后翻 30 次：中位 ${forward.median_ms} ms，p95 ${forward.p95_ms} ms，最长 ${forward.max_ms} ms（目标 p95 ≤150）`);
  await shot('paging');
  const mixed = await paging('相邻翻页：向前 15 次再来回 15 次（每张停 500 ms）',
    [...Array(15).fill('ArrowLeft'), ...Array.from({ length: 15 }, (_, i) => (i % 3 === 2 ? 'ArrowLeft' : 'ArrowRight'))], 500);
  limit(mixed.p95_ms <= 150, `向前和来回 30 次：中位 ${mixed.median_ms} ms，p95 ${mixed.p95_ms} ms，最长 ${mixed.max_ms} ms（目标 p95 ≤150）`);
  await ui.key('Escape');
  await ui.waitClosed();

  await enterAt(starts[1]);
  const quick = await paging('相邻翻页：另一段 30 次（缓存为空，每张停 250 ms）', Array(30).fill('ArrowRight'), 250);
  limit(quick.p95_ms <= 150, `每张只停 250 ms：中位 ${quick.median_ms} ms，p95 ${quick.p95_ms} ms，最长 ${quick.max_ms} ms（目标 p95 ≤150）`);
  await ui.key('Escape');
  await ui.waitClosed();

  // 不停顿连按（超出验收口径，只记录）：预取赶不上时要等解码。
  await enterAt(starts[2]);
  const burst = await paging('不停顿连续翻页 20 次（仅记录）', Array(20).fill('ArrowRight'), 0);
  console.log(`  不停顿连按 20 次（仅记录）：中位 ${burst.median_ms} ms，p95 ${burst.p95_ms} ms`);

  // 100% 的耗时（仅记录）。
  const zoom = [];
  for (const kind of ['jpeg', 'raw']) {
    const target = await js(`(() => { for (let i = viewer.index + 1; i < cull.grid.items.length; i++) if (cull.grid.items[i].kind === '${kind}') return i; return -1; })()`);
    await js(`viewerShow(${target})`);
    await waitFor(`!!document.querySelector('#viewer-stage').dataset.clear`, 30000, '清晰');
    await sleep(500);
    const begin = Date.now();
    await js(`toggleZoom(innerWidth / 2, innerHeight / 2)`);
    await waitFor(`viewer.zoomed`, 60000, '100%');
    zoom.push({ kind, ms: Date.now() - begin });
  }
  results['点击到 100%_ms（仅记录）'] = zoom;
  console.log(`  点击到 100%：${zoom.map((z) => `${z.kind} ${z.ms} ms`).join('，')}`);
  await ui.key('Escape');
  await ui.waitClosed();

  // ---------- 切换排序和筛选 ----------
  await js(`(() => { cull.grid.selected.clear(); cull.grid.focus = null; cull.grid.view.scrollTop = 0; cull.grid.render(); return true; })()`);
  await click('#cull-filter-toggle');
  await sleep(1500);
  const changes = [];
  const sortTo = (key, desc) => `setSort('${key}', ${desc})`;
  for (const key of ['name', 'mtime', 'size', 'type', 'rating', 'capture']) {
    for (const desc of [false, true]) {
      changes.push(await change(`排序 ${key} ${desc ? '降序' : '升序'}`, sortTo(key, desc), `cull.sort === '${key}' && cull.sortDesc === ${desc} && !cull.reorderTimer`));
    }
  }
  await js(`setSort('capture', false)`);
  const box = (c, v) => `document.querySelector('#cull-facets input[data-category="${c}"][data-value="${v}"]')`;
  for (const [c, v] of [['type', 'raw'], ['type', 'jpeg'], ['camera', 'X-Pro3'], ['minStars', '3'], ['shape', 'landscape']]) {
    await waitFor(`!cull.facetTimer && !!${box(c, v)}`, 5000, `${c}=${v}`);
    changes.push(await change(`筛选 ${c}=${v}`, `${box(c, v)}.click()`, `!cull.facetTimer && cull.grid.items.length === CullFilter.apply([...cull.entries.values()], cull.filter).length`));
  }
  changes.push(await change('清除筛选', `document.querySelector('#cull-filter-clear').click()`, `cull.grid.items.length === ${TOTAL}`));
  results['切换排序和筛选'] = changes;
  const worst = changes.reduce((a, b) => (a.list_ms >= b.list_ms ? a : b));
  check(changes.every((c) => c.list_ms >= 0), `量了 ${changes.length} 次切换`);
  limit(worst.list_ms <= 300, `切换排序或筛选到列表画出来：最慢 ${worst.list_ms} ms（${worst.name}），中位 ${Math.round(percentile(changes.map((c) => c.list_ms), 50))} ms（目标 ≤300）`);
  const slowThumbs = changes.reduce((a, b) => (a.thumbs_ms >= b.thumbs_ms ? a : b));
  console.log(`  之后眼前缩略图补齐：最慢 ${slowThumbs.thumbs_ms} ms（${slowThumbs.name}，其中很多是第一次生成；仅记录）`);
  await shot('after-changes');

  results.memory = memory();
  console.log(`内存（应用和全部 WebView2 子进程）：${JSON.stringify(results.memory)}`);
  results.cache = await js(`api.thumbCacheStatus()`);
  console.log(`缓存：${results.cache.files} 个文件，${Math.round(results.cache.bytes / 1048576)} MB`);
  fs.writeFileSync(path.join(OUT, `results-${RELEASE ? 'release' : 'debug'}.json`), JSON.stringify(results, null, 2));
  if (failures.length) throw new Error(`性能指标未达标 ${failures.length} 项：\n${failures.join('\n')}`);
  console.log('性能指标全部达标');
});
