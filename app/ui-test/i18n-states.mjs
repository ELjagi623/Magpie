// walk-i18n 与 layout-check 共用：用真实的鼠标、键盘事件把界面依次带到各个主要状态，
// 每到一个状态调用一次 at(名称, { transient })，由调用方收集文字或检查布局。
//
// 安全约定（与其它走查一致）：
// - 只在本次运行的存储根目录（.pipeline\testdata\walk-work\…\root）里新建文件；选片素材是
//   从本次生成的分组虚拟卡**复制**来的独立文件（不是硬链接），失焦素材由 `cardcopy dev focus-samples` 生成。
// - 清卡只打开确认框看文字，绝不点「确认清除」；删除只打开确认框看文字后取消，**不执行删除**；
//   同步标记只看预览后取消。打标只改本次复制来的文件。
// - 可以在同一次运行里再跑一遍（layout-check 换另一种语言再走一遍）：pass 用来给项目名、预设名加后缀。
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
export const FOCUS_PREFIX = 'cardcopy-test-';

/** 走查用到的目录（run-walk.ps1 传来的参数和环境变量）。 */
export function walkPaths() {
  const [OUT, CARD, ROOT, CARD2] = process.argv.slice(2);
  const GROUP = process.env.CARDCOPY_WALK_GROUP_CARD;
  const HOME = process.env.CARDCOPY_WALK_HOME;
  if (!ROOT || !CARD || !GROUP || !HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');
  return { OUT, CARD, ROOT, CARD2, GROUP, HOME, SHOOT: path.join(ROOT, 'shoot'), FOCUS: path.join(ROOT, 'focus') };
}

/** 选片素材：分组虚拟卡里的 JPG / RAF 的独立复制件（配对、DNG 确认、视频各有一个），和合成的失焦样张。 */
export function prepareCullFolders(p) {
  if (!fs.existsSync(p.SHOOT)) {
    fs.mkdirSync(p.SHOOT, { recursive: true });
    const from = (rel) => path.join(p.GROUP, ...rel.split('/'));
    for (const n of [1, 2, 3, 4]) {
      fs.copyFileSync(from(`DCIM/104_FUJI/DSCF000${n}.JPG`), path.join(p.SHOOT, `DSCF000${n}.JPG`));
      fs.copyFileSync(from(`DCIM/104_FUJI/DSCF000${n}.RAF`), path.join(p.SHOOT, `DSCF000${n}.RAF`));
    }
    fs.copyFileSync(from('DCIM/111D7200/_DSC0001.JPG'), path.join(p.SHOOT, '_DSC0001.JPG'));
    fs.copyFileSync(from('DCIM/104_FUJI/DSCF0001.RAF'), path.join(p.SHOOT, 'N0001.DNG'));
    const movie = fs.readdirSync(path.join(p.GROUP, 'DCIM', '104_FUJI')).find((n) => /\.MOV$/i.test(n));
    if (movie) fs.copyFileSync(from(`DCIM/104_FUJI/${movie}`), path.join(p.SHOOT, movie));
  }
  if (!fs.existsSync(p.FOCUS)) {
    const cli = path.join(REPO, 'target', process.env.CARDCOPY_WALK_RELEASE === '1' ? 'release' : 'debug', 'cardcopy.exe');
    execFileSync(cli, ['--home', p.HOME, 'dev', 'focus-samples', p.FOCUS, '--prefix', FOCUS_PREFIX], { stdio: 'ignore' });
  }
  return fs.readdirSync(p.FOCUS).length;
}

const VK = { Digit2: 50, Digit3: 51, Space: 32, Escape: 27, Delete: 46 };

/**
 * 看门狗：页面卡死或调试连接没有回复时，node 会因为「没有待办的事」直接退出（退出码 13，看不出卡在哪）。
 * 这里每 5 秒看一次，超过 limit 毫秒没有进展就打印最后一步并以失败退出。
 */
export const progress = { at: Date.now(), what: '开始' };
export function watchdog(limit = 180000) {
  return setInterval(() => {
    if (Date.now() - progress.at > limit) {
      console.error(`走查卡住了：${Math.round((Date.now() - progress.at) / 1000)} 秒没有进展，最后一步：${progress.what}`);
      process.exit(1);
    }
  }, 5000);
}

/**
 * 依次走过各个状态。ui 来自 cdp.mjs 的 connect()；at(name, { transient }) 由调用方提供。
 * pass > 0 时是同一次运行里的再一遍（首次运行对话框已经过去了，项目名等加后缀）。
 */
export async function driveStates(ui, p, { pass = 0, at, log = console.log }) {
  const { js, waitFor, click, typeInto, select, send, sleep } = ui;
  const q = (s) => JSON.stringify(s);
  const sfx = pass ? `-${pass + 1}` : '';
  const press = async (code, key, modifiers = 0) => {
    const info = { code, key, windowsVirtualKeyCode: VK[code], modifiers };
    await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...info });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...info });
    await sleep(80);
  };
  const shown = (sel) => `!!document.querySelector(${q(sel)}) && !document.querySelector(${q(sel)}).classList.contains('hidden')`;
  const hidden = (sel) => `document.querySelector(${q(sel)}).classList.contains('hidden')`;
  const clickSeg = (name, value) => click(`input[name=${name}][value=${value}] + span`);
  const step = (what) => { progress.at = Date.now(); progress.what = what; log(`— ${what}`); };
  const at0 = at;
  at = async (name, opts) => { progress.at = Date.now(); progress.what = `状态 ${name}`; await at0(name, opts); progress.at = Date.now(); progress.what = `状态 ${name} 之后`; };
  /** 点取消关掉对话框。对话框内容可能刚好在重排（按钮挪了位置），没关上就再点一次。 */
  async function dismiss(button, modal) {
    for (let i = 0; ; i++) {
      await sleep(200);
      await click(button);
      try {
        await waitFor(hidden(modal), 2000, `${modal} 关闭`);
        return;
      } catch (e) {
        if (i >= 3) throw e;
      }
    }
  }

  // ---------- 首次运行 ----------
  if (await js(shown('#first-run'))) {
    await at('first-run');
    await ui.nextPick(p.ROOT);
    await click('#btn-first-root');
    await waitFor(hidden('#first-run'), 5000, '首次运行对话框关闭');
  } else {
    // 再走一遍时首次运行早已过去：把对话框临时摆出来看它在这种语言下的样子（文字是静态的 data-i18n）。
    await js(`document.querySelector('#first-run').classList.remove('hidden')`);
    await at('first-run');
    await js(`document.querySelector('#first-run').classList.add('hidden')`);
  }
  await click('#nav-copy');
  await sleep(300);
  await at('copy-start');

  // ---------- 设置与预设管理 ----------
  step('设置页');
  await click('#btn-settings');
  await waitFor(shown('#settings') + ` && document.querySelectorAll('#set-rules tr').length > 0`, 5000, '设置页打开');
  await sleep(300);
  await at('settings');
  const presetDir = path.join(p.ROOT, `presetA${sfx}`);
  fs.mkdirSync(presetDir, { recursive: true });
  const presetName = `Studio A${sfx}`;
  await ui.nextPick(presetDir);
  await typeInto('#set-preset-name', presetName);
  await click('#set-preset-add');
  await waitFor(`storageUi.dto.presets.some((x) => x.name === ${q(presetName)})`, 8000, '添加预设');
  // 重名：报错，不添加。
  await ui.nextPick(presetDir);
  await typeInto('#set-preset-name', presetName);
  await click('#set-preset-add');
  await waitFor(`document.querySelector('#set-preset-error').textContent !== ''`, 5000, '重名报错');
  await js(`document.querySelector('#set-presets').scrollIntoView({ block: 'center' })`);
  await at('settings-preset-error');
  // 删除前的确认说明（只点一次，不删）。
  const presetId = await js(`storageUi.dto.presets.find((x) => x.name === ${q(presetName)}).id`);
  await click(`#set-presets [data-preset="${presetId}"] .preset-delete`);
  await waitFor(`!!document.querySelector('#set-presets [data-preset="${presetId}"] .preset-warning')
    && document.querySelector('#set-presets [data-preset="${presetId}"] .preset-warning').textContent !== ''`, 5000, '删除预设前的说明');
  await at('settings-preset-delete');
  // 识别规则路径不合法：不保存，显示原因。
  await click('#set-rule-add');
  await typeInto('#set-rules tr:last-child td:nth-child(2) input', 'Test camera');
  await typeInto('#set-rules tr:last-child td:nth-child(3) input', '../BAD');
  await click('#set-save');
  await waitFor(`document.querySelector('#set-error').textContent.length > 0`, 5000, '规则不合法的提示');
  await js(`document.querySelector('#set-error').scrollIntoView({ block: 'center' })`);
  await at('settings-invalid-rule');
  await dismiss('#set-cancel', '#settings');

  // 存储位置下拉（有一个预设）。
  await click('#btn-root-menu');
  await waitFor(shown('#root-menu') + ` && document.querySelectorAll('#root-menu-list .root-menu-item').length > 0`, 5000, '存储位置下拉');
  await sleep(200);
  await at('root-menu');
  await js(`setRootMenu(false)`);

  // ---------- 拷卡：系统盘上的文件夹来源 ----------
  async function useCard(root, what) {
    const key = await js(`(state.cards.find((c) => c.root === ${q(root)}) || {}).key || null`);
    if (key) await js(`selectCard(${q(key)})`);
    else {
      await ui.nextPick(root);
      await click('#btn-add-manual');
    }
    await waitFor(`selectedCard() && selectedCard().root === ${q(root)} && selectedCard().file_count != null && !state.scan.loading
      && !!state.scan.preview && backup.dto && backup.dto.status === 'ready' && backup.cardKey === state.selectedKey
      && grouping.status !== 'running'`, 60000, `${what}：卡统计、扫描预览和备份对比`);
    await sleep(500);
  }
  step('插卡（系统盘文件夹）');
  await useCard(p.CARD, '系统盘虚拟卡');
  if (await js(`!document.querySelector('input[name=copy-mode][value=single]').checked`)) await clickSeg('copy-mode', 'single');
  await js(`document.querySelector('#scan-excluded').open = true`);
  await at('card-scan');

  // 典型错误：项目名只有不允许的字符。
  await typeInto('#project', '***');
  await waitFor(`document.querySelector('#preview').classList.contains('bad') || document.querySelector('#start-hint').textContent !== ''`, 5000, '非法项目名');
  await sleep(400);
  await at('project-invalid');
  // 含中文的项目名（用户数据）：字体回退检查用。
  await typeInto('#project', '校园运动会 Han');
  await sleep(500);
  await at('project-han', { hanProject: true });

  const project = `I18nWalk${sfx}`;
  await typeInto('#project', project);
  await sleep(400);
  // 这张卡在前一遍里拷过：只拷新素材时没东西可拷，换成全部拷贝。
  await waitFor(`!backup.dto.refreshing`, 30000, '备份对比稳定');
  if (await js(`document.querySelector('#btn-start').disabled`)) await clickSeg('scope', 'all');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 30000, '可以开始拷贝');
  await at('form-ready');

  step('拷贝');
  await click('#btn-start');
  // 调试构建在校验前停 1.5 秒（运行器设置），进度区一定看得到。
  await waitFor(shown('#progress-box') + ` && document.querySelector('#progress-title').textContent !== ''`, 30000, '进度区');
  await at('progress', { transient: true });
  await waitFor(`!state.running && ` + shown('#result-box'), 300000, '拷贝结果');
  await js(`document.querySelector('#result-excluded').open = true`);
  await sleep(300);
  await at('result');

  // 清卡被拒绝：系统盘上的来源；文件夹来源不能格式化。
  step('清卡拒绝');
  await click('#btn-clear');
  await waitFor(shown('#clear-modal') + ` && document.querySelector('#clear-refused').textContent.length > 0`, 15000, '清卡预检（拒绝）');
  await sleep(300);
  await at('clear-refused-system');
  const before = await js(`document.querySelector('#clear-refused').textContent`);
  await clickSeg('clear-mode', 'format');
  await waitFor(`document.querySelector('#clear-refused').textContent.length > 0 && document.querySelector('#clear-refused').textContent !== ${q(before)}`, 10000, '格式化拒绝原因');
  await sleep(200);
  await at('clear-refused-format');
  await clickSeg('clear-mode', 'delete');
  await waitFor(`document.querySelector('#clear-refused').textContent === ${q(before)} && ` + hidden('#clear-checking'), 10000, '回到删除模式');
  await dismiss('#clear-cancel', '#clear-modal');

  // 目标文件夹已存在。
  step('同名文件夹');
  await click('#btn-new');
  await waitFor(shown('#exists-box'), 10000, '同名文件夹提示');
  await sleep(300);
  await at('target-exists');

  // 完整核实（卡和备份逐个比对内容）。
  step('完整核实');
  await waitFor(`!document.querySelector('#btn-verify').disabled && !state.verifying`, 30000, '可以核实');
  await click('#btn-verify');
  await waitFor(`!state.verifying && document.querySelector('#verify-status').textContent.length > 0`, 120000, '核实结束');
  await sleep(300);
  await at('verify-done');

  // ---------- 按时间分组：非系统盘上的分组虚拟卡 ----------
  step('分组');
  await useCard(p.GROUP, '分组虚拟卡');
  if (await js(`!document.querySelector('input[name=scope][value=all]').checked`)) await clickSeg('scope', 'all');
  await clickSeg('copy-mode', 'multi');
  await waitFor(shown('#grouping-box') + ` && grouping.status === 'ready' && !!grouping.view`, 60000, '分组');
  await select('#tz-select', '+08:00');
  await waitFor(`grouping.view && grouping.view.timezone.setting === '+08:00' && grouping.view.groups.length >= 2 && grouping.status === 'ready'`, 20000, '按 +08:00 分组');
  await js('grouping.queue.then(() => true)');
  await sleep(500);
  await at('grouping');
  const groups = await js('grouping.view.groups.length');
  for (let n = 1; n <= groups; n++) {
    const name = `Group${n}${sfx}`;
    await typeInto(`#group-list .group-card:nth-child(${n}) .group-name`, name);
    await waitFor(`document.querySelector('#group-list .group-card:nth-child(${n}) .group-path').textContent.endsWith('- ${name}')`, 10000, `第 ${n} 组路径`);
  }
  if (await js(shown('#loose-box'))) {
    await click('#loose-all');
    await select('#loose-target', `group:${await js('grouping.view.groups[0].id')}`);
    await click('#loose-apply');
    await js('grouping.queue.then(() => true)');
    await waitFor(`grouping.view.totals.unassigned_files === 0`, 10000, '时间未知已指定');
  }
  await waitFor(`!document.querySelector('#btn-start').disabled`, 15000, '分组后可以开始');
  await sleep(300);
  await at('grouping-ready');
  await click('#btn-start');
  await waitFor(`!state.running && ` + shown('#result-box') + ` && document.querySelectorAll('#result-folders .result-folder').length > 0`, 300000, '分组拷贝结果');
  await click('#result-folders .result-folder:nth-child(1) summary');
  await sleep(400);
  await at('result-groups');

  // ---------- 清卡确认框（能清的卡）：只看，不确认 ----------
  step('清卡确认框');
  await click('#btn-clear');
  await waitFor(shown('#clear-modal') + ` && !state.verifying && !!clearing.preview && ` + hidden('#clear-checking'), 120000, '清卡预检（自动核实结束）');
  await sleep(500);
  await at('clear-confirm');
  await dismiss('#clear-cancel', '#clear-modal');
  await click('#btn-new');
  await clickSeg('copy-mode', 'single');
  await sleep(300);
  await at('nothing-new');

  // ---------- 选片 ----------
  const focusTotal = prepareCullFolders(p);
  step('选片');
  await click('#nav-cull');
  await waitFor(`cull.ready && !cull.opening`, 30000, '进入选片');
  const settled = () => waitFor(`cull.complete && [...cull.entries.values()].every((e) => e.info_ready) && !cull.reorderTimer`, 120000, '读完拍摄信息');
  async function chooseFolder(folder, minimum) {
    await waitFor(`!!document.querySelector('#cull-tree .tree-row[data-path=${q(folder)}]')`, 30000, `目录树里有 ${folder}`);
    await click(`#cull-tree .tree-row[data-path=${q(folder)}] .tree-name`);
    await waitFor(`cull.folder === ${q(folder)} && !cull.opening && cull.complete && cull.entries.size >= ${minimum}`, 60000, `打开 ${folder}`);
    await settled();
  }
  const pick = async (file) => {
    const at_ = await js(`(() => { const g = cull.grid; g.scrollTo(g.indexOf.get(${q(file)}));
      const box = document.querySelector('#cull-grid .cell[data-path=${JSON.stringify(q(file)).slice(1, -1)}] .cell-box').getBoundingClientRect();
      const v = g.view.getBoundingClientRect();
      return { x: box.x + box.width / 2, y: (Math.max(box.top, v.top) + Math.min(box.bottom, v.bottom)) / 2 }; })()`);
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
      await send('Input.dispatchMouseEvent', { type, x: at_.x, y: at_.y, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1, buttons: type === 'mousePressed' ? 1 : 0 });
    }
    await sleep(80);
  };
  const idle = () => waitFor(`marking.pending.size === 0 && marking.remaining === 0 && marking.stepping === 0 && !marking.refreshTimer`, 30000, '标记写完');
  await chooseFolder('shoot', 10);
  if (await js(`cull.view !== 'grid'`)) await click('#cull-views .view-btn[data-view="grid"]');
  await pick('DSCF0001.JPG');
  if (await js(`!cull.infoPanel`)) await click('#cull-info-toggle');
  await sleep(500);
  await at('cull-grid');
  await click('#cull-views .view-btn[data-view="list"]');
  await waitFor(`cull.grid.layout === 'list' && document.querySelectorAll('#cull-grid .cell-row').length > 3`, 5000, '列表');
  await sleep(300);
  await at('cull-list');
  await click('#cull-views .view-btn[data-view="loupe"]');
  await waitFor(`cull.grid.layout === 'strip' && !!document.querySelector('#loupe-stage').dataset.clear`, 30000, '大图');
  await sleep(300);
  await at('cull-loupe');
  await click('#cull-views .view-btn[data-view="grid"]');
  await click('#cull-info-toggle');
  await sleep(300);

  // 筛选。
  step('筛选');
  await click('#cull-filter-toggle');
  await waitFor(shown('#cull-filter-panel') + ` && document.querySelectorAll('#cull-facets input').length > 0`, 5000, '筛选面板');
  await click('#cull-facets input[data-category="type"][data-value="jpeg"]');
  await waitFor(shown('#cull-filter-banner'), 5000, '筛选提示条');
  await sleep(300);
  await at('cull-filter');
  await js(`clearFilter()`);
  await click('#cull-filter-toggle');
  await sleep(300);

  // 打标（只改本次复制来的文件）、右键菜单、DNG 确认。
  step('打标');
  await pick('DSCF0001.JPG');
  await press('Digit3', '3');
  await idle();
  await sleep(300);
  await at('marks');
  const c = await js(`(() => { const cell = document.querySelector('#cull-grid .cell[data-path="DSCF0002.JPG"] .cell-box'); const r = cell.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  await pick('DSCF0002.JPG');
  for (const type of ['mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x: c.x, y: c.y, button: 'right', clickCount: 1 });
  await waitFor(shown('#mark-menu'), 5000, '右键菜单');
  await sleep(200);
  await at('mark-menu');
  await press('Escape', 'Escape');
  await waitFor(hidden('#mark-menu'), 5000, '右键菜单收起');
  await pick('N0001.DNG');
  await press('Digit2', '2');
  await waitFor(shown('#mark-dng'), 10000, 'DNG 确认框');
  await sleep(400);
  await at('dng-confirm');
  await dismiss('#mark-dng-cancel', '#mark-dng');

  // 全屏。
  step('全屏');
  await pick('DSCF0001.JPG');
  await press('Space', ' ');
  await waitFor(`viewer.open && viewer.path === 'DSCF0001.JPG' && document.querySelector('#viewer-stage').dataset.clear === 'DSCF0001.JPG'`, 30000, '全屏清晰画面');
  await sleep(300);
  await at('fullscreen');
  await press('Escape', 'Escape');
  await waitFor(`!viewer.open && !viewer.saved && !cull.grid.frozen`, 10000, '退出全屏');

  // 同步标记：只看预览，取消。
  step('同步预览');
  await pick('DSCF0001.JPG');
  await click('#cull-sync');
  await waitFor(shown('#sync-modal') + ` && document.querySelector('#sync-modal').dataset.state === 'ready'`, 20000, '同步预览');
  await js(`document.querySelector('input[name="sync-scope"][value="folder"]').click()`);
  await waitFor(`document.querySelector('#sync-modal').dataset.state === 'ready'`, 20000, '同步预览（整个文件夹）');
  await js(`document.querySelectorAll('#sync-result details:not(.hidden)').forEach((d) => { d.open = true; })`);
  await sleep(300);
  await at('sync-preview');
  await dismiss('#sync-cancel', '#sync-modal');

  // 删除确认框：只看文字，取消。
  step('删除确认框');
  await pick('DSCF0002.JPG');
  await press('Delete', 'Delete');
  await waitFor(shown('#del-modal') + ` && document.querySelector('#del-modal').dataset.state === 'ready'`, 20000, '删除确认框');
  await click('#del-list-toggle');
  await sleep(400);
  await at('delete-confirm');
  await dismiss('#del-cancel', '#del-modal');
  if (!fs.existsSync(path.join(p.SHOOT, 'DSCF0002.JPG'))) throw new Error('取消删除后文件不见了');

  // ---------- 失焦筛查：只分析，不删 ----------
  step('失焦筛查');
  await chooseFolder('focus', focusTotal);
  await click('#cull-focus-toggle');
  await waitFor(shown('#cull-focus-panel'), 5000, '失焦面板');
  await sleep(200);
  await at('focus-panel');
  if (await js(`focusUi.results.size < ${focusTotal} && focusUi.running === null`)) await click('#focus-start');
  await waitFor(`focusUi.running === null && focusUi.results.size === ${focusTotal} && !focusUi.refreshTimer`, 180000, '分析完');
  await sleep(300);
  await at('focus-results');
  await click('#focus-review');
  await waitFor(`focusReviewing()`, 5000, '复核');
  await sleep(300);
  await at('focus-review');
  await click('#focus-review');
  if (!(await js(`document.querySelector('#focus-delete').disabled`))) {
    await click('#focus-delete');
    await waitFor(shown('#del-modal') + ` && document.querySelector('#del-modal').dataset.state === 'ready'`, 20000, '一键删除确认框');
    await sleep(300);
    await at('focus-delete-confirm');
    await dismiss('#del-cancel', '#del-modal');
  }
  if (fs.readdirSync(p.FOCUS).length !== focusTotal) throw new Error('取消一键删除后失焦样张少了');
  await click('#cull-focus-toggle');
  await click('#nav-copy');
  await sleep(300);
  await at('copy-end');
  return { project, focusTotal };
}
