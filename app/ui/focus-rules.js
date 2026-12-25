// 失焦筛查（第二轮 P11，R15，试验性）的界面规则。纯函数，浏览器和 node 单测都用
// （app/ui-test/unit/focus.test.mjs）。
//
// - 分数 score 越小越糊。严格程度 0–100 换成分数阈值：0–50 在 ln(score) 上从「宽松」线性到
//   「标准」，50–100 从「标准」线性到「严格」（三个阈值由后端给，公式和
//   crates/core/src/focus/mod.rs 的 threshold 一致）。调严格程度只在这里重新分类，不重新分析
//   （R15.4）。
// - 「无法判断」（unsure）和严格程度无关。
// - 保留：用户按 K 标的，或者打过星（1–5）、带颜色标签的（R15.13）。「拒绝」不算保留。
'use strict';

(function () {
  const LEVELS = { loose: 0, standard: 50, strict: 100 };

  /** 严格程度 p（0–100）对应的分数阈值。anchors = { loose, standard, strict }。 */
  function threshold(anchors, p) {
    const v = Number.isFinite(p) ? Math.min(100, Math.max(0, p)) : 50;
    const [from, to, t] = v <= 50 ? [anchors.loose, anchors.standard, v / 50] : [anchors.standard, anchors.strict, (v - 50) / 50];
    return Math.exp(Math.log(from) * (1 - t) + Math.log(to) * t);
  }

  /** 'sharp' / 'soft' / 'unsure'；没有结果为 null。 */
  function classOf(result, anchors, p) {
    if (!result) return null;
    if (result.unsure || result.score == null) return 'unsure';
    return result.score < threshold(anchors, p) ? 'soft' : 'sharp';
  }

  const isPhoto = (e) => e.kind === 'jpeg' || e.kind === 'raw';

  /** 打过星或颜色标签（视为保留）。 */
  const marked = (e) => (!e.rejected && (e.rating || 0) >= 1) || !!e.label;

  /** 一键删除和筛选看的「保留」：按 K 标的或打过星 / 标签的。 */
  const isKept = (e) => !!e.keep || marked(e);

  /**
   * 列表条目加上失焦信息（返回新对象；没有任何失焦信息时原样返回）。
   * focus_state：'sharp' / 'soft' / 'unsure' / undefined（没分析）；keep：按 K 标的保留。
   */
  function decorate(entry, result, keep, anchors, p) {
    if (!isPhoto(entry) || (!result && !keep)) return entry;
    const out = { ...entry, keep: !!keep };
    if (result) {
      out.focus_state = classOf(result, anchors, p);
      out.focus_score = result.score;
      out.focus_sharpness = result.sharpness;
      out.focus_why = result.unsure_text || '';
    }
    return out;
  }

  /** 各类的个数（只数照片）：{ soft, unsure, sharp, none, kept, deletable }。 */
  function counts(entries) {
    const out = { soft: 0, unsure: 0, sharp: 0, none: 0, kept: 0, deletable: 0 };
    for (const e of entries) {
      if (!isPhoto(e)) continue;
      out[e.focus_state || 'none'] += 1;
      if (isKept(e)) out.kept += 1;
      if (e.focus_state === 'soft' && !isKept(e)) out.deletable += 1;
    }
    return out;
  }

  /** 复核顺序：最糊的在前（分数从低到高），分数一样按原来的先后。 */
  function reviewOrder(entries) {
    return entries
      .map((e, i) => ({ e, i, s: e.focus_score ?? Infinity }))
      .sort((a, b) => a.s - b.s || a.i - b.i)
      .map((x) => x.e);
  }

  /** 按 K：选中的照片里只要有一个没标保留就全部标上，否则全部去掉。返回 { keep, ids }。 */
  function keepToggle(entries) {
    const photos = entries.filter(isPhoto);
    if (!photos.length) return null;
    const keep = !photos.every((e) => e.keep);
    return { keep, ids: photos.map((e) => e.id) };
  }

  const api = { LEVELS, threshold, classOf, decorate, counts, reviewOrder, keepToggle, isKept, isPhoto, marked };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else window.FocusRules = api;
})();
