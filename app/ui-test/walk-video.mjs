// P8 验收 8（R12.5）：视频全屏播放。用 realcard-small 里的富士 MOV（硬链接，只读）和两个
// 放不了的文件。不点「用系统播放器打开」（那会启动系统里的播放器）。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-video
import fs from 'node:fs';
import path from 'node:path';
import { randomFillSync } from 'node:crypto';
import { ROOT, linkTree, start, run } from './p8-common.mjs';

linkTree('realcard-small/DCIM/104_FUJI', 'clips', (rel) => /\.MOV$/i.test(rel) || rel === 'DSCF4307.JPG');
// 放不了的：内容是乱码的「视频」。
const junk = Buffer.alloc(300000);
randomFillSync(junk);
fs.writeFileSync(path.join(ROOT, 'clips', 'ZZ_broken.mov'), junk);

const ui = await start();
const { js, waitFor, click, check, shot, sleep, text, key } = ui;
const video = () => js(`(() => { const v = document.querySelector('#viewer-video'); return { ready: v.readyState, time: v.currentTime, paused: v.paused,
  width: v.videoWidth, height: v.videoHeight, muted: v.muted, src: v.getAttribute('src') || '', hidden: v.classList.contains('hidden') }; })()`);
const centre = () => js(`({ x: innerWidth / 2, y: innerHeight / 2 })`);

async function playing(file) {
  await waitFor(`viewer.open && viewer.path === ${JSON.stringify(file)} && document.querySelector('#viewer-video').readyState >= 2`, 30000, `加载 ${file}`);
  const first = await video();
  await waitFor(`document.querySelector('#viewer-video').currentTime > ${first.time} + 0.3`, 10000, `${file} 在播放`);
  const second = await video();
  check(second.ready >= 2 && second.time > first.time && !second.paused && second.width > 0,
    `${file}：进入即自动播放（readyState ${second.ready}，currentTime ${first.time.toFixed(2)} → ${second.time.toFixed(2)}，画面 ${second.width}×${second.height}${second.muted ? '，静音' : '，有声'}）`);
  return second;
}

await run(ui, async () => {
  await ui.openCull('clips', 4);
  const list = await ui.paths();
  const movies = list.filter((p) => /DSCF4(347|611)\.MOV$/.test(p));
  check(movies.length === 2, `两个真实 MOV：${movies.join('、')}`);
  check(await js(`document.querySelector('#cull-grid .cell[data-path="${movies[0]}"] .badge-video').textContent.includes('▶')`), '网格里视频有明显标记');

  await ui.pick(movies[0]);
  await key(' ');
  await playing(movies[0]);
  await shot('playing');
  const hint = await text('#viewer-hint');
  check(hint === await js(`T('viewer.hint_video')`), '提示语说明视频的操作');

  // 点击暂停，currentTime 不再走。
  const at = await centre();
  await ui.clickAt(at.x, at.y);
  await waitFor(`document.querySelector('#viewer-video').paused`, 5000, '暂停');
  const a = await video();
  await sleep(1200);
  const b = await video();
  check(b.paused && b.time === a.time, `点击画面暂停，1.2 秒后 currentTime 不变（${a.time.toFixed(3)}）`);
  await ui.clickAt(at.x, at.y);
  await waitFor(`!document.querySelector('#viewer-video').paused && document.querySelector('#viewer-video').currentTime > ${b.time} + 0.3`, 10000, '继续');
  check(true, '再点一次继续播放');

  await key(' ');
  await ui.waitClosed();
  const closed = await video();
  check(closed.hidden && !closed.src && closed.paused, '空格退出，视频停止并放开文件');
  check(await js(`cull.grid.focus === ${JSON.stringify(movies[0])}`), '回到原来的位置');

  // 资源协议只开放过放过的这一个文件：同一文件夹里的另一个视频还访问不到。
  const forbidden = await js(`(async () => {
    const src = await api.videoSource(cull.entries.get(${JSON.stringify(movies[0])}).id);
    const other = src.replace('DSCF4347', 'DSCF4611');
    const probe = (p) => new Promise((resolve) => { const v = document.createElement('video'); v.preload = 'metadata';
      v.onloadedmetadata = () => resolve('loaded'); v.onerror = () => resolve('error'); setTimeout(() => resolve('timeout'), 8000); v.src = api.videoUrl(p); });
    return { same: await probe(src), other: await probe(other) };
  })()`);
  check(forbidden.same === 'loaded' && forbidden.other === 'error', `只对要放的那个文件开放资源协议（放过的 ${forbidden.same}，没放过的 ${forbidden.other}）`);
  // 上一步故意制造的加载失败不算页面错误。
  ui.pageErrors.length = 0;
  const refused = await js(`api.videoSource(cull.entries.get('DSCF4307.JPG').id).then(() => 'allowed', (e) => String(e))`);
  check(refused !== 'allowed', `照片不能当视频要路径（${refused}）`);

  await ui.pick(movies[1]);
  await key(' ');
  await playing(movies[1]);
  await key('Escape');
  await ui.waitClosed();
  check(!(await video()).src, 'Esc 退出同样有效');

  // 翻页进出视频。
  const from = list.indexOf(movies[0]);
  await ui.pick(movies[0]);
  await key(' ');
  await playing(movies[0]);
  await key('ArrowRight');
  await waitFor(`viewer.index === ${from + 1}`, 3000, '翻到下一张');
  const next = list[from + 1];
  if (next.endsWith('.MOV')) await playing(next);
  else check(!(await video()).src, `翻到 ${next}，视频已停`);
  await key('Escape');
  await ui.waitClosed();

  // 放不了的文件：显示原因和「用系统播放器打开」。
  await ui.pick('ZZ_broken.mov');
  await key(' ');
  await waitFor(`viewer.open && !document.querySelector('#viewer-message').classList.contains('hidden')`, 30000, '放不了的原因');
  const message = await text('#viewer-message-text');
  check(message.startsWith(await js(`T('viewer.video_failed', { reason: '' })`)) && message.length > 8, `不可播放的文件显示原因：「${message}」`);
  check(await ui.visible('#viewer-open-external'), '有「用系统播放器打开」按钮');
  check((await video()).hidden, '不留一个黑的播放器');
  await shot('unplayable');
  ui.pageErrors.length = 0;
  await key(' ');
  await ui.waitClosed();
});
