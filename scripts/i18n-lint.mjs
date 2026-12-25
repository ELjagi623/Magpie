// i18n 检查：含汉字的硬编码字符串「只减不增」。
//
// 用法：
//   node scripts/i18n-lint.mjs                    检查（任一文件超过基线即失败）
//   node scripts/i18n-lint.mjs --update-baseline  把基线下调到当前值（只允许下降）
//   node scripts/i18n-lint.mjs --init             基线文件不存在时按当前值生成
//   node scripts/i18n-lint.mjs --list <文件>      列出某个文件里被计数的字符串
//   node scripts/i18n-lint.mjs --strict           硬编码必须为 0、基线必须为空（第二轮 P12 起）
//
// 计数范围：Rust 与前端源码里「含汉字的字符串字面量」（JS 含模板串和正则字面量；
// HTML 含文本节点和属性值）。注释、测试代码（tests 目录、tests*.rs、#[cfg(test)] 模块）、
// 语言文件（locales/）不计。同时核对中英语言文件的键与占位符一一对应。
//
// 新增的用户可见文字请写进语言文件：
//   后端 crates/core/locales/{zh,en}.toml，用 t!("键", 名 = 值)；
//   前端 app/ui/locales/{zh,en}.js，用 T('键', { 名: 值 })。
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const BASELINE = path.join(ROOT, 'scripts', 'i18n-baseline.json');
const HAN = /\p{Script=Han}/u;

const SOURCES = [
  { dir: 'crates/core/src', exts: ['.rs'] },
  { dir: 'crates/platform/src', exts: ['.rs'] },
  { dir: 'crates/cli/src', exts: ['.rs'] },
  { dir: 'app/src-tauri/src', exts: ['.rs'] },
  { dir: 'app/ui', exts: ['.js', '.html'] },
];

function walk(dir, exts, out) {
  if (!fs.existsSync(dir)) return;
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) {
      if (e.name !== 'locales' && e.name !== 'tests' && e.name !== 'fonts') walk(p, exts, out);
    } else if (exts.includes(path.extname(e.name)) && !/^tests.*\.rs$/.test(e.name)) {
      out.push(p);
    }
  }
}

// ---------- Rust ----------

/** 切成记号：{ kind: 'str' | 'punct' | 'word', text }。注释与字符字面量丢弃。 */
function rustTokens(src) {
  const out = [];
  let i = 0;
  const n = src.length;
  while (i < n) {
    const c = src[i];
    if (c === '/' && src[i + 1] === '/') {
      while (i < n && src[i] !== '\n') i++;
    } else if (c === '/' && src[i + 1] === '*') {
      let depth = 1;
      i += 2;
      while (i < n && depth > 0) {
        if (src[i] === '/' && src[i + 1] === '*') { depth++; i += 2; }
        else if (src[i] === '*' && src[i + 1] === '/') { depth--; i += 2; }
        else i++;
      }
    } else if (c === '"') {
      let j = i + 1;
      while (j < n && src[j] !== '"') j += src[j] === '\\' ? 2 : 1;
      out.push({ kind: 'str', text: src.slice(i + 1, j) });
      i = j + 1;
    } else if (c === "'") {
      // 字符字面量或生命周期。
      if (src[i + 1] === '\\') {
        let j = i + 2;
        j++; // 被转义的字符
        while (j < n && src[j] !== "'") j++;
        i = j + 1;
      } else {
        const cp = src.codePointAt(i + 1);
        const len = cp > 0xffff ? 2 : 1;
        if (src[i + 1 + len] === "'") i += len + 2;
        else i++; // 生命周期
      }
    } else if (/[\p{L}_]/u.test(c)) {
      let j = i + 1;
      while (j < n && /[\p{L}\p{N}_]/u.test(src[j])) j++;
      const word = src.slice(i, j);
      if ((word === 'r' || word === 'br') && (src[j] === '"' || src[j] === '#')) {
        let hashes = 0;
        while (src[j] === '#') { hashes++; j++; }
        if (src[j] === '"') {
          const end = '"' + '#'.repeat(hashes);
          const k = src.indexOf(end, j + 1);
          out.push({ kind: 'str', text: src.slice(j + 1, k < 0 ? n : k) });
          i = k < 0 ? n : k + end.length;
          continue;
        }
        i = j; // r#ident
        continue;
      }
      out.push({ kind: 'word', text: word });
      i = j;
    } else {
      if (!/\s/.test(c)) out.push({ kind: 'punct', text: c });
      i++;
    }
  }
  return out;
}

