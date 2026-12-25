// 任务专注视图（拷贝、清卡）：开始后盖住右侧主区，只讲这一个任务；结果也留在同一个地方，由用户
// 点「完成」回到设置界面。还有拷贝的暂停、继续和取消。能不能暂停、会删多少都由后端决定。
// 依赖 app.js 里的 $ / el / icon / bytes / duration / notify / state / setRunning / renderCards /
// cardName，scope.js 里的 scope。
'use strict';

const PHASES = ['scanning', 'copying', 'verifying', 'finishing'];

const copyJob = {
  open: false,       // 有任务在进行，或结果还没被用户收起
  kind: null,        // copy / clear-delete / clear-format
  cardKey: null,
  root: '',
  label: '',
  targets: [],
  running: false,
  phase: null,
  progress: null,    // 最近一次进度（换语言时重画）
  percent: null,
  failed: 0,
  paused: false,
  pausing: false,    // 已经要求暂停，还没真的停下
  cancelling: false,
  titleKey: null,
  form: null,        // 开始时设置界面的样子：看过别的卡再回来时放回去
};

/** 右侧现在该不该显示专注视图：选中的就是任务的那张卡（或那张卡已经拔掉）。 */
function jobVisible() {
  return copyJob.open && (state.selectedKey == null || state.selectedKey === copyJob.cardKey);
}

// ---------- 展开与收起 ----------

const STAGE_MS = 340;
const stage = { shown: false, animate: false, timer: null, anims: [] };

/** 任务开始和收起时有过渡（stage.animate），在卡之间切换时直接换。 */
function syncJobView() {
  const want = jobVisible();
  const animate = stage.animate;
  stage.animate = false;
  if (want !== stage.shown) {
    stage.shown = want;
    moveStage(want, animate);
  }
}

/**
 * 进度区从步骤区最上面的位置长大到铺满，步骤区和底部操作区淡出下移；收起时反过来。
 * 只动 transform 和 opacity。动画期间整块不接受点击；中途又要切换时从头按新方向来。
 */
function moveStage(toJob, animate) {
  const box = $('copy-stage');
  const setup = $('setup-view');
  const view = $('job-view');
  clearTimeout(stage.timer);
  for (const a of stage.anims) a.cancel();
  stage.anims = [];
  setup.classList.remove('hidden');
  view.classList.remove('hidden');
  const settle = () => {
    for (const a of stage.anims) a.cancel();
    stage.anims = [];
    box.classList.remove('moving');
    setup.classList.toggle('hidden', toJob);
    view.classList.toggle('hidden', !toJob);
  };
  const still = !animate || document.hidden || !box.offsetWidth
    || matchMedia('(prefers-reduced-motion: reduce)').matches;
  if (still) {
    settle();
    return;
  }
  box.classList.add('moving');
  const w = box.clientWidth;
  const h = box.clientHeight;
  const small = `translate(20px, 14px) scale(${(w - 40) / w}, ${Math.min(1, 120 / h)})`;
  const run = (node, frames, options = {}) => {
    stage.anims.push(node.animate(toJob ? frames : [...frames].reverse(),
      { duration: STAGE_MS, easing: 'cubic-bezier(.4, 0, .2, 1)', fill: 'both', ...options }));
  };
  run($('job-surface'), [{ transform: small, opacity: 0.7 }, { transform: 'none', opacity: 1 }]);
  for (const node of view.querySelectorAll('.job-scroll, .job-dock')) {
    run(node, [{ transform: 'translateY(-10px)', opacity: 0 }, { transform: 'none', opacity: 1 }],
      toJob ? { delay: 90, duration: STAGE_MS - 90 } : { duration: 160 });
  }
  run(setup.querySelector('.scroll'), [{ transform: 'none', opacity: 1 }, { transform: 'translateY(28px)', opacity: 0 }]);
  run($('copy-dock'), [{ transform: 'none', opacity: 1 }, { transform: 'translateY(64px)', opacity: 0 }]);
  stage.timer = setTimeout(settle, STAGE_MS + 20);
}

