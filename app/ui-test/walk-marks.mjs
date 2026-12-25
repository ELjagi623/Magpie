// P9 验收 7（R12.6–R12.9），附带 R12.14、R8.4 之外的界面部分和 DNG 确认（DS4）：用真实的
// 键盘和鼠标事件打标，每一步到磁盘上核对。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-marks
//
// **这个走查会改写照片，所以全部素材都是独立的复制件（fs.copyFileSync），绝不用硬链接。**
// 结束时核对 fixtures 里的原件一个字节没变。
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { ROOT, FIXTURES, start, run } from './p8-common.mjs';

const SOURCE = path.join(FIXTURES, 'realcard-small', 'DCIM', '104_FUJI');
const shoot = path.join(ROOT, 'shoot');
fs.mkdirSync(shoot, { recursive: true });

const sha = (file) => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const originals = new Map();
/** 复制一份独立的文件，并确认它和原件不是同一份数据。 */
function copy(from, name) {
  const source = path.join(SOURCE, from);
  const target = path.join(shoot, name);
  fs.copyFileSync(source, target);
  const a = fs.statSync(source, { bigint: true });
  const b = fs.statSync(target, { bigint: true });
  if (b.nlink !== 1n || a.ino === b.ino) throw new Error(`不是独立的复制件：${target}`);
  originals.set(source, originals.get(source) || sha(source));
  return target;
}

const list = fs.readdirSync(SOURCE).sort();
const jpgs = list.filter((n) => n.endsWith('.JPG')).slice(0, 8);
const rafs = list.filter((n) => n.endsWith('.RAF')).slice(0, 2);
const movie = list.find((n) => n.endsWith('.MOV'));
if (jpgs.length < 8 || rafs.length < 2 || !movie) throw new Error('realcard-small 里素材不够');
jpgs.forEach((n, i) => copy(n, `P${i + 1}.JPG`));
rafs.forEach((n, i) => copy(n, `R${i + 1}.RAF`));
copy(rafs[0], 'N1.DNG');
copy(movie, 'V1.MOV');

const ui = await start();
const { js, waitFor, click, check, shot, sleep, send } = ui;
const q = (s) => JSON.stringify(s);
const file = (name) => path.join(shoot, name);

// ---------- 从磁盘上读 ----------
/** JPG 内嵌 XMP 或 sidecar 里写着的值（没有这个属性时为 null）。 */
function onDisk(name) {
  let text;
  if (name.endsWith('.JPG')) {
    text = fs.readFileSync(file(name)).subarray(0, 512 * 1024).toString('utf8');
    const at = text.indexOf('<x:xmpmeta');
    if (at < 0) return { rating: null, label: null };
    text = text.slice(at, text.indexOf('</x:xmpmeta>', at));
  } else {
    const sidecar = file(name.replace(/\.[^.]+$/, '.xmp'));
    if (!fs.existsSync(sidecar)) return { rating: null, label: null };
    text = fs.readFileSync(sidecar, 'utf8');
  }
  const get = (property) => {
    const found = new RegExp(`xmp:${property}="([^"]*)"|<xmp:${property}>([^<]*)<`).exec(text);
    return found ? found[1] ?? found[2] : null;
  };
  return { rating: get('Rating'), label: get('Label') };
}

/** 打任何标记之前各个文件里写着什么（相机原片自带的 XMP 里可能就有 Rating="0"）。 */
const initial = Object.fromEntries(fs.readdirSync(shoot).map((n) => [n, onDisk(n)]));
console.log(`原片自带：P3.JPG Rating=${initial['P3.JPG'].rating} Label=${initial['P3.JPG'].label}`);
const untouched = (n) => onDisk(n).rating === initial[n].rating && onDisk(n).label === initial[n].label;

