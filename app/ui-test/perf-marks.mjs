// P9 验收 10（R16）：按键到缩略图徽标更新 p95 ≤100 ms（30 次）。同时记录按键到「已保存」
// （文件真正写完）的时间，仅供参考。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk perf-marks -Release
//
// **会改写照片，素材全部是独立复制件（fs.copyFileSync），不用硬链接。** 另在页面里生成一批
// 小 JPEG 凑出一个大文件夹（列表越大，按键后重排越慢）。
//
// 计时：按键事件到达页面（window 捕获阶段，早于软件任何处理）→ 目标格子的徽标改好，再过
// 两帧。
import fs from 'node:fs';
import path from 'node:path';
import { ROOT, FIXTURES, start, run } from './p8-common.mjs';

const SOURCE = path.join(FIXTURES, 'realcard-small', 'DCIM', '104_FUJI');
const shoot = path.join(ROOT, 'shoot');
fs.mkdirSync(path.join(shoot, 'many'), { recursive: true });
const jpgs = fs.readdirSync(SOURCE).filter((n) => n.endsWith('.JPG')).slice(0, 24);
for (const name of jpgs) {
  const target = path.join(shoot, name);
  fs.copyFileSync(path.join(SOURCE, name), target);
  if (fs.statSync(target).nlink !== 1) throw new Error(`不是独立的复制件：${target}`);
}

const ui = await start();
const { js, waitFor, check, send, sleep } = ui;
const FILLER = 1500;
const dataUrl = await js(`(() => { const c = document.createElement('canvas'); c.width = 160; c.height = 107;
  const g = c.getContext('2d'); g.fillStyle = '#456'; g.fillRect(0, 0, 160, 107); g.fillStyle = '#dca'; g.fillRect(20, 20, 80, 50);
  return c.toDataURL('image/jpeg', 0.8); })()`);
const small = Buffer.from(dataUrl.split(',')[1], 'base64');
for (let i = 0; i < FILLER; i++) fs.writeFileSync(path.join(shoot, 'many', `Z${String(i).padStart(5, '0')}.jpg`), small);

const press = async (digit) => {
  const info = { code: `Digit${digit}`, key: String(digit), windowsVirtualKeyCode: 48 + digit };
  await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...info });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', ...info });
};
const percentile = (list, p) => [...list].sort((a, b) => a - b)[Math.min(list.length - 1, Math.ceil(list.length * p) - 1)];
const summary = (list) => `中位 ${percentile(list, 0.5).toFixed(0)} ms，p95 ${percentile(list, 0.95).toFixed(0)} ms，最长 ${Math.max(...list).toFixed(0)} ms`;

await run(ui, async () => {
  await ui.openCull('shoot', jpgs.length + FILLER);
  // 按名称排：要打标的相机原片排在前面。
  await ui.select('#cull-sort', 'name');
  await sleep(500);
  const files = await js(`cull.grid.items.filter((e) => e.name.startsWith('DSCF')).map((e) => e.path)`);
  check(files.length === jpgs.length, `文件夹里 ${await js('cull.entries.size')} 个文件，其中 ${files.length} 张相机原片复制件`);

  await js(`(() => {
    window.__perf = { badge: [], saved: [], t0: 0, path: null };
    window.addEventListener('keydown', () => { window.__perf.t0 = performance.now(); }, true);
    window.__TAURI__.event.listen('mark-status', (e) => {
      if (e.payload.path === window.__perf.path) window.__perf.saved.push(performance.now() - window.__perf.t0);
    });
    window.__arm = (path, want) => new Promise((resolve) => {
      window.__perf.path = path;
      const cell = [...document.querySelectorAll('#cull-grid .cell')].find((c) => c.dataset.path === path);
      const done = () => {
        if (cell.dataset.rating !== want) return false;
        observer.disconnect();
        requestAnimationFrame(() => requestAnimationFrame(() => {
          window.__perf.badge.push(performance.now() - window.__perf.t0);
          resolve(true);
        }));
        return true;
      };
      const observer = new MutationObserver(done);
      observer.observe(cell, { attributes: true, attributeFilter: ['data-rating'] });
      setTimeout(() => { observer.disconnect(); resolve(false); }, 5000);
    });
  })()`);

  for (let i = 0; i < 30; i++) {
    const file = files[i % 10];
    await ui.pick(file);
    await sleep(250);
    const now = await js(`Number([...document.querySelectorAll('#cull-grid .cell')].find((c) => c.dataset.path === ${JSON.stringify(file)}).dataset.rating)`);
    const digit = now === 3 ? 4 : 3;
    const armed = js(`window.__arm(${JSON.stringify(file)}, '${digit}')`);
    await sleep(20);
    await press(digit);
    if (!await armed) throw new Error(`第 ${i + 1} 次：徽标没有更新`);
    await waitFor(`marking.pending.size === 0 && marking.remaining === 0`, 30000, '写完');
  }
  const result = await js(`({ badge: window.__perf.badge, saved: window.__perf.saved })`);
  console.log(`按键 → 徽标（${result.badge.length} 次）：${summary(result.badge)}`);
  console.log(`按键 → 已保存（${result.saved.length} 次，JPEG 约 10 MB，含两遍核对读回）：${summary(result.saved)}`);
  fs.writeFileSync(path.join(process.argv[2], `results-${process.env.CARDCOPY_WALK_RELEASE === '1' ? 'release' : 'debug'}.json`),
    JSON.stringify({ files: jpgs.length + FILLER, ...result }, null, 2));
  check(result.badge.length === 30 && percentile(result.badge, 0.95) <= 100, `按键到缩略图徽标更新 p95 ${percentile(result.badge, 0.95).toFixed(0)} ms ≤ 100 ms`);
});
