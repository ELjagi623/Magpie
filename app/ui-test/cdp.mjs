// 界面走查的公共部分：通过 Chrome DevTools Protocol 驱动 CardCopy 的 WebView2。
// 由 scripts\run-walk.ps1 启动的脚本使用。
import fs from 'node:fs';
import path from 'node:path';

/** reload: false 时接着用程序第一次加载的页面（量启动时间用）。 */
export async function connect(outDir, { reload = true } = {}) {
  const port = process.env.CARDCOPY_WALK_PORT || '9333';
  fs.mkdirSync(outDir, { recursive: true });
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(targets.find((t) => t.type === 'page' && t.url.includes('tauri.localhost')).webSocketDebuggerUrl);
  await new Promise((r) => ws.addEventListener('open', r, { once: true }));
  let id = 0;
  const pending = new Map();
  /** 页面里的异常和 console 错误 / 告警。 */
  const pageErrors = [];
  /** 其它调试协议事件的订阅（walk-i18n 用它记网络请求）。 */
  const listeners = [];
  ws.addEventListener('message', (m) => {
    const msg = JSON.parse(m.data);
    if (msg.method) for (const [method, fn] of listeners) if (method === msg.method) fn(msg.params);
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
  // 连接断了（程序退出、页面崩溃）：让还在等回复的调用报错，而不是悄悄挂住。
  ws.addEventListener('close', () => {
    for (const [, { reject }] of pending) reject(new Error('调试连接已断开（程序退出或页面崩溃？）'));
    pending.clear();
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
  /** 真实鼠标点击。 */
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
  /** 全选后键入。 */
  async function typeInto(selector, value) {
    await click(selector);
    await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'a', code: 'KeyA', modifiers: 2, windowsVirtualKeyCode: 65 });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'a', code: 'KeyA', modifiers: 2, windowsVirtualKeyCode: 65 });
    await send('Input.insertText', { text: value });
  }
  /** 下拉框没法用鼠标事件选，直接设值并触发 change。 */
  const select = (selector, value) => js(`(() => { const e = document.querySelector(${JSON.stringify(selector)});
    e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event('change', { bubbles: true })); return e.value; })()`);
  let shotNo = 0;
  /** 截图；给了选择器时先把它滚到可见区域顶部。 */
  async function shot(name, scrollTo) {
    if (scrollTo) {
      await js(`document.querySelector(${JSON.stringify(scrollTo)}).scrollIntoView({block:'start'})`);
      await sleep(150);
    }
    const r = await send('Page.captureScreenshot', { format: 'png' });
    const file = path.join(outDir, `${String(++shotNo).padStart(2, '0')}-${name}.png`);
    fs.writeFileSync(file, Buffer.from(r.data, 'base64'));
    console.log(`截图 ${file}`);
  }
  const text = (sel) => js(`document.querySelector(${JSON.stringify(sel)}).textContent`);
  const visible = (sel) => js(`!!document.querySelector(${JSON.stringify(sel)}) && !document.querySelector(${JSON.stringify(sel)}).classList.contains('hidden')`);
  let checks = 0;
  function check(cond, msg) {
    if (!cond) throw new Error(`检查失败：${msg}`);
    checks++;
    console.log(`✔ ${msg}`);
  }

  await send('Page.enable');
  await send('Runtime.enable');
  // 运行器看到的页面地址可能还是「正在导航中」的目标地址，当前文档仍是 about:blank；这时重载会
  // 重载 about:blank 并取消导航（界面一直空白）。所以先等第一次加载和初始化完成，再空闲一会儿
  // 让进行中的后端调用返回（否则重载打断它们会产生告警），然后重载。重载前那一页的消息丢掉：
  // 启动阶段真正的错误在重载后会再次出现。
  await waitFor(`location.href.includes('tauri.localhost') && document.readyState === 'complete'
    && typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 60000, '首次加载界面');
  if (reload) {
    await sleep(800);
    pageErrors.length = 0;
    await send('Page.reload');
    await sleep(1500);
    await waitFor(`typeof state !== 'undefined' && document.querySelector('#version').textContent !== ''`, 60000, '界面初始化');
  }

  return {
    send, sleep, js, waitFor, click, typeInto, select, shot, text, visible, check, pageErrors,
    checkCount: () => checks,
    /** 订阅调试协议事件，例如 on('Network.requestWillBeSent', (p) => …)。 */
    on: (method, fn) => listeners.push([method, fn]),
    /** 替换系统文件夹选择框（只有这一步不走原生对话框）。 */
    nextPick: (p) => js(`window.pickFolder = async () => ${JSON.stringify(p)}`),
    close: () => ws.close(),
  };
}

export const listFiles = (dir) => fs.readdirSync(dir, { recursive: true, withFileTypes: true })
  .filter((e) => e.isFile()).map((e) => path.relative(dir, path.join(e.parentPath ?? e.path, e.name)).replaceAll('\\', '/')).sort();