// ---------- 键盘 ----------
const VK = { Comma: 188, Period: 190, Delete: 46, KeyX: 88, KeyZ: 90, KeyA: 65, Escape: 27, Space: 32 };
const CTRL = 2;
const ALT = 1;
const SHIFT = 8;
async function press(code, key, modifiers = 0) {
  const digit = /^Digit(\d)$/.exec(code);
  const windowsVirtualKeyCode = digit ? 48 + Number(digit[1]) : VK[code];
  const info = { code, key, windowsVirtualKeyCode, modifiers };
  await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...info });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', ...info });
  await sleep(30);
}
const digit = (n, modifiers = 0) => press(`Digit${n}`, String(n), modifiers);

const idle = () => waitFor(`marking.pending.size === 0 && marking.remaining === 0 && marking.stepping === 0 && !marking.refreshTimer`, 30000, '标记写完');
const badge = (name) => js(`(() => { cull.grid.scrollTo(cull.grid.indexOf.get(${q(name)}));
  const cell = [...document.querySelectorAll('#cull-grid .cell')].find((c) => c.dataset.path === ${q(name)});
  return cell && { rating: cell.dataset.rating, label: cell.dataset.label, mark: cell.dataset.mark,
    stars: cell.querySelector('.badge-rating').textContent }; })()`);
const state = () => js(`({ focus: cull.grid.focus, selected: [...cull.grid.selected], paths: cull.grid.items.map((e) => e.path), top: cull.grid.view.scrollTop })`);
const notices = () => js(`document.querySelector('.notice-wrap').textContent`);
const clearNotices = () => js(`document.querySelectorAll('.notice-wrap button').forEach((b) => b.click())`);

/** 按一个键，等写完，核对磁盘和缩略图上的徽标。 */
async function expectMark(name, run, rating, label, what) {
  await run();
  await idle();
  const disk = onDisk(name);
  const cell = await badge(name);
  const shownRating = rating === null ? '0' : rating;
  check(disk.rating === rating && disk.label === label && cell.rating === shownRating && cell.label === (label || ''),
    `${what}：文件里 Rating=${disk.rating} Label=${disk.label}，徽标 ${cell.rating} ${cell.label || '-'}`);
}

