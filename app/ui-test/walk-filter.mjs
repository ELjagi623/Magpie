// P8 验收 4（R11.6、R11.7）：筛选生效时顶部提示可见、一键清除恢复全部；Ctrl+A 只选看得见
// 的。素材是 campus-copy 的硬链接（107 张 3 星 JPG），只读。
//
// 运行：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-filter
import { linkTree, start, run } from './p8-common.mjs';

const files = linkTree('campus-copy', 'campus');

const ui = await start();
const { js, waitFor, click, check, shot, sleep, text, key } = ui;

const state = () => js(`({
  total: cull.entries.size, visible: cull.grid.items.length, selected: cull.grid.selected.size,
  banner: !document.querySelector('#cull-filter-banner').classList.contains('hidden'),
  bannerText: document.querySelector('#cull-filter-text').textContent,
  count: document.querySelector('#cull-count').textContent,
  selectionText: document.querySelector('#cull-selection').textContent,
})`);
const box = (category, value) => `#cull-facets input[data-category="${category}"][data-value="${value}"]`;
const facetCount = (category, value) => js(`Number(document.querySelector(${JSON.stringify(box(category, value))}).closest('.facet').querySelector('.facet-count').textContent)`);
const redrawn = () => waitFor(`!cull.facetTimer`, 5000, '筛选面板刷新');
async function toggle(category, value) {
  await redrawn();
  await click(box(category, value));
  await redrawn();
}

