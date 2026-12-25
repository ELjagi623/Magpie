// P12 验收 7（R17.6）：最小窗口 820×620 与默认窗口 1080×800、中英两种语言下，遍历主要状态，检查
//   溢出 —— 文字比它的框宽（scrollWidth > clientWidth + 1；纵向 scrollHeight > clientHeight + 1 且框会裁掉内容），
//           元素没有设计成省略号（text-overflow: ellipsis），也不是可滚动的容器；下拉框里选中项的文字比框窄；
//           页面本身不能横向滚动；
//   重叠 —— 可交互控件和标签（按钮、输入框、下拉、链接、summary、label…）看得见的部分两两相交且不是父子关系。
// 输出逐状态结果表，有问题时退出码非 0。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk layout-check [-Lang en|zh]
// 先用 -Lang 给的语言走一遍，再在设置里切到另一种语言（changeLanguage → api.setLanguage）再走一遍。
// 窗口尺寸用 Emulation.setDeviceMetricsOverride（WebView2 的调试协议不能改宿主窗口大小）；
// 820×620 是 tauri.conf.json 里窗口内容区的最小尺寸。
import { connect } from './cdp.mjs';
import { driveStates, walkPaths, watchdog } from './i18n-states.mjs';

const START = process.env.CARDCOPY_WALK_LANG || 'zh';
const LANGS = [START, START === 'en' ? 'zh' : 'en'];
const SIZES = [[820, 620], [1080, 800]];
const p = walkPaths();
const started = Date.now();

const dog = watchdog();
const ui = await connect(p.OUT);
const { js, waitFor, send, sleep, pageErrors } = ui;

