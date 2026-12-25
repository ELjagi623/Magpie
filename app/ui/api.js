// Magpie 与后端通信的唯一出口：界面代码只调用 window.api 和 window.pickFolder。
//
// 没有 window.__TAURI__ 时（在浏览器里直接打开 index.html 预览设计），自动启用内置的模拟后端
// createMock()：main.rs 注册的每个命令、service.rs 的每个事件都有实现，数据结构与真实 DTO 一致
// （docs/ui-contract.md），时间被压缩。右上角的「模拟后端」面板可以插拔卡、调快慢、指定下一次
// 拷贝 / 核实 / 清卡 / 打标 / 删除的结果，或跳到任意界面状态。模拟后端里的文字全部走语言文件：
// mock.* 是模拟后端自己的文字，mock.be.* 是从 crates/core/locales/{zh,en}.toml 原样复制的后端文字
// （改了后端词条后运行 node scripts/check-contract.mjs --fix-mock-locales 同步；--strict 会核对）。
//
// 地址参数：
//   ?lang=zh|en      模拟后端的初始语言（默认 en，和全新配置一样）
//   ?scene=<名字>    启动后自动点到某个界面状态（会先等界面就绪）
//
// 全部 scene：
//   拷卡：first-run（首次运行，没有存储根目录）、empty（没有卡）、ready（就绪，已填项目名）、
//         exists（同名文件夹已存在）、copying（拷贝中）、verifying（拷贝后的校验中）、
//         already（全部此前已校验，瞬间结束）、success（校验全部通过）、verify-fail（校验失败 2 个）、
//         error（拷贝中途拔卡）、copying-multi（拷进多个文件夹）、copying-other（拷贝中看另一张卡）、paused（已暂停）、
//         cancel-confirm（取消确认框）、discarding（取消并删除中）、cancelled（取消后回到设置界面）、cancel-kept（取消后有
//         没删的文件）、dates（只选最近一天）、grouping（按拍摄时间分组）、
//         grouping-fixed（分组：起好名字、调过时区和相机时间）、backup（备份对比结果，展开一类）、
//         scope（只拷新素材：含疑似、删过的选项）、index（首次准备备份索引的后台进度）、
//         storage-offline（当前存储位置未连接）、verify（完整核实进行中）、verify-done（完整核实结束，有失败）、
//         clear（清卡确认框，删除模式）、clear-refused（清卡被拒绝：页面文件）、
//         clear-format（快速格式化：没有确认备份的要勾选）、clear-format-refused（无法格式化：FAT32 超过 32 GB）、clear-warn（本地磁盘需要勾选确认）、
//         clearing（清卡进行中）、clear-done（清卡完成）、settings（设置页）、
//         structure（一张卡两台相机：文件夹结构的摘要）、structure-editor（同一张卡：打开全屏编辑器）、
//         structure-types（编辑器：按日期拆分并改过去处）、structure-template（用默认模板归入 RAW / JPEG）、
//         settings-structure（设置里编辑结构模板）
//   选片：cull（网格）、cull-list（详细信息列表）、cull-loupe（大图视图）、cull-filter（筛选面板和筛选结果）、
//         cull-info（信息面板）、cull-viewer（全屏预览）、cull-video（全屏视频）、cull-marks（打标中，含一个写失败）、
//         cull-dng（DNG 打标确认框）、cull-sync（标记同步预览）、cull-delete（删除确认框）、
//         cull-delete-refused（删除被拒绝：回收站被设成直接删除）、cull-focus（失焦分析进行中）、
//         cull-focus-review（失焦分析结果，复核视图）、cull-focus-delete（一键删除疑似失焦的确认框）、
//         cull-offline（选片根目录未连接）、cull-task（选片时后台在拷贝，任务条）
'use strict';