// ---------- 打开、结束 ----------

function rememberForm() {
  const { mode, suspect, culled, gone, dates } = scope;
  return {
    session: selectedCard()?.card_session_id ?? null,
    project: $('project').value, date: $('date').value, dateTouched: state.dateTouched, mode: state.mode,
    unknownChoice: state.unknownChoice, scope: { mode, suspect, culled, gone, dates },
  };
}

/** 切回任务的那张卡：换卡时被恢复成默认的选择放回去。 */
function restoreForm() {
  const f = copyJob.form;
  if (!copyJob.open) copyJob.form = null;
  if (!f || f.session !== (selectedCard()?.card_session_id ?? null)) return;
  $('project').value = f.project;
  $('date').value = f.date;
  state.dateTouched = f.dateTouched;
  state.unknownChoice = f.unknownChoice;
  Object.assign(scope, f.scope);
  if (f.mode !== state.mode) setMode(f.mode);
  renderScope();
  invalidatePreview();
  if (grouping.view) loadGrouping();
}

function openJob(info) {
  Object.assign(copyJob, {
    open: true, running: true, phase: null, progress: null, percent: null, failed: 0,
    paused: false, pausing: false, cancelling: false, titleKey: null, targets: [], root: '', label: '',
  }, info);
  copyJob.form = state.selectedKey === copyJob.cardKey ? rememberForm() : null;
  $('result-box').classList.add('hidden');
  $('result-actions').classList.add('hidden');
  const box = $('progress-box');
  box.dataset.kind = copyJob.kind;
  box.classList.toggle('no-speed', copyJob.kind !== 'copy');
  box.classList.remove('hidden');
  $('job-scroll').scrollTop = 0;
  stage.animate = true;
  resetProgress();
  renderJob();
  if (!state.running) setRunning(true);
  else renderCards();
}

/** 拷贝开始；`job` 是后端的概况（CopyJobDto），命令先返回时只知道是哪张卡。 */
function openCopyJob(job) {
  if (copyJob.running && copyJob.kind === 'copy') { // 概况补上来，或重复到达
    Object.assign(copyJob, { targets: job.targets, root: job.card_root, label: job.card_label });
    renderJob();
    return;
  }
  openJob({
    kind: 'copy', cardKey: job.card_key, root: job.card_root, label: job.card_label, targets: job.targets,
    failed: job.failed_files, paused: job.paused, cancelling: job.cancelling, titleKey: 'progress.preparing',
  });
  if (job.phase) onCopyPhase(job.phase);
  if (job.progress) onCopyProgress(job.progress);
  if (jobVisible()) $('progress-title').focus({ preventScroll: true });
}

/** 清卡用同一个视图。kind：clear-delete / clear-format；titleKey 是标题的文案键。 */
function openClearJob(kind, titleKey, cardKey) {
  const c = state.cards.find((x) => x.key === cardKey);
  openJob({ kind, titleKey, cardKey, root: c ? c.root : '', label: c ? c.label : '' });
}

/** 任务结束，准备显示结果（留在原地，不自动跳走）。 */
function finishJob(kind, cardKey) {
  closeCancelDialog();
  if (!copyJob.open) { // 没走到「开始」就结束了（例如没有要拷的文件）
    const c = state.cards.find((x) => x.key === cardKey);
    Object.assign(copyJob, { open: true, root: c ? c.root : '', label: c ? c.label : '', form: null });
    stage.animate = true;
  }
  Object.assign(copyJob, { kind, running: false, paused: false, pausing: false, cancelling: false });
  if (cardKey) copyJob.cardKey = cardKey;
}

/** 收起专注视图，回到设置界面。 */
function closeJob() {
  if (jobVisible()) copyJob.form = null; // 正看着别的卡时留着，回到这张卡再放回去
  copyJob.open = false;
  copyJob.running = false;
  stage.animate = true;
  state.result = null;
  // 任务的卡已经拔掉时没有选中的卡：照平时的规则选一张。
  if (!state.selectedKey && state.cards.length === 1) state.selectedKey = state.cards[0].key;
  renderCards();
}

