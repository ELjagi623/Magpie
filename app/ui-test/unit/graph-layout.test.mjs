// 文件夹结构编辑器的自动排版：节点不重叠、箭头不穿过别的节点、窄窗口放得下、新节点放在空位。
//
//   node app/ui-test/unit/graph-layout.test.mjs
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const G = require('../../ui/graph-layout.js');
const { TYPES, BASIC, treeOrder } = require('../../ui/structure-rules.js');

let passed = 0;
function test(name, run) {
  run();
  passed++;
  console.log(`ok - ${name}`);
}

const basicLinks = TYPES.map((k) => BASIC[k]);
const one = [{ id: 'card', types: TYPES.length, foot: true }];
const deep = treeOrder(['Fuji', 'Fuji/RAW', 'Fuji/RAW/Day 1', 'Fuji/JPEG', 'Nikon', 'Nikon/RAW', 'EXPORTED', 'EXPORTED/Web']);
const cases = [
  ['新建模板', one, BASIC.folders, basicLinks],
  ['没有子文件夹', one, [], TYPES.map(() => '')],
  ['全部进一个子文件夹', one, ['A', 'B'], TYPES.map(() => 'A')],
  ['三层', one, deep, ['Fuji/RAW/Day 1', 'Fuji/JPEG', '', 'Nikon', 'Nikon/RAW', 'EXPORTED/Web', '', 'Fuji']],
  ['几台相机', [3, 2, 1, 5].map((types, i) => ({ id: `c${i}`, types, foot: i === 3 })), deep, ['Fuji/RAW', 'Fuji/JPEG', 'Fuji', 'Nikon/RAW', 'Nikon', '', '', 'Fuji/RAW', 'Nikon', 'EXPORTED', '']],
  ['40 个文件夹', one, Array.from({ length: 40 }, (_, i) => `F${i}`), TYPES.map((_, i) => `F${i * 5}`)],
];

/** 路径上的点（这里只用到 M、C、L、H、V、Q 的绝对坐标）。 */
function samples(d) {
  const out = [];
  let at = null;
  for (const [, cmd, body] of d.matchAll(/([MCLHVQ])([^MCLHVQ]*)/g)) {
    const n = body.trim().split(/[\s,]+/).map(Number);
    const p = [];
    if (cmd === 'H') p.push([n[0], at[1]]);
    else if (cmd === 'V') p.push([at[0], n[0]]);
    else for (let i = 0; i < n.length; i += 2) p.push([n[i], n[i + 1]]);
    if (cmd === 'M') { [at] = p; out.push(at); continue; }
    const pts = [at, ...p];
    for (let k = 1; k <= 40; k++) {
      const t = k / 40;
      let q = pts;
      while (q.length > 1) q = q.slice(1).map((b, i) => [q[i][0] + (b[0] - q[i][0]) * t, q[i][1] + (b[1] - q[i][1]) * t]);
      out.push(q[0]);
    }
    at = pts[pts.length - 1];
  }
  return out;
}

for (const width of [820, 1280]) {
  for (const [name, cards, folders, links] of cases) {
    test(`${name}（${width} 宽）：节点不重叠，箭头和分支不穿过节点`, () => {
      const at = G.layout({ cards, folders, links, width });
      assert.equal(at.folders.size, folders.length + 1);
      const rects = [...at.cards, ...at.folders];
      for (let i = 0; i < rects.length; i++) {
        for (let j = i + 1; j < rects.length; j++) assert.ok(!G.overlaps(rects[i][1], rects[j][1], 8), `${rects[i][0]} 和 ${rects[j][0]}`);
      }
      const clear = (d, except) => {
        for (const [x, y] of samples(d)) {
          for (const [id, r] of at.folders) {
            if (except.includes(id)) continue;
            assert.ok(!(x > r.x - 2 && x < r.x + r.w + 2 && y > r.y - 2 && y < r.y + r.h + 2), `穿过了 ${id || '项目文件夹'}`);
          }
        }
      };
      const sources = cards.flatMap((c) => Array.from({ length: c.types }, (_, i) => G.typePort(at.cards.get(c.id), i)));
      const seen = new Map();
      links.forEach((f, i) => {
        const n = links.filter((l) => l === f).length;
        const k = seen.get(f) || 0;
        seen.set(f, k + 1);
        const r = at.folders.get(f);
        const b = G.folderPort(r, k, n);
        assert.ok(b.y > r.y + G.BRANCH_Y - 10 && b.y < r.y + r.h - 3, '箭头落在节点左边的下半部分');
        clear(G.arrow(sources[i], b, width), [f]);
      });
      for (const f of folders) {
        const up = f.includes('/') ? f.slice(0, f.lastIndexOf('/')) : '';
        assert.ok(at.folders.get(f).x > at.folders.get(up).x + at.folders.get(up).w, '下级在上级右边');
        clear(G.branch(at.folders.get(up), at.folders.get(f)), [f, up]);
      }
    });
  }
}

test('同样的输入，每次排出来都一样', () => {
  const run = () => JSON.stringify([...G.layout({ cards: one, folders: deep, links: basicLinks.map(() => 'Fuji'), width: 1280 }).folders]);
  assert.equal(run(), run());
});

test('项目文件夹排在箭头不交叉的那一行；编辑中保持原来的行', () => {
  assert.deepEqual(G.rowOrder(BASIC.folders, basicLinks), ['RAW', 'JPEG', 'VIDEO', '']);
  assert.deepEqual(G.rowOrder([...BASIC.folders, 'EXPORTED'], basicLinks), ['RAW', 'JPEG', 'VIDEO', '', 'EXPORTED']);
  assert.deepEqual(G.rowOrder(['A', 'A/B', 'C'], ['A/B', 'C']), ['', 'A', 'A/B', 'C'], '没有文件进项目文件夹：最上面');
  assert.deepEqual(G.rowOrder(['A', 'A/B', 'C'], ['A/B', ''], 'A'), ['A', 'A/B', '', 'C'], '不插进子树中间');
  assert.deepEqual(G.rowOrder(['A', 'C'], ['A', ''], ''), ['', 'A', 'C']);
  assert.equal(G.layout({ cards: one, folders: BASIC.folders, links: basicLinks, width: 1280 }).rootAfter, 'VIDEO');
});

test('最小窗口：新建模板不用缩放就放得下', () => {
  const at = G.layout({ cards: one, folders: BASIC.folders, links: basicLinks, width: 820 });
  const all = [...at.cards.values(), ...at.folders.values()];
  assert.ok(Math.max(...all.map((r) => r.x + r.w)) + 12 <= 820 - 40);
  assert.ok(Math.max(...all.map((r) => r.y + r.h)) <= 620 - 56 - 52 - 40);
});

test('拖过节点之后新建的文件夹放在空位', () => {
  const at = G.layout({ cards: one, folders: BASIC.folders, links: basicLinks, width: 1280 });
  const rects = [...at.cards.values(), ...at.folders.values()];
  const parent = at.folders.get('');
  for (let i = 0; i < 6; i++) {
    const r = G.placeNew(rects, parent, 1280);
    assert.ok(rects.every((x) => !G.overlaps(x, r)), `第 ${i + 1} 个`);
    assert.ok(r.x > parent.x + parent.w);
    rects.push(r);
  }
});

console.log(`${passed} passed`);
