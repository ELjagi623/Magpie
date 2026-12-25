// P8 验收 10（R10.4、R10.10）：详细信息列表、大图 + 缩略图条渲染全部字段；信息面板显示富士
// JPG 的相机、镜头、焦距、光圈、快门、ISO。附带核对已有标记的显示、`.xmp` 被别的程序改了
// 之后跟着更新（R12.12）、查看方式和排序的记忆（R10.9）。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-views
import fs from 'node:fs';
import path from 'node:path';
import { ROOT, FIXTURES, linkTree, start, run } from './p8-common.mjs';

linkTree('realcard-small/DCIM', 'shoot');
const shoot = path.join(ROOT, 'shoot');
const xmp = (attrs) => `<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" ${attrs}/></rdf:RDF></x:xmpmeta>`;
// 带 4 星和红色标签的 JPG：另外复制一份再插 XMP（不能改硬链接的内容）。
const original = fs.readFileSync(path.join(FIXTURES, 'realcard-small', 'DCIM', '104_FUJI', 'DSCF4307.JPG'));
const body = Buffer.concat([Buffer.from('http://ns.adobe.com/xap/1.0/\0', 'latin1'), Buffer.from(xmp('xmp:Rating="4" xmp:Label="Red"'))]);
const head = Buffer.from([0xff, 0xe1, 0, 0]);
head.writeUInt16BE(body.length + 2, 2);
fs.writeFileSync(path.join(shoot, '104_FUJI', 'RATED.JPG'), Buffer.concat([original.subarray(0, 2), head, body, original.subarray(2)]));
// 一个「拒绝」的 RAW（sidecar 是新文件）。
const sidecar = path.join(shoot, '104_FUJI', 'DSCF4308.xmp');
fs.writeFileSync(sidecar, xmp('xmp:Rating="-1"'));

const ui = await start();
const { js, waitFor, click, check, shot, sleep, text, key, send } = ui;
const q = (s) => JSON.stringify(s);
const FUJI = '104_FUJI/DSCF4306.JPG';

const row = (file) => js(`(() => { cull.grid.scrollTo(cull.grid.indexOf.get(${q(file)}));
  const cell = [...document.querySelectorAll('#cull-grid .cell')].find((c) => c.dataset.path === ${q(file)});
  const get = (s) => cell.querySelector(s).textContent;
  return { name: get('.col-name'), taken: get('.col-taken'), type: get('.col-type'), dims: get('.col-dims'), size: get('.col-size'),
    rating: get('.col-rating'), label: get('.col-label'), camera: get('.col-camera') }; })()`);
const info = () => js(`Object.fromEntries([...document.querySelectorAll('#cull-info-list dd')].map((d) => [d.dataset.field, d.textContent]))`);
const entry = (file) => js(`cull.entries.get(${q(file)})`);

