// 项目文件夹结构的界面：第 3 步里这次拷贝怎么归入子文件夹，和设置里的结构模板。
// 规则在 structure-rules.js，节点图在 nodegraph.js。依赖 app.js 的 $ / el / bytes / state 和 grouping.js。
//
// 两处都用同一个全屏编辑器（flowEditor）：
// - 第 3 步：页面上只有结构的选项和摘要，「编辑结构」打开编辑器，返回即用于这次拷贝。改过就变成「自定义」，
//   只对这次插卡有效；要每次都用的在设置里建模板。
// - 设置里的模板：返回即保存这一个模板，不带上设置页里别的没保存的改动。
'use strict';

const structure = {
  settings: { layout: 'flat', default_template: '', folder_templates: [] },
  choice: null, // 用户选的；null 为自动（StructureRules.autoChoice）
  byDate: false, // 编辑器里每天一个框
  folders: [], // 自定义时的文件夹树
  assign: new Map(), // 自定义时：来源 → 文件夹
};

const structureSources = () => (grouping.view ? grouping.view.structure.sources : []);
const structureChoice = () => structure.choice ?? StructureRules.autoChoice(structure.settings, structureSources());
const plainChoice = (choice) => choice === 'flat' || choice === 'preserve_structure';

/** 换了卡：回到自动。 */
function resetStructure() {
  Object.assign(structure, { choice: null, byDate: false, folders: [], assign: new Map() });
  if (flowEditor.mode === 'copy') hideFlowEditor(); // 换了卡：编辑的是上一张卡的结构
}

/** 设置变了或启动时：取默认结构和模板。选着的模板被删掉时回到自动。 */
async function loadStructureSettings() {
  try {
    const { layout, default_template, folder_templates } = await api.getSettings();
    structure.settings = { layout, default_template, folder_templates };
  } catch { /* 取不到就按默认的来 */ }
  const { choice } = structure;
  if (choice && choice.startsWith('template:') && !StructureRules.templateOf(structure.settings, choice)) structure.choice = null;
  renderStructure();
  updateStartButton();
}

/** 现在的结构：{ choice, folders, assign }。 */
function currentStructure() {
  const choice = structureChoice();
  const sources = structureSources();
  if (choice === 'custom') {
    structure.assign = StructureRules.reconcile(structure.assign, sources);
    return { choice, folders: structure.folders, assign: structure.assign };
  }
  return presetStructure(choice);
}

/** 一种预设展开的样子。 */
function presetStructure(choice) {
  const names = Object.fromEntries((grouping.view ? grouping.view.structure.cameras : []).map((c) => [c.key, c.folder || '']));
  return { choice, ...StructureRules.expand(choice, structure.settings, structureSources(), names) };
}

/** 不能开始的原因：结构要靠拍摄信息，信息还没读完。 */
function structureBlocker() {
  const sure = plainChoice(structure.choice);
  if (!sure && grouping.status === 'running') return T('structure.waiting');
  if (!plainChoice(structureChoice()) && !grouping.view) return T('structure.not_ready');
  return null;
}

function structureRequest() {
  const { choice, folders, assign } = currentStructure();
  return StructureRules.request(choice, folders, assign, structureSources());
}

// ---------- 第 3 步 ----------

function structureNote(choice, multi) {
  if (choice === 'preserve_structure') return T('structure.note.preserve');
  if (multi) {
    const labels = new Map(grouping.view.structure.cameras.map((c) => [c.key, c.label]));
    const cameras = StructureRules.knownCameras(structureSources()).map((k) => labels.get(k));
    return T('structure.note.cameras', { count: cameras.length, cameras: cameras.join(T('structure.note.join')) });
  }
  if (choice === 'flat') return T('structure.note.flat');
  if (!grouping.view && grouping.status !== 'running') return T('structure.not_ready');
  return '';
}

/** 可选的结构；preserve：是否列出「保留原始目录结构」（编辑器里不能编辑它）。 */
function fillStructureChoices(select, choice, preserve) {
  const options = [['flat', T('structure.choice.flat')]];
  if (choice === 'camera' || StructureRules.isMulti(structureSources())) options.push(['camera', T('structure.choice.camera')]);
  options.push(['type', T('structure.choice.type')]);
  for (const t of structure.settings.folder_templates) options.push([`template:${t.id}`, T('structure.choice.template', { name: t.name })]);
  if (preserve) options.push(['preserve_structure', T('structure.choice.preserve')]);
  if (choice === 'custom') options.push(['custom', T('structure.choice.custom')]);
  select.replaceChildren(...options.map(([value, text]) => el('option', { value }, text)));
  select.value = choice;
}

const projectFolderName = () => (multiMode() ? T('structure.root_each') : (state.preview && state.preview.folder_name) || T('structure.root'));
const amountText = (files, size) => `${T('structure.graph.files', { count: files })} · ${bytes(size)}`;

