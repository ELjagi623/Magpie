// P10 走查（R13、R14）：配对标识、同步标记（预览、执行、撤销、冲突覆盖）、带筛选条件
// Ctrl+A 后删除（藏起来的一个不少）、连带删配对、正在拷贝的目标里删除被拒绝。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-delete
//
// **这个走查会删文件，删掉的进你的系统回收站。** 只删本走查自己新建的小文件（合成素材的
// 复制件，名字都以 cardcopy-test- 开头），结束时（失败时也一样）用
// scripts\recycle-test-helper.ps1 把它们从回收站还原回原处。从不清空回收站。
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ROOT, start, run } from './p8-common.mjs';

const CARD2 = process.argv[5];
const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const WORK = path.dirname(ROOT);
const GROUP = process.env.CARDCOPY_WALK_GROUP_CARD;
const shoot = path.join(ROOT, 'shoot');
const locked = path.join(ROOT, '2026.11.27 - Locked');
fs.mkdirSync(shoot, { recursive: true });
fs.mkdirSync(locked, { recursive: true });

const P = 'cardcopy-test-';
const source = (rel) => path.join(GROUP, ...rel.split('/'));
const put = (from, name, dir = shoot) => fs.copyFileSync(source(from), path.join(dir, `${P}${name}`));
for (const n of [1, 2, 3, 4]) {
  put(`DCIM/104_FUJI/DSCF000${n}.JPG`, `f${n}.JPG`);
  put(`DCIM/104_FUJI/DSCF000${n}.RAF`, `f${n}.RAF`);
}
put('DCIM/111D7200/_DSC0001.JPG', 'n1.JPG');
put('DCIM/111D7200/_DSC0002.JPG', 'n2.JPG');
put('DCIM/104_FUJI/DSCF0001.JPG', 'keep.JPG', locked);
const XMP = '<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
  + '<rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.50"/>'
  + '</rdf:RDF></x:xmpmeta>';
fs.writeFileSync(path.join(shoot, `${P}f4.xmp`), XMP);

const file = (name) => path.join(shoot, `${P}${name}`);
const exists = (name) => fs.existsSync(file(name));
const originals = new Map(fs.readdirSync(shoot).map((n) => [n, fs.readFileSync(path.join(shoot, n))]));
const N = (name) => `${P}${name}`;
const jpgs = ['f1.JPG', 'f2.JPG', 'f3.JPG', 'f4.JPG', 'n1.JPG', 'n2.JPG'];
const rafs = ['f1.RAF', 'f2.RAF', 'f3.RAF', 'f4.RAF'];

/** 只认本走查目录里、名字以 cardcopy-test- 开头的回收站条目。 */
function bin(restore = false) {
  const args = ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', path.join(REPO, 'scripts', 'recycle-test-helper.ps1'), '-Dir', WORK];
  if (restore) args.push('-Restore');
  return JSON.parse(execFileSync('powershell', args, { encoding: 'utf8' }));
}

const ui = await start();
const { js, waitFor, click, check, shot, sleep, send } = ui;
const q = (s) => JSON.stringify(s);

const VK = { Delete: 46, KeyA: 65, KeyZ: 90, Digit3: 51, Digit5: 53 };
async function press(code, key, modifiers = 0) {
  const info = { code, key, windowsVirtualKeyCode: VK[code], modifiers };
  await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...info });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', ...info });
  await sleep(60);
}
const CTRL = 2;
const idle = () => waitFor(`marking.pending.size === 0 && marking.remaining === 0 && marking.stepping === 0 && !marking.refreshTimer`, 30000, '标记写完');
const modal = (id) => js(`({ open: !document.querySelector('#${id}').classList.contains('hidden'), state: document.querySelector('#${id}').dataset.state,
  text: document.querySelector('#${id} .sheet').innerText })`);
const delReady = (state = 'ready') => waitFor(`!document.querySelector('#del-modal').classList.contains('hidden')
  && document.querySelector('#del-modal').dataset.state === '${state}'`, 20000, `删除对话框 ${state}`);
const syncReady = () => waitFor(`!document.querySelector('#sync-modal').classList.contains('hidden')
  && document.querySelector('#sync-modal').dataset.state === 'ready'`, 20000, '同步预览');
const syncCounts = () => js(`Object.fromEntries([...document.querySelectorAll('#sync-counts li')].map((li) => [li.dataset.count, Number(li.dataset.value)]))`);
const rating = (name) => {
  const sidecar = path.join(shoot, N(name.replace(/\.[^.]+$/, '.xmp')));
  if (!fs.existsSync(sidecar)) return null;
  const found = /xmp:Rating="([^"]*)"|<xmp:Rating>([^<]*)</.exec(fs.readFileSync(sidecar, 'utf8'));
  return found ? found[1] ?? found[2] : null;
};