// ---------- 画 ----------

function resetBar() {
  const fill = $('bar-fill');
  fill.classList.add('no-anim');
  fill.style.width = '0%';
  void fill.offsetWidth; // 立即生效，不做回退动画
  fill.classList.remove('no-anim');
}

function resetProgress() {
  const format = copyJob.kind === 'clear-format';
  resetBar();
  $('progress-pct').textContent = format ? '' : '0%';
  $('progress-files').textContent = '';
  for (const id of ['st-bytes', 'st-speed']) $(id).textContent = '—';
  $('st-eta').textContent = '--:--';
  $('st-elapsed').textContent = '00:00';
  setPath($('progress-file'), '');
  setPath($('progress-dest'), '');
}

/** 一条路径：文件夹部分放不下时截断，文件名始终看得到；悬停看全，也能选中复制。 */
function setPath(node, path) {
  if (node.title === path && node.childElementCount) return;
  const at = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/')) + 1;
  node.title = path;
  node.replaceChildren(el('span', { class: 'path-dir' }, path.slice(0, at)), el('span', { class: 'path-name' }, path.slice(at) || '—'));
}

function joinShown(root, rel) {
  if (!rel) return '';
  return `${root.replace(/[\\/]+$/, '')}\\${rel.replace(/\//g, '\\')}`;
}

function jobTitleKey() {
  if (copyJob.kind !== 'copy') return copyJob.titleKey;
  if (copyJob.phase === 'discarding') return 'progress.phase.discarding';
  if (copyJob.cancelling) return 'progress.cancelling';
  if (copyJob.paused) return 'progress.paused';
  if (copyJob.pausing) return 'progress.pausing';
  return copyJob.phase ? `progress.phase.${copyJob.phase}` : copyJob.titleKey;
}

/** 状态、按钮和路径。进度数字在 renderProgress 里。 */
function renderJob() {
  const j = copyJob;
  const copy = j.kind === 'copy';
  const removing = j.phase === 'discarding' || !copy;
  const verifying = j.phase === 'verifying';
  const tone = removing ? 'clearing' : j.paused ? 'paused' : verifying ? 'verifying' : '';
  $('progress-title').textContent = j.titleKey || j.phase ? T(jobTitleKey()) : '';
  $('progress-dot').className = `act-dot ${tone}`.trim();
  const fill = $('bar-fill');
  fill.classList.remove('clearing', 'paused', 'verifying');
  if (tone) fill.classList.add(tone);
  fill.classList.toggle('indeterminate', j.kind === 'clear-format');
  // 清卡不能取消：写明，并说明只删确认过备份的文件。
  $('progress-no-cancel').classList.toggle('hidden', copy);
  $('progress-note').classList.toggle('hidden', j.kind !== 'clear-delete');
  $('phase-steps').classList.toggle('hidden', !copy || removing);
  const idx = PHASES.indexOf(j.phase);
  for (const s of $('phase-steps').children) {
    const i = PHASES.indexOf(s.dataset.phase);
    s.classList.toggle('current', i === idx);
    s.classList.toggle('done', idx >= 0 && i < idx);
  }
  $('st-bytes-label').textContent = T(removing ? 'progress.deleted' : verifying ? 'progress.verified' : 'progress.copied');
  $('st-failed').textContent = String(j.failed);
  $('st-failed').classList.toggle('bad', j.failed > 0);

  $('job-paths').classList.toggle('hidden', !copy);
  $('job-from').textContent = [j.root, j.label].filter(Boolean).join(' · ') || '—';
  $('job-targets').replaceChildren(...j.targets.map((t) => el('li', {},
    el('span', { class: 'mono' }, t.path),
    el('span', { class: 'num job-target-count' }, T('job.target_files', { count: t.files, size: bytes(t.bytes) })))));

  $('job-actions').classList.toggle('hidden', !copy || !j.running);
  const ending = j.cancelling || j.phase === 'finishing' || j.phase === 'discarding';
  const held = j.paused || j.pausing;
  $('btn-pause').textContent = T(held ? 'progress.continue' : 'progress.pause');
  $('btn-pause').classList.toggle('primary', held);
  $('btn-pause').disabled = ending || (j.pausing && !j.paused);
  $('btn-cancel').disabled = ending;
  let hint = 'job.hint.running';
  if (j.cancelling || j.phase === 'discarding') hint = 'job.hint.discarding';
  else if (held) hint = 'job.hint.paused';
  $('job-hint').textContent = T(hint);
  renderJobBadge();
}