function renderStructure() {
  const sources = structureSources();
  const now = currentStructure();
  fillStructureChoices($('structure-choice'), now.choice, true);
  const note = $('structure-note');
  note.textContent = structureNote(now.choice, StructureRules.isMulti(sources));
  note.title = note.textContent;
  $('structure-edit').classList.toggle('hidden', !grouping.view || !sources.length || now.choice === 'preserve_structure');
  renderStructureSummary(now, sources);
}

/** 摘要：每个子文件夹一项，写明存入多少文件；一个子文件夹都没有时不显示（上面的说明已经写了）。 */
function renderStructureSummary({ folders, assign }, sources) {
  const list = $('structure-summary');
  const count = StructureRules.counts(sources, assign, multiMode());
  const rows = !grouping.view || !folders.length ? [] : ['', ...StructureRules.treeOrder(folders)]
    .map((path) => ({ path, files: count.get(path)?.files || 0 }))
    // 只有下级、自己不收文件的文件夹不单列；空文件夹要列出来。
    .filter((x) => x.files || (x.path && !folders.some((f) => StructureRules.parentOf(f) === x.path)));
  list.classList.toggle('hidden', !rows.length);
  const shown = rows.length > 9 ? rows.slice(0, 8) : rows;
  list.replaceChildren(...shown.map(({ path, files }) => {
    const name = path ? path.replaceAll('/', ' / ') : projectFolderName();
    return el('li', { class: files ? '' : 'empty', title: name }, icon('folder'), el('b', { class: 'ellipsis' }, name),
      el('span', { class: 'num' }, files ? T('structure.graph.files', { count: files }) : T('structure.template.empty_folder')));
  }));
  if (shown.length < rows.length) list.append(el('li', { class: 'more' }, T('structure.summary.more', { count: rows.length - shown.length })));
}

const TYPE_TONES = { raw: '0', jpeg: '1', heif: '1', mov: '2', mp4: '2', video: '2', audio: '3', other: 'x' };

/** 编辑器里的一个类型。sub 省略时第二行写扩展名。 */
function typeItem(kind, id, keys, sub) {
  const all = StructureRules.EXTENSIONS[kind];
  const ext = all.length ? all.slice(0, 5).join(' ') + (all.length > 5 ? ' …' : '') : T('structure.type.other_note');
  return { id, keys, tone: TYPE_TONES[kind], name: T(`structure.type.${kind}`), ext: sub ? ext : null, extAll: all.join(' ') || ext, sub: sub || ext };
}

/** 第 3 步：每台相机一个框，只列实际有的类型。 */
function copyCards() {
  const { cameras } = grouping.view.structure;
  const cards = StructureRules.cards(structureSources(), { byDate: splitDates(), grouped: multiMode() });
  return cards.map((c, i) => ({
    id: c.id,
    title: cameras.find((x) => x.key === c.camera)?.label || T('group.camera.unknown'),
    sub: splitDates() ? c.days[0] : null,
    foot: i === cards.length - 1 ? T('structure.card_note') : null,
    types: c.types.map((t) => typeItem(t.kind, `${c.id}\n${t.kind}`, t.keys, amountText(t.files, t.bytes))),
  }));
}
// 分成多个项目时日期已经由分组决定。
const canSplitDates = () => !multiMode() && new Set(structureSources().map((s) => s.date)).size > 1;
const splitDates = () => structure.byDate && canSplitDates();

function structureChanged() {
  renderStructure();
  updateStartButton();
}

// ---------- 全屏编辑器 ----------

const flowEditor = {
  mode: null, // 开着的是哪一种：'copy'（这次拷贝）/ 'template'（设置里的模板）
  graph: null,
  template: null, // 正在编辑的模板（副本）
  sources: [], // 第 3 步：打开时的来源
  before: '', // 打开时的样子：没改过就不用保存
  busy: false,
  inert: [],
  back: null, // 关掉后焦点回到哪里
};

function showFlowEditor(mode, back) {
  Object.assign(flowEditor, { mode, back, busy: false });
  const box = $('flow-editor');
  box.classList.remove('hidden');
  $('flow-template').classList.toggle('hidden', mode !== 'template');
  $('flow-copy').classList.toggle('hidden', mode !== 'copy');
  $('flow-back-note').textContent = T(mode === 'template' ? 'structure.editor.saves' : 'structure.editor.applies');
  $('flow-back').title = $('flow-back-note').textContent;
  $('flow-pair').classList.add('hidden');
  flowError('');
  // 盖住的页面不能再用键盘走到。
  flowEditor.inert = [...document.body.children].filter((n) => n !== box && !n.inert && !/^(SCRIPT|STYLE)$/.test(n.tagName) && !/^mock-/.test(n.className));
  for (const n of flowEditor.inert) n.inert = true;
}

