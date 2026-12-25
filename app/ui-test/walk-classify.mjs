// P4 界面走查：备份索引准备（进度、取消、继续）、备份对比结果、拷贝后与软件外删除后的
// 重新对比、分组改动后收起重试按钮，以及 2000 个文件的卡分类时界面不卡顿。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-classify
// 运行器让索引每列一个文件夹停一下（仅调试构建认），这样「准备中」能稳定观察到。
import fs from 'node:fs';
import path from 'node:path';
import { connect } from './cdp.mjs';

const [OUT, , ROOT] = process.argv.slice(2);
const CARD = process.env.CARDCOPY_WALK_GROUP_CARD;
const PERF_CARD = process.env.CARDCOPY_WALK_PERF_CARD;
if (!CARD || !PERF_CARD || !process.env.CARDCOPY_WALK_HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');
if (process.env.CARDCOPY_WALK_RELEASE === '1') throw new Error('walk-classify 需要调试构建（靠调试延时观察准备过程）');

// ---------- 存储根目录里已有的内容 ----------
const onCard = (rel) => path.join(CARD, ...rel.split('/'));
const put = (rel, data) => {
  const to = path.join(ROOT, ...rel.split('/'));
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.writeFileSync(to, data);
};
// 手动复制的备份（同名）。
for (const n of [1, 2]) put(`by hand/_DSC000${n}.JPG`, fs.readFileSync(onCard(`DCIM/111D7200/_DSC000${n}.JPG`)));
// 被别的软件改写过：拍摄信息不变，内容变了。
put('rewritten/DSCF0001.JPG', Buffer.concat([fs.readFileSync(onCard('DCIM/104_FUJI/DSCF0001.JPG')), Buffer.from('edited')]));
// 本地改过名的副本，新名字恰好是卡上另一张照片的名字（那一张其实没备份）。
put('old/DSCF0002.JPG', fs.readFileSync(onCard('DCIM/104_FUJI/DSCF0003.JPG')));
// 很多历史项目文件夹：让首次准备持续几秒。
for (let i = 1; i <= 40; i++) put(`history/project ${String(i).padStart(2, '0')}/notes.txt`, `project ${i}`);
// 性能卡一半的内容。
for (let i = 1; i <= 1000; i++) {
  const name = `DSCF${String(i).padStart(4, '0')}.JPG`;
  put(`perf copies/${name}`, fs.readFileSync(path.join(PERF_CARD, 'DCIM', '100PERF', name)));
}

const ui = await connect(OUT);
const { js, waitFor, click, typeInto, select, shot, text, visible, check, sleep } = ui;

const indexState = () => js(`document.querySelector('#index-bar').dataset.state || ''`);
const counts = () => js(`backup.dto && backup.dto.status === 'ready'
  ? Object.fromEntries(backup.dto.categories.map((c) => [c.code, c.files])) : null`);
/** 等到结果完整、算完了，并且各类数量符合。 */
const waitCounts = (want, what) => waitFor(`!!backup.dto && backup.dto.status === 'ready' && backup.dto.complete && !backup.dto.refreshing
  && Object.entries(${JSON.stringify(want)}).every(([k, v]) => backup.dto.categories.find((c) => c.code === k).files === v)`, 60000, what);
const waitReason = (code) => waitFor(`!!document.querySelector('#class-reasons li[data-code="${code}"]')
  && !document.querySelector('#class-incomplete').classList.contains('hidden')`, 30000, `不完整原因 ${code}`);
const row = (code) => `#class-list [data-category="${code}"]`;
async function expand(code) {
  await click(`${row(code)} summary`);
  await waitFor(`document.querySelectorAll('${row(code)} .class-files li').length > 0`, 10000, `展开 ${code}`);
}
const noOverflow = () => js(`(() => { const s = document.querySelector('.scroll'); return s.scrollWidth <= s.clientWidth + 1; })()`);

try {
  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');

  // ---------- 首次准备 ----------
  await waitFor(`document.querySelector('#index-bar').dataset.state === 'preparing'
    && /\\d+ 个文件/.test(document.querySelector('#index-text').textContent)`, 20000, '准备进度');
  check(await visible('#index-bar') && await visible('#index-cancel'), '状态栏显示首次准备进度和取消按钮');
  await shot('preparing');

  await ui.nextPick(CARD);
  await click('#btn-add-manual');
  await waitFor(`state.cards.length === 1 && state.cards[0].file_count != null`, 30000, '虚拟卡出现');
  await js(`chooseStructure('preserve_structure')`); // 下面按卡内目录结构核对位置
  await waitReason('class.incomplete.preparing');
  check((await text('#class-box')).includes('结果不完整') && await indexState() === 'preparing', '准备没做完时标明结果不完整');
  await typeInto('#project', 'Classify');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 15000, '准备中也能开始拷贝');
  check(true, '准备没做完时可以开始拷贝');
  await shot('incomplete-preparing', '#class-box');

  await click('#index-cancel');
  await waitFor(`document.querySelector('#index-bar').dataset.state === 'cancelled'`, 10000, '已取消');
  check(await visible('#index-resume') && !(await visible('#index-cancel')), '取消后显示继续按钮');
  await waitReason('class.incomplete.cancelled');
  check((await text('#index-text')).includes('备份索引未完成'), '说明准备被取消、对比不完整');
  await shot('prepare-cancelled', '#class-box');

  await click('#index-resume');
  await waitCounts({ backed_up: 0, suspect_unverified: 3, suspect_differs: 1, culled: 0, new: 17 }, '准备完成后的结果');
  await waitFor(`document.querySelector('#index-bar').classList.contains('hidden')`, 10000, '状态栏收起');
  check(!(await visible('#class-incomplete')), '准备完成后不再提示不完整');
  check((await counts()).new === 17, '同名不同拍摄的那张仍算新素材');
  const rows = await js(`[...document.querySelectorAll('#class-list [data-category]')].map((r) => r.querySelector('.class-name').textContent + ' | ' + r.querySelector('.class-count').textContent)`);
  check(rows.length === 5 && rows[1].startsWith('疑似已备份（内容未核实） | 3 个') && rows[4].startsWith('新素材 | 17 个'), `分类统计带数量和大小：${rows.join('；')}`);
  check((await text('#class-status')).includes(ROOT) && (await text('#class-status')).includes('21 个素材文件'), '说明和哪个根目录对比');
  await shot('summary', '#class-box');

  await expand('suspect_unverified');
  const folders = await js(`[...document.querySelectorAll('${row('suspect_unverified')} .class-folders li')].map((li) => li.textContent)`);
  check(folders.length === 2 && folders[0].includes('by hand') && folders[0].includes('2 个文件') && folders[1].endsWith('1 个文件') && folders[1].includes('old'), '列出匹配到的本地文件夹');
  const renamed = await js(`[...document.querySelectorAll('${row('suspect_unverified')} .class-files li')].map((li) => li.textContent).find((t) => t.includes('DSCF0003.JPG'))`);
  check(!!renamed && renamed.includes(path.join(ROOT, 'old', 'DSCF0002.JPG')) && renamed.includes('内容未核实'), '改过名的副本认得出，并给出本地路径和原因');
  await shot('suspect-files', row('suspect_unverified'));
  await expand('suspect_differs');
  check((await text(row('suspect_differs'))).includes('内容不同') && (await text(row('suspect_differs'))).includes('rewritten'), '内容不一致的单独说明原因');
  await shot('differs', row('suspect_differs'));
  check(await noOverflow(), '对比结果没有横向溢出');

  // ---------- 拷贝之后 ----------
  // 第二轮 P5：默认只拷新素材（这里是 17 个）；本走查要整张卡都拷。
  await waitFor(`/将拷贝 17 个文件/.test(document.querySelector('#scope-summary').textContent)`, 15000, '默认只拷新素材的数量');
  check((await text('#scope-left')).includes('疑似已备份 4 个'), '默认只拷新素材：疑似的列为本次不拷');
  await click('input[name=scope][value=all] + span');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 15000, '全部拷贝可以开始');
  await click('#btn-start');
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 120000, '拷贝结果');
  check((await text('#result-title')).includes('校验全部通过'), '整张卡拷贝并校验通过');
  await waitCounts({ backed_up: 21, new: 0 }, '拷贝后全部已备份');
  check(await js(`document.querySelector('${row('new')}').classList.contains('empty')`), '拷贝后自动重新对比：全部已备份');
  await expand('backed_up');
  const both = await js(`[...document.querySelectorAll('${row('backed_up')} .class-files li')].find((li) => li.textContent.includes('_DSC0001.JPG')).querySelectorAll('.class-match').length`);
  check(both === 2, '多份副本都列出来');
  await shot('backed-up', '#class-box');

  // 软件外删除本地文件。
  const project = fs.readdirSync(ROOT).find((n) => n.endsWith('- Classify'));
  fs.rmSync(path.join(ROOT, project, '111D7200', '_DSC0003.JPG'));
  await waitCounts({ backed_up: 20, new: 1 }, '删除后重新对比');
  check(true, '在软件外删掉本地文件后，对应素材变回新素材');

  // ---------- 分组改动后收起重试按钮 ----------
  await click('#btn-new');
  await click('input[name=copy-mode][value=multi] + span');
  await waitFor(`grouping.status === 'ready' && !!grouping.view`, 30000, '分组');
  await select('#tz-select', '+08:00');
  await waitFor(`grouping.view.timezone.setting === '+08:00' && document.querySelectorAll('#group-list .group-card').length === 2`, 15000, '按 +08:00 分组');
  await click('#loose-all');
  await select('#loose-target', `group:${await js('grouping.view.groups[0].id')}`);
  await click('#loose-apply');
  await js('grouping.queue.then(() => true)');
  for (const [n, name] of [[1, 'RetryOne'], [2, 'RetryTwo']]) {
    await typeInto(`#group-list .group-card:nth-child(${n}) .group-name`, name);
    await waitFor(`document.querySelector('#group-list .group-card:nth-child(${n}) .group-path').textContent.endsWith('- ${name}')`, 10000, name);
  }
  await waitFor(`!document.querySelector('#btn-start').disabled`, 10000, '可以开始分组拷贝');
  const victim = path.join(ROOT, '2026.11.27 - RetryOne', '104_FUJI', 'DSCF0001.RAF');
  await click('#btn-start');
  // 调试构建在校验开始前会停一下：文件转正后改坏它，模拟写盘出错。
  for (const end = Date.now() + 60000; !fs.existsSync(victim);) {
    if (Date.now() > end) throw new Error('等不到目标文件');
    await sleep(5);
  }
  const bytes_ = fs.readFileSync(victim);
  bytes_[10] ^= 0xff;
  fs.writeFileSync(victim, bytes_);
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 120000, '分组拷贝结果');
  check((await text('#result-title')).includes('校验未通过'), '分组拷贝里的校验失败被检出');
  await waitFor(`grouping.status === 'ready' && !!grouping.view && !document.querySelector('#btn-retry').classList.contains('hidden')`, 10000, '重试按钮');
  check(!(await visible('#retry-note')), '分组没改时可以直接重新拷贝');
  await typeInto('#group-list .group-card:nth-child(2) .group-name', 'Changed');
  await js('grouping.queue.then(() => true)');
  await waitFor(`document.querySelector('#btn-retry').classList.contains('hidden')`, 10000, '改分组后收起重试按钮');
  check(await visible('#retry-note') && (await text('#retry-note')).includes('开始拷贝'), '分组改动后重试按钮收起并说明要用开始拷贝');
  await shot('retry-hidden', '#result-box');
  await click('#btn-new');
  await click('input[name=copy-mode][value=single] + span');

  // ---------- 2000 个文件的卡：分类时界面不卡顿 ----------
  await waitFor(`!!backup.dto && backup.dto.status === 'ready' && !backup.dto.refreshing`, 60000, '之前的分类结束');
  await sleep(500);
  await js(`(() => { window.__frames = { max: 0, count: 0, last: null, on: true };
    const tick = (t) => { const f = window.__frames; if (!f.on) return;
      if (f.last !== null) f.max = Math.max(f.max, t - f.last);
      f.last = t; f.count++; requestAnimationFrame(tick); };
    requestAnimationFrame(tick); return true; })()`);
  const started = Date.now();
  await ui.nextPick(PERF_CARD);
  await click('#btn-add-manual');
  await waitFor(`state.cards.length === 2 && backup.cardKey === state.selectedKey && !!backup.dto && backup.dto.total_files === 2000
    && backup.dto.status === 'ready' && backup.dto.complete && !backup.dto.refreshing`, 60000, '2000 个文件分类完成');
  const seconds = (Date.now() - started) / 1000;
  await waitCounts({ suspect_unverified: 1000, new: 1000 }, '性能卡分类数量');
  // 之前展开过的分类按卡区分：换卡后重新收起。
  await expand('new');
  await click(`${row('new')} .class-body > button`);
  await waitFor(`document.querySelectorAll('${row('new')} .class-files li').length === 400`, 15000, '再显示一页');
  await sleep(500);
  const frames = await js(`(() => { window.__frames.on = false; return { max: window.__frames.max, count: window.__frames.count }; })()`);
  console.log(`帧记录：${frames.count} 帧，最长一帧 ${frames.max.toFixed(1)} ms；添加卡到分类结果 ${seconds.toFixed(1)} 秒`);
  check(frames.count > 30, `记录到连续的帧（${frames.count} 帧）`);
  check(frames.max <= 100, `分类 2000 个文件和展开列表时最长一帧 ${frames.max.toFixed(1)} ms（上限 100 ms）`);
  check((await text(`${row('new')} .class-body > button`)).includes('1000'), '长清单分页显示');
  await shot('perf-card', '#class-box');

  check(ui.pageErrors.length === 0, '界面没有脚本异常和控制台告警');
  console.log(`walk-classify 通过 ${ui.checkCount()} 项检查`);
  ui.close();
  process.exit(0);
} catch (e) {
  console.error(String(e.stack || e));
  for (const x of ui.pageErrors) console.error(x);
  try {
    console.error(await js('JSON.stringify({ dto: backup.dto && { status: backup.dto.status, complete: backup.dto.complete, categories: backup.dto.categories.map((c) => [c.code, c.files]), incomplete: backup.dto.incomplete.map((i) => i.code) }, index: backup.indexState })'));
    await shot('failure');
  } catch { /* 连接已断 */ }
  ui.close();
  process.exit(1);
}
