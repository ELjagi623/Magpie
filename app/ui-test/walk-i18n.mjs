// P12 验收 4–6（R17.1–R17.4）：按当前语言（运行器的 -Lang）把界面走一遍，在每个状态收集看得见的
// 文字（可见元素的文字、按钮的 title / aria-label、输入框的 placeholder、下拉选项、对话框、提示条、
// 日志面板），核对：
//   en —— 去掉用户数据和白名单后不含汉字和全角标点；
//   zh —— 去掉用户数据和白名单（品牌、技术名词、单位、按键名）后不剩英文词（2 个字母以上）；
// 并核对随包字体（Albert Sans、Noto Sans SC 可用；英文界面里含中文的项目名实际用 Noto Sans SC 显示）
// 和整个过程没有非本地网络请求。白名单在 app/ui-test/i18n-whitelist.json。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-i18n -Lang en|zh
//
// 覆盖的状态见 i18n-states.mjs（拷卡、扫描预览、分组、备份对比与拷贝范围、进度、结果、完整核实、
// 清卡确认与拒绝、选片网格 / 列表 / 大图、筛选、全屏、打标、DNG 确认、同步预览、删除确认、失焦筛查、
// 设置、预设管理、典型错误）。清卡、删除只打开确认框看文字后取消，不执行。
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { connect } from './cdp.mjs';
import { driveStates, walkPaths, watchdog } from './i18n-states.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, '..', '..');
const LANG = process.env.CARDCOPY_WALK_LANG || 'zh';
const p = walkPaths();
const WL = JSON.parse(fs.readFileSync(path.join(HERE, 'i18n-whitelist.json'), 'utf8'));
const started = Date.now();

const dog = watchdog();
const ui = await connect(p.OUT);
const { js, waitFor, send, sleep, pageErrors } = ui;

// ---------- 网络请求：从这里开始全部记下（重载一次，字体和脚本的请求也算在内） ----------
const requests = [];
ui.on('Network.requestWillBeSent', (e) => requests.push(e.request.url));
await send('Network.enable');
await send('Page.reload');
await sleep(1500);
await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 60000, '界面初始化');
pageErrors.length = 0;

/** 页面里：收集看得见的文字，每条带所在元素的简短路径。 */
const COLLECT = `(() => {
  const out = [];
  const desc = (el) => {
    const parts = [];
    for (let e = el; e && e !== document.body && parts.length < 4; e = e.parentElement) {
      let s = e.tagName.toLowerCase();
      if (e.id) { parts.unshift(s + '#' + e.id); break; }
      if (e.classList.length) s += '.' + [...e.classList].slice(0, 2).join('.');
      parts.unshift(s);
    }
    return parts.join(' > ');
  };
  const walk = (node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      const t = node.textContent.replace(/\\s+/g, ' ').trim();
      if (t) out.push({ text: t, where: desc(node.parentElement) });
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE || node.tagName === 'SCRIPT' || node.tagName === 'STYLE') return;
    const cs = getComputedStyle(node);
    if (cs.display === 'none' || cs.visibility === 'hidden') return;
    // 收起的 <details> 里的内容、隐藏的元素没有布局框。
    if (node.getClientRects().length === 0 && cs.display !== 'contents') return;
    for (const a of ['title', 'aria-label', 'placeholder', 'alt']) {
      const v = node.getAttribute(a);
      if (v && v.trim()) out.push({ text: v.trim(), where: desc(node) + '[' + a + ']' });
    }
    if (node.tagName === 'SELECT') {
      for (const o of node.options) if (o.textContent.trim()) out.push({ text: o.textContent.trim(), where: desc(node) + ' > option' });
      return;
    }
    if (node.tagName === 'INPUT' && ['button', 'submit', 'reset'].includes(node.type) && node.value) out.push({ text: node.value, where: desc(node) });
    for (const c of node.childNodes) walk(c);
  };
  walk(document.body);
  out.push({ text: document.title, where: 'document.title' });
  return out;
})()`;