function hideFlowEditor() {
  if (!flowEditor.mode) return;
  $('flow-editor').classList.add('hidden');
  for (const n of flowEditor.inert) n.inert = false;
  const { back } = flowEditor;
  Object.assign(flowEditor, { mode: null, template: null, sources: [], inert: [], back: null, busy: false });
  const node = back && back();
  if (node) node.focus({ preventScroll: true });
}

function flowError(text) {
  $('flow-error').textContent = text;
  $('flow-error').classList.toggle('hidden', !text);
}

/** 结构变了：撤销按钮、配对提示、结构下拉框跟着变。 */
function flowChanged(doc) {
  $('flow-undo').disabled = !flowEditor.graph.canUndo();
  if (flowEditor.mode === 'copy') fillStructureChoices($('flow-choice'), doc.choice, false);
  else $('flow-pair').classList.toggle('hidden', doc.links.get('raw') === doc.links.get('jpeg'));
}

/** 文件夹节点的第二行：模板写存入的类型，拷贝写文件数。 */
function describeFolder(path, doc) {
  if (flowEditor.mode === 'copy') {
    const c = StructureRules.counts(flowEditor.sources, doc.links, multiMode()).get(path);
    if (c && c.files) return { sub: amountText(c.files, c.bytes) };
  } else {
    const kinds = StructureRules.TYPES.filter((k) => doc.links.get(k) === path).map((k) => T(`structure.type.${k}`));
    if (kinds.length) return { sub: kinds.join(T('structure.note.join')) };
  }
  return { sub: T(path === '' || doc.folders.some((f) => StructureRules.parentOf(f) === path) ? 'structure.graph.empty' : 'structure.template.empty_folder') };
}

function openCopyEditor() {
  if (!grouping.view || !structureSources().length) return;
  showFlowEditor('copy', () => $('structure-edit'));
  flowEditor.sources = structureSources();
  $('flow-date-row').classList.toggle('hidden', !canSplitDates());
  $('flow-date').checked = splitDates();
  const { choice, folders, assign } = currentStructure();
  flowEditor.graph.load({ cards: copyCards(), rootName: projectFolderName(), doc: { choice, folders, links: assign } });
  $('flow-back').focus({ preventScroll: true });
}

function applyCopyEditor() {
  const { choice, folders, links } = flowEditor.graph.doc();
  if (choice !== structureChoice()) structure.choice = choice;
  if (choice === 'custom') {
    structure.folders = folders;
    structure.assign = links;
  }
  hideFlowEditor();
  structureChanged();
}

/** t：现有的模板，或刚建好、还没保存的新模板（fresh）。 */
function openTemplateEditor(t, fresh = false) {
  showFlowEditor('template', () => [...document.querySelectorAll('.template-edit')].find((n) => n.dataset.id === t.id));
  flowEditor.template = { ...t };
  flowEditor.before = fresh ? '' : JSON.stringify(t);
  const name = $('flow-name');
  name.value = t.name;
  name.classList.remove('bad');
  $('flow-camera').value = t.by_camera;
  const { TYPES } = StructureRules;
  flowEditor.graph.load({
    cards: [{ id: 'card', title: T('structure.card'), foot: T('structure.card_note'), types: TYPES.map((k) => typeItem(k, k, [k])) }],
    rootName: T('structure.root'),
    doc: { folders: t.folders, links: new Map(TYPES.map((k) => [k, t[k]])) },
  });
  (fresh ? name : $('flow-back')).focus({ preventScroll: true });
  if (fresh) name.select();
}

function editedTemplate() {
  const { folders, links } = flowEditor.graph.doc();
  return { ...flowEditor.template, name: $('flow-name').value.trim(), by_camera: $('flow-camera').value, folders: [...folders], ...Object.fromEntries(links) };
}

/** 模板名称的问题就地写在顶栏下面。 */
function checkTemplateName() {
  const t = editedTemplate();
  const code = StructureRules.templateProblem(t, draft.folder_templates.filter((x) => x.id !== t.id));
  $('flow-name').classList.toggle('bad', !!code);
  flowError(code ? T(`structure.template.${code}`, { name: t.name }) : '');
  return !code;
}

async function saveTemplateEditor() {
  if (!checkTemplateName()) {
    $('flow-name').focus();
    return;
  }
  const t = editedTemplate();
  if (JSON.stringify(t) !== flowEditor.before) {
    flowEditor.busy = true;
    try {
      const saved = (await api.saveFolderTemplate(t)).folder_templates.find((x) => x.id === t.id);
      // 设置页的草稿里也换成新的，其余没保存的改动原样留着。
      const at = draft.folder_templates.findIndex((x) => x.id === t.id);
      if (at < 0) draft.folder_templates.push(saved);
      else draft.folder_templates[at] = saved;
      loadStructureSettings();
    } catch (e) {
      flowEditor.busy = false;
      flowError(String(e));
      return;
    }
  }
  renderTemplates();
  hideFlowEditor();
}

