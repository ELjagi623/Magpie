// P7 界面走查：栏目切换不打断任务（R8.2），选片时插卡只提示不跳转（R8.3）。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-sections
// 只用脚本生成的虚拟卡和 .pipeline\testdata\ 下的文件夹。制造拷贝错误的办法：拷贝进行中
// 把虚拟卡上还没拷到的一个文件删掉。
import fs from 'node:fs';
import path from 'node:path';
import { connect } from './cdp.mjs';

const [OUT, CARD, ROOT, CARD2] = process.argv.slice(2);
if (!CARD || !ROOT || !CARD2 || !process.env.CARDCOPY_WALK_HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');

const ui = await connect(OUT);
const { js, waitFor, click, typeInto, shot, text, visible, check, sleep } = ui;
const q = (s) => JSON.stringify(s);
const section = () => js(`({ section: cull.section,
  copy: !document.querySelector('#view-copy').classList.contains('hidden'),
  cullView: !document.querySelector('#view-cull').classList.contains('hidden') })`);

try {
  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  await ui.nextPick(CARD);
  await click('#btn-add-manual');
  await waitFor(`state.cards.length === 1 && state.cards[0].file_count != null`, 20000, '虚拟卡统计完成');

  await click('#nav-cull');
  let s = await section();
  check(s.section === 'cull' && s.cullView && !s.copy, '最左侧可以切到选片');
  check((await text('#task-title')) === await js(`T('task.idle')`), '选片里常驻任务进度条（空闲时说明没有任务）');
  await click('#nav-copy');
  s = await section();
  check(s.section === 'copy' && s.copy && !s.cullView, '可以切回拷卡');

  // ---------- 拷贝进行中切到选片 ----------
  await typeInto('#project', 'Sections');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 20000, '可以开始');
  await click('#btn-start');
  await waitFor(`state.running`, 10000, '开始拷贝');
  await click('#nav-cull');
  check((await section()).section === 'cull', '拷贝进行中可以切到选片');
  await waitFor(`taskbar.status === 'running'`, 10000, '任务条显示进行中');

  // 拷到后面才会用到的一个文件：现在从卡上删掉，轮到它时拷贝出错。
  const victim = path.join(CARD, 'PRIVATE', 'M4ROOT', 'MEDIAPRO.XML');
  check(fs.existsSync(victim), '卡上有排在后面的文件');
  fs.rmSync(victim);

  // ---------- 选片时插卡 ----------
  await js(`api.addManualCard(${q(CARD2)}).then(() => true)`);
  const arrived = path.basename(CARD2);
  await waitFor(`!document.querySelector('#notice').classList.contains('hidden')
    && document.querySelector('#notice-text').textContent.includes(${q(arrived)})`, 15000, '插卡提示');
  check(await js(`!!document.querySelector('#cull-notice-slot #notice')`), '提示出现在选片栏目里');
  s = await section();
  check(s.section === 'cull' && s.cullView && !s.copy, '插卡后仍在选片，没有跳走');
  await shot('card-inserted-while-culling');

  // ---------- 进度持续更新 ----------
  const samples = [];
  const end = Date.now() + 60000;
  while (Date.now() < end) {
    const now = await js(`({ status: taskbar.status, percent: taskbar.percent, detail: document.querySelector('#task-detail').textContent,
      shown: document.querySelector('#task-percent').textContent })`);
    if (now.status !== 'running') break;
    if (now.shown) samples.push(`${now.shown} ${now.detail}`);
    if (samples.length === 3) await shot('progress-in-cull');
    await sleep(120);
  }
  const distinct = [...new Set(samples)];
  check(distinct.length >= 4, `选片里的进度条持续更新（看到 ${distinct.length} 个不同的进度，如 ${distinct.slice(0, 3).join(' | ')}）`);

  // ---------- 出错立即能看到 ----------
  await waitFor(`taskbar.status === 'error'`, 60000, '任务条显示出错');
  check(await visible('#task-error-badge'), '任务条上有错误徽标');
  check(await visible('#nav-copy-badge'), '「拷卡」栏目按钮上有错误徽标');
  check(await js(`document.querySelector('#notice').classList.contains('error-notice')
    && !document.querySelector('#notice').classList.contains('hidden')
    && !!document.querySelector('#cull-notice-slot #notice')`), '选片里弹出了出错提示');
  const toast = await text('#notice-text');
  check(toast.length > 5, `提示内容：${toast}`);
  check((await section()).section === 'cull', '出错也不强行跳走');
  await shot('error-in-cull');

  // ---------- 结果仍能查看 ----------
  await click('#task-view');
  s = await section();
  check(s.section === 'copy', '「到拷卡查看」切回拷卡');
  check(await visible('#result-box'), '拷贝结果还在');
  const failures = await text('#result-failures');
  check(failures.includes('MEDIAPRO.XML') || (await text('#result-folders')).includes('MEDIAPRO.XML'), '结果里列出了出错的文件');
  check(!(await visible('#nav-copy-badge')), '看过拷卡栏目后徽标消掉');
  check(await js(`document.querySelector('#copy-notice-slot').nextElementSibling.classList.contains('notice-wrap')`), '提示条回到拷卡栏目');
  await shot('result-after-switching-back');
  await click('#nav-cull');
  check(await visible('#task-error-badge') && !(await visible('#nav-copy-badge')), '任务条保留上次出错的状态');
  await click('#nav-copy');
  check(await visible('#result-box'), '来回切换后结果仍在');

  await sleep(300);
  check(ui.pageErrors.length === 0, `页面没有异常和控制台错误${ui.pageErrors.length ? `：${ui.pageErrors.join('；')}` : ''}`);
  console.log(`共 ${ui.checkCount()} 项检查通过`);
} catch (e) {
  console.error(e.message);
  console.error(ui.pageErrors.join('\n'));
  await shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  ui.close();
}
