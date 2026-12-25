// P8 验收 5、6（R12.1–R12.4）：纯键盘全屏流程；点击看 100%、拖动、再点回到适应屏幕。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-fullscreen
import fs from 'node:fs';
import path from 'node:path';
import { ROOT, FIXTURES, linkTree, start, run } from './p8-common.mjs';

linkTree('realcard-small/DCIM', 'shoot');

// 合成 RAW（TIFF 结构，只写传感器尺寸，没有能用的内嵌预览或只有很小的预览），用来看界面上的
// 来源标注。另放在一个文件夹里。
const odd = path.join(ROOT, 'odd');
fs.mkdirSync(odd, { recursive: true });
const fuji = path.join(FIXTURES, 'realcard-small', 'DCIM', '104_FUJI');
function tiffRaw(preview) {
  const parts = [Buffer.from([0x49, 0x49, 42, 0, 0, 0, 0, 0])];
  let length = 8;
  const push = (b) => { const at = length; parts.push(b); length += b.length; if (length % 2) { parts.push(Buffer.alloc(1)); length++; } return at; };
  const ifd = (entries, next = 0) => {
    const b = Buffer.alloc(2 + entries.length * 12 + 4);
    b.writeUInt16LE(entries.length, 0);
    entries.forEach(([tag, kind, count, value], i) => {
      const at = 2 + i * 12;
      b.writeUInt16LE(tag, at); b.writeUInt16LE(kind, at + 2); b.writeUInt32LE(count, at + 4); b.writeUInt32LE(value, at + 8);
    });
    b.writeUInt32LE(next, b.length - 4);
    return push(b);
  };
  let next = 0;
  if (preview) {
    const at = push(preview);
    next = ifd([[0x0201, 4, 1, at], [0x0202, 4, 1, preview.length]]);
  }
  const sensor = ifd([[0x0100, 4, 1, 6240], [0x0101, 4, 1, 4160]]);
  const first = ifd([[0x0100, 4, 1, 160], [0x0101, 4, 1, 120], [0x014A, 4, 1, sensor]], next);
  const all = Buffer.concat(parts);
  all.writeUInt32LE(first, 4);
  return all;
}
/** 富士 JPG 开头 Exif 里内嵌的小缩略图（一张完整的小 JPEG）。 */
function smallJpeg(data) {
  for (let i = 4; i < 65536; i++) {
    if (data[i] === 0xff && data[i + 1] === 0xd8 && data[i + 2] === 0xff) {
      const end = data.indexOf(Buffer.from([0xff, 0xd9]), i + 4);
      if (end > 0) return data.subarray(i, end + 2);
    }
  }
  throw new Error('找不到内嵌缩略图');
}
const sample = fs.readFileSync(path.join(fuji, 'DSCF4307.JPG'));
fs.writeFileSync(path.join(odd, 'PAIRED.NEF'), tiffRaw(smallJpeg(sample)));
fs.writeFileSync(path.join(odd, 'PAIRED.JPG'), sample);
fs.writeFileSync(path.join(odd, 'SMALL.NEF'), tiffRaw(smallJpeg(sample)));

const ui = await start();
const { js, waitFor, check, shot, sleep, text, key } = ui;
const q = (s) => JSON.stringify(s);
const selection = () => js(`({ selected: [...cull.grid.selected].sort(), focus: cull.grid.focus, top: cull.grid.view.scrollTop })`);
const size = () => js(`({ w: innerWidth, h: innerHeight, sw: screen.width, sh: screen.height, dpr: devicePixelRatio })`);