/** 页面里：检查当前画面，返回 { overflow: [...], overlap: [...] }。 */
const MEASURE = `(() => {
  const desc = (el) => {
    const parts = [];
    for (let e = el; e && e !== document.body && parts.length < 3; e = e.parentElement) {
      let s = e.tagName.toLowerCase();
      if (e.id) { parts.unshift(s + '#' + e.id); break; }
      if (e.classList.length) s += '.' + [...e.classList].slice(0, 2).join('.');
      parts.unshift(s);
    }
    return parts.join(' > ');
  };
  const label = (el) => (el.innerText || el.value || el.getAttribute('aria-label') || '').replace(/\\s+/g, ' ').trim().slice(0, 50);
  const shown = (el) => {
    for (let e = el; e && e.nodeType === 1; e = e.parentElement) {
      const cs = getComputedStyle(e);
      if (cs.display === 'none' || cs.visibility === 'hidden' || cs.opacity === '0') return false;
    }
    return el.getClientRects().length > 0;
  };
  // 当前最上层：打开着的对话框 / 全屏 / 弹出菜单盖住了下面的内容，只看最上层里的。
  const layers = ['#viewer', '.modal', '#mark-menu', '#root-menu', '#cull-root-menu']
    .flatMap((s) => [...document.querySelectorAll(s)]).filter((e) => !e.classList.contains('hidden') && shown(e));
  const root = layers.length ? layers[layers.length - 1] : document.body;
  const isScroller = (e) => { const cs = getComputedStyle(e); return /auto|scroll/.test(cs.overflowX + cs.overflowY); };
  const scrollerOf = (el) => { for (let a = el.parentElement; a; a = a.parentElement) if (isScroller(a)) return a; return null; };
  /**
   * 元素的框，和会裁剪它的祖先取交集。stop 给了时只裁到 stop 为止（不含）：同一个可滚动容器里的两个
   * 控件，滚到哪里相对位置都一样，不能因为一个滚出了视野就不比了。没给 stop 时还和窗口取交集。
   */
  const clipRect = (el, stop) => {
    const r = el.getBoundingClientRect();
    let x1 = r.left, y1 = r.top, x2 = r.right, y2 = r.bottom;
    let fixed = getComputedStyle(el).position === 'fixed';
    for (let a = el.parentElement; a && a !== stop && !fixed; a = a.parentElement) {
      const cs = getComputedStyle(a);
      if (cs.overflowX !== 'visible' || cs.overflowY !== 'visible') {
        const pr = a.getBoundingClientRect();
        x1 = Math.max(x1, pr.left); y1 = Math.max(y1, pr.top); x2 = Math.min(x2, pr.right); y2 = Math.min(y2, pr.bottom);
      }
      if (cs.position === 'fixed') fixed = true;
    }
    if (!stop) { x1 = Math.max(x1, 0); y1 = Math.max(y1, 0); x2 = Math.min(x2, innerWidth); y2 = Math.min(y2, innerHeight); }
    return x2 - x1 > 0.5 && y2 - y1 > 0.5 ? { x1, y1, x2, y2 } : null;
  };
  /** 设计如此、不算溢出的元素（写明理由）。 */
  const designed = [
    ['.sr-only', '只给读屏软件的文字，故意裁成 1 像素'],
    ['#cull-list-head', '列表的表头：随下面的列表横向滚动同步平移（列表本身可以横向滚动）'],
  ];
  /** 设计成可以横向滚动的容器（写明理由）；其它可滚动容器横向能滚就算溢出。 */
  const designedScrollX = [
    ['#cull-grid', '选片的详细信息列表（列多时横向滚动，表头同步）和大图下面的缩略图条（横向一行）'],
  ];

  // ---------- 溢出（滚出视野的也查：它们的排版和看得见时一样） ----------
  const flagged = [];
  const all = [...root.querySelectorAll('*')].filter((e) => !['SCRIPT', 'STYLE', 'svg', 'path', 'IMG', 'VIDEO', 'CANVAS', 'OPTION', 'BR'].includes(e.tagName));
  for (const el of all) {
    if (el.closest('svg')) continue;
    if (!shown(el)) continue;
    if (designed.some(([s]) => el.matches(s))) continue;
    const cs = getComputedStyle(el);
    if (cs.display === 'inline' || cs.display === 'contents') continue;
    if (cs.textOverflow === 'ellipsis') continue;
    const text = (el.innerText || '').trim();
    if (!text && el.tagName !== 'SELECT') continue;
    if (['INPUT', 'TEXTAREA'].includes(el.tagName)) continue; // 用户输入的内容
    if (el.tagName === 'SELECT') {
      // 下拉框：选中项的文字比框里能放文字的地方宽。
      const o = el.options[el.selectedIndex];
      if (!o) continue;
      const c = document.createElement('canvas').getContext('2d');
      c.font = cs.font;
      const need = c.measureText(o.textContent).width;
      const room = el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
      if (need > room + 1) flagged.push({ el, kind: 'select', detail: Math.round(need) + '>' + Math.round(room) });
      continue;
    }
    // 可滚动的容器大多只打算竖着滚：横向能滚说明里面有东西太宽（除非本来就设计成横向滚动）。
    const scrollX = (cs.overflowX === 'auto' || cs.overflowX === 'scroll') && designedScrollX.some(([s]) => el.matches(s));
    const scrollY = cs.overflowY === 'auto' || cs.overflowY === 'scroll';
    if (!scrollX && el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0) {
      flagged.push({ el, kind: /auto|scroll/.test(cs.overflowX) ? 'x-scroll' : 'x', detail: el.scrollWidth + '>' + el.clientWidth });
    } else if (!scrollY && el.clientHeight > 0 && el.scrollHeight > el.clientHeight + 1
      && (cs.overflowY === 'hidden' || cs.overflowY === 'clip' || parseInt(cs.webkitLineClamp) > 0)) {
      flagged.push({ el, kind: 'y', detail: el.scrollHeight + '>' + el.clientHeight });
    }
  }
  // 只报最里面的那一层（外层是被它撑出来的）。
  const overflow = flagged.filter((f) => !flagged.some((g) => g !== f && f.el.contains(g.el)))
    .map((f) => ({ where: desc(f.el), text: label(f.el), kind: f.kind, detail: f.detail }));
  if (document.documentElement.scrollWidth > innerWidth + 1) {
    overflow.push({ where: 'html', text: '', kind: 'page-x', detail: document.documentElement.scrollWidth + '>' + innerWidth });
  }

  // ---------- 重叠 ----------
  const sel = 'button, input:not([type=hidden]), select, textarea, a[href], summary, label, [role=button], [role=menuitem], [role=radio], [role=checkbox]';
  const controls = [...root.querySelectorAll(sel)].filter((e) => shown(e) && !designed.some(([s]) => e.closest(s)))
    .map((el) => ({ el, scroller: scrollerOf(el), all: clipRect(el, null) }));
  const overlap = [];
  for (let i = 0; i < controls.length; i++) {
    for (let j = i + 1; j < controls.length; j++) {
      const a = controls[i], b = controls[j];
      if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
      // 同一个可滚动容器里：只按容器里面的裁剪比；不同容器：按实际看得见的部分比。
      const same = a.scroller && a.scroller === b.scroller;
      const ra = same ? clipRect(a.el, a.scroller) : a.all;
      const rb = same ? clipRect(b.el, b.scroller) : b.all;
      if (!ra || !rb) continue;
      const w = Math.min(ra.x2, rb.x2) - Math.max(ra.x1, rb.x1);
      const h = Math.min(ra.y2, rb.y2) - Math.max(ra.y1, rb.y1);
      if (w > 1 && h > 1) overlap.push({ a: desc(a.el) + ' «' + label(a.el) + '»', b: desc(b.el) + ' «' + label(b.el) + '»', area: Math.round(w) + '×' + Math.round(h) });
    }
  }
  return { overflow, overlap, layer: root === document.body ? 'page' : desc(root) };
})()`;