await run(ui, async () => {
  await ui.openCull('shoot', 12);

  // ---------- 网格里的单张快捷键 ----------
  await ui.pick('P1.JPG');
  await expectMark('P1.JPG', () => digit(3), '3', null, '按 3');
  check((await badge('P1.JPG')).stars === '★★★', '缩略图上显示三颗星');
  check(await js(`document.querySelector('#cull-mark-status').dataset.state === 'saved'`), '写完以后状态是「已保存」');
  await expectMark('P1.JPG', () => digit(5, CTRL), '5', null, 'Ctrl+5');
  await expectMark('P1.JPG', () => digit(1), '1', null, '按 1');
  await expectMark('P1.JPG', () => press('Period', '.', CTRL), '2', null, 'Ctrl+. 加一星');
  await expectMark('P1.JPG', () => press('Comma', ',', CTRL), '1', null, 'Ctrl+, 减一星');
  await expectMark('P1.JPG', () => digit(0, CTRL), '0', null, 'Ctrl+0 清除星级');
  await expectMark('P1.JPG', () => digit(6), '0', 'Red', '按 6：红色标签');
  await expectMark('P1.JPG', () => digit(7, CTRL), '0', 'Yellow', 'Ctrl+7：黄色');
  await expectMark('P1.JPG', () => digit(8), '0', 'Green', '按 8：绿色');
  await expectMark('P1.JPG', () => digit(9), '0', 'Blue', '按 9：蓝色');
  await expectMark('P1.JPG', () => digit(9), '0', null, '再按 9：取消');
  await expectMark('P1.JPG', () => digit(4), '4', null, '按 4');
  await expectMark('P1.JPG', () => press('KeyX', 'x'), '-1', null, 'X：拒绝');
  check(await js(`cull.entries.get('P1.JPG').rejected`), '列表里显示已拒绝');
  await expectMark('P1.JPG', () => press('KeyX', 'x'), '0', null, '再按 X：取消拒绝');
  await expectMark('P1.JPG', () => press('Delete', 'Delete', ALT), '-1', null, 'Alt+Delete：拒绝');

  // ---------- 撤销与重做 ----------
  await expectMark('P1.JPG', () => press('KeyZ', 'z', CTRL), '0', null, 'Ctrl+Z 回到前值');
  await expectMark('P1.JPG', () => press('KeyZ', 'z', CTRL), '-1', null, '再 Ctrl+Z');
  await expectMark('P1.JPG', () => press('KeyZ', 'Z', CTRL | SHIFT), '0', null, 'Ctrl+Shift+Z 重做');
  await ui.pick('P2.JPG');
  await expectMark('P2.JPG', () => digit(2), '2', null, 'P2 打 2 星');
  await expectMark('P2.JPG', () => digit(5), '5', null, 'P2 改 5 星');
  await expectMark('P2.JPG', () => press('KeyZ', 'z', CTRL), '2', null, '撤销后文件里的 Rating 回到 2');

  // ---------- RAW 和视频 ----------
  const rafBefore = sha(file('R1.RAF'));
  await ui.pick('R1.RAF');
  await expectMark('R1.RAF', () => digit(3), '3', null, 'RAF 打 3 星（写 sidecar）');
  check(sha(file('R1.RAF')) === rafBefore && fs.existsSync(file('R1.xmp')), 'RAF 逐字节不变，旁边有 R1.xmp');
  const movBefore = sha(file('V1.MOV'));
  await ui.pick('V1.MOV');
  await digit(4);
  await idle();
  check((await badge('V1.MOV')).rating === '4' && sha(file('V1.MOV')) === movBefore && !fs.existsSync(file('V1.xmp')),
    '视频打标：徽标更新，文件不变，不建 sidecar');

  // ---------- 输入框里打字不触发 ----------
  await ui.pick('P3.JPG');
  await js(`(() => { const i = document.createElement('input'); i.type = 'text'; i.id = 'walk-input';
    document.querySelector('#view-cull').prepend(i); i.focus(); })()`);
  for (const [code, key] of [['Digit4', '4'], ['KeyX', 'x'], ['Digit6', '6']]) {
    await send('Input.dispatchKeyEvent', { type: 'keyDown', code, key, text: key, windowsVirtualKeyCode: key.toUpperCase().charCodeAt(0) });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', code, key });
  }
  await sleep(400);
  const typed = await js(`document.querySelector('#walk-input').value`);
  check(typed === '4x6' && untouched('P3.JPG') && (await badge('P3.JPG')).rating === '0', `输入框里打字（${typed}）不打标`);
  await js(`document.querySelector('#walk-input').remove()`);
  // 输入框挤窄过网格：等它按原来的宽度重排完（下一帧）再按坐标点格子。
  await waitFor(`cull.grid.cols === Math.max(1, Math.floor((cull.grid.view.clientWidth - 8) / (cull.grid.size + 8)))`, 5000, '网格重排');
  await sleep(200);

  // ---------- 多选；只作用于看得见且选中的（R11.7） ----------
  await ui.pick('P3.JPG');
  await ui.pick('P4.JPG', CTRL);
  await ui.pick('P5.JPG', CTRL);
  await digit(4);
  await idle();
  check(['P3.JPG', 'P4.JPG', 'P5.JPG'].every((n) => onDisk(n).rating === '4') && untouched('P6.JPG'),
    '多选三张一起打 4 星，别的不动');
  await shot('marks-grid');
  await press('KeyZ', 'z', CTRL);
  await idle();
  check(['P3.JPG', 'P4.JPG', 'P5.JPG'].every(untouched), '一次撤销退回整批（和原片里写的一样）');

  await ui.pick('R2.RAF');
  await ui.pick('P6.JPG', CTRL);
  await js(`toggleFilter('type', 'jpeg')`);
  await waitFor(`cull.grid.items.every((e) => e.kind === 'jpeg')`, 5000, '只看 JPEG');
  check((await state()).selected.join() === 'P6.JPG', '被筛掉的 RAF 不再算选中');
  await press('KeyA', 'a', CTRL);
  await digit(8);
  await idle();
  check(jpgs.every((_, i) => onDisk(`P${i + 1}.JPG`).label === 'Green') && onDisk('R2.RAF').label === null
    && !fs.existsSync(file('R2.xmp')), '筛选下全选打标只动看得见的 8 张 JPG');
  await js(`clearFilter()`);

  // ---------- R12.9：筛选视图里打标后停在下一张 ----------
  await js(`toggleFilter('stars', '0')`);
  await waitFor(`cull.grid.items.length > 5`, 5000, '只看未打星');
  let before = await state();
  const at = 3;
  await ui.pick(before.paths[at]);
  before = await state();
  await digit(3);
  await waitFor(`!cull.grid.indexOf.has(${q(before.paths[at])})`, 5000, '打了星的从列表里消失');
  let now = await state();
  check(now.focus === before.paths[at + 1] && now.selected.join() === before.paths[at + 1] && now.top === before.top,
    `网格里停在下一张（${now.focus}），滚动位置不动`);
  await digit(3);
  await waitFor(`cull.grid.focus === ${q(before.paths[at + 2])}`, 5000, '接着打下一张');
  check(true, '连续打标一张接一张往后走');
  await idle();

  // 全屏里同样停在下一张。
  before = await state();
  await ui.pick(before.paths[2]);
  await press('Space', ' ');
  await ui.waitClear(before.paths[2]);
  await digit(5);
  await waitFor(`viewer.open && viewer.path === ${q(before.paths[3])}`, 10000, '全屏停到下一张');
  check(true, `全屏打标后停在下一张（${before.paths[3]}），没有跳回开头`);
  await idle();
  await press('Escape', 'Escape');
  await ui.waitClosed();
  await js(`clearFilter()`);

  // ---------- 全屏里的快捷键 ----------
  await ui.pick('P7.JPG');
  await press('Space', ' ');
  await ui.waitClear('P7.JPG');
  const viewerRating = () => js(`document.querySelector('#viewer-rating').dataset.rating`);
  await digit(2);
  await idle();
  check(onDisk('P7.JPG').rating === '2' && await viewerRating() === '2', '全屏按 2');
  await digit(5, CTRL);
  await idle();
  check(onDisk('P7.JPG').rating === '5', '全屏 Ctrl+5');
  await digit(6);
  await idle();
  check(onDisk('P7.JPG').label === 'Red', '全屏按 6');
  await press('KeyX', 'x');
  await idle();
  check(onDisk('P7.JPG').rating === '-1', '全屏 X 拒绝');
  await press('KeyZ', 'z', CTRL);
  await idle();
  check(onDisk('P7.JPG').rating === '5' && await viewerRating() === '5', '全屏 Ctrl+Z');
  await digit(0);
  await idle();
  check(onDisk('P7.JPG').rating === '0', '全屏按 0');
  check(await js(`viewer.open && viewer.path === 'P7.JPG' && document.querySelector('#viewer-stage').dataset.clear === 'P7.JPG'`),
    '改写以后画面还在原来那张上（没有换号重载）');
  await shot('marks-fullscreen');
  await press('Escape', 'Escape');
  await ui.waitClosed();

  // ---------- 右键菜单（紫色只在这里） ----------
  await ui.pick('P8.JPG');
  const center = await ui.cellCenter('P8.JPG');
  for (const type of ['mousePressed', 'mouseReleased']) {
    await send('Input.dispatchMouseEvent', { type, x: center.x, y: center.y, button: 'right', clickCount: 1 });
  }
  await waitFor(`!document.querySelector('#mark-menu').classList.contains('hidden')`, 5000, '右键菜单');
  await shot('marks-menu');
  await click('#mark-menu [data-mark="label-Purple"]');
  await idle();
  check(onDisk('P8.JPG').label === 'Purple', '右键菜单打紫色标签（写英文名 Purple）');

  // ---------- DNG：第一次要确认（DS4） ----------
  const dngBefore = sha(file('N1.DNG'));
  await ui.pick('N1.DNG');
  await digit(3);
  await waitFor(`!document.querySelector('#mark-dng').classList.contains('hidden')`, 10000, 'DNG 确认框');
  await sleep(400); // 等对话框淡入完
  await shot('marks-dng-confirm');
  const dialog = await js(`document.querySelector('#mark-dng').textContent`);
  await sleep(300);
  check(dialog.includes('Lightroom Classic') && !fs.existsSync(file('N1.xmp')), '确认框说明 Lightroom 读不到，回答之前什么都没写');
  await digit(5);
  await sleep(300);
  check(!fs.existsSync(file('N1.xmp')), '对话框开着时按键不打标');
  await clearNotices();
  await click('#mark-dng-deny');
  await waitFor(`document.querySelector('.notice-wrap').textContent.includes('DNG')`, 10000, '拒绝后的提示');
  await sleep(300);
  check(!fs.existsSync(file('N1.xmp')) && (await badge('N1.DNG')).rating === '0' && sha(file('N1.DNG')) === dngBefore,
    `拒绝：不写并提示（${(await notices()).slice(0, 60)}…）`);
  await digit(3);
  await sleep(600);
  check(await js(`document.querySelector('#mark-dng').classList.contains('hidden')`) && !fs.existsSync(file('N1.xmp')),
    '记住了选择：不再询问，也不写');

  // 设置入口在拷卡栏目里。
  await click('#nav-copy');
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页');
  check(await js(`document.querySelector('#set-dng').value === 'deny'`), '设置页显示记住的选择');
  await ui.select('#set-dng', 'ask');
  await shot('marks-settings-dng', '#set-dng');
  await click('#set-save');
  await waitFor(`document.querySelector('#settings').classList.contains('hidden')`, 10000, '保存设置');
  await click('#nav-cull');
  await sleep(300);
  await ui.pick('N1.DNG');
  await digit(4);
  await waitFor(`!document.querySelector('#mark-dng').classList.contains('hidden')`, 10000, '改回询问后再次确认');
  await click('#mark-dng-allow');
  await idle();
  await waitFor(`cull.entries.get('N1.DNG').rating === 4`, 10000, 'DNG 打标生效');
  check(onDisk('N1.DNG').rating === '4' && sha(file('N1.DNG')) === dngBefore, '同意后写 sidecar，DNG 本身不变');

  // ---------- 写不进去时（R12.14） ----------
  await clearNotices();
  await ui.pick('P6.JPG');
  await idle();
  const shownBefore = (await badge('P6.JPG')).rating;
  const bytesBefore = sha(file('P6.JPG'));
  fs.chmodSync(file('P6.JPG'), 0o444);
  await digit(shownBefore === '2' ? 1 : 2);
  await waitFor(`cull.grid.items.find((e) => e.path === 'P6.JPG')?.mark_state === 'failed'`, 10000, '失败状态');
  const failed = await badge('P6.JPG');
  const status = await js(`({ text: document.querySelector('#cull-mark-status').textContent, state: document.querySelector('#cull-mark-status').dataset.state })`);
  check(failed.rating === shownBefore && failed.mark === 'failed' && sha(file('P6.JPG')) === bytesBefore,
    `只读文件：徽标退回原值 ${failed.rating}，标着「未保存」，文件没变`);
  check(status.state === 'failed' && (await notices()).includes('P6.JPG'), `有明确提示，状态行：${status.text}`);
  await shot('marks-failed');
  fs.chmodSync(file('P6.JPG'), 0o666);
  await digit(5);
  await idle();
  check(onDisk('P6.JPG').rating === '5' && (await badge('P6.JPG')).mark === '', '去掉只读后能写，失败标记消失');

  // ---------- 收尾 ----------
  const leftovers = fs.readdirSync(shoot).filter((n) => n.includes('cardcopy'));
  check(leftovers.length === 0, '没有留下临时文件和备份');
  check([...originals].every(([source, hash]) => sha(source) === hash), 'fixtures 里的原件一个字节没变');
});