await run(ui, async () => {
  await ui.openCull('shoot', 62);
  const list = await ui.paths();
  check(list.length === 62, '打开 62 个素材');
  const windowSize = await size();

  // ---------- 进入、翻页、退出 ----------
  const at = 30;
  await ui.pick(list[at]);
  const before = await selection();
  check(before.selected.join() === list[at] && before.focus === list[at], `选中 ${list[at]}`);
  await key(' ');
  await waitFor(`viewer.open && !document.querySelector('#viewer').classList.contains('hidden')`, 3000, '空格进入全屏');
  await ui.waitClear(list[at]);
  check(true, '空格进入全屏并显示清晰画面');
  await waitFor(`innerWidth === screen.width && innerHeight === screen.height`, 5000, '窗口铺满屏幕');
  check(true, '窗口铺满整个屏幕');
  const fit = await js(`(() => { const i = document.querySelector('#viewer-stage img'); return { w: i.naturalWidth, h: i.naturalHeight, edge: screenEdge() }; })()`);
  check(Math.max(fit.w, fit.h) === Math.min(fit.edge, Math.max(fit.w, fit.h)) && Math.max(fit.w, fit.h) >= Math.min(fit.edge, 4416),
    `适应屏幕的画面长边 ${Math.max(fit.w, fit.h)} 像素（屏幕长边 ${fit.edge}）`);
  await shot('fit');

  const seen = [];
  for (const [name, step] of [['ArrowRight', 1], ['ArrowRight', 1], ['ArrowRight', 1], ['ArrowLeft', -1], ['ArrowRight', 1], ['ArrowLeft', -1], ['ArrowLeft', -1]]) {
    const from = seen.length ? seen[seen.length - 1] : at;
    await key(name);
    seen.push(from + step);
    await ui.waitClear(list[from + step]);
  }
  check(true, `← → 翻页顺序与列表一致（经过第 ${seen.map((i) => i + 1).join('、')} 个）`);
  const position = await text('#viewer-position');
  check(position === `${seen[seen.length - 1] + 1} / 62`, `位置显示 ${position}`);
  await key('Escape');
  await ui.waitClosed();
  const after = await selection();
  check(after.selected.join() === before.selected.join() && after.focus === before.focus, 'Esc 退出后选中项和焦点与进入前一致');
  check(after.top === before.top, `列表滚动位置没变（${before.top} → ${after.top}）`);
  await waitFor(`innerWidth === ${windowSize.w} && innerHeight === ${windowSize.h}`, 5000, '窗口恢复原大小');
  check(true, '窗口恢复原来的大小');

  await key(' ');
  await ui.waitClear(list[at]);
  await key(' ');
  await ui.waitClosed();
  check((await selection()).selected.join() === list[at], '空格进入、空格退出同样有效');

  const other = list[at + 2];
  const centre = await ui.cellCenter(other);
  await ui.doubleClickAt(centre.x, centre.y);
  await ui.waitClear(other);
  check(true, `双击进入全屏（${other}）`);
  await key('Escape');
  await ui.waitClosed();

  // 多选进出不丢。
  await ui.pick(list[3]);
  await ui.pick(list[6], 2);
  const multi = await selection();
  await key(' ');
  await waitFor(`viewer.open`, 3000, '进入');
  await key('ArrowRight');
  await key('Escape');
  await ui.waitClosed();
  check((await selection()).selected.join() === multi.selected.join() && multi.selected.length === 2, '多选两个时进出全屏，选择不变');

  // 两端停住，不绕回。
  await ui.pick(list[0]);
  await key(' ');
  await ui.waitClear(list[0]);
  await key('ArrowLeft');
  check((await ui.viewerState()).index === 0, '第一张按 ← 停在第一张');
  await key('Escape');
  await ui.waitClosed();

  // 焦点在下拉框里时快捷键不响应。
  await js(`(() => { document.querySelector('#cull-sort').focus(); return true; })()`);
  await key(' ');
  await sleep(200);
  check(!(await ui.viewerState()).open, '焦点在输入控件里时空格不进全屏');
  await key('Escape');

  // ---------- 翻页跟随当前的排序和筛选 ----------
  await ui.select('#cull-sort', 'name');
  await ui.click('#cull-sort-dir');
  await ui.click('#cull-filter-toggle');
  await ui.click('#cull-facets input[data-category="type"][data-value="jpeg"]');
  const filtered = await ui.paths();
  check(filtered.length === 40 && filtered.every((p) => /\.jpg$/i.test(p)), `按文件名降序、只看 JPEG：${filtered.length} 个`);
  await ui.pick(filtered[1]);
  await key(' ');
  await ui.waitClear(filtered[1]);
  check((await text('#viewer-position')) === '2 / 40', '全屏里的总数是筛选后的数量');
  for (let i = 2; i <= 5; i++) {
    await key('ArrowRight');
    await ui.waitClear(filtered[i]);
  }
  check(true, '全屏翻页顺序等于筛选、排序后的列表');
  await key('Escape');
  await ui.waitClosed();
  await ui.click('#cull-filter-clear');
  await ui.click('#cull-filter-toggle');
  await ui.click('#cull-sort-dir');
  await ui.select('#cull-sort', 'capture');
  check((await ui.paths()).join() === list.join(), '恢复默认排序');

  // ---------- 100% ----------
  async function zoomCheck(file, natural, note) {
    await ui.pick(file);
    await key(' ');
    await ui.waitClear(file);
    const stage = await js(`(() => ({ x: innerWidth, y: innerHeight }))()`);
    await ui.clickAt(stage.x * 0.5, stage.y * 0.5);
    await waitFor(`viewer.zoomed && !!document.querySelector('#viewer-stage img.actual')?.naturalWidth`, 60000, `100% ${file}`);
    await sleep(150);
    const m = await js(`(() => { const i = document.querySelector('#viewer-stage img.actual'), r = i.getBoundingClientRect(), s = document.querySelector('#viewer-stage');
      return { nw: i.naturalWidth, nh: i.naturalHeight, w: r.width, h: r.height, dpr: devicePixelRatio, left: s.scrollLeft, top: s.scrollTop,
        source: s.dataset.source, note: document.querySelector('#viewer-note').classList.contains('hidden') ? '' : document.querySelector('#viewer-note').textContent }; })()`);
    check(m.nw === natural[0] && m.nh === natural[1], `${file}：100% 图是 ${m.nw}×${m.nh}（来源 ${m.source}）`);
    check(Math.abs(m.w * m.dpr - m.nw) < 1.5 && Math.abs(m.h * m.dpr - m.nh) < 1.5,
      `显示尺寸等于自然尺寸：${(m.w * m.dpr).toFixed(0)}×${(m.h * m.dpr).toFixed(0)} 屏幕像素（缩放 ${m.dpr}）`);
    check(note === null ? m.note === '' : m.note === note, note === null ? '没有来源提示' : `画面上标注「${m.note}」`);
    return m;
  }

  const jpg = list.find((p) => p.endsWith('DSCF4307.JPG'));
  const zoomed = await zoomCheck(jpg, [6240, 4160], null);
  check(zoomed.left > 0 && zoomed.top > 0, `点在中间：放大后停在中间（偏移 ${zoomed.left.toFixed(0)}, ${zoomed.top.toFixed(0)}）`);
  await shot('actual-jpeg');
  const view = await js(`(() => ({ x: innerWidth, y: innerHeight }))()`);
  await ui.drag(view.x * 0.5, view.y * 0.5, -240, -160);
  const dragged = await js(`(() => { const s = document.querySelector('#viewer-stage'); return { left: s.scrollLeft, top: s.scrollTop, zoomed: viewer.zoomed }; })()`);
  check(dragged.zoomed && Math.abs(dragged.left - zoomed.left - 240) < 3 && Math.abs(dragged.top - zoomed.top - 160) < 3,
    `拖动后滚动偏移跟着变（${zoomed.left.toFixed(0)},${zoomed.top.toFixed(0)} → ${dragged.left.toFixed(0)},${dragged.top.toFixed(0)}），仍是 100%`);
  await ui.clickAt(view.x * 0.5, view.y * 0.5);
  await waitFor(`!viewer.zoomed && !!document.querySelector('#viewer-stage img.fit')`, 5000, '回到适应屏幕');
  const back = await js(`(() => { const r = document.querySelector('#viewer-stage img.fit').getBoundingClientRect(); return { w: r.width, h: r.height, vw: innerWidth, vh: innerHeight }; })()`);
  check(back.w <= back.vw + 1 && back.h <= back.vh + 1, '再点一次回到适应屏幕');
  // 翻页时从 100% 回到适应屏幕。
  await ui.clickAt(view.x * 0.5, view.y * 0.5);
  await waitFor(`viewer.zoomed`, 30000, '再放大');
  await key('ArrowRight');
  await waitFor(`!viewer.zoomed`, 3000, '翻页后适应屏幕');
  check(true, '100% 时按 → 翻到下一张，回到适应屏幕');
  await key('Escape');
  await ui.waitClosed();

  const raf = list.find((p) => p.endsWith('DSCF4307.RAF'));
  await zoomCheck(raf, [4416, 2944], null);
  await shot('actual-raf');
  await key('Escape');
  await ui.waitClosed();

  // ---------- 来源标注 ----------
  await ui.chooseFolder('odd', 3);

  // 全屏时别处出错要马上看得到（提示条被画面盖住了）。
  await ui.pick('PAIRED.JPG');
  await key(' ');
  await ui.waitClear('PAIRED.JPG');
  await js(`notify('walk-error-probe', 'error')`);
  check(await ui.visible('#viewer-note') && (await text('#viewer-note')) === 'walk-error-probe', '全屏时的错误提示显示在画面上');
  await key('Escape');
  await ui.waitClosed();
  await js(`document.querySelector('#notice').classList.add('hidden')`);

  // 全屏中正在看的文件在磁盘上没了：停到原位置上的下一张（这个文件是走查自己写的副本）。
  fs.writeFileSync(path.join(odd, 'TEMP.JPG'), sample);
  await waitFor(`cull.grid.items.length === 4 && !cull.reorderTimer && cull.entries.get('TEMP.JPG')?.info_ready`, 10000, '新增文件');
  await ui.settled();
  const four = await ui.paths();
  const gone = four.indexOf('TEMP.JPG');
  await ui.pick('TEMP.JPG');
  await key(' ');
  await ui.waitClear('TEMP.JPG');
  fs.rmSync(path.join(odd, 'TEMP.JPG'));
  await waitFor(`viewer.open && viewer.path !== 'TEMP.JPG' && cull.grid.items.length === 3`, 10000, '文件删掉后换一张');
  const now = await ui.viewerState();
  const left = four.filter((p) => p !== 'TEMP.JPG');
  check(now.path === left[Math.min(gone, left.length - 1)], `全屏中的文件被删掉：停到原位置上的 ${now.path}`);
  await key('Escape');
  await ui.waitClosed();

  const paired = await js(`T('viewer.note.paired_jpeg', { name: 'PAIRED.JPG' })`);
  await zoomCheck('PAIRED.NEF', [6240, 4160], paired);
  await shot('paired-jpeg');
  await key('Escape');
  await ui.waitClosed();
  const limited = await js(`T('viewer.note.limited')`);
  await ui.pick('SMALL.NEF');
  await key(' ');
  await waitFor(`viewer.open && viewer.path === 'SMALL.NEF' && !!document.querySelector('#viewer-stage img')?.naturalWidth`, 30000, '小预览 RAW');
  await ui.clickAt(view.x * 0.5, view.y * 0.5);
  await waitFor(`viewer.zoomed`, 60000, '小预览 100%');
  const small = await js(`({ source: document.querySelector('#viewer-stage').dataset.source, note: document.querySelector('#viewer-note').textContent })`);
  check(small.source === 'limited' && small.note === limited, `没有更大的来源时标注「${small.note}」`);
  await shot('limited');
  await key('Escape');
  await ui.waitClosed();
});
