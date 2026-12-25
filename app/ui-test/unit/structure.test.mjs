// 项目文件夹结构的规则：默认用哪种结构、预设怎么展开、改文件夹和连线后每个来源去哪里。
//
//   node app/ui-test/unit/structure.test.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const Rules = require('../../ui/structure-rules.js');

let passed = 0;
function test(name, run) {
  run();
  passed++;
  console.log(`ok - ${name}`);
}

const FUJI = 'FUJIFILM|X-T5|1';
const NIKON = 'NIKON CORPORATION|NIKON Z 6|2';
const src = (camera, date, kind, files = 10, extra = {}) => ({ camera, date, kind, files, bytes: files * 100, grouped_files: files, grouped_bytes: files * 100, ...extra });
const one = [src(FUJI, '2026-12-13', 'raw'), src(FUJI, '2026-12-14', 'raw', 20), src(FUJI, '2026-12-14', 'jpeg', 20)];
const two = [...one, src(NIKON, '2026-12-14', 'raw', 5), src('unknown', '2026-12-14', 'other', 1)];
const names = { [FUJI]: 'Fuji', [NIKON]: 'Nikon' };
const standard = { id: 'a', name: 'Standard', folders: ['RAW', 'JPEG', 'Selects'], raw: 'RAW', jpeg: 'JPEG', heif: 'JPEG', mov: '', mp4: '', video: '', audio: '', other: '', by_camera: 'none' };
const settings = (over = {}) => ({ layout: 'flat', default_template: '', folder_templates: [standard], ...over });
const to = (result, s) => result.assign.get(Rules.keyOf(s));

test('没有指定时：单台相机全部放一起，多台相机按相机分', () => {
  assert.equal(Rules.autoChoice(settings(), one), 'flat');
  assert.equal(Rules.autoChoice(settings(), [...one, src('unknown', '2026-12-14', 'video')]), 'flat', '认不出的不算另一台相机');
  assert.equal(Rules.autoChoice(settings(), two), 'camera');
  assert.equal(Rules.autoChoice(settings({ layout: 'preserve_structure' }), two), 'preserve_structure');
  assert.equal(Rules.autoChoice(settings({ default_template: 'a' }), one), 'template:a');
  assert.equal(Rules.autoChoice(settings({ default_template: 'gone' }), one), 'flat', '模板没了就按没有指定');
});

test('按相机：每台相机一个文件夹，认不出的留在项目文件夹', () => {
  const r = Rules.expand('camera', settings(), two, names);
  assert.deepEqual(r.folders, ['Fuji', 'Nikon']);
  assert.deepEqual(two.map((s) => to(r, s)), ['Fuji', 'Fuji', 'Fuji', 'Nikon', '']);
});

test('模板：空文件夹照建；按相机再分只在有多台相机时起作用', () => {
  const plain = Rules.expand('template:a', settings(), one, names);
  assert.deepEqual(plain.folders, ['RAW', 'JPEG', 'Selects']);
  assert.deepEqual(one.map((s) => to(plain, s)), ['RAW', 'RAW', 'JPEG']);
  assert.deepEqual(Rules.request('template:a', plain.folders, plain.assign, one).folders, ['Selects']);

  const outer = settings({ folder_templates: [{ ...standard, by_camera: 'outer' }] });
  assert.deepEqual(Rules.expand('template:a', outer, one, names).folders, ['RAW', 'JPEG', 'Selects']);
  const o = Rules.expand('template:a', outer, two, names);
  assert.deepEqual(two.map((s) => to(o, s)), ['Fuji/RAW', 'Fuji/RAW', 'Fuji/JPEG', 'Nikon/RAW', '']);
  assert.deepEqual(Rules.treeOrder(o.folders), ['Selects', 'Fuji', 'Fuji/RAW', 'Fuji/JPEG', 'Nikon', 'Nikon/RAW']);

  const inner = settings({ folder_templates: [{ ...standard, by_camera: 'inner' }] });
  const i = Rules.expand('template:a', inner, two, names);
  assert.deepEqual(two.map((s) => to(i, s)), ['RAW/Fuji', 'RAW/Fuji', 'JPEG/Fuji', 'RAW/Nikon', '']);
});

