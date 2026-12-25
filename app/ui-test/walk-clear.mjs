// P5 界面走查：拷贝范围（只拷新素材 / 全部拷贝、疑似一键加入、分组只含要拷的文件、没有新
// 素材）、完整核实（自动发起、进度、取消、继续）、清卡确认框的各类数量、保留原因、
// 「选片里删掉的」单独勾选、拒绝原因，以及一次真正的删除模式清卡。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-clear
// 只用文件夹来源（只能删除素材文件，不能格式化），目录都在 .pipeline\testdata\ 下。
// 运行器让完整核实每个文件前停一下（仅调试构建认）。
import fs from 'node:fs';
import path from 'node:path';
import { connect, listFiles } from './cdp.mjs';

const [OUT, , ROOT] = process.argv.slice(2);
const CARD = process.env.CARDCOPY_WALK_GROUP_CARD;
const HOME = process.env.CARDCOPY_WALK_HOME;
if (!CARD || !HOME) throw new Error('请用 scripts\\run-walk.ps1 运行');
if (process.env.CARDCOPY_WALK_RELEASE === '1') throw new Error('walk-clear 需要调试构建（靠调试延时观察核实进度）');
const WORK = path.dirname(CARD);

const onCard = (card, rel) => path.join(card, ...rel.split('/'));
const put = (rel, data) => {
  const to = path.join(ROOT, ...rel.split('/'));
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.writeFileSync(to, data);
};
// 以前手动复制的备份两张；另有一张被别的软件改写过。
for (const n of [1, 2]) put(`by hand/_DSC000${n}.JPG`, fs.readFileSync(onCard(CARD, `DCIM/111D7200/_DSC000${n}.JPG`)));
put('rewritten/DSCF0001.JPG', Buffer.concat([fs.readFileSync(onCard(CARD, 'DCIM/104_FUJI/DSCF0001.JPG')), Buffer.from('edited')]));

const ui = await connect(OUT);
const { js, waitFor, click, typeInto, select, shot, text, visible, check, sleep } = ui;

const waitCounts = (want, what) => waitFor(`!!backup.dto && backup.dto.status === 'ready' && backup.dto.complete && !backup.dto.refreshing
  && backup.cardKey === state.selectedKey
  && Object.entries(${JSON.stringify(want)}).every(([k, v]) => backup.dto.categories.find((c) => c.code === k).files === v)`, 60000, what);
const disabled = (sel) => js(`document.querySelector(${JSON.stringify(sel)}).disabled`);
const countRow = (key) => text(`#clear-count-list li[data-count="${key}"] b`);
const keptKinds = () => js(`Object.fromEntries([...document.querySelectorAll('#clear-kept-list li')].map((li) => [li.dataset.kind, li.textContent]))`);
const previewReady = () => waitFor(`!!clearing.preview && document.querySelector('#clear-checking').classList.contains('hidden')`, 30000, '清卡预检');
const verifyIdle = () => waitFor(`!state.verifying && !!clearing.preview && !!clearing.preview.verify && document.querySelector('#clear-checking').classList.contains('hidden')`, 120000, '核实结束');
const noHOverflow = (sel) => js(`(() => { const s = document.querySelector(${JSON.stringify(sel)}); return s.scrollWidth <= s.clientWidth + 1; })()`);
const clickSeg = (name, value) => click(`input[name=${name}][value=${value}] + span`);

