// P12 验收 2 的前端部分：app/ui/locales/{zh,en}.js 键集合相同、占位符一致、英文词条不含汉字
// 和全角标点；i18n.js 的 T() 默认英文、按语言取词、填参数、缺键返回键名。
//
//   node app/ui-test/unit/i18n.test.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const ui = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'ui');
const HAN = /\p{Script=Han}/u;
const FULLWIDTH = /[，。：；！？（）【】「」『』、]/;

// 在一个假的 window / document 里运行语言文件和 i18n.js。
const sandbox = {
  window: {},
  document: { documentElement: {}, title: '', fonts: { load: () => Promise.resolve() }, querySelectorAll: () => [] },
  console: { warn: () => {}, log: console.log },
};
sandbox.window.document = sandbox.document;
vm.createContext(sandbox);
for (const file of ['locales/zh.js', 'locales/en.js', 'i18n.js']) {
  vm.runInContext(fs.readFileSync(path.join(ui, file), 'utf8'), sandbox, { filename: file });
}
const { LOCALES, T, I18N } = sandbox.window;
const zh = LOCALES.zh;
const en = LOCALES.en;
const placeholders = (s) => [...s.matchAll(/\{([A-Za-z0-9_]+)\}/g)].map((m) => m[1]).sort().join(',');

let checked = 0;
assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort(), '中英文键集合应当相同');
for (const key of Object.keys(zh)) {
  assert.equal(placeholders(en[key]), placeholders(zh[key]), `占位符不一致：${key}`);
  assert.ok(!HAN.test(en[key]), `英文词条含汉字：${key} = ${en[key]}`);
  assert.ok(!FULLWIDTH.test(en[key]), `英文词条含全角标点：${key} = ${en[key]}`);
  assert.ok(typeof zh[key] === 'string' && zh[key].length > 0, `中文词条为空：${key}`);
  checked++;
}

// 安全文案（B6 F1）：清卡确认框的红字两种语言都要写明「无法恢复」，不能一边有一边没有。
for (const k of ['clear.final.delete', 'clear.final.format']) {
  assert.ok(/cannot be recovered/.test(en[k]), `英文 ${k} 要写明 cannot be recovered：${en[k]}`);
  assert.ok(/无法恢复/.test(zh[k]), `中文 ${k} 要写明「无法恢复」：${zh[k]}`);
}
// 移到回收站：两种语言都写明可以还原；取消拷贝会永久删除，两种语言都写明不可恢复。
assert.ok(/Recycle Bin/.test(en['delete.summary']) && /can be restored/.test(en['delete.summary']), 'delete.summary（英文）');
assert.ok(/可从回收站还原/.test(zh['delete.summary']), 'delete.summary（中文）');
for (const k of ['cancel.will_delete', 'cancel.will_delete.one']) {
  assert.ok(/permanently deleted/.test(en[k]) && /cannot be recovered/.test(en[k]), `${k}（英文）`);
  assert.ok(/永久删除/.test(zh[k]) && /无法恢复/.test(zh[k]), `${k}（中文）`);
}
assert.ok(/cannot be recovered/.test(en['clear.unbacked.ack']) && /无法恢复/.test(zh['clear.unbacked.ack']), 'clear.unbacked.ack');
// 英文用美式拼写（B6 额外发现）。
for (const [k, v] of Object.entries(en)) {
  assert.ok(!/\b(colour|analys(e|ed|es|ing)|labelled|recognis(e|ed|es|ing))\b/i.test(v), `英文词条用了英式拼写：${k} = ${v}`);
}
// 单数：数量为 1 时用 `<键>.one`。
assert.equal(T('result.excluded.title', { count: 1 }), '1 item not copied');
assert.equal(T('result.excluded.title', { count: 2 }), '2 items not copied');
assert.equal(T('cull.filter.stars', { n: '1' }), '1 star');
assert.equal(T('cull.filter.min', { n: '3' }), '3 stars and up');

// 默认英文（R17.1）；切换后按语言取词、填参数；缺键返回键名。
assert.equal(I18N.language(), 'en', '默认语言应当是英文');
const key = Object.keys(en).find((k) => placeholders(en[k]) !== '');
const params = Object.fromEntries(placeholders(en[key]).split(',').map((p) => [p, `<${p}>`]));
const filled = T(key, params);
for (const p of Object.keys(params)) assert.ok(filled.includes(`<${p}>`), `参数没填上：${key}`);
I18N.setLanguage('zh');
assert.equal(I18N.language(), 'zh');
assert.equal(T(key, params).replace(/<[^>]+>/g, ''), zh[key].replace(/\{[A-Za-z0-9_]+\}/g, ''));
I18N.setLanguage('fr');
assert.equal(I18N.language(), 'en', '不认识的语言按英文');
assert.equal(T('no.such.key.p12'), 'no.such.key.p12');

console.log(`OK i18n：${checked} 个键中英一致、占位符一致、英文无汉字；T() 默认英文、切换与缺键行为正确`);
