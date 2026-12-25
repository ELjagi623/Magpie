// 界面走查：通过 Chrome DevTools Protocol 驱动 CardCopy 的 WebView2，发送真实鼠标/键盘事件并截图。
// 唯一的替身是系统文件夹选择框（替换前端的 pickFolder），其余都走真实界面代码和后端。
//
// 运行方法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walkthrough
// （运行器负责生成虚拟卡、用独立的配置目录和 WebView2 用户数据目录启动程序、传参数。）
import fs from 'node:fs';
import path from 'node:path';

const PORT = process.env.CARDCOPY_WALK_PORT || '9333';
const HOME = process.env.CARDCOPY_WALK_HOME;
if (!HOME) throw new Error('请用 scripts\\run-walk.ps1 运行（需要独立的配置目录）');

// CARD2（可选）：位于非系统盘上的另一张虚拟卡，用于真正执行一次「删除素材文件」清卡。
const [OUT, CARD, ROOT, CARD2] = process.argv.slice(2);
fs.mkdirSync(OUT, { recursive: true });

const targets = await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json();
const ws = new WebSocket(targets.find((t) => t.type === 'page' && t.url.includes('tauri.localhost')).webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener('open', r, { once: true }));
let id = 0;
const pending = new Map();
/** 页面里的异常和 console 错误，失败时一并打印。 */
const pageErrors = [];
ws.addEventListener('message', (m) => {
  const msg = JSON.parse(m.data);
  if (msg.method === 'Runtime.exceptionThrown') {
    const d = msg.params.exceptionDetails;
    pageErrors.push(`异常：${d.exception?.description || d.text}`);
  } else if (msg.method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(msg.params.type)) {
    pageErrors.push(`console.${msg.params.type}：${msg.params.args.map((a) => a.value ?? a.description).join(' ')}`);
  }
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    msg.error ? reject(new Error(JSON.stringify(msg.error))) : resolve(msg.result);
  }
});
const send = (method, params = {}) => new Promise((resolve, reject) => {
  const mid = ++id;
  pending.set(mid, { resolve, reject });
  ws.send(JSON.stringify({ id: mid, method, params }));
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function js(expr) {
  const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(`JS 出错：${expr}\n${JSON.stringify(r.exceptionDetails)}`);
  return r.result.value;
}
async function waitFor(expr, ms = 60000, what = expr) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await js(expr)) return;
    await sleep(50);
  }
  throw new Error(`等待超时：${what}`);
}
async function click(selector) {
  const rect = await js(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
    if (!e) return null; e.scrollIntoView({block:'center'}); const r = e.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2, disabled: !!e.disabled }; })()`);
  if (!rect) throw new Error(`找不到元素 ${selector}`);
  if (rect.disabled) throw new Error(`元素被禁用，无法点击：${selector}`);
  for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
    await send('Input.dispatchMouseEvent', { type, x: rect.x, y: rect.y, button: 'left', clickCount: 1 });
  }
}
async function typeInto(selector, text) {
  await click(selector);
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'a', code: 'KeyA', modifiers: 2, windowsVirtualKeyCode: 65 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'a', code: 'KeyA', modifiers: 2, windowsVirtualKeyCode: 65 });
  await send('Input.insertText', { text });
}
let shotNo = 0;
async function shot(name) {
  const r = await send('Page.captureScreenshot', { format: 'png' });
  const file = path.join(OUT, `${String(++shotNo).padStart(2, '0')}-${name}.png`);
  fs.writeFileSync(file, Buffer.from(r.data, 'base64'));
  console.log(`截图 ${file}`);
}
const text = (sel) => js(`document.querySelector(${JSON.stringify(sel)}).textContent`);
const visible = (sel) => js(`!document.querySelector(${JSON.stringify(sel)}).classList.contains('hidden')`);
function check(cond, msg) {
  if (!cond) throw new Error(`检查失败：${msg}`);
  console.log(`✔ ${msg}`);
}

// 第二轮 P12：中英两种语言都能跑（运行器的 -Lang）。前端文字在页面里用 T() 取，和界面上的逐字一致；
// 后端文字（日志、拒绝原因、不拷贝原因）不在前端语言文件里，按语言写出两份。
const LANG = process.env.CARDCOPY_WALK_LANG || 'zh';
const L = (zh, en) => (LANG === 'en' ? en : zh);
/** 前端文案（页面里的 T）。没给的占位符原样留着（例如 `{size}`）。 */
const tr = (key, params = {}) => js(`T(${JSON.stringify(key)}, ${JSON.stringify(params)})`);
/** 前端文案的正则源码：给了的参数代入，其余占位符匹配任意文字。 */
async function trRe(key, params = {}) {
  const text = await tr(key, params);
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\\\{[A-Za-z0-9_]+\\\}/g, '.*?');
}
/** 页面里用的「文字匹配这个正则」表达式。 */
const matches = (selector, source) => `new RegExp(${JSON.stringify(source)}).test(document.querySelector(${JSON.stringify(selector)}).textContent)`;

// 帧间隔监视器：衡量界面是否卡顿。
async function startFrameMonitor() {
  await js(`window.__gaps = []; (() => { let last = performance.now();
    const f = (t) => { window.__gaps.push(t - last); last = t; if (window.__mon) requestAnimationFrame(f); };
    window.__mon = true; requestAnimationFrame(f); })()`);
}
async function stopFrameMonitor() {
  return js(`(() => { window.__mon = false; const g = window.__gaps.slice(1); g.sort((a,b)=>a-b);
    return { frames: g.length, max: Math.round(g[g.length-1]), p99: Math.round(g[Math.floor(g.length*0.99)]) }; })()`);
}

async function runCopyAndWait(label) {
  await startFrameMonitor();
  check(!(await visible('#result-box')), `${label}：开始前结果区是隐藏的`);
  await click('#btn-start');
  // 进度截图尽力而为：全部文件此前已校验时任务几毫秒就结束，进度区一闪而过。
  try {
    await waitFor(`/[1-9]\\d* \\/ /.test(document.querySelector('#progress-stats').textContent)
      && !document.querySelector('#progress-box').classList.contains('hidden')`, 3000, '进度数字更新');
    await shot(`${label}-progress`);
  } catch { /* 已经结束 */ }
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 300000, '结果出现');
  const frames = await stopFrameMonitor();
  console.log(`  帧统计：${JSON.stringify(frames)}`);
  await shot(`${label}-result`);
  return frames;
}

/** 等磁盘上出现某个文件（拷贝时临时文件转正后才会出现，所以一出现就是完整的）。 */
async function waitForFile(file, ms = 120000) {
  const end = Date.now() + ms;
  while (!fs.existsSync(file)) {
    if (Date.now() > end) throw new Error(`等待超时：文件 ${file}`);
    await sleep(5);
  }
}
const listFiles = (dir) => fs.readdirSync(dir, { recursive: true, withFileTypes: true })
  .filter((e) => e.isFile()).map((e) => path.relative(dir, path.join(e.parentPath ?? e.path, e.name)).replaceAll('\\', '/')).sort();
/** 数据目录里全部校验清单。 */
const manifests = () => listFiles(path.join(HOME, 'data', 'manifests'))
  .map((rel) => JSON.parse(fs.readFileSync(path.join(HOME, 'data', 'manifests', rel), 'utf8')).session);
const softwareFiles = (dir) => listFiles(dir).filter((f) => /manifest\.json|\.cardcopy|quarantine|journal/i.test(f));

// 替换系统文件夹选择框（只有这一步不走原生对话框）。
async function nextPick(p) {
  await js(`window.pickFolder = async () => ${JSON.stringify(p)}`);
}

try {
  await send('Page.enable');
  await send('Runtime.enable');
  // 运行器看到的页面地址可能还是「正在导航中」的目标地址，当前文档仍是 about:blank；这时重载会
  // 重载 about:blank 并取消导航（界面一直空白）。所以先等第一次加载和初始化完成，再空闲一会儿
  // 让进行中的后端调用返回（否则重载打断它们会产生告警），然后重载。重载前那一页的消息丢掉：
  // 启动阶段真正的错误在重载后会再次出现。
  await waitFor(`location.href.includes('tauri.localhost') && document.readyState === 'complete'
    && typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 60000, '首次加载界面');
  await sleep(800);
  pageErrors.length = 0;
  await send('Page.reload');
  await sleep(1500);
  await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 60000, '界面初始化');

  // 1. 首次运行：要求选择存储根目录
  check(await visible('#first-run'), '首次运行弹出「选择存储根目录」');
  await shot('first-run');
  await nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  check((await text('#root-path')) === ROOT, '存储根目录已显示');

  // 2. 手动添加：系统盘上的文件夹 → 只作一次性来源
  await nextPick(CARD);
  await click('#btn-add-manual');
  await waitFor(`(() => { const c = selectedCard(); return !!c && c.file_count != null
    && document.querySelector('#card-list').textContent.includes(T('card.files', { count: c.file_count, size: bytes(c.files_bytes) })); })()`, 20000, '卡内文件统计完成');
  check(await visible('#card-info'), '卡信息面板显示');
  check((await text('#notice-text')).includes(L('仅作为本次来源', 'used as a source this time only')), '系统盘上的文件夹提示为一次性来源，不记住');
  check((await text('#card-details')).includes(L('手动指定（仅本次）', 'Added manually (this time only)')), '卡信息显示识别依据为一次性手动指定');
  await shot('card-added');

  // 2b. 扫描预览：开始前看到不拷什么、哪些认不出（第二轮 P2）
  await waitFor(matches('#scan-summary', await trRe('scan.summary')), 20000, '扫描预览');
  const cardAll = listFiles(CARD).filter((f) => !f.startsWith('System Volume Information/'));
  const copyable = cardAll.filter((f) => f !== 'FFDB/FFXFER.DAT' && f !== 'NIKON001.DSC');
  check(await js(matches('#scan-summary', await trRe('scan.summary', { count: copyable.length }))), `扫描预览：默认拷贝 ${copyable.length} 个文件（含认不出的）`);
  check((await text('#card-details')).includes(String(copyable.length)), '卡信息的文件数只算会拷贝的');
  check(await visible('#unknown-box') && (await text('#unknown-list')).includes('README.TXT'), '认不出的文件醒目列出');
  check(await js(`document.querySelector('input[name=unknown][value=copy]').checked`), '认不出的文件默认一起拷贝');
  await js(`document.querySelector('#scan-excluded').open = true`);
  const excludedText = await text('#scan-excluded-list');
  check(excludedText.includes('FFDB/FFXFER.DAT') && excludedText.includes('NIKON001.DSC') && excludedText.includes(L('富士相机数据文件', 'Fujifilm camera data file')),
    '开始前能查看不拷贝的相机管理文件及原因');
  await click('input[name=unknown][value=skip]');
  check(await js(matches('#scan-summary', await trRe('scan.summary', { count: copyable.length - 1 }))), '选「本次不拷」后数量随之减少');
  await shot('scan-preview');
  await click('input[name=unknown][value=copy]');

  // 3. 输入项目名，看路径预览
  check(await js(`document.querySelector('#btn-start').disabled`), '未输入项目名时「开始拷贝」不可点');
  await typeInto('#project', 'Dt/Walk:*');
  await sleep(400);
  const today = await js(`document.querySelector('#date').value`);
  const [y, m, d] = today.split('-').map(Number);
  const expected = `${ROOT}\\${y}.${m}.${d} - DtWalk`;
  check((await text('#preview')) === expected, `路径预览为 ${expected}（非法字符已过滤，月日不补零）`);
  await typeInto('#project', 'Dt.Walk');
  await sleep(400);
  await shot('form-ready');

  // 4. 第一次拷贝
  const ALL_OK = await tr('result.all_verified');
  let frames = await runCopyAndWait('copy1');
  check((await text('#result-title')).includes(ALL_OK), '第一次拷贝：校验全部通过');
  check(frames.max < 500, `拷贝/校验期间界面最长一帧 ${frames.max}ms（<500ms，不卡顿）`);
  const logText = await text('#log');
  check(logText.includes(L('校验全部通过', 'Verification passed')) && logText.includes(L('开始拷贝', 'Copy started')), '底部日志面板实时显示关键步骤');
  const firstDir = path.join(ROOT, `${y}.${m}.${d} - Dt.Walk`);
  const firstFiles = listFiles(firstDir);
  check(firstFiles.includes('README.TXT') && !firstFiles.some((f) => f.startsWith('FFDB/') || f === 'NIKON001.DSC'),
    '项目文件夹里没有相机管理文件，认不出的文件按默认拷贝了');
  check(softwareFiles(firstDir).length === 0 && firstFiles.length === copyable.length,
    '项目文件夹里没有任何软件文件');
  check(manifests().some((s) => s.targets[0].path === firstDir && s.excluded.some((x) => x.source === 'NIKON001.DSC')),
    '校验清单保存在数据目录里，记录了不拷贝的项');
  check(await visible('#btn-manifest'), '结果区有「查看校验清单」');
  await js(`document.querySelector('#result-excluded').open = true`);
  const resultExcluded = await text('#result-excluded-list');
  check(resultExcluded.includes('FFDB/FFXFER.DAT') && resultExcluded.includes('NIKON001.DSC') && resultExcluded.includes('System Volume Information/'),
    '结束后能查看本次没有拷贝的文件及原因');
  check(logText.includes('FFDB/FFXFER.DAT') && logText.includes('NIKON001.DSC'), '日志里记录了不拷贝的文件');
  await shot('result-excluded');

  // 4b. 清卡护栏：系统盘上的文件夹来源不允许清除，也不能格式化（阶段 4）
  check(await visible('#btn-clear'), '校验通过后出现「清卡」按钮');
  await click('#btn-clear');
  await waitFor(`document.querySelector('#clear-refused').textContent.length > 0`, 5000, '清卡预检');
  check((await text('#clear-refused')).includes(L('系统盘', 'system drive')), '系统盘上的来源：拒绝清卡');
  check(await js(`document.querySelector('#clear-confirm').disabled`), '被拒绝时「确认清除」不可点');
  await shot('clear-refused-system');
  await click('input[name=clear-mode][value=format]');
  await waitFor(`document.querySelector('#clear-refused').textContent.includes(${JSON.stringify(L('格式化', 'cannot be formatted'))})`, 5000, '格式化预检');
  check((await text('#clear-refused')).includes(L('不支持格式化', 'cannot be formatted')), '文件夹来源：拒绝格式化');
  await click('#clear-cancel');

  // 5. 同名文件夹：必须选择处理方式
  await click('#btn-new');
  await sleep(400);
  check(await visible('#exists-box'), '同名文件夹已存在时出现选择框');
  check(await js(`document.querySelector('#btn-start').disabled`), '未选择处理方式前不能开始');
  await click('input[name=exists][value=rename]');
  await sleep(100);
  check(await js(`document.activeElement.id === 'project'`), '选「换个名字」后焦点回到项目名');
  check(await js(`document.querySelector('#btn-start').disabled`), '选「换个名字」时仍不能开始');
  await click('input[name=exists][value=append]');
  await sleep(100);
  await shot('exists-append');
  // 第二轮 P5：默认「只拷新素材」，刚拷过的这张卡没有新素材，要再拷一遍得选「全部拷贝」。
  await waitFor(`document.querySelector('#start-guide').dataset.code === 'all_backed'`, 20000, '没有新素材的提示');
  check(await js(`document.querySelector('#btn-start').disabled`), '默认只拷新素材：没有新素材时不能开始');
  await click('input[name=scope][value=all]');
  await runCopyAndWait('copy2-append');
  check((await text('#result-summary')).includes(await tr('result.tile.already')), '追加同一张卡：全部识别为此前已校验，不重复拷贝');

  // 6. 取消：删掉这次拷的文件，回到设置界面；之后能从头再拷
  await click('#btn-new');
  await typeInto('#project', 'CancelTest');
  await sleep(400);
  await startFrameMonitor();
  await click('#btn-start');
  await waitFor(`document.querySelector('#progress-title').textContent.includes(T('progress.phase.copying')) && /[1-9]\\d* \\/ /.test(document.querySelector('#progress-stats').textContent)`, 30000, '开始拷贝');
  await click('#btn-cancel');
  await waitFor(`!document.querySelector('#cancel-confirm').disabled`, 10000, '取消确认框数好了文件');
  await shot('cancel-confirm');
  await click('#cancel-confirm');
  await waitFor(`!state.running && document.querySelector('#job-view').classList.contains('hidden')`, 30000, '取消后回到设置界面');
  await stopFrameMonitor();
  check(!fs.existsSync(path.join(ROOT, `${y}.${m}.${d} - CancelTest`)), '取消后这次新建的项目文件夹删掉了');
  check(await js(`document.querySelector('#project').value === 'CancelTest'`), '取消后项目名还在');
  await shot('cancelled');
  await sleep(400);
  await runCopyAndWait('copy-after-cancel');
  check((await text('#result-title')).includes(ALL_OK), '取消后能从头再拷');

  // 7. 校验失败 → 「重新拷贝这些文件」
  await click('#btn-new');
  await typeInto('#project', 'VerifyFail');
  await sleep(400);
  const victim = path.join(ROOT, `${y}.${m}.${d} - VerifyFail`, 'PRIVATE', 'M4ROOT', 'MEDIAPRO.XML');
  await startFrameMonitor();
  await click('#btn-start');
  // 不依赖抓到「校验中」画面（小文件的校验可能几十毫秒就结束）：等这个文件拷完转正就改坏它。
  // MEDIAPRO.XML 最后一批拷贝；调试构建里校验开始前还会停一下（运行器设置），一定赶在读它之前。
  await waitForFile(victim);
  const buf = fs.readFileSync(victim); buf[10] ^= 0xff; fs.writeFileSync(victim, buf); // 模拟写盘出错
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 120000, '结果');
  await stopFrameMonitor();
  check(await js(matches('#result-title', await trRe('result.verify_failed'))), '校验失败被检出并显示');
  check((await text('#result-failures')).includes('MEDIAPRO.XML'), '失败文件清单列出了被篡改的文件');
  check(await visible('#btn-retry'), '出现「重新拷贝这些文件」按钮');
  check(!(await visible('#btn-clear')), '校验未通过时没有「清卡」按钮');
  await shot('verify-failed');
  // 等表单刷新出同名提示后再点，确认结果区不会被挤走。
  await waitFor(`!document.querySelector('#exists-box').classList.contains('hidden')`, 5000, '表单刷新');
  await click('#btn-retry');
  await waitFor(`document.querySelector('#result-title').textContent.includes(T('result.all_verified'))`, 120000, '重拷结果');
  check((await text('#result-title')).includes(ALL_OK), '重新拷贝后校验全部通过');
  const failDir = path.dirname(path.dirname(path.dirname(victim)));
  check(softwareFiles(failDir).length === 0 && listFiles(failDir).length === copyable.length,
    '重拷后项目文件夹里没有隔离的坏文件或其它软件文件');
  check(listFiles(path.join(HOME, 'data', 'quarantine')).some((f) => f.endsWith('PRIVATE/M4ROOT/MEDIAPRO.XML')),
    '坏文件隔离在数据目录里');
  await shot('retry-ok');

  // 7b. 认不出的文件选「本次不拷」
  await click('#btn-new');
  await typeInto('#project', 'SkipTest');
  await sleep(400);
  await click('input[name=unknown][value=skip]');
  await runCopyAndWait('skip-unknown');
  const skipDir = path.join(ROOT, `${y}.${m}.${d} - SkipTest`);
  check((await text('#result-title')).includes(ALL_OK) && !fs.existsSync(path.join(skipDir, 'README.TXT')),
    '选「本次不拷」后认不出的文件没有拷贝');
  check((await text('#result-excluded-list')).includes(L('已设为不拷贝', 'Unrecognized file, skipped')), '结果里写明是你选择不拷的');
  await click('input[name=unknown][value=copy]');

  // 8. 设置页：校验、保存、持久化、新设置生效（阶段 3）
  await click('#btn-new');
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
  check((await js(`document.querySelectorAll('#set-rules tr').length`)) === 5, '设置页列出 5 条默认识别规则');
  check((await js(`document.querySelector('#set-hash').value`)) === 'blake3', '默认哈希算法为 BLAKE3');
  await shot('settings-open');

  await click('#set-rule-add');
  const lastRow = `#set-rules tr:last-child`;
  await typeInto(`${lastRow} td:nth-child(2) input`, 'XYZ 相机');
  await typeInto(`${lastRow} td:nth-child(3) input`, '../XYZCAM');
  await click('#set-save');
  await waitFor(`document.querySelector('#set-error').textContent.length > 0`, 5000, '显示校验错误');
  check(await visible('#settings'), '规则路径非法时不保存、设置页不关闭');
  await shot('settings-invalid');

  await typeInto(`${lastRow} td:nth-child(3) input`, '\\XYZCAM\\');
  await click('input[name=set-layout][value=flat]');
  await js(`(() => { const s = document.querySelector('#set-hash'); s.value = 'xxh3'; s.dispatchEvent(new Event('change')); })()`);
  await click('#set-save');
  await waitFor(`document.querySelector('#settings').classList.contains('hidden')`, 5000, '保存后关闭');
  check((await text('#notice-text')).includes(await tr('settings.saved')), '提示设置已保存');

  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页再次打开');
  check(await js(`document.querySelector('input[name=set-layout][value=flat]').checked`), '布局「平铺」已保存');
  check((await js(`document.querySelector('#set-hash').value`)) === 'xxh3', '哈希算法 XXH3 已保存');
  check((await js(`document.querySelector('${lastRow} td:nth-child(3) input').value`)) === 'XYZCAM', '新规则已保存，路径已规范化');
  await click('#set-cancel');

  // 平铺布局用于下一次拷贝
  await typeInto('#project', 'FlatTest');
  await sleep(400);
  await runCopyAndWait('flat');
  check((await text('#result-title')).includes(ALL_OK), '平铺布局 + XXH3 拷贝校验全部通过');
  const flatDir = path.join(ROOT, `${y}.${m}.${d} - FlatTest`);
  check(fs.existsSync(path.join(flatDir, 'DSC00001.ARW')) && fs.existsSync(path.join(flatDir, 'C0001.MP4')), '文件平铺在项目文件夹根目录');
  const flatSession = manifests().find((s) => s.targets[0].path === flatDir);
  check(flatSession && flatSession.hash_algorithm === 'xxh3' && flatSession.layout === 'flat', '校验清单记录了 xxh3 与 flat');
  check(softwareFiles(flatDir).length === 0, '平铺的项目文件夹里没有 manifest.json 和 .cardcopy');

  // 已记住的卡：两步确认移除（测试配置中预置了一张不存在的卡）
  await click('#btn-new');
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
  check((await text('#set-known')).includes('TESTCARD') && (await text('#set-known')).includes('1234-5678'), '列出已记住的卡');
  await click('#set-known button');
  check((await text('#set-known button')) === await tr('settings.known.remove_confirm'), '第一次点击只要求确认');
  await click('#set-known button');
  await waitFor(`document.querySelectorAll('#set-known tr').length === 0`, 5000, '已移除');
  check(await visible('#set-known-empty'), '移除后显示「还没有手动添加过素材卡」');
  await click('#set-rule-reset');
  await click('input[name=set-layout][value=preserve_structure]');
  await click('#set-save');
  await waitFor(`document.querySelector('#settings').classList.contains('hidden')`, 5000, '保存后关闭');
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
  check((await js(`document.querySelectorAll('#set-rules tr').length`)) === 5, '恢复默认规则已保存');
  check((await js(`document.querySelectorAll('#set-known tr').length`)) === 0, '移除的卡没有回来');
  await shot('settings-final');
  // 相机管理文件规则与拷贝记录（第二轮 P2）
  check((await js(`document.querySelectorAll('#set-mgmt tr').length`)) === 6, '设置页列出 6 条相机管理文件规则');
  check((await js(`document.querySelectorAll('#set-mgmt .unverified').length`)) === 4, '其中 4 条标为未经真实卡验证');
  await waitFor(`document.querySelectorAll('#set-sessions li').length > 0`, 5000, '拷贝记录');
  check((await text('#set-sessions')).includes('FlatTest') && (await text('#set-sessions')).includes(await tr('settings.records.reveal')), '列出拷贝记录并可定位清单');
  await click('#set-mgmt-add');
  await typeInto('#set-mgmt tr:last-child input[type=text]', '*');
  await click('#set-save');
  await waitFor(`document.querySelector('#set-error').textContent.length > 0`, 5000, '显示规则错误');
  check(await visible('#settings'), '范围太大的管理规则不能保存');
  await js(`document.querySelector('#set-mgmt').scrollIntoView()`);
  await shot('settings-management');
  await click('#set-cancel');

  // 9. 真正清卡一次：非系统盘上的文件夹来源，删除已校验的素材文件（阶段 4）
  if (CARD2) {
    const cardFilesBefore = listFiles(CARD2);
    await click('#btn-new');
    await nextPick(CARD2);
    await click('#btn-add-manual');
    await waitFor(`selectedCard() && selectedCard().root.endsWith('uitest-card') && selectedCard().file_count != null`, 20000, '第二张卡统计完成');
    await typeInto('#project', 'ClearTest');
    await sleep(400);
    // 这张卡和第一张内容相同（都备份过）：选「全部拷贝」。
    await click('input[name=scope][value=all]');
    await sleep(400);
    await runCopyAndWait('clear-copy');
    check((await text('#result-title')).includes(ALL_OK), '第二张卡拷贝校验通过');
    await click('#btn-clear');
    const copied = cardFilesBefore.length - 2; // 系统目录里的 1 个文件和 1 个相机管理文件不拷贝
    await waitFor(matches('#clear-final', await trRe('clear.final.delete', { count: copied })), 5000, '清卡预检通过');
    check(await js(matches('#clear-final', await trRe('clear.final.delete', { count: copied }))), `确认框写明将清除 ${copied} 个文件`);
    check(!(await js(`document.querySelector('#clear-confirm').disabled`)), '安全检查通过，「确认清除」可点');
    await shot('clear-confirm');
    await click('#clear-confirm');
    await waitFor(`['clear.result.done', 'clear.result.partly', 'clear.result.unfinished'].some((k) => document.querySelector('#result-title').textContent.includes(T(k)))
      && !document.querySelector('#result-box').classList.contains('hidden')`, 60000, '清卡结果');
    check((await text('#result-title')) === await tr('clear.result.done'), '清卡完成');
    check(await js(matches('#result-summary', await trRe('clear.result.deleted', { count: copied }))), `删除了 ${copied} 个文件`);
    const left = listFiles(CARD2);
    check(left.length === 2 && left[0] === 'FFDB/FFXFER.DAT' && left[1].startsWith('System Volume Information/'),
      '卡上只剩没拷贝的相机管理文件和系统文件');
    check(fs.existsSync(path.join(CARD2, 'DCIM', '100TEST')), '目录结构保留');
    const copyDir = path.join(ROOT, `${y}.${m}.${d} - ClearTest`);
    check(fs.existsSync(path.join(copyDir, '100TEST', 'DSC00001.ARW')), '拷贝出的文件完好');
    check(!(await visible('#btn-eject')), '文件夹来源不显示「安全弹出」');
    check(!(await visible('#btn-clear')), '清卡后不能用同一次拷贝再清一次');
    await shot('clear-done');
  }

  check(!(await text('#log')).includes('missing i18n key'), '运行日志里没有缺失的文案键');
  check(pageErrors.length === 0, `页面没有异常和控制台错误${pageErrors.length ? '：' + pageErrors.join(' | ') : ''}`);
  console.log('全部场景通过');
} catch (e) {
  console.error(String(e.stack || e));
  for (const line of pageErrors) console.error(line);
  console.error(await js(`JSON.stringify({ href: location.href, ready: document.readyState, body: document.body && document.body.innerText.slice(0, 300) })`).catch(String));
  await shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  ws.close();
}