function rustStrings(src) {
  const t = rustTokens(src);
  const found = [];
  const is = (k, s) => t[k] && t[k].text === s && t[k].kind !== 'str';
  for (let i = 0; i < t.length; i++) {
    // #[cfg(test)] 后面的模块整个跳过。
    if (is(i, '#') && is(i + 1, '[') && is(i + 2, 'cfg') && is(i + 3, '(') && is(i + 4, 'test')
      && is(i + 5, ')') && is(i + 6, ']') && is(i + 7, 'mod')) {
      let j = i + 8;
      while (j < t.length && !is(j, '{') && !is(j, ';')) j++;
      if (is(j, '{')) {
        let depth = 0;
        for (; j < t.length; j++) {
          if (is(j, '{')) depth++;
          else if (is(j, '}') && --depth === 0) break;
        }
      }
      i = j;
      continue;
    }
    if (t[i].kind === 'str' && HAN.test(t[i].text)) found.push(t[i].text);
  }
  return found;
}

// ---------- JavaScript ----------

function jsStrings(src) {
  const found = [];
  const n = src.length;
  const keep = (s) => { if (HAN.test(s)) found.push(s); };
  const REGEX_AFTER_WORD = new Set(['return', 'typeof', 'case', 'of', 'in', 'new', 'delete', 'void', 'throw', 'else', 'do', 'yield', 'await']);

  /** 从 i 开始扫描代码；stopAtBrace 时遇到不配对的 `}` 返回它的下一个位置。 */
  function code(i, stopAtBrace) {
    let depth = 0;
    let prev = ''; // 上一个有意义的记号，用来区分除号和正则
    while (i < n) {
      const c = src[i];
      if (c === '/' && src[i + 1] === '/') {
        while (i < n && src[i] !== '\n') i++;
      } else if (c === '/' && src[i + 1] === '*') {
        const k = src.indexOf('*/', i + 2);
        i = k < 0 ? n : k + 2;
      } else if (c === '"' || c === "'") {
        let j = i + 1;
        while (j < n && src[j] !== c) j += src[j] === '\\' ? 2 : 1;
        keep(src.slice(i + 1, j));
        i = j + 1;
        prev = 'value';
      } else if (c === '`') {
        i = template(i + 1);
        prev = 'value';
      } else if (c === '/' && (prev === '' || prev === 'punct' || REGEX_AFTER_WORD.has(prev))) {
        let j = i + 1;
        let inClass = false;
        while (j < n && src[j] !== '\n') {
          if (src[j] === '\\') { j += 2; continue; }
          if (src[j] === '[') inClass = true;
          else if (src[j] === ']') inClass = false;
          else if (src[j] === '/' && !inClass) break;
          j++;
        }
        keep(src.slice(i + 1, j));
        i = j + 1;
        prev = 'value';
      } else if (/[\p{L}\p{N}_$]/u.test(c)) {
        let j = i + 1;
        while (j < n && /[\p{L}\p{N}_$]/u.test(src[j])) j++;
        const word = src.slice(i, j);
        prev = REGEX_AFTER_WORD.has(word) ? word : 'value';
        i = j;
      } else {
        if (c === '{') depth++;
        if (c === '}') {
          if (stopAtBrace && depth === 0) return i + 1;
          depth--;
        }
        if (!/\s/.test(c)) prev = c === ')' || c === ']' ? 'value' : 'punct';
        i++;
      }
    }
    return n;
  }

  /** 模板串：按整串计一次（插值里的字符串另外计）。 */
  function template(i) {
    let text = '';
    while (i < n && src[i] !== '`') {
      if (src[i] === '\\') { text += src.slice(i, i + 2); i += 2; }
      else if (src[i] === '$' && src[i + 1] === '{') i = code(i + 2, true);
      else text += src[i++];
    }
    keep(text);
    return i + 1;
  }

  code(0, false);
  return found;
}