/** 左侧卡片上的一行状态。 */
function jobBadgeText() {
  const j = copyJob;
  if (!j.open) return '';
  if (!j.running) return T(jobVisible() ? 'job.badge.done' : 'job.badge.result');
  let key = 'job.badge.copying';
  if (j.kind !== 'copy') key = 'job.badge.clearing';
  else if (j.cancelling || j.phase === 'discarding') key = 'job.badge.cancelling';
  else if (j.paused) key = 'job.badge.paused';
  else if (j.phase === 'verifying') key = 'job.badge.verifying';
  return j.percent == null ? T(key) : `${T(key)} · ${Math.floor(j.percent)}%`;
}

function renderJobBadge() {
  const node = $('card-job');
  if (!node) return;
  node.textContent = jobBadgeText();
  node.classList.toggle('paused', copyJob.paused);
}

function renderProgress() {
  const p = copyJob.progress;
  if (!p) return;
  const pct = Math.min(100, p.bytes_total > 0 ? (p.bytes_done * 100) / p.bytes_total : 100);
  copyJob.percent = pct;
  $('bar-fill').style.width = `${pct.toFixed(1)}%`;
  $('progress-pct').textContent = `${pct.toFixed(1)}%`;
  $('progress-files').textContent = T('progress.files', { done: p.files_done, total: p.files_total });
  $('st-bytes').textContent = `${bytes(p.bytes_done)} / ${bytes(p.bytes_total)}`;
  const moving = !copyJob.paused && p.phase !== 'discarding'; // 停着和删除时说速度没有意义
  $('st-speed').textContent = !moving ? '—' : `${bytes(Math.round(p.bytes_per_sec))}/s`;
  $('st-eta').textContent = !moving ? '--:--' : duration(p.eta_secs);
  $('st-elapsed').textContent = duration(p.elapsed_secs);
  setPath($('progress-file'), joinShown(copyJob.root, p.current_file));
  setPath($('progress-dest'), p.current_dest || '');
  renderJobBadge();
}

/** 换语言：照现在的状态重画。 */
function relocalizeJob() {
  if (!copyJob.open || !copyJob.running) return;
  renderJob();
  renderProgress();
}

// ---------- 后端事件 ----------

function onCopyPhase(phase) {
  const restart = phase === 'verifying' || phase === 'discarding';
  copyJob.phase = phase;
  if (restart) { // 这两个阶段的进度从 0 重新开始
    copyJob.progress = null;
    copyJob.percent = null;
    resetProgress();
  }
  renderJob();
}

function onCopyProgress(p) {
  copyJob.progress = p;
  renderProgress();
}

function onImportEvent(e) {
  if (e.kind === 'started') {
    openCopyJob(e.job);
    return;
  }
  // 事件比概况先到（不该发生）：至少让进度看得见。
  if (!copyJob.running) openCopyJob(unknownJob(state.lastRequest?.cardKey ?? state.selectedKey));
  if (e.kind === 'phase') onCopyPhase(e.phase);
  else if (e.kind === 'progress') onCopyProgress(e);
  else if (e.kind === 'paused') {
    copyJob.paused = e.paused;
    copyJob.pausing = false;
    renderJob();
    renderProgress();
  } else if (e.kind === 'file_failed') { // 详情在日志和结果页
    copyJob.failed += 1;
    renderJob();
  }
}

