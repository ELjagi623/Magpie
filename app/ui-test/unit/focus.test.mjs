// P11 验收 4、6 的界面规则部分（R15.4、R15.12、R15.13、R11.3）：严格程度换阈值（和后端同一
// 公式）、分类、保留、筛选、复核顺序、K 的切换。
//
//   node app/ui-test/unit/focus.test.mjs
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const Rules = require('../../ui/focus-rules.js');
const Filter = require('../../ui/filter.js');

let passed = 0;
function test(name, run) {
  run();
  passed++;
  console.log(`ok - ${name}`);
}

// 和 crates/core/src/focus/mod.rs 的 LOOSE / STANDARD / STRICT 一致。
const anchors = { loose: 3, standard: 4, strict: 10 };
const close = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} ≠ ${b}`);

test('严格程度换阈值：和后端 threshold 同一张表', () => {
  close(Rules.threshold(anchors, 0), 3);
  close(Rules.threshold(anchors, 50), 4);
  close(Rules.threshold(anchors, 100), 10);
  close(Rules.threshold(anchors, 25), Math.sqrt(12));
  close(Rules.threshold(anchors, 75), Math.sqrt(40));
  close(Rules.threshold(anchors, -10), 3);
  close(Rules.threshold(anchors, 1000), 10);
  close(Rules.threshold(anchors, NaN), 4);
  let last = 0;
  for (let p = 0; p <= 100; p++) {
    const t = Rules.threshold(anchors, p);
    assert.ok(t > last);
    last = t;
  }
});

test('分类：无法判断和严格程度无关；越严挑出越多', () => {
  const unsure = { score: 0.1, unsure: 'focus.unsure.noisy' };
  for (const p of [0, 50, 100]) assert.equal(Rules.classOf(unsure, anchors, p), 'unsure');
  assert.equal(Rules.classOf({ score: null, unsure: 'focus.unsure.too_small' }, anchors, 100), 'unsure');
  assert.equal(Rules.classOf(null, anchors, 50), null);
  const mid = { score: 5, unsure: null };
  assert.equal(Rules.classOf(mid, anchors, 0), 'sharp');
  assert.equal(Rules.classOf(mid, anchors, 50), 'sharp');
  assert.equal(Rules.classOf(mid, anchors, 100), 'soft');
  const scores = [0.5, 2.9, 3.5, 4.5, 8, 12, 30];
  const count = (p) => scores.filter((s) => Rules.classOf({ score: s }, anchors, p) === 'soft').length;
  assert.deepEqual([0, 50, 100].map(count), [2, 3, 5]);
});

const photo = (path, extra = {}) => ({ id: path.length, path, name: path, kind: path.endsWith('.RAF') ? 'raw' : 'jpeg', rating: null, rejected: false, label: null, ...extra });

test('保留：按 K 标的，或打过星 / 颜色标签的；拒绝不算', () => {
  assert.equal(Rules.isKept(photo('a.jpg')), false);
  assert.equal(Rules.isKept(photo('a.jpg', { keep: true })), true);
  assert.equal(Rules.isKept(photo('a.jpg', { rating: 3 })), true);
  assert.equal(Rules.isKept(photo('a.jpg', { label: 'Red' })), true);
  assert.equal(Rules.isKept(photo('a.jpg', { rejected: true })), false);
});

test('条目加上失焦信息；视频不加；改严格程度只是重新分类', () => {
  const e = photo('x.jpg');
  assert.equal(Rules.decorate(e, null, false, anchors, 50), e, '没有信息时原样返回');
  const video = { ...photo('v.mov'), kind: 'video' };
  assert.equal(Rules.decorate(video, { score: 1 }, true, anchors, 50), video);
  const r = { score: 5, sharpness: 61, unsure: null, unsure_text: null };
  assert.equal(Rules.decorate(e, r, false, anchors, 50).focus_state, 'sharp');
  assert.equal(Rules.decorate(e, r, false, anchors, 100).focus_state, 'soft');
  const kept = Rules.decorate(e, null, true, anchors, 50);
  assert.equal(kept.keep, true);
  assert.equal(kept.focus_state, undefined);
});

test('筛选：失焦结果与保留两类（R11.3），可与类型、星级叠加', () => {
  const r = (score, unsure = null) => ({ score, sharpness: 0, unsure, unsure_text: unsure });
  const entries = [
    Rules.decorate(photo('soft.jpg'), r(1), false, anchors, 50),
    Rules.decorate(photo('soft_kept.jpg'), r(1), true, anchors, 50),
    Rules.decorate(photo('soft_rated.jpg', { rating: 2 }), r(1), false, anchors, 50),
    Rules.decorate(photo('sharp.jpg'), r(50), false, anchors, 50),
    Rules.decorate(photo('unsure.jpg'), r(1, 'focus.unsure.dark'), false, anchors, 50),
    photo('none.jpg'),
    Rules.decorate(photo('soft.RAF'), r(2), false, anchors, 50),
    { ...photo('clip.mov'), kind: 'video' },
  ];
  const filter = Filter.empty();
  Filter.toggle(filter, 'focus', 'soft');
  assert.deepEqual(Filter.apply(entries, filter).map((e) => e.path), ['soft.jpg', 'soft_kept.jpg', 'soft_rated.jpg', 'soft.RAF']);
  Filter.toggle(filter, 'keep', 'not_kept');
  assert.deepEqual(Filter.apply(entries, filter).map((e) => e.path), ['soft.jpg', 'soft.RAF']);
  Filter.toggle(filter, 'type', 'jpeg');
  assert.deepEqual(Filter.apply(entries, filter).map((e) => e.path), ['soft.jpg']);
  const { options } = Filter.facets(entries, Filter.empty());
  const n = (category, value) => options[category].find((o) => o.value === value).count;
  assert.equal(n('focus', 'soft'), 4);
  assert.equal(n('focus', 'unsure'), 1);
  assert.equal(n('focus', 'sharp'), 1);
  assert.equal(n('focus', 'none'), 1);
  assert.equal(n('keep', 'kept'), 2);
  assert.equal(n('keep', 'not_kept'), 5, '视频不算');
  const c = Rules.counts(entries);
  assert.deepEqual(c, { soft: 4, unsure: 1, sharp: 1, none: 1, kept: 2, deletable: 2 });
});

test('复核顺序：最糊的在前，同分按原来的先后', () => {
  const list = [
    { path: 'b', focus_score: 2 },
    { path: 'a', focus_score: 0.5 },
    { path: 'c', focus_score: 2 },
    { path: 'd' },
    { path: 'e', focus_score: 1 },
  ];
  assert.deepEqual(Rules.reviewOrder(list).map((e) => e.path), ['a', 'e', 'b', 'c', 'd']);
});

test('K：有一个没保留就全部标上，否则全部去掉；视频不算', () => {
  const video = { ...photo('v.mov'), kind: 'video' };
  assert.deepEqual(Rules.keepToggle([photo('a.jpg', { keep: true }), photo('bb.jpg')]), { keep: true, ids: [5, 6] });
  assert.deepEqual(Rules.keepToggle([photo('a.jpg', { keep: true }), video]), { keep: false, ids: [5] });
  assert.equal(Rules.keepToggle([video]), null);
  assert.equal(Rules.keepToggle([]), null);
});

console.log(`focus.test：${passed} 项通过`);