try {
  await ui.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');

  // 另做两份卡内容的拷贝备用（保留修改时间）。
  const pristine = path.join(WORK, 'pristine-card');
  fs.cpSync(CARD, pristine, { recursive: true, preserveTimestamps: true });

  await ui.nextPick(CARD);
  await click('#btn-add-manual');
  await waitCounts({ suspect_unverified: 2, suspect_differs: 1, new: 18 }, '首次对比结果');

  // ---------- 拷贝范围 ----------
  await waitFor(`/将拷贝 18 个文件/.test(document.querySelector('#scope-summary').textContent)`, 10000, '范围说明');
  check(await js(`document.querySelector('input[name=scope][value=new_only]').checked`), '默认是「只拷新素材」');
  check((await text('#scope-left')).includes('疑似已备份 3 个'), '说明哪些本次不拷');
  check(await visible('#scope-suspect-row') && !(await js(`document.querySelector('#scope-suspect').checked`)), '疑似默认不拷，可一键加入');
  const why = await text('#scope-suspect-why');
  check(why.includes('2 个内容未核实') && why.includes('1 个内容不一致'), '疑似单独列出并说明原因');
  await shot('scope-new-only', '#scope-box');
  await click('#scope-suspect');
  await waitFor(`/将拷贝 21 个文件/.test(document.querySelector('#scope-summary').textContent)`, 5000, '加入疑似');
  check(true, '一键加入疑似后拷 21 个');
  await click('#scope-suspect');
  await clickSeg('scope', 'all');
  await waitFor(`/全部素材/.test(document.querySelector('#scope-summary').textContent)`, 5000, '全部拷贝');
  check(!(await visible('#scope-suspect-row')), '全部拷贝时不用单独加入疑似');
  await clickSeg('scope', 'new_only');

  // ---------- 和分组一起用：分组只含要拷的文件，第二组设为本次不拷 ----------
  await clickSeg('copy-mode', 'multi');
  await waitFor(`grouping.status === 'ready' && !!grouping.view && grouping.view.class_revision === backup.dto.revision`, 30000, '分组');
  await select('#tz-select', '+08:00');
  await waitFor(`grouping.view.timezone.setting === '+08:00' && grouping.view.groups.length === 2`, 15000, '按 +08:00 分两组');
  check((await text('#group-totals')).includes('拷贝范围外 3 个') && (await js('grouping.view.totals.out_of_scope_files')) === 3, '分组只包含要拷的文件，其余记为不在本次范围');
  await click('#loose-all');
  await select('#loose-target', `group:${await js('grouping.view.groups[0].id')}`);
  await click('#loose-apply');
  await js('grouping.queue.then(() => true)');
  await waitFor(`grouping.view.totals.unassigned_files === 0`, 10000, '时间未知已指定');
  for (const [n, name] of [[1, 'DayOne'], [2, 'DayTwo']]) {
    await typeInto(`#group-list .group-card:nth-child(${n}) .group-name`, name);
    await waitFor(`document.querySelector('#group-list .group-card:nth-child(${n}) .group-path').textContent.endsWith('- ${name}')`, 10000, name);
  }
  await click('#group-list .group-card:nth-child(2) .group-skip');
  await js('grouping.queue.then(() => true)');
  const skippedFiles = await js('grouping.view.groups[1].files');
  const toCopy = await js('grouping.view.totals.copy_files');
  check(skippedFiles > 0 && toCopy === 18 - skippedFiles, `第二组 ${skippedFiles} 个本次不拷，拷 ${toCopy} 个`);
  await shot('scope-grouped', '#group-totals');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 10000, '可以开始');
  await click('#btn-start');
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 120000, '拷贝结果');
  check((await text('#result-title')).includes('校验全部通过'), '只拷新素材 + 分组：校验全部通过');
  check(!fs.existsSync(path.join(ROOT, '2026.11.28 - DayTwo')), '本次不拷的组没有建文件夹');
  check(listFiles(path.join(ROOT, '2026.11.27 - DayOne')).length === toCopy, `磁盘上实际拷的正好是界面显示的 ${toCopy} 个（范围在分组拷贝里生效）`);
  await waitCounts({ backed_up: toCopy, suspect_unverified: 2, suspect_differs: 1, new: skippedFiles }, '拷贝后对比');

  // ---------- 合成一条「选片里删掉的」记录（软件里到 P10 才会写） ----------
  const records = path.join(HOME, 'data', 'records');
  const line = fs.readFileSync(path.join(records, 'copied.jsonl'), 'utf8').trim().split('\n')
    .find((l) => JSON.parse(l).card.rel.endsWith('_DSC0003.JPG'));
  const culledRecord = JSON.parse(line);
  // card 里的纳秒时间戳超过 JS 数字的精度：原样截取文本，不能解析后再写回。
  const cardText = line.match(/"card":(\{[^}]*\})/)[1];
  // 先写记录再删文件：只写记录不会触发重新分类，删文件才触发。
  // P10（清卡审查 M1）起删除记录必须带齐算法、卡指纹、会话号，并与一条拷贝记录逐项一致，
  // 否则不能作清卡依据（只算「本地副本已经不在」）。这里照抄那条拷贝记录，和软件的删除流程
  // 写出来的一样（P12 回归时发现本走查还按 P5 的旧格式合成，补上）。
  const head = JSON.stringify({
    v: 1, at: new Date().toISOString(), root_key: culledRecord.local.root_key, rel: culledRecord.local.rel,
    full_hash: culledRecord.full_hash, alg: culledRecord.alg,
    card_fingerprint: culledRecord.card_fingerprint, session_id: culledRecord.session_id,
  });
  if (!culledRecord.alg || !culledRecord.card_fingerprint || !culledRecord.session_id) {
    throw new Error(`拷贝记录缺字段，合成不了删除记录：${line}`);
  }
  fs.appendFileSync(path.join(records, 'culled.jsonl'), `${head.slice(0, -1)},"card":${cardText}}\n`);
  fs.rmSync(culledRecord.local.path);
  await waitCounts({ backed_up: toCopy - 1, culled: 1 }, '删过的单独归类');
  check(await visible('#scope-culled-row') && !(await js(`document.querySelector('#scope-culled').checked`)), '删过的默认不拷回，可以选择拷回');

  // ---------- 清卡确认框：自动核实、各类数量、保留原因 ----------
  await click('#btn-clear');
  await waitFor(`!!state.verifying && !document.querySelector('#clear-verify-track').classList.contains('hidden')
    && /\\d+\\/\\d+ 个文件/.test(document.querySelector('#clear-verify-text').textContent)`, 30000, '自动核实进度');
  check(true, '打开清卡对话框后自动开始完整核实并显示进度');
  check(await disabled('#clear-confirm') && await visible('#clear-verify-cancel'), '核实期间不能确认清除，可以取消');
  check(await disabled('#btn-start'), '核实期间不能开始拷贝');
  await shot('verifying');
  await verifyIdle();
  await previewReady();
  check((await text('#verify-status')).includes('核实完成：通过 2 个，未通过 0 个') && !(await visible('#clear-verify')), '核实完成；全部通过后确认框不再提核实');
  check((await countRow('copied')).startsWith(`${toCopy - 1} 个`), `本次拷贝 ${toCopy - 1} 个`);
  check((await countRow('verified')).startsWith('2 个'), '之前备份、本次核实过 2 个');
  check((await countRow('culled')).startsWith('0 个'), '删过的没勾选时不计入');
  check((await text('#clear-count-title')).includes(`${toCopy + 1} 个`), `将清除 ${toCopy + 1} 个`);
  let kept = await keptKinds();
  check(kept.suspect_differs?.includes('1 个') && kept.group_skipped?.includes(`${skippedFiles} 个`) && kept.culled?.includes('1 个'),
    `保留原因分类可见：${Object.values(kept).join('；')}`);
  check((await text('#clear-kept-title')).includes(`${skippedFiles + 2} 个`), '保留总数');
  check(await visible('#clear-culled') && !(await js(`document.querySelector('#clear-culled-check').checked`)), '删过的要单独勾选');
  check((await text('#clear-culled-note')).includes('没有本地副本')
    && (await js(`document.querySelector('#clear-culled-note').dataset.code`)) === 'clear.culled.no_local_copy', '单独确认的说明写明电脑上没有副本');
  check((await text('#clear-final')).includes(`永久删除`) && (await text('#clear-final')).includes(`${toCopy + 1} 个`) && !(await disabled('#clear-confirm')), '删除模式可以确认');
  await shot('clear-breakdown');
  check(await noHOverflow('.clear-sheet'), '确认框没有横向溢出');

  // 格式化：文件夹来源直接说明原因。
  await click('input[name=clear-mode][value=format] + span');
  await waitFor(`/不支持格式化/.test(document.querySelector('#clear-refused').textContent)`, 10000, '格式化拒绝原因');
  check(await disabled('#clear-confirm'), '格式化不可用时不能确认并显示原因');
  await shot('clear-format-refused');
  await click('input[name=clear-mode][value=delete] + span');
  await previewReady();

  await click('#clear-culled-check');
  await waitFor(`!!clearing.preview && !!clearing.preview.breakdown && clearing.preview.breakdown.culled_included`, 10000, '勾选删过的');
  await previewReady();
  check((await countRow('culled')).startsWith('1 个'), '勾选后删过的计入');
  check((await text('#clear-count-title')).includes(`${toCopy + 2} 个`), `将清除变为 ${toCopy + 2} 个`);
  check((await text('#clear-final')).includes('没有本地副本'), '最终提示再次写明没有副本');
  kept = await keptKinds();
  check(!kept.culled, '勾选后不再列在保留里');
  await shot('clear-culled-ticked');

  // ---------- 真正删除：只删确认过的 ----------
  const before = listFiles(CARD);
  const localBefore = listFiles(ROOT);
  await click('#clear-confirm');
  await waitFor(`/清卡完成|清卡未完成/.test(document.querySelector('#result-title').textContent) && !document.querySelector('#result-box').classList.contains('hidden')`, 60000, '清卡结果');
  check((await text('#result-title')) === '清卡完成' && (await text('#result-summary')).includes(`已删除 ${toCopy + 2} 个文件`), `删除了 ${toCopy + 2} 个`);
  const left = listFiles(CARD);
  check(before.length - left.length === toCopy + 2, '卡上少的正好是确认框里的数量');
  check(left.includes('DCIM/104_FUJI/DSCF0001.JPG'), '内容不一致的疑似照片留在卡上');
  check(JSON.stringify(listFiles(ROOT)) === JSON.stringify(localBefore), '本地文件没有变化');
  await shot('clear-done', '#result-box');
  await click('#btn-new');

  // ---------- 全部已备份的卡：没有拷贝任务，核实后即可清卡 ----------
  const backedCard = path.join(WORK, 'backed-card');
  const cleared = before.filter((f) => !left.includes(f) && !f.endsWith('_DSC0003.JPG'));
  for (const rel of cleared) {
    fs.mkdirSync(path.dirname(onCard(backedCard, rel)), { recursive: true });
    fs.cpSync(onCard(pristine, rel), onCard(backedCard, rel), { preserveTimestamps: true });
  }
  await ui.nextPick(backedCard);
  await click('#btn-add-manual');
  await waitFor(`selectedCard() && selectedCard().root.endsWith('backed-card')`, 20000, '第二张卡');
  await clickSeg('copy-mode', 'single');
  await waitCounts({ new: 0, culled: 0, suspect_differs: 0 }, '整张卡都备份过');
  await typeInto('#project', 'Nothing');
  await waitFor(`document.querySelector('#start-guide').dataset.code === 'all_backed'`, 15000, '没有新素材');
  check(await disabled('#btn-start') && (await text('#scope-summary')).includes('均已备份'), '没有新素材时明确提示，不能开始');
  check(!fs.readdirSync(ROOT).some((n) => n.endsWith('- Nothing')), '没有创建任何文件夹');
  await shot('nothing-new', '#scope-box');

  // 打开清卡自动核实 → 取消 → 通过的保留 → 继续核实。
  await click('#btn-card-clear');
  await waitFor(`!!state.verifying && verification.dto && verification.dto.files_done >= 2`, 60000, '核实到一部分');
  await click('#clear-verify-cancel');
  await verifyIdle();
  await previewReady();
  check((await text('#verify-status')).includes('核实已取消') && (await text('#clear-verify-text')).includes('尚未核实'), '核实可以取消');
  const partial = await js('clearing.preview.breakdown.verified.files');
  check(partial >= 2 && partial < cleared.length, `取消后已通过的 ${partial} 个仍然有效`);
  await sleep(800);
  check(!(await js('!!state.verifying')) && await visible('#clear-verify-run'), '取消后不会自动重新开始，可以手动继续');
  await shot('verify-cancelled');
  await click('#clear-verify-run');
  await waitFor(`!!state.verifying`, 10000, '继续核实');
  await verifyIdle();
  await waitFor(`!!clearing.preview && !!clearing.preview.breakdown && clearing.preview.breakdown.verified.files === ${cleared.length}`, 60000, '全部核实完');
  check((await countRow('copied')).startsWith('0 个') && (await countRow('verified')).startsWith(`${cleared.length} 个`), `没有拷贝任务：核实过 ${cleared.length} 个即可清卡`);
  check(!(await disabled('#clear-confirm')), '核实完成后可以确认清除');
  await shot('all-backed-up');
  await click('#clear-cancel');
  await waitCounts({ backed_up: cleared.length, suspect_unverified: 0 }, '核实后都显示已备份');
  check((await text('#verify-status')).includes('核实完成'), '对比面板显示核实结果');

  // ---------- 核实发现内容不同：列出文件和原因，不进清除范围 ----------
  const bad = path.join(WORK, 'changed-card');
  fs.mkdirSync(path.join(bad, 'DCIM', '104_FUJI'), { recursive: true });
  const big = Buffer.alloc(300 * 1024, 7);
  fs.writeFileSync(path.join(bad, 'DCIM', '104_FUJI', 'BIG0001.BIN'), big);
  const flipped = Buffer.from(big);
  flipped[150 * 1024] ^= 0xff; // 只改正中间：快速指纹认不出来
  put('by hand/BIG0001.BIN', flipped);
  await ui.nextPick(bad);
  await click('#btn-add-manual');
  await waitFor(`selectedCard() && selectedCard().root.endsWith('changed-card')`, 20000, '第三张卡');
  await waitCounts({ suspect_unverified: 1, new: 0 }, '指纹一致');
  await click('#btn-verify');
  await waitFor(`!state.verifying && document.querySelectorAll('#verify-failures li').length === 1`, 60000, '核实失败列表');
  check((await text('#verify-failures')).includes('BIG0001.BIN') && (await text('#verify-failures')).includes('与卡内文件内容不同'), '核实按钮随时可点；没通过的列出原因');
  await waitCounts({ suspect_differs: 1, suspect_unverified: 0 }, '显示降为内容不一致');
  await shot('verify-failed', '#class-box');
  await click('#btn-card-clear');
  await previewReady();
  check((await keptKinds()).verify_failed?.includes('1 个') && await disabled('#clear-confirm'), '没通过核实的不能清除');
  check((await text('#clear-refused')).includes('没有已确认备份'), '说明没有可清除的内容');
  await shot('verify-failed-clear');
  await click('#clear-cancel');
  check(fs.existsSync(path.join(bad, 'DCIM', '104_FUJI', 'BIG0001.BIN')), '卡上文件还在');

  check(!(await text('#log')).includes('missing i18n key'), '运行日志里没有缺失的文案键');
  check(ui.pageErrors.length === 0, '界面没有脚本异常和控制台告警');
  console.log(`walk-clear 通过 ${ui.checkCount()} 项检查`);
  ui.close();
  process.exit(0);
} catch (e) {
  console.error(String(e.stack || e));
  for (const x of ui.pageErrors) console.error(x);
  try {
    console.error(await js(`JSON.stringify({ hint: document.querySelector('#start-hint').textContent,
      counts: backup.dto && backup.dto.categories && backup.dto.categories.map((c) => [c.code, c.files]),
      verifying: state.verifying, verify: verification.dto, refused: document.querySelector('#clear-refused').textContent,
      breakdown: clearing.preview && clearing.preview.breakdown })`));
    await shot('failure');
  } catch { /* 连接已断 */ }
  ui.close();
  process.exit(1);
}