(function () {
  const tauri = window.__TAURI__;
  const mock = tauri ? null : createMock();
  const backend = tauri ? { invoke: tauri.core.invoke, listen: tauri.event.listen } : mock;
  const call = (cmd, args) => backend.invoke(cmd, args);
  const thumbSrc = (id, query) => `${tauri.core.convertFileSrc(String(id), 'thumb')}?${query}`;

  window.api = {
    // 以前模拟后端缺功能时，界面靠 isMock 把拷贝范围和完整核实藏起来（scope.js、clearing.js）。
    // 模拟后端现在实现了全部命令，所以这里恒为 false；要知道是不是模拟后端看 mockBackend。
    isMock: false,
    mockBackend: !tauri,
    /** 订阅后端事件；handler 直接收到 payload。 */
    on: (event, handler) => backend.listen(event, (e) => handler(e.payload)),
    initState: () => call('init_state'),
    recentLogs: () => call('recent_logs'),
    setDefaultRoot: (path) => call('set_default_root', { path }),
    getStorage: () => call('get_storage'),
    selectStoragePreset: (id) => call('select_storage_preset', { id }),
    addStoragePreset: (name, path) => call('add_storage_preset', { name, path }),
    renameStoragePreset: (id, name) => call('rename_storage_preset', { id, name }),
    deleteStoragePreset: (id) => call('delete_storage_preset', { id }),
    selectCullPreset: (id) => call('select_cull_preset', { id }),
    setCullRoot: (path) => call('set_cull_root', { path }),
    followCopyRoot: () => call('follow_copy_root'),
    // 选片里的 path 一律相对选片根目录（空串是根）。
    listSubdirs: (path) => call('list_subdirs', { path }),
    openFolder: (path, includeSub, request) => call('open_folder', { path, includeSub, request }),
    closeFolder: () => call('close_folder'),
    setVisible: (generation, visible, prefetch) => call('set_visible', { generation, visible, prefetch }),
    // 缩略图地址（自定义协议 thumb）；tier 为 256、512，0 是文件内嵌的占位小图。
    thumbUrl: (id, tier) => (tauri ? thumbSrc(id, `t=${tier}`) : mock.thumbUrl(id, tier)),
    /** 全屏预览的图：kind 是 'screen'（要给屏幕长边像素）或 'orig'（100% 查看）。 */
    viewUrl: (id, kind, edge) => (tauri
      ? thumbSrc(id, `t=${kind}${kind === 'screen' ? `&e=${edge}` : ''}`)
      : mock.viewUrl(id, kind, edge)),
    viewerFocus: (generation, ids, edge) => call('viewer_focus', { generation, ids, edge }),
    fullSource: (id) => call('full_source', { id }),
    videoSource: (id) => call('video_source', { id }),
    videoUrl: (path) => (tauri ? tauri.core.convertFileSrc(path) : mock.videoUrl(path)),
    openExternally: (id) => call('open_externally', { id }),
    setFullscreen: (on) => call('set_fullscreen', { on }),
    getUiState: () => call('get_ui_state'),
    saveUiState: (state) => call('save_ui_state', { state }),
    // 打标（第二轮 P9）。items：[{ id, rating?: -1..5, label?: 'Red'|…|'' }]。
    setMarks: (generation, items) => call('set_marks', { generation, items }),
    undoMarks: () => call('undo_marks'),
    redoMarks: () => call('redo_marks'),
    setDngChoice: (choice) => call('set_dng_choice', { choice }),
    // 删除到回收站和标记同步（第二轮 P10）。deleteFiles 被整批拒绝时抛 { code, message }。
    previewDelete: (generation, ids, includePairs) => call('preview_delete', { generation, ids, includePairs }),
    deleteFiles: (generation, ids, includePairs, expected) => call('delete_files', { generation, ids, includePairs, expected }),
    previewSync: (generation, request) => call('preview_sync', { generation, request }),
    applySync: (generation, request, overwrite, token) => call('apply_sync', { generation, request, overwrite, token }),
    // 失焦筛查（第二轮 P11，试验性）。request：{ ids, kinds: 'all'|'jpeg'|'raw', force }。
    // deleteFocus 被整批拒绝时抛 { code, message }（和 deleteFiles 一样）。
    focusState: (generation) => call('focus_state', { generation }),
    startFocus: (generation, request) => call('start_focus', { generation, request }),
    cancelFocus: () => call('cancel_focus'),
    setFocusKeep: (generation, ids, keep) => call('set_focus_keep', { generation, ids, keep }),
    previewFocusDelete: (generation, ids, strictness, includePairs) => call('preview_focus_delete', { generation, ids, strictness, includePairs }),
    deleteFocus: (generation, ids, strictness, includePairs, candidates, expected) => call('delete_focus', { generation, ids, strictness, includePairs, candidates, expected }),
    thumbCacheStatus: () => call('thumb_cache_status'),
    setThumbCacheLimit: (limitMb) => call('set_thumb_cache_limit', { limitMb }),
    clearThumbCache: () => call('clear_thumb_cache'),
    isWriteLocked: (path) => call('is_write_locked', { path }),
    addManualCard: (path) => call('add_manual_card', { path }),
    addVirtualCard: (path) => call('add_virtual_card', { path }),
    removeVirtualCard: (key) => call('remove_virtual_card', { key }),
    previewTarget: (project, date) => call('preview_target', { project, date }),
    // { cardKey, project, date, append, unknownPolicy, grouped?: { revision, append: [分组 id] }, scope?, structure? }
    // structure：{ mode: 'flat'|'preserve_structure'|'custom', folders, routes: [{ camera, date, kind, folder }] }
    startCopy: (req) => call('start_copy', req),
    analyzeCard: (cardKey, force) => call('analyze_card', { cardKey, force }),
    cancelAnalysis: (cardKey) => call('cancel_analysis', { cardKey }),
    // scope：{ mode: 'new_only'|'all', include_suspect, include_culled, include_copied_before, dates, revision }；
    // dates 是选中的拍摄日期（YYYY-MM-DD），null 为全部日期；scope 为 null 是全部拷贝。
    getGrouping: (cardKey, unknownPolicy, scope) => call('get_grouping', { cardKey, unknownPolicy, scope }),
    groupingOp: (cardKey, op, unknownPolicy, scope) => call('grouping_op', { cardKey, op, unknownPolicy, scope }),
    getGroupShots: (cardKey, group, scope) => call('get_group_shots', { cardKey, group, scope }),
    setDisplayTz: (timezone) => call('set_display_tz', { timezone }),
    setCameraOffset: (cardKey, camera, minutes) => call('set_camera_offset', { cardKey, camera, minutes }),
    scanPreview: (cardKey) => call('scan_preview', { cardKey }),
    listSessions: () => call('list_sessions'),
    revealManifest: (sessionId) => call('reveal_manifest', { sessionId }),
    revealCopyFolder: (sessionId) => call('reveal_copy_folder', { sessionId }),
    // 拷贝中：暂停 / 继续（真的停下、又开始时有 import-event 的 paused）。取消会删掉这次写进电脑的文件，
    // 所以先暂停并用 previewCancelCopy 问清楚会删多少。
    pauseCopy: () => call('pause_copy'),
    resumeCopy: () => call('resume_copy'),
    previewCancelCopy: () => call('preview_cancel_copy'),
    cancelCopy: () => call('cancel_copy'),
    getClassification: (cardKey) => call('get_classification', { cardKey }),
    getClassFiles: (cardKey, category, offset, limit) => call('get_class_files', { cardKey, category, offset, limit }),
    indexStatus: () => call('index_status'),
    cancelIndex: () => call('cancel_index'),
    resumeIndex: () => call('resume_index'),
    // cardKey 为 null 时指最近一次拷贝的那张卡。
    prepareClear: (cardKey, mode, includeCulled) => call('prepare_clear', { cardKey, mode, includeCulled }),
    // expected：确认框里显示的数量 { clear_files, clear_bytes, copied_files, verified_files, culled_files,
    // unbacked_files, unbacked_bytes }。unbackedAcknowledged：勾选了「没有备份的也清掉」（格式化）。
    startClear: (cardKey, mode, includeCulled, acknowledged, unbackedAcknowledged, expected) =>
      call('start_clear', { cardKey, mode, includeCulled, acknowledged, unbackedAcknowledged, expected }),
    startVerify: (cardKey, retry) => call('start_verify', { cardKey, retry }),
    cancelVerify: () => call('cancel_verify'),
    getVerify: (cardKey) => call('get_verify', { cardKey }),
    ejectCard: (key) => call('eject_card', { key }),
    getSettings: () => call('get_settings'),
    setLanguage: (language) => call('set_language', { language }),
    saveSettings: (settings) => call('save_settings', { settings }),
    // 只新增或替换这一个结构模板（按 id），其他设置不动；返回新的设置。
    saveFolderTemplate: (template) => call('save_folder_template', { template }),
    forgetKnownCard: (serial, label) => call('forget_known_card', { serial, label }),
  };

  // 弹出系统文件夹选择框；单独成全局函数，便于自动化测试替换。
  window.pickFolder = function (title) {
    return call('pick_folder', { title });
  };

  // ======================================================================
  // 模拟后端：只在浏览器预览时使用。行为尽量贴近真实后端，时间被压缩。
  // ======================================================================
  function createMock() {
    const KB = 1024;
    const MB = KB * 1024;
    const GB = MB * 1024;
    const TB = GB * 1024;
    const params = new URLSearchParams(location.search);
    const scene = params.get('scene') || '';
    const listeners = {};
    const later = (ms, fn) => setTimeout(fn, ms);
    const clone = (x) => (x === undefined ? null : JSON.parse(JSON.stringify(x)));
    const pad = (n, w = 2) => String(n).padStart(w, '0');
    const emit = (name, payload) => {
      for (const h of (listeners[name] || []).slice()) h({ event: name, payload: clone(payload) });
    };

    // ---------- 调试开关（右上角面板） ----------
    const opts = {
      speed: 'normal',       // fast / normal / slow：所有后台任务的快慢
      copy: 'ok',            // 下一次拷贝：ok / verify_fail / card_removed / dest_full / already
      cancel: 'ok',          // 下一次取消拷贝：ok / kept（有几个文件没删）
      analysis: 'ok',        // 读拍摄信息：ok / fail
      classify: 'mixed',     // 备份对比：mixed / all_new / no_new（只剩默认排除的几类）/ all_gone / all_backed / incomplete
      verify: 'ok',          // 完整核实：ok（只有内容确实不同的不通过）/ unreadable / card_removed
      clearCheck: 'auto',    // 清卡预检：auto / added / warn / 强制某个 clear.refused.* 代码
      clearResult: 'ok',     // 下一次清卡：ok / partial / card_removed / uac_cancelled / content_mismatch
      markFail: '',          // 下一次打标第一个文件失败的代码（空为不失败）
      deleteRefuse: '',      // 下一次删除整批拒绝的代码（空为不拒绝）
      deleteResult: 'ok',    // 下一次删除：ok / partial / aborted
      keepError: false,      // 失焦筛查的保留标记读不出来
    };
    const pace = (ms) => Math.round(ms * { fast: 0.3, normal: 1, slow: 3 }[opts.speed]);
    if (scene === 'index') opts.speed = 'slow';

    // ---------- 文字 ----------
    const M = {
      lang: params.get('lang') === 'zh' ? 'zh' : 'en',
      seq: 0, logs: [], sessionNo: 0, fileId: 0, generation: 0, cullRequest: 0, groupId: 0, groupRev: 0, classRev: 0,
      pickNo: 0, presetNo: 3, sessionsNo: 0, opNo: 0,
      cards: [], job: null, clearing: false, lastCopy: null, sessions: [],
      folders: new Set(),      // 本次运行里拷贝建过的项目文件夹（完整路径）
      local: new Map(),        // 「卡序列号|卡上路径」→ { path: 本地完整路径, how: record / no_record / differs, marked }
      culled: new Set(),       // 备份过、已在选片中删除的「卡序列号|卡上路径」
      gone: new Set(),         // 以前拷过、电脑上现在找不到的「卡序列号|卡上路径」
      byId: new Map(),         // 选片列表号 → 文件
      open: null,              // 打开着的文件夹
      tz: null,                // 显示时区（null 跟随电脑）
      camOffsets: {},          // 认得出的相机的时间校正（分钟）
      dng: 'ask',
      kept: new Set(),         // 失焦筛查标了保留的文件（完整路径）
      panelOpen: false,
    };
    if (window.I18N) window.I18N.setLanguage(M.lang);
    /** 后端的文字：语言文件里的 mock.be.* 是从 crates/core/locales 原样复制的。 */
    const B = (key, p) => T(`mock.be.${key}`, p);
    /** 某种语言里的后端文字（判断「还是默认名称」时两种语言都要看）。 */
    const textIn = (lang, key) => ((window.LOCALES || {})[lang] || {})[`mock.be.${key}`];

    // ---------- 小工具 ----------
    function hash(s) {
      let h = 2166136261;
      for (const c of String(s)) {
        h ^= c.codePointAt(0);
        h = Math.imul(h, 16777619);
      }
      return h >>> 0;
    }
    function rng(seed) {
      let a = seed >>> 0;
      return () => {
        a = (a + 0x6D2B79F5) >>> 0;
        let t = a;
        t = Math.imul(t ^ (t >>> 15), t | 1);
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
      };
    }
    const human = (n) => {
      const u = ['B', 'KB', 'MB', 'GB', 'TB'];
      let v = n;
      let i = 0;
      while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
      return i === 0 ? `${n} B` : `${v.toFixed(1)} ${u[i]}`;
    };
    const sum = (list, f = (x) => x.size) => list.reduce((n, x) => n + f(x), 0);
    const joinPath = (root, name) => (root.endsWith('\\') ? root + name : `${root}\\${name}`);
    const baseName = (p) => p.slice(Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\')) + 1);
    const stem = (name) => (name.includes('.') ? name.slice(0, name.lastIndexOf('.')) : name);
    const extOf = (name) => (name.includes('.') ? name.slice(name.lastIndexOf('.') + 1).toUpperCase() : '');
    // app.js 顶层的 const state 不挂在 window 上，但同属全局词法作用域。
    const appState = () => (typeof state !== 'undefined' ? state : null);

    // 时间：拍摄时间用「钟面时间」的毫秒数表示（UTC 字段就是钟面上的年月日时分）。
    const wall = (day, hm) => Date.parse(`${day}T${hm}:00Z`);
    const fmtTime = (ms) => new Date(ms).toISOString().slice(0, 16).replace('T', ' ');
    const dayOf = (ms) => new Date(ms).toISOString().slice(0, 10);
    const SYS_OFFSET = -new Date().getTimezoneOffset();
    const offText = (min) => `${min < 0 ? '-' : '+'}${pad(Math.floor(Math.abs(min) / 60))}:${pad(Math.abs(min) % 60)}`;
    const parseOff = (s) => {
      const m = /^([+-])(\d{2}):(\d{2})$/.exec(s || '');
      return m ? (m[1] === '-' ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3])) : null;
    };
    const displayOffset = () => (M.tz != null ? parseOff(M.tz) : SYS_OFFSET);
    /** 换算到显示时区并加上相机校正后的钟面时间。 */
    function shownTime(clock, offset, camKey, card) {
      if (clock == null) return null;
      let t = clock;
      if (offset != null) t += (displayOffset() - offset) * 60000;
      const fix = camKey !== 'unknown' ? M.camOffsets[camKey] : card?.camOffsets?.[camKey];
      return t + (fix || 0) * 60000;
    }

    function log(level, message) {
      const t = new Date();
      const entry = { seq: ++M.seq, time: `${pad(t.getHours())}:${pad(t.getMinutes())}:${pad(t.getSeconds())}`, level, message };
      M.logs.push(entry);
      if (M.logs.length > 1000) M.logs.shift();
      emit('log', entry);
    }

    // ---------- 相机、识别规则 ----------
    const CAMERAS = {
      r5: { key: 'Canon|Canon EOS R5|032021001234', label: 'Canon EOS R5', lens: ['RF24-70mm F2.8 L IS USM', 'RF70-200mm F2.8 L IS USM'], w: 8192, h: 5464 },
      fx3: { key: 'SONY|ILME-FX3|5521440', label: 'Sony ILME-FX3', lens: ['FE 24-70mm F2.8 GM II'], w: 3840, h: 2160 },
      gopro: { key: 'GoPro|HERO12 Black|C3501325', label: 'GoPro HERO12 Black', lens: [''], w: 5568, h: 4872 },
      xt5: { key: 'FUJIFILM|X-T5|21A01234', label: 'Fujifilm X-T5', lens: ['XF16-55mmF2.8 R LM WR'], w: 7728, h: 5152 },
      z8: { key: 'NIKON CORPORATION|NIKON Z 8|7001234', label: 'Nikon Z 8', lens: ['NIKKOR Z 24-120mm f/4 S', 'NIKKOR Z 70-200mm f/2.8 VR S'], w: 8256, h: 5504 },
      r6: { key: 'Canon|Canon EOS R6m2|083021005678', label: 'Canon EOS R6m2', lens: ['RF24-105mm F4 L IS USM'], w: 6000, h: 4000 },
      unknown: { key: 'unknown', label: '', lens: [''], w: 4000, h: 3000 },
    };
    const RULE_TEXT = {
      dcim: 'config.rule.dcim', sony_xavc: 'config.rule.sony_xavc', avchd: 'config.rule.avchd',
      sony_xdcam: 'config.rule.sony_xdcam', canon_cinema: 'config.rule.canon_cinema',
    };
    const DEFAULT_RULES = [['dcim', 'DCIM'], ['sony_xavc', 'PRIVATE/M4ROOT'], ['avchd', 'PRIVATE/AVCHD'],
      ['sony_xdcam', 'XDROOT'], ['canon_cinema', 'CONTENTS']];
    /** 内置规则没改过名时（中文或英文默认名都算）按当前语言显示。 */
    function ruleShownName(rule) {
      const def = DEFAULT_RULES.find(([, path]) => path === rule.path);
      if (!def) return rule.name;
      const key = RULE_TEXT[def[0]];
      return rule.name === textIn('zh', key) || rule.name === textIn('en', key) ? B(key) : rule.name;
    }
    const defaultRules = () => DEFAULT_RULES.map(([id, path]) => ({ name: B(RULE_TEXT[id]), path, enabled: true }));
    // 相机管理文件规则：[模式, 原因代码, 是否在真实卡上见过, 说明的键]。
    const MGMT = [
      ['FFDB/', 'fuji_database', true, 'exclude.management.fuji_database'],
      ['NIKON*.DSC', 'nikon_dsc', true, 'exclude.management.nikon_dsc'],
      ['MISC/', 'dpof_misc', false, 'exclude.management.dpof_misc'],
      ['AVF_INFO/', 'sony_avf_info', false, 'exclude.management.sony_avf_info'],
      ['DCIM/CANONMSC/', 'canon_msc', false, 'exclude.management.canon_msc'],
      ['PRIVATE/SONY/', 'sony_settings', false, 'exclude.management.sony_settings'],
    ];
    const mgmtText = (key) => {
      const row = MGMT.find((r) => r[1] === key);
      return row ? B(row[3]) : '';
    };
    const defaultMgmt = () => MGMT.map(([pattern, reason_key, verified]) => ({ pattern, reason_key, enabled: true, verified }));

    // ---------- 卡的内容 ----------
    // sessions：[日期, 开始时间, 张数, 平均间隔秒]。photo / video：文件名前缀、扩展名、大小范围（MB）。
    const SPECS = [
      { root: 'E:\\', label: 'EOS_R5', serial: '1A2B-3C4D', fs: 'exFAT', drive: 'removable', total: 238.4 * GB,
        dir: 'DCIM/100EOSR5/', cam: 'r5', basis: [{ k: 'rule', id: 'dcim' }], first: 4000,
        photo: { pre: 'IMG_', ext: '.CR3', mb: [22, 34] }, jpgEvery: 9, video: { pre: 'MVI_', ext: '.MP4', mb: [300, 1400], every: 25 },
        sessions: [['2026-11-28', '09:02', 180, 40], ['2026-11-28', '19:10', 200, 75], ['2026-11-29', '00:05', 60, 60], ['2026-11-29', '10:00', 110, 45]],
        noTime: 2 },
      { root: 'F:\\', label: 'FX3_A', serial: '9C8D-7E6F', fs: 'exFAT', drive: 'removable', total: 238.4 * GB,
        dir: 'PRIVATE/M4ROOT/CLIP/', cam: 'fx3', basis: [{ k: 'rule', id: 'sony_xavc' }], first: 1,
        video: { pre: 'C', ext: '.MP4', mb: [1500, 4200], every: 1, digits: 4 },
        sessions: [['2026-11-30', '13:30', 30, 240], ['2026-11-30', '18:00', 26, 300]],
        management: [['PRIVATE/SONY/SONYCARD.IND', 'sony_settings', 'exclude.management.sony_settings', 512]] },
      { root: 'G:\\', label: '', serial: '0C1D-2E3F', fs: 'FAT32', drive: 'fixed', total: 29.7 * GB,
        dir: 'DCIM/100GOPRO/', cam: 'gopro', basis: [{ k: 'known' }], first: 101,
        photo: { pre: 'GOPR', ext: '.JPG', mb: [4, 7] }, video: { pre: 'GX01', ext: '.MP4', mb: [200, 900], every: 6 },
        sessions: [['2026-11-27', '07:40', 150, 30]] },
      { root: 'I:\\', label: '', serial: '0000-0000', fs: 'exFAT', drive: 'removable', total: 119.1 * GB, weak: 'zero_serial',
        dir: 'DCIM/104_FUJI/', cam: 'xt5', basis: [{ k: 'rule', id: 'dcim' }], first: 2000,
        photo: { pre: 'DSCF', ext: '.JPG', mb: [10, 16] },
        sessions: [['2026-11-26', '14:20', 180, 25]],
        unknown: [['README.TXT', 1204], ['notes/shot-list.pdf', 88211]],
        management: [['FFDB/FFXFER.DAT', 'fuji_database', 'exclude.management.fuji_database', 84048], ['MISC/AUTPRINT.MRK', 'dpof_misc', 'exclude.management.dpof_misc', 380]] },
    ];
    const MANUAL_SPEC = { label: 'NIKON_Z8', serial: '4A5B-6C7D', fs: 'exFAT', total: 238.4 * GB, dir: 'DCIM/100NCZ_8/', cam: 'z8',
      basis: [{ k: 'manual' }], first: 1, photo: { pre: 'DSC_', ext: '.NEF', mb: [45, 60] }, jpgEvery: 1,
      video: { pre: 'DSC_', ext: '.MOV', mb: [600, 2400], every: 30 }, sessions: [['2026-11-25', '16:00', 140, 50]] };
    // 一张卡两台相机（编号重复）：DCIM\\104_FUJI、105_FUJI 是同一台富士，100NCZ_6 是尼康。
    const fujiPart = { cam: 'xt5', photo: { pre: 'DSCF', ext: '.RAF', mb: [38, 52] }, jpgEvery: 1 };
    const DUAL_SPEC = { root: 'E:\\', label: 'EVENT', serial: '3F2A-91C0', fs: 'exFAT', drive: 'removable', total: 238.4 * GB,
      dir: 'DCIM/', cam: 'xt5', basis: [{ k: 'rule', id: 'dcim' }],
      parts: [
        { ...fujiPart, dir: 'DCIM/104_FUJI/', first: 9940, sessions: [['2026-12-13', '15:10', 60, 40]] },
        { ...fujiPart, dir: 'DCIM/105_FUJI/', first: 1, video: { pre: 'DSCF', ext: '.MOV', mb: [400, 1800], every: 40 }, sessions: [['2026-12-14', '09:00', 180, 35]] },
        { cam: 'z8', dir: 'DCIM/100NCZ_8/', first: 1, photo: { pre: 'DSC_', ext: '.NEF', mb: [45, 60] }, jpgEvery: 1, sessions: [['2026-12-14', '09:20', 120, 45]] },
      ] };
    const VIRTUAL_SPEC = { dir: '100CANON/', cam: 'r6', basis: [{ k: 'once' }], first: 1, photo: { pre: 'IMG_', ext: '.JPG', mb: [5, 9] },
      sessions: [['2026-11-24', '11:00', 86, 35]] };

    /** 卡上默认会拷贝的文件（素材 + 不认识的）。拍摄组 shot：同一目录同主文件名。 */
    function buildCardFiles(spec) {
      if (spec.parts) {
        let shots = 0;
        return spec.parts.flatMap((part) => {
          const files = buildCardFiles(part);
          for (const f of files) f.shot += shots;
          shots = Math.max(shots, ...files.map((f) => f.shot));
          return files;
        });
      }
      const rand = rng(hash(spec.serial || spec.label || spec.dir));
      const files = [];
      let shot = 0;
      let n = spec.first;
      const mb = ([lo, hi]) => Math.round((lo + rand() * (hi - lo)) * MB);
      spec.sessions.forEach(([day, hm, count, step], sessionNo) => {
        let t = wall(day, hm);
        for (let i = 0; i < count; i++, n++) {
          shot++;
          const isVideo = !spec.photo || (spec.video && n % spec.video.every === 0);
          const kind = isVideo ? spec.video : spec.photo;
          const base = `${kind.pre}${pad(n, kind.digits || 4)}`;
          const common = { clock: t, cam: spec.cam, shot, no: n, sessionNo };
          files.push({ ...common, rel: `${spec.dir}${base}${kind.ext}`, size: mb(kind.mb), offset: isVideo ? SYS_OFFSET : null, kind: isVideo ? 'video' : 'photo' });
          if (!isVideo && spec.jpgEvery && n % spec.jpgEvery === 0 && kind.ext !== '.JPG') {
            files.push({ ...common, rel: `${spec.dir}${base}.JPG`, size: mb([6, 12]), offset: null, kind: 'photo' });
          }
          t += Math.round(step * (0.6 + rand() * 0.8)) * 1000;
        }
      });
      for (let i = 0; i < (spec.noTime || 0); i++, n++) {
        files.push({ rel: `${spec.dir}${spec.photo.pre}${pad(n, 4)}${spec.photo.ext}`, size: mb(spec.photo.mb), clock: null, offset: null,
          reasonKey: 'capture.no_time', cam: 'unknown', kind: 'photo', shot: ++shot, no: n, sessionNo: -1 });
      }
      for (const [rel, size] of spec.unknown || []) {
        files.push({ rel, size, clock: null, offset: null, reasonKey: 'capture.unsupported', cam: 'unknown', kind: 'other', shot: ++shot, no: 0, sessionNo: -1, unknown: true });
      }
      for (const f of files) f.mtime = (f.clock ?? wall('2026-11-29', '12:00')) + 2000;
      return files;
    }

    function makeCard(spec, root, extra) {
      const files = buildCardFiles(spec);
      const bytes = sum(files);
      const kind = extra.kind || 'volume';
      const card = {
        key: kind === 'virtual' ? `dir:${root}` : `vol:${spec.serial}`, kind, root, label: spec.label || '',
        serial: kind === 'virtual' ? null : spec.serial, fs_type: kind === 'virtual' ? null : spec.fs,
        drive_kind: kind === 'virtual' ? null : (extra.drive || spec.drive || 'removable'),
        total_bytes: kind === 'virtual' ? null : Math.round(spec.total), used_bytes: kind === 'virtual' ? null : Math.round(bytes * 1.004 + 4 * MB),
        basis: spec.basis, identity_weak: !!spec.weak, identity_weak_reason: spec.weak || null, card_session_id: ++M.sessionNo,
        counted: false, stats_error: null, spec, files, dir: spec.dir,
        management: (spec.management || []).map(([rel, key, code, size]) => ({ rel, key, code, size })),
        an: { status: 'none', done: 0, total: 0, error: null, timer: null }, grp: null,
        cls: { status: 'none', revision: 0, sig: '' }, verify: null, lastJob: null, camOffsets: {}, reviewedUnknown: [],
      };
      for (const f of files) f.key = `${card.serial || root}|${f.rel}`;
      return card;
    }

    const cardName = (c) => (c.kind === 'virtual' ? c.root : `${c.root} ${c.label || T('mock.card.no_label')}`);
    const BASIS_TEXT = { known: 'card.basis.known', manual: 'card.basis.manual', once: 'card.basis.manual_once' };
    function basisText(b) {
      if (b.k !== 'rule') return B(BASIS_TEXT[b.k]);
      const path = DEFAULT_RULES.find(([id]) => id === b.id)?.[1];
      const rule = M.rules.find((r) => r.path === path);
      return rule ? ruleShownName(rule) : B(RULE_TEXT[b.id]);
    }
    const cardFilesBytes = (c) => sum(c.files);
    const publicCard = (c) => ({
      key: c.key, kind: c.kind, root: c.root, label: c.label, serial: c.serial, fs_type: c.fs_type, drive_kind: c.drive_kind,
      total_bytes: c.total_bytes, used_bytes: c.used_bytes, matched_by: c.basis.map(basisText),
      identity_weak: c.identity_weak, identity_weak_reason: c.identity_weak_reason, card_session_id: c.card_session_id,
      file_count: c.counted ? c.files.length : null, files_bytes: c.counted ? cardFilesBytes(c) : null, stats_error: c.stats_error,
    });
    const cardsChanged = () => emit('cards-changed', M.cards.map(publicCard));
    const cardByKey = (key) => M.cards.find((c) => c.key === key) || null;

    function addCard(card, statsDelay) {
      M.cards.push(card);
      cardsChanged();
      log('INFO', B('card.event.inserted', { card: cardName(card), basis: card.basis.map(basisText).join(B('card.text.basis_separator')) }));
      if (card.identity_weak) log('WARN', B('card.log.weak', { root: card.root, reason: T(`card.weak.${card.identity_weak_reason}`) }));
      later(pace(statsDelay), () => {
        if (!M.cards.includes(card)) return;
        card.counted = true;
        cardsChanged();
        log('INFO', T('mock.log.stats_done', { card: cardName(card), count: card.files.length, size: human(cardFilesBytes(card)) }));
      });
    }
    function insertCard() {
      const specs = scene.startsWith('structure') ? [DUAL_SPEC, ...SPECS.slice(1)] : SPECS;
      const spec = specs.find((s) => !M.cards.some((c) => c.root === s.root));
      if (!spec) {
        log('WARN', T('mock.log.all_inserted'));
        return;
      }
      addCard(makeCard(spec, spec.root, {}), 1200);
    }
    function removeCard(key, why) {
      const c = cardByKey(key);
      if (!c) return;
      M.cards = M.cards.filter((x) => x !== c);
      clearTimeout(c.an.timer);
      log('INFO', B('card.log.session_ended', { session: c.card_session_id, root: c.root }));
      cardsChanged();
      log('INFO', why || B('card.event.removed', { card: cardName(c) }));
    }
    const isKnown = (c) => M.known.some((k) => k.serial === c.serial);

    // ---------- 存储位置与预设 ----------
    const FOOTAGE = 'D:\\Footage';
    const presets = [
      { id: 'p1', name: 'Studio RAID', path: FOOTAGE, state: 'connected', reason_code: null, free: 1.62 * TB },
      { id: 'p2', name: 'Travel SSD', path: 'T:\\Magpie', state: 'not_connected', reason_code: 'storage.reason.volume_absent', free: null },
      { id: 'p3', name: 'Club NAS', path: '\\\\club-nas\\media', state: 'unconfirmed', reason_code: 'storage.reason.no_identity', free: null },
    ];
    // 当前选择：{ kind: 'preset', id } / { kind: 'custom', path, state, reason_code } / null
    M.current = scene === 'first-run' ? null : { kind: 'preset', id: 'p1' };
    M.cullSel = null; // null 跟随拷卡；否则同上
    const STORAGE_REASON = {
      volume_absent: 'storage.reason.volume_absent', other_volume: 'storage.reason.other_volume', folder_missing: 'storage.reason.folder_missing',
      no_identity: 'storage.reason.no_identity', identity_changed: 'storage.reason.identity_changed', redirected: 'storage.reason.redirected',
      query_failed: 'storage.reason.query_failed',
    };
    const reasonText = (code) => (code ? B(code) : null);
    function rootStatus(sel) {
      if (!sel) return null;
      if (sel.kind === 'preset') {
        const p = presets.find((x) => x.id === sel.id);
        if (!p) return null;
        return { kind: 'preset', preset_id: p.id, name: p.name, path: p.path, state: p.state, reason_code: p.reason_code,
          reason: reasonText(p.reason_code), free_bytes: p.state === 'connected' ? Math.round(p.free) : null };
      }
      return { kind: 'custom', preset_id: null, name: sel.path, path: sel.path, state: sel.state || 'connected', reason_code: sel.reason_code || null,
        reason: reasonText(sel.reason_code), free_bytes: (sel.state || 'connected') === 'connected' ? Math.round(812.4 * GB) : null };
    }
    const currentRoot = () => rootStatus(M.current);
    const cullRootStatus = () => (M.cullSel ? rootStatus(M.cullSel) : currentRoot());
    function storageDto() {
      const cur = currentRoot();
      return {
        current: cur,
        presets: presets.map((p) => ({ ...rootStatus({ kind: 'preset', id: p.id }), id: p.id, selected: M.current?.kind === 'preset' && M.current.id === p.id })),
        cull: { current: cullRootStatus(), follows_copy: !M.cullSel },
      };
    }
    const connected = (s) => !!s && s.state === 'connected';
    /** 开始拷贝前的存储位置检查（错误文字对应 storage.refused.*）。 */
    function storageRefusal() {
      const cur = currentRoot();
      if (!cur) return B('storage.refused.no_root');
      if (cur.state === 'not_connected') return B('storage.refused.not_connected', { name: cur.name, reason: cur.reason, path: cur.path });
      if (cur.state === 'unconfirmed') return B('storage.refused.unconfirmed', { name: cur.name, reason: cur.reason, path: cur.path });
      return null;
    }
    function storageChanged() {
      emit('storage-changed', storageDto());
    }
    function normRoot(p) {
      const s = String(p || '').trim();
      return /^[A-Za-z]:\\?$/.test(s) ? `${s[0].toUpperCase()}:\\` : s.replace(/[\\/]+$/, '');
    }
    const isAbsolute = (p) => /^[A-Za-z]:\\/.test(p) || /^[A-Za-z]:$/.test(p) || p.startsWith('\\\\');
    /** 拷卡的存储根目录换了：索引重来，分类结果作废。 */
    function copyRootChanged() {
      startIndex(false);
      for (const c of M.cards) {
        c.cls = { status: 'none', revision: c.cls.revision, sig: '' };
        if (c.an.status === 'ready') later(pace(900), () => classifyCard(c));
      }
      if (!M.cullSel) cullRootChanged();
    }

    // ---------- 备份索引 ----------
    const index = { state: 'none', root: null, files: 0, pending: 0, first_run: false, unreadable: 0, error: null, timer: null, firstRun: false };
    const indexDto = () => ({ state: index.state, root: index.root, files: index.files, pending_folders: index.pending, first_run: index.first_run,
      unreadable_folders: index.unreadable, error: index.error });
    function setIndex(patch) {
      Object.assign(index, patch);
      emit('index-status', indexDto());
    }
    /** firstRun：首次准备（慢，看得到进度）；否则是启动时的对账（很快）。 */
    function startIndex(firstRun) {
      clearInterval(index.timer);
      const cur = currentRoot();
      if (!cur) { setIndex({ state: 'none', root: null, files: 0, pending: 0, first_run: false }); return; }
      if (!connected(cur)) {
        setIndex({ state: 'unavailable', root: cur.path, pending: 0 });
        log('WARN', B('library.log.unavailable', { root: cur.path }));
        reclassifyAll();
        return;
      }
      const total = cur.path === FOOTAGE ? 48210 : 3120;
      setIndex({ state: 'opening', root: cur.path, files: firstRun ? 0 : total, pending: 0, first_run: firstRun, unreadable: 0, error: null });
      later(pace(300), () => {
        if (index.root !== cur.path) return;
        log('INFO', B('library.log.opened', { root: cur.path, files: index.files, pending: firstRun ? 412 : 12 }));
        let pending = firstRun ? 412 : 12;
        const step = firstRun ? 9 : 4;
        setIndex({ state: 'preparing', pending });
        index.timer = setInterval(() => {
          pending = Math.max(0, pending - step);
          const files = firstRun ? Math.round(total * (1 - pending / 412)) : total;
          if (pending > 0) {
            setIndex({ files, pending, unreadable: firstRun && pending < 200 ? 2 : 0 });
            return;
          }
          clearInterval(index.timer);
          setIndex({ state: 'ready', files: total, pending: 0, first_run: false, unreadable: firstRun ? 2 : 0 });
          log('INFO', B(firstRun ? 'library.log.prepared' : 'library.log.reconciled', { root: cur.path, files: total }));
          reclassifyAll();
        }, pace(200));
      });
    }

    // ---------- 选片的文件系统（模拟的存储根目录内容） ----------
    const fsByRoot = new Map();
    const parentOf = (rel) => (rel.includes('/') ? rel.slice(0, rel.lastIndexOf('/')) : '');
    const relName = (rel) => rel.slice(rel.lastIndexOf('/') + 1);
    const KIND_BY_EXT = { CR3: 'raw', CR2: 'raw', NEF: 'raw', ARW: 'raw', RAF: 'raw', DNG: 'raw', JPG: 'jpeg', JPEG: 'jpeg', MP4: 'video', MOV: 'video' };
    const kindOf = (name) => KIND_BY_EXT[extOf(name)] || 'other';
    function fsFor(root) {
      const key = root.toLowerCase();
      if (!fsByRoot.has(key)) {
        const fs = { root, dirs: new Map() };
        fsByRoot.set(key, fs);
        ensureDir(fs, '');
        if (key === FOOTAGE.toLowerCase()) seedFootage(fs);
        else seedGeneric(fs);
      }
      return fsByRoot.get(key);
    }
    function ensureDir(fs, rel) {
      let d = fs.dirs.get(rel);
      if (!d) {
        d = { rel, files: [], subdirs: new Set(), unreadable: false, orphans: 0, infoRead: false };
        fs.dirs.set(rel, d);
        if (rel) ensureDir(fs, parentOf(rel)).subdirs.add(relName(rel));
      }
      return d;
    }
    const fullOf = (fs, rel) => (rel ? joinPath(fs.root, rel.replace(/\//g, '\\')) : fs.root);
    const fileRel = (f) => (f.dir ? `${f.dir}/${f.name}` : f.name);
    const fileFull = (f) => fullOf(f.fs, fileRel(f));
    /** 找某个完整路径对应的选片文件（任何根目录下）。 */
    function fileAt(full) {
      for (const fs of fsByRoot.values()) {
        const root = fs.root.toLowerCase();
        const p = full.toLowerCase();
        if (!p.startsWith(root)) continue;
        const rel = full.slice(fs.root.length).replace(/^\\+/, '').replace(/\\/g, '/');
        const d = fs.dirs.get(parentOf(rel));
        const f = d && d.files.find((x) => x.name.toLowerCase() === relName(rel).toLowerCase());
        if (f) return f;
      }
      return null;
    }
    function dirAt(full) {
      for (const fs of fsByRoot.values()) {
        if (!full.toLowerCase().startsWith(fs.root.toLowerCase())) continue;
        const rel = full.slice(fs.root.length).replace(/^\\+/, '').replace(/\\/g, '/');
        if (fs.dirs.has(rel)) return { fs, rel };
      }
      return null;
    }

    /** 一个照片 / 视频文件的拍摄信息（由 seed 决定，同一文件每次一样）。 */
    function addFile(fs, dirRel, props) {
      const d = ensureDir(fs, dirRel);
      const f = { fs, dir: dirRel, sidecars: [], rating: null, rejected: false, label: null, problem: null, thumb_cached: true,
        infoReady: false, offset: null, readonly: false, ...props };
      f.id = ++M.fileId;
      f.kind = kindOf(f.name);
      f.seed = hash(`${dirRel}/${f.name}`);
      const cam = CAMERAS[f.cam || 'unknown'];
      const r = rng(f.seed);
      if (f.w == null) {
        const portrait = f.kind !== 'video' && r() < 0.22;
        const [w, h] = f.kind === 'video' ? [3840, 2160] : [cam.w, cam.h];
        f.w = portrait ? h : w;
        f.h = portrait ? w : h;
      }
      if (f.kind === 'video' && f.duration == null) f.duration = Math.round((6 + r() * 70) * 1000);
      if (f.lens == null) f.lens = cam.lens[Math.floor(r() * cam.lens.length)] || null;
      if (f.focal == null && f.lens) f.focal = [24, 35, 50, 70, 105, 135, 200][Math.floor(r() * 7)];
      if (f.fnum == null) f.fnum = [2.8, 4, 5.6, 8][Math.floor(r() * 4)];
      if (f.iso == null) f.iso = [100, 200, 400, 800, 1600, 3200, 6400][Math.floor(r() * 7)];
      if (f.exposure == null) f.exposure = f.kind === 'video' ? '1/50' : ['1/1000', '1/500', '1/250', '1/125', '1/60', '0.5'][Math.floor(r() * 6)];
      if (f.mtime == null) f.mtime = (f.taken ?? wall('2026-11-30', '12:00')) + 4000;
      d.files.push(f);
      M.byId.set(f.id, f);
      return f;
    }
    function removeFile(f) {
      const d = f.fs.dirs.get(f.dir);
      if (d) d.files = d.files.filter((x) => x !== f);
      M.byId.delete(f.id);
      M.kept.delete(fileFull(f).toLowerCase());
    }

    const ROBOTICS = '2026.11.28 - Robotics Finals';
    const CONCERT = '2026.11.29 - Spring Concert';
    // 用户数据：含中文的项目名（2026.10.03 - 开学典礼），用来看英文界面里的字体回退。
    const CEREMONY = '2026.10.03 - \u5f00\u5b66\u5178\u793c';
    function seedFootage(fs) {
      // 1) 和 E:\ 卡第一场同名的文件：插 E:\ 卡时备份对比能对上（已备份、疑似、删过的）。
      const spec = SPECS[0];
      for (const cf of buildCardFiles(spec)) {
        if (cf.sessionNo !== 0) continue;
        const key = `${spec.serial}|${cf.rel}`;
        if (cf.no % 37 === 10) { M.gone.add(key); continue; } // 之前在资源管理器里删掉了
        if (cf.no % 31 === 5) { M.culled.add(key); continue; } // 之前在选片里删掉了
        const how = cf.no % 45 === 7 ? 'differs' : cf.no % 17 === 3 ? 'no_record' : 'record';
        const name = baseName(cf.rel);
        const f = addFile(fs, ROBOTICS, { name, size: cf.size + (how === 'differs' ? 4096 : 0), taken: cf.clock, offset: cf.offset, cam: 'r5', link: key,
          thumb_cached: cf.no % 11 !== 0 });
        M.local.set(key, { path: fileFull(f), how, marked: false });
        if (f.kind === 'raw' && cf.no % 10 === 0) f.sidecars.push(`${stem(name)}.xmp`);
        if (cf.no % 13 === 0) f.rating = 5;
        else if (cf.no % 7 === 0) f.rating = 3;
        if (cf.no % 19 === 0) f.label = 'Red';
        else if (cf.no % 23 === 0) f.label = 'Green';
        if (cf.no === 4020) { f.rating = null; f.rejected = true; }
        if (cf.no === 4033) f.label = 'Approved';
        if (cf.no === 4013) f.readonly = true;
        if (cf.no === 4014) Object.assign(f, f.kind === 'jpeg' ? { label: 'Yellow' } : { rating: 2 }); // 同步时的冲突
      }
      const t0 = wall('2026-11-28', '11:20');
      addFile(fs, ROBOTICS, { name: 'IMG_4190.JPG', size: 0, taken: null, cam: 'r5', problem: 'cull.problem.empty' });
      addFile(fs, ROBOTICS, { name: 'IMG_4191.CR3', size: 31 * MB, taken: null, cam: 'r5', problem: 'cull.problem.bad_header' });
      addFile(fs, ROBOTICS, { name: 'IMG_4192.DNG', size: 52 * MB, taken: t0, cam: 'r5', rating: 2 });
      addFile(fs, ROBOTICS, { name: 'IMG_4193.CR3', size: 29 * MB, taken: t0 + 60000, cam: 'r5', rating: 4, label: 'Blue' });
      addFile(fs, ROBOTICS, { name: 'IMG_4193.JPG', size: 9 * MB, taken: t0 + 65000, cam: 'r5', rating: 3 }); // 时间差 5 秒：不配对
      addFile(fs, ROBOTICS, { name: 'poster-draft.psd', size: 88 * MB, taken: null, cam: 'unknown', problem: 'cull.problem.unsupported' });
      ensureDir(fs, ROBOTICS).orphans = 2;

      // 2) 带子文件夹的项目：含子文件夹时一起列出；Private 打不开。
      const z8 = (dir, pre, first, count, day, hm, step, opt = {}) => {
        let t = wall(day, hm);
        for (let i = 0; i < count; i++) {
          const n = first + i;
          const base = `${pre}${pad(n, 4)}`;
          const video = opt.videoEvery && n % opt.videoEvery === 0;
          if (video) addFile(fs, dir, { name: `${base}.MOV`, size: Math.round((300 + (n % 7) * 120) * MB), taken: t, offset: SYS_OFFSET, cam: opt.cam || 'z8' });
          else {
            const jpg = addFile(fs, dir, { name: `${base}.JPG`, size: Math.round((8 + (n % 5)) * MB), taken: t, cam: opt.cam || 'z8' });
            if (opt.rawEvery && n % opt.rawEvery === 0) {
              const raw = addFile(fs, dir, { name: `${base}.NEF`, size: Math.round((48 + (n % 9)) * MB), taken: t, cam: opt.cam || 'z8', w: jpg.w, h: jpg.h });
              if (n % (opt.rawEvery * 2) === 0) raw.rating = 4;
            }
            if (opt.rate && n % opt.rate === 0) jpg.rating = 1 + (n % 5);
          }
          t += step * 1000;
        }
      };
      z8(CONCERT, 'DSC_', 1, 10, '2026-11-29', '18:00', 40);
      z8(`${CONCERT}/Stage`, 'DSC_', 11, 60, '2026-11-29', '19:05', 25, { rawEvery: 3, rate: 8 });
      z8(`${CONCERT}/Backstage`, 'DSC_', 71, 34, '2026-11-29', '21:40', 30, { videoEvery: 7 });
      ensureDir(fs, `${CONCERT}/Private`).unreadable = true;
      // 3) 中文项目名和文件名（用户数据）。
      z8(CEREMONY, 'IMG_', 2001, 23, '2026-10-03', '09:30', 60, { cam: 'r6', rate: 6 });
      addFile(fs, CEREMONY, { name: '\u5408\u5f71_01.JPG', size: 11 * MB, taken: wall('2026-10-03', '11:58'), cam: 'r6' }); // 用户数据：合影_01.JPG
      // 4) 更深的层级和空文件夹。
      z8('Archive/2025/2025.06.01 - Graduation', 'IMG_', 801, 12, '2025-06-01', '15:00', 90, { cam: 'r6' });
      ensureDir(fs, 'Inbox');
    }
    function seedGeneric(fs) {
      let t = wall('2026-11-20', '10:00');
      for (let i = 1; i <= 30; i++, t += 45000) addFile(fs, 'Photos', { name: `IMG_${pad(i, 4)}.JPG`, size: (6 + (i % 4)) * MB, taken: t, cam: 'r6' });
      for (let i = 1; i <= 4; i++, t += 120000) addFile(fs, 'Videos', { name: `MVI_${pad(i, 4)}.MP4`, size: (200 + i * 90) * MB, taken: t, offset: SYS_OFFSET, cam: 'r6' });
    }

    // ---------- 设置 ----------
    const LAYOUT_NAME = { flat: 'import.layout_name.flat', preserve_structure: 'import.layout_name.preserve_structure', custom: 'import.layout_name.custom' };
    const HASH_NAME = { blake3: 'BLAKE3', xxh3: 'XXH3-128', sha256: 'SHA-256' };
    M.layout = 'flat';
    M.templates = scene === 'structure-template' || scene === 'settings-structure'
      ? [{ id: 't1', name: 'RAW + JPEG', folders: ['RAW', 'JPEG', 'Video', 'Selects'], raw: 'RAW', jpeg: 'JPEG', heif: 'JPEG',
        mov: 'Video', mp4: 'Video', video: 'Video', audio: '', other: '', by_camera: 'outer' }] : [];
    M.template = scene === 'structure-template' ? 't1' : '';
    M.hash = 'blake3';
    M.rules = defaultRules();
    M.mgmt = null; // null 为默认规则
    M.known = [
      { serial: '0C1D-2E3F', serial_raw: 0x0C1D2E3F, label: '', added_at: '2026-10-12T09:05:31+08:00' },
      { serial: '5E6F-7A8B', serial_raw: 0x5E6F7A8B, label: 'GOPRO_12', added_at: '2026-09-30T18:22:05+08:00' },
    ];
    const mgmtDto = (r) => ({ pattern: r.pattern, reason_key: r.reason_key, enabled: r.enabled,
      reason: r.reason_key === 'custom' ? '' : mgmtText(r.reason_key), verified: r.verified ?? null });
    function settingsDto() {
      const cur = currentRoot();
      return {
        default_root: cur ? cur.path : null, layout: M.layout, hash_algorithm: M.hash,
        detection_rules: M.rules.map((r) => ({ name: ruleShownName(r), path: r.path, enabled: r.enabled })),
        default_rules: defaultRules(),
        management_rules: (M.mgmt || defaultMgmt()).map(mgmtDto),
        default_management_rules: defaultMgmt().map(mgmtDto),
        known_cards: clone(M.known), dng_sidecar: M.dng, language: M.lang,
        folder_templates: clone(M.templates), default_template: M.template,
      };
    }
    /** 保存设置后后端丢掉分析和分类结果。 */
    function dropAnalysis() {
      for (const c of M.cards) {
        clearTimeout(c.an.timer);
        c.an = { status: 'none', done: 0, total: 0, error: null, timer: null };
        c.grp = null;
        c.cls = { status: 'none', revision: c.cls.revision, sig: '' };
      }
    }
    /** 整理模板并列出问题（空名称、重名）。 */
    function templateErrors(templates) {
      const errors = [];
      const names = new Set();
      for (const t of templates) {
        t.name = String(t.name || '').trim();
        if (!t.name) errors.push(B('structure.error.template_row', { name: t.name, error: B('structure.error.template_name') }));
        else if (names.has(t.name.toLowerCase())) errors.push(B('structure.error.template_duplicate', { name: t.name }));
        names.add(t.name.toLowerCase());
        for (const k of StructureRules.TYPES) t[k] = StructureRules.ensure(t.folders, t[k]);
      }
      return errors;
    }
    function saveSettings(s) {
      const errors = [];
      const seen = new Map();
      const rules = (s.detection_rules || []).map((r, i) => {
        const row = i + 1;
        const name = String(r.name || '').trim();
        const path = String(r.path || '').trim().replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
        if (!name) errors.push(B('config.check.rule_name_missing', { row }));
        let why = null;
        if (!path) why = B('config.check.rule_path_empty');
        else if (/^[A-Za-z]:/.test(path)) why = B('config.check.rule_path_not_relative');
        else if (path.split('/').some((seg) => seg === '..' || seg === '.' || seg === '')) why = B('config.check.rule_path_bad_segment');
        if (why) errors.push(B('config.check.rule_row', { row, error: B('config.check.rule_path', { path, why }) }));
        else if (seen.has(path.toLowerCase())) errors.push(B('config.check.rule_duplicate', { row, path }));
        seen.set(path.toLowerCase(), row);
        return { name, path, enabled: !!r.enabled };
      });
      if (!['preserve_structure', 'flat'].includes(s.layout)) errors.push(B('app.input.bad_layout', { value: s.layout }));
      if (!HASH_NAME[s.hash_algorithm]) errors.push(B('app.input.bad_hash', { value: s.hash_algorithm }));
      let mgmt = null;
      if (s.management_rules) {
        const patterns = new Set();
        mgmt = s.management_rules.map((r, i) => {
          const row = i + 1;
          const pattern = String(r.pattern || '').trim().replace(/\\/g, '/');
          let why = null;
          if (!pattern) why = B('config.management.empty');
          else if (pattern.startsWith('/') || /^[A-Za-z]:/.test(pattern)) why = B('config.management.not_relative');
          else if (pattern.replace(/\/$/, '').split('/').some((seg) => !seg || seg === '.' || seg === '..')) why = B('config.management.bad_segment');
          else if (pattern.replace(/\/$/, '').split('/').some((seg) => /^\*+$/.test(seg))) why = B('config.management.too_broad');
          if (why) errors.push(B('config.management.row', { row, error: why }));
          else if (patterns.has(pattern.toLowerCase())) errors.push(B('config.management.duplicate', { row, pattern }));
          patterns.add(pattern.toLowerCase());
          const builtin = MGMT.find((m) => m[1] === r.reason_key);
          const same = !!builtin && builtin[0] === pattern;
          return { pattern, reason_key: builtin ? r.reason_key : 'custom', enabled: !!r.enabled, verified: same ? builtin[2] : null };
        });
      }
      if (s.dng_sidecar && !['ask', 'allow', 'deny'].includes(s.dng_sidecar)) errors.push(B('mark.error.bad_request'));
      const templates = s.folder_templates ? clone(s.folder_templates) : M.templates;
      const template = s.default_template ?? M.template;
      errors.push(...templateErrors(templates));
      if (template && !templates.some((t) => t.id === template)) errors.push(B('structure.error.template_missing'));
      let root = null;
      const cur = currentRoot();
      if (s.default_root && (!cur || normRoot(s.default_root) !== cur.path)) {
        root = normRoot(s.default_root);
        if (!isAbsolute(root)) errors.push(B('config.check.root_not_absolute', { path: root }));
      }
      if (errors.length) throw errors.join('\n');
      M.rules = rules;
      M.layout = s.layout;
      M.templates = templates;
      M.template = template;
      M.hash = s.hash_algorithm;
      if (mgmt) M.mgmt = mgmt;
      if (s.dng_sidecar) M.dng = s.dng_sidecar;
      dropAnalysis();
      if (root) {
        M.current = { kind: 'custom', path: root, state: 'connected', reason_code: null };
        copyRootChanged();
        storageChanged();
      }
      const now = currentRoot();
      log('INFO', B('app.text.settings_saved', { root: now ? now.path : B('app.text.not_set'), layout: M.layout, hash: HASH_NAME[M.hash],
        rules: rules.length, enabled: rules.filter((r) => r.enabled).length }));
      return settingsDto();
    }

    // ---------- 读拍摄信息（分析） ----------
    function analyzeCard(card, force) {
      if (!force && (card.an.status === 'running' || card.an.status === 'ready')) return;
      clearTimeout(card.an.timer);
      const total = card.files.length;
      card.an = { status: 'running', done: 0, total, error: null, timer: null };
      card.grp = null;
      card.cls = { status: 'none', revision: card.cls.revision, sig: '' };
      log('INFO', B('analyze.log.start', { root: card.root, count: total }));
      const ticks = Math.max(4, Math.round(pace(1600) / 100));
      let i = 0;
      const step = () => {
        if (!M.cards.includes(card) || card.an.status !== 'running') return;
        i++;
        card.an.done = Math.min(total, Math.round((total * i) / ticks));
        emit('analysis-progress', { card_key: card.key, done: card.an.done, total });
        if (i < ticks) {
          card.an.timer = later(100, step);
          return;
        }
        if (opts.analysis === 'fail') {
          card.an.status = 'failed';
          card.an.error = B('diag.read_error');
          log('ERROR', B('analyze.log.failed', { error: card.an.error }));
          emit('analysis-finished', { card_key: card.key, status: 'failed', error: card.an.error });
          return;
        }
        card.an.status = 'ready';
        card.grp = suggest(card, null);
        log('INFO', B('analyze.log.done', { count: total, timed: card.files.filter((f) => f.clock != null).length }));
        emit('analysis-finished', { card_key: card.key, status: 'ready', error: null });
        card.cls.status = 'running';
        later(pace(700), () => classifyCard(card));
      };
      card.an.timer = later(100, step);
    }
    function cancelAnalysis(card) {
      if (card.an.status !== 'running') return;
      clearTimeout(card.an.timer);
      card.an.status = 'cancelled';
      log('INFO', B('analyze.log.cancelled'));
      emit('analysis-finished', { card_key: card.key, status: 'cancelled', error: null });
    }

    // ---------- 备份对比 ----------
    const CATS = ['backed_up', 'suspect_unverified', 'suspect_differs', 'culled', 'copied_before', 'new'];
    const localOf = (f) => {
      const loc = M.local.get(f.key);
      return loc && fileAt(loc.path) ? loc : null;
    };
    /** 一个卡上文件的分类：[分类, 原因代码, 匹配到的本地文件]。 */
    function fileClass(f) {
      if (!connected(currentRoot()) || opts.classify === 'all_new') return ['new', 'class.reason.new', []];
      const loc = localOf(f);
      const match = loc ? [loc.path] : [];
      if (f.verifyFail === 'verify.failed.content_differs') return ['suspect_differs', 'class.reason.verify_differs', match];
      if (f.verifyFail) return ['suspect_unverified', 'class.reason.verify_failed', match];
      if (opts.classify === 'all_backed') return ['backed_up', 'class.reason.backed_up', match];
      if (M.culled.has(f.key) && !loc) return ['culled', 'class.reason.culled', []];
      if (f.confirmed && !loc) return ['suspect_unverified', 'class.reason.local_changed', []];
      if (f.confirmed === 'verified') return ['backed_up', 'class.reason.verified', match];
      if (opts.classify === 'all_gone') return ['copied_before', 'class.reason.copied_before', []];
      if (loc) {
        if (loc.how === 'no_record') return ['suspect_unverified', 'class.reason.no_record', match];
        if (loc.how === 'differs') return ['suspect_differs', 'class.reason.content_differs', match];
        return ['backed_up', loc.marked ? 'class.reason.backed_up_marked' : 'class.reason.backed_up', match];
      }
      if (M.gone.has(f.key) && index.state === 'ready') return ['copied_before', 'class.reason.copied_before', []];
      if (opts.classify === 'no_new') return ['copied_before', 'class.reason.copied_before', []];
      return ['new', f.unreadable ? 'class.reason.unreadable' : 'class.reason.new', []];
    }
    function incompleteList() {
      const root = currentRoot();
      const out = [];
      if (!root) out.push(['class.incomplete.no_root', null]);
      else if (!connected(root)) out.push(['class.incomplete.root_unavailable', null]);
      else {
        if (index.state === 'preparing' || index.state === 'opening') out.push(['class.incomplete.preparing', null]);
        if (index.state === 'cancelled') out.push(['class.incomplete.cancelled', null]);
        if (index.unreadable) out.push(['class.incomplete.unreadable_dirs', String(index.unreadable)]);
        if (opts.classify === 'incomplete') out.push(['class.incomplete.local_read_errors', '3'], ['class.incomplete.card_read_errors', '1']);
      }
      return out.map(([code, detail]) => ({ code, message: B(code), detail }));
    }
    function classifyCard(card) {
      if (!M.cards.includes(card) || card.an.status !== 'ready') return;
      for (const f of card.files) [f.cls, f.clsReason, f.matches] = fileClass(f);
      if (opts.classify === 'incomplete' && card.files[3]) {
        const f = card.files[3];
        [f.cls, f.clsReason, f.matches] = ['new', 'class.reason.unreadable', []];
      }
      card.cls.incomplete = incompleteList();
      const sig = JSON.stringify([currentRoot()?.path, card.files.map((f) => `${f.cls}${f.clsReason}`).join(), card.cls.incomplete.map((x) => x.code)]);
      const first = card.cls.status !== 'ready';
      card.cls.status = 'ready';
      if (sig === card.cls.sig) return;
      card.cls.sig = sig;
      card.cls.revision = ++M.classRev;
      if (first) {
        const n = (code) => card.files.filter((f) => f.cls === code).length;
        const partial = card.cls.incomplete.length ? B('class.log.partial', { reasons: card.cls.incomplete.map((x) => x.message).join('; ') }) : '';
        log('INFO', B('class.log.done', { root: currentRoot()?.path || '-', backed: n('backed_up'), suspect: n('suspect_unverified') + n('suspect_differs'),
          culled: n('culled'), gone: n('copied_before'), fresh: n('new'), candidates: card.files.length - n('new'), bytes: human(sum(card.files.filter((f) => f.cls !== 'new'))), seconds: '0.4', partial }));
      }
      emit('classification-changed', { card_key: card.key });
    }
    function reclassifyAll() {
      for (const c of M.cards) if (c.cls.status === 'ready' || c.cls.status === 'running') classifyCard(c);
    }
    function classificationDto(card) {
      const cur = currentRoot();
      const base = { card_key: card.key, status: card.cls.status === 'ready' ? 'ready' : card.an.status === 'ready' ? 'running' : 'none',
        refreshing: false, root: cur ? cur.path : null, complete: false, incomplete: [], total_files: card.files.length,
        total_bytes: cardFilesBytes(card), categories: [], revision: card.cls.revision };
      if (base.status !== 'ready') return base;
      base.incomplete = card.cls.incomplete;
      base.complete = !base.incomplete.length;
      base.categories = CATS.map((code) => {
        const list = card.files.filter((f) => f.cls === code);
        const folders = new Map();
        if (!['new', 'culled', 'copied_before'].includes(code)) {
          for (const f of list) for (const m of f.matches) {
            const dir = m.slice(0, m.lastIndexOf('\\'));
            folders.set(dir, (folders.get(dir) || 0) + 1);
          }
        }
        return { code, files: list.length, bytes: sum(list), folders: [...folders].map(([path, files]) => ({ path, files })) };
      });
      return base;
    }
    const inScope = (f, scope) => f.cls === 'new'
      || (scope.include_suspect && (f.cls === 'suspect_unverified' || f.cls === 'suspect_differs'))
      || (scope.include_culled && f.cls === 'culled')
      || (scope.include_copied_before && f.cls === 'copied_before');
    const newOnly = (scope) => !!scope && scope.mode === 'new_only';

    // ---------- 按拍摄时间分组 ----------
    function cardShots(card) {
      if (!card.shots) {
        const m = new Map();
        for (const f of card.files) {
          if (!m.has(f.shot)) m.set(f.shot, { id: f.shot, files: [] });
          m.get(f.shot).files.push(f);
        }
        card.shots = m;
      }
      return card.shots;
    }
    function shotTime(card, s) {
      let t = null;
      for (const f of s.files) {
        const x = shownTime(f.clock, f.offset, CAMERAS[f.cam].key, card);
        if (x != null && (t == null || x < t)) t = x;
      }
      return t;
    }
    /** 一套照片算哪一天拍的：读不到拍摄时间时用文件修改时间。 */
    function shotDay(card, s) {
      const t = shotTime(card, s);
      return dayOf(t != null ? t : Math.min(...s.files.map((f) => f.mtime)));
    }
    /** 卡上素材的拍摄日期（DayDto）：不受拷贝范围影响。 */
    function dayList(card, policy) {
      const days = new Map();
      for (const s of cardShots(card).values()) {
        const date = shotDay(card, s);
        const guessed = shotTime(card, s) == null;
        for (const f of s.files) {
          if (fileScope(card, f, policy, null) === 'ignored') continue;
          if (!days.has(date)) days.set(date, { date, files: 0, bytes: 0, by_modified: 0, categories: [] });
          const d = days.get(date);
          d.files++;
          d.bytes += f.size;
          if (guessed) d.by_modified++;
          if (card.cls.status !== 'ready') continue;
          let c = d.categories.find((x) => x.code === f.cls);
          if (!c) d.categories.push(c = { code: f.cls, files: 0, bytes: 0 });
          c.files++;
          c.bytes += f.size;
        }
      }
      return [...days.values()].sort((a, b) => (a.date < b.date ? -1 : 1));
    }
    /** 按日期建议分组；old 是之前的分组（改时区、相机校正后名称跟着照片走）。 */
    function suggest(card, old) {
      const g = { revision: ++M.groupRev, slots: new Map(), groups: new Map() };
      const byDay = new Map();
      for (const s of cardShots(card).values()) {
        const t = shotTime(card, s);
        if (t == null) {
          g.slots.set(s.id, { slot: 'unassigned', group: null });
          continue;
        }
        const day = dayOf(t);
        if (!byDay.has(day)) byDay.set(day, []);
        byDay.get(day).push(s.id);
      }
      for (const day of [...byDay.keys()].sort()) {
        const id = ++M.groupId;
        g.groups.set(id, { id, name: '', date: null, skip: false });
        for (const sid of byDay.get(day)) g.slots.set(sid, { slot: 'group', group: id });
      }
      if (old) {
        for (const grp of g.groups.values()) {
          const members = [...g.slots].filter(([, v]) => v.group === grp.id).map(([k]) => k);
          const votes = new Map();
          let allSkipped = members.length > 0;
          for (const sid of members) {
            const o = old.slots.get(sid);
            const og = o && o.slot === 'group' ? old.groups.get(o.group) : null;
            if (og && og.name) votes.set(og.name, (votes.get(og.name) || 0) + 1);
            if (!(o && (o.slot === 'skip' || (og && og.skip)))) allSkipped = false;
          }
          const best = [...votes].sort((a, b) => b[1] - a[1])[0];
          if (best) grp.name = best[0];
          grp.skip = allSkipped;
        }
        for (const [sid, v] of g.slots) {
          const o = old.slots.get(sid);
          if (v.slot === 'unassigned' && o && o.slot === 'skip') g.slots.set(sid, { slot: 'skip', group: null });
        }
      }
      return g;
    }
    function resuggestAll() {
      for (const c of M.cards) if (c.grp) c.grp = suggest(c, c.grp);
    }
    const ILLEGAL = /[<>:"/\\|?*\x00-\x1f]/g;
    const cleanName = (name) => String(name || '').replace(ILLEGAL, '').trim().replace(/[. ]+$/, '');
    function fileScope(card, f, policy, scope) {
      if (policy === 'skip' && f.unknown && card.reviewedUnknown.includes(f.rel)) return 'ignored';
      if (scope && scope.dates && !scope.dates.includes(shotDay(card, cardShots(card).get(f.shot)))) return 'date';
      if (newOnly(scope) && card.cls.status === 'ready' && !inScope(f, scope)) return 'out';
      return 'in';
    }
    const thumbKind = (f) => (f.kind === 'video' ? 'video' : f.kind === 'other' ? 'other' : 'photo');
    function shotThumb(card, st) {
      const f = st.s.files[0];
      const kind = thumbKind(f);
      const pseudo = { id: `card:${f.key}`, seed: hash(f.key), kind: kind === 'video' ? 'video' : extOf(f.rel) === 'JPG' ? 'jpeg' : 'raw',
        name: baseName(f.rel), w: kind === 'video' ? 1920 : 1500, h: 1000, no: f.no, duration: 30000 };
      const data = kind === 'other' || f.cam === 'fx3' ? null : thumbData(pseudo, 160);
      return { shot_id: st.s.id, name: baseName(f.rel), time: st.time != null ? fmtTime(st.time) : null, kind, data, orientation: 1 };
    }
    function shotDto(st, v) {
      const files = st.files.length ? st.files : st.s.files;
      const rel = st.s.files[0].rel;
      return { shot_id: st.s.id, names: files.map((f) => baseName(f.rel)), dir: rel.includes('/') ? rel.slice(0, rel.lastIndexOf('/')) : '',
        files: files.length, bytes: sum(files), time: st.time != null ? fmtTime(st.time) : null,
        reason: st.time == null ? B(st.s.files[0].reasonKey || 'capture.no_time') : null,
        slot: v.slot, group_id: v.slot === 'group' ? v.group : null };
    }
    /** 一套文件里每个文件的类型；附属文件跟着主文件。 */
    function typeOf(f, shot) {
      const { TYPES, EXTENSIONS } = StructureRules;
      const own = (x) => TYPES.find((k) => EXTENSIONS[k].includes(extOf(x.rel))) || 'other';
      if (!['audio', 'other'].includes(own(f))) return own(f);
      return TYPES.find((k) => shot.files.some((x) => own(x) === k));
    }
    const shotCamera = (shot) => CAMERAS[(shot.files.find((f) => f.cam !== 'unknown') || shot.files[0]).cam];
    /** 项目文件夹结构用的来源清单（StructureViewDto）。stat：拍摄组 → 要拷的文件；copied：在不在会拷的分组里。 */
    function structureView(card, stat, copied) {
      const sources = new Map();
      for (const { s, files } of stat.values()) {
        for (const f of files) {
          const at = { camera: shotCamera(s).key, date: shotDay(card, s), kind: typeOf(f, s) };
          const id = Object.values(at).join('|');
          if (!sources.has(id)) sources.set(id, { ...at, files: 0, bytes: 0, grouped_files: 0, grouped_bytes: 0 });
          const x = sources.get(id);
          x.files++;
          x.bytes += f.size;
          if (copied(s.id)) { x.grouped_files++; x.grouped_bytes += f.size; }
        }
      }
      const cams = [...new Map(card.files.map((f) => [CAMERAS[f.cam].key, CAMERAS[f.cam]])).values()];
      const BRAND = { FUJIFILM: 'Fuji', 'NIKON CORPORATION': 'Nikon', SONY: 'Sony' };
      const brand = (c) => { const make = c.key.split('|')[0]; return BRAND[make] || make; };
      return {
        cameras: cams.map((c) => ({ key: c.key, label: c.label, folder: c.key === 'unknown' ? null : brand(c) })),
        sources: [...sources.values()].sort((a, b) => (`${a.camera}${a.date}${a.kind}` < `${b.camera}${b.date}${b.kind}` ? -1 : 1)),
      };
    }
    /** 分组视图（GroupingViewDto）。 */
    function groupingView(card, policy, scope) {
      const g = card.grp;
      const stat = new Map();
      let ignored = 0;
      let outFiles = 0;
      let outBytes = 0;
      for (const s of cardShots(card).values()) {
        const files = [];
        for (const f of s.files) {
          const where = fileScope(card, f, policy, scope);
          if (where === 'ignored') ignored++;
          else if (where !== 'in') { outFiles++; outBytes += f.size; }
          else files.push(f);
        }
        stat.set(s.id, { s, files, time: shotTime(card, s) });
      }
      const live = (sid) => stat.get(sid).files.length > 0;
      const byTime = (a, b) => (a.time ?? Infinity) - (b.time ?? Infinity) || a.s.id - b.s.id;
      const lists = [...g.groups.values()].map((grp) => ({
        grp,
        members: [...g.slots].filter(([sid, v]) => v.slot === 'group' && v.group === grp.id && live(sid)).map(([sid]) => stat.get(sid)).sort(byTime),
      })).filter((x) => x.members.length);
      lists.sort((a, b) => byTime(a.members[0], b.members[0]) || a.grp.id - b.grp.id);
      const ends = [];
      const groups = lists.map(({ grp, members }, i) => {
        const timed = members.filter((m) => m.time != null);
        const start = timed.length ? timed[0].time : null;
        const end = timed.length ? timed[timed.length - 1].time : null;
        ends.push([start, end]);
        const date = grp.date || (start != null ? dayOf(start) : null);
        const files = members.flatMap((m) => m.files);
        let folderName = null;
        let path = null;
        let exists = false;
        if (cleanName(grp.name) && date && currentRoot()) {
          const p = preview(grp.name, date);
          if (p.ok) ({ folder_name: folderName, path, exists } = p);
        }
        const gaps = [];
        for (let k = 1; k < timed.length; k++) {
          const minutes = Math.round((timed[k].time - timed[k - 1].time) / 60000);
          if (minutes >= 180) {
            gaps.push({ shot_id: timed[k].s.id, minutes, before: timed.slice(Math.max(0, k - 2), k).map((m) => shotThumb(card, m)),
              after: timed.slice(k, k + 2).map((m) => shotThumb(card, m)) });
          }
        }
        let near = null;
        if (i > 0 && start != null && ends[i - 1][1] != null) {
          const minutes = Math.round((start - ends[i - 1][1]) / 60000);
          if (minutes >= 0 && minutes < 180) near = minutes;
        }
        return {
          id: grp.id, name: grp.name, date, date_is_default: !grp.date, skip: grp.skip,
          start: start != null ? fmtTime(start) : null, end: end != null ? fmtTime(end) : null,
          cameras: [...new Set(files.map((f) => CAMERAS[f.cam].label))],
          shots: members.length, files: files.length, bytes: sum(files),
          folder_name: folderName, path, exists, problem: null, near_previous_minutes: near,
          first_thumbs: members.slice(0, 3).map((m) => shotThumb(card, m)),
          last_thumbs: members.slice(Math.max(3, members.length - 3)).map((m) => shotThumb(card, m)),
          gaps,
        };
      });
      const problems = [];
      const unassigned = [...g.slots].filter(([sid, v]) => v.slot === 'unassigned' && live(sid));
      const unassignedFiles = sum(unassigned, ([sid]) => stat.get(sid).files.length);
      if (unassignedFiles) problems.push({ group_id: null, code: 'grouping.problem.unassigned', message: B('grouping.problem.unassigned', { count: unassignedFiles }) });
      const folders = new Map();
      groups.forEach((gd, i) => {
        if (gd.skip) return;
        const number = i + 1;
        let p = null;
        if (!gd.name.trim()) p = ['grouping.problem.name_empty', B('grouping.problem.name_empty', { number })];
        else if (!cleanName(gd.name) || cleanName(gd.name).length > 100) p = ['grouping.problem.name_invalid', B('grouping.problem.name_invalid', { number })];
        else if (!gd.date) p = ['grouping.problem.date_missing', B('grouping.problem.date_missing', { number })];
        else if (gd.path && folders.has(gd.path.toLowerCase())) p = ['grouping.problem.duplicate_folder', B('grouping.problem.duplicate_folder', { folder: gd.folder_name })];
        if (gd.path) folders.set(gd.path.toLowerCase(), gd.id);
        if (p) {
          gd.problem = p[1];
          problems.push({ group_id: gd.id, code: p[0], message: p[1] });
        }
      });
      if (!groups.some((x) => !x.skip)) problems.push({ group_id: null, code: 'grouping.problem.nothing_selected', message: B('grouping.problem.nothing_selected') });
      const inGroups = groups.filter((x) => !x.skip);
      const skipShots = [...g.slots].filter(([sid, v]) => v.slot === 'skip' && live(sid)).map(([sid]) => stat.get(sid));
      const totals = {
        card_files: card.files.length, card_bytes: cardFilesBytes(card),
        copy_files: sum(inGroups, (x) => x.files), copy_bytes: sum(inGroups, (x) => x.bytes),
        skipped_files: sum(groups.filter((x) => x.skip), (x) => x.files) + sum(skipShots, (st) => st.files.length),
        ignored_files: ignored, unassigned_files: unassignedFiles, out_of_scope_files: outFiles, out_of_scope_bytes: outBytes,
      };
      const days = new Map();
      for (const st of stat.values()) if (st.time != null && st.files.length) days.set(dayOf(st.time), (days.get(dayOf(st.time)) || 0) + st.files.length);
      const mainDay = [...days].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1))[0];
      const cams = new Map();
      for (const f of card.files) {
        const cam = CAMERAS[f.cam];
        if (!cams.has(cam.key)) cams.set(cam.key, { cam, files: [] });
        cams.get(cam.key).files.push(f);
      }
      const cameras = [...cams.values()].map(({ cam, files }) => {
        const times = files.map((f) => shownTime(f.clock, f.offset, cam.key, card)).filter((x) => x != null).sort((a, b) => a - b);
        return { key: cam.key, label: cam.label, files: files.length, first: times.length ? fmtTime(times[0]) : null,
          last: times.length ? fmtTime(times[times.length - 1]) : null,
          with_offset: files.filter((f) => f.clock != null && f.offset != null).length,
          without_offset: files.filter((f) => f.clock != null && f.offset == null).length,
          without_time: files.filter((f) => f.clock == null).length,
          offset_minutes: (cam.key !== 'unknown' ? M.camOffsets[cam.key] : card.camOffsets[cam.key]) || 0,
          remembered: cam.key !== 'unknown' };
      });
      const ready = card.cls.status === 'ready';
      return {
        revision: g.revision, timezone: { setting: M.tz, offset: offText(displayOffset()) }, cameras, groups,
        unknown_time: [...stat.values()].filter((st) => st.time == null && st.files.length).map((st) => shotDto(st, g.slots.get(st.s.id))),
        skipped_shots: skipShots.filter((st) => st.time != null).map((st) => shotDto(st, g.slots.get(st.s.id))),
        structure: structureView(card, stat, (sid) => { const v = g.slots.get(sid); return v.slot === 'group' && !g.groups.get(v.group).skip; }),
        totals, problems, days: dayList(card, policy), main_day: mainDay ? mainDay[0] : null, day_count: days.size,
        class_revision: newOnly(scope) && ready ? card.cls.revision : null, scope_pending: newOnly(scope) && !ready,
      };
    }
    function groupingDto(card, policy, scope) {
      const an = card.an;
      const base = { card_key: card.key, status: an.status, error: an.error, done: an.done, total: an.total, view: null };
      if (an.status === 'ready' && card.grp) base.view = groupingView(card, policy, scope);
      return base;
    }
    function groupOp(card, op) {
      const g = card.grp;
      const groupOf = (id) => {
        const x = g.groups.get(Number(id));
        if (!x) throw B('grouping.error.no_group');
        return x;
      };
      const membersOf = (id) => [...g.slots].filter(([, v]) => v.slot === 'group' && v.group === id).map(([sid]) => sid)
        .sort((a, b) => (shotTime(card, cardShots(card).get(a)) ?? Infinity) - (shotTime(card, cardShots(card).get(b)) ?? Infinity) || a - b);
      const newGroup = () => {
        const id = ++M.groupId;
        g.groups.set(id, { id, name: '', date: null, skip: false });
        return id;
      };
      switch (op.op) {
        case 'merge': {
          const ids = [...new Set((op.groups || []).map(Number))].filter((id) => g.groups.has(id));
          if (ids.length < 2) throw B('grouping.error.merge_needs_two');
          const firstTime = (id) => shotTime(card, cardShots(card).get(membersOf(id)[0])) ?? Infinity;
          ids.sort((a, b) => firstTime(a) - firstTime(b) || a - b);
          const target = g.groups.get(ids[0]);
          target.name = target.name || ids.map((id) => g.groups.get(id).name).find(Boolean) || '';
          for (const [sid, v] of g.slots) if (v.slot === 'group' && ids.includes(v.group)) g.slots.set(sid, { slot: 'group', group: target.id });
          break;
        }
        case 'split': {
          const grp = groupOf(op.group);
          const members = membersOf(grp.id);
          const at = members.indexOf(Number(op.shot));
          if (at < 0) throw B('grouping.error.shot_not_in_group');
          if (at === 0) throw B('grouping.error.split_at_start');
          const id = newGroup();
          for (const sid of members.slice(at)) g.slots.set(sid, { slot: 'group', group: id });
          break;
        }
        case 'rename':
          groupOf(op.group).name = String(op.name ?? '');
          break;
        case 'set_date':
          if (op.date != null && op.date !== '' && !/^\d{4}-\d{2}-\d{2}$/.test(op.date)) throw B('naming.bad_date', { date: op.date });
          groupOf(op.group).date = op.date || null;
          break;
        case 'set_skip':
          groupOf(op.group).skip = !!op.skip;
          break;
        case 'move': {
          const shots = (op.shots || []).map(Number);
          if (!shots.length) throw B('grouping.error.no_selection');
          for (const sid of shots) if (!g.slots.has(sid)) throw B('grouping.error.no_shot');
          let slot;
          if (op.to === 'group') slot = { slot: 'group', group: groupOf(op.group).id };
          else if (op.to === 'new_group') slot = { slot: 'group', group: newGroup() };
          else if (op.to === 'skip') slot = { slot: 'skip', group: null };
          else if (op.to === 'unassigned') {
            if (shots.some((sid) => shotTime(card, cardShots(card).get(sid)) != null)) throw B('grouping.error.timed_unassign');
            slot = { slot: 'unassigned', group: null };
          } else throw B('grouping.error.no_selection');
          for (const sid of shots) g.slots.set(sid, { ...slot });
          break;
        }
        case 'reset':
          card.grp = suggest(card, null);
          return;
        default:
          throw B('mark.error.bad_request');
      }
      for (const id of [...g.groups.keys()]) {
        if (![...g.slots.values()].some((v) => v.slot === 'group' && v.group === id)) g.groups.delete(id);
      }
      g.revision = ++M.groupRev;
    }

    // ---------- 目标路径 ----------
    function preview(project, date) {
      const no = (error) => ({ ok: false, path: null, folder_name: null, exists: false, error });
      const refused = storageRefusal();
      if (refused) return no(refused);
      const name = cleanName(project);
      if (!name) return no(String(project || '').trim() ? B('naming.empty_after_filter', { name: project }) : B('app.text.project_required'));
      if (name.length > 100) return no(B('naming.too_long', { max: 100 }));
      const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date || '');
      if (!m || Number.isNaN(Date.parse(`${date}T00:00:00Z`))) return no(B('naming.bad_date', { date: date || '' }));
      const folderName = `${Number(m[1])}.${Number(m[2])}.${Number(m[3])} - ${name}`;
      const path = joinPath(currentRoot().path, folderName);
      return { ok: true, path, folder_name: folderName, exists: M.folders.has(path.toLowerCase()) || !!dirAt(path), error: null };
    }

    // ---------- 扫描预览 ----------
    const EXCLUDE_SYSTEM = 'exclude.system.os_item';
    function scanDto(card) {
      const file = (source, size, code) => ({ source, size, reason_code: code || null, reason: code ? B(code) : null });
      const group = (files) => ({ count: files.length, bytes: sum(files), files });
      const media = card.files.filter((f) => !f.unknown).map((f) => file(f.rel, f.size));
      const unknown = card.files.filter((f) => f.unknown).map((f) => file(f.rel, f.size));
      return {
        card_key: card.key, card_session_id: card.card_session_id,
        media: group(media),
        management: group(card.management.map((x) => file(x.rel, x.size, x.code))),
        system: group([file('System Volume Information/', 0, EXCLUDE_SYSTEM)]),
        unknown: group(unknown),
      };
    }
    const excludedItem = (source, category, code, size, text) => ({ source, category, reason_code: code, reason: text || B(code), size });
    function baseExcluded(card) {
      return [
        ...card.management.map((x) => excludedItem(x.rel, 'management', x.code, x.size)),
        excludedItem('System Volume Information/', 'system', EXCLUDE_SYSTEM, 0),
      ];
    }
    const SCOPE_CODE = { backed_up: 'exclude.scope.backed_up', suspect_unverified: 'exclude.scope.suspect_unverified',
      suspect_differs: 'exclude.scope.suspect_differs', culled: 'exclude.scope.culled', copied_before: 'exclude.scope.copied_before' };

    // ---------- 拷贝 ----------
    function planCopy(card, req) {
      const scope = newOnly(req.scope) ? req.scope : null;
      if (scope) {
        if (card.cls.status !== 'ready') throw B('copy.scope.not_ready');
        if (scope.revision !== card.cls.revision) throw B('copy.scope.stale');
      }
      const policy = req.unknownPolicy === 'skip' ? 'skip' : 'copy';
      const dates = req.scope && req.scope.dates;
      if (dates) {
        if (!dates.length) throw B('copy.scope.no_dates');
        if (card.an.status !== 'ready') throw B('copy.scope.dates_not_ready');
        if (dates.some((d) => !dayList(card, policy).some((x) => x.date === d))) throw B('copy.scope.dates_stale');
      }
      const excluded = baseExcluded(card);
      const wanted = [];
      for (const f of card.files) {
        f.skipKind = null;
        const where = fileScope(card, f, policy, scope || (dates ? { mode: 'all', dates } : null));
        if (where === 'ignored') {
          excluded.push(excludedItem(f.rel, 'unknown_skipped', 'exclude.user_skipped', f.size));
          f.skipKind = 'unknown_skipped';
        } else if (where === 'date') {
          excluded.push(excludedItem(f.rel, 'out_of_scope', 'exclude.scope.date', f.size));
        } else if (where === 'out') {
          excluded.push(excludedItem(f.rel, 'out_of_scope', SCOPE_CODE[f.cls], f.size));
        } else wanted.push(f);
      }
      if (!wanted.length && dates) throw B('copy.no_files_on_days');
      let targets;
      if (req.grouped) {
        if (card.an.status !== 'ready' || !card.grp) throw B('analyze.not_ready');
        if (req.grouped.revision !== card.grp.revision) throw B('grouping.start.stale');
        const view = groupingView(card, policy, req.scope);
        if (view.problems.length) throw view.problems[0].message;
        const waiting = view.groups.filter((x) => !x.skip && x.exists && !(req.grouped.append || []).includes(x.id));
        if (waiting.length) throw B('grouping.start.target_exists', { folders: waiting.map((x) => x.folder_name).join(', ') });
        const wantedSet = new Set(wanted);
        targets = [];
        for (const gd of view.groups) {
          const files = [...card.grp.slots].filter(([, v]) => v.slot === 'group' && v.group === gd.id)
            .flatMap(([sid]) => cardShots(card).get(sid).files).filter((f) => wantedSet.has(f));
          if (gd.skip) {
            for (const f of files) {
              f.skipKind = 'group_skipped';
              excluded.push(excludedItem(f.rel, 'group_skipped', 'exclude.group_skipped', f.size));
            }
          } else if (files.length) targets.push({ path: gd.path, files, append: gd.exists });
        }
        for (const [sid, v] of card.grp.slots) {
          if (v.slot !== 'skip') continue;
          for (const f of cardShots(card).get(sid).files.filter((x) => wantedSet.has(x))) {
            f.skipKind = 'group_skipped';
            excluded.push(excludedItem(f.rel, 'group_skipped', 'exclude.group_skipped', f.size));
          }
        }
      } else {
        const p = preview(req.project, req.date);
        if (!p.ok) throw p.error;
        if (p.exists && !req.append) throw B('error.target_exists', { path: p.path });
        targets = [{ path: p.path, files: wanted, append: p.exists }];
      }
      if (!targets.some((t) => t.files.length)) throw dates ? B('copy.no_files_on_days') : scope ? B('copy.no_new_files') : B('plan.nothing_to_copy');
      targets = targets.filter((t) => t.files.length);
      const st = req.structure || { mode: M.layout };
      if (st.mode === 'custom' && card.an.status !== 'ready') throw B('structure.error.not_ready');
      const used = new Set();
      for (const t of targets) for (const f of t.files) f.dest = destOf(card, st, cardShots(card).get(f.shot), f);
      // 重名时整套换同一个后缀；同一个文件夹里不同拍摄不共用主文件名。
      targets.forEach((t, ti) => {
        const mine = new Set(t.files);
        for (const s of cardShots(card).values()) {
          const files = s.files.filter((f) => mine.has(f));
          const stem = (f, n) => `${ti}|${n ? f.dest.replace(/(\.[^.]*)$/, `_${n}$1`) : f.dest}`.replace(/\.[^.]*$/, '').toLowerCase();
          let n = 0;
          while (files.some((f) => used.has(stem(f, n)))) n++;
          for (const f of files) {
            used.add(stem(f, n));
            if (n) f.dest = f.dest.replace(/(\.[^.]*)$/, `_${n}$1`);
          }
        }
      });
      return { targets, excluded, folders: st.mode === 'custom' ? st.folders : [], mode: st.mode };
    }
    /** 一个文件相对项目文件夹的位置（没加重名后缀）。 */
    function destOf(card, st, shot, f) {
      const name = baseName(f.rel);
      if (st.mode === 'preserve_structure') return f.rel.replace(/^DCIM\//i, '');
      if (st.mode === 'flat') return name;
      const at = { camera: shotCamera(shot).key, date: shotDay(card, shot), kind: typeOf(f, shot) };
      const route = st.routes.find((r) => ['camera', 'date', 'kind'].every((k) => r[k] == null || r[k] === at[k]));
      if (!route) throw B('structure.error.unrouted', { file: f.rel });
      return route.folder ? `${route.folder}/${name}` : name;
    }
    const destRel = (f) => f.dest || baseName(f.rel);
    /** 拷进项目文件夹的文件出现在选片的文件系统里。 */
    function addLocalCopy(f, target, verified) {
      const found = dirAt(target);
      const fs = found ? found.fs : fsFor(currentRoot().path);
      const base = found ? found.rel : target.slice(fs.root.length).replace(/^\\+/, '').replace(/\\/g, '/');
      const rel = destRel(f);
      const dir = rel.includes('/') ? `${base}/${rel.slice(0, rel.lastIndexOf('/'))}` : base;
      const full = joinPath(target, rel.replace(/\//g, '\\'));
      let local = fileAt(full);
      if (!local) {
        local = addFile(fs, dir, { name: baseName(f.rel), size: f.size, taken: f.clock, offset: f.offset, cam: f.cam, link: f.key,
          problem: f.kind === 'other' ? null : null, thumb_cached: false });
      }
      if (verified) M.local.set(f.key, { path: full, how: 'record', marked: false });
      return local;
    }
    function runCopy(card, plan) {
      const outcome = opts.copy;
      opts.copy = 'ok';
      refreshPanel();
      const sessionId = `20261201-${pad(++M.sessionsNo, 4)}-mock`;
      const job = M.job = { kind: 'copy', card, cancelled: false, paused: false, written: 0, failed: 0, targets: plan.targets.map((t) => t.path.toLowerCase()) };
      const items = plan.targets.flatMap((t, ti) => t.files.map((f) => ({ f, t, ti, rel: destRel(f) })));
      for (const x of items) x.dest = joinPath(x.t.path, x.rel.replace(/\//g, '\\'));
      const total = items.length;
      const bytesTotal = sum(items, (x) => x.f.size);
      for (const x of items) {
        if (outcome === 'already' || (x.f.journal === x.t.path && x.f.copyOk)) x.how = 'already';
        else if (x.f.journal === x.t.path) x.how = 'resumed';
        else if (fileAt(x.dest)) x.how = 'identical';
        else x.how = 'copy';
      }
      for (const t of plan.targets) {
        M.folders.add(t.path.toLowerCase());
        const found = dirAt(t.path);
        if (!found && connected(currentRoot())) {
          const fs = fsFor(currentRoot().path);
          const base = t.path.slice(fs.root.length).replace(/^\\+/, '').replace(/\\/g, '/');
          ensureDir(fs, base);
          for (const folder of plan.folders) ensureDir(fs, `${base}/${folder}`);
          emit('cull-tree-changed', { paths: [''] });
        }
        log('INFO', B(t.append ? 'target.log.append' : 'target.log.created', { path: t.path }));
      }
      log('INFO', B('import.run.start', { card: cardName(card), targets: plan.targets.map((t) => t.path).join(', '),
        layout: B(LAYOUT_NAME[plan.mode]), hash: HASH_NAME[M.hash] }));
      job.dto = { card_key: card.key, card_root: card.root, card_label: card.label || '',
        targets: plan.targets.map((t) => ({ path: t.path, files: t.files.length, bytes: sum(t.files) })),
        files: total, bytes: bytesTotal, paused: false, cancelling: false, failed_files: 0, phase: null, progress: null };
      /** 界面重新加载时要能从概况恢复，所以事件都记一份。 */
      const send = (e) => {
        if (e.kind === 'phase') job.dto.phase = e.phase;
        if (e.kind === 'progress') job.dto.progress = e;
        if (e.kind === 'file_failed') job.dto.failed_files++;
        if (e.kind === 'paused') job.dto.paused = e.paused;
        emit('import-event', e);
      };
      emit('import-event', { kind: 'started', job: job.dto });
      send({ kind: 'phase', phase: 'scanning' });
      const failures = [];
      const finish = (f) => {
        M.job = null;
        emit('import-finished', { discard: null, ...f });
        refreshOpenFolder();
        classifyCard(card);
      };
      const report = () => {
        const failed = new Set(failures.map((x) => x.item));
        const per = plan.targets.map((t, ti) => {
          const mine = items.filter((x) => x.ti === ti);
          const bad = mine.filter((x) => failed.has(x)).length;
          return { path: t.path, files: mine.length, bytes: sum(mine, (x) => x.f.size), verified_files: mine.length - bad, failed: bad,
            file_list: mine.map((x) => x.rel).sort() };
        });
        const count = (how) => items.filter((x) => x.how === how).length;
        return {
          session_id: sessionId, project_dir: plan.targets[0].path, targets: per, excluded: plan.excluded,
          manifest_path: `C:\\Users\\you\\AppData\\Local\\Magpie\\data\\manifests\\2026\\${sessionId}.json`,
          all_verified: failures.length === 0, source_files: total, source_bytes: bytesTotal,
          verified_files: total - failures.length, verified_bytes: bytesTotal - sum(failures, (x) => x.item.f.size),
          copied: count('copy'), skipped_identical: count('identical'), resumed: count('resumed'), already_verified: count('already'),
          failures: failures.map((x) => ({ target: x.item.ti, source: x.item.f.rel, dest: x.dest, reason: x.reason })),
          card_session_id: card.card_session_id,
        };
      };
      const abort = (error, code) => {
        card.lastJob = 'incomplete';
        M.lastCopy = { card };
        log('ERROR', B('app.text.copy_aborted', { error }));
        finish({ completed: false, cancelled: false, error, error_code: code, report: null });
      };
      const work = items.filter((x) => x.how === 'copy' || x.how === 'resumed');
      if (!work.length && !items.some((x) => x.how === 'identical')) {
        later(5, () => {
          send({ kind: 'phase', phase: 'finishing' });
          for (const x of items) { x.f.journal = x.t.path; x.f.copyOk = true; }
          card.lastJob = 'ok';
          M.lastCopy = { card };
          log('INFO', B('import.run.verify_ok', { count: total, size: human(bytesTotal) }));
          M.sessions.unshift({ session_id: sessionId, started_at: new Date().toISOString(), status: 'verified', targets: plan.targets.map((t) => t.path),
            files: total, bytes: bytesTotal, card_root: card.root, card_label: card.label, card_serial: card.serial });
          finish({ completed: true, cancelled: false, error: null, error_code: null, report: report() });
        });
        return;
      }
      const workBytes = sum(work, (x) => x.f.size);
      const copyMs = pace(Math.min(9000, 1800 + work.length * 9));
      const rate = Math.max(1, workBytes / (copyMs / 1000));
      if (items.some((x) => x.how === 'resumed')) log('INFO', B('import.run.resumed', { count: items.filter((x) => x.how === 'resumed').length }));
      job.preview = () => {
        const mine = work.slice(0, job.written);
        return { files: mine.length, bytes: sum(mine, (x) => x.f.size), earlier_files: mine.filter((x) => x.how === 'resumed').length };
      };
      /** 取消：删掉这次写进电脑的文件（模拟里这些文件还没登记进文件系统，留下的才登记）。 */
      function discard() {
        const mine = work.slice(0, job.written);
        const kept = opts.cancel === 'kept' ? mine.slice(0, 3) : [];
        const codes = ['discard.kept.changed', 'discard.kept.delete_failed', 'discard.kept.original_differs'];
        opts.cancel = 'ok';
        refreshPanel();
        card.lastJob = 'incomplete';
        M.lastCopy = { card };
        log('WARN', B('import.run.cancel_discard'));
        send({ kind: 'phase', phase: 'discarding' });
        const ticks = 8;
        const bytesAll = sum(mine, (x) => x.f.size);
        let i = 0;
        (function tick() {
          i++;
          const n = Math.floor((mine.length * i) / ticks);
          const x = mine[Math.min(n, mine.length - 1)];
          send({ kind: 'progress', phase: 'discarding', files_done: n, files_total: mine.length, bytes_done: Math.round((bytesAll * i) / ticks),
            bytes_total: bytesAll, current_file: x ? x.f.rel : '', current_dest: x ? x.dest : null, bytes_per_sec: 0, eta_secs: null, elapsed_secs: 0 });
          if (i < ticks) { later(pace(120), tick); return; }
          for (const k of kept) addLocalCopy(k.f, k.t.path, false);
          for (const t of plan.targets) {
            if (t.append || kept.some((k) => k.t === t)) continue;
            M.folders.delete(t.path.toLowerCase());
            const found = dirAt(t.path);
            if (!found) continue;
            for (const d of [...found.fs.dirs.keys()]) if (d === found.rel || d.startsWith(`${found.rel}/`)) found.fs.dirs.delete(d);
            found.fs.dirs.get(parentOf(found.rel))?.subdirs.delete(relName(found.rel));
          }
          emit('cull-tree-changed', { paths: [''] });
          for (const x2 of items) if (x2.f.journal === x2.t.path) { x2.f.journal = null; x2.f.copyOk = false; }
          const gone = mine.filter((m) => !kept.includes(m));
          log('INFO', B('discard.log.done', { deleted: gone.length, size: human(sum(gone, (m) => m.f.size)), folders: plan.targets.length, kept: kept.length, gone: 0 }));
          finish({ completed: false, cancelled: true, error: null, error_code: null, report: null,
            discard: { deleted_files: gone.length, deleted_bytes: sum(gone, (m) => m.f.size), already_gone: 0, removed_folders: kept.length ? 0 : plan.targets.length,
              kept: kept.map((k, n2) => ({ path: k.dest, source: k.f.rel, size: k.f.size, code: codes[n2], reason: B(codes[n2]) })) } });
        })();
      }
      /** 暂停着就等到继续或取消；返回 true 表示这一步先不做。 */
      let wasHeld = false;
      function held(again) {
        if (job.cancelled) {
          if (wasHeld) send({ kind: 'paused', paused: false });
          discard();
          return true;
        }
        if (job.paused && M.cards.includes(card)) {
          if (!wasHeld) {
            log('INFO', B('import.run.paused'));
            send({ kind: 'paused', paused: true });
          }
          wasHeld = true;
          later(60, again);
          return true;
        }
        if (wasHeld) {
          log('INFO', B('import.run.continued'));
          send({ kind: 'paused', paused: false });
        }
        wasHeld = false;
        return false;
      }
      let elapsed = 0;
      function loop(phase, list, ms, onEnd) {
        const ticks = Math.max(2, Math.round(ms / 100));
        const listBytes = sum(list, (x) => x.f.size);
        let i = 0;
        (function tick() {
          if (held(tick)) return;
          i++;
          elapsed += 0.1;
          const frac = Math.min(1, i / ticks);
          const done = Math.floor(list.length * frac);
          if (phase === 'copying') job.written = done;
          const pulled = !M.cards.includes(card);
          if (phase === 'copying' && (pulled || (outcome === 'card_removed' && frac >= 0.42) || (outcome === 'dest_full' && frac >= 0.6))) {
            for (const x of list.slice(0, done)) { x.f.journal = x.t.path; x.f.copyOk = false; addLocalCopy(x.f, x.t.path, false); }
            if (outcome === 'dest_full' && !pulled) {
              abort(B('error.destination_full', { path: plan.targets[0].path }), 'import.destination_full');
              return;
            }
            if (!pulled) removeCard(card.key);
            log('ERROR', B('import.run.card_removed', { root: card.root, error: B('diag.not_ready') }));
            abort(B('error.card_removed', { path: card.root }), 'import.card_removed');
            return;
          }
          const doneBytes = Math.round(listBytes * frac);
          const speed = (phase === 'copying' ? rate : rate * 2.4) * (0.92 + Math.random() * 0.16);
          const already = items.length - list.length;
          const now = frac < 1 ? list[Math.min(done, list.length - 1)] : null;
          send({
            kind: 'progress', phase, files_done: (phase === 'copying' ? already : 0) + done, files_total: phase === 'copying' ? total : list.length,
            bytes_done: doneBytes, bytes_total: listBytes, current_file: now ? now.f.rel : '', current_dest: now ? now.dest : null, elapsed_secs: elapsed,
            bytes_per_sec: speed, eta_secs: (listBytes - doneBytes) / speed,
          });
          if (frac >= 1) onEnd();
          else later(100, tick);
        })();
      }
      later(pace(400), function begin() {
        if (held(begin)) return;
        send({ kind: 'phase', phase: 'copying' });
        loop('copying', work, copyMs, () => {
          log('INFO', B('import.run.copy_done', { copied: work.length, identical: items.filter((x) => x.how === 'identical').length,
            resumed: items.filter((x) => x.how === 'resumed').length, failed: 0 }));
          send({ kind: 'phase', phase: 'verifying' });
          const toVerify = items.filter((x) => x.how !== 'already');
          log('INFO', B('import.run.verify_start', { size: human(sum(toVerify, (x) => x.f.size)) }));
          loop('verifying', toVerify, M.verifyMs || copyMs * 0.6, () => {
            if (outcome === 'verify_fail') {
              const a = toVerify[Math.floor(toVerify.length * 0.37)];
              const b = toVerify[Math.floor(toVerify.length * 0.81)];
              failures.push({ item: a, dest: a.rel, reason: B('import.run.verify_hash_mismatch') });
              if (b && b !== a) failures.push({ item: b, dest: null, reason: B('import.stage.read_source') + ': ' + B('diag.not_ready') });
              for (const x of failures) {
                log('ERROR', B('import.run.file_failed', { file: x.item.f.rel, reason: x.reason }));
                send({ kind: 'file_failed', source: x.item.f.rel, reason: x.reason });
              }
            }
            job.committed = true;
            send({ kind: 'phase', phase: 'finishing' });
            later(pace(300), () => {
              const failed = new Set(failures.map((x) => x.item));
              for (const x of items) {
                x.f.journal = x.t.path;
                if (failed.has(x)) {
                  x.f.copyOk = false;
                  x.f.copyFailed = true;
                  continue;
                }
                x.f.copyOk = true;
                x.f.copyFailed = false;
                x.f.verifyFail = null;
                if (x.how !== 'already') x.f.confirmed = 'copied';
                addLocalCopy(x.f, x.t.path, true);
              }
              card.lastJob = failures.length ? 'failed' : 'ok';
              M.lastCopy = { card };
              M.sessions.unshift({ session_id: sessionId, started_at: new Date().toISOString(), status: failures.length ? 'verify_failed' : 'verified',
                targets: plan.targets.map((t) => t.path), files: total, bytes: bytesTotal, card_root: card.root, card_label: card.label, card_serial: card.serial });
              if (failures.length) log('WARN', B('import.run.verify_failed', { failed: failures.length, total }));
              else log('INFO', B('import.run.verify_ok', { count: total, size: human(bytesTotal) }));
              log('INFO', B('import.manifest_saved', { path: report().manifest_path }));
              finish({ completed: true, cancelled: false, error: null, error_code: null, report: report() });
            });
          });
        });
      });
    }

    // ---------- 完整核实 ----------
    function verifyCandidates(card, retry) {
      return card.files.filter((f) => !f.confirmed && localOf(f) && (retry || !f.verifyTried));
    }
    function emptyVerify(card) {
      return { card_key: card.key, status: 'none', error: null, files_done: 0, files_total: 0, bytes_done: 0, bytes_total: 0,
        current_file: '', confirmed: 0, failed: [], card_bytes_read: 0, local_bytes_read: 0 };
    }
    function runVerify(card, list) {
      const outcome = opts.verify;
      const v = card.verify = { ...emptyVerify(card), status: 'running', files_total: list.length, bytes_total: 2 * sum(list) };
      log('INFO', B('verify.log.start', { count: list.length, size: human(sum(list)) }));
      if (!list.length) {
        v.status = 'done';
        later(30, () => emit('verify-finished', v));
        return;
      }
      const job = M.job = { kind: 'verify', card, cancelled: false,
        targets: [...new Set(list.map((f) => localOf(f).path.slice(0, localOf(f).path.lastIndexOf('\\')).toLowerCase()))] };
      const perTick = Math.max(1, Math.ceil(list.length / Math.max(4, pace(3200) / 100)));
      let i = 0;
      const end = (status, error) => {
        M.job = null;
        v.status = status;
        v.error = error || null;
        v.current_file = '';
        if (status === 'cancelled') log('INFO', B('verify.log.cancelled'));
        else if (status === 'done') log('INFO', B('verify.log.done', { ok: v.confirmed, failed: v.failed.length, card: human(v.card_bytes_read), local: human(v.local_bytes_read) }));
        emit('verify-finished', v);
        if (M.cards.includes(card)) classifyCard(card);
        refreshOpenFolder();
      };
      (function tick() {
        if (job.cancelled) { end('cancelled'); return; }
        if (!M.cards.includes(card)) {
          for (const f of list) if (f.confirmed === 'verified') f.confirmed = null;
          end('failed', B('verify.session_ended'));
          return;
        }
        if (outcome === 'card_removed' && i >= list.length / 2) {
          removeCard(card.key);
          later(100, tick);
          return;
        }
        for (let k = 0; k < perTick && i < list.length; k++, i++) {
          const f = list[i];
          const loc = localOf(f);
          f.verifyTried = true;
          let code = null;
          if (!loc) code = 'verify.failed.no_candidate';
          else if (loc.how === 'differs') code = 'verify.failed.content_differs';
          else if (outcome === 'unreadable' && i % 9 === 4) code = 'verify.failed.local_unreadable';
          if (code) {
            f.verifyFail = code;
            log('WARN', B('verify.log.failed', { file: f.rel, reason: B(code) }));
            v.failed.push({ source: f.rel, reason_code: code, reason: B(code), detail: loc ? loc.path : null });
          } else {
            f.verifyFail = null;
            f.confirmed = 'verified';
            loc.how = 'record';
            v.confirmed++;
          }
          v.files_done++;
          v.card_bytes_read += f.size;
          v.local_bytes_read += code === 'verify.failed.local_unreadable' ? 0 : f.size;
          v.bytes_done = v.card_bytes_read + v.local_bytes_read;
          v.current_file = f.rel;
        }
        emit('verify-progress', v);
        if (i >= list.length) end('done');
        else later(100, tick);
      })();
    }

    // ---------- 清卡 ----------
    // 拒绝代码 → 后端的文字（和 crates/core/src/clear.rs 里 refuse(...) 用的词条一致）。
    const CLEAR_TEXT = {
      'clear.refused.nothing_copied': 'clear.refused.nothing_confirmed',
      'clear.refused.not_verified': 'clear.guard.not_verified',
      'clear.refused.copy_incomplete': 'clear.refused.copy_incomplete',
      'clear.refused.changed_since_preview': 'clear.refused.changed_since_preview',
      'clear.refused.session_ended': 'clear.refused.session_ended',
      'clear.refused.card_removed': 'clear.guard.card_removed',
      'clear.refused.different_card': 'clear.guard.different_card',
      'clear.refused.system_disk': 'clear.guard.system_disk',
      'clear.refused.pagefile': 'clear.guard.pagefile',
      'clear.refused.drive_kind': 'clear.guard.drive_kind',
      'clear.refused.dest_on_card': 'clear.guard.dest_on_card',
      'clear.refused.local_disk_unregistered': 'clear.guard.local_disk_unregistered',
      'clear.refused.weak_local_disk': 'clear.refused.weak_local_disk',
      'clear.refused.virtual_format': 'clear.guard.virtual_format',
      'clear.refused.folder_missing': 'clear.guard.folder_missing',
      'clear.refused.folder_overlap': 'clear.guard.folder_overlap',
      'clear.refused.format_filesystem': 'clear.guard.format_filesystem',
      'clear.refused.fat32_too_large': 'clear.guard.fat32_too_large',
      'clear.refused.content_mismatch': 'clear.refused.content_mismatch',
      'clear.refused.sample_unreadable': 'clear.refused.sample_unreadable',
      'clear.refused.scan_failed': 'clear.refused.scan_failed',
      'clear.refused.volume_query': 'clear.guard.list_volumes',
      'clear.refused.wrong_plan': 'clear.guard.wrong_plan_delete',
      'clear.refused.ack_required': 'clear.refused.ack_required',
      'clear.refused.unbacked_ack_required': 'clear.refused.unbacked_ack_required',
    };
    /** 面板里可以强制的拒绝（其余几种由模拟的状态自然得出）。 */
    const FORCEABLE_CLEAR = Object.keys(CLEAR_TEXT).filter((c) => !['clear.refused.nothing_copied', 'clear.refused.not_verified',
      'clear.refused.copy_incomplete', 'clear.refused.session_ended', 'clear.refused.card_removed', 'clear.refused.virtual_format',
      'clear.refused.changed_since_preview', 'clear.refused.ack_required', 'clear.refused.unbacked_ack_required'].includes(c));
    const KEPT_TEXT = {
      added: 'clear.unconfirmed.added', changed: 'clear.unconfirmed.changed', missing: 'clear.unconfirmed.missing',
      local_gone: 'clear.unconfirmed.local_gone', copy_failed: 'clear.unconfirmed.copy_failed', new: 'clear.unconfirmed.new',
      suspect_unverified: 'clear.unconfirmed.suspect_unverified', suspect_differs: 'clear.unconfirmed.suspect_differs',
      not_verified: 'clear.unconfirmed.not_verified', verify_failed: 'clear.unconfirmed.verify_failed',
      group_skipped: 'clear.unconfirmed.group_skipped', unknown_skipped: 'clear.unconfirmed.unknown_skipped', culled: 'clear.unconfirmed.culled',
    };
    const KEPT_ORDER = Object.keys(KEPT_TEXT);
    function clearText(code, card, extra = {}) {
      return B(CLEAR_TEXT[code], {
        root: card ? card.root : '', label: 'NO_NAME', serial: '7E1F-0A2B', kind: card ? card.drive_kind : '', path: card ? card.root : '',
        fs: card ? card.fs_type : '', size: card ? human(card.total_bytes || 0) : '', file: card && card.files[0] ? card.files[0].rel : '',
        error: B('diag.read_error'), ...extra,
      });
    }
    function keptKind(f) {
      if (f.skipKind) return f.skipKind;
      if (f.confirmed && !localOf(f)) return M.culled.has(f.key) ? 'culled' : 'local_gone';
      if (f.copyFailed) return 'copy_failed';
      if (f.verifyFail) return 'verify_failed';
      if (f.cls === 'culled') return 'culled';
      if (f.cls === 'copied_before') return 'new';
      if (f.cls === 'suspect_unverified' || f.cls === 'suspect_differs') return f.cls;
      if (f.cls === 'backed_up' || localOf(f)) return 'not_verified';
      return 'new';
    }
    function clearState(card, includeCulled) {
      const clear = { copied: [], verified: [], culled: [] };
      const kept = [];
      for (const f of card.files) {
        if (f.confirmed && localOf(f)) clear[f.confirmed].push(f);
        else {
          const kind = keptKind(f);
          if (kind === 'culled' && includeCulled) clear.culled.push(f);
          else kept.push({ f, kind });
        }
      }
      if (opts.clearCheck === 'added') {
        for (let i = 1; i <= 3; i++) kept.push({ f: { rel: `${card.dir}IMG_${9000 + i}.CR3`, size: 28 * MB }, kind: 'added' });
      }
      kept.sort((a, b) => (a.f.rel < b.f.rel ? -1 : 1));
      return { clear, kept, all: [...clear.copied, ...clear.verified, ...clear.culled] };
    }
    const unconfirmedDto = ({ f, kind }) => ({ source: f.rel, kind, reason: B(KEPT_TEXT[kind]) });
    function clearPreview(cardKey, mode, includeCulled) {
      const base = { mode, allowed: false, reason: null, reason_summary: null, reason_code: null, unconfirmed_count: 0, unconfirmed: [],
        kind: null, root: null, label: null, serial: null, fs_type: null, capacity: null, file_count: 0, total_bytes: 0,
        extra_warning: null, identity_weak: false, card_key: cardKey ?? null, breakdown: null, verify: null };
      const refuse = (out, code, card, extra, message) => {
        const text = message || clearText(code, card, extra);
        return { ...out, allowed: false, reason: text, reason_summary: text, reason_code: code };
      };
      let card;
      if (cardKey == null) {
        if (!M.lastCopy) return refuse(base, 'clear.refused.nothing_copied', null);
        card = M.lastCopy.card;
        base.card_key = card.key;
        if (!M.cards.includes(card)) {
          return M.cards.some((c) => c.key === card.key)
            ? refuse(base, 'clear.refused.session_ended', card)
            : refuse(base, 'clear.refused.card_removed', card);
        }
      } else {
        card = cardByKey(cardKey);
        if (!card) return refuse(base, 'clear.refused.card_removed', { root: cardKey, files: [] });
      }
      Object.assign(base, { kind: card.kind, root: card.root, label: card.label, serial: card.serial, fs_type: card.fs_type,
        capacity: card.total_bytes, identity_weak: card.identity_weak });
      if (CLEAR_TEXT[opts.clearCheck] && FORCEABLE_CLEAR.includes(opts.clearCheck)) return refuse(base, opts.clearCheck, card);
      // 格式化不看拷贝结果：没拷成的算没有备份。
      if (mode === 'delete' && card.lastJob === 'failed') return refuse(base, 'clear.refused.not_verified', card);
      if (mode === 'delete' && card.lastJob === 'incomplete') return refuse(base, 'clear.refused.copy_incomplete', card);
      if (card.kind === 'virtual' && mode === 'format') return refuse(base, 'clear.refused.virtual_format', card);
      if (card.drive_kind === 'fixed' || opts.clearCheck === 'warn') {
        if (card.drive_kind === 'fixed' && card.identity_weak) return refuse(base, 'clear.refused.weak_local_disk', card);
        if (card.drive_kind === 'fixed' && !isKnown(card)) return refuse(base, 'clear.refused.local_disk_unregistered', card);
        base.extra_warning = B('clear.guard.local_disk_warning', { root: card.root, bus: 'USB' });
      }
      if (mode === 'format') includeCulled = false; // 格式化时它们算没有备份
      const st = clearState(card, includeCulled);
      const count = (list) => ({ files: list.length, bytes: sum(list) });
      const culledAll = card.files.filter((f) => keptKind(f) === 'culled' || (f.confirmed && !localOf(f) && M.culled.has(f.key)));
      const kinds = KEPT_ORDER.map((kind) => [kind, st.kept.filter((x) => x.kind === kind)]).filter(([, l]) => l.length);
      base.breakdown = {
        clear: count(st.all), copied: count(st.clear.copied), verified: count(st.clear.verified), culled: count(culledAll),
        culled_included: !!includeCulled, culled_note_code: 'clear.culled.no_local_copy', culled_note: B('clear.culled.no_local_copy'),
        kept: kinds.map(([kind, list]) => ({ kind, reason: B(KEPT_TEXT[kind]), files: list.length, bytes: sum(list, (x) => x.f.size) })),
        unbacked: mode === 'format' ? { files: st.kept.length, bytes: sum(st.kept, (x) => x.f.size) } : { files: 0, bytes: 0 },
        missing: 0, management: count(card.management),
      };
      const pending = verifyCandidates(card, false);
      base.verify = { ready: card.an.status === 'ready' && card.cls.status === 'ready', pending_files: pending.length, pending_bytes: sum(pending),
        retry_files: card.files.filter((f) => f.verifyTried && f.verifyFail).length };
      base.unconfirmed_count = st.kept.length;
      base.unconfirmed = st.kept.slice(0, 20).map(unconfirmedDto);
      if (mode === 'delete' && !st.all.length) return refuse(base, 'clear.refused.nothing_copied', card);
      if (mode === 'format') {
        if (card.fs_type === 'FAT32' && card.total_bytes > 32 * GB) return refuse(base, 'clear.refused.fat32_too_large', card);
        base.file_count = card.files.length + card.management.length;
        base.total_bytes = cardFilesBytes(card) + sum(card.management);
      } else {
        base.file_count = st.all.length;
        base.total_bytes = sum(st.all);
      }
      base.allowed = true;
      return base;
    }
    const clearError = (code, message, extra = {}) => ({ code, message, summary: message, unconfirmed_count: 0, unconfirmed: [], ...extra });
    function runClear(card, mode, p, includeCulled) {
      M.clearing = true;
      const result = opts.clearResult;
      opts.clearResult = 'ok';
      refreshPanel();
      const st = clearState(card, includeCulled);
      const targets = st.all;
      const kept = st.kept.map((x) => ({ source: x.f.rel, reason: B(KEPT_TEXT[x.kind]) }));
      log('INFO', B('clear.log.confirmed', { card: cardName(card), mode: B(mode === 'format' ? 'app.clear_mode.format' : 'app.clear_mode.delete'), count: p.file_count }));
      if (mode === 'delete') {
        log('INFO', B('clear.log.breakdown', { copied: st.clear.copied.length, verified: st.clear.verified.length, culled: st.clear.culled.length, kept: st.kept.length }));
      } else if (p.breakdown.unbacked.files) {
        log('WARN', B('clear.log.unbacked', { count: p.breakdown.unbacked.files, size: human(p.breakdown.unbacked.bytes) }));
      }
      const base = { mode, ok: true, error: null, error_summary: null, error_code: null, unconfirmed_count: 0, unconfirmed: [], kept: [],
        card_key: card.key, root: card.root, deleted: 0, deleted_bytes: 0, skipped: [], failed: [], new_serial: null,
        fingerprint_updated: false, can_eject: card.kind === 'volume' };
      const done = (patch) => {
        M.clearing = false;
        M.lastCopy = null;
        emit('clear-finished', { ...base, ...patch });
      };
      const weak = card.identity_weak && targets.length > 0;
      if (weak) log('INFO', B('clear.log.sampling', { count: Math.min(8, targets.length), size: human(Math.min(GB, sum(targets.slice(0, 8)))) }));
      later(weak ? pace(1600) : 30, () => {
        if (result === 'content_mismatch') {
          const msg = B('clear.refused.content_mismatch', { file: targets[0] ? targets[0].rel : '' });
          log('WARN', B('clear.log.refused', { reason: msg }));
          done({ ok: false, error: msg, error_summary: msg, error_code: 'clear.refused.content_mismatch', can_eject: false });
          return;
        }
        if (weak) log('INFO', B('clear.log.sampling_ok'));
        if (mode === 'format') {
          log('INFO', B('clear.run.format_start', { card: cardName(card), fs: card.fs_type, label: card.label }));
          later(pace(2600), () => {
            if (result === 'uac_cancelled') {
              const msg = B('platform.uac_cancelled');
              log('ERROR', B('clear.run.format_failed', { error: msg }));
              done({ ok: false, error: msg, error_summary: msg, error_code: 'platform' });
              return;
            }
            const old = card.serial;
            const hex = () => Math.floor(Math.random() * 0x10000).toString(16).toUpperCase().padStart(4, '0');
            card.serial = `${hex()}-${hex()}`;
            card.files = [];
            card.shots = null;
            card.management = [];
            card.used_bytes = 256 * KB;
            const known = M.known.find((k) => k.serial === old);
            if (known) {
              known.serial = card.serial;
              known.serial_raw = parseInt(card.serial.replace('-', ''), 16);
            }
            cardsChanged();
            log('INFO', B(known ? 'clear.run.format_done_fingerprint' : 'clear.run.format_done', { serial: card.serial }));
            done({ new_serial: card.serial, fingerprint_updated: !!known });
          });
          return;
        }
        const total = targets.length;
        const totalBytes = sum(targets);
        log('INFO', B('clear.run.delete_start', { card: cardName(card), count: total, size: human(totalBytes) }));
        const ticks = Math.max(3, Math.round(pace(3000) / 100));
        let i = 0;
        (function tick() {
          i++;
          const n = Math.min(total, Math.floor((total * i) / ticks));
          if (result === 'card_removed' && n >= total * 0.3) {
            const deleted = new Set(targets.slice(0, n));
            card.files = card.files.filter((f) => !deleted.has(f));
            card.shots = null;
            removeCard(card.key);
            const msg = B('clear.log.aborted', { deleted: n, reason: B('clear.guard.card_removed', { root: card.root }) });
            log('ERROR', msg);
            done({ ok: false, error: msg, error_summary: msg, error_code: 'import.card_removed', deleted: n, deleted_bytes: sum(targets.slice(0, n)), can_eject: false });
            return;
          }
          emit('clear-progress', { done: n, total });
          if (n < total) {
            later(100, tick);
            return;
          }
          const skipped = [];
          const failed = [];
          if (result === 'partial' && total > 3) {
            skipped.push({ source: targets[1].rel, reason: B('clear.delete.read_only') });
            skipped.push({ source: targets[2].rel, reason: B('clear.delete.changed') });
            failed.push({ source: targets[3].rel, reason: B('clear.delete.failed', { error: B('diag.access_denied') }) });
          }
          for (const x of [...skipped, ...failed]) log('WARN', B(skipped.includes(x) ? 'clear.run.skipped' : 'clear.run.failed', { file: x.source, reason: x.reason }));
          const keep = new Set([...skipped, ...failed].map((x) => x.source));
          const gone = targets.filter((f) => !keep.has(f.rel));
          const goneSet = new Set(gone);
          card.files = card.files.filter((f) => !goneSet.has(f));
          card.shots = null;
          card.used_bytes = Math.max(256 * KB, card.used_bytes - sum(gone));
          cardsChanged();
          log('INFO', B('clear.run.delete_done', { deleted: gone.length, size: human(sum(gone)), skipped: skipped.length, failed: failed.length }));
          for (const x of kept.slice(0, 5)) log('INFO', B('clear.log.kept', { file: x.source }));
          done({ ok: failed.length === 0, deleted: gone.length, deleted_bytes: sum(gone), skipped, failed, kept });
        })();
      });
    }

    // ---------- 缩略图和预览图（canvas 画的「照片」：风景 + 编号 + 文件名） ----------
    const BROKEN = 'data:image/jpeg;base64,AA=='; // 解不出来的图：打不开的文件用它，界面走「失败」的样子
    const small = new Map(); // 缩略图：键 → data URL（最近用过的在后）
    const big = new Map();   // 全屏用的大图
    let cachedBytes = 0;
    function cached(map, limit, key, make) {
      let url = map.get(key);
      if (url) {
        map.delete(key);
        map.set(key, url);
        return url;
      }
      url = make();
      map.set(key, url);
      cachedBytes += url.length * 0.75;
      while (map.size > limit) {
        const [k, v] = map.entries().next().value;
        map.delete(k);
        cachedBytes -= v.length * 0.75;
      }
      return url;
    }
    /** 失焦筛查的「真实情况」（由 seed 决定）：{ score } / { unsure } / { error }。 */
    function focusSpec(f) {
      if (f.focusSpec) return f.focusSpec;
      const r = rng(f.seed ^ 0x9e3779b9);
      const x = r();
      let spec;
      if (f.size === 0) spec = { error: 'focus.error.read_failed' };
      else if (f.problem) spec = { unsure: 'focus.unsure.unreadable' };
      else if (x < 0.05) spec = { unsure: ['focus.unsure.few_details', 'focus.unsure.dark', 'focus.unsure.bright', 'focus.unsure.noisy'][Math.floor(r() * 4)] };
      else if (f.kind === 'raw' && x < 0.08) spec = { unsure: 'focus.unsure.preview_small' };
      else if (x < 0.18) spec = { score: 0.8 + r() * 2.6 };
      else if (x < 0.33) spec = { score: 3.2 + r() * 6.5 };
      else spec = { score: 11 + r() * 50 };
      f.focusSpec = spec;
      return spec;
    }
    const FONT = '"Albert Sans", "Noto Sans SC", system-ui, sans-serif';
    function paint(f, edge) {
      const ratio = (f.w || 3) / (f.h || 2);
      const w = ratio >= 1 ? edge : Math.max(1, Math.round(edge * ratio));
      const h = ratio >= 1 ? Math.max(1, Math.round(edge / ratio)) : edge;
      const c = document.createElement('canvas');
      c.width = w;
      c.height = h;
      const ctx = c.getContext('2d');
      const r = rng(f.seed || 1);
      const hue = Math.floor(r() * 360);
      const m = Math.min(w, h);
      if (f.kind === 'video') {
        const g = ctx.createLinearGradient(0, 0, w, h);
        g.addColorStop(0, `hsl(${hue},35%,22%)`);
        g.addColorStop(1, `hsl(${(hue + 60) % 360},40%,12%)`);
        ctx.fillStyle = g;
        ctx.fillRect(0, 0, w, h);
        ctx.fillStyle = 'rgba(255,255,255,.16)';
        for (let x = m * 0.04; x < w; x += m * 0.12) {
          ctx.fillRect(x, m * 0.03, m * 0.06, m * 0.05);
          ctx.fillRect(x, h - m * 0.08, m * 0.06, m * 0.05);
        }
        ctx.fillStyle = 'rgba(255,255,255,.9)';
        ctx.beginPath();
        ctx.moveTo(w / 2 - m * 0.11, h / 2 - m * 0.15);
        ctx.lineTo(w / 2 + m * 0.15, h / 2);
        ctx.lineTo(w / 2 - m * 0.11, h / 2 + m * 0.15);
        ctx.closePath();
        ctx.fill();
      } else {
        const spec = focusSpec(f);
        const blur = spec.score == null ? 0 : spec.score < 3 ? 0.014 : spec.score < 10 ? 0.0045 : 0;
        ctx.filter = blur ? `blur(${(blur * edge).toFixed(1)}px)` : 'none';
        const sky = ctx.createLinearGradient(0, 0, 0, h);
        sky.addColorStop(0, `hsl(${hue},55%,58%)`);
        sky.addColorStop(1, `hsl(${(hue + 40) % 360},60%,84%)`);
        ctx.fillStyle = sky;
        ctx.fillRect(-10, -10, w + 20, h + 20);
        ctx.fillStyle = `hsla(${(hue + 180) % 360},85%,72%,.95)`;
        ctx.beginPath();
        ctx.arc(w * (0.2 + r() * 0.6), h * (0.18 + r() * 0.2), m * 0.09, 0, Math.PI * 2);
        ctx.fill();
        for (let k = 0; k < 3; k++) {
          ctx.fillStyle = `hsl(${(hue + 90 + k * 25) % 360},${35 + k * 10}%,${42 - k * 9}%)`;
          ctx.beginPath();
          const y0 = h * (0.5 + k * 0.13 + r() * 0.06);
          ctx.moveTo(-10, h + 10);
          ctx.lineTo(-10, y0);
          for (let x = 0; x <= w + w / 8; x += w / 8) ctx.lineTo(x, y0 + (r() - 0.5) * h * 0.14);
          ctx.lineTo(w + 10, h + 10);
          ctx.closePath();
          ctx.fill();
        }
        ctx.filter = 'none';
      }
      const digits = (stem(f.name || '').match(/\d+/g) || ['']).pop();
      if (digits) {
        ctx.font = `600 ${Math.round(m * 0.22)}px ${FONT}`;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillStyle = 'rgba(255,255,255,.92)';
        ctx.shadowColor = 'rgba(0,0,0,.45)';
        ctx.shadowBlur = m * 0.03;
        ctx.fillText(digits, w / 2, f.kind === 'video' ? h * 0.78 : h * 0.46);
        ctx.shadowBlur = 0;
      }
      if (edge >= 120) {
        ctx.fillStyle = 'rgba(0,0,0,.42)';
        ctx.fillRect(0, h - m * 0.13, w, m * 0.13);
        ctx.font = `500 ${Math.round(m * 0.065)}px ${FONT}`;
        ctx.textAlign = 'left';
        ctx.textBaseline = 'middle';
        ctx.fillStyle = '#fff';
        ctx.fillText(f.name || '', m * 0.04, h - m * 0.065, w - m * 0.08);
        const tag = f.kind === 'video' ? (f.duration ? `${Math.floor(f.duration / 60000)}:${pad(Math.floor(f.duration / 1000) % 60)}` : '') : extOf(f.name || '');
        if (tag) {
          ctx.font = `600 ${Math.round(m * 0.06)}px ${FONT}`;
          const tw = ctx.measureText(tag).width + m * 0.05;
          ctx.fillStyle = f.kind === 'raw' ? 'rgba(255,159,10,.92)' : 'rgba(0,0,0,.55)';
          ctx.fillRect(m * 0.04, m * 0.04, tw, m * 0.09);
          ctx.fillStyle = '#fff';
          ctx.fillText(tag, m * 0.065, m * 0.085);
        }
      }
      return c;
    }
    const thumbData = (f, edge) => cached(small, 900, `${f.id}:${edge}`, () => paint(f, edge).toDataURL('image/jpeg', edge <= 64 ? 0.5 : 0.82));
    const viewable = (f) => !!f && f.size > 0 && !f.problem && f.kind !== 'other';
    function thumbUrl(id, tier) {
      const f = M.byId.get(Number(id));
      if (!viewable(f)) return BROKEN;
      return thumbData(f, Number(tier) === 0 ? 48 : Number(tier) >= 512 ? 512 : 256);
    }
    /** 100% 查看时图的长边（模拟「原图」；DNG 只有有限的预览）。 */
    const origEdge = (f) => (extOf(f.name) === 'DNG' ? 1400 : 2400);
    function viewUrl(id, kind, edge) {
      const f = M.byId.get(Number(id));
      if (!viewable(f) || f.kind === 'video') return BROKEN;
      const size = kind === 'orig' ? origEdge(f) : Math.min(1600, Math.max(640, Number(edge) || 1600));
      return cached(big, 12, `${f.id}:${kind}:${size}`, () => paint(f, size).toDataURL('image/jpeg', 0.86));
    }

    // ---------- 视频（浏览器里录一小段「模拟视频」） ----------
    const videoUrls = new Map(); // 完整路径 → blob 地址
    function makeVideo(f) {
      return new Promise((resolve, reject) => {
        const canvas = document.createElement('canvas');
        if (typeof MediaRecorder === 'undefined' || !canvas.captureStream) {
          reject(T('mock.viewer.no_video'));
          return;
        }
        canvas.width = 640;
        canvas.height = 360;
        const ctx = canvas.getContext('2d');
        const poster = paint({ ...f, w: 640, h: 360 }, 640);
        let frame = 0;
        const draw = () => {
          ctx.drawImage(poster, 0, 0);
          ctx.fillStyle = 'rgba(0,0,0,.55)';
          ctx.fillRect(0, 300, 640, 60);
          ctx.fillStyle = '#ff9f0a';
          ctx.fillRect(0, 352, (frame % 40) * 16, 8);
          ctx.fillStyle = '#fff';
          ctx.font = `600 22px ${FONT}`;
          ctx.textAlign = 'left';
          ctx.textBaseline = 'middle';
          ctx.fillText(`${T('mock.viewer.video_text')}  ${f.name}`, 18, 326, 520);
          ctx.textAlign = 'right';
          ctx.fillText(`00:${pad(Math.floor(frame / 25))}:${pad(frame % 25)}`, 622, 326);
          frame++;
        };
        draw();
        let stream;
        let rec;
        try {
          stream = canvas.captureStream(25);
          rec = new MediaRecorder(stream, MediaRecorder.isTypeSupported && MediaRecorder.isTypeSupported('video/webm') ? { mimeType: 'video/webm' } : undefined);
        } catch (e) {
          reject(T('mock.viewer.no_video'));
          return;
        }
        const chunks = [];
        const timer = setInterval(draw, 40);
        rec.ondataavailable = (e) => { if (e.data && e.data.size) chunks.push(e.data); };
        rec.onstop = () => {
          clearInterval(timer);
          for (const t of stream.getTracks()) t.stop();
          if (!chunks.length) reject(T('mock.viewer.no_video'));
          else resolve(URL.createObjectURL(new Blob(chunks, { type: 'video/webm' })));
        };
        rec.start(200);
        later(1800, () => { if (rec.state !== 'inactive') rec.stop(); });
      });
    }

    // ---------- 选片：打开的文件夹 ----------
    const cullOffline = () => {
      const s = cullRootStatus();
      if (!s) return B('storage.refused.no_root');
      return B(s.state === 'unconfirmed' ? 'storage.refused.unconfirmed' : 'storage.refused.not_connected', { name: s.name, reason: s.reason, path: s.path });
    };
    const cullFs = () => (connected(cullRootStatus()) ? fsFor(cullRootStatus().path) : null);
    function validRel(path) {
      const p = String(path ?? '');
      if (p.includes('\\') || p.includes(':') || p.startsWith('/') || p.split('/').some((seg) => seg === '..' || seg === '.')) throw B('cull.bad_path');
      return p;
    }
    const byName = (a, b) => a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' });
    const relTo = (f, base) => (base ? fileRel(f).slice(base.length + 1) : fileRel(f));
    const fileByRel = (open, rel) => open.files.find((f) => relTo(f, open.path) === rel) || null;
    /** 一个文件夹（含子文件夹时连同下面的）里的文件，按所在子文件夹、再按名称排。 */
    function collect(fs, path, includeSub) {
      const files = [];
      const unreadable = [];
      let orphans = 0;
      const walk = (rel) => {
        const d = fs.dirs.get(rel);
        if (!d) return;
        if (d.unreadable) {
          unreadable.push(path ? rel.slice(path.length + 1) : rel);
          return;
        }
        files.push(...d.files);
        orphans += d.orphans;
        if (rel === path ? includeSub : true) for (const name of [...d.subdirs].sort(byName)) walk(rel ? `${rel}/${name}` : name);
      };
      walk(path);
      files.sort((a, b) => (a.dir === b.dir ? byName(a.name, b.name) : byName(a.dir, b.dir)));
      return { files, unreadable, orphans };
    }
    const LABEL_COLORS = { Red: 'red', Yellow: 'yellow', Green: 'green', Blue: 'blue', Purple: 'purple' };
    const colorOf = (label) => (label && LABEL_COLORS[label]) || null;
    const markValue = (f) => ({ rating: f.rejected ? null : f.rating, rejected: !!f.rejected, label: f.label, label_color: colorOf(f.label) });
    const hasMarks = (m) => !!(m.rejected || m.rating || m.label);
    function entryDto(f, open) {
      const ready = f.infoReady;
      const cam = CAMERAS[f.cam || 'unknown'];
      const photo = f.kind === 'jpeg' || f.kind === 'raw';
      const media = (photo || f.kind === 'video') && !f.problem;
      const t = ready && f.taken != null ? shownTime(f.taken, f.offset, cam.key, null) : null;
      const rel = relTo(f, open.path);
      return {
        id: f.id, path: rel, name: f.name, kind: f.kind, size: f.size, mtime_ms: f.mtime, sidecars: f.sidecars.slice(),
        info_ready: ready, taken: t != null ? fmtTime(t) : null, taken_ms: t,
        camera: ready && media && cam.label ? cam.label : null,
        width: ready && media ? f.w : null, height: ready && media ? f.h : null,
        shape: ready && media ? (f.w > f.h ? 'landscape' : f.w < f.h ? 'portrait' : 'square') : null,
        lens: ready && media && photo ? f.lens : null, focal_length: ready && media && photo ? f.focal : null,
        f_number: ready && media && photo ? f.fnum : null, exposure: ready && media ? f.exposure : null, iso: ready && media && photo ? f.iso : null,
        rating: ready && !f.rejected ? f.rating : null, rejected: ready ? !!f.rejected : false,
        label: ready ? f.label : null, label_color: ready ? colorOf(f.label) : null,
        duration_ms: ready && f.kind === 'video' ? f.duration : null,
        problem: f.size === 0 ? 'cull.problem.empty' : ready ? f.problem : null,
        thumb_cached: f.thumb_cached, pair: ready ? open.pairs.get(rel) ?? null : null,
      };
    }
    function siblings(open, f) {
      return open.files.filter((x) => x !== f && x.dir === f.dir && (x.kind === 'raw' || x.kind === 'jpeg')
        && stem(x.name).toLowerCase() === stem(f.name).toLowerCase());
    }
    /** 配对（R13.4）：同目录同主文件名，恰好一个 RAW 和一个 JPEG，拍摄时间差 ≤ 1 秒，相机相同。 */
    function computePairs(open) {
      const pairs = new Map();
      const seen = new Set();
      for (const f of open.files) {
        if ((f.kind !== 'raw' && f.kind !== 'jpeg') || seen.has(f)) continue;
        const group = [f, ...siblings(open, f)];
        for (const x of group) seen.add(x);
        const raws = group.filter((x) => x.kind === 'raw');
        const jpgs = group.filter((x) => x.kind === 'jpeg');
        if (raws.length !== 1 || jpgs.length !== 1) continue;
        const [a, b] = [raws[0], jpgs[0]];
        if (!a.infoReady || !b.infoReady || a.problem || b.problem || a.taken == null || b.taken == null) continue;
        if (Math.abs(a.taken - b.taken) > 1000 || a.cam !== b.cam) continue;
        pairs.set(relTo(a, open.path), relTo(b, open.path));
        pairs.set(relTo(b, open.path), relTo(a, open.path));
      }
      open.pairs = pairs;
    }
    /** 没配上对的原因代码（pair.none.*）。 */
    function pairWhy(open, f) {
      const sib = siblings(open, f);
      const other = sib.filter((x) => x.kind !== f.kind);
      if (!other.length) return 'pair.none.no_partner';
      if (other.length > 1 || sib.some((x) => x.kind === f.kind)) return 'pair.none.multiple';
      const p = other[0];
      if (!f.infoReady || !p.infoReady) return 'pair.none.not_ready';
      if (f.problem || p.problem) return 'pair.none.unreadable';
      if (f.cam !== p.cam) return 'pair.none.camera';
      return 'pair.none.time';
    }
    const partnerOf = (open, f) => {
      const rel = open.pairs.get(relTo(f, open.path));
      return rel ? fileByRel(open, rel) : null;
    };
    function lockOf(x) {
      const full = (typeof x === 'string' ? x : fileFull(x)).toLowerCase();
      if (M.job) for (const t of M.job.targets) if (full === t || full.startsWith(`${t}\\`)) return 'writelock.job';
      return null;
    }
    function closeOpen(reason) {
      const open = M.open;
      if (!open) return;
      M.open = null;
      cancelFocusRun('folder');
      if (reason) emit('cull-closed', { generation: open.generation, reason });
    }
    /** 选片根目录可能变了：真的换了（或断开）才关掉打开的文件夹，界面随后按 storage-changed 重读。 */
    function cullRootChanged() {
      const s = cullRootStatus();
      if (M.open && connected(s) && M.open.fs.root.toLowerCase() === s.path.toLowerCase()) return;
      closeOpen('root');
    }
    function listingEvent(open, kind, patch) {
      return { generation: open.generation, kind, added: [], updated: [], removed: [], complete: open.complete, pairs: null,
        orphan_sidecars: kind === 'info' ? null : open.orphans, unreadable_dirs: kind === 'info' ? null : open.unreadable, ...patch };
    }
    /** 后台续列，再分批补拍摄信息；最后一批带上整张配对表。 */
    function scheduleListing(open) {
      const tick = () => {
        if (M.open !== open) return;
        if (open.sent < open.files.length) {
          const batch = open.files.slice(open.sent, open.sent + 60);
          open.sent += batch.length;
          open.complete = open.sent >= open.files.length;
          emit('cull-listing', listingEvent(open, 'added', { added: batch.map((f) => entryDto(f, open)) }));
          later(pace(120), tick);
          return;
        }
        const pending = open.files.filter((f) => !f.infoReady);
        if (!pending.length) return;
        const batch = pending.slice(0, 50);
        for (const f of batch) f.infoReady = true;
        const last = batch.length === pending.length;
        if (last) computePairs(open);
        emit('cull-listing', listingEvent(open, 'info', { updated: batch.map((f) => entryDto(f, open)), complete: true,
          pairs: last ? Object.fromEntries(open.pairs) : null }));
        later(pace(150), tick);
      };
      later(pace(150), tick);
    }
    /** 磁盘上的变化（拷进来、删掉）反映到打开着的文件夹。 */
    function refreshOpenFolder() {
      const open = M.open;
      if (!open) return;
      const now = collect(open.fs, open.path, open.includeSub);
      const ids = new Set(now.files.map((f) => f.id));
      const added = now.files.filter((f) => !open.ids.has(f.id));
      const removed = open.files.filter((f) => !ids.has(f.id)).map((f) => relTo(f, open.path));
      if (!added.length && !removed.length) return;
      for (const f of added) f.infoReady = true;
      open.files = now.files;
      open.ids = ids;
      open.sent = now.files.length;
      open.orphans = now.orphans;
      computePairs(open);
      emit('cull-listing', listingEvent(open, 'changed', { added: added.map((f) => entryDto(f, open)), removed, complete: true, pairs: Object.fromEntries(open.pairs) }));
      emit('cull-tree-changed', { paths: [open.path, parentOf(open.path)] });
    }
    /** 显示时区或相机校正变了：打开着的文件夹重发拍摄时间。 */
    function resendTimes() {
      const open = M.open;
      if (!open) return;
      const ready = open.files.filter((f) => f.infoReady);
      if (ready.length) emit('cull-listing', listingEvent(open, 'info', { updated: ready.map((f) => entryDto(f, open)), complete: open.complete }));
    }
    const openFile = (open, id) => {
      const f = M.byId.get(Number(id));
      return f && open && open.ids.has(f.id) ? f : null;
    };
    const uiStates = new Map();
    function uiStateFor(root) {
      const key = root.toLowerCase();
      if (!uiStates.has(key)) {
        uiStates.set(key, { folder: key === FOOTAGE.toLowerCase() ? ROBOTICS : '', expanded: [], include_sub: true, view: 'grid',
          sort: 'capture', sort_desc: false, info_panel: false, filter_panel: false, thumb_size: 168 });
      }
      return uiStates.get(key);
    }

    // ---------- 打标 ----------
    const markQ = { list: [], timer: null, history: [], redo: [] };
    const MARK_TEXT_CODES = ['mark.error.readonly', 'mark.error.in_use', 'mark.error.access_denied', 'mark.error.gone', 'mark.error.disk_full',
      'mark.error.changed', 'mark.error.verify_failed', 'mark.error.io', 'mark.error.record_failed', 'mark.error.unsupported',
      'mark.error.shared_sidecar', 'mark.error.multiple_sidecars', 'mark.error.leftover', 'mark.error.too_big', 'mark.error.interrupted',
      'mark.error.dng_declined', 'mark.error.bad_request', 'mark.error.folder_changed', 'mark.refused.not_jpeg', 'mark.refused.truncated',
      'mark.refused.bad_segment', 'mark.refused.multiple_xmp', 'mark.refused.bad_xml', 'mark.refused.conflicting', 'mark.refused.too_large',
      'mark.refused.after_mpf', 'mark.refused.self_check', 'writelock.job', 'writelock.card', 'writelock.card_unknown'];
    /** 打标失败的说明（代码就是后端语言文件里的键）。 */
    const markText = (code) => (MARK_TEXT_CODES.includes(code) ? B(code) : B('mark.error.io'));
    const pathFor = (f) => (M.open && M.open.ids.has(f.id) ? relTo(f, M.open.path) : fileRel(f));
    const isDng = (f) => extOf(f.name) === 'DNG';
    function enqueueMarks(action, writes, generation, record) {
      const op = ++M.opNo;
      for (const w of writes) markQ.list.push({ ...w, op, action, generation });
      if (record) {
        markQ.history.push({ op, writes: writes.map((w) => ({ f: w.f, before: w.before, after: w.after })) });
        markQ.redo = [];
      }
      pumpMarks();
      return op;
    }
    function pumpMarks() {
      if (markQ.timer || !markQ.list.length) return;
      markQ.timer = later(pace(80), () => {
        markQ.timer = null;
        const w = markQ.list.shift();
        const f = w.f;
        let code = null;
        if (!M.byId.has(f.id)) code = 'mark.error.gone';
        else code = lockOf(f) || (f.readonly ? 'mark.error.readonly' : w.failCode || null);
        if (!code) {
          Object.assign(f, { rating: w.after.rating, rejected: w.after.rejected, label: w.after.label });
          f.mtime = Date.now();
          const loc = f.link && M.local.get(f.link);
          if (loc && loc.path.toLowerCase() === fileFull(f).toLowerCase()) loc.marked = true;
          log('DEBUG', B('mark.log.saved', { path: fileFull(f) }));
        } else {
          for (const h of markQ.history) if (h.op === w.op) h.writes = h.writes.filter((x) => x.f !== f);
          log('WARN', B('mark.log.failed', { path: fileFull(f), reason: markText(code) }));
        }
        emit('mark-status', { op: w.op, action: w.action, generation: w.generation, path: w.path, name: f.name,
          status: code ? 'failed' : 'saved', code, message: code ? markText(code) : null,
          marks: M.byId.has(f.id) ? markValue(f) : null, remaining: markQ.list.length });
        pumpMarks();
      });
    }
    /** 一次打标指令要写的东西；DNG 要先问时返回 needs。 */
    function planMarks(items) {
      const open = M.open;
      const dng = items.filter((x) => isDng(x.f)).length;
      if (dng && M.dng === 'ask') return { needs: true, dng };
      const writes = [];
      const skipped = [];
      const fail = opts.markFail;
      for (const { f, after } of items) {
        const path = relTo(f, open.path);
        const skip = (code) => skipped.push({ path, name: f.name, code, message: markText(code) });
        if (f.kind === 'other') skip('mark.error.unsupported');
        else if (isDng(f) && M.dng === 'deny') skip('mark.error.dng_declined');
        else if (lockOf(f)) skip(lockOf(f));
        else writes.push({ f, path, before: { rating: f.rating, rejected: !!f.rejected, label: f.label }, after, failCode: !writes.length && fail ? fail : null });
      }
      if (fail && writes.length) {
        opts.markFail = '';
        refreshPanel();
      }
      return { needs: false, dng, writes, skipped };
    }
    const markAck = (op, plan) => ({ op, needs_dng_consent: false, dng_count: plan.dng || 0, accepted: (plan.writes || []).map((w) => w.path), skipped: plan.skipped || [] });
    function stepMarks(from, to, action) {
      const h = from.pop();
      if (!h) return { op: null, needs_dng_consent: false, dng_count: 0, accepted: [], skipped: [] };
      to.push(h);
      const writes = h.writes.filter((x) => M.byId.has(x.f.id)).map((x) => ({ f: x.f, path: pathFor(x.f),
        before: action === 'undo' ? x.after : x.before, after: action === 'undo' ? x.before : x.after }));
      const op = enqueueMarks(action, writes, M.open ? M.open.generation : 0, false);
      return { op, needs_dng_consent: false, dng_count: 0, accepted: writes.map((w) => w.path), skipped: [] };
    }

    // ---------- 标记同步 ----------
    function syncPlan(open, req) {
      const fromKind = req.direction === 'raw_to_jpeg' ? 'raw' : 'jpeg';
      let sources;
      if (req.scope === 'folder') sources = req.include_sub ? open.files : open.files.filter((f) => f.dir === open.path);
      else sources = (req.ids || []).map((id) => openFile(open, id)).filter(Boolean);
      const plan = { will_sync: [], conflicts: [], unpaired: [], locked: [], no_marks: 0, same: 0 };
      for (const f of sources) {
        if (f.kind !== fromKind) continue;
        const marks = markValue(f);
        const rel = relTo(f, open.path);
        if (!hasMarks(marks)) { plan.no_marks++; continue; }
        const t = partnerOf(open, f);
        if (!t) {
          const code = pairWhy(open, f);
          plan.unpaired.push({ path: rel, code, message: B(code) });
          continue;
        }
        const target = relTo(t, open.path);
        const lock = lockOf(t);
        if (lock) { plan.locked.push({ path: target, code: lock, message: B(lock) }); continue; }
        const now = markValue(t);
        if (now.rating === marks.rating && now.rejected === marks.rejected && now.label === marks.label) { plan.same++; continue; }
        (hasMarks(now) ? plan.conflicts : plan.will_sync).push({ source: rel, target, source_marks: marks, target_marks: now });
      }
      plan.token = String(hash(JSON.stringify([req, plan.will_sync, plan.conflicts, plan.unpaired, plan.locked])));
      return plan;
    }

    // ---------- 删除到回收站 ----------
    const DELETE_REFUSE = ['delete.refused.bin_disabled', 'delete.refused.bin_unavailable', 'delete.refused.bin_unknown',
      'delete.refused.over_capacity', 'delete.refused.would_purge', 'delete.refused.network', 'delete.refused.removable',
      'delete.refused.not_fixed', 'delete.refused.unknown_volume', 'delete.refused.path', 'delete.refused.not_a_file',
      'delete.refused.log_failed', 'delete.refused.gone'];
    const DELETE_DETAIL = { 'delete.refused.bin_unavailable': () => B('diag.access_denied'), 'delete.refused.over_capacity': () => '2.4 GB > 1.6 GB',
      'delete.refused.would_purge': () => '2.4 GB > 0.9 GB', 'delete.refused.path': () => 'IMG_4010.CR3 ', 'delete.refused.gone': () => 'IMG_4011.JPG' };
    const deleteText = (code) => B(code, { detail: DELETE_DETAIL[code] ? DELETE_DETAIL[code]() : 'D:\\' });
    function deletePlan(generation, ids, includePairs) {
      const out = { refused: null, files: 0, sidecars: 0, bytes: 0, pair_extra: 0, include_pairs: !!includePairs, ignored: 0, items: [], token: "" };
      const refuse = (code, message) => ({ ...out, refused: { code, message: message || deleteText(code) }, files: 0, sidecars: 0, bytes: 0, items: [], list: [] });
      const open = M.open;
      if (!open || open.generation !== generation) return refuse('delete.refused.folder_changed');
      if (!open.complete) return refuse('delete.refused.loading');
      const sel = [];
      for (const id of ids || []) {
        const f = openFile(open, id);
        if (!f) return refuse('delete.refused.folder_changed');
        if (f.kind === 'other') out.ignored++;
        else if (!sel.includes(f)) sel.push(f);
      }
      if (!sel.length) return refuse('delete.refused.nothing');
      if (markQ.list.length) return refuse('delete.refused.marks_pending');
      const pairs = [];
      for (const f of sel) {
        const p = partnerOf(open, f);
        if (p && !sel.includes(p) && !pairs.includes(p)) pairs.push(p);
      }
      out.pair_extra = pairs.length;
      const list = includePairs ? [...sel, ...pairs] : sel;
      for (const f of list) {
        const lock = lockOf(f);
        if (lock) return refuse(lock, B(lock));
      }
      if (opts.deleteRefuse) return refuse(opts.deleteRefuse);
      const item = (f, role) => ({ id: f.id, path: relTo(f, open.path), name: f.name, kind: f.kind, size: f.size, role });
      out.items = [...sel.map((f) => item(f, 'selected')), ...(includePairs ? pairs.map((f) => item(f, 'pair')) : [])];
      for (const f of list.filter((x) => x.kind === 'raw')) {
        for (const s of f.sidecars) {
          const rel = f.dir === open.path ? s : `${relTo(f, open.path).slice(0, relTo(f, open.path).lastIndexOf('/'))}/${s}`;
          out.items.push({ id: null, path: rel, name: s, kind: 'sidecar', size: 4096, role: 'sidecar' });
          out.sidecars++;
        }
      }
      out.files = list.length;
      out.bytes = sum(list) + out.sidecars * 4096;
      out.list = list;
      // 清单指纹（真实后端按每个文件的路径、大小、修改时间、文件编号算；这里按路径和大小）。
      out.token = out.items.map((i) => `${i.path}:${i.size}:${i.role}`).join("|");
      return out;
    }
    const publicPlan = (p) => {
      const { list, ...dto } = p;
      return dto;
    };
    function executeDelete(open, files) {
      const result = opts.deleteResult;
      opts.deleteResult = 'ok';
      refreshPanel();
      log('INFO', B('delete.log.start', { count: files.length, size: human(sum(files)) }));
      const problems = [];
      const gone = [];
      let aborted = false;
      let sidecars = 0;
      files.forEach((f, i) => {
        const path = relTo(f, open.path);
        if (aborted) {
          problems.push({ path, name: f.name, status: 'kept', code: 'delete.kept.aborted', message: B('delete.kept.aborted') });
          return;
        }
        if (result === 'partial' && i === 0) {
          problems.push({ path, name: f.name, status: 'failed', code: 'delete.failed.in_use', message: B('delete.failed.in_use') });
          for (const s of f.sidecars) problems.push({ path: s, name: s, status: 'kept', code: 'delete.kept.sidecar', message: B('delete.kept.sidecar') });
          log('WARN', B('delete.log.failed', { path: fileFull(f), reason: B('delete.failed.in_use') }));
          return;
        }
        if (result === 'aborted' && i === 1) {
          problems.push({ path, name: f.name, status: 'failed', code: 'delete.failed.unconfirmed', message: B('delete.failed.unconfirmed') });
          aborted = true;
          return;
        }
        gone.push(f);
        sidecars += f.kind === 'raw' ? f.sidecars.length : 0;
        log('DEBUG', B('delete.log.deleted', { path: fileFull(f) }));
      });
      let culled = 0;
      const paths = gone.map((f) => relTo(f, open.path));
      for (const f of gone) {
        const loc = f.link && M.local.get(f.link);
        if (loc && loc.how === 'record' && loc.path.toLowerCase() === fileFull(f).toLowerCase()) {
          M.culled.add(f.link);
          M.local.delete(f.link);
          culled++;
        }
        removeFile(f);
      }
      log('INFO', B('delete.log.finished', { deleted: gone.length, failed: problems.filter((p) => p.status === 'failed').length,
        kept: problems.filter((p) => p.status === 'kept').length, culled }));
      refreshOpenFolder();
      reclassifyAll();
      return { deleted: gone.length + sidecars, deleted_bytes: sum(gone) + sidecars * 4096, deleted_paths: paths, problems, aborted, culled, record_failures: 0 };
    }

    // ---------- 失焦筛查 ----------
    const THRESHOLDS = { loose: 3, standard: 4, strict: 10 };
    function thresholdAt(p) {
      const v = Number.isFinite(p) ? Math.min(100, Math.max(0, p)) : 50;
      const [from, to, t] = v <= 50 ? [THRESHOLDS.loose, THRESHOLDS.standard, v / 50] : [THRESHOLDS.standard, THRESHOLDS.strict, (v - 50) / 50];
      return Math.exp(Math.log(from) * (1 - t) + Math.log(to) * t);
    }
    const sharpness = (score) => Math.max(0, Math.min(100, Math.round((100 * (Math.log(score) - Math.log(0.5))) / (Math.log(80) - Math.log(0.5)))));
    const isPhotoFile = (f) => f.kind === 'jpeg' || f.kind === 'raw';
    const keptKey = (f) => fileFull(f).toLowerCase();
    const focusRun = { job: null };
    function focusResultDto(f, open) {
      const r = f.focusResult;
      return { id: f.id, path: relTo(f, open.path), score: r.score ?? null, sharpness: r.score != null ? sharpness(r.score) : null,
        unsure: r.unsure || null, unsure_text: r.unsure ? B(r.unsure) : null, source: f.kind === 'raw' ? 'raw_preview' : 'jpeg' };
    }
    const keepError = () => (opts.keepError ? B('focus.keep.failed', { error: B('diag.access_denied') }) : null);
    function focusProgress(job) {
      const elapsed = Date.now() - job.started;
      return { done: job.done, total: job.total, failed: job.failed,
        eta_ms: job.done ? Math.round((elapsed / job.done) * (job.total - job.done)) : null };
    }
    function runFocus(open, queue) {
      const job = focusRun.job = { generation: open.generation, open, total: queue.length, done: 0, failed: 0, failures: [], started: Date.now(),
        cancelled: false, batch: [], emitted: 0 };
      log('INFO', B('focus.log.start', { count: queue.length }));
      const perPhoto = pace(M.job ? 70 : 40);
      const tick = () => {
        if (job.cancelled || focusRun.job !== job) return;
        const n = Math.max(1, Math.round(60 / perPhoto));
        for (let k = 0; k < n && job.done < job.total; k++) {
          const f = queue[job.done];
          job.done++;
          if (!M.byId.has(f.id)) continue;
          const spec = focusSpec(f);
          if (spec.error) {
            job.failed++;
            job.failures.push({ path: relTo(f, open.path), code: spec.error, message: B(spec.error) });
            log('WARN', B('focus.log.failed', { path: fileFull(f), reason: B(spec.error) }));
          } else {
            f.focusResult = spec;
            job.batch.push(f);
          }
        }
        const now = Date.now();
        const finished = job.done >= job.total;
        if (job.emitted === 0 || finished || now - job.emitted >= 250 || job.batch.length >= 24) {
          job.emitted = now;
          const results = job.batch.splice(0).map((f) => focusResultDto(f, open));
          emit('focus-progress', { generation: job.generation, progress: focusProgress(job), results });
        }
        if (!finished) {
          later(60, tick);
          return;
        }
        focusRun.job = null;
        const elapsed = Date.now() - job.started;
        log('INFO', B('focus.log.finished', { done: job.done, failed: job.failed, seconds: (elapsed / 1000).toFixed(1) }));
        emit('focus-finished', { generation: job.generation, done: job.done, total: job.total, failed: job.failed, cancelled: false,
          reason: null, elapsed_ms: elapsed, failures: job.failures.slice(0, 50) });
      };
      later(80, tick);
    }
    function cancelFocusRun(reason) {
      const job = focusRun.job;
      if (!job) return;
      job.cancelled = true;
      focusRun.job = null;
      log('INFO', B('focus.log.cancelled', { done: job.done, total: job.total }));
      emit('focus-finished', { generation: job.generation, done: job.done, total: job.total, failed: job.failed, cancelled: true,
        reason, elapsed_ms: Date.now() - job.started, failures: job.failures.slice(0, 50) });
    }
    function focusPlan(generation, ids, strictness, includePairs) {
      const open = M.open;
      const plan = { delete: null, candidates: [], soft: 0, kept: 0, marked: 0, unsure: 0, unanalyzed: 0, sharp: 0, strictness };
      const refused = (code, message) => ({ ...plan, delete: { refused: { code, message: message || B(code) }, files: 0, sidecars: 0, bytes: 0,
        pair_extra: 0, include_pairs: !!includePairs, ignored: 0, items: [] } });
      if (!open || open.generation !== generation) return refused('focus.refused.folder_changed');
      if (!open.complete) return refused('focus.refused.loading');
      if (opts.keepError) return refused('focus.refused.keep_unreadable', B('focus.refused.keep_unreadable', { error: B('diag.access_denied') }));
      const thr = thresholdAt(Number(strictness));
      const isKept = (x) => M.kept.has(keptKey(x));
      const isMarked = (x) => (!x.rejected && (x.rating || 0) >= 1) || !!x.label;
      const files = (ids || []).map((id) => openFile(open, id)).filter((f) => f && isPhotoFile(f));
      for (const f of files) {
        const r = f.focusResult;
        if (!r) plan.unanalyzed++;
        else if (r.unsure || r.score == null) plan.unsure++;
        else if (r.score >= thr) plan.sharp++;
        else {
          plan.soft++;
          const shot = [f, ...siblings(open, f)];
          if (shot.some(isKept)) plan.kept++;
          else if (shot.some(isMarked)) plan.marked++;
          else plan.candidates.push(f.id);
        }
      }
      if (!plan.candidates.length) return { ...refused('focus.refused.nothing'), soft: plan.soft, kept: plan.kept, marked: plan.marked,
        unsure: plan.unsure, unanalyzed: plan.unanalyzed, sharp: plan.sharp };
      plan.delete = deletePlan(generation, plan.candidates, includePairs);
      return plan;
    }

    // ---------- 命令表（main.rs 注册的每个命令；scripts/check-contract.mjs --strict 核对） ----------
    const VERSION = '0.1.0';
    const HOME = 'C:\\Users\\you\\AppData\\Local\\Magpie';
    const CONFIG_FILE = 'C:\\Users\\you\\AppData\\Roaming\\Magpie\\config.json';
    const MANUAL_PICKS = ['H:\\', 'D:\\Backup\\\u5907\u4efd\u7d20\u6750', 'K:\\']; // 用户数据：D:\Backup\备份素材
    const PRESET_PICKS = ['E:\\Archive\\2026', 'D:\\Shared\\\u6d3b\u52a8\u7d20\u6750']; // 用户数据：D:\Shared\活动素材
    let thumbLimit = 2048;
    let thumbBase = 186 * MB;
    const thumbCacheDto = () => ({ bytes: Math.max(0, Math.round(thumbBase + cachedBytes)), files: (thumbBase ? 3812 : 0) + small.size + big.size,
      limit_mb: thumbLimit, path: `${HOME}\\data\\cache\\thumbs` });
    const busyText = () => (M.job && M.job.kind === 'verify' ? B('app.busy.verify') : M.clearing ? B('app.busy.clear') : B('app.text.copy_running'));
    const runningCopy = () => {
      if (!M.job || M.job.kind !== 'copy') throw B('app.text.no_copy_running');
      return M.job;
    };
    const requireCard = (key) => {
      const c = cardByKey(key);
      if (!c) throw B('analyze.card_gone');
      return c;
    };
    const requireOpen = (generation, text) => {
      if (!M.open || M.open.generation !== generation) throw text;
      return M.open;
    };
    function addManual(path) {
      const p = normRoot(path);
      if (/^[A-Z]:\\$/.test(p)) {
        const exist = M.cards.find((c) => c.root === p);
        if (exist) {
          return { card_key: exist.key, remembered: true, newly_remembered: false, fixed_disk: exist.drive_kind === 'fixed',
            message: B('app.text.manual_message_known', { label: exist.label, serial: exist.serial }) };
        }
        const fixed = p === 'K:\\';
        const spec = { ...MANUAL_SPEC, label: fixed ? 'EXT_SSD' : MANUAL_SPEC.label, serial: fixed ? '7B7B-1C2D' : MANUAL_SPEC.serial };
        const fresh = !M.known.some((k) => k.serial === spec.serial);
        if (fresh) M.known.push({ serial: spec.serial, serial_raw: parseInt(spec.serial.replace('-', ''), 16), label: spec.label, added_at: new Date().toISOString() });
        const card = makeCard(spec, p, { drive: fixed ? 'fixed' : 'removable' });
        log('INFO', B('app.text.manual_registered', { root: p, label: spec.label, serial: spec.serial }));
        if (fixed) log('WARN', B('app.text.manual_fixed_disk', { root: p }));
        addCard(card, 900);
        return { card_key: card.key, remembered: true, newly_remembered: fresh, fixed_disk: fixed,
          message: B(fresh ? 'app.text.manual_message_new' : 'app.text.manual_message_known', { label: spec.label, serial: spec.serial }) };
      }
      const card = addFolderSource(p, VIRTUAL_SPEC);
      log('INFO', B('app.text.manual_one_time', { path: p }));
      return { card_key: card.key, remembered: false, newly_remembered: false, fixed_disk: false, message: B('app.text.manual_one_time_message') };
    }
    function addFolderSource(path, spec) {
      if (M.cards.some((c) => c.root.toLowerCase() === path.toLowerCase())) throw B('app.text.folder_listed');
      const card = makeCard({ ...spec, label: baseName(path) }, path, { kind: 'virtual' });
      card.label = baseName(path);
      addCard(card, 700);
      return card;
    }
    const commands = {
      init_state: () => ({
        version: VERSION, default_root: currentRoot() ? currentRoot().path : null, storage: storageDto(), layout: M.layout, hash_algorithm: M.hash,
        today: `${new Date().getFullYear()}-${pad(new Date().getMonth() + 1)}-${pad(new Date().getDate())}`,
        cards: M.cards.map(publicCard), job_running: !!(M.job && M.job.kind === 'copy') || M.clearing,
        copy: M.job && M.job.kind === 'copy' ? { ...M.job.dto, cancelling: M.job.cancelled } : null, language: M.lang,
        config_file: CONFIG_FILE, log_dir: `${HOME}\\logs`,
      }),
      recent_logs: () => M.logs,
      pick_folder: ({ title }) => {
        if (title === T('root.pick')) return FOOTAGE;
        if (title === T('storage.settings.pick')) return PRESET_PICKS[M.pickNo++ % PRESET_PICKS.length];
        if (title === T('cull.root.pick')) return 'E:\\Archive\\2026';
        return MANUAL_PICKS[M.pickNo++ % MANUAL_PICKS.length];
      },
      set_default_root: ({ path }) => {
        const p = normRoot(path);
        if (!p || !isAbsolute(p)) throw B('config.check.root_not_absolute', { path: p });
        M.current = { kind: 'custom', path: p, state: 'connected', reason_code: null };
        log('INFO', B('storage.log.selected', { name: p, path: p }));
        copyRootChanged();
        storageChanged();
        return p;
      },
      get_storage: () => storageDto(),
      select_storage_preset: ({ id }) => {
        const p = presets.find((x) => x.id === id);
        if (!p) throw B('storage.preset.not_found');
        if (p.state !== 'connected') throw B('storage.preset.not_selectable', { name: p.name, reason: reasonText(p.reason_code) });
        M.current = { kind: 'preset', id };
        log('INFO', B('storage.log.selected', { name: p.name, path: p.path }));
        copyRootChanged();
        return storageDto();
      },
      add_storage_preset: ({ name, path }) => {
        const n = String(name || '').trim();
        if (!n) throw B('storage.preset.name_empty');
        if (n.length > 60 || /[\x00-\x1f]/.test(n)) throw B('storage.preset.name_invalid', { max: 60 });
        if (presets.some((p) => p.name.toLowerCase() === n.toLowerCase())) throw B('storage.preset.name_taken', { name: n });
        const p = normRoot(path);
        if (!isAbsolute(p)) throw B('storage.preset.folder_missing', { path: p });
        presets.push({ id: `p${++M.presetNo}`, name: n, path: p, state: 'connected', reason_code: null, free: 642.7 * GB });
        log('INFO', B('storage.log.added', { name: n, path: p }));
        return storageDto();
      },
      rename_storage_preset: ({ id, name }) => {
        const p = presets.find((x) => x.id === id);
        if (!p) throw B('storage.preset.not_found');
        const n = String(name || '').trim();
        if (!n) throw B('storage.preset.name_empty');
        if (n.length > 60) throw B('storage.preset.name_invalid', { max: 60 });
        if (presets.some((x) => x !== p && x.name.toLowerCase() === n.toLowerCase())) throw B('storage.preset.name_taken', { name: n });
        log('INFO', B('storage.log.renamed', { old: p.name, name: n }));
        p.name = n;
        return storageDto();
      },
      delete_storage_preset: ({ id }) => {
        const p = presets.find((x) => x.id === id);
        if (!p) throw B('storage.preset.not_found');
        presets.splice(presets.indexOf(p), 1);
        if (M.current && M.current.kind === 'preset' && M.current.id === id) {
          M.current = { kind: 'custom', path: p.path, state: p.state, reason_code: p.reason_code };
        }
        if (M.cullSel && M.cullSel.kind === 'preset' && M.cullSel.id === id) M.cullSel = { kind: 'custom', path: p.path, state: p.state, reason_code: p.reason_code };
        log('INFO', B('storage.log.deleted', { name: p.name }));
        return storageDto();
      },
      select_cull_preset: ({ id }) => {
        const p = presets.find((x) => x.id === id);
        if (!p) throw B('storage.preset.not_found');
        if (p.state !== 'connected') throw B('storage.preset.not_selectable', { name: p.name, reason: reasonText(p.reason_code) });
        M.cullSel = { kind: 'preset', id };
        log('INFO', B('cull.log.root', { name: p.name }));
        cullRootChanged();
        return storageDto();
      },
      set_cull_root: ({ path }) => {
        const p = normRoot(path);
        if (!isAbsolute(p)) throw B('cull.not_a_folder', { path: p });
        M.cullSel = { kind: 'custom', path: p, state: 'connected', reason_code: null };
        log('INFO', B('cull.log.root', { name: p }));
        cullRootChanged();
        return storageDto();
      },
      follow_copy_root: () => {
        M.cullSel = null;
        log('INFO', B('cull.log.follow'));
        cullRootChanged();
        return storageDto();
      },
      list_subdirs: ({ path }) => {
        const fs = cullFs();
        if (!fs) throw cullOffline();
        const rel = validRel(path);
        const d = fs.dirs.get(rel);
        if (!d) throw B('cull.not_a_folder', { path: fullOf(fs, rel) });
        if (d.unreadable) return [];
        return [...d.subdirs].sort(byName).map((name) => {
          const child = rel ? `${rel}/${name}` : name;
          return { name, path: child, has_children: fs.dirs.get(child).subdirs.size > 0 };
        });
      },
      open_folder: ({ path, includeSub, request }) => {
        const fs = cullFs();
        if (!fs) throw cullOffline();
        const rel = validRel(path);
        if (Number(request) < M.cullRequest) throw B('cull.stale_request');
        M.cullRequest = Number(request) || 0;
        const d = fs.dirs.get(rel);
        if (!d) throw B('cull.not_a_folder', { path: fullOf(fs, rel) });
        if (d.unreadable) throw B('cull.cannot_list', { path: fullOf(fs, rel), error: B('diag.access_denied') });
        closeOpen(null);
        const { files, unreadable, orphans } = collect(fs, rel, !!includeSub);
        const open = M.open = { generation: ++M.generation, path: rel, includeSub: !!includeSub, fs, files, ids: new Set(files.map((f) => f.id)),
          sent: Math.min(80, files.length), complete: files.length <= 80, pairs: new Map(), unreadable, orphans };
        computePairs(open);
        scheduleListing(open);
        return { generation: open.generation, path: rel, full_path: fullOf(fs, rel), entries: files.slice(0, 80).map((f) => entryDto(f, open)),
          complete: open.complete, orphan_sidecars: orphans, unreadable_dirs: unreadable, on_card: false };
      },
      close_folder: () => {
        closeOpen(null);
        return null;
      },
      set_visible: () => null,
      get_ui_state: () => {
        const s = cullRootStatus();
        return clone(s ? uiStateFor(s.path) : uiStateFor(''));
      },
      save_ui_state: ({ state: st }) => {
        const s = cullRootStatus();
        if (s) Object.assign(uiStateFor(s.path), { info_panel: false, filter_panel: false }, st || {});
        return null;
      },
      thumb_cache_status: () => thumbCacheDto(),
      set_thumb_cache_limit: ({ limitMb }) => {
        const n = Number(limitMb);
        if (!Number.isInteger(n) || n < 50 || n > 102400) throw B('cull.cache.bad_limit', { low: 50, high: 102400 });
        thumbLimit = n;
        return thumbCacheDto();
      },
      clear_thumb_cache: () => {
        const count = (thumbBase ? 3812 : 0) + small.size + big.size;
        small.clear();
        big.clear();
        cachedBytes = 0;
        thumbBase = 0;
        log('INFO', B('cull.log.cache_cleared', { count }));
        return thumbCacheDto();
      },
      is_write_locked: ({ path }) => {
        const fs = cullFs();
        if (!fs) throw cullOffline();
        const code = lockOf(fullOf(fs, validRel(path)));
        return { locked: !!code, reason_code: code, reason: code ? B(code) : null };
      },
      viewer_focus: () => null,
      full_source: ({ id }) => {
        const f = openFile(M.open, id);
        if (!f || !viewable(f) || f.kind === 'video') throw B('viewer.file_gone');
        const edge = origEdge(f);
        const ratio = f.w / f.h;
        const [width, height] = ratio >= 1 ? [edge, Math.round(edge / ratio)] : [Math.round(edge * ratio), edge];
        if (f.kind === 'jpeg') return { source: 'original', note_code: null, width, height, paired: null };
        if (isDng(f)) return { source: 'limited', note_code: 'viewer.note.limited', width, height, paired: null };
        const p = partnerOf(M.open, f);
        if (p) return { source: 'paired_jpeg', note_code: 'viewer.note.paired_jpeg', width, height, paired: p.name };
        return { source: 'embedded', note_code: null, width, height, paired: null };
      },
      video_source: ({ id }) => {
        const f = openFile(M.open, id);
        if (!f || f.kind !== 'video') throw B('viewer.not_a_video');
        const path = fileFull(f);
        if (videoUrls.has(path)) return path;
        return makeVideo(f).then((url) => {
          videoUrls.set(path, url);
          return path;
        });
      },
      open_externally: ({ id }) => {
        const f = openFile(M.open, id);
        if (!f || f.kind !== 'video') throw B('viewer.not_a_video');
        log('INFO', T('mock.log.open_external', { path: fileFull(f) }));
        return null;
      },
      set_fullscreen: () => null,
      add_virtual_card: ({ path }) => {
        const p = normRoot(path);
        if (!isAbsolute(p)) throw B('card.text.folder_missing', { path: p });
        log('INFO', B('app.text.virtual_added', { path: p }));
        return publicCard(addFolderSource(p, VIRTUAL_SPEC));
      },
      remove_virtual_card: ({ key }) => {
        const c = cardByKey(key);
        if (!c || c.kind !== 'virtual') throw T('mock.card.not_folder');
        if (M.job && M.job.card === c) throw busyText();
        log('INFO', B('app.text.virtual_removed', { key }));
        removeCard(key);
        return null;
      },
      add_manual_card: ({ path }) => addManual(path),
      get_settings: () => settingsDto(),
      set_language: ({ language }) => {
        if (language !== 'en' && language !== 'zh') throw B('app.language.unsupported', { value: language });
        M.lang = language;
        if (window.I18N) window.I18N.setLanguage(language);
        log('INFO', B('app.language.changed', { language: B(language === 'zh' ? 'app.language.name_zh' : 'app.language.name_en') }));
        cardsChanged();
        later(0, buildPanel);
        return language;
      },
      save_settings: ({ settings: s }) => saveSettings(s || {}),
      save_folder_template: ({ template }) => {
        const templates = clone(M.templates);
        const at = templates.findIndex((t) => t.id === template.id);
        if (at < 0) templates.push(clone(template));
        else templates[at] = clone(template);
        const errors = templateErrors(templates);
        if (errors.length) throw errors.join('\n');
        M.templates = templates;
        log('INFO', B('app.text.template_saved', { name: template.name.trim() }));
        return settingsDto();
      },
      forget_known_card: ({ serial, label }) => {
        const k = M.known.find((x) => x.serial_raw === Number(serial) && x.label === label);
        M.known = M.known.filter((x) => x !== k);
        if (k) log('INFO', B('app.text.known_removed', { label: k.label, serial: k.serial }));
        return settingsDto();
      },
      prepare_clear: ({ cardKey, mode, includeCulled }) => clearPreview(cardKey, mode, includeCulled),
      start_clear: ({ cardKey, mode, includeCulled, acknowledged, unbackedAcknowledged, expected }) => {
        if (mode !== 'delete' && mode !== 'format') throw clearError('clear.invalid_mode', B('app.input.bad_clear_mode', { value: mode }));
        if (M.job || M.clearing) throw clearError('clear.busy', busyText());
        const p = clearPreview(cardKey, mode, includeCulled);
        if (!p.allowed) {
          log('WARN', B('clear.log.refused', { reason: p.reason }));
          throw { code: p.reason_code, message: p.reason, summary: p.reason_summary, unconfirmed_count: p.unconfirmed_count, unconfirmed: p.unconfirmed };
        }
        const b = p.breakdown;
        if (expected && b && (expected.clear_files !== b.clear.files || expected.clear_bytes !== b.clear.bytes || expected.copied_files !== b.copied.files
          || expected.verified_files !== b.verified.files || expected.culled_files !== (b.culled_included ? b.culled.files : 0)
          || expected.unbacked_files !== b.unbacked.files || expected.unbacked_bytes !== b.unbacked.bytes)) {
          throw clearError('clear.refused.changed_since_preview', B('clear.refused.changed_since_preview'));
        }
        if (p.extra_warning && !acknowledged) throw clearError('clear.refused.ack_required', B('clear.refused.ack_required'));
        if (b.unbacked.files && !(unbackedAcknowledged && expected)) {
          throw clearError('clear.refused.unbacked_ack_required', B('clear.refused.unbacked_ack_required'));
        }
        const card = cardByKey(p.card_key);
        if (M.open && M.open.fs.root.toLowerCase() === card.root.toLowerCase()) closeOpen('card');
        runClear(card, mode, p, !!includeCulled);
        return null;
      },
      start_verify: ({ cardKey, retry }) => {
        if (M.job || M.clearing) throw busyText();
        const card = requireCard(cardKey);
        if (card.an.status !== 'ready' || card.cls.status !== 'ready') throw B('verify.not_ready');
        runVerify(card, verifyCandidates(card, !!retry));
        return null;
      },
      cancel_verify: () => {
        if (M.job && M.job.kind === 'verify') M.job.cancelled = true;
        return null;
      },
      get_verify: ({ cardKey }) => {
        const card = requireCard(cardKey);
        return card.verify || emptyVerify(card);
      },
      eject_card: ({ key }) => {
        if (M.job || M.clearing) throw B('app.text.eject_busy');
        const c = cardByKey(key);
        if (!c) throw B('app.text.card_removed');
        if (c.kind === 'virtual') throw B('clear.run.eject_folder');
        log('INFO', B('app.text.eject_requested', { root: c.root }));
        removeCard(key, B('clear.run.ejected', { root: c.root }));
        return null;
      },
      preview_target: ({ project, date }) => preview(project, date),
      start_copy: (req) => {
        if (M.job || M.clearing) throw busyText();
        const refused = storageRefusal();
        if (refused) throw refused;
        const card = cardByKey(req.cardKey);
        if (!card) throw B('app.text.card_removed');
        if (!card.counted) throw T('mock.copy.counting');
        const plan = planCopy(card, req);
        runCopy(card, plan);
        return null;
      },
      cancel_copy: () => {
        if (runningCopy().committed) throw B('discard.already_finished');
        M.job.cancelled = true;
        log('INFO', B('app.text.copy_cancel_requested'));
        return null;
      },
      pause_copy: () => {
        if (runningCopy().committed || M.job.cancelled) throw B('app.text.copy_ending');
        M.job.paused = true;
        log('INFO', B('app.text.copy_pause_requested'));
        return null;
      },
      resume_copy: () => {
        if (runningCopy().committed || M.job.cancelled) throw B('app.text.copy_ending');
        M.job.paused = false;
        return null;
      },
      preview_cancel_copy: async () => {
        await new Promise((r) => { setTimeout(r, 250); }); // 等手上的数据块写完
        const job = runningCopy();
        if (job.committed) throw B('discard.already_finished');
        return job.preview();
      },
      scan_preview: ({ cardKey }) => {
        const card = cardByKey(cardKey);
        if (!card || !card.counted) throw B('scan.preview.card_gone');
        card.reviewedUnknown = card.files.filter((f) => f.unknown).map((f) => f.rel);
        return scanDto(card);
      },
      list_sessions: () => M.sessions,
      reveal_manifest: ({ sessionId }) => {
        if (!M.sessions.some((s) => s.session_id === sessionId)) throw B('records.not_found', { id: sessionId });
        log('INFO', T('mock.log.revealed', { path: `${HOME}\\data\\manifests\\2026\\${sessionId}.json` }));
        return null;
      },
      reveal_copy_folder: ({ sessionId }) => {
        const s = M.sessions.find((x) => x.session_id === sessionId);
        if (!s) throw B('records.not_found', { id: sessionId });
        log('INFO', T('mock.log.revealed', { path: s.targets[0] }));
        return null;
      },
      analyze_card: ({ cardKey, force }) => {
        analyzeCard(requireCard(cardKey), !!force);
        return null;
      },
      cancel_analysis: ({ cardKey }) => {
        const card = cardByKey(cardKey);
        if (card) cancelAnalysis(card);
        return null;
      },
      get_grouping: ({ cardKey, unknownPolicy, scope }) => groupingDto(requireCard(cardKey), unknownPolicy, scope),
      grouping_op: ({ cardKey, op, unknownPolicy, scope }) => {
        const card = requireCard(cardKey);
        if (card.an.status !== 'ready' || !card.grp) throw B('analyze.not_ready');
        groupOp(card, op || {});
        return groupingDto(card, unknownPolicy, scope);
      },
      get_group_shots: ({ cardKey, group, scope }) => {
        const card = requireCard(cardKey);
        if (card.an.status !== 'ready' || !card.grp) throw B('analyze.not_ready');
        if (!card.grp.groups.has(Number(group))) throw B('grouping.error.no_group');
        return [...card.grp.slots].filter(([, v]) => v.slot === 'group' && v.group === Number(group))
          .map(([sid]) => {
            const s = cardShots(card).get(sid);
            const files = s.files.filter((f) => fileScope(card, f, 'copy', scope) === 'in');
            return { s, files, time: shotTime(card, s) };
          })
          .filter((st) => st.files.length)
          .sort((a, b) => (a.time ?? Infinity) - (b.time ?? Infinity) || a.s.id - b.s.id)
          .map((st) => shotDto(st, card.grp.slots.get(st.s.id)));
      },
      set_display_tz: ({ timezone }) => {
        const tz = timezone || null;
        if (tz != null && (parseOff(tz) == null || Math.abs(parseOff(tz)) > 14 * 60)) throw B('timezone.invalid', { value: tz });
        M.tz = tz;
        log('INFO', B('timezone.log.set', { value: tz || B('timezone.system') }));
        resuggestAll();
        resendTimes();
        return null;
      },
      set_camera_offset: ({ cardKey, camera, minutes }) => {
        const card = requireCard(cardKey);
        const cam = Object.values(CAMERAS).find((c) => c.key === camera);
        if (!cam || !card.files.some((f) => CAMERAS[f.cam].key === camera)) throw B('timezone.no_camera');
        const n = Number(minutes);
        if (!Number.isInteger(n) || Math.abs(n) > 52560000) throw B('timezone.offset_too_large');
        if (camera === 'unknown') card.camOffsets[camera] = n;
        else M.camOffsets[camera] = n;
        log('INFO', B('timezone.log.offset', { camera: cam.label || camera, minutes: n }));
        resuggestAll();
        resendTimes();
        return null;
      },
      index_status: () => indexDto(),
      cancel_index: () => {
        if (index.state === 'preparing' || index.state === 'opening') {
          clearInterval(index.timer);
          setIndex({ state: 'cancelled' });
          log('INFO', B('library.log.user_cancel'));
          log('INFO', B('library.log.cancelled'));
          reclassifyAll();
        }
        return null;
      },
      resume_index: () => {
        if (index.state === 'cancelled') {
          log('INFO', B('library.log.user_resume'));
          startIndex(index.first_run || true);
        }
        return null;
      },
      get_classification: ({ cardKey }) => classificationDto(requireCard(cardKey)),
      get_class_files: ({ cardKey, category, offset, limit }) => {
        const card = requireCard(cardKey);
        if (card.cls.status !== 'ready') throw B('class.not_ready');
        if (!CATS.includes(category)) throw B('class.unknown_category');
        const n = Math.max(1, Math.min(1000, Number(limit) || 200));
        const list = card.files.filter((f) => f.cls === category);
        const from = Math.max(0, Number(offset) || 0);
        return { total: list.length, offset: from, files: list.slice(from, from + n).map((f) => ({
          rel: f.rel, size: f.size, reason_code: f.clsReason, reason: B(f.clsReason), matches: f.matches })) };
      },
      set_marks: ({ generation, items }) => {
        const open = requireOpen(generation, B('mark.error.folder_changed'));
        const list = [];
        for (const it of items || []) {
          const f = openFile(open, it.id);
          if (!f) throw B('mark.error.bad_request');
          const after = { rating: f.rating, rejected: !!f.rejected, label: f.label };
          if (it.rating !== undefined && it.rating !== null) {
            const r = Number(it.rating);
            if (!Number.isInteger(r) || r < -1 || r > 5) throw B('mark.error.bad_request');
            Object.assign(after, r < 0 ? { rating: null, rejected: true } : { rating: r || null, rejected: false });
          }
          if (it.label !== undefined && it.label !== null) after.label = it.label || null;
          list.push({ f, after });
        }
        const plan = planMarks(list);
        if (plan.needs) return { op: null, needs_dng_consent: true, dng_count: plan.dng, accepted: [], skipped: [] };
        if (!plan.writes.length) return markAck(null, plan);
        return markAck(enqueueMarks('apply', plan.writes, generation, true), plan);
      },
      undo_marks: () => stepMarks(markQ.history, markQ.redo, 'undo'),
      redo_marks: () => stepMarks(markQ.redo, markQ.history, 'redo'),
      set_dng_choice: ({ choice }) => {
        if (!['ask', 'allow', 'deny'].includes(choice)) throw B('mark.error.bad_request');
        M.dng = choice;
        log('INFO', B('mark.log.dng_choice', { choice }));
        return null;
      },
      preview_delete: ({ generation, ids, includePairs }) => publicPlan(deletePlan(generation, ids, includePairs)),
      delete_files: ({ generation, ids, includePairs, expected }) => {
        const plan = deletePlan(generation, ids, includePairs);
        if (plan.refused) {
          log('WARN', B('delete.log.refused', { reason: plan.refused.message }));
          throw plan.refused;
        }
        if (expected && (expected.files !== plan.files || expected.sidecars !== plan.sidecars || expected.bytes !== plan.bytes || (expected.token !== undefined && expected.token !== plan.token))) {
          throw { code: 'delete.refused.changed_since_preview', message: B('delete.refused.changed_since_preview') };
        }
        return executeDelete(M.open, plan.list);
      },
      preview_sync: ({ generation, request }) => {
        const open = requireOpen(generation, B('delete.refused.folder_changed'));
        if (!open.complete) throw B('sync.refused.loading');
        return syncPlan(open, request || {});
      },
      apply_sync: ({ generation, request, overwrite, token }) => {
        const open = requireOpen(generation, B('delete.refused.folder_changed'));
        if (!open.complete) throw B('sync.refused.loading');
        if (markQ.list.length) throw B('sync.refused.marks_pending');
        const plan = syncPlan(open, request || {});
        if (plan.token !== token) throw B('sync.refused.changed_since_preview');
        const chosen = new Set(overwrite || []);
        const pairs = [...plan.will_sync, ...plan.conflicts.filter((p) => chosen.has(p.target))];
        const list = pairs.map((p) => {
          const t = fileByRel(open, p.target);
          return { f: t, after: { rating: p.source_marks.rating, rejected: p.source_marks.rejected, label: p.source_marks.label } };
        });
        const marks = planMarks(list);
        if (marks.needs) return { op: null, needs_dng_consent: true, dng_count: marks.dng, accepted: [], skipped: [] };
        log('INFO', B('sync.log.start', { direction: request.direction, count: marks.writes.length }));
        if (!marks.writes.length) return markAck(null, marks);
        return markAck(enqueueMarks('apply', marks.writes, generation, true), marks);
      },
      focus_state: ({ generation }) => {
        const open = requireOpen(generation, B('focus.refused.folder_changed'));
        const job = focusRun.job;
        return {
          generation, results: open.files.filter((f) => f.focusResult).map((f) => focusResultDto(f, open)),
          kept: open.files.filter((f) => M.kept.has(keptKey(f))).map((f) => relTo(f, open.path)),
          thresholds: { ...THRESHOLDS }, running: job && job.generation === generation ? focusProgress(job) : null, keep_error: keepError(),
        };
      },
      start_focus: ({ generation, request }) => {
        if (focusRun.job) throw B('focus.refused.busy');
        const open = requireOpen(generation, B('focus.refused.folder_changed'));
        if (!open.complete) throw B('focus.refused.loading');
        if (!request || !Array.isArray(request.ids) || !['all', 'jpeg', 'raw'].includes(request.kinds || 'all')) throw B('focus.refused.bad_request');
        const kinds = request.kinds || 'all';
        const queue = [];
        let already = 0;
        let skipped = 0;
        for (const id of request.ids) {
          const f = openFile(open, id);
          if (!f || !isPhotoFile(f) || (kinds !== 'all' && f.kind !== kinds)) skipped++;
          else if (f.focusResult && !request.force) already++;
          else queue.push(f);
        }
        if (queue.length) runFocus(open, queue);
        return { queued: queue.length, already, skipped };
      },
      cancel_focus: () => {
        cancelFocusRun('user');
        return null;
      },
      set_focus_keep: ({ generation, ids, keep }) => {
        const open = requireOpen(generation, B('focus.refused.folder_changed'));
        if (opts.keepError) throw B('focus.keep.failed', { error: B('diag.access_denied') });
        const files = (ids || []).map((id) => openFile(open, id)).filter((f) => f && isPhotoFile(f));
        for (const f of files) {
          if (keep) M.kept.add(keptKey(f));
          else M.kept.delete(keptKey(f));
        }
        log('INFO', B(keep ? 'focus.log.kept' : 'focus.log.unkept', { count: files.length }));
        return { kept: files.filter((f) => M.kept.has(keptKey(f))).map((f) => relTo(f, open.path)),
          unkept: files.filter((f) => !M.kept.has(keptKey(f))).map((f) => relTo(f, open.path)) };
      },
      preview_focus_delete: ({ generation, ids, strictness, includePairs }) => {
        const plan = focusPlan(generation, ids, strictness, includePairs);
        return { ...plan, delete: publicPlan(plan.delete) };
      },
      delete_focus: ({ generation, ids, strictness, includePairs, candidates, expected }) => {
        const plan = focusPlan(generation, ids, strictness, includePairs);
        const same = JSON.stringify([...plan.candidates].sort((a, b) => a - b)) === JSON.stringify([...(candidates || [])].map(Number).sort((a, b) => a - b));
        if (!same) throw { code: 'focus.refused.changed_since_preview', message: B('focus.refused.changed_since_preview') };
        if (plan.delete.refused) throw plan.delete.refused;
        if (expected && (expected.files !== plan.delete.files || expected.sidecars !== plan.delete.sidecars || expected.bytes !== plan.delete.bytes || (expected.token !== undefined && expected.token !== plan.delete.token))) {
          throw { code: 'focus.refused.changed_since_preview', message: B('focus.refused.changed_since_preview') };
        }
        log('INFO', B('focus.log.delete', { count: plan.candidates.length, strictness: Math.round(Number(strictness)) }));
        return executeDelete(M.open, plan.delete.list);
      },
    }; // ---- 命令表结束 ----

    // ---------- 启动 ----------
    fsFor(FOOTAGE); // 存储根目录里已有的内容（备份对比要用）
    log('INFO', B('app.text.started', { version: VERSION }));
    log('INFO', B('config.log.loaded', { path: CONFIG_FILE }));
    if (!M.current) log('WARN', T('mock.log.no_root'));
    later(400, () => startIndex(scene === 'index'));
    if (scene !== 'empty') later(700, insertCard);

    const mockApi = {
      invoke(cmd, args) {
        const fn = commands[cmd];
        if (!fn) return Promise.reject(T('mock.unknown_command', { cmd }));
        return new Promise((resolve, reject) => {
          later(20 + Math.random() * 50, () => {
            let out;
            // 和真实后端一样：错误是字符串，或带 code / message 的对象。
            try {
              out = fn(args || {});
            } catch (e) {
              reject(e instanceof Error ? String(e) : e);
              return;
            }
            Promise.resolve(out).then((v) => resolve(clone(v)), (e) => reject(e instanceof Error ? String(e) : e));
          });
        });
      },
      listen(name, handler) {
        (listeners[name] = listeners[name] || []).push(handler);
        return Promise.resolve(() => { listeners[name] = listeners[name].filter((h) => h !== handler); });
      },
      thumbUrl,
      viewUrl,
      videoUrl: (path) => videoUrls.get(path) || '',
    };

    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => buildPanel());
    else later(0, buildPanel);
    document.addEventListener('cardcopy:ready', () => runScene(scene));
    return mockApi;

    // ---------- 模拟后端面板 ----------
    function refreshPanel() {
      if (document.querySelector('.mock-panel')) buildPanel();
    }
    /** 拷卡的存储位置断开 / 接上（看「未连接」的样子）。 */
    function toggleOffline() {
      const sel = M.current;
      if (!sel) return;
      const p = sel.kind === 'preset' ? presets.find((x) => x.id === sel.id) : sel;
      const off = (p.state || 'connected') === 'connected';
      p.state = off ? 'not_connected' : 'connected';
      p.reason_code = off ? (sel.kind === 'preset' ? 'storage.reason.volume_absent' : 'storage.reason.folder_missing') : null;
      const cur = currentRoot();
      log(off ? 'WARN' : 'INFO', B('storage.log.state', { name: cur.name, path: cur.path,
        state: B(off ? 'storage.log.state_not_connected' : 'storage.log.state_connected') }));
      copyRootChanged();
      storageChanged();
      refreshPanel();
    }
    function buildPanel() {
      if (!document.body) return;
      const old = document.querySelector('.mock-panel');
      const scroll = old ? old.scrollTop : 0;
      for (const n of document.querySelectorAll('.mock-toggle, .mock-panel')) n.remove();
      if (!document.getElementById('mock-style')) {
        const style = document.createElement('style');
        style.id = 'mock-style';
        style.textContent = `
          .mock-toggle{position:fixed;top:6px;left:50%;transform:translateX(-50%);z-index:9999;height:22px;padding:0 10px;border:0;border-radius:11px;
            background:rgba(255,149,0,.9);color:#1D1D1F;font:600 11px/22px var(--font);cursor:pointer;box-shadow:0 2px 8px rgba(0,0,0,.18);opacity:.85}
          .mock-toggle:hover{opacity:1}
          .mock-panel{position:fixed;top:46px;right:14px;z-index:9999;width:310px;max-height:calc(100vh - 70px);overflow:auto;
            padding:14px;border-radius:14px;background:var(--elev);color:var(--text);box-shadow:var(--shadow-sheet);font:12.5px/1.45 var(--font)}
          .mock-panel h3{margin:10px 0 6px;font-size:11px;font-weight:600;color:var(--text-3)}
          .mock-panel h3:first-child{margin-top:0}
          .mock-panel .mrow{display:flex;flex-wrap:wrap;gap:6px}
          .mock-panel button,.mock-panel select{font:inherit;border:0;border-radius:7px;padding:4px 10px;background:var(--fill-2);color:var(--text);cursor:pointer}
          .mock-panel select{width:100%}
          .mock-panel label{display:flex;gap:6px;align-items:center}
          .mock-panel a{display:inline-block;padding:3px 8px;border-radius:6px;background:var(--fill);color:var(--accent-text);text-decoration:none}
          .mock-panel p{margin:8px 0 0;color:var(--text-3);font-size:11.5px}`;
        document.head.append(style);
      }
      const mk = (tag, attrs, ...kids) => {
        const n = document.createElement(tag);
        Object.assign(n, attrs || {});
        n.append(...kids);
        return n;
      };
      const panel = mk('div', { className: 'mock-panel', onscroll: () => { M.panelScroll = panel.scrollTop; } });
      panel.hidden = !M.panelOpen;
      const toggle = mk('button', { className: 'mock-toggle', type: 'button', textContent: T('mock.panel.toggle'),
        onclick: () => { M.panelOpen = !M.panelOpen; panel.hidden = !M.panelOpen; } });
      const head = (text) => mk('h3', { textContent: text });
      const row = (...kids) => mk('div', { className: 'mrow' }, ...kids);
      const button = (text, onclick) => mk('button', { type: 'button', textContent: text, onclick });
      const select = (label, key, options) => {
        const s = mk('select', { onchange: () => { opts[key] = s.value; } });
        s.setAttribute('aria-label', label);
        s.dataset.mock = key;
        for (const [v, t] of options) s.append(mk('option', { value: v, textContent: t }));
        s.value = opts[key];
        return [head(label), s];
      };
      const codes = (list) => list.map((c) => [c, c]);
      const offline = M.current && !connected(currentRoot());
      const keep = mk('input', { type: 'checkbox', checked: opts.keepError, onchange: () => { opts.keepError = keep.checked; } });
      keep.dataset.mock = 'keepError';
      const scenes = (group) => row(...SCENES.filter((s) => s[2] === group).map(([s, key]) => mk('a', { href: `?scene=${s}&lang=${M.lang}`, textContent: T(key) })));
      panel.append(
        head(T('mock.panel.cards')),
        row(button(T('mock.panel.insert'), insertCard), button(T('mock.panel.remove'), () => {
          const s = appState();
          const c = M.cards.find((x) => x.key === (s && s.selectedKey)) || M.cards[M.cards.length - 1];
          if (c) removeCard(c.key);
        })),
        ...select(T('mock.panel.speed'), 'speed', [['fast', T('mock.panel.speed.fast')], ['normal', T('mock.panel.speed.normal')], ['slow', T('mock.panel.speed.slow')]]),
        ...select(T('mock.panel.copy'), 'copy', [['ok', T('mock.panel.copy.ok')], ['verify_fail', T('mock.panel.copy.verify_fail')],
          ['card_removed', T('mock.panel.copy.card_removed')], ['dest_full', T('mock.panel.copy.dest_full')], ['already', T('mock.panel.copy.already')]]),
        ...select(T('mock.panel.cancel'), 'cancel', [['ok', T('mock.panel.ok')], ['kept', T('mock.panel.cancel.kept')]]),
        ...select(T('mock.panel.analysis'), 'analysis', [['ok', T('mock.panel.ok')], ['fail', T('mock.panel.analysis.fail')]]),
        ...select(T('mock.panel.classify'), 'classify', [['mixed', T('mock.panel.classify.mixed')], ['all_new', T('mock.panel.classify.all_new')],
          ['no_new', T('mock.panel.classify.no_new')], ['all_gone', T('mock.panel.classify.all_gone')], ['all_backed', T('mock.panel.classify.all_backed')],
          ['incomplete', T('mock.panel.classify.incomplete')]]),
        ...select(T('mock.panel.verify'), 'verify', [['ok', T('mock.panel.verify.ok')], ['unreadable', T('mock.panel.verify.unreadable')],
          ['card_removed', T('mock.panel.verify.card_removed')]]),
        ...select(T('mock.panel.clear_check'), 'clearCheck', [['auto', T('mock.panel.clear_check.auto')], ['added', T('mock.panel.clear_check.added')],
          ['warn', T('mock.panel.clear_check.warn')], ...codes(FORCEABLE_CLEAR)]),
        ...select(T('mock.panel.clear_result'), 'clearResult', [['ok', T('mock.panel.ok')], ['partial', T('mock.panel.clear_result.partial')],
          ['card_removed', T('mock.panel.clear_result.card_removed')], ['uac_cancelled', T('mock.panel.clear_result.uac_cancelled')],
          ['content_mismatch', T('mock.panel.clear_result.content_mismatch')]]),
        head(T('mock.panel.storage')),
        row(button(T(offline ? 'mock.panel.storage_online' : 'mock.panel.storage_offline'), toggleOffline),
          button(T('mock.panel.index_first'), () => startIndex(true))),
        ...select(T('mock.panel.mark_fail'), 'markFail', [['', T('mock.panel.none')], ...codes(MARK_TEXT_CODES.filter((c) => !c.startsWith('writelock')
          && !['mark.error.unsupported', 'mark.error.dng_declined', 'mark.error.bad_request', 'mark.error.folder_changed'].includes(c)))]),
        ...select(T('mock.panel.delete_refuse'), 'deleteRefuse', [['', T('mock.panel.none')], ...codes(DELETE_REFUSE)]),
        ...select(T('mock.panel.delete_result'), 'deleteResult', [['ok', T('mock.panel.ok')], ['partial', T('mock.panel.delete_result.partial')],
          ['aborted', T('mock.panel.delete_result.aborted')]]),
        head(T('mock.panel.focus')),
        mk('label', {}, keep, T('mock.panel.keep_error')),
        head(T('mock.panel.logs')),
        row(button(T('mock.panel.logs_spam'), () => {
          const lv = ['DEBUG', 'INFO', 'INFO', 'INFO', 'WARN', 'ERROR'];
          for (let i = 0; i < 30; i++) log(lv[i % lv.length], T('mock.log.sample', { n: M.seq + 1 }));
        })),
        head(T('mock.panel.scenes_copy')), scenes('copy'),
        head(T('mock.panel.scenes_cull')), scenes('cull'),
        mk('p', { textContent: T('mock.panel.note') }));
      document.body.append(toggle, panel);
      panel.scrollTop = scroll || M.panelScroll || 0;
    }

    // ---------- 场景：自动点到某个界面状态 ----------
    function runScene(name) {
      if (!name) return;
      const $ = (id) => document.getElementById(id);
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const wait = (cond, ms = 30000) => new Promise((resolve) => {
        const end = Date.now() + ms;
        (function poll() {
          let ok = false;
          try { ok = cond(); } catch { ok = false; }
          if (ok || Date.now() > end) resolve(ok);
          else setTimeout(poll, 60);
        })();
      });
      const type = (id, v) => { const n = $(id); n.value = v; n.dispatchEvent(new Event('input', { bubbles: true })); };
      const click = (sel) => { const n = document.querySelector(sel); if (n && !n.disabled) n.click(); };
      const visible = (id) => !!$(id) && !$(id).classList.contains('hidden');
      const cardReady = () => {
        const s = appState();
        return !!s && s.cards.some((c) => c.file_count != null) && !!window.selectedCard();
      };
      const classReady = () => typeof backup !== 'undefined' && !!backup.dto && backup.dto.status === 'ready';
      const ready = () => !$('btn-start').disabled;
      /** setup 在开始前、after 在点了「开始」之后（命令真正执行之前）调整模拟开关。 */
      async function copyThen(setup, after) {
        if (setup) setup();
        await wait(cardReady);
        await wait(classReady);
        type('project', 'Dt.Walk');
        await wait(ready);
        click('#btn-start');
        if (after) after();
      }
      const slow = () => { opts.speed = 'slow'; };
      async function clearScene() {
        await copyThen(() => { opts.speed = 'fast'; });
        await wait(() => visible('btn-clear'));
        click('#btn-clear');
      }
      async function goCull() {
        click('#nav-cull');
        await wait(() => typeof cull !== 'undefined' && cull.generation != null && cull.complete && cull.grid.items.length > 0);
        await wait(() => [...cull.entries.values()].every((e) => e.info_ready));
        await sleep(200);
      }
      const items = () => cull.grid.items;
      const pick = (paths) => {
        cull.grid.selected = new Set(paths);
        cull.grid.focus = paths[0];
        cull.grid.anchor = paths[0];
        cull.grid.refreshSelection();
      };
      async function focusDone() {
        opts.speed = 'fast';
        await goCull();
        setFocusPanel(true);
        click('#focus-start');
        await wait(() => !focusUi.running && focusUi.results.size > 0);
        await sleep(300);
      }
      /** 直接改这次拷贝的结构（和在编辑器里改过一样）。 */
      const customize = (run) => {
        const { folders, assign } = currentStructure();
        const doc = { folders: [...folders], links: new Map(assign) };
        run(doc);
        Object.assign(structure, { choice: 'custom', folders: doc.folders, assign: doc.links });
        structureChanged();
      };
      const scenes = {
        structure: async () => {
          await wait(cardReady);
          type('project', 'Winter Gala');
          await wait(() => grouping.view && state.preview && state.preview.ok && classReady());
          await sleep(100);
          $('structure-box').scrollIntoView({ block: 'end' });
        },
        'structure-editor': async () => { await scenes.structure(); click('#structure-edit'); },
        'structure-types': async () => {
          await scenes.structure();
          customize((doc) => {
            StructureRules.ensure(doc.folders, 'Fuji/JPEG');
            StructureRules.ensure(doc.folders, 'EXPORTED');
            for (const key of doc.links.keys()) if (/^FUJIFILM.*\njpeg$/s.test(key)) doc.links.set(key, 'Fuji/JPEG');
          });
          click('#structure-edit');
          click('#flow-date');
        },
        'structure-template': () => scenes.structure(),
        'settings-structure': async () => {
          await scenes.settings();
          await wait(() => document.querySelector('.template-edit'));
          document.querySelector('[data-section="copying"]').scrollIntoView();
          click('.template-edit');
        },
        'first-run': async () => {},
        empty: async () => {},
        ready: async () => { await wait(cardReady); type('project', 'Dt.Walk'); },
        exists: async () => { await wait(cardReady); await wait(() => grouping.view); type('project', 'Robotics Finals'); },
        copying: () => copyThen(null, slow),
        verifying: () => copyThen(() => { opts.speed = 'fast'; M.verifyMs = 60000; }),
        already: () => copyThen(() => { opts.speed = 'fast'; opts.copy = 'already'; }),
        success: () => copyThen(() => { opts.speed = 'fast'; }),
        'verify-fail': () => copyThen(() => { opts.speed = 'fast'; opts.copy = 'verify_fail'; }),
        error: () => copyThen(() => { opts.copy = 'card_removed'; }),
        paused: async () => { await scenes.copying(); await sleep(2600); click('#btn-pause'); },
        'cancel-confirm': async () => { await scenes.copying(); await sleep(2600); click('#btn-cancel'); },
        discarding: async () => {
          await scenes['cancel-confirm']();
          await wait(() => !$('cancel-confirm').disabled);
          await sleep(200);
          click('#cancel-confirm');
        },
        cancelled: async () => { await scenes.discarding(); await sleep(300); opts.speed = 'fast'; },
        'cancel-kept': async () => { opts.cancel = 'kept'; await scenes.cancelled(); },
        dates: async () => { await wait(classReady); await wait(() => grouping.view); click('#dates-latest'); },
        'blocked-gone': async () => { opts.classify = 'all_gone'; type('project', 'Dt.Walk'); await scenes.dates(); },
        'blocked-mixed': async () => { opts.classify = 'no_new'; type('project', 'Dt.Walk'); await wait(classReady); },
        'blocked-backed': async () => { opts.classify = 'all_backed'; type('project', 'Dt.Walk'); await wait(classReady); },
        'blocked-dates': async () => { type('project', 'Dt.Walk'); await scenes.dates(); document.querySelector('#scope-date-list input:checked').click(); },
        'blocked-analysis': async () => { opts.analysis = 'fail'; type('project', 'Dt.Walk'); },
        'copying-other': async () => {
          await scenes.copying();
          await sleep(1200);
          insertCard();
          await wait(() => appState().cards.length > 1 && appState().cards[1].file_count != null);
          document.querySelectorAll('#card-list .card-btn')[1].click();
        },
        'copying-multi': async () => {
          await wait(cardReady);
          await wait(classReady);
          click('input[name=scope][value=all]');
          click('input[name=copy-mode][value=multi]');
          await wait(() => grouping.view && document.querySelectorAll('.group-name').length > 1);
          document.querySelectorAll('.group-name').forEach((n, i) => { n.value = `Walk ${i + 1}`; n.dispatchEvent(new Event('change', { bubbles: true })); });
          await grouping.queue;
          for (const s of grouping.view.unknown_time) grouping.picked.add(s.shot_id);
          if (grouping.picked.size) { moveShots([...grouping.picked], 'skip'); grouping.picked.clear(); }
          await wait(ready);
          click('#btn-start');
          slow();
        },
        grouping: async () => { await wait(cardReady); click('input[name=copy-mode][value=multi]'); await wait(() => grouping.view); },
        'grouping-fixed': async () => {
          await scenes.grouping();
          const names = ['Robotics Finals', 'Robotics Awards'];
          document.querySelectorAll('.group-name').forEach((n, i) => {
            n.value = names[i] || `Session ${i + 1}`;
            n.dispatchEvent(new Event('change', { bubbles: true }));
          });
          await sleep(600);
          const input = document.querySelector('.camera-offset');
          if (input) { input.value = '-30'; document.querySelector('.camera-apply').click(); }
        },
        backup: async () => {
          await wait(classReady);
          await sleep(300);
          const row = document.querySelector('#class-list [data-category="backed_up"]');
          if (row) row.open = true;
        },
        scope: async () => { await wait(classReady); await sleep(300); click('#scope-suspect'); click('#scope-culled'); },
        index: async () => {},
        'storage-offline': async () => { await wait(cardReady); toggleOffline(); },
        verify: async () => { await wait(cardReady); await wait(classReady); click('#btn-verify'); slow(); },
        'verify-done': async () => { opts.speed = 'fast'; opts.verify = 'unreadable'; await wait(cardReady); await wait(classReady); click('#btn-verify'); },
        clear: clearScene,
        'clear-refused': async () => { opts.clearCheck = 'clear.refused.pagefile'; await clearScene(); },
        'clear-format': async () => {
          await clearScene();
          await wait(() => !!clearing.preview && $('clear-checking').classList.contains('hidden'));
          click('input[name=clear-mode][value=format]');
        },
        'clear-format-refused': async () => {
          opts.clearCheck = 'clear.refused.fat32_too_large';
          await clearScene();
          await wait(() => !!clearing.preview && $('clear-checking').classList.contains('hidden'));
          click('input[name=clear-mode][value=format]');
        },
        'clear-warn': async () => { opts.clearCheck = 'warn'; await clearScene(); },
        clearing: async () => {
          await clearScene();
          await wait(() => !$('clear-confirm').disabled);
          opts.speed = 'slow';
          click('#clear-confirm');
        },
        'clear-done': async () => { await clearScene(); await wait(() => !$('clear-confirm').disabled); click('#clear-confirm'); },
        settings: async () => { await wait(() => !$('btn-settings').disabled); click('#btn-settings'); },
        cull: goCull,
        'cull-list': async () => { await goCull(); click('#cull-views .view-btn[data-view="list"]'); },
        'cull-loupe': async () => { await goCull(); click('#cull-views .view-btn[data-view="loupe"]'); },
        'cull-filter': async () => { await goCull(); click('#cull-filter-toggle'); toggleFilter('type', 'raw'); toggleFilter('stars', '5'); },
        'cull-info': async () => { await goCull(); click('#cull-info-toggle'); cull.grid.choose(items()[2].path); },
        'cull-viewer': async () => { await goCull(); openViewer(items().find((e) => e.kind === 'raw' && e.pair).path); },
        'cull-video': async () => { await goCull(); openViewer(items().find((e) => e.kind === 'video').path); },
        'cull-marks': async () => {
          await goCull();
          opts.speed = 'slow';
          const list = items().filter((e) => e.kind !== 'other' && e.kind !== 'video').slice(0, 5).map((e) => e.path);
          const ro = items().find((e) => e.name === 'IMG_4013.CR3');
          pick(ro ? [...list, ro.path] : list);
          applyMarkAction({ type: 'rate', n: 4 });
        },
        'cull-dng': async () => { await goCull(); pick([items().find((e) => e.name.endsWith('.DNG')).path]); applyMarkAction({ type: 'rate', n: 3 }); },
        'cull-sync': async () => { await goCull(); openSyncDialog(); },
        'cull-delete': async () => {
          await goCull();
          const paired = items().find((e) => e.kind === 'jpeg' && e.pair);
          const more = items().filter((e) => e.kind === 'jpeg' && e !== paired).slice(0, 2);
          pick([paired.path, ...more.map((e) => e.path)]);
          openDeleteDialog();
        },
        'cull-delete-refused': async () => { opts.deleteRefuse = 'delete.refused.bin_disabled'; await scenes['cull-delete'](); },
        'cull-focus': async () => { opts.speed = 'slow'; await goCull(); setFocusPanel(true); click('#focus-start'); },
        'cull-focus-review': async () => { await focusDone(); toggleReview(); },
        'cull-focus-delete': async () => { await focusDone(); openFocusDelete(); },
        'cull-offline': async () => { await wait(cardReady); toggleOffline(); click('#nav-cull'); },
        'cull-task': async () => { await copyThen(null, slow); await sleep(600); click('#nav-cull'); },
      };
      if (scenes[name]) scenes[name]().catch((e) => console.warn(`mock scene ${name}: ${e}`));
    }
  }

  // 面板里的场景列表（顺序即显示顺序）：[名字, 文字的键, 栏目]。
  var SCENES = [
    ['first-run', 'mock.scene.first_run', 'copy'], ['empty', 'mock.scene.empty', 'copy'], ['ready', 'mock.scene.ready', 'copy'],
    ['exists', 'mock.scene.exists', 'copy'], ['copying', 'mock.scene.copying', 'copy'], ['verifying', 'mock.scene.verifying', 'copy'],
    ['already', 'mock.scene.already', 'copy'], ['success', 'mock.scene.success', 'copy'], ['verify-fail', 'mock.scene.verify_fail', 'copy'],
    ['copying-multi', 'mock.scene.copying_multi', 'copy'], ['copying-other', 'mock.scene.copying_other', 'copy'], ['paused', 'mock.scene.paused', 'copy'],
    ['cancel-confirm', 'mock.scene.cancel_confirm', 'copy'], ['discarding', 'mock.scene.discarding', 'copy'], ['cancel-kept', 'mock.scene.cancel_kept', 'copy'],
    ['dates', 'mock.scene.dates', 'copy'], ['blocked-gone', 'mock.scene.blocked_gone', 'copy'],
    ['blocked-mixed', 'mock.scene.blocked_mixed', 'copy'], ['blocked-backed', 'mock.scene.blocked_backed', 'copy'],
    ['blocked-dates', 'mock.scene.blocked_dates', 'copy'], ['blocked-analysis', 'mock.scene.blocked_analysis', 'copy'], ['error', 'mock.scene.error', 'copy'], ['cancelled', 'mock.scene.cancelled', 'copy'], ['grouping', 'mock.scene.grouping', 'copy'],
    ['grouping-fixed', 'mock.scene.grouping_fixed', 'copy'], ['backup', 'mock.scene.backup', 'copy'], ['scope', 'mock.scene.scope', 'copy'],
    ['index', 'mock.scene.index', 'copy'], ['storage-offline', 'mock.scene.storage_offline', 'copy'], ['verify', 'mock.scene.verify', 'copy'],
    ['verify-done', 'mock.scene.verify_done', 'copy'], ['clear', 'mock.scene.clear', 'copy'], ['clear-refused', 'mock.scene.clear_refused', 'copy'],
    ['clear-format', 'mock.scene.clear_format', 'copy'], ['clear-format-refused', 'mock.scene.clear_format_refused', 'copy'], ['clear-warn', 'mock.scene.clear_warn', 'copy'],
    ['structure', 'mock.scene.structure', 'copy'], ['structure-editor', 'mock.scene.structure_editor', 'copy'], ['structure-types', 'mock.scene.structure_types', 'copy'],
    ['structure-template', 'mock.scene.structure_template', 'copy'], ['settings-structure', 'mock.scene.settings_structure', 'copy'],
    ['clearing', 'mock.scene.clearing', 'copy'], ['clear-done', 'mock.scene.clear_done', 'copy'], ['settings', 'mock.scene.settings', 'copy'],
    ['cull', 'mock.scene.cull', 'cull'], ['cull-list', 'mock.scene.cull_list', 'cull'], ['cull-loupe', 'mock.scene.cull_loupe', 'cull'],
    ['cull-filter', 'mock.scene.cull_filter', 'cull'], ['cull-info', 'mock.scene.cull_info', 'cull'], ['cull-viewer', 'mock.scene.cull_viewer', 'cull'],
    ['cull-video', 'mock.scene.cull_video', 'cull'], ['cull-marks', 'mock.scene.cull_marks', 'cull'], ['cull-dng', 'mock.scene.cull_dng', 'cull'],
    ['cull-sync', 'mock.scene.cull_sync', 'cull'], ['cull-delete', 'mock.scene.cull_delete', 'cull'],
    ['cull-delete-refused', 'mock.scene.cull_delete_refused', 'cull'], ['cull-focus', 'mock.scene.cull_focus', 'cull'],
    ['cull-focus-review', 'mock.scene.cull_focus_review', 'cull'], ['cull-focus-delete', 'mock.scene.cull_focus_delete', 'cull'],
    ['cull-offline', 'mock.scene.cull_offline', 'cull'], ['cull-task', 'mock.scene.cull_task', 'cull'],
  ];
})();
