// P6 界面走查：▾ 下拉两下切换存储位置、剩余空间、设置页添加 / 改名 / 删除预设、
// 接不上的项不能点、当前位置接不上时不能开始且不新建任何目录、接回后自动恢复。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-presets
// 只用 .pipeline\testdata\ 下的文件夹。真实平台上没法拔盘：用「把预设指向的文件夹挪开」
// 让它变成「未连接」；换盘符和冒充盘由服务测试用模拟平台覆盖。
import fs from 'node:fs';
import path from 'node:path';
import { connect, listFiles } from './cdp.mjs';

const [OUT, , ROOT, CARD] = process.argv.slice(2);
if (!ROOT || !CARD || !process.env.CARDCOPY_WALK_HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');
const HOME = process.env.CARDCOPY_WALK_HOME;
const LANG = process.env.CARDCOPY_WALK_LANG || 'zh';
const WORD = LANG === 'zh'
  ? { connected: '已连接', free: '剩余', offline: '未连接', untouched: '不会有任何改动' }
  : { connected: 'Connected', free: 'free', offline: 'Not connected', untouched: 'nothing on the drive is changed' };

const dir = (name) => path.join(ROOT, name);
for (const name of ['first', 'diskA', 'diskB', 'diskC', 'spare', 'other']) fs.mkdirSync(dir(name), { recursive: true });
fs.writeFileSync(path.join(dir('spare'), 'keep.txt'), 'keep me');
const everything = () => fs.readdirSync(ROOT, { recursive: true }).map(String).sort();

const ui = await connect(OUT);
const { js, waitFor, click, typeInto, shot, text, visible, check, sleep, send } = ui;

const q = (s) => JSON.stringify(s);
const presetId = (name) => js(`storageUi.dto.presets.find((p) => p.name === ${q(name)})?.id`);
const rows = () => js(`[...document.querySelectorAll('#set-presets .preset-row')].map((r) => ({
  name: r.querySelector('.preset-name').value, path: r.querySelector('.preset-path').textContent,
  state: r.querySelector('.preset-state').textContent }))`);
const menuItems = () => js(`[...document.querySelectorAll('#root-menu-list .root-menu-item')].map((b) => ({
  name: b.querySelector('.root-menu-name').textContent, path: b.querySelector('.root-menu-path').textContent,
  state: b.querySelector('.root-menu-state').textContent, disabled: b.disabled, checked: b.getAttribute('aria-checked') }))`);
const currentIs = (name) => waitFor(`document.querySelector('#root-name').textContent === ${q(name)} && storageUi.dto.current.name === ${q(name)}`, 8000, `当前位置是 ${name}`);

async function addPreset(name, folder) {
  await ui.nextPick(folder);
  await typeInto('#set-preset-name', name);
  await click('#set-preset-add');
  await waitFor(`storageUi.dto.presets.some((p) => p.name === ${q(name)})`, 8000, `添加 ${name}`);
}

/** 两下切换：点 ▾，点预设。 */
async function switchTo(name) {
  const id = await presetId(name);
  await click('#btn-root-menu');
  await waitFor(`!document.querySelector('#root-menu').classList.contains('hidden')`, 3000, '下拉打开');
  await click(`#root-menu-list [data-preset="${id}"]`);
  await currentIs(name);
}

try {
  await ui.nextPick(dir('first'));
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  check((await text('#root-path')) === dir('first') && !(await visible('#root-name')), '直接选的文件夹只显示路径');

  await click('#btn-root-menu');
  check(await visible('#root-menu-list .root-menu-empty'), '没有预设时下拉里说明去哪里添加');
  check(await visible('#btn-change-root'), '下拉里保留「选择其它文件夹…」');
  await js(`document.querySelector('#version').click()`);
  await waitFor(`document.querySelector('#root-menu').classList.contains('hidden')`, 3000, '点别处收起下拉');

  // ---------- 设置页：添加、改名、删除 ----------
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置打开');
  await addPreset('盘 A', dir('diskA'));
  await addPreset('盘 B', dir('diskB'));
  await addPreset('旧名字', dir('diskC'));
  await addPreset('临时', dir('spare'));
  let list = await rows();
  check(list.map((r) => r.name).join() === '盘 A,盘 B,旧名字,临时', `设置页列出 4 个预设：${list.map((r) => r.name)}`);
  check(list.every((r) => r.state.includes(WORD.connected) && r.state.includes(WORD.free)), '每个预设显示状态和剩余空间');
  check((await text('#root-path')) === dir('first'), '添加预设不改变当前位置');
  await addPreset_expectError();

  const renameId = await presetId('旧名字');
  await typeInto(`#set-presets [data-preset="${renameId}"] .preset-name`, '盘 C');
  await js(`document.activeElement.blur()`);
  await waitFor(`storageUi.dto.presets.some((p) => p.name === '盘 C')`, 5000, '改名生效');
  check((await rows())[2].name === '盘 C', '改名');
  await shot('settings-presets', '#set-presets');

  const spareId = await presetId('临时');
  const spareBefore = listFiles(dir('spare'));
  await click(`#set-presets [data-preset="${spareId}"] .preset-delete`);
  const warning = await text(`#set-presets [data-preset="${spareId}"] .preset-warning`);
  check(warning.includes(WORD.untouched), `删除前说明只删快捷方式：${warning}`);
  check((await rows()).length === 4, '第一次点只是确认，还没有删');
  await shot('delete-confirm', `#set-presets [data-preset="${spareId}"]`);
  await click(`#set-presets [data-preset="${spareId}"] .preset-delete`);
  await waitFor(`storageUi.dto.presets.length === 3`, 5000, '删除生效');
  check(listFiles(dir('spare')).join() === spareBefore.join()
    && fs.readFileSync(path.join(dir('spare'), 'keep.txt'), 'utf8') === 'keep me', '删除预设后硬盘上的东西原样');
  await click('#set-cancel');

  // ---------- 两下切换 ----------
  await switchTo('盘 A');
  check((await text('#root-path')) === dir('diskA'), '点两下切换到盘 A');
  await click('#btn-root-menu');
  await waitFor(`document.querySelectorAll('#root-menu-list .root-menu-item').length === 3`, 5000, '下拉列出预设');
  let items = await menuItems();
  check(items.every((i) => i.path && i.state.includes(WORD.free) && !i.disabled), '下拉显示路径、状态、剩余空间');
  check(items[0].checked === 'true' && items[1].checked === 'false', '当前项打勾');
  await shot('menu-open');
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await waitFor(`document.querySelector('#root-menu').classList.contains('hidden')`, 3000, 'Esc 收起');

  // ---------- 接不上的项不能点 ----------
  fs.renameSync(dir('diskC'), dir('diskC-unplugged'));
  await click('#btn-root-menu');
  await waitFor(`storageUi.dto.presets[2].state === 'not_connected'
    && document.querySelectorAll('#root-menu-list .root-menu-item')[2].disabled`, 8000, '盘 C 变成未连接');
  items = await menuItems();
  check(items[2].disabled && items[2].state.includes(WORD.offline), `接不上的项置灰不可点：${items[2].state}`);
  await shot('menu-with-offline');
  await js(`document.querySelectorAll('#root-menu-list .root-menu-item')[2].click()`);
  await sleep(300);
  check((await js('storageUi.dto.current.name')) === '盘 A', '点置灰项不会切换');
  await js(`setRootMenu(false)`);

  // ---------- 拷到切换后的位置 ----------
  await switchTo('盘 B');
  await ui.nextPick(CARD);
  await click('#btn-add-manual');
  await waitFor(`state.cards.length === 1 && state.cards[0].file_count != null`, 20000, '添加虚拟卡');
  await typeInto('#project', 'Presets');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 30000, '可以开始');
  await click('#btn-start');
  await waitFor(`!state.running && !document.querySelector('#result-box').classList.contains('hidden')`, 120000, '拷贝完成');
  check(listFiles(dir('diskB')).length > 0 && listFiles(dir('diskA')).length === 0, '拷到了切换后的位置，别处没有写入');
  await js(`document.querySelector('#btn-new').click()`);

  // ---------- 当前位置接不上：不能开始，也不建任何目录；接回后自动恢复 ----------
  await typeInto('#project', 'Offline');
  // 这张卡刚拷过：默认「只拷新素材」没有可拷的，改成全部拷贝。
  await click('input[name=scope][value=all] + span');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 30000, '可以开始');
  // 备份索引的目录监视占着盘上的文件夹时可能改不了名：重试几次。
  const move = async (from, to) => {
    for (let i = 0; ; i++) {
      try { fs.renameSync(from, to); return; } catch (e) { if (i >= 100) throw e; await sleep(100); }
    }
  };
  await move(dir('diskB'), dir('diskB-unplugged'));
  await waitFor(`storageUi.dto.current.state === 'not_connected'`, 8000, '当前位置变成未连接');
  await waitFor(`document.querySelector('#btn-start').disabled`, 5000, '开始按钮置灰');
  check(await visible('#root-state') && (await text('#root-state')).includes(WORD.offline)
    && (await js(`document.querySelector('#root-state').classList.contains('bad')`)), '根目录控件上说明未连接');
  check((await text('#start-hint')).includes('盘 B'), `开始按钮旁说明原因：${await text('#start-hint')}`);
  check((await js('storageUi.dto.current.name')) === '盘 B', '不会自动换到别的位置');
  const before = everything().join('\n');
  const refused = await js(`api.startCopy({ cardKey: state.selectedKey, project: 'Offline', date: state.today, append: false, unknownPolicy: 'copy' })
    .then(() => null, (e) => String(e))`);
  check(!!refused && refused.includes('盘 B'), `后端同样拒绝：${refused}`);
  await sleep(500);
  check(!fs.existsSync(dir('diskB')) && everything().join('\n') === before, '没有新建任何目录');
  await shot('current-offline');
  await waitFor(`/./.test(document.querySelector('#index-text').textContent) || document.querySelector('#index-bar').classList.contains('hidden')`, 3000, '索引状态');

  fs.renameSync(dir('diskB-unplugged'), dir('diskB'));
  await waitFor(`storageUi.dto.current.state === 'connected' && !document.querySelector('#btn-start').disabled`, 10000, '自动恢复');
  // P13 界面 v2：#root-state 已连接时也一直显示（「已连接 · 剩余 …」），改为断言它变回已连接状态。
  const back = await js(`(() => { const s = document.querySelector('#root-state'); return { state: s.dataset.state, bad: s.classList.contains('bad'), text: s.textContent }; })()`);
  check(back.state === 'connected' && !back.bad && back.text.includes(WORD.connected) && !back.text.includes(WORD.offline), `接回后自动恢复为已连接：${back.text}`);

  // ---------- 选择其它文件夹 ----------
  await ui.nextPick(dir('other'));
  await click('#btn-root-menu');
  await click('#btn-change-root');
  await waitFor(`storageUi.dto.current.kind === 'custom' && document.querySelector('#root-path').textContent === ${q(dir('other'))}`, 8000, '换成其它文件夹');
  check(!(await visible('#root-name')) && (await js(`storageUi.dto.presets.every((p) => !p.selected)`)), '选其它文件夹后不再选中任何预设');

  // 配置里记下了预设和当前选择（重启恢复由服务测试覆盖）。
  const config = fs.readFileSync(path.join(HOME, 'config.toml'), 'utf8');
  check((config.match(/\[\[storage_presets\]\]/g) || []).length === 3 && config.includes('volume_guid'), '预设带着盘的身份写进配置');
  check(config.includes('[copy_root]') && !config.includes('default_root'), '当前选择记为 copy_root');

  const unexpected = ui.pageErrors.filter((e) => !/missing i18n key: __/.test(e));
  check(unexpected.length === 0, `界面没有脚本错误或告警：${unexpected.join('；')}`);
  console.log(`walk-presets 通过 ${ui.checkCount()} 项`);
} catch (e) {
  console.error(e);
  try { await shot('failure'); } catch { }
  process.exitCode = 1;
} finally {
  ui.close();
}

/** 重名和不存在的文件夹会在设置页里报错，不添加。 */
async function addPreset_expectError() {
  await ui.nextPick(dir('diskA'));
  await typeInto('#set-preset-name', '盘 A');
  await click('#set-preset-add');
  await waitFor(`document.querySelector('#set-preset-error').textContent !== ''`, 5000, '重名报错');
  check((await rows()).length === 4, '重名的预设没有添加');
}
