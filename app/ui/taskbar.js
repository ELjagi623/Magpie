// 选片栏目里常驻的任务进度条和错误提示（第二轮 P7，R8.2）。只看后端事件，不发指令：
// 拷贝、完整核实和清卡的进度与结果在拷卡栏目里照旧显示。出错时马上弹提示，并在
// 「拷卡」栏目按钮上挂徽标，去看过拷卡栏目后消掉。
'use strict';

const taskbar = {
  kind: null, // copy / verify / clear
  status: 'idle', // idle / running / ok / error / cancelled
  percent: null,
  detail: '',
  failedFiles: 0,
  paused: false, // 拷贝暂停着
  discarding: false, // 取消后正在删除这次拷的文件
  unseenError: false,
};

function renderTaskbar() {
  const bar = $('task-bar');
  bar.dataset.status = taskbar.status;
  let text;
  if (taskbar.status === 'idle') text = T('task.idle');
  else if (taskbar.status === 'running' && taskbar.discarding) text = T('task.copy.discarding');
  else if (taskbar.status === 'running' && taskbar.paused) text = T('task.copy.paused');
  else text = T(`task.${taskbar.kind}.${taskbar.status}`);
  if (taskbar.failedFiles && taskbar.status !== 'ok') text += ` · ${T('task.failed_files', { count: taskbar.failedFiles })}`;
  $('task-title').textContent = text;
  const running = taskbar.status === 'running';
  $('task-progress').classList.toggle('hidden', !running);
  $('task-fill').style.width = `${Math.min(100, taskbar.percent || 0).toFixed(1)}%`;
  $('task-percent').textContent = running && taskbar.percent != null ? `${Math.min(100, taskbar.percent).toFixed(1)}%` : '';
  $('task-detail').textContent = taskbar.detail;
  $('task-detail').title = taskbar.detail;
  $('task-view').classList.toggle('hidden', taskbar.status === 'idle');
  $('nav-copy-badge').classList.toggle('hidden', !taskbar.unseenError);
  $('task-error-badge').classList.toggle('hidden', !(taskbar.status === 'error' || (running && taskbar.failedFiles)));
}

/** 出错了：在选片里要立刻看得到。 */
function taskbarError(message) {
  if (cull.section !== 'cull') return;
  taskbar.unseenError = true;
  notify(message, 'error');
}

function taskbarRunning(kind) {
  if (taskbar.status !== 'running' || taskbar.kind !== kind) {
    taskbar.kind = kind;
    taskbar.status = 'running';
    taskbar.percent = null;
    taskbar.detail = '';
    taskbar.failedFiles = 0;
    taskbar.paused = false;
    taskbar.discarding = false;
  }
}

function taskbarDone(status, detail = '') {
  taskbar.status = status;
  taskbar.percent = null;
  taskbar.detail = detail;
}

function taskbarOnImport(e) {
  taskbarRunning('copy');
  if (e.kind === 'started') {
    taskbar.failedFiles = e.job.failed_files;
    taskbar.paused = e.job.paused;
  } else if (e.kind === 'paused') taskbar.paused = e.paused;
  else if (e.kind === 'phase') taskbar.discarding = e.phase === 'discarding';
  if (e.kind === 'progress') {
    taskbar.percent = e.bytes_total > 0 ? (e.bytes_done * 100) / e.bytes_total : 100;
    taskbar.detail = T(e.phase === 'verifying' ? 'task.verifying' : e.phase === 'discarding' ? 'task.discarding' : 'task.copying', { done: e.files_done, total: e.files_total });
  } else if (e.kind === 'file_failed') {
    taskbar.failedFiles += 1;
    // 第一个失败马上弹提示，之后只更新计数，免得刷屏。
    if (taskbar.failedFiles === 1) taskbarError(T('task.toast.file_failed', { file: e.source, reason: e.reason }));
  }
  renderTaskbar();
}

function taskbarOnImportFinished(f) {
  taskbar.kind = 'copy';
  if (f.cancelled) {
    const kept = f.discard ? f.discard.kept.length : 0;
    taskbarDone('cancelled', kept ? T('cancel.kept_title', { count: kept }) : '');
  } else if (f.error) {
    taskbarDone('error', f.error);
    taskbarError(T('task.toast.copy_aborted', { error: f.error }));
  } else if (f.report && !f.report.all_verified) {
    taskbar.failedFiles = f.report.failures.length;
    taskbarDone('error');
    taskbarError(T('task.toast.copy_failed', { count: f.report.failures.length }));
  } else {
    taskbarDone(f.report ? 'ok' : 'error');
    if (f.report) taskbar.failedFiles = 0;
  }
  renderTaskbar();
}

function taskbarOnVerifyProgress(v) {
  if (v.status !== 'running') return;
  taskbarRunning('verify');
  taskbar.percent = v.bytes_total > 0 ? (v.bytes_done * 100) / v.bytes_total : 0;
  taskbar.detail = `${v.files_done} / ${v.files_total}`;
  renderTaskbar();
}

function taskbarOnVerifyFinished(v) {
  taskbar.kind = 'verify';
  taskbar.failedFiles = (v.failed || []).length;
  if (v.status === 'cancelled') taskbarDone('cancelled');
  else if (v.status === 'failed' || taskbar.failedFiles) {
    taskbarDone('error', v.error || '');
    taskbarError(v.error ? T('task.toast.verify_failed_why', { error: v.error }) : T('task.toast.verify_failed', { count: taskbar.failedFiles }));
  } else taskbarDone('ok');
  renderTaskbar();
}

function taskbarOnClearProgress(p) {
  taskbarRunning('clear');
  taskbar.percent = p.total > 0 ? (p.done * 100) / p.total : 0;
  taskbar.detail = `${p.done} / ${p.total}`;
  renderTaskbar();
}

function taskbarOnClearFinished(f) {
  taskbar.kind = 'clear';
  taskbar.failedFiles = 0;
  if (f.ok) taskbarDone('ok');
  else {
    taskbarDone('error', f.error_summary || f.error || '');
    taskbarError(T('task.toast.clear_failed', { error: f.error_summary || f.error || '' }));
  }
  renderTaskbar();
}

function taskbarSectionChanged(name) {
  if (name === 'copy') taskbar.unseenError = false;
  renderTaskbar();
}

async function bindTaskbar(jobRunning) {
  $('task-view').addEventListener('click', () => showSection('copy'));
  await api.on('import-event', taskbarOnImport);
  await api.on('import-finished', taskbarOnImportFinished);
  await api.on('verify-progress', taskbarOnVerifyProgress);
  await api.on('verify-finished', taskbarOnVerifyFinished);
  await api.on('clear-progress', taskbarOnClearProgress);
  await api.on('clear-finished', taskbarOnClearFinished);
  // 页面是在任务进行中载入的。
  if (jobRunning && taskbar.status === 'idle') taskbarRunning('copy');
  renderTaskbar();
}