/** 返回：保存（模板）或用于这次拷贝。文件夹名、模板名称不能用时留在编辑器里。 */
function closeFlowEditor() {
  if (flowEditor.busy || !flowEditor.graph.commit()) return;
  if (flowEditor.mode === 'template') saveTemplateEditor();
  else applyCopyEditor();
}

/** Esc：先取消选着的节点，再按一次才返回。 */
function escapeFlowEditor() {
  if (!flowEditor.graph.cancel()) closeFlowEditor();
}

function bindFlowEditor() {
  flowEditor.graph = createNodeGraph($('flow-graph'), { describe: describeFolder, changed: flowChanged, hint: (text) => { $('flow-hint').textContent = text; } });
  $('flow-back').addEventListener('click', closeFlowEditor);
  $('flow-undo').addEventListener('click', () => flowEditor.graph.undo());
  $('flow-tidy').addEventListener('click', () => { if (flowEditor.graph.commit()) flowEditor.graph.tidy(); });
  $('flow-choice').addEventListener('change', () => {
    // 开着编辑器时卡上内容变了、正在重新读取：这时没有来源可以展开，保持现在的结构。
    if (!grouping.view) { flowChanged(flowEditor.graph.doc()); return; }
    const { choice, folders, assign } = presetStructure($('flow-choice').value);
    flowEditor.graph.replace({ choice, folders, links: assign });
  });
  $('flow-date').addEventListener('change', () => {
    if (!grouping.view) { $('flow-date').checked = structure.byDate; return; }
    structure.byDate = $('flow-date').checked;
    flowEditor.graph.setCards(copyCards());
  });
  const name = $('flow-name');
  name.addEventListener('focus', () => { name.dataset.before = name.value; });
  name.addEventListener('input', checkTemplateName);
  name.addEventListener('keydown', (e) => {
    if (e.isComposing || (e.key !== 'Enter' && e.key !== 'Escape')) return;
    e.preventDefault();
    e.stopPropagation(); // Esc 只取消改名，不离开编辑器
    if (e.key === 'Escape') {
      name.value = name.dataset.before;
      checkTemplateName();
    }
    name.blur();
  });
  $('flow-editor').addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z' && e.target.tagName !== 'INPUT') {
      e.preventDefault();
      flowEditor.graph.undo();
    }
  });
}

function chooseStructure(choice) {
  structure.choice = choice;
  structureChanged();
}

function bindStructure() {
  bindFlowEditor();
  $('structure-choice').addEventListener('change', () => chooseStructure($('structure-choice').value));
  $('structure-edit').addEventListener('click', openCopyEditor);
  $('set-template-add').addEventListener('click', () => {
    const names = draft.folder_templates.map((t) => t.name);
    openTemplateEditor({
      id: `t${Date.now().toString(36)}`, name: StructureRules.freeName(names, '', T('structure.template.new_name')), ...StructureRules.BASIC,
    }, true);
  });
}

// ---------- 设置：默认结构和模板 ----------

function templateSummary(t) {
  if (!t.folders.length) return T('structure.template.no_folders');
  return StructureRules.treeOrder(t.folders).join(T('structure.note.join'));
}

function renderTemplates() {
  const row = (value, title, note, tools) => {
    const input = el('input', { type: 'radio', name: 'set-layout', value });
    input.checked = value === (draft.default_template ? `template:${draft.default_template}` : draft.layout);
    input.addEventListener('change', () => {
      const id = value.startsWith('template:') ? value.slice('template:'.length) : '';
      draft.default_template = id;
      if (!id) draft.layout = value;
    });
    return el('div', { class: 'list-row structure-row' },
      el('label', { class: 'choice' }, input, el('span', {}, el('span', {}, title), el('small', {}, note))), tools);
  };
  $('set-structure').replaceChildren(
    row('flat', T('settings.layout.flat'), T('settings.layout.flat_note')),
    row('preserve_structure', T('settings.layout.preserve'), T('settings.layout.preserve_note')),
    ...draft.folder_templates.map((t) => row(`template:${t.id}`, t.name, templateSummary(t), el('span', { class: 'row' },
      el('button', { type: 'button', class: 'btn small template-edit', 'data-id': t.id, onclick: () => openTemplateEditor(t) }, T('structure.template.edit')),
      el('button', { type: 'button', class: 'btn small template-delete', onclick: () => deleteTemplate(t) }, T('structure.template.delete'))))));
}

function deleteTemplate(t) {
  draft.folder_templates = draft.folder_templates.filter((x) => x !== t);
  if (draft.default_template === t.id) {
    draft.default_template = '';
    draft.layout = 'flat';
  }
  renderTemplates();
}
