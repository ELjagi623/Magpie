// P9 验收 7 的规则部分（R12.6、R12.7）：按键对应的动作，和动作对一组照片各改成什么。
//
//   node app/ui-test/unit/marks.test.mjs
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const Rules = require('../../ui/mark-rules.js');

let passed = 0;
function test(name, run) {
  run();
  passed++;
  console.log(`ok - ${name}`);
}

const key = (code, value, mods = {}) => ({ code, key: value, ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, ...mods });
const action = (...args) => Rules.actionFor(key(...args));

test('数字键打星和颜色标签，带不带 Ctrl 一样', () => {
  for (const ctrlKey of [false, true]) {
    for (let n = 0; n <= 5; n++) assert.deepEqual(action(`Digit${n}`, String(n), { ctrlKey }), { type: 'rate', n });
    ['Red', 'Yellow', 'Green', 'Blue'].forEach((name, i) => {
      assert.deepEqual(action(`Digit${i + 6}`, String(i + 6), { ctrlKey }), { type: 'label', name, toggle: true });
    });
  }
  assert.deepEqual(action('Numpad3', '3'), { type: 'rate', n: 3 });
  assert.equal(action('Numpad4', 'ArrowLeft'), null, '数字锁定关着时小键盘是方向键');
});

test('加减星级、拒绝、撤销和重做', () => {
  assert.deepEqual(action('Comma', ',', { ctrlKey: true }), { type: 'step', delta: -1 });
  assert.deepEqual(action('Period', '.', { ctrlKey: true }), { type: 'step', delta: 1 });
  assert.deepEqual(action('KeyX', 'x'), { type: 'reject' });
  assert.deepEqual(action('Delete', 'Delete', { altKey: true }), { type: 'reject' });
  assert.deepEqual(action('KeyZ', 'z', { ctrlKey: true }), { type: 'undo' });
  assert.deepEqual(action('KeyZ', 'Z', { ctrlKey: true, shiftKey: true }), { type: 'redo' });
});

test('别的按键不当打标', () => {
  for (const e of [
    key('Comma', ','), key('Delete', 'Delete'), key('KeyX', 'x', { ctrlKey: true }),
    key('KeyA', 'a', { ctrlKey: true }), key('Digit1', '!', { shiftKey: true }),
    key('Digit1', '1', { altKey: true }), key('KeyZ', 'z'), key('Space', ' '), key('ArrowLeft', 'ArrowLeft'),
  ]) assert.equal(Rules.actionFor(e), null, JSON.stringify(e));
});

const photo = (id, extra = {}) => ({ id, rating: null, rejected: false, label: null, label_color: null, ...extra });
const items = (entries, a) => Rules.changes(entries, a).map((c) => c.item);

test('打星：已经是这个值的不发指令；打星取消拒绝', () => {
  const list = [photo(1), photo(2, { rating: 3 }), photo(3, { rejected: true })];
  assert.deepEqual(items(list, { type: 'rate', n: 3 }), [{ id: 1, rating: 3 }, { id: 3, rating: 3 }]);
  assert.deepEqual(items(list, { type: 'rate', n: 0 }), [{ id: 2, rating: 0 }, { id: 3, rating: 0 }]);
  const [change] = Rules.changes([photo(3, { rejected: true, label: 'Red', label_color: 'red' })], { type: 'rate', n: 2 });
  assert.deepEqual(change.marks, { rating: 2, rejected: false, label: 'Red', label_color: 'red' });
});

test('加减星级到头为止，不碰已拒绝的', () => {
  const list = [photo(1), photo(2, { rating: 5 }), photo(3, { rejected: true }), photo(4, { rating: 2 })];
  assert.deepEqual(items(list, { type: 'step', delta: 1 }), [{ id: 1, rating: 1 }, { id: 4, rating: 3 }]);
  assert.deepEqual(items(list, { type: 'step', delta: -1 }), [{ id: 2, rating: 4 }, { id: 4, rating: 1 }]);
});

test('同一个颜色再按一次取消：全都是它才取消', () => {
  const red = { label: 'Red', label_color: 'red' };
  const toggle = { type: 'label', name: 'Red', toggle: true };
  assert.deepEqual(items([photo(1, red), photo(2)], toggle), [{ id: 2, label: 'Red' }]);
  assert.deepEqual(items([photo(1, red), photo(2, red)], toggle), [{ id: 1, label: '' }, { id: 2, label: '' }]);
  // 别的软件用别的名字写的红色（Bridge 的 Select）：按红色键是取消。
  assert.deepEqual(items([photo(1, { label: 'Select', label_color: 'red' })], toggle), [{ id: 1, label: '' }]);
  assert.deepEqual(items([photo(1, red), photo(2)], { type: 'label', name: null }), [{ id: 1, label: '' }]);
});

test('拒绝：全都已拒绝才取消', () => {
  assert.deepEqual(items([photo(1, { rejected: true }), photo(2, { rating: 4 })], { type: 'reject' }), [{ id: 2, rating: -1 }]);
  assert.deepEqual(items([photo(1, { rejected: true })], { type: 'reject' }), [{ id: 1, rating: 0 }]);
});

console.log(`通过 ${passed} 项`);
