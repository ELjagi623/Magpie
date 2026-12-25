// P8 验收 2（R11.1–R11.5）：筛选引擎。
//
//   node app/ui-test/unit/filter.test.mjs
//
// 合成数据部分总是运行。如果 Rust 测试 read_marks_real 写出过 campus-copy 的数据
// （target\tmp\p8\campus.json），另外核对「3 星及以上」得 107（验收 3 的后半句）；
// 加 --campus 时数据不存在按失败算。
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const Filter = require('../../ui/filter.js');
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', '..');

let passed = 0;
function test(name, run) {
  run();
  passed++;
  console.log(`✔ ${name}`);
}

const file = (name, kind, extra = {}) => ({
  name, path: name, kind, rating: null, rejected: false, label: null, label_color: null,
  camera: null, taken: null, shape: null, iso: null, f_number: null, focal_length: null, lens: null,
  ...extra,
});

const fuji = { camera: 'X-Pro3', lens: 'XF23mmF2 R WR', focal_length: 23, f_number: 2 };
const nikon = { camera: 'NIKON D7200', lens: '18-140mm', focal_length: 18, f_number: 3.5 };
const data = [
  file('1.JPG', 'jpeg', { ...fuji, rating: 3, taken: '2026-11-27 18:00:00', shape: 'landscape', iso: 400 }),
  file('1.RAF', 'raw', { ...fuji, rating: 3, taken: '2026-11-27 18:00:00', shape: 'landscape', iso: 400 }),
  file('2.JPG', 'jpeg', { ...fuji, rating: 5, label: 'Red', label_color: 'red', taken: '2026-11-21 21:00:00', shape: 'portrait', iso: 6400 }),
  file('2.RAF', 'raw', { ...fuji, taken: '2026-11-21 21:00:00', shape: 'portrait', iso: 6400 }),
  file('3.NEF', 'raw', { ...nikon, rating: 4, label: 'Approved', label_color: 'green', taken: '2026-11-27 14:30:00', shape: 'landscape', iso: 200 }),
  file('4.JPG', 'jpeg', { ...nikon, rating: 1, label: 'Winner', taken: '2026-11-27 14:31:00', shape: 'square', iso: 200, f_number: 5.6 }),
  file('5.RAF', 'raw', { ...fuji, rejected: true, taken: '2026-11-27 18:01:00', shape: 'landscape', iso: 400, f_number: 2.8 }),
  file('6.MOV', 'video', { camera: 'X-Pro3', taken: '2026-11-27 18:30:00', shape: 'landscape' }),
  file('notes.txt', 'other'),
];

const names = (filter) => Filter.apply(data, filter).map((e) => e.name);
const where = (...picks) => {
  const filter = Filter.empty();
  for (const [category, value] of picks) Filter.toggle(filter, category, value);
  return filter;
};
const counts = (filter, category) => Object.fromEntries(Filter.facets(data, filter).options[category].map((o) => [o.value, o.count]));

test('没有条件时全部可见（含认不出的文件）', () => {
  assert.equal(Filter.isActive(Filter.empty()), false);
  assert.equal(names(Filter.empty()).length, data.length);
});

test('类型：照片、视频、JPEG、RAW（R11.1）', () => {
  assert.deepEqual(names(where(['type', 'photo'])), ['1.JPG', '1.RAF', '2.JPG', '2.RAF', '3.NEF', '4.JPG', '5.RAF']);
  assert.deepEqual(names(where(['type', 'video'])), ['6.MOV']);
  assert.deepEqual(names(where(['type', 'jpeg'])), ['1.JPG', '2.JPG', '4.JPG']);
  assert.deepEqual(names(where(['type', 'raw'])), ['1.RAF', '2.RAF', '3.NEF', '5.RAF']);
});

test('星级：多个具体星级、N 星及以上、未打星（R11.2），同类取并集', () => {
  assert.deepEqual(names(where(['stars', '3'], ['stars', '5'])), ['1.JPG', '1.RAF', '2.JPG']);
  assert.deepEqual(names(where(['minStars', '4'])), ['2.JPG', '3.NEF']);
  // 拒绝的不算未打星。
  assert.deepEqual(names(where(['stars', '0'])), ['2.RAF', '6.MOV', 'notes.txt']);
  assert.deepEqual(names(where(['minStars', '4'], ['stars', '1'])), ['2.JPG', '3.NEF', '4.JPG']);
  // 再点一次同一个「N 星及以上」取消；换一个则替换。
  const f = where(['minStars', '4'], ['minStars', '4']);
  assert.equal(Filter.isActive(f), false);
  assert.equal(where(['minStars', '4'], ['minStars', '2']).minStars, 2);
});

test('只看 RAW 且 3 星及以上：异类取交集（R11.5）', () => {
  const filter = where(['type', 'raw'], ['minStars', '3']);
  assert.deepEqual(names(filter), ['1.RAF', '3.NEF']);
  // 各选项的数量：只受「其它类」条件限制。
  assert.deepEqual(counts(filter, 'type'), { photo: 4, video: 0, jpeg: 2, raw: 2 }); // 其它类 = 3 星及以上
  assert.deepEqual(counts(filter, 'stars'), { 5: 0, 4: 1, 3: 1, 2: 0, 1: 0, 0: 1 }); // 其它类 = RAW
  assert.deepEqual(counts(filter, 'minStars'), { 1: 2, 2: 2, 3: 2, 4: 1, 5: 0 });
  assert.deepEqual(counts(filter, 'camera'), { 'NIKON D7200': 1, 'X-Pro3': 1, unknown: 0 });
  assert.deepEqual(counts(filter, 'reject'), { rejected: 0, kept: 2 });
});

