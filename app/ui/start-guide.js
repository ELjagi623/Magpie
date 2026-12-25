// 「开始拷贝」旁边的引导：不能开始时说清原因，并就地给出能解决它的操作（V3-7）。
//
// 每个原因是 { code, text, tone, actions }：
//   tone   warn 需要用户决定（警示框）/ todo 还差一步 / wait 等一会儿自己会好
//   actions [{ label, run, primary }]，点了立即生效；只改选择或把用户带到位置，从不自动开始拷贝。
// 依赖 app.js、scope.js、grouping.js、storage.js、clearing.js、copying.js。
'use strict';

function blocked(code, text, tone = 'wait', actions = []) {
  return { code, text, tone, actions: actions.filter(Boolean) };
}

const guideAction = (key, run, params = {}, primary = false) => ({ label: T(key, params), run, primary });

// ---------- 把用户带到位置 ----------

/** 滚到第一个看得见的位置，短暂高亮全部，并把键盘焦点放到 focus 上。 */
function spotlight(nodes, focus = null) {
  const list = [nodes].flat().filter((n) => n && !n.classList.contains('hidden'));
  if (!list.length) return;
  const calm = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  list[0].scrollIntoView({ block: 'center', behavior: calm ? 'auto' : 'smooth' });
  for (const n of list) {
    clearTimeout(n.spotTimer);
    n.classList.add('spotlight');
    n.spotTimer = setTimeout(() => n.classList.remove('spotlight'), 1800);
  }
  if (!focus) return;
  focus.focus({ preventScroll: true });
  if (focus.select && focus.type === 'text') focus.select();
}

const focusProject = () => spotlight($('project'), $('project'));

const groupNode = (id, selector) => document.querySelector(`#group-list [data-group="${id}"] ${selector}`);

function focusGroup(id, selector) {
  spotlight(document.querySelector(`#group-list [data-group="${id}"]`), groupNode(id, selector));
}

// ---------- 原因 ----------

function storageGuide() {
  const usable = storageUi.dto.presets.some((p) => p.state === 'connected');
  if (!state.defaultRoot) {
    return blocked('need_root', T('start.need_root'), 'warn',
      [guideAction('start.action.root', () => (usable ? showRootMenu() : chooseRoot(null)), {}, true)]);
  }
  const bad = storageBlocker();
  return bad && blocked('storage', bad, 'warn', [guideAction('start.action.root', showRootMenu, {}, true)]);
}

/** 打开左侧的存储位置菜单。这次点击冒泡到页面时会收起菜单，所以等它过去再打开。 */
function showRootMenu() {
  setTimeout(() => {
    if (!storageUi.menuOpen) openRootMenu();
    ($('root-menu-list').querySelector('button:not(:disabled)') || $('btn-change-root')).focus();
  }, 0);
}

function showJob() {
  selectCard(state.cards.some((c) => c.key === copyJob.cardKey) ? copyJob.cardKey : null);
}

/** 文件夹结构要靠拍摄信息：还没读完时可以等，也可以改成全部放入项目文件夹直接开始。 */
function folderBlocker() {
  const why = structureBlocker();
  return why && blocked('structure', why, grouping.status === 'running' ? 'wait' : 'todo',
    [guideAction('start.action.flat', () => chooseStructure('flat'))]);
}

