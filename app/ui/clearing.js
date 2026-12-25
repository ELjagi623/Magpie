// 完整核实与清卡确认框（第二轮 P5）。能清哪些、为什么不能清全部由后端判断，这里只显示。
// 依赖 app.js 里的 $ / el / bytes / notify / setRunning / setResult /
// failureItem / appendDetail / selectedCard / updateStartButton / state。
'use strict';

const clearing = {
  key: null,          // 确认框说的是哪张卡（null 为最近一次拷贝的那张）
  preview: null,
  seq: 0,
  includeCulled: false,
  autoVerified: false, // 本次打开确认框已经自动发起过核实
  autoRunning: false,  // 正在跑的核实是确认框自动发起的（切到格式化时自动停下）
  session: null,       // 预检时那张卡的卡会话号
  clearedKey: null,
  ejected: false,      // 清卡结果里的那张卡已经弹出（重画结果区时不再给弹出按钮）
};

/** 当前选中卡最近一次核实任务（后端的 VerifyDto）。 */
const verification = { key: null, dto: null };

// ---------- 核实 ----------

function verifyRunning() {
  return !!state.verifying;
}

function progressText(v) {
  return T('verify.progress', { done: v.files_done, total: v.files_total, read: bytes(v.bytes_done), all: bytes(v.bytes_total) });
}

function resultText(v) {
  if (!v || v.status === 'none') return '';
  if (v.status === 'running') return progressText(v);
  if (v.status === 'failed') return T('verify.failed', { error: v.error });
  const key = v.status === 'cancelled' ? 'verify.cancelled' : 'verify.done';
  return T(key, { ok: v.confirmed, failed: v.failed.length, card: bytes(v.card_bytes_read), local: bytes(v.local_bytes_read) });
}

const VERIFY_LIST_MAX = 100;
function renderVerifyFailures(list, v) {
  const items = (v && v.status !== 'running' && v.failed) || [];
  list.replaceChildren(...items.slice(0, VERIFY_LIST_MAX).map((f) => failureItem({
    source: f.source, reason: f.detail ? T('verify.failure_detail', { reason: f.reason, detail: f.detail }) : f.reason,
  })));
  if (items.length > VERIFY_LIST_MAX) {
    list.append(el('li', {}, el('span', { class: 'reason' }, T('clear.unconfirmed.more', { count: items.length - VERIFY_LIST_MAX }))));
  }
}

/** 备份对比面板底部：核实按钮、进度、结果，和清卡入口。 */
function renderCardActions() {
  const c = selectedCard();
  const v = verification.key === c?.key ? verification.dto : null;
  const here = !!c && state.verifying === c.key;
  $('verify-status').textContent = resultText(v);
  $('btn-verify').classList.toggle('hidden', here);
  $('btn-verify').disabled = !c || state.running || verifyRunning();
  $('btn-verify-cancel').classList.toggle('hidden', !here);
  $('btn-card-clear').disabled = !c || state.running;
  renderVerifyFailures($('verify-failures'), v);
}

/** 选中的卡变了：取它这次插卡的核实状态。 */
async function loadVerification() {
  const key = selectedCard()?.key ?? null;
  verification.key = key;
  if (!key) {
    verification.dto = null;
    renderCardActions();
    return;
  }
  try {
    const dto = await api.getVerify(key);
    if (verification.key !== key) return;
    verification.dto = dto;
    if (dto.status === 'running') state.verifying = key;
  } catch { /* 卡刚被拔掉 */ }
  renderCardActions();
}

function setVerifying(key) {
  state.verifying = key;
  updateStartButton();
  renderCardActions();
  renderClearVerify();
}

async function startVerify(key, retry) {
  setVerifying(key);
  try {
    await api.startVerify(key, retry);
  } catch (e) {
    setVerifying(null);
    if (!$('clear-modal').classList.contains('hidden')) $('clear-verify-text').textContent = String(e);
    else notify(String(e), 'error');
  }
}

function cancelVerify() {
  api.cancelVerify().catch((e) => notify(String(e), 'error'));
}

function onVerifyProgress(v) {
  // 事件可能晚于结束事件到达，只认正在进行的那次。
  if (state.verifying !== v.card_key) return;
  if (verification.key === v.card_key) verification.dto = v;
  renderCardActions();
  renderClearVerify();
}

function onVerifyFinished(v) {
  if (verification.key === v.card_key) verification.dto = v;
  clearing.autoRunning = false;
  setVerifying(null);
  if (!$('clear-modal').classList.contains('hidden')) loadClearPreview();
}

// ---------- 清卡确认框 ----------