/** 页面里：照片和卡里读出的用户数据（文件名、相机、镜头、卡名、组名）。 */
const PAGE_DATA = `(async () => {
  const out = [];
  const add = (v) => { if (typeof v === 'string' && v.trim().length > 1) out.push(v.trim()); };
  if (typeof cull !== 'undefined' && cull.entries) for (const e of cull.entries.values()) { add(e.name); add(e.path); add(e.camera); add(e.lens); }
  if (typeof grouping !== 'undefined' && grouping.view) {
    for (const c of grouping.view.cameras || []) add(c.label);
    for (const g of grouping.view.groups || []) { add(g.name); for (const c of g.cameras || []) add(c); }
  }
  if (typeof state !== 'undefined') for (const c of state.cards || []) { add(c.label); add(c.root); }
  if (typeof storageUi !== 'undefined' && storageUi.dto) for (const x of storageUi.dto.presets || []) { add(x.name); add(x.path); }
  try { for (const k of (await api.getSettings()).known_cards || []) add(k.label); } catch (e) { /* 没取到就算了 */ }
  return out;
})()`;

const seen = new Map(); // text + where → { text, where, states }
const pageData = new Set();
const results = [];
const record = (ok, what, detail = '') => {
  results.push({ ok, what, detail });
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${what}${detail ? '：' + detail : ''}`);
};
let fontChecked = false;

async function at(name, opts = {}) {
  const items = await js(COLLECT);
  for (const it of items) {
    const key = `${it.text}\u0000${it.where}`;
    if (!seen.has(key)) seen.set(key, { ...it, states: new Set() });
    seen.get(key).states.add(name);
  }
  for (const v of await js(PAGE_DATA)) pageData.add(v);
  console.log(`  状态 ${name}：${items.length} 段文字`);
  if (!opts.transient) await ui.shot(`${LANG}-${name}`);
  if (opts.hanProject) await fontChecks();
  // 安全文案（B6 F1）：清卡确认框的红字写明删除后无法恢复，两种语言都要有。
  if (name === 'clear-confirm') {
    const final = await js(`document.querySelector('#clear-final').textContent`);
    const want = LANG === 'en' ? /cannot be recovered/ : /无法恢复/;
    record(want.test(final), `清卡确认框红字写明「无法恢复」（${LANG}）`, final);
  }
}

// ---------- 字体（R17.2、R17.3） ----------
async function fontChecks() {
  fontChecked = true;
  const name = '校园运动会';
  await js(`document.fonts.ready.then(() => true)`);
  await js(`document.fonts.load('16px "Noto Sans SC"', ${JSON.stringify(name)}).then(() => true)`);
  await sleep(300);
  record(await js(`document.fonts.check('16px "Albert Sans"')`), `document.fonts.check('16px "Albert Sans"') 为真`);
  record(await js(`document.fonts.check('16px "Noto Sans SC"')`), `document.fonts.check('16px "Noto Sans SC"') 为真`);
  record(await js(`document.fonts.check('16px "Noto Sans SC"', ${JSON.stringify(name)})`), `document.fonts.check('16px "Noto Sans SC"', 项目名里的汉字) 为真`);
  await send('DOM.enable');
  await send('CSS.enable');
  const fontsOf = async (selector) => {
    const doc = await send('DOM.getDocument', { depth: 0 });
    const node = await send('DOM.querySelector', { nodeId: doc.root.nodeId, selector });
    return (await send('CSS.getPlatformFontsForNode', { nodeId: node.nodeId })).fonts;
  };
  const shownName = await js(`document.querySelector('#preview').textContent`);
  const preview = await fontsOf('#preview');
  const noto = preview.some((f) => /Noto Sans SC/i.test(f.familyName) && f.isCustomFont);
  record(shownName.includes(name) && noto, `含中文的项目名（${LANG} 界面，目标路径 #preview）实际用随包的 Noto Sans SC 显示`,
    `${shownName} → ${preview.map((f) => `${f.familyName}${f.isCustomFont ? '（随包）' : ''}×${f.glyphCount}`).join('、')}`);
  if (LANG === 'en') {
    const label = await fontsOf('#btn-start');
    record(label.some((f) => /Albert Sans/i.test(f.familyName) && f.isCustomFont), '英文按钮文字实际用随包的 Albert Sans 显示',
      label.map((f) => f.familyName).join('、'));
  } else {
    const label = await fontsOf('#btn-start');
    record(label.some((f) => /Noto Sans SC/i.test(f.familyName) && f.isCustomFont), '中文按钮文字实际用随包的 Noto Sans SC 显示',
      label.map((f) => f.familyName).join('、'));
  }
}

