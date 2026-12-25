// 选片的叠加筛选（第二轮 P8，R11）。纯函数，浏览器和 node 单测都用
// （app/ui-test/unit/filter.test.mjs）。
//
// - 同一类里选了多个取并集，不同类之间取交集（R11.5）。
// - 每个选项旁的数量 = 「其它各类的条件都满足、且属于这个选项」的文件数，也就是只勾它时
//   会看到多少个（R11.6）。
// - 「星级」一类里有两种选项：具体星级（含未打星 '0'）和「N 星及以上」，两者也是并集。
//   「拒绝」的文件不算任何星级，也不算未打星。
// - 增加一类条件：在 CATEGORIES 里加名字，在 valuesOf 里说明一个文件属于哪些选项。
// - 失焦筛查（第二轮 P11，R11.3）：「失焦」按当前严格程度的分类（条目上的 focus_state，见
//   focus-rules.js；没分析的是 none），「保留」是按 K 标的或打过星 / 颜色标签的。两类都只
//   看照片，视频和其它文件不属于任何选项。
'use strict';

(function () {
  const CATEGORIES = ['type', 'stars', 'label', 'reject', 'focus', 'keep', 'camera', 'date', 'shape', 'iso', 'aperture', 'focal', 'lens'];
  /** 缺这项信息的文件归在这个选项里。 */
  const UNKNOWN = 'unknown';
  const LABEL_COLORS = ['red', 'yellow', 'green', 'blue', 'purple'];

  /** 数值的显示写法：最多一位小数。 */
  const number = (v) => String(Math.round(v * 10) / 10);
  const orUnknown = (v, show = String) => (v === null || v === undefined || v === '' ? UNKNOWN : show(v));

  const isPhoto = (e) => e.kind === 'jpeg' || e.kind === 'raw';
  /** 按 K 标的保留，或打过星 / 颜色标签（R15.13）。和 focus-rules.js 的 isKept 一致。 */
  const isKept = (e) => !!e.keep || (!e.rejected && (e.rating || 0) >= 1) || !!e.label;

  function labelValue(e) {
    if (!e.label) return 'none';
    return e.label_color || `text:${e.label}`;
  }

  /** 一个文件在某一类里属于哪些选项。 */
  function valuesOf(e, category) {
    switch (category) {
      case 'type':
        if (e.kind === 'jpeg') return ['photo', 'jpeg'];
        if (e.kind === 'raw') return ['photo', 'raw'];
        return e.kind === 'video' ? ['video'] : [];
      case 'stars': return e.rejected ? [] : [String(e.rating || 0)];
      case 'label': return [labelValue(e)];
      case 'reject': return [e.rejected ? 'rejected' : 'kept'];
      case 'focus': return isPhoto(e) ? [e.focus_state || 'none'] : [];
      case 'keep': return isPhoto(e) ? [isKept(e) ? 'kept' : 'not_kept'] : [];
      case 'camera': return [orUnknown(e.camera)];
      case 'date': return [orUnknown(e.taken, (t) => t.slice(0, 10))];
      case 'shape': return [orUnknown(e.shape)];
      case 'iso': return [orUnknown(e.iso)];
      case 'aperture': return [orUnknown(e.f_number, number)];
      case 'focal': return [orUnknown(e.focal_length, number)];
      case 'lens': return [orUnknown(e.lens)];
      default: return [];
    }
  }

  function empty() {
    const filter = { minStars: 0 };
    for (const c of CATEGORIES) filter[c] = new Set();
    return filter;
  }

  const categoryActive = (filter, c) => filter[c].size > 0 || (c === 'stars' && filter.minStars > 0);
  const isActive = (filter) => CATEGORIES.some((c) => categoryActive(filter, c));

  const atLeast = (e, n) => !e.rejected && (e.rating || 0) >= n;

  /** 满足某一类的条件（这一类没有条件时总是满足）。 */
  function passes(e, filter, c) {
    if (!categoryActive(filter, c)) return true;
    if (c === 'stars' && filter.minStars > 0 && atLeast(e, filter.minStars)) return true;
    return valuesOf(e, c).some((v) => filter[c].has(v));
  }

  const matches = (e, filter) => CATEGORIES.every((c) => passes(e, filter, c));

  /** 保持原有顺序。 */
  const apply = (entries, filter) => (isActive(filter) ? entries.filter((e) => matches(e, filter)) : entries.slice());

  /** 选或取消一个选项。「N 星及以上」同时只能选一个。 */
  function toggle(filter, category, value) {
    if (category === 'minStars') {
      filter.minStars = filter.minStars === Number(value) ? 0 : Number(value);
    } else if (filter[category].has(value)) {
      filter[category].delete(value);
    } else {
      filter[category].add(value);
    }
  }

  const FIXED = {
    type: ['photo', 'video', 'jpeg', 'raw'],
    stars: ['5', '4', '3', '2', '1', '0'],
    reject: ['rejected', 'kept'],
    focus: ['soft', 'unsure', 'sharp', 'none'],
    keep: ['kept', 'not_kept'],
  };
  const NUMERIC = new Set(['iso', 'aperture', 'focal']);

  function order(category) {
    if (category === 'label') {
      const place = (v) => {
        const i = LABEL_COLORS.indexOf(v);
        if (i >= 0) return i;
        return v === 'none' ? LABEL_COLORS.length + 1 : LABEL_COLORS.length;
      };
      return (a, b) => place(a) - place(b) || a.localeCompare(b);
    }
    if (category === 'shape') {
      const shapes = ['landscape', 'portrait', 'square', UNKNOWN];
      return (a, b) => shapes.indexOf(a) - shapes.indexOf(b);
    }
    return (a, b) => {
      if (a === UNKNOWN || b === UNKNOWN) return (a === UNKNOWN) - (b === UNKNOWN);
      return NUMERIC.has(category) ? Number(a) - Number(b) : a.localeCompare(b);
    };
  }

  /**
   * 筛选结果和每类每个选项的数量：{ visible, options: { 类: [{ value, count }] } }。
   * options.minStars 是「N 星及以上」的几项。列出的选项是整个文件夹里出现过的（固定的几类
   * 总是列全），已经选中的即使不再出现也列着，好取消。
   */
  function facets(entries, filter) {
    const counts = {};
    for (const c of [...CATEGORIES, 'minStars']) counts[c] = new Map();
    for (const c of CATEGORIES) for (const v of [...(FIXED[c] || []), ...filter[c]]) counts[c].set(v, 0);
    for (let n = 1; n <= 5; n++) counts.minStars.set(String(n), 0);
    const visible = [];
    const add = (c, v, by) => counts[c].set(v, (counts[c].get(v) || 0) + by);
    for (const e of entries) {
      let failed = 0;
      let only = null;
      for (const c of CATEGORIES) {
        if (!passes(e, filter, c)) {
          failed++;
          only = c;
        }
      }
      if (!failed) visible.push(e);
      for (const c of CATEGORIES) {
        // 除这一类以外的条件都满足时才计入这一类的数量。
        const counted = failed === 0 || (failed === 1 && only === c);
        for (const v of valuesOf(e, c)) add(c, v, counted ? 1 : 0);
        if (c === 'stars' && counted) for (let n = 1; n <= 5; n++) if (atLeast(e, n)) add('minStars', String(n), 1);
      }
    }
    const options = {};
    for (const c of CATEGORIES) {
      const values = FIXED[c] || [...counts[c].keys()].sort(order(c));
      options[c] = values.map((value) => ({ value, count: counts[c].get(value) || 0 }));
    }
    options.minStars = [...counts.minStars].map(([value, count]) => ({ value, count }));
    return { visible, options };
  }

  const api = { CATEGORIES, UNKNOWN, empty, isActive, matches, apply, toggle, facets, valuesOf, number };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else window.CullFilter = api;
})();