function clearMode() {
  return document.querySelector('input[name=clear-mode]:checked').value;
}

/** 换清卡方式。格式化不需要核实：确认框自动发起的核实随之停下（已通过的保留）。 */
function onClearModeChanged() {
  if (clearMode() === 'format' && clearing.autoRunning && verifyRunning()) {
    clearing.autoVerified = false; // 切回删除模式时可以再自动核实
    cancelVerify();
  }
  loadClearPreview();
}

async function openClear(cardKey) {
  $('clear-more').open = false;
  Object.assign(clearing, { key: cardKey ?? null, includeCulled: false, autoVerified: false, preview: null });
  document.querySelector('input[name=clear-mode][value=delete]').checked = true;
  $('clear-modal').classList.remove('hidden');
  if (cardKey && verification.key !== cardKey) await loadVerification();
  await loadClearPreview();
}

function closeClear() {
  $('clear-modal').classList.add('hidden');
}

async function loadClearPreview() {
  const seq = ++clearing.seq;
  const mode = clearMode();
  $('clear-desc-delete').classList.toggle('hidden', mode !== 'delete');
  $('clear-desc-format').classList.toggle('hidden', mode !== 'format');
  $('clear-confirm').disabled = true;
  $('clear-ack').checked = false;
  $('clear-unbacked-ack').checked = false;
  clearing.preview = null;
  // 预检要重新扫描整张卡，等待期间不能留着上一次的内容。
  showRefusal(null);
  renderUnconfirmed(null);
  renderBreakdown(null);
  for (const id of ['clear-weak', 'clear-warn', 'clear-unbacked', 'clear-verify', 'clear-more']) $(id).classList.add('hidden');
  $('clear-final').textContent = '';
  $('clear-foot-note').textContent = '';
  $('clear-details').replaceChildren();
  $('clear-checking').classList.remove('hidden');
  let p;
  try {
    p = await api.prepareClear(clearing.key, mode, clearing.includeCulled);
  } catch (e) {
    p = { mode, allowed: false, reason: String(e), file_count: 0, total_bytes: 0 };
  }
  if (seq !== clearing.seq) return;
  $('clear-checking').classList.add('hidden');
  clearing.preview = p;
  clearing.key = p.card_key ?? clearing.key;
  // 标题旁的卡名（次要色）。护栏拒绝时预检里没有卡信息，用列表里的。
  const listed = state.cards.find((c) => c.key === clearing.key);
  const shown = p.root ? p : listed;
  $('clear-card-name').textContent = shown ? (shown.kind === 'virtual' ? shown.root : `${shown.root} ${shown.label || ''}`.trim()) : '';
  clearing.session = listed?.card_session_id ?? null;
  const dl = $('clear-details');
  dl.replaceChildren();
  let rows = [];
  if (p.kind === 'virtual') rows = [['folder', p.root, 'mono wide']];
  else if (p.kind) {
    rows = [['drive', p.root, 'mono'], ['label', p.label || T('clear.detail.no_label')], ['capacity', bytes(p.capacity)],
      ['fs', p.fs_type], ['serial', p.serial, 'mono']];
  }
  for (const [k, v, cls] of rows) appendDetail(dl, T(`clear.detail.${k}`), v, cls);
  showRefusal(p.allowed ? null : p.reason_summary || p.reason);
  $('clear-more').classList.toggle('hidden', !p.breakdown);
  renderBreakdown(p.breakdown, p.mode);
  renderUnbacked(p);
  renderUnconfirmed(p);
  $('clear-weak').textContent = p.allowed && p.identity_weak ? T('clear.weak_note') : '';
  $('clear-weak').classList.toggle('hidden', !$('clear-weak').textContent);
  $('clear-warn').classList.toggle('hidden', !(p.allowed && p.extra_warning));
  $('clear-warn-text').textContent = p.extra_warning || '';
  let final = '';
  if (p.allowed) {
    final = p.mode === 'format'
      ? T('clear.final.format', { root: p.root, count: p.file_count, size: bytes(p.total_bytes) })
      : T('clear.final.delete', { root: p.root, count: p.file_count, size: bytes(p.total_bytes) });
    if (p.breakdown?.culled_included && p.breakdown.culled.files) {
      final += T('clear.final.culled', { count: p.breakdown.culled.files });
    }
  }
  $('clear-final').textContent = final;
  renderClearVerify();
  updateClearConfirm();
  // 删除模式只删确认过备份的：自动核实还没确认过的文件，每次打开只自动发起一次（取消后
  // 不再自动开始）。格式化不等核实，需要时用户自己点。
  if (p.mode === 'delete' && p.verify?.ready && p.verify.pending_files > 0 && !clearing.autoVerified && !verifyRunning() && clearing.key) {
    clearing.autoVerified = true;
    clearing.autoRunning = true;
    startVerify(clearing.key, false);
  }
}