function unknownJob(cardKey) {
  const c = state.cards.find((x) => x.key === cardKey);
  return { card_key: cardKey, card_root: c ? c.root : '', card_label: c ? c.label : '', targets: [], failed_files: 0, paused: false, cancelling: false, phase: null, progress: null };
}

// ---------- 暂停、继续、取消 ----------

async function pauseJob() {
  if (copyJob.paused || copyJob.pausing) return;
  copyJob.pausing = true;
  renderJob();
  try {
    await api.pauseCopy();
  } catch (e) {
    copyJob.pausing = false;
    renderJob();
    throw e;
  }
}

async function resumeJob() {
  await api.resumeCopy();
  // 真的又开始了会有事件；还没停下就点了继续时不会有，这里先改掉。
  copyJob.pausing = false;
  copyJob.paused = false;
  renderJob();
}

const cancelDialog = { open: false, wasPaused: false, seq: 0 };

function closeCancelDialog() {
  cancelDialog.open = false;
  cancelDialog.seq += 1;
  $('cancel-modal').classList.add('hidden');
}

/** 先暂停再问：对话框开着时不会继续写，显示的数量也不会变。 */
async function openCancelDialog() {
  if (cancelDialog.open || !copyJob.running) return;
  const seq = ++cancelDialog.seq;
  cancelDialog.open = true;
  cancelDialog.wasPaused = copyJob.paused || copyJob.pausing;
  $('cancel-text').textContent = T('cancel.counting');
  $('cancel-earlier').classList.add('hidden');
  $('cancel-back').textContent = T(cancelDialog.wasPaused ? 'cancel.keep_paused' : 'cancel.keep_copying');
  $('cancel-confirm').textContent = T('cancel.confirm');
  $('cancel-confirm').disabled = true;
  $('cancel-modal').classList.remove('hidden');
  $('cancel-back').focus();
  let p;
  try {
    if (!cancelDialog.wasPaused) await pauseJob();
    p = await api.previewCancelCopy();
  } catch (e) {
    if (seq !== cancelDialog.seq) return;
    await backFromCancel();
    notify(String(e), 'warn');
    return;
  }
  if (seq !== cancelDialog.seq) return;
  $('cancel-text').textContent = p.files
    ? T('cancel.will_delete', { count: p.files, size: bytes(p.bytes) })
    : T('cancel.nothing_yet');
  $('cancel-earlier').textContent = p.earlier_files ? T('cancel.earlier', { count: p.earlier_files }) : '';
  $('cancel-earlier').classList.toggle('hidden', !p.earlier_files);
  $('cancel-confirm').disabled = false;
}

/** 不取消了：回到打开对话框之前的状态。 */
async function backFromCancel() {
  const resume = !cancelDialog.wasPaused && copyJob.running;
  closeCancelDialog();
  if (!resume) return;
  try {
    await resumeJob();
  } catch (e) {
    if (copyJob.running) notify(String(e), 'warn');
  }
}

async function confirmCancel() {
  if (!cancelDialog.open) return;
  closeCancelDialog();
  copyJob.cancelling = true;
  renderJob();
  try {
    await api.cancelCopy();
  } catch (e) { // 刚好拷完了：什么都没删
    copyJob.cancelling = false;
    renderJob();
    notify(String(e), 'warn');
  }
}

function bindCopying() {
  $('btn-pause').addEventListener('click', () => {
    (copyJob.paused ? resumeJob() : pauseJob()).catch((e) => notify(String(e), 'warn'));
  });
  $('btn-cancel').addEventListener('click', openCancelDialog);
  $('cancel-back').addEventListener('click', backFromCancel);
  $('cancel-confirm').addEventListener('click', confirmCancel);
  $('btn-new').addEventListener('click', closeJob);
}