// ---------- 用户数据（动态白名单） ----------
function listTree(dir) {
  const out = [];
  if (!dir || !fs.existsSync(dir)) return out;
  for (const e of fs.readdirSync(dir, { recursive: true, withFileTypes: true })) {
    const full = path.join(e.parentPath ?? e.path, e.name);
    const rel = path.relative(dir, full);
    out.push(e.name, rel, rel.replaceAll('\\', '/'));
  }
  return out;
}
function userData() {
  const set = new Set([...pageData]);
  for (const v of [p.ROOT, p.CARD, p.CARD2, p.GROUP, p.HOME, path.dirname(p.ROOT), os.tmpdir(), os.homedir(), REPO,
    os.userInfo().username, path.basename(p.ROOT), path.basename(p.CARD), path.basename(p.GROUP), path.basename(p.CARD2 || ''),
    '校园运动会 Han', 'I18nWalk', 'Studio A', 'Test camera', '../BAD', '***']) if (v && v.length > 1) set.add(v);
  for (const d of [p.CARD, p.GROUP, p.ROOT]) for (const v of listTree(d)) if (v.length > 1) set.add(v);
  // 路径的各级前缀（界面上可能只显示上一级目录）。
  for (const v of [...set]) if (/^[A-Za-z]:\\/.test(v)) { let d = v; while (path.dirname(d) !== d) { d = path.dirname(d); set.add(d); } }
  return [...set].filter((v) => v.length > 1 && !/^[A-Za-z]:\\?$/.test(v)).sort((a, b) => b.length - a.length);
}

const strip = (text, list) => { let t = text; for (const v of list) if (t.includes(v)) t = t.split(v).join(' '); return t; };
const HAN = /[\p{Script=Han}　-〿！-～]/u;