/** 将清除多少、没有确认备份的有多少及原因（R7.5）；各自来自哪里收在「详细信息」里。 */
function renderBreakdown(b, mode) {
  $('clear-breakdown').classList.toggle('hidden', !b);
  // 格式化时「选片里删掉的」和其它没有备份的一起确认，不单独勾选。
  const culled = !!b && mode === 'delete' && b.culled.files > 0;
  $('clear-culled').classList.toggle('hidden', !culled);
  if (culled) {
    $('clear-culled-check').checked = b.culled_included;
    $('clear-culled-label').textContent = T('clear.culled.check', { count: b.culled.files, size: bytes(b.culled.bytes) });
    $('clear-culled-note').textContent = b.culled_note;
    $('clear-culled-note').dataset.code = b.culled_note_code;
  }
  if (!b) return;
  const amount = (c) => el('b', { class: 'num' }, T('class.count', { count: c.files, size: bytes(c.bytes) }));
  const format = mode === 'format';
  $('clear-count-title').replaceChildren(el('span', {}, T(format ? 'clear.count.backed' : 'clear.count.title')), amount(b.clear));
  const count = (key, c) => el('li', { 'data-count': key }, el('span', {}, T(`clear.count.${key}`)), amount(c));
  $('clear-count-list').replaceChildren(count('copied', b.copied), count('verified', b.verified),
    ...(format ? [] : [count('culled', b.culled_included ? b.culled : { files: 0, bytes: 0 })]));
  const kept = b.kept.reduce((n, k) => ({ files: n.files + k.files, bytes: n.bytes + k.bytes }), { files: 0, bytes: 0 });
  const title = $('clear-kept-title');
  title.classList.toggle('risk', format);
  title.replaceChildren(...(kept.files ? [el('span', {}, T(format ? 'clear.kept.unbacked' : 'clear.kept.title')), amount(kept)] : []));
  $('clear-kept-list').replaceChildren(...b.kept.map((k) => el('li', { 'data-kind': k.kind }, el('span', {}, k.reason), amount(k))));
  const notes = [];
  if (b.missing) notes.push(T('clear.kept.missing', { count: b.missing }));
  if (b.management.files) notes.push(T(format ? 'clear.management.format' : 'clear.management.delete', { count: b.management.files }));
  $('clear-management').textContent = notes.join(' ');
}

/** 格式化会清掉没有确认备份的素材：写明数量，勾选后才能执行。 */
function renderUnbacked(p) {
  const u = p.breakdown?.unbacked;
  const need = p.allowed && !!u && u.files > 0;
  $('clear-unbacked').classList.toggle('hidden', !need);
  $('clear-unbacked-label').textContent = need ? T('clear.unbacked.ack', { count: u.files, size: bytes(u.bytes) }) : '';
}

function renderClearVerify() {
  if ($('clear-modal').classList.contains('hidden')) return;
  const p = clearing.preview;
  const v = verification.key === clearing.key ? verification.dto : null;
  const running = !!clearing.key && state.verifying === clearing.key;
  const info = p?.verify;
  const args = { done: v?.files_done, total: v?.files_total, read: bytes(v?.bytes_done ?? 0), all: bytes(v?.bytes_total ?? 0) };
  let text = '';
  if (running) text = v && v.status === 'running' ? T('clear.verify.progress', args) : T('verify.starting');
  else if (info && !info.ready) text = T('clear.verify.loading');
  else if (info) {
    const parts = [];
    if (v?.status === 'failed') parts.push(T('verify.failed', { error: v.error }));
    if (info.pending_files) parts.push(T('clear.verify.pending', { count: info.pending_files, size: bytes(info.pending_bytes) }));
    if (info.retry_files) parts.push(T('clear.verify.failed', { count: info.retry_files }));
    text = parts.join(' ');
  }
  $('clear-verify').classList.toggle('hidden', !text);
  $('clear-verify-text').textContent = text;
  $('clear-verify-track').classList.toggle('hidden', !running);
  const pct = running && v?.bytes_total ? Math.min(100, v.bytes_done * 100 / v.bytes_total) : 0;
  $('clear-verify-fill').style.width = `${pct.toFixed(1)}%`;
  $('clear-verify-cancel').classList.toggle('hidden', !running);
  const again = !running && info?.ready && (info.pending_files > 0 || info.retry_files > 0);
  $('clear-verify-run').classList.toggle('hidden', !again);
  $('clear-verify-run').textContent = again ? T(info.pending_files > 0 ? 'clear.verify.run' : 'clear.verify.retry') : '';
  renderVerifyFailures($('clear-verify-failures'), running ? null : v);
  updateClearConfirm();
}

