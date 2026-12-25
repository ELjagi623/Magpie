// 文件夹结构编辑器的版式和走线（纯函数，不碰界面；单元测试见 app/ui-test/unit/graph-layout.test.mjs）。
//
// - 左边一列是素材卡的框，右边是文件夹树：每深一级往右一列；「项目文件夹」默认在最上面，箭头交叉太多时下移。
// - 每个文件夹独占一行。所以沿着文件夹自己那一行从左边走过来的箭头，不会碰到别的文件夹。
// - 箭头只在素材卡和「项目文件夹」之间的空档里上下移动，之后沿目标那一行水平走到文件夹左边。
'use strict';

(function () {
  const ROW_H = 42; // 一个类型
  const ROW_GAP = 4;
  const HEAD = 40; // 框的标题
  const FOOT = 26; // 框底的说明
  const PAD = 10;
  const NODE_H = 62;
  const BRANCH_Y = 31; // 分支从上级的这个高度出发（「＋」按钮的位置）
  const ENTRY_Y = 16; // 分支接到下级的这个高度；下面留给箭头
  const LANE = 9; // 同一个文件夹的几条箭头之间的距离
  const NODE_GAP = 18;
  const CARD_GAP = 22;
  const ARROW = 9;

  /** 横向尺寸：窄窗口收紧，820 宽放得下一级子文件夹。 */
  function metrics(width) {
    return width < 1000 ? { cardW: 226, nodeW: 184, gutter: 96, gap: 54 } : { cardW: 268, nodeW: 212, gutter: 168, gap: 76 };
  }

  const cardHeight = (card) => HEAD + card.types * ROW_H + Math.max(0, card.types - 1) * ROW_GAP + PAD + (card.foot ? FOOT : 0);
  /** 存入的类型越多，节点越高，箭头才分得开。 */
  const nodeHeight = (inbound) => NODE_H + Math.max(0, inbound - 3) * LANE;
  const depthOf = (path) => (path ? path.split('/').length : 0);

  /**
   * 从上到下每一行是哪个文件夹。树的顺序不变，只挑「项目文件夹」插在哪两棵一级子树之间，让箭头交叉最少；
   * 一样少时取最上面。links：箭头的目标，按类型从上到下。
   * rootAfter 指定时不挑：排在这个一级子文件夹（连同下级）后面，空串是最上面。编辑过程中用它，免得改一条箭头整个图就跳。
   */
  function rowOrder(folders, links, rootAfter = null) {
    if (rootAfter != null) {
      const before = folders.filter((f) => f === rootAfter || f.startsWith(`${rootAfter}/`));
      const at = rootAfter && before.length ? folders.indexOf(before[before.length - 1]) + 1 : 0;
      return [...folders.slice(0, at), '', ...folders.slice(at)];
    }
    const spots = folders.map((f, i) => (depthOf(f) === 1 ? i : -1)).filter((i) => i >= 0);
    let best = null;
    for (const at of [...spots, folders.length]) {
      const rows = [...folders.slice(0, at), '', ...folders.slice(at)];
      const row = links.map((f) => rows.indexOf(f));
      let crossings = 0;
      for (let i = 0; i < row.length; i++) for (let j = i + 1; j < row.length; j++) if (row[i] > row[j]) crossings++;
      if (!best || crossings < best.crossings) best = { rows, crossings };
    }
    return best.rows;
  }

  /**
   * 自动排版。cards：[{ id, types: 类型数, foot }]；folders：按树的顺序排好的路径（不含项目文件夹）；
   * links：每条箭头的目标文件夹，按类型从上到下；rootAfter 见 rowOrder。返回
   * { cards: Map(id → 矩形), folders: Map(路径 → 矩形), rootAfter }，项目文件夹是空串。
   */
  function layout({ cards, folders, links = [], rootAfter = null, width }) {
    const m = metrics(width);
    const out = { cards: new Map(), folders: new Map(), rootAfter: '' };
    let y = 0;
    for (const c of cards) {
      const h = cardHeight(c);
      out.cards.set(c.id, { x: 0, y, w: m.cardW, h });
      y += h + CARD_GAP;
    }
    const all = rowOrder(folders, links, rootAfter);
    out.rootAfter = all.slice(0, all.indexOf('')).filter((f) => depthOf(f) === 1).pop() || '';
    const heights = all.map((f) => nodeHeight(links.filter((l) => l === f).length));
    // 树比左边矮时把行距拉开一些，箭头更平。
    const spare = y - CARD_GAP - heights.reduce((a, b) => a + b, 0) - NODE_GAP * folders.length;
    const gap = NODE_GAP + Math.min(34, Math.max(0, spare / Math.max(1, folders.length)));
    const left = m.cardW + m.gutter;
    let top = 0;
    all.forEach((f, i) => {
      out.folders.set(f, { x: left + depthOf(f) * (m.nodeW + m.gap), y: Math.round(top), w: m.nodeW, h: heights[i] });
      top += heights[i] + gap;
    });
    return out;
  }

  const overlaps = (a, b, gap = 0) => a.x < b.x + b.w + gap && b.x < a.x + a.w + gap && a.y < b.y + b.h + gap && b.y < a.y + a.h + gap;

  /** 用户拖过节点之后新建的文件夹：放在上级右下方第一个空位。 */
  function placeNew(rects, parent, width) {
    const m = metrics(width);
    const at = { x: parent.x + parent.w + m.gap, y: parent.y + parent.h + NODE_GAP, w: m.nodeW, h: NODE_H };
    for (let hit; (hit = rects.find((r) => overlaps(at, r, NODE_GAP - 1)));) at.y = hit.y + hit.h + NODE_GAP;
    return at;
  }

  /** 第 i 个类型的箭头从哪里出发。 */
  const typePort = (card, i) => ({ x: card.x + card.w - PAD, y: card.y + HEAD + i * (ROW_H + ROW_GAP) + ROW_H / 2 });
  /** 第 i 条（共 n 条）箭头到达文件夹左边的哪里。 */
  const folderPort = (rect, i, n) => ({ x: rect.x, y: rect.y + (rect.h + ENTRY_Y + 8) / 2 + (i - (n - 1) / 2) * LANE });

  /** 「文件写入」箭头：先在空档里到目标的高度，再水平走过去。 */
  function arrow(a, b, width) {
    const end = b.x - ARROW + 1;
    const run = end - a.x;
    if (run < 48) {
      const bend = 70;
      return `M${a.x} ${a.y}C${a.x + bend} ${a.y} ${end - bend} ${b.y} ${end} ${b.y}`;
    }
    const s = Math.min(metrics(width).gutter + PAD - ARROW - 10, run);
    return `M${a.x} ${a.y}C${a.x + s * 0.55} ${a.y} ${a.x + s * 0.45} ${b.y} ${a.x + s} ${b.y}L${end} ${b.y}`;
  }
  const arrowHead = (b) => `M${b.x} ${b.y}l${-ARROW} -5v10z`;

  /** 文件夹树的分支：直角线。 */
  function branch(parent, child) {
    const a = { x: parent.x + parent.w, y: parent.y + BRANCH_Y };
    const b = { x: child.x, y: child.y + ENTRY_Y };
    if (b.x - a.x < 28) {
      const bend = 44;
      return `M${a.x} ${a.y}C${a.x + bend} ${a.y} ${b.x - bend} ${b.y} ${b.x} ${b.y}`;
    }
    const x = a.x + Math.min((b.x - a.x) / 2, 38);
    const r = Math.min(8, Math.abs(b.y - a.y) / 2);
    const down = b.y >= a.y ? 1 : -1;
    return `M${a.x} ${a.y}H${x - r}Q${x} ${a.y} ${x} ${a.y + r * down}V${b.y - r * down}Q${x} ${b.y} ${x + r} ${b.y}H${b.x}`;
  }

  const api = { ROW_H, ROW_GAP, HEAD, PAD, NODE_H, BRANCH_Y, metrics, cardHeight, nodeHeight, rowOrder, layout, overlaps, placeNew, typePort, folderPort, arrow, arrowHead, branch };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else window.GraphLayout = api;
})();
