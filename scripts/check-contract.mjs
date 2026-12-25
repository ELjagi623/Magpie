// 核对接口契约文档 docs/ui-contract.md 是否覆盖了代码里的接口。
//
// 检查项：
//   1. main.rs 注册的每个命令在文档里有「### `命令名`」小节；文档里没有多余的命令小节；
//   2. api.js 调用的命令都已注册；
//   3. service.rs 的每个事件名出现在文档里；
//   4. dto.rs 的每个对外结构有「### DTO `名字`」小节，且它的每个字段都在该小节里；
//   5. 清卡拒绝代码、CoreError 的代码、不拷贝原因代码都列在文档里。
//
// 加 --strict 时另外核对 app/ui/api.js 的模拟后端（createMock）：
//   6. main.rs 注册的每个命令在模拟后端的命令表里都有实现，命令表里没有「暂不支持」的占位；
//   7. service.rs 的每个事件名在模拟后端里都有 emit('事件名', …)；
//   8. api.js 里用到的 mock.* 文字在中英语言文件里都有；模拟后端用的后端文字（mock.be.*）
//      和 crates/core/locales/{zh,en}.toml 里对应的词条一字不差。
//
// 用法：node scripts/check-contract.mjs [--strict]
//       node scripts/check-contract.mjs --fix-mock-locales   按后端语言文件重新生成两份前端语言文件里的 mock.be.* 段
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), 'utf8').replace(/\r\n/g, '\n');
const ARGS = new Set(process.argv.slice(2));
const STRICT = ARGS.has('--strict');

// ---------- 模拟后端用的后端文字（mock.be.*） ----------

/** 只支持本项目语言文件用到的 TOML 子集：[表]、键 = "字符串"。值按 TOML 规则去掉转义。 */
function tomlEntries(rel) {
  const out = new Map();
  let table = '';
  for (const raw of read(rel).split('\n')) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const t = /^\[([A-Za-z0-9_.]+)\]$/.exec(line);
    if (t) { table = `${t[1]}.`; continue; }
    const kv = /^([A-Za-z0-9_]+)\s*=\s*"((?:[^"\\]|\\.)*)"$/.exec(line);
    if (kv) out.set(table + kv[1], JSON.parse(`"${kv[2]}"`));
  }
  return out;
}
const uiLocale = (lang) => {
  const sandbox = { window: {} };
  vm.runInNewContext(read(`app/ui/locales/${lang}.js`), sandbox);
  return sandbox.window.LOCALES[lang];
};
const BACKEND = { zh: tomlEntries('crates/core/locales/zh.toml'), en: tomlEntries('crates/core/locales/en.toml') };
const apiSource = read('app/ui/api.js');
const mockSource = apiSource.slice(apiSource.indexOf('function createMock'));
/** 模拟后端用到的后端词条：api.js 里每个和后端语言文件的键同名的字符串字面量。 */
const backendKeys = [...new Set([...mockSource.matchAll(/'([a-z][a-z0-9_]*(?:\.[a-z0-9_]+)+)'/g)].map((m) => m[1]))]
  .filter((k) => BACKEND.en.has(k)).sort();
const BLOCK_START = '  // >>> mock.be.*';
const BLOCK_END = '  // <<< mock.be.*';
const jsString = (s) => `'${s.replace(/\\/g, '\\\\').replace(/'/g, "\\'").replace(/\n/g, '\\n')}'`;

if (ARGS.has('--fix-mock-locales')) {
  for (const lang of ['zh', 'en']) {
    const rel = `app/ui/locales/${lang}.js`;
    let text = read(rel);
    const start = text.indexOf(BLOCK_START);
    if (start >= 0) text = text.slice(0, start) + text.slice(text.indexOf('\n', text.indexOf(BLOCK_END)) + 1);
    const lines = backendKeys.map((k) => `  ${jsString(`mock.be.${k}`)}: ${jsString(BACKEND[lang].get(k))},`);
    const block = [`${BLOCK_START} 模拟后端用的后端文字：由 crates/core/locales/${lang}.toml 生成（node scripts/check-contract.mjs --fix-mock-locales），不要手改`,
      ...lines, BLOCK_END, ''].join('\n');
    const end = text.lastIndexOf('};');
    text = `${text.slice(0, end)}${block}${text.slice(end)}`;
    fs.writeFileSync(path.join(ROOT, rel), text);
    console.log(`已更新 ${rel}：${backendKeys.length} 条 mock.be.*`);
  }
  process.exit(0);
}

const doc = read('docs/ui-contract.md');
const errors = [];

