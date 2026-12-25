// 选片列表的排序（第二轮 P8，R10.5）。纯函数，浏览器和 node 单测都用。
//
// 规则和参照实现见 crates/core/src/browse/sort.rs，两边必须一致（app/ui-test/unit/
// sort.test.mjs 用 Rust 测试写出的真实素材数据核对）。**改规则要两边一起改。**
'use strict';

(function () {
  const KEYS = ['capture', 'name', 'mtime', 'size', 'type', 'rating'];

  const codePoints = (text) => Array.from(text, (c) => c.codePointAt(0));

  function compareArrays(a, b) {
    const n = Math.min(a.length, b.length);
    for (let i = 0; i < n; i++) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
    return a.length === b.length ? 0 : a.length < b.length ? -1 : 1;
  }

  const isDigit = (c) => c >= 48 && c <= 57;

  /** 自然顺序的预处理结果：小写后的码点和原文码点。 */
  const naturalKey = (text) => ({ low: codePoints(text.toLowerCase()), raw: codePoints(text) });

  function digitRun(s, from) {
    let end = from;
    while (end < s.length && isDigit(s[end])) end++;
    let start = from;
    while (start < end && s[start] === 48) start++;
    return [start, end];
  }

  /** 连续的数字按数值比，其余逐字符比（不分大小写）；都一样时按原文比。 */
  function compareNatural(a, b) {
    const x = a.low;
    const y = b.low;
    let i = 0;
    let j = 0;
    while (i < x.length && j < y.length) {
      if (isDigit(x[i]) && isDigit(y[j])) {
        const [s1, e1] = digitRun(x, i);
        const [s2, e2] = digitRun(y, j);
        if (e1 - s1 !== e2 - s2) return e1 - s1 < e2 - s2 ? -1 : 1;
        for (let k = 0; k < e1 - s1; k++) if (x[s1 + k] !== y[s2 + k]) return x[s1 + k] < y[s2 + k] ? -1 : 1;
        i = e1;
        j = e2;
      } else {
        if (x[i] !== y[j]) return x[i] < y[j] ? -1 : 1;
        i++;
        j++;
      }
    }
    const left = x.length - i;
    const right = y.length - j;
    if (left !== right) return left < right ? -1 : 1;
    return compareArrays(a.raw, b.raw);
  }

  /** 排序用的评级数值：拒绝 -1，未打星 0，其余是星数。 */
  const rank = (e) => (e.rejected ? -1 : e.rating || 0);

  /** 拍摄时间排序用的时刻：还没读到拍摄信息的先用修改时间；读过但没有的为 null。 */
  const timeOf = (e) => e.taken_ms ?? (e.info_ready ? null : e.mtime_ms);

  const extension = (name) => {
    const dot = name.lastIndexOf('.');
    return dot < 0 ? '' : name.slice(dot + 1).toLowerCase();
  };

  // 同一个名字会被比很多次，预处理结果记下来。
  const cache = new Map();
  function keyOf(text) {
    let found = cache.get(text);
    if (!found) {
      if (cache.size > 100000) cache.clear();
      found = naturalKey(text);
      cache.set(text, found);
    }
    return found;
  }

  function primaryOf(key) {
    switch (key) {
      case 'capture': return timeOf;
      case 'mtime': return (e) => e.mtime_ms;
      case 'size': return (e) => e.size;
      case 'type': return (e) => extension(e.name);
      case 'rating': return rank;
      default: return () => 0;
    }
  }

  /** 返回排好序的新数组。没有拍摄时间的文件在按时间排时总在最后。 */
  function sort(entries, key, descending) {
    const primary = primaryOf(KEYS.includes(key) ? key : 'capture');
    const sign = descending ? -1 : 1;
    const decorated = entries.map((e) => ({ e, p: primary(e), n: keyOf(e.name), path: keyOf(e.path) }));
    decorated.sort((a, b) => {
      if (a.p === null || b.p === null) {
        if (a.p !== b.p) return a.p === null ? 1 : -1;
      } else if (a.p !== b.p) {
        if (typeof a.p === 'string') return sign * compareArrays(codePoints(a.p), codePoints(b.p));
        return sign * (a.p < b.p ? -1 : 1);
      }
      return sign * (compareNatural(a.n, b.n) || compareNatural(a.path, b.path));
    });
    return decorated.map((d) => d.e);
  }

  const api = { KEYS, sort, rank, compareNatural: (a, b) => compareNatural(naturalKey(a), naturalKey(b)) };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else window.CullSort = api;
})();