function showRefusal(reason) {
  $('clear-refused').textContent = reason ? T('clear.refused_prefix', { reason }) : '';
}

/** 没有确认备份的文件清单（前 20 个）：删除模式保留，格式化一并清掉。 */
function renderUnconfirmed(p) {
  const files = (p && p.unconfirmed) || [];
  const total = (p && p.unconfirmed_count) || 0;
  $('clear-unconfirmed').classList.toggle('hidden', total === 0);
  $('clear-unconfirmed-title').textContent = total === 0 ? '' : T('clear.unconfirmed.title', { count: total });
  const list = $('clear-unconfirmed-list');
  list.replaceChildren(...files.map((x) => failureItem(x, true)));
  if (total > files.length) {
    list.append(el('li', { class: 'skip' },
      el('span', { class: 'reason' }, T('clear.unconfirmed.more', { count: total - files.length }))));
  }
}

/** 后端错误可能是字符串，也可能是带 code / message 的对象。 */
function errText(e) {
  return (e && e.message) || String(e);
}

/** 现在还差什么才能确认；可以确认时为空。 */
function clearBlocker(p) {
  if (verifyRunning()) return 'clear.verify_wait';
  const need = p.breakdown?.unbacked.files > 0;
  if ((need && !$('clear-unbacked-ack').checked) || (p.extra_warning && !$('clear-ack').checked)) return 'clear.ack_first';
  return '';
}

function updateClearConfirm() {
  const p = clearing.preview;
  const blocker = p?.allowed ? clearBlocker(p) : '';
  $('clear-confirm').textContent = T(clearMode() === 'format' ? 'clear.confirm.format' : 'clear.confirm.delete');
  $('clear-confirm').disabled = !p?.allowed || !!blocker;
  // 底部左侧：为什么现在还不能确认。
  const note = blocker ? T(blocker) : '';
  $('clear-foot-note').textContent = note;
  $('clear-foot-note').title = note;
}

async function confirmClear() {
  const mode = clearMode();
  const p = clearing.preview;
  const b = p.breakdown;
  // 把确认框里显示的数量带回去：后端现在算出来的不一样就拒绝。
  const expected = b ? {
    clear_files: b.clear.files, clear_bytes: b.clear.bytes, copied_files: b.copied.files,
    verified_files: b.verified.files, culled_files: b.culled_included ? b.culled.files : 0,
    unbacked_files: b.unbacked.files, unbacked_bytes: b.unbacked.bytes,
  } : null;
  $('clear-confirm').disabled = true;
  try {
    await api.startClear(clearing.key, mode, clearing.includeCulled, $('clear-ack').checked, $('clear-unbacked-ack').checked, expected);
  } catch (e) {
    if (e && e.code === 'clear.refused.changed_since_preview') {
      // 数量变了：换成现在的数量，要求重新确认（勾选已清空）。
      await loadClearPreview();
      if (clearing.preview?.allowed) $('clear-refused').textContent = T('clear.changed');
      return;
    }
    showRefusal((e && e.summary) || errText(e));
    renderUnconfirmed({ allowed: false, ...(typeof e === 'object' ? e : {}) });
    updateClearConfirm();
    return;
  }
  closeClear();
  openClearJob(mode === 'format' ? 'clear-format' : 'clear-delete',
    mode === 'format' ? 'clear.progress.format' : 'clear.progress.delete', p.card_key ?? clearing.key);
}

/** 备份比对刚读完：确认框里的数量和原因要换成准确的。 */
function onClassesReadyForClear(cardKey) {
  if ($('clear-modal').classList.contains('hidden') || cardKey !== clearing.key) return;
  if (clearing.preview?.verify && !clearing.preview.verify.ready) loadClearPreview();
}

/** 确认框开着时卡列表变了（拔卡、换卡）：重新预检。 */
function onCardsChangedForClear() {
  if ($('clear-modal').classList.contains('hidden') || !clearing.preview) return;
  const now = state.cards.find((c) => c.key === clearing.key)?.card_session_id ?? null;
  if (now !== clearing.session) loadClearPreview();
}