const known = (WL.knownIssues || []).filter((k) => k.lang === LANG && k.regex).map((k) => ({ ...k, re: new RegExp(k.regex) }));
/** 以盘符开头的整段文字是路径（可能中间省略显示）：用户数据。 */
const isPath = (text) => /^[A-Za-z]:\\/.test(text);
/** 去掉已知路径后剩下的「\xxx\yyy」路径尾部。 */
const PATH_TAIL = /\\[^\s，。；：、（）()«»"]+/g;

/** 返回 { violations, knownHits }：knownHits 是 knownIssues 里登记过、已报告给后端的问题。 */
function languageCheck(items) {
  const data = userData();
  const violations = [];
  const knownHits = [];
  const words = new Set(WL.zh.words.map((w) => w.text));
  for (const it of items) {
    if (isPath(it.text)) continue;
    let left = strip(it.text, data).replace(PATH_TAIL, ' ');
    let bad;
    if (LANG === 'en') {
      left = strip(left, WL.en.strings.map((s) => s.text));
      bad = [...left.matchAll(new RegExp(HAN.source + '+', 'gu'))].map((m) => m[0]);
    } else {
      for (const x of WL.zh.patterns) left = left.replace(new RegExp(x.regex, 'g'), ' ');
      bad = (left.match(/[A-Za-z][A-Za-z0-9]*(?:[-'’][A-Za-z0-9]+)*/g) || [])
        .filter((w) => /[A-Za-z].*[A-Za-z]/.test(w) && !words.has(w));
    }
    if (!bad.length) continue;
    const k = known.find((x) => x.re.test(it.text));
    (k ? knownHits : violations).push({ ...it, left: bad.join(' '), known: k });
  }
  return { violations, knownHits };
}

/** 检查器自检：放一段该被抓到的文字和一段藏起来的，确认前者被抓到、后者不算。 */
async function selfTest() {
  const bad = LANG === 'en' ? '测试文字' : 'Leftover english prompt';
  await js(`(() => { const a = document.createElement('span'); a.id = '__probe_shown'; a.textContent = ${JSON.stringify(bad)};
    const b = document.createElement('span'); b.id = '__probe_hidden'; b.className = 'hidden'; b.textContent = ${JSON.stringify(bad + ' hidden')};
    document.querySelector('.main-head').append(a, b); return true; })()`);
  const items = (await js(COLLECT)).filter((x) => x.where.includes('__probe'));
  await js(`document.querySelector('#__probe_shown').remove(); document.querySelector('#__probe_hidden').remove(); true`);
  const { violations } = languageCheck(items);
  record(violations.length === 1 && violations[0].where.includes('__probe_shown'), '检查器自检：看得见的违规文字被抓到，藏起来的不算',
    violations.map((v) => v.where).join(' '));
}

let failed = false;
try {
  await selfTest();
  await driveStates(ui, p, { at });

  // ---------- 语言 ----------
  const { violations, knownHits } = languageCheck([...seen.values()]);
  for (const v of knownHits) console.log(`KNOWN [${[...v.states][0]}…] ${v.where} «${v.text.slice(0, 120)}» → ${v.left}\n      ${v.known.why}`);
  const states = new Set([...seen.values()].flatMap((x) => [...x.states]));
  console.log(`\n收集了 ${states.size} 个状态、${seen.size} 段不重复的文字`);
  if (violations.length) {
    console.log(`\n违规文字（${violations.length} 处）：`);
    for (const v of violations) console.log(`  [${[...v.states].join(',')}] ${v.where}\n      «${v.text.slice(0, 200)}»\n      → ${v.left}`);
  }
  record(violations.length === 0, LANG === 'en' ? 'en：可见文字（除用户数据和白名单）不含汉字和全角标点' : 'zh：可见文字（除用户数据和白名单）没有英文提示语',
    `${violations.length} 处违规`);
  const logText = await js(`document.querySelector('#log').textContent`);
  record(!logText.includes('missing i18n key') && !pageErrors.some((e) => e.includes('missing i18n key')), '没有缺失的文案键');

  // 原生窗口标题（不在网页里，由程序设置）。
  try {
    const title = execFileSync('powershell', ['-NoProfile', '-Command', `[Console]::OutputEncoding=[Text.Encoding]::UTF8; (Get-Process -Id ${process.env.CARDCOPY_WALK_PID}).MainWindowTitle`], { encoding: 'utf8' }).trim();
    const known = (WL.knownIssues || []).find((k) => k.lang === LANG && k.text === title);
    const bad = LANG === 'en' ? HAN.test(title) : false;
    if (bad && known) console.log(`KNOWN 原生窗口标题「${title}」：${known.why}`);
    else record(!bad, `原生窗口标题「${title}」符合 ${LANG}`);
  } catch (e) {
    console.log(`  （没取到原生窗口标题：${e.message}）`);
  }

  // ---------- 字体 ----------
  record(fontChecked, '做过字体检查（含中文的项目名状态）');

  // ---------- 网络（R17.3） ----------
  const perf = await js(`performance.getEntriesByType('resource').map((e) => e.name)`);
  const local = /^(https?:\/\/(tauri|ipc|thumb|asset)\.localhost([:/]|$)|data:|blob:|about:|(tauri|ipc|thumb|asset):)/;
  const remote = [...new Set([...requests, ...perf])].filter((u) => !local.test(u));
  console.log(`  调试协议记到 ${requests.length} 个请求（${new Set(requests.map((u) => u.split(/[/?]/).slice(0, 3).join('/'))).size} 个来源：${[...new Set(requests.map((u) => u.replace(/^([a-z]+:\/\/[^/]+|[a-z]+:).*$/i, '$1')))].join(' ')}）`);
  record(requests.some((u) => u.includes('/fonts/')), '字体文件从程序自带的 fonts/ 加载');
  record(remote.length === 0, '整个过程没有非本地的网络请求', remote.slice(0, 10).join(' '));

  record(pageErrors.length === 0, '页面没有异常和控制台错误', pageErrors.slice(0, 5).join(' | '));
} catch (e) {
  console.error(String(e.stack || e));
  for (const line of pageErrors) console.error(line);
  await ui.shot('failure').catch(() => {});
  failed = true;
} finally {
  ui.close();
}
const fails = results.filter((r) => !r.ok);
console.log(`\nwalk-i18n ${LANG}：${results.length - fails.length} 项通过，${fails.length} 项失败${failed ? '，走查中途出错' : ''}；用时 ${Math.round((Date.now() - started) / 1000)} 秒`);
clearInterval(dog);
process.exitCode = fails.length || failed ? 1 : 0;
