// P3 界面走查：按拍摄时间分组并拷到多个项目文件夹。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-grouping
// 虚拟卡由 `cardcopy dev make-card` 生成（见 core/src/fixture/media.rs 的场景说明）。
import fs from 'node:fs';
import path from 'node:path';
import { connect, listFiles } from './cdp.mjs';

const [OUT, , ROOT] = process.argv.slice(2);
const CARD = process.env.CARDCOPY_WALK_GROUP_CARD;
if (!CARD || !process.env.CARDCOPY_WALK_HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');

const ui = await connect(OUT);
const { js, waitFor, click, typeInto, select, shot, text, check, sleep } = ui;

const ready = () => waitFor(`grouping.status === 'ready' && !!grouping.view`, 60000, '拍摄时间读取完成');
/** 等排队的分组操作全部完成。 */
const settled = () => js('grouping.queue.then(() => true)');
const groupCount = () => js(`document.querySelectorAll('#group-list .group-card').length`);
const card = (n) => `#group-list .group-card:nth-child(${n})`;
const startHint = () => text('#start-hint');
const startDisabled = () => js(`document.querySelector('#btn-start').disabled`);
const thumbsLoaded = () => js(`(async () => { const imgs = [...document.querySelectorAll('#group-list .thumb img')];
  await Promise.all(imgs.map((i) => i.decode().catch(() => {})));
  return { count: imgs.length, ok: imgs.every((i) => i.src.startsWith('data:image/jpeg;base64,') && i.naturalWidth === 160) }; })()`);

try {
  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');

  // 已经存在一个同名项目文件夹（验证按组「追加 / 换名」）。
  const football = path.join(ROOT, '2026.11.27 - Football');
  fs.mkdirSync(football, { recursive: true });
  fs.writeFileSync(path.join(football, 'keep.txt'), 'keep');

  await ui.nextPick(CARD);
  await click('#btn-add-manual');
  await waitFor(`state.cards.length === 1 && state.cards[0].file_count != null`, 30000, '虚拟卡出现');
  await js(`chooseStructure('preserve_structure')`); // 下面按卡内目录结构核对位置
  await ready();

  // 单文件夹模式：默认日期取自拍摄时间，并提示可以分组。
  const mainDay = await js('grouping.view.main_day');
  await waitFor(`document.querySelector('#date').value === ${JSON.stringify(mainDay)}`, 5000, '默认日期更新');
  check(mainDay.startsWith('2026-11-2') && mainDay !== await js('state.today'), `单文件夹模式默认日期是主要拍摄日 ${mainDay}`);
  check((await text('#date-note')).includes('天'), '提示素材跨多天、可以分组');
  await shot('single-default-date', '#form');

  await click('input[name=copy-mode][value=multi] + span');
  await waitFor(`!document.querySelector('#grouping-box').classList.contains('hidden')`, 5000, '分组区出现');
  check(await js(`document.querySelector('#single-fields').classList.contains('hidden')`), '切到多文件夹后隐藏单文件夹字段');

  await select('#tz-select', '+08:00');
  await waitFor(`grouping.view && grouping.view.timezone.setting === '+08:00'
    && document.querySelectorAll('#group-list .group-card').length === 2`, 10000, '按 +08:00 分成两组');
  check((await text('#tz-note')).includes('+08:00'), '预览写明使用的时区');

  const cameras = await text('#camera-list');
  check(cameras.includes('NIKON D7200') && cameras.includes('2026-11-27 10:05 ~ 2026-11-27 14:35'), '按相机显示尼康的拍摄时间范围');
  check(cameras.includes('FUJIFILM X-Pro3') && cameras.includes('2026-11-27 10:00 ~ 2026-11-28 09:00'), '按相机显示富士的拍摄时间范围');
  check(cameras.includes('无时区信息') && cameras.includes('含时区信息'), '说明哪些带时区');
  await shot('suggested-groups', '#grouping-box');

  // 按相机校正时间：尼康调晚一天，分组随之变化；再改回来。
  const before = await js('grouping.view.groups.map((g) => g.files)');
  const nikon = '#camera-list li[data-camera^="NIKON"]';
  await typeInto(`${nikon} .camera-offset`, '1440');
  await click(`${nikon} .camera-apply`);
  await waitFor(`grouping.view.cameras.some((c) => c.offset_minutes === 1440)`, 10000, '校正生效');
  const moved = await js('grouping.view.groups.map((g) => g.files)');
  check(moved[1] === before[1] + 3, `尼康调晚 1 天后 3 个文件移到第二天（${before} → ${moved}）`);
  check((await text('#camera-list')).includes('已延后 1 天'), '显示当前校正');
  await shot('camera-offset', '#grouping-box');
  await typeInto(`${nikon} .camera-offset`, '0');
  await click(`${nikon} .camera-apply`);
  await waitFor(`grouping.view.cameras.every((c) => c.offset_minutes === 0)`, 10000, '取消校正');

  // 边界缩略图与间隔提示。
  const thumbs = await thumbsLoaded();
  // 第一组：首尾各 3 张加间隔两侧各 2 张，其中结尾的视频没有内嵌图；第二组 1 张。
  check(thumbs.ok && thumbs.count === 10, `边界缩略图能显示（${thumbs.count} 张内嵌缩略图）`);
  check((await text(`${card(1)} .edge-thumbs .thumb.video`)).includes("视频"), "视频用占位块标明");
  check(await js(`document.querySelectorAll('${card(1)} .gap-box .thumbs.before .thumb').length === 2
    && document.querySelectorAll('${card(1)} .gap-box .thumbs.after .thumb').length === 2`), '间隔提示前后各 2 张');
  check((await text(`${card(1)} .gap-box`)).includes('4 小时间隔'), '同一天的 4 小时间隔提示可能是不同项目');
  await shot('gap-hint', `${card(1)}`);

  // 还没命名、时间未知没分配：不能开始。
  check(await startDisabled() && (await startHint()).includes('时间未知'), '时间未知没指定去处时不能开始');
  await click(`${card(1)} .gap-split`);
  await settled();
  await waitFor(`document.querySelectorAll('#group-list .group-card').length === 3`, 10000, '拆分成三组');
  check(await groupCount() === 3, '一键拆分后有 3 组');

  // 合并再拆回来：用「查看全部照片」里的「从这里拆分」。
  await click(`${card(1)} .group-pick`);
  await click(`${card(2)} .group-pick`);
  await click('#group-merge');
  await settled();
  await waitFor(`document.querySelectorAll('#group-list .group-card').length === 2`, 10000, '合并');
  check(await groupCount() === 2, '勾选两组后可以合并');
  await click(`${card(1)} .group-photos summary`);
  await waitFor(`document.querySelectorAll('${card(1)} .group-photos li').length > 5`, 10000, '照片清单');
  const splitAt = await js(`[...document.querySelectorAll('${card(1)} .group-photos li')].findIndex((li) => li.textContent.includes('14:30')) + 1`);
  check(splitAt > 1, '照片清单里能找到下午第一张');
  await shot('all-photos', `${card(1)} .group-photos`);
  await click(`${card(1)} .group-photos li:nth-child(${splitAt}) .shot-split`);
  await settled();
  await waitFor(`document.querySelectorAll('#group-list .group-card').length === 3`, 10000, '从清单里拆分');

  // 命名。
  for (const [n, name] of [[1, 'Wedding'], [2, 'Football'], [3, 'Walk']]) {
    await typeInto(`${card(n)} .group-name`, name);
    await waitFor(`document.querySelector('${card(n)} .group-path').textContent.endsWith('- ${name}')`, 10000, `第 ${n} 组路径`);
  }
  check((await text(`${card(1)} .group-path`)) === path.join(ROOT, '2026.11.27 - Wedding'), '显示每个目标文件夹的完整路径');
  check((await text(`${card(1)} .group-meta`)).includes('2026-11-27 10:00 ~ 2026-11-27 10:30'), '显示时间范围、相机、文件数、大小');

  // 时间未知指定到第 3 组。
  await click('#loose-all');
  const third = await js('grouping.view.groups[2].id');
  await select('#loose-target', `group:${third}`);
  await click('#loose-apply');
  await settled();
  await waitFor(`grouping.view.totals.unassigned_files === 0`, 10000, '时间未知已指定');
  check((await text('#loose-list')).includes('→ 第 3 组'), '时间未知列表显示归属');
  check((await text('#group-totals')).includes('共 21 个文件：拷贝 21'), '总数对得上');
  await shot('unknown-assigned', '#loose-box');

  // 已存在的文件夹要单独确认。
  await waitFor(`!document.querySelector('${card(2)} .group-exists').classList.contains('hidden')`, 5000, '同名提示');
  check(await js(`document.querySelector('${card(1)} .group-exists').classList.contains('hidden')`), '只有已存在的那一组要确认');
  check(await startDisabled() && (await startHint()).includes('2026.11.27 - Football'), '没决定追加或换名时不能开始');
  await typeInto(`${card(2)} .group-name`, 'Football B');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 10000, '换名后可以开始');
  check(await js(`document.querySelector('${card(2)} .group-exists').classList.contains('hidden')`), '换名后不再需要确认');
  await typeInto(`${card(2)} .group-name`, 'Football');
  await waitFor(`document.querySelector('#btn-start').disabled`, 10000, '改回原名又要确认');
  await click(`${card(2)} .group-append`);
  await waitFor(`!document.querySelector('#btn-start').disabled`, 5000, '同意追加后可以开始');
  check(true, '同意追加后可以开始');
  check(await js(`(() => { const s = document.querySelector('.scroll'); return s.scrollWidth <= s.clientWidth + 1; })()`), '分组界面没有横向溢出');
  await shot('ready-to-start', `${card(2)}`);

  // 开始拷贝，按文件夹查看结果。
  await click('#btn-start');
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 300000, '结果出现');
  check((await text('#result-title')).includes('校验全部通过'), '整个任务校验通过');
  const folders = await js(`[...document.querySelectorAll('#result-folders .result-folder')].map((f) => f.textContent)`);
  check(folders.length === 3, '按文件夹列出结果');
  check(folders[0].includes('Wedding') && folders[0].includes('10 个文件') && folders[0].includes('校验通过 10'), '婚礼文件夹 10 个文件');
  check(folders[1].includes('Football') && folders[1].includes('8 个文件'), '球赛文件夹 8 个文件');
  check(folders[2].includes('Walk') && folders[2].includes('3 个文件'), '第二天 3 个文件');
  await click('#result-folders .result-folder:nth-child(2) summary');
  await waitFor(`document.querySelector('#result-folders .result-folder:nth-child(2) ul') !== null`, 5000, '文件清单');
  check((await text('#result-folders .result-folder:nth-child(2)')).includes('104_FUJI/DSCF0008.MOV'), '能查看每个文件夹里的文件');
  await shot('result-by-folder', '#result-box');

  const wedding = listFiles(path.join(ROOT, '2026.11.27 - Wedding'));
  check(wedding.length === 10 && ['0001', '0002', '0003', '0004'].every((n) => wedding.includes(`104_FUJI/DSCF${n}.JPG`) && wedding.includes(`104_FUJI/DSCF${n}.RAF`)),
    '磁盘上婚礼文件夹里 RAW 与 JPG 成对');
  const game = listFiles(football);
  check(game.includes('keep.txt') && game.includes('111D7200/_DSC0003.JPG') && game.includes('104_FUJI/DSCF0005.RAF') && game.length === 9, '追加的文件夹保留原有文件');
  check(!game.some((f) => /manifest|cardcopy|journal/i.test(f)), '项目文件夹里没有软件文件');

  // 第二轮 P5：默认「只拷新素材」，拷完后没有新素材，分组里没有要拷的文件。
  await waitFor(`!!grouping.view && grouping.view.groups.length === 0 && /没有新素材/.test(document.querySelector('#start-hint').textContent)`, 30000, '拷完后没有新素材');
  check(true, '拷完后默认只拷新素材：分组里没有要拷的文件并提示没有新素材');
  await click('input[name=scope][value=all] + span');

  // 再点一次开始：全部文件夹都已存在，要重新确认。
  await waitFor(`grouping.view.groups.length === 3`, 15000, '全部拷贝时三个分组都在');
  await waitFor(`grouping.view.groups.every((g) => g.exists)`, 10000, '刷新后三个文件夹都存在');
  await click('#btn-new');
  await sleep(200);
  check(await startDisabled(), '拷贝完后再次开始需要重新确认已存在的文件夹');

  // 切回单文件夹模式仍然可用。
  await click('input[name=copy-mode][value=single] + span');
  await waitFor(`!document.querySelector('#single-fields').classList.contains('hidden')`, 5000, '切回单文件夹');
  check(await js(`document.querySelector('#grouping-box').classList.contains('hidden')`), '切回单文件夹后分组区隐藏');

  // 保存设置后后端丢掉分析结果，界面要自己重新分析。
  await click('input[name=copy-mode][value=multi] + span');
  const oldRevision = await js('grouping.view.revision');
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
  await waitFor(`document.querySelectorAll('#set-mgmt-rules > *').length > 0 || document.querySelector('#set-root').textContent !== ''`, 5000, '设置内容');
  await click('#set-save');
  await waitFor(`grouping.status === 'ready' && !!grouping.view && grouping.view.revision > ${oldRevision}
    && document.querySelectorAll('#group-list .group-card').length === 2`, 30000, '保存设置后重新分析');
  check(true, '保存设置后分组自动重新分析');

  check(ui.pageErrors.length === 0, '界面没有脚本异常和控制台告警');
  console.log(`walk-grouping 通过 ${ui.checkCount()} 项检查`);
  ui.close();
  process.exit(0);
} catch (e) {
  console.error(String(e.stack || e));
  for (const x of ui.pageErrors) console.error(x);
  try { await shot('failure'); } catch { /* 连接已断 */ }
  ui.close();
  process.exit(1);
}