// ---------- HTML ----------

function htmlStrings(src) {
  const found = [];
  const clean = src.replace(/<!--[\s\S]*?-->/g, '');
  for (const m of clean.matchAll(/<[^>]*>|[^<]+/g)) {
    if (m[0].startsWith('<')) {
      for (const a of m[0].matchAll(/=\s*"([^"]*)"|=\s*'([^']*)'/g)) {
        const v = a[1] ?? a[2];
        if (HAN.test(v)) found.push(v);
      }
    } else if (HAN.test(m[0])) {
      found.push(m[0].trim());
    }
  }
  return found;
}

function stringsOf(file) {
  const src = fs.readFileSync(file, 'utf8');
  const ext = path.extname(file);
  return ext === '.rs' ? rustStrings(src) : ext === '.js' ? jsStrings(src) : htmlStrings(src);
}

function currentCounts() {
  const files = [];
  for (const s of SOURCES) walk(path.join(ROOT, s.dir), s.exts, files);
  const counts = {};
  for (const f of files.sort()) {
    const n = stringsOf(f).length;
    if (n > 0) counts[path.relative(ROOT, f).replaceAll('\\', '/')] = n;
  }
  return counts;
}

// ---------- 语言文件一致性 ----------

/** 只支持本项目语言文件用到的 TOML 子集：[表]、键 = "字符串"。 */
function tomlEntries(file) {
  const out = new Map();
  let table = '';
  for (const [no, raw] of fs.readFileSync(file, 'utf8').split(/\r?\n/).entries()) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const t = /^\[([A-Za-z0-9_.]+)\]$/.exec(line);
    if (t) { table = t[1] + '.'; continue; }
    const kv = /^([A-Za-z0-9_]+)\s*=\s*"((?:[^"\\]|\\.)*)"$/.exec(line);
    if (!kv) throw new Error(`${file}:${no + 1} 无法识别的行（语言文件只用 [表] 和 键 = "文字"）`);
    out.set(table + kv[1], kv[2]);
  }
  return out;
}

function jsEntries(file, lang) {
  const sandbox = { window: {} };
  vm.runInNewContext(fs.readFileSync(file, 'utf8'), sandbox, { filename: file });
  return new Map(Object.entries(sandbox.window.LOCALES[lang]));
}

const placeholders = (s) => [...s.matchAll(/\{([A-Za-z0-9_]+)\}/g)].map((m) => m[1]).sort().join(',');

function compareLocales(name, zh, en) {
  const errs = [];
  for (const [k, v] of zh) {
    if (!en.has(k)) errs.push(`${name}：en 缺少键 ${k}`);
    else if (placeholders(v) !== placeholders(en.get(k))) errs.push(`${name}：键 ${k} 的占位符中英不一致`);
  }
  for (const [k, v] of en) {
    if (!zh.has(k)) errs.push(`${name}：zh 缺少键 ${k}`);
    if (HAN.test(v)) errs.push(`${name}：en 的 ${k} 里还有汉字`);
  }
  return errs;
}