/** 文档里每个「### 标题」到下一个同级或更高级标题之间的内容。 */
const sections = new Map();
for (const block of doc.split(/^(?=##+ )/m)) {
  const m = /^### (.+)\n/.exec(block);
  if (m) sections.set(m[1].trim(), block);
}

// 1. 命令
const main = read('app/src-tauri/src/main.rs');
const handler = /generate_handler!\[([\s\S]*?)\]/.exec(main);
if (!handler) throw new Error('main.rs 里找不到 generate_handler!');
const commands = handler[1].split(',').map((s) => s.trim()).filter(Boolean);
for (const c of commands) {
  if (!sections.has(`\`${c}\``)) errors.push(`命令 ${c} 没有写进文档（需要「### \`${c}\`」小节）`);
}
for (const title of sections.keys()) {
  const m = /^`([a-z_]+)`$/.exec(title);
  if (m && !commands.includes(m[1])) errors.push(`文档里的命令 ${m[1]} 没有在 main.rs 注册`);
}

// 2. 前端调用
const api = read('app/ui/api.js');
const real = api.slice(0, api.indexOf('function createMock'));
for (const m of real.matchAll(/call\('([a-z_]+)'/g)) {
  if (!commands.includes(m[1])) errors.push(`api.js 调用了未注册的命令 ${m[1]}`);
}

// 3. 事件
const service = read('app/src-tauri/src/service.rs');
const events = [...service.matchAll(/pub const [A-Z_]+: &str = "([a-z-]+)";/g)].map((m) => m[1]);
if (events.length === 0) errors.push('service.rs 里没有找到事件名');
for (const e of events) {
  if (!doc.includes(`\`${e}\``)) errors.push(`事件 ${e} 没有写进文档`);
}

// 4. DTO 字段
const dto = ['dto.rs', 'dto/grouping.rs', 'dto/library.rs', 'dto/clearing.rs', 'dto/copying.rs', 'dto/storage.rs', 'dto/structure.rs', 'dto/cull.rs', 'dto/marks.rs', 'dto/removal.rs', 'dto/sync.rs', 'dto/focus.rs'].map((f) => read(`app/src-tauri/src/${f}`)).join('\n');
const INTERNAL = new Set(['CardStats', 'TimeView']); // 不发给前端
let dtoCount = 0;
for (const m of dto.matchAll(/^pub (struct|enum) (\w+) \{\n([\s\S]*?)^\}/gm)) {
  const [, kind, name, body] = m;
  if (INTERNAL.has(name)) continue;
  dtoCount++;
  const section = sections.get(`DTO \`${name}\``);
  if (!section) {
    errors.push(`结构 ${name} 没有写进文档（需要「### DTO \`${name}\`」小节）`);
    continue;
  }
  const fields = [];
  let skip = false;
  for (const line of body.split('\n')) {
    if (line.includes('#[serde(skip)]')) { skip = true; continue; }
    const f = kind === 'struct' ? /^ {4}pub (\w+):/.exec(line) : /^ {8}(\w+):/.exec(line);
    if (f) {
      if (!skip) fields.push(f[1]);
      skip = false;
    }
  }
  for (const f of new Set(fields)) {
    if (!section.includes(`\`${f}\``)) errors.push(`${name}.${f} 没有写进文档`);
  }
}

// 5. 稳定代码
const clear = read('crates/core/src/clear.rs');
const codes = [...clear.matchAll(/pub const [A-Z0-9_]+: &str = "(clear\.[a-z0-9_.]+)";/g)].map((m) => m[1]);
const coreErrors = read('crates/core/src/error.rs');
codes.push(...[...coreErrors.matchAll(/=> "([a-z_]+(?:\.[a-z_]+)*)",/g)].map((m) => m[1]));
const scanRules = read('crates/core/src/scan.rs');
const excludeCodes = [...scanRules.matchAll(/pub const [A-Z0-9_]+: &str = "(exclude.[a-z0-9_.]+)";/g)].map((m) => m[1]);
if (excludeCodes.length === 0) errors.push('scan.rs 里没有找到不拷贝原因代码');
codes.push(...excludeCodes);
const problemCodes = [...read('crates/core/src/grouping.rs').matchAll(/pub const [A-Z0-9_]+: &str = "(grouping\.problem\.[a-z0-9_]+)";/g)].map((m) => m[1]);
if (problemCodes.length === 0) errors.push('grouping.rs 里没有找到分组问题代码');
codes.push(...problemCodes);
const classCodes = [...read('crates/core/src/classify.rs').matchAll(/pub const [A-Z0-9_]+: &str = "(class\.(?:reason|incomplete)\.[a-z0-9_]+)";/g)].map((m) => m[1]);
const verifyCodes = [...read('crates/core/src/verify.rs').matchAll(/pub const [A-Z0-9_]+: &str = "(verify\.failed\.[a-z0-9_]+)";/g)].map((m) => m[1]);
if (verifyCodes.length === 0) errors.push('verify.rs 里没有找到核实代码');
codes.push(...verifyCodes);
if (classCodes.length === 0) errors.push('classify.rs 里没有找到备份对比代码');
codes.push(...classCodes);
for (const m of clear.matchAll(/UnconfirmedKind::\w+ => "([a-z_]+)",/g)) codes.push(m[1]);
const storageCodes = [...read('crates/core/src/presets.rs').matchAll(/pub const [A-Z0-9_]+: &str = "(storage.(?:reason|refused).[a-z_]+)";/g)].map((m) => m[1]);
if (storageCodes.length === 0) errors.push('presets.rs 里没有找到存储位置代码');
codes.push(...storageCodes);
const cullCodes = [];
for (const [file, prefix] of [['crates/core/src/browse/mod.rs', 'cull\.problem'], ['crates/core/src/thumbs/mod.rs', 'thumb'], ['crates/core/src/browse/write_lock.rs', 'writelock']]) {
  const found = [...read(file).matchAll(new RegExp(`pub const [A-Z0-9_]+: &str = "(${prefix}\.[a-z_]+)";`, 'g'))].map((m) => m[1]);
  if (found.length === 0) errors.push(`${file} 里没有找到稳定代码`);
  cullCodes.push(...found);
}
codes.push(...cullCodes);
const markCodes = [['crates/core/src/tagging/mod.rs', 'mark\\.error'], ['crates/core/src/xmp/mod.rs', 'mark\\.refused']]
  .flatMap(([file, prefix]) => [...read(file).matchAll(new RegExp(`"(${prefix}\\.[a-z_]+)"`, 'g'))].map((m) => m[1]));
if (markCodes.length === 0) errors.push('没有找到打标代码');
codes.push(...markCodes);
// 删除和配对（第二轮 P10）。
for (const [file, prefix] of [['crates/core/src/recycle/mod.rs', 'delete\\.(?:refused|failed|kept)'], ['app/src-tauri/src/service/removal.rs', 'delete\\.refused'], ['crates/core/src/pairing.rs', 'pair\\.none']]) {
  const found = [...read(file).matchAll(new RegExp(`"(${prefix}\\.[a-z_]+)"`, 'g'))].map((m) => m[1]);
  if (found.length === 0) errors.push(`${file} 里没有找到稳定代码`);
  codes.push(...found);
}
// 失焦筛查（第二轮 P11）。
for (const [file, prefix] of [['crates/core/src/focus/mod.rs', 'focus\\.(?:unsure|error)'], ['crates/core/src/focus/runner.rs', 'focus\\.error'], ['app/src-tauri/src/service/focus.rs', 'focus\\.refused']]) {
  const found = [...read(file).matchAll(new RegExp(`pub const [A-Z0-9_]+: &str = "(${prefix}\\.[a-z_]+)";`, 'g'))].map((m) => m[1]);
  if (found.length === 0) errors.push(`${file} 里没有找到稳定代码`);
  codes.push(...found);
}
for (const c of codes) {
  if (!doc.includes(`\`${c}\``)) errors.push(`稳定代码 ${c} 没有写进文档`);
}

// 6–8. 模拟后端（--strict）
let mockSummary = '';
if (STRICT) {
  const start = mockSource.indexOf('const commands = {');
  const end = mockSource.indexOf('// ---- 命令表结束 ----');
  if (start < 0 || end < 0) {
    errors.push('api.js 里找不到模拟后端的命令表（const commands = { … }; // ---- 命令表结束 ----）');
  } else {
    const table = mockSource.slice(start, end);
    const implemented = new Set([...table.matchAll(/^ {6}([a-z_]+): /gm)].map((m) => m[1]));
    for (const c of commands) {
      if (!implemented.has(c)) errors.push(`模拟后端没有实现命令 ${c}`);
    }
    for (const c of implemented) {
      if (!commands.includes(c)) errors.push(`模拟后端实现了 main.rs 没有注册的命令 ${c}`);
    }
    if (/mock\.[a-z_.]*unsupported/.test(table)) errors.push('模拟后端的命令表里还有「暂不支持」的占位（mock.*unsupported）');
  }
  for (const e of events) {
    if (!mockSource.includes(`emit('${e}'`)) errors.push(`模拟后端从不发出事件 ${e}`);
  }
  const ui = { zh: uiLocale('zh'), en: uiLocale('en') };
  const mockKeys = [...new Set([...apiSource.matchAll(/'(mock\.[a-z0-9_.]+)'/g)].map((m) => m[1]))];
  for (const k of mockKeys) {
    for (const lang of ['zh', 'en']) {
      if (!(k in ui[lang])) errors.push(`api.js 用到的 ${k} 不在 app/ui/locales/${lang}.js 里`);
    }
  }
  let stale = 0;
  for (const k of backendKeys) {
    for (const lang of ['zh', 'en']) {
      if (ui[lang][`mock.be.${k}`] !== BACKEND[lang].get(k)) stale++;
    }
  }
  if (stale) errors.push(`前端语言文件里有 ${stale} 条 mock.be.* 和后端语言文件不一致或缺失（运行 node scripts/check-contract.mjs --fix-mock-locales）`);
  mockSummary = `；模拟后端：命令 ${commands.length}、事件 ${events.length}、后端文字 ${backendKeys.length}`;
}

if (errors.length) {
  for (const e of errors) console.error(`FAIL ${e}`);
  process.exit(1);
}
console.log(`OK 接口契约覆盖：命令 ${commands.length}、事件 ${events.length}、结构 ${dtoCount}、稳定代码 ${codes.length}${mockSummary}`);
