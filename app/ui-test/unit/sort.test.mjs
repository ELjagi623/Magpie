// P8 验收 1 的前端部分：app/ui/sort.js 对同一批数据排出的顺序要和参照实现
// （crates/core/src/browse/sort.rs，已由 cull_sort 测试核对过需求）完全一样。
//
// 先运行 cargo test -p cardcopy-core --test cull_sort -- --include-ignored（写出数据），再
//   node app/ui-test/unit/sort.test.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const Sort = require('../../ui/sort.js');
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const dump = path.join(root, 'target', 'tmp', 'p8', 'sort.json');
if (!fs.existsSync(dump)) {
  console.error(`缺少 ${dump}：先运行 cargo test -p cardcopy-core --test cull_sort -- --include-ignored`);
  process.exit(1);
}

const { cases } = JSON.parse(fs.readFileSync(dump, 'utf8'));
let checked = 0;
for (const [i, { entries, orders }] of cases.entries()) {
  assert.equal(orders.length, Sort.KEYS.length * 2);
  for (const { key, desc, order } of orders) {
    // 打乱输入顺序，结果不能依赖它。
    for (const input of [entries, [...entries].reverse()]) {
      assert.deepEqual(Sort.sort(input, key, desc).map((e) => e.path), order, `数据组 ${i}，按 ${key}，降序 ${desc}`);
    }
    checked++;
  }
  console.log(`✔ 数据组 ${i}：${entries.length} 个文件，${orders.length} 种排法一致`);
}
assert.ok(cases.some((c) => c.entries.length === 62), '包含真实素材那一组');

const many = Array.from({ length: 2000 }, (_, i) => ({ ...cases[0].entries[i % 62], path: `${i}/${cases[0].entries[i % 62].path}` }));
for (const key of Sort.KEYS) {
  const start = performance.now();
  Sort.sort(many, key, false);
  const ms = performance.now() - start;
  assert.ok(ms < 150, `${key}: ${ms} ms`);
}
console.log(`sort.test：${checked} 种排法通过`);