test('类型和扩展名与后端一致', () => {
  const rust = fs.readFileSync(new URL('../../../crates/core/src/structure.rs', import.meta.url), 'utf8');
  const body = rust.slice(rust.indexOf('pub fn of_name'), rust.indexOf('pub fn as_str'));
  const backend = {};
  for (const [, list, name] of body.matchAll(/((?:"[a-z0-9]+"[\s|]*)+)=>\s*\{?\s*FileType::(\w+)/g)) {
    backend[name.toLowerCase()] = [...list.matchAll(/"([a-z0-9]+)"/g)].map((m) => m[1].toUpperCase()).sort();
  }
  const ours = Object.fromEntries(Object.entries(Rules.EXTENSIONS).filter(([, v]) => v.length).map(([k, v]) => [k, [...v].sort()]));
  assert.deepEqual(ours, backend);
  const names = [...rust.matchAll(/FileType::\w+ => "(\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(Rules.TYPES, names);
});

test('新建模板：每种类型都有去处，RAW、JPEG、VIDEO 已连好', () => {
  assert.deepEqual(Rules.TYPES.map((k) => Rules.BASIC[k]), ['RAW', 'JPEG', 'JPEG', 'VIDEO', 'VIDEO', 'VIDEO', '', '']);
  assert.deepEqual(Rules.BASIC.folders, ['RAW', 'JPEG', 'VIDEO']);
});

test('按类型分类：只建有文件的类型', () => {
  const r = Rules.expand('type', settings(), two, names);
  assert.deepEqual(r.folders, ['RAW', 'JPEG']);
  assert.deepEqual(two.map((s) => to(r, s)), ['RAW', 'RAW', 'JPEG', 'RAW', '']);
});

test('每台相机一个框，可以按日期拆开，文件数守恒', () => {
  const total = (cards) => cards.flatMap((c) => c.types).reduce((n, t) => n + t.files, 0);
  const merged = Rules.cards(two);
  assert.deepEqual(merged.map((c) => [c.camera, c.days.length, c.types.map((t) => t.kind)]),
    [[FUJI, 2, ['raw', 'jpeg']], [NIKON, 1, ['raw']], ['unknown', 1, ['other']]]);
  assert.equal(merged[0].types[0].keys.length, 2, '两天的 RAW 是一个方块');
  const split = Rules.cards(two, { byDate: true });
  assert.deepEqual(split.map((c) => [c.camera, c.days]), [[FUJI, ['2026-12-13']], [FUJI, ['2026-12-14']], [NIKON, ['2026-12-14']], ['unknown', ['2026-12-14']]]);
  assert.deepEqual([total(merged), total(split)], [56, 56]);
  const { assign } = Rules.expand('template:a', settings(), two, names);
  assert.equal([...Rules.counts(two, assign).values()].reduce((n, c) => n + c.files, 0), 56);
});

test('多个项目时只数会拷的分组', () => {
  const list = [src(FUJI, '2026-12-13', 'raw', 10, { grouped_files: 0, grouped_bytes: 0 }), src(FUJI, '2026-12-14', 'raw', 20)];
  const { assign } = Rules.expand('flat', settings(), list, names);
  assert.equal(Rules.cards(list, { grouped: true })[0].types[0].files, 20);
  assert.equal(Rules.counts(list, assign, true).get('').files, 20);
});

test('改名带上子文件夹；删除后回到项目文件夹', () => {
  const folders = ['Fuji', 'Fuji/RAW', 'Nikon'];
  const renamed = Rules.rename(folders, 'Fuji', ' X-T5. ');
  assert.deepEqual(renamed.folders, ['X-T5', 'X-T5/RAW', 'Nikon']);
  assert.equal(renamed.map('Fuji/RAW'), 'X-T5/RAW');
  assert.equal(renamed.map(''), '');
  assert.equal(Rules.rename(folders, 'Fuji', 'nikon'), null, '不分大小写重名');
  assert.deepEqual(Rules.rename(folders, 'Fuji', 'FUJI').folders, ['FUJI', 'FUJI/RAW', 'Nikon'], '只改大小写可以');
  const removed = Rules.remove(folders, 'Fuji/RAW');
  assert.deepEqual([removed.folders, removed.map('Fuji/RAW')], [['Fuji', 'Nikon'], '']);
  assert.deepEqual([Rules.nameProblem(folders, 'Fuji', '..'), Rules.nameProblem(folders, 'Fuji', 'nikon'), Rules.nameProblem(folders, 'Fuji/RAW', 'Nikon')], ['name_bad', 'name_used', null]);
  assert.equal(Rules.remove(folders, 'Fuji').map('Fuji/RAW'), '');
});

test('文件夹名：非法字符、保留名、大小写', () => {
  assert.equal(Rules.cleanName(' a/b:c. '), 'abc');
  for (const bad of ['', '...', 'CON', 'nul.txt', 'x'.repeat(101)]) assert.equal(Rules.cleanName(bad), null, bad);
  const folders = ['RAW'];
  assert.equal(Rules.ensure(folders, 'raw/Day 1'), 'RAW/Day 1');
  assert.deepEqual(folders, ['RAW', 'RAW/Day 1']);
  assert.equal(Rules.freeName(folders, '', 'raw'), 'raw 2');
});

test('自定义后换了拷贝范围：已有的不变，新出现的跟着同一台相机', () => {
  const assign = new Map([[Rules.keyOf(one[1]), 'Fuji/RAW'], [Rules.keyOf(one[2]), 'Fuji/JPEG']]);
  const next = Rules.reconcile(assign, two);
  assert.equal(next.get(Rules.keyOf(one[0])), 'Fuji/RAW');
  assert.equal(next.get(Rules.keyOf(two[3])), '');
  assert.equal(next.get(Rules.keyOf(one[2])), 'Fuji/JPEG');
});

test('发给后端：每个来源都有去处', () => {
  assert.deepEqual(Rules.request('flat', [], new Map(), two), { mode: 'flat', folders: [], routes: [] });
  const r = Rules.expand('camera', settings(), two, names);
  const request = Rules.request('camera', r.folders, r.assign, two);
  assert.equal(request.mode, 'custom');
  assert.deepEqual(request.folders, []);
  assert.deepEqual(request.routes[3], { camera: NIKON, date: '2026-12-14', kind: 'raw', folder: 'Nikon' });
  assert.equal(request.routes.length, two.length);
});

test('模板名称检查', () => {
  const other = { ...standard, id: 'b', name: ' standard ' };
  assert.equal(Rules.templateProblem(other, [standard, other]), 'name_taken');
  assert.equal(Rules.templateProblem({ ...other, name: ' ' }, [standard]), 'name_empty');
  assert.equal(Rules.templateProblem(standard, [standard]), null);
});

console.log(`${passed} passed`);
