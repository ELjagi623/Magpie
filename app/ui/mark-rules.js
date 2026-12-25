// 打标的规则（第二轮 P9，Bridge 式）：按键对应什么动作、动作对一组照片各改成什么。
// 纯函数，浏览器和 node 单测都用（app/ui-test/unit/marks.test.mjs）。
//
// - 星级 0–5；「拒绝」顶掉星级（Bridge 的约定：写 xmp:Rating = -1）。打星会取消拒绝。
// - 颜色标签写进文件的一律是这五个英文名，不随界面语言变。同一个颜色再按一次取消：
//   选中的全都已经是它才取消，否则全部设成它。
// - 拒绝同理：全都已经拒绝才取消（变成未打星），否则全部拒绝。
// - 加减星级不碰已拒绝的，到 0 和 5 为止。
// - 结果和现在显示的一样的文件不发指令。
'use strict';

(function () {
  const LABELS = ['Red', 'Yellow', 'Green', 'Blue', 'Purple'];

  /** 这个按键对应的动作；不是打标的键返回 null。 */
  function actionFor(e) {
    const ctrl = !!(e.ctrlKey || e.metaKey);
    if (e.altKey) return !ctrl && !e.shiftKey && e.key === 'Delete' ? { type: 'reject' } : null;
    if (ctrl && e.code === 'KeyZ') return { type: e.shiftKey ? 'redo' : 'undo' };
    if (e.shiftKey) return null;
    const digit = /^(?:Digit|Numpad)([0-9])$/.exec(e.code || '');
    if (digit) {
      // 小键盘关着数字锁定时按下去是方向键、Home 之类。
      if (e.key !== digit[1]) return null;
      const n = Number(digit[1]);
      return n <= 5 ? { type: 'rate', n } : { type: 'label', name: LABELS[n - 6], toggle: true };
    }
    if (ctrl) {
      if (e.code === 'Comma') return { type: 'step', delta: -1 };
      if (e.code === 'Period') return { type: 'step', delta: 1 };
      return null;
    }
    return e.key === 'x' || e.key === 'X' ? { type: 'reject' } : null;
  }

  const rank = (entry) => (entry.rejected ? -1 : entry.rating || 0);
  const ratingMarks = (n) => ({ rating: n > 0 ? n : null, rejected: n < 0 });
  const colorOf = (entry) => (entry.label ? entry.label_color || 'other' : '');

  function labelMarks(name) {
    return { label: name, label_color: name ? name.toLowerCase() : null };
  }

  /** [{ entry, item: 发给后端的指令, marks: 写成以后显示的值 }] */
  function changes(entries, action) {
    const out = [];
    const push = (entry, fields, marks) => out.push({ entry, item: { id: entry.id, ...fields }, marks: { rating: entry.rating ?? null, rejected: !!entry.rejected, label: entry.label ?? null, label_color: entry.label_color ?? null, ...marks } });
    const setRating = (entry, n) => {
      if (rank(entry) !== n) push(entry, { rating: n }, ratingMarks(n));
    };
    if (action.type === 'rate') {
      for (const e of entries) setRating(e, action.n);
    } else if (action.type === 'step') {
      for (const e of entries) {
        if (!e.rejected) setRating(e, Math.min(5, Math.max(0, rank(e) + action.delta)));
      }
    } else if (action.type === 'reject') {
      const all = entries.every((e) => e.rejected);
      for (const e of entries) setRating(e, all ? 0 : -1);
    } else if (action.type === 'label') {
      const color = action.name ? action.name.toLowerCase() : '';
      const remove = !action.name || (action.toggle !== false && entries.every((e) => colorOf(e) === color));
      for (const e of entries) {
        if (remove) {
          if (e.label) push(e, { label: '' }, labelMarks(null));
        } else if (e.label !== action.name) {
          push(e, { label: action.name }, labelMarks(action.name));
        }
      }
    }
    return out;
  }

  const api = { LABELS, actionFor, changes };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else window.MarkRules = api;
})();