function onClearProgress(p) {
  const pct = p.total > 0 ? p.done * 100 / p.total : 100;
  copyJob.percent = pct;
  renderJobBadge();
  $('bar-fill').style.width = `${pct.toFixed(1)}%`;
  $('progress-pct').textContent = `${pct.toFixed(1)}%`;
  $('progress-files').textContent = T('clear.progress.files', { done: p.done, total: p.total });
}

function onClearFinished(f) {
  finishJob(copyJob.kind && copyJob.kind !== 'copy' ? copyJob.kind : 'clear-delete', f.card_key);
  state.resultCardKey = f.card_key;
  clearing.clearedKey = f.card_key;
  clearing.ejected = false;
  // 结果区记住怎么画，换语言时重画。
  state.result = () => renderClearResult(f);
  state.result();
  setRunning(false);
  loadVerification();
}

/** 清卡结果区（只画，不改别的状态）。 */
function renderClearResult(f) {
  const summary = $('result-summary');
  const list = $('result-failures');
  if (f.error) {
    setResult('fail', T('clear.result.unfinished'));
    summary.append(el('p', { class: 'res-text error' }, f.error_summary || f.error));
    for (const x of f.unconfirmed || []) list.append(failureItem(x, false));
    // 失败时卡未被改动（或部分删除），可以重新打开清卡对话框重试。
    $('btn-clear').classList.remove('hidden');
  } else if (f.mode === 'format') {
    setResult('ok', T('clear.result.formatted'));
    summary.append(el('p', { class: 'res-text' },
      T('clear.result.new_serial', { root: f.root, serial: f.new_serial }) + (f.fingerprint_updated ? T('clear.result.fingerprint') : '')));
  } else {
    setResult(f.ok ? 'ok' : 'fail', T(f.ok ? 'clear.result.done' : 'clear.result.partly'));
    const parts = [T('clear.result.deleted', { count: f.deleted, size: bytes(f.deleted_bytes) })];
    if (f.skipped.length) parts.push(T('clear.result.skipped', { count: f.skipped.length }));
    if (f.failed.length) parts.push(T('clear.result.failed', { count: f.failed.length }));
    summary.append(el('p', { class: 'res-text' }, parts.join(T('clear.result.join')) + T('clear.result.end')));
    for (const x of f.failed) list.append(failureItem(x, false));
    for (const x of f.skipped) list.append(failureItem(x, true));
    appendKept(summary, list, f.kept || []);
  }
  $('btn-eject').classList.toggle('hidden', !f.can_eject || clearing.ejected);
}

/** 删除模式保留下来的素材（可能很多，只列前一部分）。 */
const KEPT_LIST_MAX = 100;
function appendKept(summary, list, kept) {
  if (!kept.length) return;
  summary.append(el('p', { class: 'res-text' }, T('clear.result.kept', { count: kept.length })));
  for (const x of kept.slice(0, KEPT_LIST_MAX)) list.append(failureItem(x, true));
  if (kept.length > KEPT_LIST_MAX) {
    list.append(el('li', { class: 'skip' },
      el('span', { class: 'reason' }, T('clear.unconfirmed.more', { count: kept.length - KEPT_LIST_MAX }))));
  }
}

async function ejectCleared() {
  try {
    await api.ejectCard(clearing.clearedKey);
    clearing.ejected = true;
    $('btn-eject').classList.add('hidden');
    notify(T('clear.ejected'));
  } catch (e) {
    notify(String(e), 'error');
  }
}

function bindClear() {
  $('btn-clear').addEventListener('click', () => openClear(state.resultCardKey));
  $('btn-card-clear').addEventListener('click', () => openClear(state.selectedKey));
  $('btn-verify').addEventListener('click', () => startVerify(state.selectedKey, true));
  $('btn-verify-cancel').addEventListener('click', cancelVerify);
  $('clear-verify-cancel').addEventListener('click', cancelVerify);
  $('clear-verify-run').addEventListener('click', () => {
    const info = clearing.preview?.verify;
    startVerify(clearing.key, !info?.pending_files);
  });
  $('clear-culled-check').addEventListener('change', () => {
    clearing.includeCulled = $('clear-culled-check').checked;
    loadClearPreview();
  });
  for (const r of document.querySelectorAll('input[name=clear-mode]')) r.addEventListener('change', onClearModeChanged);
  $('clear-ack').addEventListener('change', updateClearConfirm);
  $('clear-unbacked-ack').addEventListener('change', updateClearConfirm);
  $('clear-cancel').addEventListener('click', closeClear);
  $('clear-confirm').addEventListener('click', confirmClear);
  $('btn-eject').addEventListener('click', ejectCleared);
}