function localeErrors() {
  const errs = [];
  const core = (l) => path.join(ROOT, 'crates/core/locales', `${l}.toml`);
  if (fs.existsSync(core('zh'))) errs.push(...compareLocales('后端语言文件', tomlEntries(core('zh')), tomlEntries(core('en'))));
  const ui = (l) => path.join(ROOT, 'app/ui/locales', `${l}.js`);
  if (fs.existsSync(ui('zh'))) errs.push(...compareLocales('前端语言文件', jsEntries(ui('zh'), 'zh'), jsEntries(ui('en'), 'en')));
  return errs;
}

// ---------- 代码引用的键都要存在 ----------

/** 代码里写死的键：Rust 的 t!("…") 和不拷贝原因的稳定代码（也当作键用）、前端的 T('…') 与
 *  data-i18n*。运行时拼出来的键（模板串）不检查。 */
function missingKeys() {
  const errs = [];
  const backend = tomlEntries(path.join(ROOT, 'crates/core/locales/zh.toml'));
  const frontend = jsEntries(path.join(ROOT, 'app/ui/locales/zh.js'), 'zh');
  const files = [];
  for (const s of SOURCES) walk(path.join(ROOT, s.dir), s.exts, files);
  for (const file of files) {
    const src = fs.readFileSync(file, 'utf8');
    const rel = path.relative(ROOT, file).replaceAll('\\', '/');
    const rust = file.endsWith('.rs');
    const patterns = rust
      ? [/\bt!\(\s*"([A-Za-z0-9_.]+)"/g, /const [A-Z_]+: &str = "(exclude\.[a-z0-9_.]+)";/g]
      : [/\bT\(\s*'([A-Za-z0-9_.]+)'/g, /\bdata-i18n(?:-label|-placeholder)?="([^"]+)"/g];
    // 单元测试里故意用不存在的键。
    const code = rust ? src.split(/#\[cfg\(test\)\]\s*mod /)[0] : src;
    for (const pattern of patterns) {
      for (const m of code.matchAll(pattern)) {
        if (!(rust ? backend : frontend).has(m[1])) errs.push(`${rel}：语言文件里没有键 ${m[1]}`);
      }
    }
  }
  return errs;
}

// ---------- 入口 ----------

const [arg, arg2] = process.argv.slice(2);
const writeBaseline = (counts) => fs.writeFileSync(BASELINE, JSON.stringify(counts, null, 2) + '\n');

if (arg === '--list') {
  for (const s of stringsOf(path.resolve(ROOT, arg2))) console.log(JSON.stringify(s));
  process.exit(0);
}

const counts = currentCounts();
if (arg === '--init') {
  if (fs.existsSync(BASELINE)) {
    console.error('基线已存在；要下调请用 --update-baseline');
    process.exit(1);
  }
  writeBaseline(counts);
  console.log(`已生成基线：${Object.keys(counts).length} 个文件`);
  process.exit(0);
}

const baseline = JSON.parse(fs.readFileSync(BASELINE, 'utf8'));
const errors = [];
// --strict（第二轮 P12 验收 1）：一处硬编码都不许有，基线文件也必须是空的。
const strict = arg === '--strict';
if (strict && Object.keys(baseline).length > 0) {
  errors.push(`基线文件 scripts/i18n-baseline.json 应为空（{}），现在还有 ${Object.keys(baseline).length} 个文件`);
}
for (const [file, n] of Object.entries(counts)) {
  const limit = strict ? 0 : baseline[file] ?? 0;
  if (n > limit) errors.push(`${file}：含汉字的硬编码字符串 ${n} 处，超过基线 ${limit}（新文字请走 i18n）`);
}
errors.push(...localeErrors(), ...missingKeys());

if (errors.length) {
  for (const e of errors) console.error(`FAIL ${e}`);
  process.exit(1);
}
const total = (o) => Object.values(o).reduce((a, b) => a + b, 0);
if (arg === '--update-baseline') {
  writeBaseline(counts);
  console.log(`基线已更新：${total(baseline)} → ${total(counts)}`);
}
console.log(`OK 硬编码汉字字符串 ${total(counts)} 处（基线 ${total(baseline)}），语言文件中英一致`);