let deletedCount = 0;
try {
  await run(ui, async () => {
    check(bin().items.length === 0, '开始前回收站里没有本走查目录的条目');
    await ui.openCull('shoot', 10);

    // ---------- 配对标识（R13.9） ----------
    await waitFor(`cull.entries.get(${q(N('f1.JPG'))}).pair === ${q(N('f1.RAF'))}`, 20000, '配对');
    const badges = await js(`[...document.querySelectorAll('#cull-grid .cell')].filter((c) => c.dataset.pair).map((c) => c.dataset.path).sort()`);
    check(badges.length === 8 && badges.every((p) => p.includes('-f')), `4 对 RAW+JPEG 带配对标识（${badges.length} 个格子）`);
    check(await js(`[...document.querySelectorAll('#cull-grid .cell[data-pair=""] .badge-pair')].every((b) => b.classList.contains('hidden'))`), '没有配对的不显示标识');
    await shot('pairs');

    // ---------- 同步标记（R13） ----------
    await ui.pick(N('f1.JPG'));
    await ui.pick(N('f2.JPG'), CTRL);
    await ui.pick(N('n1.JPG'), CTRL);
    await press('Digit3', '3');
    await idle();
    await click('#cull-sync');
    await syncReady();
    check(await js(`document.querySelector('input[name="sync-scope"]:checked').value`) === 'selected', '多选时默认范围是选中的文件');
    let counts = await syncCounts();
    check(counts.will === 2 && counts.unpaired === 1 && counts.conflicts === 0, `预览：将同步 2、未配对 1（${JSON.stringify(counts)}）`);
    await js(`document.querySelector('#sync-unpaired').open = true`);
    check((await modal('sync-modal')).text.includes(N('n1.JPG')), '列出了没配对的尼康照片');
    await shot('sync-preview');
    await click('#sync-confirm');
    await waitFor(`document.querySelector('#sync-modal').classList.contains('hidden')`, 5000, '对话框关闭');
    await waitFor(`cull.entries.get(${q(N('f2.RAF'))}).rating === 3 && cull.entries.get(${q(N('f1.RAF'))}).rating === 3`, 30000, 'RAF 带上星级');
    await idle();
    check(rating('f1.RAF') === '3' && rating('f2.RAF') === '3' && rating('f3.RAF') === null, '磁盘上两个 RAF 的 sidecar 写了 3 星');
    check(fs.readFileSync(file('f1.RAF')).equals(originals.get(N('f1.RAF'))), 'RAF 逐字节不变');
    await js(`toggleFilter('type', 'raw'); toggleFilter('stars', '3')`);
    await waitFor(`cull.grid.items.length === 2`, 5000, '只看 RAW 加 3 星');
    check(true, '「只看 RAW + 3 星」直接找到同步过的两个（R13.8）');
    await js(`clearFilter()`);
    await press('KeyZ', 'z', CTRL);
    await idle();
    check(rating('f1.RAF') === null && rating('f2.RAF') === null && exists('f1.xmp'), 'Ctrl+Z 一步撤销整次同步，新建的 sidecar 不删');

    // 冲突：默认不覆盖。
    await ui.pick(N('f1.RAF'));
    await press('Digit5', '5');
    await idle();
    await click('#cull-sync');
    await syncReady();
    await js(`document.querySelector('input[name="sync-scope"][value="folder"]').click()`);
    await waitFor(`document.querySelector('#sync-modal').dataset.state === 'ready'
      && document.querySelectorAll('#sync-conflict-list input').length === 1`, 20000, '有 1 个冲突');
    counts = await syncCounts();
    check(counts.conflicts === 1 && counts.will === 1 && await js(`![...document.querySelectorAll('#sync-conflict-list input')].some((i) => i.checked)`),
      `冲突默认不勾选（${JSON.stringify(counts)}）`);
    await shot('sync-conflict');
    await click('#sync-overwrite-all');
    check((await js(`document.querySelector('#sync-confirm').textContent`)).includes('2'), '勾选「全部覆盖」后按钮显示 2 个');
    await click('#sync-confirm');
    await waitFor(`cull.entries.get(${q(N('f1.RAF'))}).rating === 3`, 30000, '覆盖');
    await idle();
    check(rating('f1.RAF') === '3', '选了覆盖才改成 3 星');

    // ---------- 带筛选条件全选删除（R11.7、R14） ----------
    await js(`toggleFilter('type', 'jpeg')`);
    await waitFor(`cull.grid.items.length === 6 && cull.grid.items.every((e) => e.kind === 'jpeg')`, 5000, '只看 JPEG');
    await ui.pick(N('f1.JPG'));
    await press('KeyA', 'a', CTRL);
    await press('Delete', 'Delete');
    await delReady();
    let text = (await modal('del-modal')).text;
    check(text.includes('6') && await js(`!document.querySelector('#del-pairs').checked`)
      && (await js(`document.querySelector('#del-pairs-label').textContent`)).includes('4'), '确认框：6 个，配对默认不勾选、写明多删 4 个');
    await click('#del-pairs');
    await waitFor(`document.querySelector('#del-modal').dataset.state === 'ready' && document.querySelector('#del-confirm').textContent.includes('10')`, 20000, '勾上配对');
    check((await js(`document.querySelector('#del-sidecars').textContent`)).includes('3'), '勾上配对后，3 个有 .xmp 的 RAF 把 .xmp 也列在里面');
    await click('#del-pairs');
    await waitFor(`document.querySelector('#del-modal').dataset.state === 'ready' && document.querySelector('#del-confirm').textContent.includes('6')`, 20000, '取消配对');
    await click('#del-list-toggle');
    await waitFor(`document.querySelectorAll('#del-list .del-item').length === 6`, 5000, '清单');
    check(await js(`[...document.querySelectorAll('#del-list .del-item')].every((li) => li.dataset.path.endsWith('.JPG') && li.querySelector('img'))`),
      '能查看将删除的清单（带缩略图），里面没有被藏起来的 RAW');
    await shot('delete-confirm');
    await click('#del-confirm');
    await waitFor(`document.querySelector('#del-modal').classList.contains('hidden')`, 60000, '删完');
    deletedCount += 6;
    check(jpgs.every((n) => !exists(n)), '6 张 JPEG 不在原处了');
    check(rafs.every(exists) && exists('f4.xmp') && exists('f1.xmp'), '被筛选藏起来的 RAW 和它们的 .xmp 一个不少');
    check(bin().items.length === 6, '回收站里按原位置找到这 6 个');
    await waitFor(`cull.grid.items.length === 0 && cull.entries.size === 4`, 10000, '列表里去掉了删掉的');
    await js(`clearFilter()`);

    // 删 RAW：它的 .xmp 一起走；全屏里按 Delete 删正在看的这张。
    await ui.pick(N('f4.RAF'));
    await press('Delete', 'Delete');
    await delReady();
    check((await js(`document.querySelector('#del-confirm').textContent`)).includes('1')
      && (await js(`document.querySelector('#del-sidecars').textContent`)).includes('1'), '删 RAW 时写明 1 个 .xmp 跟着走');
    await click('#del-confirm');
    await waitFor(`document.querySelector('#del-modal').classList.contains('hidden')`, 60000, '删完');
    deletedCount += 2;
    check(!exists('f4.RAF') && !exists('f4.xmp') && exists('f3.RAF'), 'RAF 和它的 .xmp 一起进了回收站');

    // 取消：什么都不删。
    await ui.pick(N('f3.RAF'));
    await press('Delete', 'Delete');
    await delReady();
    await press('Delete', 'Delete');
    await click('#del-cancel');
    await sleep(300);
    check(exists('f3.RAF') && !(await modal('del-modal')).open, '取消后什么都没删');

    // ---------- 锁定的文件夹：正在拷贝的目标（R8.4） ----------
    await js(`(async () => { await api.addManualCard(${q(CARD2)}); return true; })()`);
    await waitFor(`state.cards.length === 1 && state.cards[0].file_count != null`, 20000, '虚拟卡');
    await ui.chooseFolder('2026.11.27 - Locked', 1);
    await js(`(async () => { await api.startCopy({ cardKey: state.cards[0].key, project: 'Locked', date: '2026-11-27', append: true }); return true; })()`);
    await ui.pick(N('keep.JPG'));
    await press('Delete', 'Delete');
    await delReady('refused');
    const refused = await js(`({ code: document.querySelector('#del-refused').dataset.code, text: document.querySelector('#del-refused').textContent,
      disabled: document.querySelector('#del-confirm').disabled })`);
    check(refused.code === 'writelock.job' && refused.disabled && refused.text.length > 5, `正在拷贝的目标里删除被拒绝（${refused.text}）`);
    await shot('delete-locked');
    await click('#del-cancel');
    check(fs.existsSync(path.join(locked, N('keep.JPG'))), '锁定文件夹里的文件还在');
    await waitFor(`taskbar.status !== 'running'`, 120000, '拷贝结束');
  });
} finally {
  // ---------- 还原 ----------
  const restored = bin(true);
  const left = bin().items.length;
  const same = [...originals].filter(([name]) => name.endsWith('.JPG') || name.endsWith('.RAF'))
    .every(([name]) => fs.existsSync(path.join(shoot, name)));
  console.log(`还原：从回收站放回 ${restored.restored} 个（本走查删了 ${deletedCount} 个），回收站里本走查的条目剩 ${left} 个，原文件都在：${same}`);
  if (restored.restored !== deletedCount || left !== 0 || !same) process.exitCode = 1;
  else console.log('✔ 删掉的都能从回收站原样找回，回收站里没有遗留本走查的文件');
}
