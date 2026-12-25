// P11 走查（R15、R11.3）：失焦筛查面板的「试验性」标识、后台分析的进度、三档严格程度和
// 滑块（只在界面里重新分类、不调用后端）、复核（只看疑似失焦、最糊在前、带程度条）、K 保留
// （不改照片、不影响星级、改严格程度和重新分析后仍在）、打星视为保留、筛选面板的失焦和保留
// 两类、全屏里的显示和 K、一键删除（只删疑似失焦且没保留没打星的）。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-focus
//
// 素材：用 `cardcopy dev focus-samples` 在本次存储根目录里新建合成照片，另从
// fixtures\realcard-small **复制**（不是硬链接）一张真实 JPG 和一张真实 RAF。
// **一键删除那一步会把 2 个文件放进你的系统回收站**：只删本走查新建的、名字以
// cardcopy-test- 开头的合成照片，结束时（失败时也一样）用 scripts\recycle-test-helper.ps1
// 把它们从回收站还原回原处。从不清空回收站。
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ROOT, FIXTURES, start, run } from './p8-common.mjs';

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const WORK = path.dirname(ROOT);
const dir = path.join(ROOT, 'focus');
const P = 'cardcopy-test-';
const N = (name) => `${P}${name}`;
const file = (name) => path.join(dir, N(name));
const exists = (name) => fs.existsSync(file(name));

const cli = path.join(REPO, 'target', process.env.CARDCOPY_WALK_RELEASE === '1' ? 'release' : 'debug', 'cardcopy.exe');
execFileSync(cli, ['--home', process.env.CARDCOPY_WALK_HOME, 'dev', 'focus-samples', dir, '--prefix', P], { stdio: 'ignore' });
function findFixture(name) {
  const walk = (d) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const p = path.join(d, e.name);
      if (e.isDirectory()) {
        const found = walk(p);
        if (found) return found;
      } else if (e.name === name) return p;
    }
    return null;
  };
  const found = walk(path.join(FIXTURES, 'realcard-small'));
  if (!found) throw new Error(`缺少测试素材 ${name}（scripts\\make-fixtures.ps1）`);
  return found;
}
// 独立复制件（不是硬链接）。
fs.copyFileSync(findFixture('_DSC8860.JPG'), file('real.JPG'));
fs.copyFileSync(findFixture('DSCF4320.RAF'), file('real.RAF'));
const originals = new Map(fs.readdirSync(dir).map((n) => [n, fs.readFileSync(path.join(dir, n))]));
const TOTAL = originals.size;

/** 只认本走查目录里、名字以 cardcopy-test- 开头的回收站条目。 */
function bin(restore = false) {
  const args = ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', path.join(REPO, 'scripts', 'recycle-test-helper.ps1'), '-Dir', WORK];
  if (restore) args.push('-Restore');
  return JSON.parse(execFileSync('powershell', args, { encoding: 'utf8' }));
}

const ui = await start();
const { js, waitFor, click, check, shot, sleep, send } = ui;
const q = (s) => JSON.stringify(s);

const VK = { KeyK: 75, Digit3: 51, Space: 32, Escape: 27 };
async function press(code, key, modifiers = 0) {
  const info = { code, key, windowsVirtualKeyCode: VK[code], modifiers };
  await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...info });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', ...info });
  await sleep(80);
}
const idle = () => waitFor(`marking.pending.size === 0 && marking.remaining === 0 && marking.stepping === 0 && !marking.refreshTimer`, 30000, '标记写完');
const counts = () => js(`Object.fromEntries([...document.querySelectorAll('#focus-counts li')].map((li) => [li.dataset.count, Number(li.querySelector('.num').textContent)]))`);
const entry = (name) => js(`(() => { const e = shownEntry(cull.entries.get(${q(N(name))})); return e && { id: e.id, state: e.focus_state ?? null, score: e.focus_score ?? null, keep: !!e.keep, kept: FocusRules.isKept(e), rating: e.rating ?? null }; })()`);
const analysed = () => waitFor(`focusUi.running === null && focusUi.results.size === ${TOTAL} && !focusUi.refreshTimer`, 180000, '分析完');
const delReady = () => waitFor(`!document.querySelector('#del-modal').classList.contains('hidden')
  && document.querySelector('#del-modal').dataset.state === 'ready'`, 20000, '删除对话框');