await run(ui, async () => {
  await ui.openCull('campus', 1000);
  const all = await state();
  // 列表里不含 6 个 .xmp。
  check(all.total === files - 6 && all.visible === all.total, `打开 campus-copy：${all.total} 个文件全部可见`);
  check(!all.banner, '没有筛选时没有提示条');

  await click('#cull-filter-toggle');
  await redrawn();
  check(await facetCount('minStars', '3') === 107 && await facetCount('stars', '3') === 107, '「3 星及以上」「3 星」选项旁的数量都是 107');
  await toggle('minStars', '3');
  const three = await state();
  check(three.visible === 107, '筛选「3 星及以上」得 107 个');
  check(await js(`cull.grid.items.every((e) => e.kind === 'jpeg' && e.rating === 3)`), '都是 3 星 JPG');
  check(three.banner && three.bannerText.includes('107') && three.bannerText.includes(String(all.total - 107)),
    `顶部提示可见：「${three.bannerText}」`);
  const bannerBox = await js(`(() => { const r = document.querySelector('#cull-filter-banner').getBoundingClientRect(); return { h: r.height, top: r.top, grid: cull.grid.view.getBoundingClientRect().top }; })()`);
  check(bannerBox.h >= 24 && bannerBox.top < bannerBox.grid, '提示条在列表上方');
  check(three.count.includes('107') && three.count.includes(String(all.total)), `数量显示「${three.count}」`);
  check(await js(`document.querySelectorAll('#cull-grid .cell .badge-rating:not(.hidden)').length > 0
    && [...document.querySelectorAll('#cull-grid .cell .badge-rating:not(.hidden)')].every((b) => b.textContent === '★★★')`), '缩略图上显示三颗星');
  await shot('three-stars');

  // Ctrl+A：焦点在列表上。
  await js(`(() => { cull.grid.view.focus(); return true; })()`);
  await key('a', 2);
  const selected = await state();
  check(selected.selected === 107 && selected.visible === 107, `Ctrl+A 选中 ${selected.selected} 个 = 可见数量`);
  check(selected.selectionText.includes('107'), `状态栏「${selected.selectionText}」`);
  check(await js(`[...cull.grid.selected].every((p) => cull.grid.indexOf.has(p))`), '选中的全是看得见的');

  // 一键清除。
  await click('#cull-filter-clear');
  const cleared = await state();
  check(cleared.visible === all.total && !cleared.banner, `一键清除后恢复全部 ${cleared.visible} 个，提示条消失`);
  check(await js(`![...document.querySelectorAll('#cull-facets input')].some((i) => i.checked)`) || (await redrawn(), true), '筛选面板里的勾选清掉');
  await redrawn();
  check(await js(`![...document.querySelectorAll('#cull-facets input')].some((i) => i.checked)`), '没有勾着的选项');

  // 焦点在筛选面板上（刚用鼠标勾过）时 Ctrl+A 同样只选可见的。
  await toggle('type', 'video');
  const videos = (await state()).visible;
  await key('a', 2);
  check(videos === 5 && (await state()).selected === 5, `只看视频 ${videos} 个，焦点在勾选框上按 Ctrl+A 选中 5 个`);
  await click('#cull-filter-clear');

  // 全选之后再筛选：被隐藏的不留在选择里（R11.7）。
  await js(`(() => { cull.grid.view.focus(); return true; })()`);
  await key('a', 2);
  check((await state()).selected === all.total, '没有筛选时 Ctrl+A 选中全部');
  await redrawn();
  await toggle('minStars', '3');
  check((await state()).selected === 107, '再筛选后，被隐藏的文件不再算选中（剩 107 个）');
  await click('#cull-filter-clear');
  check((await state()).selected === 107, '清除筛选后隐藏过的文件不会自己变回选中');

  // 组合：同类并集、异类交集；选项旁的数量等于实际结果。
  await redrawn();
  const rawCount = await facetCount('type', 'raw');
  await toggle('type', 'raw');
  check((await state()).visible === rawCount, `只看 RAW：${rawCount} 个（与选项旁数量一致）`);
  check(await facetCount('minStars', '3') === 0, '只看 RAW 时「3 星及以上」旁显示 0');
  await toggle('minStars', '3');
  const none = await state();
  check(none.visible === 0 && none.banner, 'RAW 且 3 星及以上：0 个，提示条仍在');
  const message = await text('#cull-message');
  check(message === await js(`T('cull.filter.nothing')`), `列表里说明「${message}」`);
  await shot('nothing-matches');
  await toggle('type', 'jpeg');
  check((await state()).visible === 107, '再加 JPEG（同类并集）后是 107 个');
  await click('#cull-filter-reset');
  check((await state()).visible === all.total, '面板里的「清除筛选」同样有效');

  // 其它类别：相机、拍摄日期。
  await redrawn();
  const cameras = await js(`[...document.querySelectorAll('#cull-facets input[data-category="camera"]')].map((i) => i.dataset.value).filter((v) => v !== 'unknown')`);
  check(cameras.length >= 2, `相机选项：${cameras.join('、')}`);
  for (const camera of cameras.slice(0, 2)) {
    const n = await facetCount('camera', camera);
    await toggle('camera', camera);
    check((await state()).visible === n && await js(`cull.grid.items.every((e) => e.camera === ${JSON.stringify(camera)})`), `按相机 ${camera}：${n} 个`);
    await toggle('camera', camera);
  }
  const groups = await js(`[...document.querySelectorAll('#cull-facets .facet-group')].map((g) => g.dataset.group)`);
  check(['type', 'stars', 'label', 'reject', 'camera', 'date', 'shape', 'iso', 'aperture', 'focal', 'lens'].every((g) => groups.includes(g)),
    `筛选面板有全部类别：${groups.join(' ')}`);

  // 换文件夹时筛选清掉，免得以为照片丢了。
  await toggle('minStars', '3');
  await click('#cull-tree .tree-row[data-path="campus"] .tree-toggle').catch(() => {});
  await sleep(300);
  if (!await js(`cull.expanded.has('campus')`)) await click('#cull-tree .tree-row[data-path="campus"] .tree-toggle');
  await waitFor(`!!document.querySelector('#cull-tree .tree-row[data-path="campus/2026.11.27 - Campus Cup"]')`, 5000, '展开');
  await ui.chooseFolder('campus/2026.11.27 - Campus Cup', 1000);
  check(!(await state()).banner && (await state()).visible === all.total, '换文件夹后筛选已清除');
  await shot('end');
});