await run(ui, async () => {
  await ui.openCull('shoot', 63);

  // ---------- 详细信息列表 ----------
  await click('#cull-views .view-btn[data-view="list"]');
  await waitFor(`cull.grid.layout === 'list' && document.querySelectorAll('#cull-grid .cell-row').length > 5`, 5000, '列表');
  const headings = await js(`[...document.querySelectorAll('#cull-list-row > *')].map((c) => c.textContent.replace(/ [↑↓]$/, '')).filter(Boolean)`);
  const expected = await js(`['name','taken','type','dims','size','rating','label','camera'].map((k) => T('cull.col.' + k))`);
  check(headings.join() === expected.join(), `表头：${headings.join(' / ')}`);
  const jpg = await row(FUJI);
  const e = await entry(FUJI);
  check(jpg.name === 'DSCF4306.JPG' && jpg.taken === e.taken && /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d$/.test(jpg.taken) && jpg.type === 'JPG'
    && jpg.dims === '6240 × 4160' && jpg.size.endsWith('MB') && jpg.camera === 'X-Pro3' && jpg.rating === '' && jpg.label === '',
  `富士 JPG 一行：${Object.values(jpg).filter(Boolean).join(' | ')}`);
  const raf = await row('104_FUJI/DSCF4307.RAF');
  check(raf.type === 'RAF' && raf.dims === '6240 × 4160' && raf.camera === 'X-Pro3', `RAF 的尺寸是传感器尺寸：${raf.dims}`);
  const nikon = await row('111D7200/_DSC8860.JPG');
  check(nikon.camera === 'NIKON D7200' && nikon.dims.includes('×'), `尼康一行：${nikon.camera} ${nikon.dims}`);
  const mov = await row('104_FUJI/DSCF4347.MOV');
  check(mov.type === 'MOV' && mov.dims === '1920 × 1080' && mov.taken !== '', `视频一行：${mov.dims} ${mov.taken}`);
  const rated = await row('104_FUJI/RATED.JPG');
  check(rated.rating === '★★★★' && rated.label === await js(`T('cull.label.red')`), `已有标记：${rated.rating} ${rated.label}`);
  const rejected = await row('104_FUJI/DSCF4308.RAF');
  check(rejected.rating === await js(`T('cull.mark.rejected')`), `xmp:Rating = -1 显示为「${rejected.rating}」`);
  await shot('details-list');
  check(await js(`document.querySelectorAll('#cull-grid .cell').length < 60`), '列表也是只渲染看得见的行');

  // 点表头排序。
  await click('#cull-list-row [data-sort="size"]');
  let sizes = await js(`cull.grid.items.map((i) => i.size)`);
  check(sizes.every((v, i) => !i || sizes[i - 1] <= v) && await js(`cull.sort === 'size' && !cull.sortDesc`), '点「大小」表头按大小升序');
  await click('#cull-list-row [data-sort="size"]');
  sizes = await js(`cull.grid.items.map((i) => i.size)`);
  check(sizes.every((v, i) => !i || sizes[i - 1] >= v) && await js(`document.querySelector('#cull-sort').value === 'size' && cull.sortDesc`), '再点变降序，工具栏同步');
  await ui.select('#cull-sort', 'rating');
  const ranks = await js(`cull.grid.items.map((i) => CullSort.rank(i))`);
  check(ranks[0] === 4 && ranks[ranks.length - 1] === -1, '按星级降序：4 星最前，拒绝的最后');

  // 列表里的键盘选择。
  await ui.pick((await ui.paths())[2]);
  await key('ArrowDown');
  await key('ArrowDown', 8);
  check(await js(`cull.grid.selected.size === 2 && cull.grid.focus === cull.grid.items[4].path`), '列表里方向键和 Shift 连选有效');

  // ---------- 信息面板 ----------
  await ui.select('#cull-sort', 'capture');
  await click('#cull-sort-dir');
  await click('#cull-info-toggle');
  await ui.pick(FUJI);
  const fields = await info();
  const want = { camera: 'X-Pro3', lens: 'XF23mmF2 R WR', focal: '23 mm', aperture: 'f/2', exposure: '1/150 s', iso: '6400' };
  for (const [field, value] of Object.entries(want)) check(fields[field] === value, `信息面板 ${field} = ${fields[field]}`);
  check(fields.taken === e.taken && fields.dims === '6240 × 4160', `信息面板时间 ${fields.taken}、尺寸 ${fields.dims}`);
  const labels = await js(`[...document.querySelectorAll('#cull-info-list dt')].map((d) => d.textContent)`);
  const needed = await js(`['taken','camera','lens','focal','aperture','exposure','iso'].map((k) => T('cull.info.' + k))`);
  check(needed.every((l) => labels.includes(l)), `字段名齐全：${needed.join('、')}`);
  await shot('info-panel');
  await key('ArrowRight');
  check((await info()).name === await js(`cull.grid.items[cull.grid.indexOf.get(cull.grid.focus)].name`), '焦点移动后面板跟着换');

  // ---------- 大图 + 缩略图条 ----------
  await ui.pick(FUJI);
  await click('#cull-views .view-btn[data-view="loupe"]');
  await waitFor(`document.querySelector('#loupe-stage').dataset.clear === ${q(FUJI)}`, 30000, '大图');
  const loupe = await js(`(() => { const img = document.querySelector('#loupe-stage img'), stage = document.querySelector('#cull-loupe').getBoundingClientRect(),
      strip = cull.grid.view.getBoundingClientRect();
    const cells = [...document.querySelectorAll('#cull-grid .cell')].map((c) => c.getBoundingClientRect());
    return { natural: Math.max(img.naturalWidth, img.naturalHeight), stage: stage.height, strip: strip.height, below: strip.top >= stage.bottom - 1,
      rows: new Set(cells.map((r) => Math.round(r.top))).size, cells: cells.length, layout: cull.grid.layout, caption: document.querySelector('#loupe-caption').textContent }; })()`);
  check(loupe.layout === 'strip' && loupe.below && loupe.rows === 1 && loupe.cells > 3, `下面是一行缩略图条（${loupe.cells} 个格子）`);
  check(loupe.stage > loupe.strip && loupe.natural >= 1000, `上面是大图（高 ${Math.round(loupe.stage)} px，画面长边 ${loupe.natural}）`);
  check(loupe.caption.includes('DSCF4306.JPG'), `大图说明「${loupe.caption}」`);
  await waitFor(`[...document.querySelectorAll('#cull-grid .cell')].some((c) => c.classList.contains('loaded'))`, 20000, '缩略图条出图');
  await shot('loupe');
  const second = await js(`cull.grid.items[cull.grid.indexOf.get(${q(FUJI)}) + 1].path`);
  await key('ArrowRight');
  await waitFor(`document.querySelector('#loupe-stage').dataset.clear === ${q(second)}`, 30000, '大图跟着换');
  check(await js(`cull.grid.focus === ${q(second)}`), `← → 换大图（${second}）`);
  const last = await js(`cull.grid.items[cull.grid.items.length - 1].path`);
  await key('End');
  await waitFor(`cull.grid.focus === ${q(last)} && !!document.querySelector('#cull-grid .cell.focused')`, 5000, '滚到最后');
  check(await js(`cull.grid.view.scrollLeft > 0`), '缩略图条横向滚动到焦点');
  await key('Home');
  await waitFor(`cull.grid.view.scrollLeft === 0`, 5000, '回到开头');
  const strip = await js(`(() => { const r = cull.grid.view.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  await send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: strip.x, y: strip.y, deltaX: 0, deltaY: 600 });
  await waitFor(`cull.grid.view.scrollLeft > 200`, 5000, '滚轮横向滚动');
  check(true, '鼠标滚轮能横向滚动缩略图条');
  await ui.pick(FUJI);
  await waitFor(`document.querySelector('#loupe-stage').dataset.clear === ${q(FUJI)}`, 30000, '回到富士');
  await key(' ');
  await ui.waitClear(FUJI);
  await key('Escape');
  await ui.waitClosed();
  await waitFor(`document.querySelector('#loupe-stage').dataset.clear === ${q(FUJI)}`, 30000, '退出后大图还在');
  check(true, '大图视图里空格进全屏，退出后回到大图');

  // ---------- 标记显示在缩略图上；别的程序改了 .xmp 跟着更新 ----------
  await click('#cull-views .view-btn[data-view="grid"]');
  await ui.pick('104_FUJI/RATED.JPG');
  const badges = await js(`(() => { const c = document.querySelector('#cull-grid .cell[data-path="104_FUJI/RATED.JPG"]');
    return { rating: c.querySelector('.badge-rating').textContent, label: c.querySelector('.badge-label').dataset.color, shown: !c.querySelector('.badge-label').classList.contains('hidden') }; })()`);
  check(badges.rating === '★★★★' && badges.label === 'red' && badges.shown, '缩略图上有星级和红色标签');
  await shot('grid-badges');
  fs.writeFileSync(sidecar, xmp('xmp:Rating="2" xmp:Label="Approved"'));
  await waitFor(`cull.entries.get('104_FUJI/DSCF4308.RAF').rating === 2`, 10000, '.xmp 改动后更新');
  check(await js(`(() => { const x = cull.entries.get('104_FUJI/DSCF4308.RAF'); return !x.rejected && x.label_color === 'green' && x.camera === 'X-Pro3'; })()`),
    '别的程序改了 .xmp：星级和标签跟着更新，拍摄信息还在');
  fs.rmSync(sidecar);
  await waitFor(`cull.entries.get('104_FUJI/DSCF4308.RAF').rating === null && !cull.entries.get('104_FUJI/DSCF4308.RAF').label`, 10000, '删掉 .xmp');
  check(true, '删掉 .xmp 后标记消失');

  // ---------- 记住查看方式、排序、面板 ----------
  await click('#cull-views .view-btn[data-view="list"]');
  await ui.select('#cull-sort', 'name');
  await click('#cull-sort-dir');
  check(await js(`cull.sortDesc`), '改成按文件名降序');
  await click('#cull-filter-toggle');
  await click('#cull-facets input[data-category="type"][data-value="raw"]');
  await sleep(700);
  await send('Page.reload');
  await sleep(1200);
  await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 60000, '重新加载');
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening && cull.entries.size >= 63`, 60000, '恢复');
  await ui.settled();
  check(await js(`cull.view === 'list' && cull.grid.layout === 'list' && cull.sort === 'name' && cull.sortDesc && cull.infoPanel && cull.filterPanel`),
    '重新打开后恢复：详细信息、按文件名降序、信息和筛选面板开着');
  check(await js(`cull.grid.items.length === cull.entries.size && document.querySelector('#cull-filter-banner').classList.contains('hidden')`),
    '筛选条件不记到下次，打开时看得到全部文件');

  // ---------- 最小窗口 ----------
  await send('Emulation.setDeviceMetricsOverride', { width: 820, height: 620, deviceScaleFactor: 1, mobile: false });
  await sleep(600);
  for (const view of ['grid', 'list', 'loupe']) {
    await click(`#cull-views .view-btn[data-view="${view}"]`);
    await sleep(500);
    const fit = await js(`({ page: document.documentElement.scrollWidth <= innerWidth, list: cull.grid.view.clientWidth, height: cull.grid.view.clientHeight,
      tools: [...document.querySelectorAll('.cull-tools > *:not(.hidden):not(.flex)')].every((n) => { const r = n.getBoundingClientRect(); return r.right <= innerWidth + 1 && r.left >= 0; }) })`);
    check(fit.page && fit.tools && fit.list > 150 && fit.height > 40, `最小窗口 ${view}：两个面板都开着时工具栏不出界，列表宽 ${fit.list}、高 ${fit.height}`);
    await shot(`min-window-${view}`);
  }
  await send('Emulation.clearDeviceMetricsOverride');
});