let deletedCount = 0;
try {
  await run(ui, async () => {
    check(bin().items.length === 0, '开始前回收站里没有本走查目录的条目');
    await ui.openCull('focus', TOTAL);

    // ---------- 面板与「试验性」标识（R15 准确度说明） ----------
    await click('#cull-focus-toggle');
    await waitFor(`!document.querySelector('#cull-focus-panel').classList.contains('hidden')`, 5000, '打开失焦筛查面板');
    const tag = await js(`(() => { const t = document.querySelector('#cull-focus-panel .tag-experimental');
      return { text: t.textContent, visible: t.offsetParent !== null && t.getBoundingClientRect().width > 0 }; })()`);
    check(tag.visible && tag.text === await js(`T('focus.experimental')`), `「试验性」标识可见（${tag.text}）`);
    check((await js(`document.querySelector('#cull-focus-panel .focus-note').textContent`)).length > 10, '面板写明结果只是建议、准确度未验证');

    // ---------- 后台分析（R15.16） ----------
    await js(`window.__progress = []; api.on('focus-progress', (e) => window.__progress.push(e.progress)); true`);
    await sleep(100);
    await click('#focus-start');
    await waitFor(`focusUi.running !== null || focusUi.results.size === ${TOTAL}`, 10000, '开始分析');
    await shot('analysing');
    await analysed();
    const progress = await js(`window.__progress`);
    check(progress.length >= 1 && progress.some((p) => p.eta_ms != null) && progress[progress.length - 1].done === TOTAL,
      `有进度和预计剩余时间（${progress.length} 次进度事件）`);
    let c = await counts();
    check(c.soft === 4 && c.unsure === 1 && c.sharp === 5 && c.none === 0, `标准档：疑似失焦 4、无法判断 1、清晰 5（${JSON.stringify(c)}）`);
    check((await entry('flat.jpg')).state === 'unsure', '均匀灰的那张是「无法判断」');
    check((await entry('real.RAF')).state === 'sharp' && (await entry('real.JPG')).state === 'sharp', '真实 RAF（用内嵌预览）和 JPG 判为清晰');
    check([...originals].every(([n, data]) => fs.readFileSync(path.join(dir, n)).equals(data)), '分析不改任何文件');
    await shot('analysed');

    // ---------- 严格程度：只在界面里重新分类（R15.3、R15.4） ----------
    await js(`window.__calls = []; for (const k of ['focusState', 'startFocus', 'cancelFocus']) { const f = api[k]; api[k] = (...a) => { window.__calls.push(k); return f(...a); }; } true`);
    await click('#focus-levels [data-level="0"]');
    const loose = await counts();
    await click('#focus-levels [data-level="100"]');
    const strict = await counts();
    await js(`document.querySelector('#focus-strictness').value = '75'; document.querySelector('#focus-strictness').dispatchEvent(new Event('input')); true`);
    const slid = await counts();
    await click('#focus-levels [data-level="50"]');
    c = await counts();
    check(loose.soft === 4 && strict.soft === 6 && c.soft === 4 && slid.soft >= c.soft && slid.soft <= strict.soft,
      `宽松 ${loose.soft} ≤ 标准 ${c.soft} ≤ 滑块 75：${slid.soft} ≤ 严格 ${strict.soft}`);
    check(strict.unsure === 1 && loose.unsure === 1, '无法判断的数量不随严格程度变');
    check((await js(`window.__calls`)).length === 0, '调严格程度没有调用后端（不重新分析）');

    // ---------- 复核（R15.11） ----------
    await click('#focus-review');
    await waitFor(`focusReviewing() && cull.grid.items.length === 4`, 5000, '复核');
    const review = await js(`cull.grid.items.map((e) => ({ path: e.path, score: e.focus_score, state: e.focus_state }))`);
    check(review.every((e) => e.state === 'soft') && review.every((e, i) => i === 0 || review[i - 1].score <= e.score),
      `复核只列疑似失焦，最糊在前：${review.map((e) => e.path.replace(P, '')).join(' ')}`);
    check(review[review.length - 1].path === N('blur-4.jpg'), '模糊最轻的排在最后');
    const bars = await js(`[...document.querySelectorAll('#cull-grid .cell[data-focus="soft"] .badge-focus')].map((b) => ({ hidden: b.classList.contains('hidden'), width: b.querySelector('.focus-bar').style.width, title: b.title }))`);
    check(bars.length === 4 && bars.every((b) => !b.hidden && /%$/.test(b.width) && b.title.length > 0), `格子上显示失焦标记和程度条（${JSON.stringify(bars)}）`);
    check((await js(`document.querySelector('#cull-filter-text').textContent`)).includes(await js(`T('focus.review_banner')`)), '提示条写明在复核');
    await shot('review');

    // ---------- K 保留（R15.12）：不改照片、不动星级 ----------
    await ui.pick(N('blur-8-keep.jpg'));
    await press('KeyK', 'k');
    await waitFor(`focusUi.kept.has(${q(N('blur-8-keep.jpg'))})`, 5000, 'K 标上保留');
    await sleep(300);
    let e = await entry('blur-8-keep.jpg');
    check(e.keep && e.kept && e.rating === null, 'K 标上保留，星级不变');
    check(await js(`!document.querySelector('#cull-grid .cell[data-path=${q(q(N('blur-8-keep.jpg'))).slice(1, -1)}] .badge-keep').classList.contains('hidden')`), '格子上显示「保留」');
    check(fs.readFileSync(file('blur-8-keep.jpg')).equals(originals.get(N('blur-8-keep.jpg'))), '保留不改照片文件');
    // 再按一次取消，再按一次标上。
    await press('KeyK', 'k');
    await waitFor(`!focusUi.kept.has(${q(N('blur-8-keep.jpg'))})`, 5000, 'K 取消保留');
    await press('KeyK', 'k');
    await waitFor(`focusUi.kept.has(${q(N('blur-8-keep.jpg'))})`, 5000, 'K 再标上');

    // ---------- 打星视为保留（R15.13） ----------
    await ui.pick(N('blur-8-rate.jpg'));
    await press('Digit3', '3');
    await idle();
    e = await entry('blur-8-rate.jpg');
    check(e.rating === 3 && !e.keep && e.kept, '打了 3 星的默认视为保留（没有另外标 K）');
    check(await js(`focusUi.results.has(cull.entries.get(${q(N('blur-8-rate.jpg'))}).id)`) && e.state === 'soft', '打标改写文件后分析结果仍在');
    c = await counts();
    check(c.kept === 2, `保留数 2（K 一张、打星一张）：${c.kept}`);
    await shot('keep');

    // ---------- 改严格程度、重新分析后保留仍在 ----------
    await click('#focus-review'); // 退出复核
    await click('#focus-levels [data-level="100"]');
    check((await entry('blur-8-keep.jpg')).keep, '改严格程度后保留仍在');
    await click('#focus-levels [data-level="50"]');
    await click('#focus-force');
    await click('#focus-start');
    await waitFor(`focusUi.running !== null`, 10000, '重新分析开始');
    await analysed();
    await click('#focus-force');
    await ui.chooseFolder('focus', TOTAL - 0);
    await waitFor(`focusUi.results.size === ${TOTAL} && focusUi.kept.has(${q(N('blur-8-keep.jpg'))})`, 20000, '重新打开后结果和保留都在');
    e = await entry('blur-8-keep.jpg');
    check(e.keep && e.rating === null, '重新分析、重新打开文件夹后保留仍在，星级仍为空');
    check((await entry('blur-8-rate.jpg')).rating === 3, '打的星没有因为保留或重新分析改变');

    // ---------- 筛选：失焦结果和保留（R11.3） ----------
    await click('#cull-filter-toggle');
    await waitFor(`!document.querySelector('#cull-filter-panel').classList.contains('hidden')`, 5000, '筛选面板');
    const groups = await js(`[...document.querySelectorAll('#cull-facets .facet-group')].map((g) => g.dataset.group)`);
    check(groups.includes('focus') && groups.includes('keep'), `筛选面板有「失焦筛查」和「保留」两类（${groups.join(' ')}）`);
    const facet = (cat, value) => js(`Number(document.querySelector('#cull-facets input[data-category="${cat}"][data-value="${value}"]').closest('label').querySelector('.facet-count').textContent)`);
    check(await facet('focus', 'soft') === 4 && await facet('focus', 'unsure') === 1 && await facet('keep', 'kept') === 2, '数量和面板一致');
    await click('#cull-facets input[data-category="keep"][data-value="kept"]');
    await waitFor(`cull.grid.items.length === 2`, 5000, '只看保留的');
    check((await js(`cull.grid.items.map((e) => e.path).sort()`)).join() === [N('blur-8-keep.jpg'), N('blur-8-rate.jpg')].sort().join(), '「保留」筛出 K 的和打星的');
    await click('#cull-facets input[data-category="keep"][data-value="kept"]');
    await click('#cull-facets input[data-category="focus"][data-value="unsure"]');
    await waitFor(`cull.grid.items.length === 1 && cull.grid.items[0].path === ${q(N('flat.jpg'))}`, 5000, '只看无法判断的');
    await shot('filter');
    await js(`clearFilter()`);
    await click('#cull-filter-toggle');

    // ---------- 全屏：显示结果，K 有效 ----------
    await ui.pick(N('blur-4.jpg'));
    await press('Space', ' ');
    await waitFor(`viewer.open && viewer.path === ${q(N('blur-4.jpg'))}`, 10000, '全屏');
    const shown = await js(`document.querySelector('#viewer-focus').textContent`);
    check(shown.length > 0 && /\d/.test(shown), `全屏顶栏显示失焦结果和清晰度（${shown}）`);
    await press('KeyK', 'k');
    await waitFor(`focusUi.kept.has(${q(N('blur-4.jpg'))})`, 5000, '全屏里 K');
    await shot('viewer');
    await press('KeyK', 'k');
    await waitFor(`!focusUi.kept.has(${q(N('blur-4.jpg'))})`, 5000, '全屏里再按 K 取消');
    await press('Escape', 'Escape');
    await ui.waitClosed();

    // ---------- 一键删除（R15.14）：只删疑似失焦、没保留、没打星的 ----------
    c = await counts();
    check((await js(`document.querySelector('#focus-delete').textContent`)).includes('2'), `一键删除按钮写明 2 张（${JSON.stringify(c)}）`);
    await click('#focus-delete');
    await delReady();
    const dialog = await js(`({ title: document.querySelector('#del-title').textContent, focus: document.querySelector('#del-focus').textContent,
      confirm: document.querySelector('#del-confirm').textContent, candidates: tidy.del.focus.plan.candidates.length })`);
    check(dialog.title === await js(`T('focus.delete_title')`) && dialog.candidates === 2 && dialog.confirm.includes('2'), `确认框：一键删除 2 张（${dialog.confirm}）`);
    check(/4/.test(dialog.focus) && dialog.focus.includes('1'), `确认框写明保留的、打星的、无法判断的不删（${dialog.focus}）`);
    await click('#del-list-toggle');
    await waitFor(`document.querySelectorAll('#del-list .del-item').length === 2`, 5000, '清单');
    const listed = await js(`[...document.querySelectorAll('#del-list .del-item')].map((li) => li.dataset.path).sort()`);
    check(listed.join() === [N('blur-4.jpg'), N('blur-8.jpg')].join(), `清单只有 blur-4、blur-8（${listed.join(' ')}）`);
    await shot('focus-delete');
    await click('#del-confirm');
    await waitFor(`document.querySelector('#del-modal').classList.contains('hidden')`, 60000, '删完');
    deletedCount += 2;
    check(!exists('blur-4.jpg') && !exists('blur-8.jpg'), '两张疑似失焦的进了回收站');
    check(['blur-8-keep.jpg', 'blur-8-rate.jpg', 'flat.jpg', 'blur-2.jpg', 'sharp-1.jpg', 'sharp-2.jpg', 'real.JPG', 'real.RAF'].every(exists),
      '保留的、打星的、无法判断的、清晰的都还在');
    check(bin().items.length === 2, '回收站里按原位置找到这 2 个');
  });
} finally {
  // ---------- 还原 ----------
  const restored = bin(true);
  const left = bin().items.length;
  const same = [...originals.keys()].every((name) => fs.existsSync(path.join(dir, name)));
  console.log(`还原：从回收站放回 ${restored.restored} 个（本走查删了 ${deletedCount} 个），回收站里本走查的条目剩 ${left} 个，原文件都在：${same}`);
  if (restored.restored !== deletedCount || left !== 0 || !same) process.exitCode = 1;
  else console.log('✔ 删掉的都能从回收站原样找回，回收站里没有遗留本走查的文件');
}
