// P7 界面走查：文件夹树（懒加载、展开、收起）、「包含子文件夹」、缩略图和问题文件的显示、
// 外部改动 2 秒内反映（R10.9）、选片根目录默认跟随拷卡且改了不影响拷卡（R9.4）、
// 缩略图缓存的查看和清理。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-cull-tree
// 用脚本生成的虚拟素材，全部在 .pipeline\testdata\ 下。
import fs from 'node:fs';
import path from 'node:path';
import { connect, listFiles } from './cdp.mjs';

const [OUT, , ROOT] = process.argv.slice(2);
const GROUP_CARD = process.env.CARDCOPY_WALK_GROUP_CARD;
if (!ROOT || !GROUP_CARD || !process.env.CARDCOPY_WALK_HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');
const HOME = process.env.CARDCOPY_WALK_HOME;

const PROJECT = '2026.11.27 - Campus';
const project = path.join(ROOT, PROJECT);
fs.cpSync(path.join(GROUP_CARD, 'DCIM'), project, { recursive: true });
fs.mkdirSync(path.join(ROOT, 'Archive', 'older'), { recursive: true });
const fuji = path.join(project, '104_FUJI');
fs.writeFileSync(path.join(fuji, 'DSCF0001.xmp'), '<x:xmpmeta/>');
fs.writeFileSync(path.join(fuji, 'zz-zero.jpg'), '');
fs.writeFileSync(path.join(fuji, 'zz-broken.jpg'), 'not a picture');
fs.writeFileSync(path.join(fuji, 'zz-notes.xyz'), 'notes');
const OTHER = path.join(path.dirname(ROOT), 'other-library');
fs.mkdirSync(path.join(OTHER, 'Wedding'), { recursive: true });

const onDisk = (dir) => listFiles(dir).filter((f) => !f.toLowerCase().endsWith('.xmp'));
const treeBefore = listFiles(ROOT);

const ui = await connect(OUT);
const { js, waitFor, click, typeInto, shot, text, visible, check, sleep } = ui;
const q = (s) => JSON.stringify(s);

const treeRows = () => js(`[...document.querySelectorAll('#cull-tree .tree-row')].map((r) => ({
  path: r.dataset.path, level: Number(r.getAttribute('aria-level')), name: r.querySelector('.tree-name').textContent,
  expanded: r.getAttribute('aria-expanded'), current: r.classList.contains('current') }))`);
const row = (p) => `#cull-tree .tree-row[data-path=${q(p)}]`;
const listed = () => js(`cull.grid.items.map((i) => i.path)`);
const settle = (count, what, folder) => waitFor(`!cull.opening && cull.complete && cull.grid.items.length === ${count}${folder === undefined ? '' : ` && cull.folder === ${JSON.stringify(folder)}`}`, 10000, what);
/** 看得见的格子是否都有了结果：缩略图出来，或者明确显示打不开。 */
const visibleSettled = `[...document.querySelectorAll('#cull-grid .cell')].length > 0
  && [...document.querySelectorAll('#cull-grid .cell')].every((c) => {
    const img = c.querySelector('img.thumb');
    return c.classList.contains('failed') || (img && img.complete && img.naturalWidth > 0 && c.classList.contains('loaded'));
  })`;

/** 本软件正在读里面的文件（缩略图、拍摄信息）的那一小会儿，Windows 不让改文件夹名：稍等重试。 */
async function renameFolder(from, to) {
  const end = Date.now() + 5000;
  for (;;) {
    try {
      fs.renameSync(from, to);
      return;
    } catch (e) {
      if (e.code !== 'EPERM' || Date.now() > end) throw e;
      await new Promise((r) => setTimeout(r, 100));
    }
  }
}

/** 从现在起到条件成立用了多久（毫秒）。 */
async function timed(expr, ms, what) {
  const started = Date.now();
  await waitFor(expr, ms, what);
  return Date.now() - started;
}

try {
  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening`, 10000, '选片读取完成');
  check((await text('#cull-root-path')) === ROOT, '选片根目录默认等于拷卡根目录');
  check((await text('#cull-root-note')) === await js(`T('cull.root.follows')`), '并说明是跟随拷卡');
  check(await js(`document.querySelector('#cull-include-sub').checked`), '「包含子文件夹」默认开');

  // ---------- 树：懒加载、展开、收起 ----------
  let rows = await treeRows();
  check(rows.map((r) => r.name).join() === `${path.basename(ROOT)},${PROJECT},Archive` || rows.map((r) => r.name).join() === `${path.basename(ROOT)},Archive,${PROJECT}`,
    `根目录下列出两个文件夹：${rows.map((r) => r.name)}`);
  check(rows[0].level === 1 && rows.slice(1).every((r) => r.level === 2), '按层级缩进');
  check(await js(`cull.nodes.get(${q(PROJECT)}).children === null`), '没展开的文件夹还没读它的子文件夹（懒加载）');
  await click(`${row(PROJECT)} .tree-toggle`);
  await waitFor(`!!document.querySelector(${q(row(`${PROJECT}/104_FUJI`))})`, 5000, '展开项目');
  rows = await treeRows();
  check(rows.filter((r) => r.level === 3).map((r) => r.name).join() === '104_FUJI,111D7200', '展开露出子文件夹');
  await click(`${row(PROJECT)} .tree-toggle`);
  await waitFor(`!document.querySelector(${q(row(`${PROJECT}/104_FUJI`))})`, 5000, '收起项目');
  check(true, '可以收起');

  // ---------- 点项目文件夹 ----------
  await click(`${row(PROJECT)} .tree-name`);
  const all = onDisk(project);
  await settle(all.length, '项目内容', PROJECT);
  check(await js(`!!document.querySelector(${q(row(`${PROJECT}/104_FUJI`))})`), '点击文件夹即展开');
  let paths = await listed();
  check([...paths].sort().join() === [...all].sort().join(), `开着「包含子文件夹」同时列出 104_FUJI 和 111D7200 的 ${all.length} 个文件`);
  check(!paths.some((p) => p.toLowerCase().endsWith('.xmp')), '.xmp 不单独列出');
  await waitFor(visibleSettled, 20000, '看得见的缩略图');
  const cells = await js(`[...document.querySelectorAll('#cull-grid .cell')].map((c) => ({ path: c.dataset.path, kind: c.dataset.kind,
    problem: c.dataset.problem, loaded: c.classList.contains('loaded'),
    video: !c.querySelector('.badge-video').classList.contains('hidden'), badge: c.querySelector('.badge-video').textContent,
    why: c.querySelector('.cell-why').textContent, slots: ['.badge-rating', '.badge-label', '.badge-reject'].every((s) => !!c.querySelector(s)) }))`);
  check(cells.filter((c) => c.loaded).length >= 6, `缩略图显示出来了（看得见的 ${cells.filter((c) => c.loaded).length} 张）`);
  check(cells.every((c) => c.slots), '缩略图上预留了星级、颜色标签、拒绝标记的位置');
  await shot('project-with-subfolders');

  // 滚到底，看视频和打不开的文件。
  await click(`${row(`${PROJECT}/104_FUJI`)} .tree-name`);
  await settle(onDisk(fuji).length, '104_FUJI', `${PROJECT}/104_FUJI`);
  await js(`(() => { cull.grid.view.scrollTop = cull.grid.view.scrollHeight; return true; })()`);
  await sleep(300);
  await waitFor(visibleSettled, 20000, '末尾的缩略图');
  await waitFor(`[...cull.entries.values()].every((e) => e.info_ready)`, 10000, '拍摄信息读完');
  const info = await js(`Object.fromEntries([...cull.entries.values()].map((e) => [e.name, e]))`);
  check(info['DSCF0001.RAF']?.sidecars.join() === 'DSCF0001.xmp', '.xmp 挂在所属 RAW 上');
  const mov = Object.values(info).find((e) => e.kind === 'video');
  const movCell = await js(`(() => { const c = [...document.querySelectorAll('#cull-grid .cell')].find((x) => x.dataset.kind === 'video');
    return c && { badge: c.querySelector('.badge-video').textContent, hidden: c.querySelector('.badge-video').classList.contains('hidden') }; })()`);
  if (movCell) check(!movCell.hidden && movCell.badge.includes('▶') && movCell.badge.includes('00:24'), `视频有明显标识和时长（${movCell.badge}）`);
  else check(mov?.duration_ms === 24000, '读到视频时长');
  check(info['zz-zero.jpg'].problem === 'cull.problem.empty', '0 字节文件在列表里并说明原因');
  check(info['zz-notes.xyz'].problem === 'cull.problem.unsupported', '未知类型在列表里并说明原因');
  check(['cull.problem.bad_header', 'thumb.decode_failed'].includes(info['zz-broken.jpg'].problem), '损坏的 JPG 在列表里并说明原因');
  await waitFor(`[...document.querySelectorAll('#cull-grid .cell')].some((c) => c.dataset.problem)`, 5000, '问题标记');
  await shot('video-and-problem-files');

  // ---------- 包含子文件夹 ----------
  await click(`${row(PROJECT)} .tree-name`);
  await settle(all.length, '回到项目', PROJECT);
  await click('#cull-include-sub');
  await settle(0, '不含子文件夹');
  check(await visible('#cull-message'), '关掉「包含子文件夹」后只列本层（项目文件夹里没有直接的文件）');
  fs.writeFileSync(path.join(project, 'cover.txt'), 'top level');
  await settle(1, '本层的新文件');
  check((await listed())[0] === 'cover.txt', '本层新增的文件照样出现');
  fs.rmSync(path.join(project, 'cover.txt'));
  await settle(0, '本层删除');
  await click('#cull-include-sub');
  await settle(all.length, '重新包含子文件夹');

  // ---------- 外部改动 2 秒内反映 ----------
  const sample = path.join(fuji, 'DSCF0001.JPG');
  fs.copyFileSync(sample, path.join(fuji, 'DSCF9999.JPG'));
  let took = await timed(`cull.entries.has('104_FUJI/DSCF9999.JPG')`, 5000, '新增');
  check(took <= 2000, `新增文件 ${took} 毫秒内出现`);
  fs.renameSync(path.join(fuji, 'DSCF9999.JPG'), path.join(fuji, 'DSCF9998.JPG'));
  took = await timed(`cull.entries.has('104_FUJI/DSCF9998.JPG') && !cull.entries.has('104_FUJI/DSCF9999.JPG')`, 5000, '改名');
  check(took <= 2000, `改名 ${took} 毫秒内反映`);
  fs.rmSync(path.join(fuji, 'DSCF9998.JPG'));
  took = await timed(`!cull.entries.has('104_FUJI/DSCF9998.JPG')`, 5000, '删除');
  check(took <= 2000, `删除 ${took} 毫秒内反映`);
  // 像刚拷进来一个新项目。
  const NEW = '2026.12.1 - New';
  fs.cpSync(project, path.join(ROOT, NEW), { recursive: true });
  took = await timed(`!!document.querySelector(${q(row(NEW))})`, 5000, '树里出现新项目');
  check(took <= 2000, `新项目 ${took} 毫秒内出现在树里`);
  fs.mkdirSync(path.join(project, '999_NEW'));
  took = await timed(`!!document.querySelector(${q(row(`${PROJECT}/999_NEW`))})`, 5000, '新的子文件夹');
  check(took <= 2000, `展开着的文件夹里新建子文件夹 ${took} 毫秒内出现`);
  fs.rmdirSync(path.join(project, '999_NEW'));
  await waitFor(`!document.querySelector(${q(row(`${PROJECT}/999_NEW`))})`, 5000, '删掉的子文件夹消失');

  // 正在看的文件夹被改名：回到上一级，不停在空白处。
  await click(`${row(NEW)} .tree-name`);
  await settle(onDisk(path.join(ROOT, NEW)).length, '打开新项目', NEW);
  await click(`${row(`${NEW}/111D7200`)} .tree-name`);
  await settle(onDisk(path.join(ROOT, NEW, '111D7200')).length, '打开子文件夹', `${NEW}/111D7200`);
  await renameFolder(path.join(ROOT, NEW, '111D7200'), path.join(ROOT, NEW, 'renamed'));
  await waitFor(`cull.folder === ${q(NEW)} && !cull.opening`, 5000, '回到上一级');
  await waitFor(`!!document.querySelector(${q(row(`${NEW}/renamed`))})`, 5000, '树里是新名字');
  check(true, '正在看的文件夹被改名后回到上一级，树里显示新名字');
  fs.rmSync(path.join(ROOT, NEW), { recursive: true });
  await waitFor(`!document.querySelector(${q(row(NEW))}) && cull.folder === ''`, 8000, '新项目删掉后回到根');

  // ---------- 选片根目录独立 ----------
  await ui.nextPick(OTHER);
  await click('#cull-root-button');
  await click('#cull-root-other');
  await waitFor(`!!document.querySelector(${q(row('Wedding'))})`, 8000, '换了选片根目录');
  check((await text('#cull-root-path')) === OTHER, '选片可以换到别的文件夹');
  check((await js(`document.querySelector('#root-path').textContent`)) === ROOT, '拷卡的存储根目录没有变');
  check(await js(`state.defaultRoot === ${q(ROOT)}`), '拷卡目标仍是原来的位置');
  await shot('own-cull-root');
  await click('#cull-root-button');
  await click('#cull-root-follow');
  await waitFor(`document.querySelector('#cull-root-path').textContent === ${q(ROOT)} && !!document.querySelector(${q(row(PROJECT))})`, 8000, '改回跟随');
  check(true, '可以改回跟随拷卡');

  // 切走再回来，展开状态和打开的文件夹还在。
  await waitFor(`cull.ready && !cull.opening`, 5000, '稳定');
  await click(`${row(PROJECT)} .tree-name`);
  await settle(all.length, '打开项目', PROJECT);
  await click('#nav-copy');
  await click('#nav-cull');
  check(await js(`cull.folder === ${q(PROJECT)} && cull.grid.items.length === ${all.length}`), '切换栏目后仍在原来的文件夹');
  await sleep(700);
  const saved = JSON.parse(fs.readFileSync(path.join(HOME, 'data', 'state', 'ui-state.json'), 'utf8')).cull;
  check(saved.folder === PROJECT && saved.expanded.includes(PROJECT) && saved.include_sub === true, '打开的文件夹和展开节点记进了 ui-state.json');

  // 页面重新载入（相当于界面重启）后恢复。
  await ui.send('Page.reload');
  await sleep(1500);
  await waitFor(`typeof cull !== 'undefined' && document.querySelector('#version').textContent !== ''`, 30000, '重新载入');
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening && cull.grid.items.length === ${all.length}`, 10000, '恢复上次的文件夹');
  check(await js(`!!document.querySelector(${q(row(`${PROJECT}/104_FUJI`))})`), '重新载入后恢复上次的文件夹和展开状态');

  // 缩略图大小滑块。
  await js(`(() => { const s = document.querySelector('#cull-size'); s.value = '320'; s.dispatchEvent(new Event('input', { bubbles: true })); return true; })()`);
  await waitFor(`document.querySelector('#cull-grid .cell').offsetWidth === 320`, 3000, '放大缩略图');
  await waitFor(visibleSettled, 20000, '大缩略图');
  check(await js(`[...document.querySelectorAll('#cull-grid img.thumb')].every((i) => i.src.endsWith('t=512') && Math.max(i.naturalWidth, i.naturalHeight) <= 512)`), '放大后改用大一档缩略图');
  await shot('large-thumbnails');

  // ---------- 缓存 ----------
  const added = listFiles(ROOT).filter((f) => !treeBefore.includes(f));
  check(added.length === 0, `浏览没有往存储位置里写任何文件${added.length ? `：${added}` : ''}`);
  const cacheDir = path.join(HOME, 'data', 'cache', 'thumbs');
  check(listFiles(cacheDir).some((f) => f.endsWith('.jpg')), '缩略图缓存在数据目录 data\\cache\\thumbs');
  await click('#nav-copy');
  await click('#btn-settings');
  await waitFor(`document.querySelector('#set-cache-path').textContent === ${q(cacheDir)}`, 8000, '缓存信息');
  check((await js(`document.querySelector('#set-cache-limit').value`)) === '2048', '缓存上限默认 2048 MB');
  await typeInto('#set-cache-limit', '10');
  await click('#set-cache-apply');
  await waitFor(`document.querySelector('#set-cache-error').textContent !== ''`, 5000, '过小的上限被拒绝');
  await typeInto('#set-cache-limit', '100');
  await click('#set-cache-apply');
  await waitFor(`document.querySelector('#set-cache-usage').textContent.includes('100 MB') && document.querySelector('#set-cache-error').textContent === ''`, 5000, '改上限');
  check(true, '可以改缓存上限');
  await shot('cache-settings', '#set-cache-usage');
  await click('#set-cache-clear');
  await waitFor(`document.querySelector('#set-cache-usage').textContent.includes('0 B')`, 10000, '清理缓存');
  check(listFiles(cacheDir).filter((f) => f.endsWith('.jpg')).length === 0, '「清理缓存」后缓存为空');
  await click('#set-cancel');

  await sleep(300);
  // 图片请求在打不开的文件上返回 415 是预期的（浏览器会记一条资源错误），不算页面异常。
  const real = ui.pageErrors.filter((e) => !/thumb\.localhost|415/.test(e));
  check(real.length === 0, `页面没有异常和控制台错误${real.length ? `：${real.join('；')}` : ''}`);
  console.log(`共 ${ui.checkCount()} 项检查通过`);
} catch (e) {
  console.error(e.message);
  console.error(ui.pageErrors.join('\n'));
  await shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  ui.close();
}
