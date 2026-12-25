// 项目文件夹结构的规则（纯函数，不碰界面和后端；单元测试见 app/ui-test/unit/structure.test.mjs）。
//
// - 「来源」是后端给的最小单位 view.structure.sources 里的一项：一台相机 × 一天 × 一种类型。
//   编辑器里可以把几天合并显示，但去处始终按最小单位记，合并、拆开都不丢设置。
// - 「文件夹」用相对项目文件夹的路径表示（`/` 分隔），项目文件夹本身是空串。
// - 每个来源始终有去处：没有指定（或连线被删掉）就是项目文件夹本身。
'use strict';

(function () {
  /** 每种类型包含的扩展名，常见的在前。与 core::structure 的 FileType::of_name 一致（单元测试核对）；其他：其余全部文件。 */
  const EXTENSIONS = {
    raw: ['RAF', 'NEF', 'ARW', 'CR3', 'DNG', 'CR2', 'NRW', 'SR2', 'CRW', 'RW2', 'ORF', 'PEF', 'SRW', 'RWL', '3FR', 'FFF', 'IIQ', 'X3F', 'GPR'],
    jpeg: ['JPG', 'JPEG'],
    heif: ['HEIC', 'HEIF', 'HIF'],
    mov: ['MOV'],
    mp4: ['MP4', 'M4V'],
    video: ['AVI', 'MTS', 'MXF', 'CRM', 'M2TS', 'MKV', 'INSV', '360'],
    audio: ['WAV', 'MP3', 'M4A', 'AAC', 'AIF', 'AIFF', 'FLAC'],
    other: [],
  };
  const TYPES = Object.keys(EXTENSIONS);
  /** 最常用的结构：新建模板的起点，也是第 3 步的「按类型分类」。没列出的类型进项目文件夹。 */
  const BASIC = {
    folders: ['RAW', 'JPEG', 'VIDEO'], raw: 'RAW', jpeg: 'JPEG', heif: 'JPEG', mov: 'VIDEO', mp4: 'VIDEO', video: 'VIDEO', audio: '', other: '', by_camera: 'none',
  };
  /** 与 core::structure 的上限一致；界面上手动新建最多到 UI_DEPTH 层，给「按相机」留一层。 */
  const MAX_DEPTH = 4;
  const UI_DEPTH = 3;
  const MAX_FOLDERS = 40;
  const UNKNOWN = 'unknown';
  const RESERVED = /^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\..*)?$/i;

  const keyOf = (b) => [b.camera, b.date, b.kind].join('\n');
  const same = (a, b) => a.toLowerCase() === b.toLowerCase();
  const parentOf = (path) => (path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '');
  const nameOf = (path) => path.slice(path.lastIndexOf('/') + 1);
  const depthOf = (path) => (path ? path.split('/').length : 0);
  const join = (...parts) => parts.filter(Boolean).join('/');
  const inside = (path, base) => same(path, base) || path.toLowerCase().startsWith(`${base.toLowerCase()}/`);

  /** 整理一个文件夹名；不能用时返回 null。 */
  function cleanName(raw) {
    // eslint-disable-next-line no-control-regex
    const name = String(raw || '').replace(/[\\/:*?"<>|\u0000-\u001f]/g, '').trim().replace(/[.\s]+$/, '');
    return !name || name.length > 100 || RESERVED.test(name) ? null : name;
  }

  /** 文件夹改名的问题代码：name_bad / name_used；没有问题为 null。 */
  function nameProblem(folders, path, raw) {
    const name = cleanName(raw);
    if (!name) return 'name_bad';
    const to = join(parentOf(path), name);
    return folders.some((f) => same(f, to) && !same(f, path)) ? 'name_used' : null;
  }

  const find = (folders, path) => folders.find((f) => same(f, path));

  /** 加进文件夹清单（连同上级）；已有同名的（不分大小写）就用已有的写法。返回实际路径。 */
  function ensure(folders, path) {
    let at = '';
    for (const part of path.split('/').filter(Boolean)) {
      const next = join(at, part);
      const known = find(folders, next);
      if (!known) folders.push(next);
      at = known || next;
    }
    return at;
  }

  /** 按树的顺序排：上级在前，同级按加入的先后。 */
  function treeOrder(folders) {
    const out = [];
    const walk = (parent) => {
      for (const f of folders) {
        if (same(parentOf(f), parent)) {
          out.push(f);
          walk(f);
        }
      }
    };
    walk('');
    return out;
  }

  /** 在 `parent` 下起一个没用过的名字。 */
  function freeName(folders, parent, base) {
    for (let n = 1; ; n++) {
      const name = n === 1 ? base : `${base} ${n}`;
      if (!find(folders, join(parent, name))) return name;
    }
  }

  // ---------- 相机 ----------

  /** 有文件要拷的、认得出的相机。 */
  function knownCameras(sources) {
    return [...new Set(sources.filter((s) => s.files > 0 && s.camera !== UNKNOWN).map((s) => s.camera))];
  }
  const isMulti = (sources) => knownCameras(sources).length > 1;

  /** 没有手动选时用哪种结构：默认模板 → 保留相机文件夹 → 多台相机按相机分 → 全部放一起。 */
  function autoChoice(settings, sources) {
    if (settings.default_template && settings.folder_templates.some((t) => t.id === settings.default_template)) {
      return `template:${settings.default_template}`;
    }
    if (settings.layout === 'preserve_structure') return 'preserve_structure';
    return isMulti(sources) ? 'camera' : 'flat';
  }

  // ---------- 预设的去处 ----------

  const templateOf = (settings, choice) => (choice.startsWith('template:')
    ? settings.folder_templates.find((t) => t.id === choice.slice('template:'.length)) || null : null);

  /**
   * 一种预设展开成 { folders, assign }。folders 是树里的全部文件夹；assign：来源 → 文件夹。
   * cameraFolders：相机键 → 后端建议的文件夹名。
   */
  function expand(choice, settings, sources, cameraFolders) {
    const folders = [];
    const assign = new Map();
    const multi = isMulti(sources);
    const template = templateOf(settings, choice);
    const split = template && multi ? template.by_camera : 'none';
    const cam = (s) => (s.camera === UNKNOWN ? '' : cameraFolders[s.camera] || '');
    // 相机在外层时，类型文件夹建在各相机里面；模板里其余的文件夹照样建在项目文件夹下。
    const typed = template ? new Set(TYPES.map((t) => template[t].toLowerCase()).filter(Boolean)) : new Set();
    if (template) {
      for (const f of template.folders) {
        if (split !== 'outer' || ![...typed].some((t) => inside(t, f))) ensure(folders, f);
      }
    }
    if (choice === 'type') for (const f of BASIC.folders) if (sources.some((s) => BASIC[s.kind] === f)) ensure(folders, f);
    for (const s of sources) {
      let to = '';
      if (choice === 'camera') to = cam(s);
      else if (choice === 'type') to = BASIC[s.kind] || '';
      else if (template) {
        const type = template[s.kind] || '';
        if (split === 'outer') to = join(cam(s), type);
        else if (split === 'inner') to = join(type, cam(s));
        else to = type;
      }
      assign.set(keyOf(s), ensure(folders, to));
    }
    return { folders, assign };
  }

  /**
   * 自定义时来源变了（换了拷贝范围、重新分析）：已有的保持；新出现的跟着同一台相机的同类型文件，
   * 再不行跟着同一台相机，都没有就进项目文件夹。
   */
  function reconcile(assign, sources) {
    const next = new Map(assign);
    const split = (key) => key.split('\n');
    const vote = (match) => {
      const count = new Map();
      for (const [key, folder] of assign) if (match(split(key))) count.set(folder, (count.get(folder) || 0) + 1);
      return [...count].sort((a, b) => b[1] - a[1])[0]?.[0];
    };
    for (const s of sources) {
      const key = keyOf(s);
      if (next.has(key)) continue;
      next.set(key, vote(([c, , k]) => c === s.camera && k === s.kind) ?? vote(([c]) => c === s.camera) ?? '');
    }
    return next;
  }

  // ---------- 素材卡 ----------

  const amount = (s, grouped) => (grouped ? [s.grouped_files, s.grouped_bytes] : [s.files, s.bytes]);

  /**
   * 编辑器左边的素材卡：每台相机一个框（byDate 时每台相机每天一个），框里是实际有文件的类型。
   * grouped：多个项目时只数会拷的分组里的文件。
   */
  function cards(sources, { byDate, grouped } = {}) {
    const out = new Map();
    for (const s of sources) {
      const [files, bytes] = amount(s, grouped);
      if (!files) continue;
      const id = join(s.camera, byDate ? s.date : '');
      if (!out.has(id)) out.set(id, { id, camera: s.camera, days: new Set(), types: new Map() });
      const card = out.get(id);
      card.days.add(s.date);
      if (!card.types.has(s.kind)) card.types.set(s.kind, { kind: s.kind, files: 0, bytes: 0, keys: [] });
      const t = card.types.get(s.kind);
      t.files += files;
      t.bytes += bytes;
      t.keys.push(keyOf(s));
    }
    const first = (c) => [...c.days].sort()[0];
    return [...out.values()]
      .sort((a, b) => (a.camera === UNKNOWN) - (b.camera === UNKNOWN) || (a.camera < b.camera ? -1 : a.camera > b.camera ? 1 : 0) || first(a).localeCompare(first(b)))
      .map((c) => ({ ...c, days: [...c.days].sort(), types: TYPES.filter((k) => c.types.has(k)).map((k) => c.types.get(k)) }));
  }

  /** 每个文件夹直接收到多少文件（不含子文件夹）。 */
  function counts(sources, assign, grouped) {
    const out = new Map();
    for (const s of sources) {
      const [files, bytes] = amount(s, grouped);
      const folder = assign.get(keyOf(s)) ?? '';
      const c = out.get(folder) || { files: 0, bytes: 0 };
      c.files += files;
      c.bytes += bytes;
      out.set(folder, c);
    }
    return out;
  }

  // ---------- 改文件夹 ----------

  /** 改名。返回 { folders, map }（map：旧路径 → 新路径的函数）；名字不能用或重名时返回 null。 */
  function rename(folders, path, raw) {
    if (nameProblem(folders, path, raw)) return null;
    const to = join(parentOf(path), cleanName(raw));
    const map = (f) => (f && inside(f, path) ? to + f.slice(path.length) : f);
    return { folders: folders.map(map), map };
  }

  /** 删除一个文件夹（连同它的子文件夹）；存入其中的类型改回项目文件夹。 */
  function remove(folders, path) {
    return { folders: folders.filter((f) => !inside(f, path)), map: (f) => (f && inside(f, path) ? '' : f) };
  }

  const canAdd = (folders, parent) => depthOf(parent) < UI_DEPTH && folders.length < MAX_FOLDERS;

  // ---------- 发给后端 ----------

  /** start_copy 的 `structure`。folders 只列没有文件进去、但也要建出来的；其余写文件时自然会建。 */
  function request(choice, folders, assign, sources) {
    if (choice === 'flat' || choice === 'preserve_structure') return { mode: choice, folders: [], routes: [] };
    const used = new Set(sources.filter((s) => s.files > 0).map((s) => (assign.get(keyOf(s)) ?? '').toLowerCase()));
    const routes = sources.map((s) => ({ camera: s.camera, date: s.date, kind: s.kind, folder: assign.get(keyOf(s)) ?? '' }));
    return { mode: 'custom', folders: treeOrder(folders).filter((f) => !used.has(f.toLowerCase())), routes };
  }

  // ---------- 模板 ----------

  /** 保存前检查一个模板，返回问题代码（没有问题为 null）。 */
  function templateProblem(template, all) {
    const name = template.name.trim();
    if (!name) return 'name_empty';
    if (all.some((t) => t !== template && same(t.name.trim(), name))) return 'name_taken';
    return null;
  }

  const rules = {
    TYPES, EXTENSIONS, BASIC, UNKNOWN, MAX_DEPTH, UI_DEPTH, MAX_FOLDERS, keyOf, parentOf, nameOf, depthOf, cleanName, nameProblem, ensure, treeOrder, freeName, knownCameras, isMulti,
    autoChoice, templateOf, expand, reconcile, cards, counts, rename, remove, canAdd, request, templateProblem,
  };
  if (typeof module !== 'undefined' && module.exports) module.exports = rules;
  else window.StructureRules = rules;
})();