/** 单文件夹模式：项目名称、日期、目标文件夹。 */
function targetBlocker() {
  // 默认日期取自拍摄时间：还没读完时先不开始，除非用户已经自己选了日期。
  if (!state.dateTouched && grouping.status === 'running') {
    return blocked('date_reading', T('date.reading_blocker'), 'wait',
      [guideAction('start.action.date', () => spotlight($('date'), $('date')))]);
  }
  if (!$('project').value.trim()) {
    return blocked('need_project', T('start.need_project'), 'todo', [guideAction('start.action.project', focusProject)]);
  }
  if (!$('date').value) {
    return blocked('need_date', T('start.need_date'), 'todo', [guideAction('start.action.date', () => spotlight($('date'), $('date')))]);
  }
  const p = state.preview;
  if (!p) return blocked('checking_target', T('start.checking_target'));
  if (!p.ok) return blocked('bad_target', p.error || T('start.need_project'), 'todo', [guideAction('start.action.rename', focusProject)]);
  if (p.exists && state.existsChoice === 'rename') {
    return blocked('rename', T('start.rename'), 'todo', [guideAction('start.action.rename', focusProject)]);
  }
  // 两个选项就在按钮正上方的固定区里，不再重复一遍。
  if (p.exists && state.existsChoice !== 'append') return blocked('exists', T('start.exists_choose'), 'todo');
  return null;
}

/** 现在不能开始的原因；可以开始返回 null。 */
function startBlocker() {
  if (state.running) {
    return blocked('running', T(copyJob.kind === 'copy' ? 'start.running' : 'start.clearing'), 'todo',
      [copyJob.open && !jobVisible() ? guideAction('start.action.progress', showJob) : null]);
  }
  if (state.starting) return blocked('preparing', T('start.preparing'));
  if (verifyRunning()) return blocked('verifying', T('verify.blocker'), 'todo', [guideAction('verify.cancel', cancelVerify)]);
  const storage = storageGuide();
  if (storage) return storage;
  const card = selectedCard();
  if (!card) {
    return state.cards.length
      ? blocked('need_card', T('start.need_card'), 'todo', [guideAction('start.action.card', () => spotlight($('card-list'), $('card-list').querySelector('button')))])
      : blocked('no_card', T('start.no_card'), 'todo', [guideAction('sidebar.add_manual', addManualCard)]);
  }
  // 开始前要先让用户看到哪些文件不认识（扫描失败时按默认全部拷贝处理）。
  if (state.scan.loading || (card.file_count == null && !card.stats_error)) return blocked('scanning', T('scan.checking'));
  return scopeBlocker() || folderBlocker() || (multiMode() ? groupingBlocker() : targetBlocker());
}

// ---------- 显示 ----------

const startGuide = { signature: null, actions: [] };

/** 可以开始时，按钮旁说明这次拷多少（分组模式在上面的汇总行里）。 */
function readyText() {
  const unknownSkipped = state.unknownChoice === 'skip' && state.scan.preview?.unknown.count > 0;
  const counts = scope.mode === 'new_only' && !multiMode() && !unknownSkipped ? classCounts() : null;
  return counts ? T('start.ready', { count: counts.included, size: bytes(counts.includedBytes) }) : '';
}

function updateStartButton() {
  const why = startBlocker();
  const text = why ? why.text : readyText();
  const actions = why ? why.actions : [];
  $('btn-start').disabled = !!why;
  startGuide.actions = actions;
  // 状态经常刷新：内容没变就不重建按钮，否则按下和松开之间换了节点，点击会丢。
  const signature = JSON.stringify([why && why.code, why && why.tone, text, actions.map((a) => a.label)]);
  if (signature === startGuide.signature) return;
  startGuide.signature = signature;
  const hint = $('start-hint');
  hint.textContent = text;
  hint.title = text;
  $('start-guide').dataset.tone = why ? why.tone : 'ready';
  $('start-guide').dataset.code = why ? why.code : '';
  $('start-actions').classList.toggle('hidden', !actions.length);
  $('start-actions').replaceChildren(...actions.map((a, i) => el('button', {
    type: 'button', class: `btn small${a.primary ? ' primary' : ''}`, onclick: () => runGuideAction(i),
  }, a.label)));
}

function runGuideAction(index) {
  const action = startGuide.actions[index];
  if (!action) return;
  action.run();
  // 按钮用完就消失：焦点留在说明上，下一次 Tab 就到「开始拷贝」。不直接给开始按钮，免得按住回车就开拷。
  if (document.activeElement === document.body) $('start-hint').focus({ preventScroll: true });
}
