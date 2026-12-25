// 界面语言走查（第二轮 P12，R17.1–R17.3、R17.6）：设置里切换语言后整个界面就地换成新语言
// （静态文字、卡信息、扫描预览、结果区、设置页、选片栏目），选择被记住；切换失败时提示且不算切换；
// 随包字体离线可用、没有非本地网络请求；最小和默认窗口下检查文字溢出（只报告）。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-language [-Lang en|zh]
// 起始语言由 -Lang 决定，走查切到另一种再切回来。
import fs from 'node:fs';
import path from 'node:path';
import { connect } from './cdp.mjs';

const HOME = process.env.CARDCOPY_WALK_HOME;
if (!HOME) throw new Error('请用 scripts\\run-walk.ps1 运行（需要独立的配置目录）');
const START = process.env.CARDCOPY_WALK_LANG || 'zh';
const OTHER = START === 'en' ? 'zh' : 'en';
const [OUT, , ROOT, CARD2] = process.argv.slice(2);
const HAN = /\p{Script=Han}/u;

const w = await connect(OUT);
const { js, waitFor, click, typeInto, select, shot, text, check, pageErrors, send, sleep } = w;

try {
  check((await js('location.href')).includes('tauri.localhost'), '页面来自本地');
  check(await js(`typeof api.setLanguage === 'function'`), 'api.js 提供 setLanguage');

  check(await js(`I18N.language()`) === START, `起始语言为 ${START}`);
  check(await js(`document.documentElement.lang`) === (START === 'zh' ? 'zh-CN' : 'en'), '<html lang> 与语言一致');

  // 准备：存储根目录、一张非系统盘上的文件夹来源、拷一次（结果区里要有内容）。
  await w.nextPick(ROOT);
  await click('#btn-first-root');
  await waitFor(`document.querySelector('#first-run').classList.contains('hidden')`, 5000, '首次运行对话框关闭');
  await w.nextPick(CARD2);
  await click('#btn-add-manual');
  await waitFor(`selectedCard() && selectedCard().file_count != null && !state.scan.loading && !!state.scan.preview
    && backup.dto && backup.dto.status === 'ready' && grouping.status !== 'running'`, 30000, '卡统计、扫描预览和备份对比完成');
  await sleep(500); // 等布局稳定，免得点歪
  await typeInto('#project', 'LangTest');
  await waitFor(`!document.querySelector('#btn-start').disabled`, 30000, '可以开始拷贝');
  await click('#btn-start');
  await waitFor(`!document.querySelector('#result-box').classList.contains('hidden')`, 300000, '拷贝结果');
  check(await text('#result-title') === await js(`T('result.all_verified')`), '拷贝完成，校验全部通过');
  // 选片栏目也打开一次，让它有内容。
  await click('#nav-cull');
  await waitFor(`cull.started && cull.ready`, 30000, '选片栏目就绪');
  await click('#nav-copy');

  const before = await js(`({ start: T('start.button'), title: document.querySelector('#result-title').textContent })`);
  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
  check(await js(`document.querySelector('#set-language').value`) === START, '设置页的语言选择显示当前语言');
  await shot(`settings-${START}`);

  // ---------- 切换失败：提示原因，界面不变 ----------
  await js(`window.__realSetLanguage = api.setLanguage; api.setLanguage = () => Promise.reject('simulated failure')`);
  await select('#set-language', OTHER);
  await waitFor(`document.querySelector('#set-language-error').textContent.length > 0`, 5000, '切换失败提示');
  check(await js(`document.querySelector('#set-language-error').textContent.includes('simulated failure')`), '切换失败时显示原因');
  check(await js(`document.querySelector('#set-language').value`) === START && await js(`I18N.language()`) === START, '切换失败：下拉框退回原语言，界面没有换');
  check(await text('#btn-start') === before.start, '切换失败：界面文字没变');
  await js(`api.setLanguage = window.__realSetLanguage`);
  check(await js(`typeof api.setLanguage === 'function'`), 'api.js 提供 setLanguage');

  // ---------- 切到另一种语言 ----------
  async function switchTo(lang) {
    await select('#set-language', lang);
    await waitFor(`I18N.language() === ${JSON.stringify(lang)} && !document.querySelector('#set-language').disabled`, 10000, `切换到 ${lang}`);
    // 后端随后重发卡列表、重新取扫描预览和备份对比。
    await waitFor(`!state.scan.loading && !!state.scan.preview`, 30000, '扫描预览重新取完');
    await sleep(800);
  }

  /**
   * 界面上看得见的文字。不算：日志（后端已经发来的行不重译）、语言选项（各语言的自称）、提示条，
   * 以及切换前那次拷贝结果里的不拷贝原因和失败原因（后端在拷贝时按当时的语言生成，契约规定不重译）。
   */
  const visibleText = () => js(`(() => {
    const skip = ['#log', '#set-language', '#notice', '#first-run', '#result-excluded-list', '#result-failures'];
    const parts = [];
    const walk = (node) => {
      if (node.nodeType === Node.TEXT_NODE) { parts.push(node.textContent); return; }
      if (node.nodeType !== Node.ELEMENT_NODE) return;
      if (skip.some((s) => node.matches(s))) return;
      if (node.tagName === 'SELECT') { for (const o of node.options) parts.push(o.textContent); return; }
      const cs = getComputedStyle(node);
      // 收起的 <details> 里的内容没有布局框，看不见。
      if (cs.display === 'none' || cs.visibility === 'hidden' || (node.getClientRects().length === 0 && cs.display !== 'contents')) return;
      for (const attr of ['placeholder', 'aria-label', 'title']) if (node.getAttribute(attr)) parts.push(node.getAttribute(attr));
      for (const c of node.childNodes) walk(c);
    };
    walk(document.body);
    return parts.join('\\n');
  })()`);

  async function verifyLanguage(lang) {
    check(await js(`document.documentElement.lang`) === (lang === 'zh' ? 'zh-CN' : 'en'), `${lang}：<html lang> 跟着变`);
    check(await js(`document.querySelector('#set-language').value`) === lang, `${lang}：下拉框显示新语言`);
    check(await text('#btn-start') === await js(`T('start.button')`), `${lang}：静态按钮文字（开始拷贝）换了`);
    check(await text('#settings-title') === await js(`T('settings.title')`), `${lang}：设置页标题换了`);
    check(await text('#result-title') === await js(`T('result.all_verified')`), `${lang}：结果区就地重画`);
    check(await js(`document.querySelector('#card-details').textContent.includes(T('card.detail.basis'))`), `${lang}：卡信息重画`);
    // 「仅新素材」或按日期排除了一部分时不显示扫描摘要（数量看拷贝范围）。
    check(await js(`['scan.summary'].every((k) => {
      const [head, tail] = T(k, { count: '\\u0001', size: '\\u0002' }).split('\\u0001');
      const t = document.querySelector('#scan-summary').textContent;
      if (!t) return scopeLimits();
      return t.startsWith(head) && t.includes(tail.split('\\u0002')[0]);
    })`), `${lang}：扫描预览重画`);
    check(await js(`[...document.querySelectorAll('#cull-sort option')].every((o) => o.textContent === T('cull.sort.' + o.value))`), `${lang}：选片排序下拉换了`);
    check(await js(`document.querySelector('#task-title').textContent.length > 0 && !/^task\\./.test(document.querySelector('#task-title').textContent)`), `${lang}：选片任务条有文字`);
    // 默认识别规则名称是后端文字：跟着换。
    const names = await js(`(async () => { const s = await api.getSettings(); return { want: s.default_rules.map((r) => r.name), shown: [...document.querySelectorAll('#set-rules tr td:nth-child(2) input')].map((i) => i.value) }; })()`);
    check(JSON.stringify(names.want) === JSON.stringify(names.shown), `${lang}：设置页里的默认识别规则名称换成了新语言`);
    const config = fs.readFileSync(path.join(HOME, 'config.toml'), 'utf8');
    check(new RegExp(`^language\\s*=\\s*"${lang}"`, 'm').test(config), `${lang}：配置文件记住了语言`);
    if (lang === 'en') {
      const textNow = await visibleText();
      const left = textNow.split('\n').filter((l) => HAN.test(l));
      check(left.length === 0, `en：界面上没有残留中文${left.length ? '：' + left.slice(0, 8).join(' | ') : ''}`);
      // 扫描预览里的不拷贝原因是后端文字，换语言后重新取过（收起着也要是新语言）。
      const excluded = await text('#scan-excluded-list');
      check(excluded.length > 0 && !HAN.test(excluded), `en：扫描预览的不拷贝原因重新取成了英文：${excluded.slice(0, 80)}`);
    }
    check(!(await text('#log')).includes('missing i18n key'), `${lang}：没有缺失的文案键`);
  }

  await switchTo(OTHER);
  await verifyLanguage(OTHER);
  await shot(`settings-${OTHER}`);
  await click('#set-cancel');
  await shot(`main-${OTHER}`);

  await click('#btn-settings');
  await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
  await switchTo(START);
  await verifyLanguage(START);
  await click('#set-cancel');

  // ---------- 字体（R17.2、R17.3）----------
  await js(`document.fonts.ready.then(() => true)`);
  // 让中文字体的分片也加载出来：放一个含中文的探针。
  await js(`(() => { const p = document.createElement('span'); p.id = '__font-probe'; p.className = 'mono'; p.textContent = '项目 2026 素材卡'; document.querySelector('.main-head').append(p); return true; })()`);
  await js(`document.fonts.load('16px "Noto Sans SC"', '项目素材卡').then(() => true)`);
  await sleep(500);
  check(await js(`document.fonts.check('16px "Albert Sans"')`), 'document.fonts.check("Albert Sans") 为真');
  check(await js(`document.fonts.check('16px "Noto Sans SC"', '项目素材卡')`), 'document.fonts.check("Noto Sans SC") 为真');
  await send('DOM.enable');
  await send('CSS.enable');
  const doc = await send('DOM.getDocument', { depth: 0 });
  const probe = await send('DOM.querySelector', { nodeId: doc.root.nodeId, selector: '#__font-probe' });
  const fonts = await send('CSS.getPlatformFontsForNode', { nodeId: probe.nodeId });
  console.log(`  探针用到的字体：${JSON.stringify(fonts.fonts)}`);
  check(fonts.fonts.some((f) => /Noto Sans SC/i.test(f.familyName) && f.isCustomFont), '中文路径实际用随包的 Noto Sans SC 显示');
  const label = await send('DOM.querySelector', { nodeId: doc.root.nodeId, selector: '#btn-start' });
  const labelFonts = await send('CSS.getPlatformFontsForNode', { nodeId: label.nodeId });
  check(labelFonts.fonts.some((f) => /Albert Sans/i.test(f.familyName) && f.isCustomFont) || START === 'zh',
    '英文文字实际用随包的 Albert Sans 显示');
  await js(`document.querySelector('#__font-probe').remove()`);
  const urls = await js(`performance.getEntriesByType('resource').map((e) => e.name)`);
  const remote = urls.filter((u) => !/^(https?:\/\/(tauri|ipc|thumb|asset)\.localhost|data:|blob:|tauri:|ipc:|thumb:|asset:)/.test(u));
  check(remote.length === 0, `没有非本地的网络请求${remote.length ? '：' + remote.join(' ') : ''}`);
  check(urls.some((u) => u.includes('/fonts/')), '字体文件从程序自带的 fonts/ 加载');

  // ---------- 布局（R17.6）：两种语言、最小和默认窗口，只报告溢出 ----------
  const overflow = () => js(`(() => {
    const out = [];
    for (const e of document.querySelectorAll('button, label, h1, h2, h3, h4, .seg span, .stat-label, .chip, .tile-label, th, .group-title, .sb-link, .rail-btn, .task-title, .cull-count, .view-btn, option')) {
      const cs = getComputedStyle(e);
      if (cs.display === 'none' || !e.offsetParent) continue;
      if (cs.textOverflow === 'ellipsis') continue;
      if (e.scrollWidth > e.clientWidth + 1 && (cs.overflowX === 'hidden' || cs.whiteSpace === 'nowrap')) {
        out.push((e.id ? '#' + e.id : e.className || e.tagName) + ' «' + e.textContent.trim().slice(0, 40) + '»');
      }
    }
    return out;
  })()`);
  for (const lang of [OTHER, START]) {
    await click('#btn-settings');
    await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
    if (await js(`I18N.language()`) !== lang) await switchTo(lang);
    for (const [wdt, hgt] of [[820, 620], [1080, 800]]) {
      await send('Emulation.setDeviceMetricsOverride', { width: wdt, height: hgt, deviceScaleFactor: 1, mobile: false });
      await sleep(400);
      const inSettings = await overflow();
      await shot(`layout-${lang}-${wdt}x${hgt}-settings`);
      await click('#set-cancel');
      await sleep(300);
      const inMain = await overflow();
      await shot(`layout-${lang}-${wdt}x${hgt}-main`);
      // 清卡确认框（文件夹来源，删除模式）。
      await click('#btn-card-clear');
      await waitFor(`!document.querySelector('#clear-modal').classList.contains('hidden') && document.querySelector('#clear-checking').classList.contains('hidden')`, 30000, '清卡预检');
      await sleep(300);
      const inClear = await overflow();
      await shot(`layout-${lang}-${wdt}x${hgt}-clear`);
      await click('#clear-cancel');
      // 选片栏目。
      await click('#nav-cull');
      await sleep(500);
      const inCull = await overflow();
      await shot(`layout-${lang}-${wdt}x${hgt}-cull`);
      await click('#nav-copy');
      const report = (name, list) => console.log(`  布局 ${lang} ${wdt}×${hgt}：${name}溢出 ${list.length} 处${list.length ? '：' + list.join('；') : ''}`);
      report('设置页', inSettings);
      report('主界面', inMain);
      report('清卡框', inClear);
      report('选片', inCull);
      await click('#btn-settings');
      await waitFor(`!document.querySelector('#settings').classList.contains('hidden')`, 5000, '设置页打开');
    }
    await send('Emulation.clearDeviceMetricsOverride');
    await click('#set-cancel');
  }

  check(pageErrors.length === 0, `页面没有异常和控制台错误${pageErrors.length ? '：' + pageErrors.join(' | ') : ''}`);
  console.log(`全部场景通过（${w.checkCount()} 项检查）`);
} catch (e) {
  console.error(String(e.stack || e));
  for (const line of pageErrors) console.error(line);
  await shot('failure').catch(() => {});
  process.exitCode = 1;
} finally {
  w.close();
}