test('颜色标签和已拒绝（R11.3）', () => {
  assert.deepEqual(names(where(['label', 'red'])), ['2.JPG']);
  assert.deepEqual(names(where(['label', 'green'], ['label', 'text:Winner'])), ['3.NEF', '4.JPG']);
  assert.deepEqual(names(where(['reject', 'rejected'])), ['5.RAF']);
  assert.equal(names(where(['reject', 'kept'])).length, data.length - 1);
  assert.deepEqual(Filter.facets(data, Filter.empty()).options.label.map((o) => o.value), ['red', 'green', 'text:Winner', 'none']);
});

test('相机、拍摄日期、横竖、ISO、光圈、焦距、镜头（R11.4）', () => {
  assert.deepEqual(names(where(['camera', 'NIKON D7200'])), ['3.NEF', '4.JPG']);
  assert.deepEqual(names(where(['date', '2026-11-21'])), ['2.JPG', '2.RAF']);
  assert.deepEqual(names(where(['shape', 'portrait'], ['shape', 'square'])), ['2.JPG', '2.RAF', '4.JPG']);
  assert.deepEqual(names(where(['iso', '200'], ['iso', '6400'])), ['2.JPG', '2.RAF', '3.NEF', '4.JPG']);
  assert.deepEqual(names(where(['aperture', '2.8'])), ['5.RAF']);
  assert.deepEqual(names(where(['focal', '18'])), ['3.NEF', '4.JPG']);
  assert.deepEqual(names(where(['lens', '18-140mm'], ['camera', 'X-Pro3'])), []);
  assert.deepEqual(names(where(['iso', 'unknown'])), ['6.MOV', 'notes.txt']);
  const options = Filter.facets(data, Filter.empty()).options;
  assert.deepEqual(options.iso.map((o) => o.value), ['200', '400', '6400', 'unknown'], 'ISO 按数值排');
  assert.deepEqual(options.aperture.map((o) => o.value), ['2', '2.8', '3.5', '5.6', 'unknown']);
  assert.deepEqual(options.date.map((o) => o.value), ['2026-11-21', '2026-11-27', 'unknown']);
});

test('数量和结果一致：穷举两两组合', () => {
  const all = Filter.facets(data, Filter.empty()).options;
  const picks = Object.entries(all).flatMap(([c, list]) => list.map((o) => [c, o.value]));
  for (const first of picks) {
    const base = where(first);
    const result = Filter.facets(data, base);
    assert.deepEqual(result.visible, Filter.apply(data, base));
    // 另一类里每个选项的数量 = 把它单独加上后看到的个数。
    for (const [c, list] of Object.entries(result.options)) {
      const sameCategory = c === first[0] || (c === 'minStars' && first[0] === 'stars') || (c === 'stars' && first[0] === 'minStars');
      if (sameCategory) continue;
      for (const o of list) {
        assert.equal(o.count, Filter.apply(data, where(first, [c, o.value])).length, `${first} + ${c}=${o.value}`);
      }
    }
  }
});

test('选中过、现在不存在的选项仍然列着好取消', () => {
  const filter = where(['camera', 'gone']);
  const options = Filter.facets(data, filter).options.camera;
  assert.ok(options.some((o) => o.value === 'gone' && o.count === 0));
  assert.equal(Filter.apply(data, filter).length, 0);
});

test('2000 个文件上算一次筛选和数量远快于 300 ms', () => {
  const many = Array.from({ length: 2000 }, (_, i) => ({ ...data[i % data.length], path: String(i) }));
  const start = performance.now();
  for (let i = 0; i < 10; i++) Filter.facets(many, where(['type', 'raw'], ['minStars', '3']));
  const each = (performance.now() - start) / 10;
  console.log(`  每次约 ${each.toFixed(1)} ms`);
  assert.ok(each < 100);
});

const dump = path.join(root, 'target', 'tmp', 'p8', 'campus.json');
if (fs.existsSync(dump)) {
  test('campus-copy：「3 星及以上」得 107，都是 JPG', () => {
    const { entries } = JSON.parse(fs.readFileSync(dump, 'utf8'));
    const filter = Filter.empty();
    Filter.toggle(filter, 'minStars', '3');
    const hit = Filter.apply(entries, filter);
    assert.equal(hit.length, 107);
    assert.ok(hit.every((e) => e.kind === 'jpeg'));
    assert.equal(Filter.facets(entries, Filter.empty()).options.minStars.find((o) => o.value === '3').count, 107);
    assert.equal(Filter.facets(entries, Filter.empty()).options.stars.find((o) => o.value === '3').count, 107);
  });
} else if (process.argv.includes('--campus')) {
  console.error(`缺少 ${dump}：先运行 cargo test -p cardcopy-core --release --test read_marks_real -- --include-ignored`);
  process.exit(1);
} else {
  console.log(`SKIP campus-copy 核对：没有 ${dump}`);
}

console.log(`filter.test：${passed} 项通过`);