const rows = [];
let lang = START;

async function at(name, opts = {}) {
  for (const [w, h] of SIZES) {
    await send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
    // 网格等靠 ResizeObserver 重排：等两帧；进度这种一闪而过的状态不等（纯 CSS 布局，读的时候就排好了）。
    if (!opts.transient) await sleep(350);
    const m = await js(MEASURE);
    const ok = m.overflow.length === 0 && m.overlap.length === 0;
    rows.push({ name, lang, size: `${w}×${h}`, ...m, ok });
    if (!opts.transient) await ui.shot(`${lang}-${w}x${h}-${name}`);
  }
  await send('Emulation.clearDeviceMetricsOverride');
  await sleep(150);
}

/** 检查器自检：放进一段挤不下的文字、一个横向能滚的框和两个叠在一起的按钮，三样都要被查出来。 */
async function selfTest() {
  await js(`(() => {
    const host = document.querySelector('#first-run:not(.hidden) .sheet') || document.querySelector('.main-head');
    const box = document.createElement('div'); box.id = '__lc_probe';
    box.innerHTML = '<div id="__lc_x" style="width:60px;white-space:nowrap">A long label that does not fit</div>'
      + '<div id="__lc_scroll" style="width:60px;overflow:auto"><div style="width:300px">wide content</div></div>'
      + '<div style="position:relative;height:30px"><button id="__lc_a" style="position:absolute;left:0;width:80px">One</button>'
      + '<button id="__lc_b" style="position:absolute;left:40px;width:80px">Two</button></div>';
    host.append(box); return true; })()`);
  const m = await js(MEASURE);
  await js(`document.querySelector('#__lc_probe').remove(); true`);
  const found = (id) => m.overflow.some((o) => o.where.includes(id));
  const ok = found('__lc_x') && found('__lc_scroll') && m.overlap.some((o) => o.a.includes('__lc_a') && o.b.includes('__lc_b'));
  console.log(`${ok ? 'PASS' : 'FAIL'}  检查器自检：挤不下的文字、横向能滚的框、叠在一起的按钮都查得出来`);
  return ok;
}

let failed = false;
let selfOk = false;
try {
  selfOk = await selfTest();
  for (let pass = 0; pass < LANGS.length; pass++) {
    lang = LANGS[pass];
    if (await js(`I18N.language()`) !== lang) {
      await js(`changeLanguage(${JSON.stringify(lang)}).then(() => true)`);
      await waitFor(`I18N.language() === ${JSON.stringify(lang)} && !state.scan.loading`, 30000, `切到 ${lang}`);
      await sleep(800);
    }
    console.log(`\n========== ${lang} ==========`);
    await driveStates(ui, p, { pass, at });
  }
} catch (e) {
  console.error(String(e.stack || e));
  for (const line of pageErrors) console.error(line);
  await ui.shot('failure').catch(() => {});
  failed = true;
} finally {
  await send('Emulation.clearDeviceMetricsOverride').catch(() => {});
  ui.close();
}

// ---------- 结果表 ----------
console.log('\n状态                       语言  窗口       溢出  重叠  结果');
for (const r of rows) {
  console.log(`${r.name.padEnd(26)} ${r.lang.padEnd(5)} ${r.size.padEnd(10)} ${String(r.overflow.length).padStart(4)}  ${String(r.overlap.length).padStart(4)}  ${r.ok ? 'PASS' : 'FAIL'}`);
}
const bad = rows.filter((r) => !r.ok);
if (bad.length) {
  console.log('\n问题明细：');
  for (const r of bad) {
    console.log(`[${r.name} ${r.lang} ${r.size}]（层：${r.layer}）`);
    for (const o of r.overflow) console.log(`  溢出(${o.kind} ${o.detail}) ${o.where} «${o.text}»`);
    for (const o of r.overlap) console.log(`  重叠(${o.area}) ${o.a}  ×  ${o.b}`);
  }
}
const langsDone = new Set(rows.map((r) => r.lang));
const ok = !failed && selfOk && bad.length === 0 && langsDone.size === 2 && pageErrors.length === 0;
if (pageErrors.length) console.log(`页面异常和控制台错误：${pageErrors.slice(0, 5).join(' | ')}`);
console.log(`\nlayout-check：${rows.length} 个「状态 × 语言 × 窗口」组合，${bad.length} 个有问题${failed ? '，走查中途出错' : ''}；用时 ${Math.round((Date.now() - started) / 1000)} 秒 → ${ok ? 'PASS' : 'FAIL'}`);
clearInterval(dog);
process.exitCode = ok ? 0 : 1;
