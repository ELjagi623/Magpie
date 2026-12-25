# CardCopy 前后端接口契约

前端（`app/ui/`）与后端（`app/src-tauri/`）之间的全部约定。界面重新设计（第二轮 P13）以本文为准。

- 前端唯一的后端出口是 `app/ui/api.js`（`window.api`、`window.pickFolder`）。没有 `window.__TAURI__` 时它启用内置的模拟后端。
- 命令实现见 `app/src-tauri/src/main.rs`（只做转发）和 `service.rs`；数据结构见 `dto.rs`。
- **每次改命令、事件或 DTO 都要同步本文**；`node scripts/check-contract.mjs` 会核对命令、事件、DTO 字段和稳定代码是否都在本文里。

## 通用约定

- Tauri 命令名用下划线；参数名在 JS 侧用小驼峰（如 Rust 的 `card_key` 在 JS 里传 `cardKey`）。
- JSON 字段名与下面 DTO 表格一致（下划线）。可空字段在值为空时是 `null`。
- 命令出错时 Promise 被 reject。除 `start_clear` 外，错误值是给用户看的字符串；`start_clear` 的错误值是 [`ClearErrorDto`](#dto-clearerrordto) 对象。
- **程序判断错误种类只看稳定代码（`code` / `reason_code` / `error_code`），不要匹配文字**：文字随语言变化。
- 语言：`InitDto.language` / `SettingsDto.language` 为 `en`（默认，全新配置）或 `zh`（配置项 `language`，非法值启动时修复为 `en`）。用 [`set_language`](#set_language) 切换并记住。前端文字用 `T(键, 参数)`（`app/ui/i18n.js` + `app/ui/locales/`）。
- 后端给用户看的文字（错误、日志行、清卡拒绝原因、识别依据、默认识别规则名称等）在**生成时**按当前语言出：切换语言后新产生的文字用新语言，已经发给界面的（日志缓冲、已收到的错误）不会重译。用户数据（项目名、文件名、预设名、用户自己起的识别规则名、文件夹命名格式 `年.月.日 - 项目名`）不翻译。
- **预览 → 确认要带回预览的内容**：凡是「先预览、再确认执行」的命令，执行时都要把用户在确认框里看到的东西原样带回，后端按现状重算，对不上就整批拒绝、什么都不做：清卡带 [`ClearExpectation`](#dto-clearexpectation)（`start_clear` 的 `expected`）；删除带 [`DeleteExpectation`](#dto-deleteexpectation)（数量 + `DeletePreviewDto.token`，`delete_files` 和 `delete_focus` 都要）；一键删除另带 `candidates`；同步带 `SyncPreviewDto.token`（`apply_sync` 的 `token`）。token 是不透明字符串，界面不要解析或自己拼。

## 语言、字体与浏览器模拟后端（第二轮 P12）

### 语言

- 支持 `en`、`zh`，**默认 `en`**（全新配置，不跟随系统语言）。当前语言在 `InitDto.language` / `SettingsDto.language`；用 [`set_language`](#set_language) 切换，立即生效并写进配置（`api.setLanguage(code)`）。界面在设置页切换时就地重新渲染（`app.js` 的 `changeLanguage`：`I18N.setLanguage` → `I18N.apply()` → 重画动态内容 → 重新取含后端文字的数据）。
- 前端文字全部在 `app/ui/locales/en.js`、`zh.js`（`window.LOCALES`），脚本里用 `T('键', { 参数 })`，静态 HTML 用 `data-i18n`（正文）、`data-i18n-label`（`aria-label` 与 `title`）、`data-i18n-placeholder`，`I18N.apply(root)` 填字。键缺失时 `T` 返回键名并在控制台告警。
- 用语规范和中英术语表见 [`ui-glossary.md`](ui-glossary.md)，新增或修改文案前先查。
- 后端文字在 `crates/core/locales/{en,zh}.toml`（`t!("键", 名 = 值)`），按**生成时**的语言出（见「通用约定」）。程序判断一律用稳定代码。
- 检查：`node scripts/i18n-lint.mjs --strict`（Rust 非测试源码与前端源码里含汉字的字符串字面量为 0、基线为空、前端中英键与占位符一致、代码引用的键都存在）；`cargo test -p cardcopy-core i18n_catalog`（后端两份词条键与占位符一致、英文不含汉字）；走查 `walk-i18n -Lang en|zh`（可见文字不混语言，白名单 `app/ui-test/i18n-whitelist.json`）、`walk-language`（切换并记住）。

### 字体

- 随包字体在 `app/ui/fonts/`（`fonts.css` + woff2，SIL OFL 1.1，来源与版本见 `fonts/README.md`）：英文 **Albert Sans**（可变字重 100–900，latin、latin-ext），中文 **Noto Sans SC**（= 思源黑体，可变字重，按 unicode-range 分成 97 片，用到哪片读哪片）。`index.html` 先引 `fonts/fonts.css` 再引 `style.css`。
- 字体栈 `--font: "Albert Sans", "Noto Sans SC", system-ui, sans-serif`；等宽 `--mono` 用 Windows 自带等宽字体，中文回落到 Noto Sans SC。英文界面里的中文项目名、路径由 Noto Sans SC 显示。
- 不得引用网络字体或其它外部资源；CSP（`tauri.conf.json`）不放宽。`i18n.js` 切换语言时在后台预读这种语言用到的字体分片。

### 浏览器模拟后端

- 没有 `window.__TAURI__` 时（直接用浏览器打开 `app/ui/index.html`，`file://` 即可），`api.js` 启用内置的 `createMock()`：main.rs 注册的**每个命令**都有实现、service 的**每个事件**都会发出，数据结构与真实 DTO 一致，时间被压缩。模拟数据包括 4 张卡（`E:\` 佳能 CR3+JPG、`F:\` 索尼视频、`G:\` 登记过的本地磁盘、`I:\` 序列号为 0 的弱身份富士卡，带不认识的文件和相机管理文件）、手动添加的尼康卡、文件夹来源、三个存储预设（已连接 / 未连接 / 无法确认各一个）和选片用的项目文件夹（含 RAW+JPEG 配对、DNG、只读文件、视频）。
- `api.mockBackend` 为 `true` 表示在用模拟后端（Tauri 里为 `false`）。`api.isMock` 恒为 `false`（历史字段，界面不要再用它隐藏功能）。
- 地址参数：`?lang=zh|en` 设模拟后端的初始语言（默认 `en`）；`?scene=<名字>` 启动后自动点到某个界面状态（等界面就绪后执行）。全部 44 个场景：
  - 拷卡（27）：`first-run`、`empty`、`ready`、`exists`、`copying`、`verifying`、`already`、`success`、`verify-fail`、`error`、`cancelled`、`grouping`、`grouping-fixed`、`backup`、`scope`、`index`、`storage-offline`、`verify`、`verify-done`、`clear`、`clear-refused`、`clear-format`、`clear-format-refused`、`clear-warn`、`clearing`、`clear-done`、`settings`；
  - 选片（17）：`cull`、`cull-list`、`cull-loupe`、`cull-filter`、`cull-info`、`cull-viewer`、`cull-video`、`cull-marks`、`cull-dng`、`cull-sync`、`cull-delete`、`cull-delete-refused`、`cull-focus`、`cull-focus-review`、`cull-focus-delete`、`cull-offline`、`cull-task`。
  - 每个场景的含义写在 `api.js` 开头注释里。
- **调试面板**：窗口顶部正中的「模拟后端」按钮打开右上角面板：插卡 / 拔卡、速度（快 / 正常 / 慢）、下一次拷贝的结果（正常、校验失败、拔卡、目标盘满、全部此前已校验）、分析结果、分类结果（混合 / 全新 / 不完整）、核实结果、清卡预检（自动 / 卡上多了文件 / 本地磁盘警告 / 指定拒绝代码）、清卡结果、存储位置断开 / 接上、重新做首次准备、打标失败原因、删除拒绝原因与结果、保留标记读不出、刷日志，以及全部场景链接。面板和场景只在模拟后端里存在，真实程序里没有。
- 模拟后端的文字也走语言文件：`mock.*` 是模拟后端自己的文字（面板、场景名、模拟数据）；`mock.be.*` 是从后端语言文件 `crates/core/locales/{zh,en}.toml` **原样复制**的词条（模拟后端用它们产生「后端文字」）。改了后端词条后运行 `node scripts/check-contract.mjs --fix-mock-locales` 重新生成两份前端语言文件里的 `mock.be.*` 段；`--strict` 会核对它们一字不差。
- 核对：`node scripts/check-contract.mjs --strict` 另外检查每个命令在模拟后端都有实现（没有「暂不支持」占位）、每个事件都有 `emit`、用到的 `mock.*` 词条中英都有。完整演示：`node app/ui-test/mock-demo.mjs [--lang en|zh|both] [--scenes]`（自起无头 Edge，逐项 PASS / FAIL；`--scenes` 给每个场景截图，输出在 `.pipeline\testdata\walk-out\mock-demo\`）。

### 界面 v2（第二轮 P13）

- 表现层按 `docs/ui-design-v2.md` 重做（`index.html`、`style.css` 和少量 JS 布局代码）；**命令、事件、DTO 一个没改**，`api.js` 的方法、参数、返回值不变，`window.pickFolder` 保留，CSP 不变。
- 任务书第九节的元素 id 全部保留。位置变化：`#btn-settings`、`#version` 在栏目切换条底部；`#btn-card-clear` 在拷卡主区标题栏右侧（没选卡时隐藏）；`#project`、`#date`、`#btn-today`、`#preview`、`#date-note`（`#single-fields`）、`#exists-box`、`#start-hint`、`#btn-start` 在拷卡主区底部固定的操作区 `#copy-dock`；`#scan-box` 在 `#scope-box` 下半部分；`#loose-box` 在 `#group-list` 上方；`#cull-include-sub` 在文件夹树头；`#task-bar`、`#cull-banner` 在选片底栏 `.cull-foot`。
- 新增元素：`#copy-dock`、`#dock-summary`（多文件夹时的汇总）、`#main-sub`（标题栏第二行：识别依据 · 文件数 · 大小）、`#main-weak`（弱身份胶囊）、`#copy-empty`（没有卡时的大卡片，`#copy-empty-add` 与 `#btn-add-manual` 同一处理）、`#card-info-toggle` / `#card-info-summary`（卡片信息默认收起，`#card-info.collapsed`；`#weak-box` 不随收起隐藏）、`#class-stack`（备份对比分段条）、`#progress-no-cancel` / `#progress-note`（清卡进度：不能取消、只删确认过的）、`#clear-card-name` / `#clear-foot-note`（清卡确认框标题旁卡名、底部状态说明）、`#log-last` / `#log-warn` / `#log-error`（日志收起时的最新一行与未读警告 / 错误数）、`#viewer-zoom`（全屏「适应 / 100%」）、`#set-nav`（设置页小节导航，滚动到 `[data-section]`）。
- **任务专注视图**（`copying.js`）：主区标题栏下面是 `#copy-stage`，里面 `#setup-view`（步骤 `.scroll` + `#copy-dock`）和 `#job-view`（`#progress-box` 或 `#result-box`，底部 `#job-actions` / `#result-actions`）二选一。拷贝和清卡进行中、以及结果还没被用户点「完成」收起时，只要选中的是那张卡（或那张卡已拔出）就显示 `#job-view`；选别的卡显示它自己的设置界面。左侧卡片上 `#card-job` 写任务状态。取消且没有删不掉的文件时直接回到设置界面，`#notice` 说明删了多少。
- 默认状态变化：运行日志**默认收起**（`#log-panel.collapsed`，展开状态记在 `localStorage` 的 `cardcopy.log.collapsed`，高度 `cardcopy.log.height`，96 px – 35vh）；`#root-state` 已连接时也显示（「已连接 · 剩余 …」），未连接 / 无法确认时加 `.bad`，状态看 `data-state`；`.view-btn` 与 `#cull-sort-dir` 只显示图标，文字在 `aria-label` / `title`。文案修订时移除了 `#class-note` 和若干说明性段落（元素连同词条一起删除）。
- 单数（B6 修复）：前端 `T(键, 参数)` 在 `count` 或 `n` 为 1 且语言文件里有 `<键>.one` 时用它（目前 `result.excluded.title`、`cull.filter.stars`、`cull.filter.min`）；中英两份都要有这个键。
- `focus_state` 返回「打开的文件夹变了」时，前端按请求序号判断过期：过期就静默丢掉，未过期等一下再看、仍是当前文件夹则重试一次（后端没有为它单独给稳定代码，契约不变）。
- 照片区背景固定中性灰（`--photo-bg #2B2B2B`、全屏 `--viewer-bg #161616`，浅 / 深色一样，饱和度 0%）。布局验收：`scripts/run-walk.ps1 -Walk layout-r18`（结构、首屏可达、照片区中性）与 `-Walk layout-check`（溢出、重叠）。

## 卡会话与清卡资格（界面需要知道的行为）

- 每次检测到插入，后端分配一个单调递增的**卡会话号** `card_session_id`；文件夹来源在加入列表时分配。
- 拔卡、同一盘符换卡、系统报告换过介质、卷的身份字段变化、从列表移除文件夹来源，都会结束会话；插回同一张卡也是新会话。同一盘符上直接换介质时，卡的 `key` 可能不变而 `card_session_id` 变化。
- 清卡依据按卡会话保存：会话结束后，这次插卡里的拷贝结果和核实结果全部作废。对最近一次拷贝（`cardKey = null`）预检会得到 `clear.refused.session_ended`；对重新插回的卡（带 `cardKey`）则是从零开始：需要重新拷贝或核实。
- **弱身份卡**（`identity_weak = true`）：没有唯一序列号，可能与其它卡混淆。界面应显示提示。弱身份卡执行清卡前后端会重读最多 8 个卡上文件（合计约 1 GiB 以内），`start_clear` 成功返回后到 `clear-finished` 之间可能要等一会儿，期间可能还没有进度事件。弱身份卡被识别为「本地磁盘」时一律不能清卡。

## 项目文件夹与软件记录（界面需要知道的行为）

- 项目文件夹里只放拍摄素材。校验清单、续传日志、隔离的坏文件都在软件数据目录（`%LOCALAPPDATA%\CardCopy\data\`，或 `<CARDCOPY_HOME>\data\`）。界面通过 `list_sessions` / `reveal_manifest` 提供查看入口。旧版本留在项目文件夹里的 `manifest.json`、`.cardcopy\` 不读、不改、不删。
- 卡上文件分四类：**素材**（识别规则指向的目录里的全部文件）和**不认识的文件**默认拷贝；**相机管理文件**和**系统项**不拷贝。开始前用 `scan_preview` 查看，结束后见 `ReportDto.excluded`。
- 不认识的文件默认一起拷贝；用户选「本次不拷」（`unknownPolicy = "skip"`）时，后端只跳过最近一次 `scan_preview`（同一次插卡）里列出的那些，之后才出现的照常拷贝。跳过的文件之后会阻止快速格式化。
- 相机管理文件不阻止清卡：删除模式把它们留在卡上，格式化会一并清掉。清卡前按拷贝、核实时和**现在**的分类规则分别扫描，任何一套认为是素材的文件都要确认（改设置只会让判断更严）。
- 重名时同一次拍摄的 RAW、JPG、sidecar 用同一个后缀（`DSC1_1.JPG` / `DSC1_1.ARW` / `DSC1_1.ARW.xmp`），不覆盖已有文件。
- `CardDto.file_count` / `files_bytes` 只算默认会拷贝的文件（素材 + 不认识的）。
- 每个校验通过的文件另追加一条拷贝记录 `recordscopied.jsonl`；备份索引库 `library<root_key>.sqlite` 是可重建的缓存。两者都在数据目录。

## 项目文件夹结构（界面需要知道的行为）

- 默认 `flat`：全部素材直接放进项目文件夹，不建子文件夹；重名按上面的后缀规则处理，不同的拍摄不共用主文件名。旧配置（`schema_version` 1）升级时布局改为 `flat`。
- **结构由界面展开，后端只认去处**：`start_copy` 的 `structure.routes` 把「相机 + 日期 + 类型」对应到相对项目文件夹的文件夹。命中多条时条件最多的优先；有文件对不上任何一条时拒绝开始，不建任何文件夹。`custom` 要用到拍摄信息：分析没完成时报 `structure.error.not_ready`，卡上内容和分析时不一致时报 `grouping.start.card_changed`。
- 来源用 `GroupingViewDto.structure`（[`StructureViewDto`](#dto-structureviewdto)），已按 `scope` 和 `unknownPolicy` 排除不拷的文件。「多个项目」时同一套结构用在每个项目文件夹里，数量用 `grouped_files` / `grouped_bytes`；没有文件进去的文件夹只有列在 `structure.folders` 里的才建。
- 类型分八种：`raw` / `jpeg` / `heif` / `mov` / `mp4` / `video`（其他视频格式）/ `audio` / `other`，扩展名见 `structure-rules.js` 的 `EXTENSIONS`（与后端一致，单元测试核对）。旧配置里只有四类的模板读入时按原去处细分：`heif` 同 `jpeg`，`mov`、`mp4` 同 `video`，`audio` 同 `other`。
- 同一次拍摄的一套文件算同一台相机、同一天；附属文件（XMP 等）的类型跟着主文件。分到不同文件夹的 RAW 和 JPG 后缀仍然一致，但选片只把同一文件夹里的认作一对。
- `structure.folders` 里的空文件夹在空间检查通过后建立，取消并删除时一起删掉；原来就有的不删。还没写入任何文件就失败时也会收走。
- 追加、续传时换了结构：已经拷好的文件留在原位置，不重复拷贝。
- 界面的默认（`structure-rules.js` 的 `autoChoice`）：设置里的默认模板 → 设置里选了「保留原始目录结构」→ 要拷的素材来自两台及以上认得出的相机时按相机分 → 全部放进项目文件夹。

## 拍摄时间与分组（界面需要知道的行为）

- `analyze_card` 在后台读卡上每个默认会拷贝的文件开头一小段（≤256 KB），得到拍摄时间、相机和内嵌缩略图。进度经 `analysis-progress`，结束发 `analysis-finished`。结果按「卡 + 这次插卡」缓存；拔卡、换卡、移除文件夹来源、保存设置后作废（`get_grouping` 返回 `none`）。卡上文件有变化时界面应带 `force` 重新分析。
- **分组状态只在后端**：界面用 `grouping_op` 发操作，用返回的视图重画。每次分组或时间设置变化，`revision` 换成更大的值。
- 所有时间都是**显示时区**里的钟面时间（`YYYY-MM-DD HH:MM`）。显示时区默认跟随电脑，可用 `set_display_tz` 固定为某个偏移（存配置 `display_timezone`）。记录了时区的照片（和视频的 UTC 时间）换算过来；没记录的按相机时钟就是显示时区时间处理。按相机的校正（`set_camera_offset`，认得出的相机存配置 `camera_corrections`）只影响分组、排序和默认日期。
- 改时区或相机校正后按新时间重新建议分组：起好的名称跟着照片走；「本次不拷」只有在新分组里的照片原来全部不拷时才保留。
- 同一卡目录里主文件名相同的一套文件（拍摄组，`shot_id`）总是整体移动。每个拍摄组恰好在一个分组、「本次不拷」或「未指定」（只有读不到时间的会这样）。
- 单文件夹模式的默认日期用 `GroupingViewDto.main_day`（文件最多的拍摄日）；用户手动选过日期后不要覆盖。它只看要拷的文件，一个要拷的都没有时为 `null`：这时改用 `days` 里选中且 `files > by_modified` 的日期，不能据此说读不到拍摄时间。分析还没结束且用户没选日期时，界面先不开放开始按钮。
- `unknownPolicy = "skip"` 时，`get_grouping` / `grouping_op` / `start_copy` 要传同一个值：跳过的不认识文件不参与分组。
- 开始分组拷贝时后端重新扫描卡：卡上要拷的文件必须恰好还是分析时的那批（路径、大小、修改时间）；`problems` 必须为空；已存在的目标文件夹必须逐个在 `grouped.append` 里同意追加（或改名 / 改日期）。任何一项不满足都不创建任何文件夹。

## 备份对比（界面需要知道的行为）

- 对比范围是**当前存储位置**下的全部文件（含其它项目文件夹、手动复制进去的文件），不跨别的位置。应用启动、换根目录后在后台建 / 对账索引，不阻塞启动。
- 卡分析（`analyze_card`）完成后后端自动分类；索引状态或内容变化、拷贝结束后自动重新分类。结果有变化发 `classification-changed`，界面用 `get_classification` 重新取。`analyze_card` 重新开始、拔卡、换根目录、改设置时旧结果立即丢掉（不发事件），此时 `status` 为 `none`。
- 分类六种，顺序固定：`backed_up`、`suspect_unverified`、`suspect_differs`、`culled`、`copied_before`、`new`。`copied_before` 是「以前拷过，电脑上现在找不到」：本来会算新素材，但当前存储位置下有一条身份一致（相对路径、大小、修改时间、快速指纹）的拷贝记录；索引没准备好或被取消时不下这个结论。它**没有备份**，清卡时按新素材对待。**「已备份」只是显示结论，与清卡资格无关**（见「拷贝范围、完整核实与清卡」）。分类结果带版本号 `revision`。
- `complete = false` 时必须让用户看到原因（`incomplete`）。此时没匹配上的一律算新素材，可以照常拷贝。索引库出错、根目录不可用、根目录在素材卡上时，结果里没有任何肯定结论。

## 拷贝范围、完整核实与清卡（界面需要知道的行为）

- **「已备份」是显示结论，「可清除」是另一回事。** 卡上一个素材能清除只有两种情形：本次插卡里**实际读出卡和本地两侧完整内容、哈希一致**（本次拷贝并校验通过，或完整核实通过），且那个本地文件此刻还在、没动过、不是卡上的东西；或「备份过、已在选片中删除」且用户为这次清卡**单独勾选**。靠续传日志沿用的条目（`already_verified` / 强身份卡的 `resumed`）本次没读过两侧，要核实后才算。
- **拷贝范围**（`start_copy` 的 `scope`）：界面默认 `new_only`。疑似、「删过的」和「以前拷过的」默认不拷，分别用 `include_suspect` / `include_culled` / `include_copied_before` 加入；「以前拷过的」要醒目列出数量和原因，因此没有东西可拷时要说清楚为什么。`new_only` 开始时必须带用户看到的分类版本号（单文件夹模式用 `ClassificationDto.revision`，分组模式用 `GroupingViewDto.class_revision`）；版本号对不上、或因「备份过」而排除的文件匹配到的本地文件已经不在，拒绝开始。没有新素材时返回错误 `copy.no_new_files` 的文字，不创建任何文件夹。`scope` 省略等于全部素材。
- **按拍摄日期**：`scope.dates` 是选中的日期（`null` 或省略为全部），和 `mode` 叠加。日期列表用 `GroupingViewDto.days`（和分组同一套换算：显示时区 + 相机校正；整套读不到拍摄时间的用文件修改时间；RAW + JPG 不拆开），它不受 `scope` 影响，始终是整张卡的。开始时选中的日期不在列表里（时区或校正刚改过）返回 `copy.scope.dates_stale` 的文字，一天都没选返回 `copy.scope.no_dates`，还没分析完返回 `copy.scope.dates_not_ready`，没有要拷的返回 `copy.no_files_on_days`。没选中的按本次不拷对待，清卡规则不变。换卡、重插后回到全选。
- **分组与范围**：`get_grouping` / `grouping_op` / `get_group_shots` 要传同一个 `scope`；分组只包含要拷的文件（日期、间隔提示、默认日期都只看它们），没有要拷文件的分组不出现，数量记在 `TotalsDto.out_of_scope_files`。分类结果变了（`classification-changed`）要重新取分组视图。
- **暂停、继续、取消**：`pause_copy` 只是请求，数据块边界上真的停下时才有 `import-event` 的 `paused`。暂停期间照样占着任务位置，会定期确认卡还在，速度、剩余时间和已用时间不算暂停的时间；直接关程序等同中断，下次续传。取消会**永久删除**这次任务写进电脑的文件，所以界面要先 `pause_copy`，用 `preview_cancel_copy` 问清数量，用户确认后才 `cancel_copy`；反悔时如果本来在跑就 `resume_copy`。
- **取消删什么**：只删这个任务自己新建的文件（含半截临时文件，和同一任务以前中断时写下的）以及它新建且已空的文件夹。任务开始前就在的、内容相同跳过的、写完后又变过的、卡上原片不在或对不上的、卡拔了的，一律保留并列在 `DiscardDto.kept`。删除前先作废拷贝记录，取消掉的文件不会被当成 `copied_before`。任务已经做完（进入收尾）时取消会被拒绝，什么都不删。
- **完整核实**是后台任务（`start_verify`），和拷贝、清卡共用一个任务位置。进度经 `verify-progress`，结束发 `verify-finished`；可取消，已通过的保留。结束后分类显示会跟着修正（通过的显示「已备份」，读出内容不同的降为「疑似（内容不一致）」）。
- **清卡确认框**打开时调 `prepare_clear`；删除模式下 `verify.ready` 且 `verify.pending_files > 0` 时自动调一次 `start_verify(cardKey, false)`，结束后重新预检；格式化不自动核实（要完整读卡和本地两侧，很慢），切到格式化时停掉自动发起的那次，用户想要更准的数量可以自己点核实。`verify.ready` 变为 true 前原因还不准，分类读完后要重新预检。开始清卡时把确认框显示的数量放进 `expected` 带回；返回 `clear.refused.changed_since_preview` 时重新预检、清空勾选，让用户重新确认。
- 清卡资格按**整张卡**判断。最近一次拷贝任务有失败（`clear.refused.not_verified`）或没跑完（`clear.refused.copy_incomplete`）时不能删除素材文件；这次插卡没有开过拷贝任务时，核实完成即可清卡。
- **快速格式化的备份状态只提示、不阻止**（R7.2，用户决定）：没有确认备份的素材（含拷贝失败、没拷完、选片删掉的）合计在 `breakdown.unbacked`，原因在 `breakdown.kept`。`unbacked.files > 0` 时界面要写明数量并要求勾选，`start_clear` 传 `unbackedAcknowledged = true`；没勾选返回 `clear.refused.unbacked_ack_required`。它和 `extra_warning` 的 `acknowledged` 是两个独立的确认。换卡、系统盘、存储位置在卡上、任务进行中等照样 `allowed = false`，勾选不放行。

## 存储位置与预设（界面需要知道的行为）

- **存储位置**现在是一个「选择」：一个预设，或用户直接选的文件夹（`set_default_root`）。它此刻的状态是 `connected` / `not_connected` / `unconfirmed`（`StorageDto.current`）。**只有 `connected` 能开始拷贝**；其它状态下后端拒绝（错误文字对应 `storage.refused.*`），不写任何东西，也不会改用别的位置。界面应禁用开始按钮并显示原因。
- 开始拷贝前后端当场重新解析并核对盘的身份，不看轮询缓存。**存储位置不存在时软件从不创建它**（`target.root_missing`），只建项目文件夹这一层。
- 认盘：记下过卷 GUID 的只认相同 GUID（换盘符后按现在的挂载点拼路径）；GUID 相同但序列号等对不上算 `unconfirmed`；没有 GUID 的要序列号非 0 且卷标、文件系统、容量都相同；序列号 0 又没有 GUID 一律 `unconfirmed`。别的盘占了同一盘符（即使有同名文件夹）是 `not_connected`。直接选的文件夹按路径使用、不跟着盘符走，但那个路径换了盘同样拒绝（重新选择一次即可）。
- 状态由后端按卡检测同样的间隔轮询，有变化发 `storage-changed`（剩余空间变化约 100 MB 以上才算变化），接上后自动恢复。界面打开下拉时调 `get_storage` 取最新值。
- 下拉里 `state != connected` 的预设置灰不可选；`select_storage_preset` 对它们也会拒绝。
- 预设的增、改名、删立即生效（不属于设置页「保存」），**只改快捷方式，不碰硬盘**。删掉正在用的预设时，当前位置变成同一个文件夹的直接选择。
- 当前位置接不上时备份索引关闭（释放对那块盘的目录监视），`index_status` 返回 `unavailable`，备份对比的不完整原因是 `class.incomplete.root_unavailable`。连接着的时候索引占着盘上的目录句柄，系统「安全删除硬件」可能提示占用——换到别的位置即释放。
- `InitDto.default_root` / `SettingsDto.default_root` 是当前选择显示用的路径（预设为上次看到的路径）。`save_settings` 提交的 `default_root` 和当前显示值相同表示「没改位置」（预设保持为预设），不同才改成直接选的这个路径。设置页没改过根目录时，保存前应重新取一次当前值带回。

## 选片：浏览与缩略图（界面需要知道的行为）

- 软件分「拷卡」「选片」两个栏目；切换只在前端，后台任务和打开的文件夹都不受影响。选片里常驻任务进度条（用已有的 `import-*`、`verify-*`、`clear-*` 事件）；任务出错要马上提示并在「拷卡」栏目按钮上挂徽标。选片时插卡只提示、不跳转。
- **选片根目录**（`StorageDto.cull`）默认跟随拷卡；在选片里选过预设或文件夹后独立，`follow_copy_root` 改回跟随。选片的任何操作都不改拷卡的当前位置。只有 `connected` 能浏览。根目录换了或断开时后端关掉打开的文件夹（`cull-closed`，原因 `root`）并放开对原盘的监视和缓存任务；随后的 `storage-changed` 里能看到新状态。
- 选片命令里的 `path` 一律是**相对选片根目录**、`/` 分隔的路径，空串是根。带 `..`、盘符、反斜杠的拒绝。
- `open_folder` 马上返回已列出的文件（最多花约 0.25 秒列目录）；`complete=false` 时其余的随 `cull-listing`（`added`）分批到达。拍摄信息在后台读，随 `cull-listing`（`info`）补上。目录有变化（约 1 秒内）发 `cull-listing`（`changed`）和 `cull-tree-changed`。事件可能早于命令返回，按 `generation` 对上号。
- `request` 是界面递增的打开请求号：比后端见过的旧的请求会被拒绝（先点的文件夹后到时用）。
- 列表里在一个打开的文件夹内**按 `path` 认文件**；`id` 只用来取缩略图，文件内容（大小或修改时间）变了会换新号。`entries` 的顺序是先按所在子文件夹、再按名称；**显示顺序由界面决定**（默认按拍摄时间，见下节）。
- `.xmp` 不单独列出，挂在所属文件的 `sidecars` 里（`照片.扩展名.xmp` → 该文件；`照片.xmp` → 同名 RAW，其次 JPEG、视频、其它）；找不到对应文件的只计数（`orphan_sidecars`）。其它一切文件都列出，打不开的带 `problem`。本软件的临时文件（`.cardcopy-part`、`.cardcopy-tmp`）和 `.cardcopy`、回收站等目录不显示；链接和联接点不跟进。
- **缩略图**走自定义协议：Windows 上地址是 `http://thumb.localhost/<id>?t=256|512|0`（用 `convertFileSrc(id, 'thumb')` 拼；`api.thumbUrl`）。`t=0` 是文件头部内嵌的小图（占位用，很快）。成功 200 `image/jpeg`；生成不了 415（正文是原因代码，同时该条目的 `problem` 会通过 `cull-listing` 补上）；号已经无效或请求被取消 404。只认当前打开的文件夹里的号。CSP 在 `img-src` 里放开这个来源。同一个协议也给全屏预览供图，见下节。
- 界面滚动时用 `set_visible` 上报看得见的号（从上到下）和前后两屏的号；后端按这个顺序生成和读取，滚过去的任务丢掉。拷贝 / 核实进行中缩略图生成只用一个线程。
- 素材卡上的文件夹可以浏览（只读），但后端不挂目录监视，磁盘变化不会自动反映；要弹出或清这张卡时后端先关掉它（`cull-closed`，原因 `card`）。清卡进行中不能打开卡上的文件夹。

## 选片：视图、排序、筛选与全屏预览（界面需要知道的行为）

- **已有标记**（只读）随拍摄信息一起在后台读，放在 `CullEntryDto.rating / rejected / label / label_color`。来源：JPEG 看内嵌 XMP；RAW 看旁边的 `.xmp`（优先 `主文件名.xmp`），里面没有评级再看 RAW 内嵌的 XMP；视频只看 `.xmp`；都没有 XMP 评级时取 EXIF `Rating`（只认大于 0）。`xmp:Rating = -1` 是「拒绝」。别的程序改了、删了 `.xmp`，对应文件随 `cull-listing` 更新（`id` 不变）。
- **排序和筛选在前端内存里算**（`app/ui/sort.js`、`filter.js`，纯函数）。排序字段：`capture`（默认）/ `name` / `mtime` / `size` / `type` / `rating`，可升降序；规则的参照实现在 `core/src/browse/sort.rs`，两边要一起改。`capture` 用 `taken_ms`；还没读到信息的先用 `mtime_ms`；读过但没有时间的总在最后。拒绝的评级按 -1。
- 筛选类别：`type`、`stars`（具体星级、`0` 未打星、「N 星及以上」）、`label`、`reject`、`camera`、`date`、`shape`、`iso`、`aperture`、`focal`、`lens`。同类并集、异类交集。每个选项旁的数量是「其它类的条件都满足且属于它」的个数。生效时顶部有提示条和「清除筛选」。**列表里只有可见的文件，被筛掉的同时从选择里去掉**（以后的批量操作直接用 `grid.selected` 就只作用于看得见且选中的）。筛选条件换文件夹时清掉、不记到下次。
- 查看方式：`grid` / `list`（详细信息，点表头排序）/ `loupe`（大图 + 底部缩略图条）。查看方式、排序、信息面板和筛选面板的开关记在 `CullStateDto`。显示时区或相机校正改了，打开着的文件夹随 `cull-listing`（`info`）重发时间。
- **全屏预览**：空格 / 双击（列表里的格子或大图视图的大图）进入，空格 / Esc 退出；← → 按当前列表的顺序翻页，两端停住。进出不改选择和滚动位置。进入时调 `set_fullscreen(true)`。焦点在输入框、下拉框里或有对话框时快捷键不响应。
- **全屏的图**走 `thumb` 协议：`?t=screen&e=<屏幕长边物理像素>` 是适应屏幕的预览（长边不超过 `e`，限制在 640–4096，已转正，缓存在缩略图缓存里）；`?t=orig` 是 100% 用的图（JPEG 给原文件字节；RAW 按来源链）。拼地址用 `api.viewUrl`。进入和翻页时先调 `viewer_focus`（当前和前后各两张的号，当前在最前），再让页面加载并 `decode()` 这几张。不在最新关注范围里、还没开始做的请求回 404。
- **100%** 是图片一个像素对屏幕一个像素（CSS 尺寸 = 自然尺寸 ÷ `devicePixelRatio`）。切到 100% 前调 `full_source` 拿来源；`note_code` 非空时必须在画面上标出来（`viewer.note.paired_jpeg` 带 `{name}`、`viewer.note.limited`）。RAW 来源链：够大（长边 ≥ 传感器长边 60%）的内嵌预览 → 同名 JPEG → 系统解码器（WIC）→ 手头最大的一张并标注有限。
- **视频**走 Tauri 资源协议：`video_source` 返回完整路径，**同时只对这一个文件开放**资源协议（配置里 `assetProtocol.scope` 为空），页面用 `convertFileSrc(path)` 作 `<video>` 地址。只对打开着的文件夹里的视频有效。进入即播放，点画面暂停 / 继续。放不了时显示原因和「用系统播放器打开」（`open_externally`）。CSP 的 `media-src` 为此放开了资源协议。
- 打开的文件夹被关掉（`cull-closed`、换文件夹）时界面要先退出全屏、去掉 `<video>` 的地址。

## 选片：打标（界面需要知道的行为）

- 快捷键（Bridge 式）：`1`–`5` / `Ctrl+1`–`Ctrl+5` 打星，`0` / `Ctrl+0` 清除星级，`Ctrl+,` / `Ctrl+.` 减 / 加一星，`6`–`9`（含 Ctrl）依次红 / 黄 / 绿 / 蓝（选中的全是这个颜色时取消），紫色在右键菜单，`X` / `Alt+Delete` 切换拒绝，`Ctrl+Z` 撤销，`Ctrl+Shift+Z` 重做。网格、列表、大图和全屏都有效；焦点在输入框、下拉框里或有对话框时不响应；按住不放不连发。规则在 `ui/mark-rules.js`（纯函数）。
- **作用对象**：全屏里是正在看的这张；列表里是 `grid.selected`（只含看得见的，R11.7）。
- **写进文件的颜色标签一律是 `Red` / `Yellow` / `Green` / `Blue` / `Purple`**，和界面语言无关。「拒绝」写成 `xmp:Rating = -1`（顶掉星级）。
- **先显示、后确认**：按键后界面立即改画面（盖一层「保存中」），再调 `set_marks`。每个文件写完发一个 `mark-status`。**收到 `saved` 之前不能显示成已保存**；`failed` 时撤掉盖上的值、显示事件里带的文件真实值（`marks` 为空表示读不到，退回原来显示的），并明确提示原因（R12.14）。格子上有「保存中 / 未保存」小标记，底栏和全屏顶栏有状态行。
- **筛选视图里打标后焦点文件不再符合条件时停到它后面那一张**，不回开头（网格与全屏）。
- **写保护**：拷贝 / 核实中的目标和素材卡上的文件一律不写，原因在回执的 `skipped` 里或随 `failed` 事件给出（`writelock.*`）。
- **DNG**：用户没回答过时，只要这批里有 DNG，`set_marks` 回 `needs_dng_consent`、**整批什么都不写**。界面弹确认框说明 Lightroom Classic 读不到 DNG 的 sidecar；同意或拒绝都调 `set_dng_choice` 记住，再把同一批重发一次（拒绝时 DNG 进 `skipped`，代码 `mark.error.dng_declined`）；取消则什么都不做、不记。设置页可改（`SettingsDto.dng_sidecar`）。含 DNG 的文件不做「先显示」。
- **撤销 / 重做**在后端记账，按下指令的顺序排在同一个写入队列里；只算真正改过磁盘（或视频记录）的操作。撤销按写之前 XMP 里的原文恢复。关掉软件后撤销记录不保留。
- 视频的标记只存软件自己的记录（Lightroom 看不到）。RAW 写旁边的 `.xmp`，JPEG 写进文件内部。改写自己打开着的文件时 `CullEntryDto.id` 不变。

## 选片：失焦筛查（界面需要知道的行为，第二轮 P11，试验性）

- **只在用户发起时分析**（`start_focus`），范围由界面给号：当前文件夹全部、当前筛选结果或看得见并选中的；可只分析 JPEG 或只分析 RAW（RAW 用最大的内嵌预览）。视频和其它文件不参与。后台进行，`focus-progress` 带进度、预计剩余时间和这一批的结果，`focus-finished` 结束；`cancel_focus` 取消。**取消后已分析完的保留**，再开始时已分析过的跳过（除非 `force`）。同一时间只有一次分析；换文件夹、换根目录、要弹出或清卡时自动取消（`reason = folder`）。拷贝 / 核实进行中只用一个后台优先级的线程。
- 分析只读照片，结果存数据目录的缓存（按路径 + 大小 + 修改时间 + 算法版本认）。本软件打标改写 JPEG 时结果跟着改挂（画面没变），`CullEntryDto.id` 也不变；外部改了内容号会换，那张就算没分析。界面按**列表号**存结果。
- **严格程度在界面里算**：结果只有分数 `score`（越小越糊）和无法判断的原因 `unsure`；`thresholds` 给出严格程度 0 / 50 / 100 的分数阈值，中间按对数线性换算（`ui/focus-rules.js` 的 `threshold`，与后端 `cardcopy_core::focus::threshold` 一致）。`score < 阈值` 为疑似失焦；`unsure` 非空时永远是「无法判断」，调到多严都不变。调严格程度**不调用后端、不重新分析**（R15.4）。
- **保留**：`K`（再按取消）或右键菜单，作用于全屏里正在看的或看得见并选中的照片（视频忽略），调 `set_focus_keep`。只记在数据目录（不写进照片，和星级分开），按完整路径或「文件名 + 拍摄时间 + 机型」认（换盘符、文件夹改名后仍认得）。打过星（1–5）或带颜色标签的照片**也算保留**（R15.13）；「拒绝」不算。
- **一键删除**（`preview_focus_delete` → 确认框 → `delete_focus`）：范围是现在看得见的（R11.7；面板里选「选中的」时是看得见并选中的）。后端用现读的结果、标记和保留重算，只删「疑似失焦 ∧ 没保留 ∧ 没打星 / 标签」的；同一次拍摄（同目录同主文件名）的另一个文件保留了或打过星的也不删；无法判断、没分析的永远不删。删除本身和 `delete_files` 完全一样（回收站、配对选项默认不勾、写保护、日志）。确认之后结果或标记变了就整批拒绝。保留标记读不出来时整批拒绝（`focus_state.keep_error` 不为空时界面禁用一键删除）。
- 界面必须标明「试验性」，不宣称准确度（准确度没有用真实样张验证）。

## 命令

### `analyze_card`

参数：`cardKey`、`force`（布尔）。开始后台分析，立即返回。这次插卡已分析过或正在分析时什么都不做；`force` 为真时重新分析。卡不在列表里时报错。

### `cancel_analysis`

参数：`cardKey`。取消正在进行的分析（结束时 `analysis-finished` 的 `status` 为 `cancelled`）。

### `get_grouping`

参数：`cardKey`、`unknownPolicy`。返回 [`GroupingDto`](#dto-groupingdto)。生成视图时从卡上读分界处的缩略图（后端缓存）。

另有可省略参数 `scope`（[`ScopeInput`](#dto-scopeinput)，不需要 `revision`）。

### `grouping_op`

参数：`cardKey`、`op`（[`GroupOpInput`](#dto-groupopinput)）、`unknownPolicy`。执行一个分组操作并返回新的 `GroupingDto`；操作不合法时报错，分组保持原样。

另有可省略参数 `scope`（[`ScopeInput`](#dto-scopeinput)，不需要 `revision`）。

### `get_group_shots`

参数：`cardKey`、`group`（分组 id）。返回这一组全部拍摄组（`ShotDto[]`，按时间），用来调整分界点。

另有可省略参数 `scope`（[`ScopeInput`](#dto-scopeinput)，不需要 `revision`）。

### `set_display_tz`

参数：`timezone`（`null` 跟随电脑，或 `+08:00` 这样的偏移）。存配置并让已分析的分组按新时间重新建议。

### `set_camera_offset`

参数：`cardKey`、`camera`（`CameraDto.key`）、`minutes`（整数，负数调早，0 取消）。认得出的相机存配置，以后的卡上同一台相机沿用；认不出的（`remembered = false`）只在本次分析内有效。

### `index_status`

参数：无。返回 [`IndexStatusDto`](#dto-indexstatusdto)。进度和状态变化另发 `index-status` 事件。

### `cancel_index`

参数：无。取消正在进行的索引准备或对账；做过的部分保留，状态变为 `cancelled`。

### `resume_index`

参数：无。取消后接着做。下次启动程序也会自动接着做。

### `get_classification`

参数：`cardKey`。返回 [`ClassificationDto`](#dto-classificationdto)。

### `get_class_files`

参数：`cardKey`、`category`（五种分类代码之一）、`offset`、`limit`（1–1000）。返回 [`ClassFilesDto`](#dto-classfilesdto)。还没有结果时报错。

### `init_state`

参数：无。返回 [`InitDto`](#dto-initdto)。

### `recent_logs`

参数：无。返回 `LogDto[]`（缓冲中的最近 1000 条；先订阅 `log` 事件再调用，按 `seq` 去重）。

### `pick_folder`

参数：`title`（对话框标题）。返回所选文件夹路径字符串，取消时返回 `null`。

### `set_default_root`

参数：`path`。直接选一个文件夹作存储位置（须为绝对路径），返回规范化后的路径。文件夹现在存在时记下它所在盘的身份；之后同一路径换了盘会拒绝写入，重新调用本命令即接受现在的盘。

### `get_storage`

参数：无。当场查一遍当前位置和全部预设，返回 [`StorageDto`](#dto-storagedto)（有变化同时发 `storage-changed`）。

### `select_storage_preset`

参数：`id`。切换到这个预设，返回 `StorageDto`。现在不是 `connected` 的预设返回错误。

### `add_storage_preset`

参数：`name`、`path`（现在存在的文件夹）。记下它所在盘的身份和盘内相对路径，返回 `StorageDto`。不改变当前选择。名称不能为空、超过 60 字符或与已有预设重名。

### `rename_storage_preset`

参数：`id`、`name`。改名，返回 `StorageDto`。

### `delete_storage_preset`

参数：`id`。删除预设（只删快捷方式，不碰硬盘），返回 `StorageDto`。界面要先说明这一点并二次确认。

### `add_virtual_card`

参数：`path`。把一个文件夹当作素材卡加入列表，返回 [`CardDto`](#dto-carddto)。同一文件夹不能重复添加。

### `remove_virtual_card`

参数：`key`。从列表移除文件夹来源（不删任何文件）。它的会话随之结束，清卡资格作废。无返回值。

### `add_manual_card`

参数：`path`（盘符或卡上的文件夹）。返回 [`ManualAddDto`](#dto-manualadddto)。可移动卷或非系统卷根目录会记住指纹；固定盘 / 系统盘上的文件夹只作一次性来源。

### `get_settings`

参数：无。返回 [`SettingsDto`](#dto-settingsdto)。

### `set_language`

参数：`language`（`"en"` 或 `"zh"`）。先存进配置（重启后仍是这个语言），再让后端立即改用新语言；返回新的语言代码字符串。不支持的值返回错误文字（当前语言），配置不变。成功后发一次 `cards-changed`（卡列表里的 `matched_by` 按新语言重发）。前端切换自己的文字后应重新取需要显示后端文字的数据（如 `get_settings` 里默认规则的名称）。

### `save_settings`

参数：`settings`（[`SettingsInput`](#dto-settingsinput)）。校验通过才保存，返回新的 `SettingsDto`；失败返回多行错误文字。

### `save_folder_template`

参数：`template`（[`FolderTemplateDto`](#dto-foldertemplatedto)）。按 `id` 新增或替换这一个结构模板，立即写进配置，返回新的 `SettingsDto`。其他设置不动，已读的拍摄信息和备份对比不作废。名称为空或重复、文件夹名无效时返回错误文字，不保存。

### `forget_known_card`

参数：`serial`（数字，`KnownCardDto.serial_raw`）、`label`。返回新的 `SettingsDto`。

### `preview_target`

参数：`project`、`date`（`YYYY-MM-DD`）。返回 [`PreviewDto`](#dto-previewdto)。不创建任何东西。

### `start_copy`

参数：`cardKey`、`project`、`date`、`append`（布尔，同名项目文件夹已存在时是否追加）、`unknownPolicy`（可省略：`copy`（默认）或 `skip`，见「项目文件夹与软件记录」）、`grouped`（可省略：[`GroupedCopyInput`](#dto-groupedcopyinput)）、`scope`（可省略：[`ScopeInput`](#dto-scopeinput)，省略为全部素材）、`structure`（可省略：[`StructureInput`](#dto-structureinput)，省略时用设置里的 `layout`；见「项目文件夹结构」）。带 `grouped` 时按后端保存的分组拷进多个文件夹，忽略 `project`、`date`、`append`；后端先重新扫描卡核对，通过后返回（见「拍摄时间与分组」）。立即返回；进度经 `import-event`（覆盖整个任务），结束发 `import-finished`。已有任务时拒绝。开始前后端会先刷新一次卡列表。

### `scan_preview`

参数：`cardKey`。扫描整张卡（只读），返回 [`ScanPreviewDto`](#dto-scanpreviewdto)。界面在选中的卡变化、文件数变化、设置保存后调用；扫描完成前不应允许开始拷贝（用户要先看到认不出的文件）。

### `list_sessions`

参数：无。返回 [`SessionSummaryDto`](#dto-sessionsummarydto)`[]`，最新的在前。

### `reveal_manifest`

参数：`sessionId`（`ReportDto.session_id` 或 `SessionSummaryDto.session_id`）。打开资源管理器并选中这次拷贝的校验清单文件。找不到时返回错误文字。

### `reveal_copy_folder`

参数：`sessionId`（同 `reveal_manifest`）。打开资源管理器并选中这次拷贝写进的项目文件夹（分成多个时选中第一个）。只认拷贝记录里的路径。

### `pause_copy`

参数：无。请求暂停当前拷贝；真的停下时发 `import-event` 的 `paused`。没有拷贝或已进入收尾时返回错误文字。

### `resume_copy`

参数：无。继续。没有拷贝、已进入收尾或已经取消时返回错误文字。

### `preview_cancel_copy`

参数：无。返回 [`CancelPreviewDto`](#dto-cancelpreviewdto)：现在取消会删多少。已请求暂停时先等它停下（最多 5 秒），所以要先调 `pause_copy`，数字才不会再变。

### `cancel_copy`

参数：无。取消当前拷贝，并删掉它写进电脑的文件（见「拷贝范围、完整核实与清卡」）。立即返回；删除进度经 `import-event`（阶段 `discarding`），结束发 `import-finished`（`cancelled = true`，结果在 `discard`）。没有拷贝或已进入收尾时返回错误文字，什么都不删。

### `prepare_clear`

参数：`cardKey`（为 `null` 时指最近一次拷贝的那张卡）、`mode`（`delete` 删除素材文件 / `format` 快速格式化）、`includeCulled`（是否勾选了「选片里删掉的也清掉」；只用于删除模式，格式化时忽略，它们计入 `unbacked`）。返回 [`ClearPreviewDto`](#dto-clearpreviewdto)。不修改任何东西。护栏拒绝不是错误：返回 `allowed = false` 和 `reason_code`。会重新扫描整张卡、查本地副本的元数据。

### `start_clear`

参数：`cardKey`、`mode`、`includeCulled`、`acknowledged`（有 `extra_warning` 时必须为 `true`）、`unbackedAcknowledged`（格式化且 `breakdown.unbacked.files > 0` 时必须为 `true`）、`expected`（确认框显示的数量，[`ClearExpectation`](#dto-clearexpectation)；和现在算出来的不一样时拒绝 `clear.refused.changed_since_preview`）。重新做全部检查后在后台执行（执行前和删每个文件前都再确认本地副本还在）；删除模式发 `clear-progress`，结束发 `clear-finished`。被拒绝时错误值是 [`ClearErrorDto`](#dto-clearerrordto)。执行前（确认之后）后端还会再核对一次，核对不过时通过 `clear-finished` 的 `error` / `error_code` 报告。

### `start_verify`

参数：`cardKey`、`retry`（连以前没通过的也重新读）。完整核实这张卡上「有可比对的本地文件、本次插卡还没确认过」的素材：卡和本地两侧都绕过缓存完整读取。立即返回；进度经 `verify-progress`，结束发 `verify-finished`。没有要核实的也会发 `verify-finished`。已有任务、素材信息或备份对比还没读完时拒绝。

### `cancel_verify`

参数：无。取消正在进行的核实（不影响拷贝）。

### `get_verify`

参数：`cardKey`。返回这张卡这次插卡最近一次核实任务的 [`VerifyDto`](#dto-verifydto)。

### `eject_card`

参数：`key`。安全弹出一张真实卡。任务进行中拒绝。

### `select_cull_preset`

参数：`id`。选片切换到这个预设（只影响选片），返回 `StorageDto`。不是 `connected` 的拒绝。

### `set_cull_root`

参数：`path`（完整路径，现在存在的文件夹）。选片改看这个文件夹（只影响选片），返回 `StorageDto`。

### `follow_copy_root`

参数：无。选片重新跟随拷卡的存储位置，返回 `StorageDto`。

### `list_subdirs`

参数：`path`（相对选片根目录）。返回直接子文件夹 [`SubDirDto`](#dto-subdirdto)`[]`，按名称排序。根目录没连接时报错。

### `open_folder`

参数：`path`、`includeSub`（是否一起列出子文件夹里的文件）、`request`（递增的请求号）。关掉之前打开的文件夹，打开这一个，返回 [`CullFolderDto`](#dto-cullfolderdto)。

### `close_folder`

参数：无。关掉打开的文件夹（放开监视，取消缩略图任务）。

### `viewer_focus`

参数：`generation`、`ids`（号数组，正在看的在最前，后面是要预取的）、`edge`（屏幕长边物理像素）。代号过期时忽略。后端按顺序生成没缓存的屏幕档预览（最多 5 张；拷贝、核实进行中只做前 2 张），范围外还没开始的丢掉。

### `full_source`

参数：`id`。准备 100% 图并返回 [`FullSourceDto`](#dto-fullsourcedto)；随后 `?t=orig` 取到的就是这张。调系统解码器时可能要几秒。失败返回原因文字。

### `video_source`

参数：`id`（打开着的文件夹里的视频）。返回完整路径，并对这一个文件开放资源协议。别的类型、别的文件拒绝。

### `open_externally`

参数：`id`（打开着的文件夹里的视频）。用系统默认程序打开。别的类型拒绝（页面不能借它打开别的东西）。

### `set_marks`

参数：`generation`（打开着的文件夹的代号）、`items`（[`MarkItemInput`](#dto-markiteminput)[]）。返回 [`MarkAckDto`](#dto-markackdto)。只认打开着的文件夹里的号；代号不是当前的返回错误。只负责排队，结果看 `mark-status`。

### `undo_marks`

参数：无。撤销最近一次打标，返回 `MarkAckDto`（`accepted` 是涉及的文件）；没有可撤销的时 `op` 为空。

### `redo_marks`

参数：无。重做最近一次撤销掉的打标，返回同上。

### `set_dng_choice`

参数：`choice`：`ask` / `allow` / `deny`。记住用户对「给 DNG 打标要写 sidecar」的回答。

### `preview_delete`

参数：`generation`、`ids`（列表号：看得见且选中的，R11.7）、`includePairs`（连带删同一次拍摄的 RAW / JPEG，默认 `false`）。返回 [`DeletePreviewDto`](#dto-deletepreviewdto)。只读；不能删时在 `refused` 里说明（整批拒绝，0 个会被删）。

### `delete_files`

参数：`generation`、`ids`、`includePairs`、`expected`（[`DeleteExpectation`](#dto-deleteexpectation)，确认框里的数量）。移到系统回收站，返回 [`DeleteResultDto`](#dto-deleteresultdto)。**整批拒绝时命令以 [`DeleteRefusalDto`](#dto-deleterefusaldto) 失败，一个都没删。** 服务层从头重算清单（数量或 `expected.token` 对应的逐文件身份和预览时不同即以 `delete.refused.changed_since_preview` 拒绝）、重查写保护和回收站，每个文件动手前再比一次文件编号和元数据变化时间。删成后马上重新分类。

### `preview_sync`

参数：`generation`、`request`（[`SyncRequestInput`](#dto-syncrequestinput)）。返回 [`SyncPreviewDto`](#dto-syncpreviewdto)。只读。

### `apply_sync`

参数：`generation`、`request`、`overwrite`（选择覆盖的冲突目标 `path`）、`token`（预览给的）。不冲突的加上选了覆盖的排进打标队列，整次是一步撤销。返回和 `set_marks` 一样的 [`MarkAckDto`](#dto-markackdto)（含 DNG 提问）；之后每个文件发 `mark-status`。预览之后内容变了则拒绝。

### `focus_state`

参数：`generation`。返回 [`FocusStateDto`](#dto-focusstatedto)：打开着的文件夹里已有的分析结果（只含现在还有效的）、标了保留的路径、三个阈值、这个文件夹正在分析时的进度。打开的文件夹换了时报错。

### `start_focus`

参数：`generation`、`request`（[`FocusStartInput`](#dto-focusstartinput)）。开始后台分析，立即返回 [`FocusStartDto`](#dto-focusstartdto)；`queued = 0` 时没有要分析的、不会有事件。已有一次分析在进行时报错（`focus.refused.busy`）。

### `cancel_focus`

参数：无。取消正在进行的分析（已分析完的保留）。之后会收到 `cancelled = true`、`reason = user` 的 `focus-finished`。

### `set_focus_keep`

参数：`generation`、`ids`（列表号）、`keep`（布尔：标上 / 去掉保留）。只处理 JPEG / RAW；返回 [`FocusKeepDto`](#dto-focuskeepdto)。只写数据目录的记录。

### `preview_focus_delete`

参数：`generation`、`ids`（范围：看得见的或看得见并选中的列表号）、`strictness`（0–100）、`includePairs`。返回 [`FocusDeletePreviewDto`](#dto-focusdeletepreviewdto)。只读。

### `delete_focus`

参数：`generation`、`ids`、`strictness`、`includePairs`、`candidates`（预览给的 `candidates`，原样带回）、`expected`（[`DeleteExpectation`](#dto-deleteexpectation)，预览里 `delete` 的数量和 `token`）。现算要删的和 `candidates` 不同即以 `focus.refused.changed_since_preview` 拒绝；否则走 `delete_files` 的流程，返回 [`DeleteResultDto`](#dto-deleteresultdto)，整批拒绝时以 [`DeleteRefusalDto`](#dto-deleterefusaldto) 失败。

### `set_fullscreen`

参数：`on`（布尔）。全屏预览时让窗口铺满屏幕。

### `set_visible`

参数：`generation`、`visible`（号数组，从上到下）、`prefetch`（号数组）。代号过期时忽略。

### `get_ui_state`

参数：无。返回上次的 [`CullStateDto`](#dto-cullstatedto)。记下的文件夹属于别的根目录时 `folder` 为空串、`expanded` 为空。

### `save_ui_state`

参数：`state`（`CullStateDto`）。记住界面状态（写在数据目录 `state\ui-state.json`）。

### `thumb_cache_status`

参数：无。返回 [`ThumbCacheDto`](#dto-thumbcachedto)。

### `set_thumb_cache_limit`

参数：`limitMb`（50–102400）。改上限并立即按「最久没用过」淘汰超出部分，返回 `ThumbCacheDto`。

### `clear_thumb_cache`

参数：无。删除全部缩略图缓存（只删缓存自己命名的文件），返回 `ThumbCacheDto`。

### `is_write_locked`

参数：`path`（相对选片根目录）。返回 [`WriteLockDto`](#dto-writelockdto)：拷贝 / 核实中的目标文件夹和素材卡上的位置不能改。本阶段界面还没有任何写操作；后端内部的同一查询是 `AppService::write_lock`（完整路径）。

## 事件

| 事件 | 载荷 | 说明 |
|---|---|---|
| `cards-changed` | `CardDto[]` | 完整的卡列表。插拔、换介质、统计完成、弱身份状态变化时发送 |
| `log` | `LogDto` | 实时日志 |
| `import-event` | `ImportEventDto` | 拷贝阶段、进度、单个文件失败 |
| `import-finished` | `FinishedDto` | 拷贝任务结束 |
| `clear-progress` | `ClearProgressDto` | 删除模式的进度 |
| `clear-finished` | `ClearFinishedDto` | 清卡结束 |
| `verify-progress` | `VerifyDto` | 完整核实进度（最多每 100 ms 一次） |
| `verify-finished` | `VerifyDto` | 完整核实结束 |
| `analysis-progress` | `{ card_key, done, total }` | 读取拍摄信息的进度（文件数） |
| `analysis-finished` | `{ card_key, status, error }` | 分析结束；`status` 为 `ready` / `failed` / `cancelled`，之后用 `get_grouping` 取结果 |
| `classification-changed` | `{ card_key }` | 这张卡的备份对比结果变了，用 `get_classification` 取 |
| `index-status` | `IndexStatusDto` | 备份索引的状态和进度（准备期间约每 200 毫秒一次） |
| `storage-changed` | `StorageDto` | 存储位置或某个预设的状态、路径、剩余空间有变化 |
| `cull-listing` | `CullListingEvent` | 打开的文件夹：后台续列、磁盘变化、拍摄信息补齐 |
| `cull-tree-changed` | `CullTreeEvent` | 这些目录里可能多了或少了文件夹，已展开的要重读 |
| `cull-closed` | `CullClosedEvent` | 打开的文件夹被关掉了 |
| `mark-status` | `MarkStatusEvent` | 一个文件的打标写入结束了（成功或失败） |
| `focus-progress` | `FocusProgressEvent` | 失焦分析又完成了一批（第一张完成时马上发一次，之后约每 250 毫秒或每 24 张） |
| `focus-finished` | `FocusFinishedEvent` | 失焦分析结束（做完、出错或取消） |

## 数据结构

### DTO `InitDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `version` | 字符串 | 软件版本 |
| `default_root` | 字符串或空 | 当前存储位置的显示路径；空表示首次运行需要选择 |
| `storage` | [`StorageDto`](#dto-storagedto) | 当前存储位置和预设的状态 |
| `layout` | 字符串 | `preserve_structure` / `flat` |
| `hash_algorithm` | 字符串 | `blake3` / `xxh3` / `sha256` |
| `today` | 字符串 | `YYYY-MM-DD` |
| `cards` | `CardDto[]` | 当前卡列表 |
| `job_running` | 布尔 | 是否有拷贝或清卡任务（完整核实不算，用 `get_verify` 查） |
| `copy` | [`CopyJobDto`](#dto-copyjobdto) 或空 | 正在进行的拷贝；界面重新加载时从这里恢复专注视图 |
| `language` | 字符串 | `en`（默认）/ `zh` |
| `config_file` | 字符串 | 配置文件路径 |
| `log_dir` | 字符串 | 日志目录 |

### DTO `CardDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `key` | 字符串 | 卡在列表里的标识（根目录 + 指纹）。**不能**用来判断是不是同一次插卡 |
| `kind` | 字符串 | `volume`（真实卷）/ `virtual`（文件夹来源） |
| `root` | 字符串 | 盘符根目录或文件夹路径 |
| `label` | 字符串 | 卷标，可能为空 |
| `serial` | 字符串或空 | `XXXX-XXXX`；文件夹来源为空 |
| `fs_type` | 字符串或空 | 文件系统 |
| `drive_kind` | 字符串或空 | `removable` / `fixed` / `remote` / `cdrom` / `ramdisk` / `unknown` |
| `total_bytes` | 数字或空 | 容量 |
| `used_bytes` | 数字或空 | 已用 |
| `matched_by` | 字符串数组 | 识别依据（当前语言：「已登记的卡」「手动指定」、内置规则的默认名称会翻译，用户起的规则名原样） |
| `identity_weak` | 布尔 | 没有唯一序列号，可能与其它卡混淆 |
| `identity_weak_reason` | 字符串或空 | `zero_serial`（序列号 0000-0000）/ `duplicate_serial`（另有已挂载磁盘同序列号）/ `ambiguous_known`（匹配多条已登记的卡） |
| `card_session_id` | 数字或空 | 本次插卡的卡会话号 |
| `file_count` | 数字或空 | 素材文件数；空表示还在统计 |
| `files_bytes` | 数字或空 | 素材总大小 |
| `stats_error` | 字符串或空 | 统计失败原因 |

### DTO `LogDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `seq` | 数字 | 递增序号 |
| `time` | 字符串 | `HH:MM:SS` |
| `level` | 字符串 | `DEBUG` / `INFO` / `WARN` / `ERROR` |
| `message` | 字符串 | 内容 |

### DTO `RuleDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `name` | 字符串 | 规则名称。内置规则没改过名时按当前语言显示（中文或英文默认名都认作默认名）；用户起的名字原样显示。保存时原样传回即可 |
| `path` | 字符串 | 卷根目录下的相对路径 |
| `enabled` | 布尔 | 是否启用 |

### DTO `KnownCardDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `serial` | 字符串 | 显示用 `XXXX-XXXX` |
| `serial_raw` | 数字 | 移除时传回 |
| `label` | 字符串 | 卷标 |
| `added_at` | 字符串 | RFC 3339 |

### DTO `SettingsDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `default_root` | 字符串或空 | 存储位置 |
| `layout` | 字符串 | 目录布局 |
| `hash_algorithm` | 字符串 | 哈希算法 |
| `detection_rules` | `RuleDto[]` | 识别规则 |
| `default_rules` | `RuleDto[]` | 默认规则（「恢复默认」用） |
| `management_rules` | `ManagementRuleDto[]` | 不拷贝的相机管理文件规则 |
| `default_management_rules` | `ManagementRuleDto[]` | 默认的管理规则（「恢复默认」用） |
| `known_cards` | `KnownCardDto[]` | 已登记的卡 |
| `dng_sidecar` | string | DNG 打标的选择：`ask`（第一次时问）/ `allow` / `deny` |
| `language` | 字符串 | 界面语言：`en`（默认）/ `zh`；用 `set_language` 修改（`save_settings` 不改它） |
| `folder_templates` | [`FolderTemplateDto`](#dto-foldertemplatedto)`[]` | 项目文件夹的结构模板 |
| `default_template` | 字符串 | 默认模板的 `id`；空串表示不用模板，按 `layout` |

### DTO `SettingsInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `default_root` | 字符串或空 | 存储位置 |
| `layout` | 字符串 | 目录布局 |
| `hash_algorithm` | 字符串 | 哈希算法 |
| `detection_rules` | `RuleDto[]` | 识别规则 |
| `management_rules` | `ManagementRuleDto[]` 或省略 | 相机管理文件规则；省略时保持不变 |
| `dng_sidecar` | string? | 同上；省略时保持原有选择 |
| `folder_templates` | [`FolderTemplateDto`](#dto-foldertemplatedto)`[]` 或省略 | 省略时保持不变；名称为空或重复、文件夹名无效时不保存 |
| `default_template` | 字符串或省略 | 省略时保持不变；空串为不用模板 |

### DTO `FolderTemplateDto`

文件夹都是相对项目文件夹的路径（`/` 分隔），空串是项目文件夹本身。

| 字段 | 类型 | 含义 |
|---|---|---|
| `id` | 字符串 | 界面生成，不重复 |
| `name` | 字符串 | 模板名称 |
| `folders` | 字符串数组 | 每次都建的子文件夹 |
| `raw` | 字符串 | RAW 进哪个文件夹 |
| `jpeg` | 字符串 | JPEG（JPG）进哪个文件夹 |
| `heif` | 字符串 | HEIF（HEIC、HIF）进哪个文件夹 |
| `mov` | 字符串 | MOV 进哪个文件夹 |
| `mp4` | 字符串 | MP4、M4V 进哪个文件夹 |
| `video` | 字符串 | 其他视频格式（MTS、MXF、AVI 等）进哪个文件夹 |
| `audio` | 字符串 | 单独的录音进哪个文件夹；照片的录音备注是附属文件，跟着照片 |
| `other` | 字符串 | 其余文件进哪个文件夹 |
| `by_camera` | 字符串 | 有多台相机时：`none` 不区分 / `outer` 相机 / 类型 / `inner` 类型 / 相机 |

### DTO `StructureInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `mode` | 字符串 | `flat` / `preserve_structure` / `custom` |
| `folders` | 字符串数组 | 没有文件进去也要建的子文件夹（只用于 `custom`） |
| `routes` | [`RouteInput`](#dto-routeinput)`[]` | 只用于 `custom`：每类来源的去处 |

### DTO `RouteInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `camera` | 字符串或省略 | 相机 `key`；省略为不限 |
| `date` | 字符串或省略 | `YYYY-MM-DD`；省略为不限 |
| `kind` | 字符串或省略 | `raw` / `jpeg` / `heif` / `mov` / `mp4` / `video` / `audio` / `other`；省略为不限 |
| `folder` | 字符串 | 去处；空串是项目文件夹 |

### DTO `ManagementRuleDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `pattern` | 字符串 | 相对卡根的路径，`/` 分隔；结尾 `/` 表示整个目录；段内 `*` 通配。任何一段都不能只有通配符 |
| `reason_key` | 字符串 | `fuji_database` / `nikon_dsc` / `dpof_misc` / `sony_avf_info` / `canon_msc` / `sony_settings` / `custom`；认不出的按 `custom` |
| `enabled` | 布尔 | 是否启用 |
| `reason` | 字符串 | 说明（当前语言）；提交时可省略 |
| `verified` | 布尔或空 | 内置规则是否在真实卡上见过（`false` 时界面标「未经真实卡验证」）；自定义或改过路径的为空 |

### DTO `ManualAddDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `card_key` | 字符串 | 列表中这张卡的 `key` |
| `remembered` | 布尔 | 是否作为整张卡记住了指纹 |
| `newly_remembered` | 布尔 | 本次新登记 |
| `fixed_disk` | 布尔 | 系统报告为固定磁盘，需额外提醒 |
| `message` | 字符串 | 给用户看的说明 |

### DTO `PreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `ok` | 布尔 | 输入是否有效 |
| `path` | 字符串或空 | 目标项目文件夹完整路径 |
| `folder_name` | 字符串或空 | 文件夹名 |
| `exists` | 布尔 | 同名文件夹已存在 |
| `error` | 字符串或空 | 无效原因 |

### DTO `ImportEventDto`

按 `kind` 区分五种：

| `kind` | 字段 | 含义 |
|---|---|---|
| `started` | `job`（[`CopyJobDto`](#dto-copyjobdto)） | 计划定好了，最先到达；带来源卡和目标文件夹 |
| `phase` | `phase` | `scanning` / `copying` / `verifying` / `finishing`；取消时为 `discarding`（正在删除） |
| `progress` | `phase`、`files_done`、`files_total`、`bytes_done`、`bytes_total`、`current_file`、`current_dest`、`bytes_per_sec`、`eta_secs`、`elapsed_secs` | 进度快照（最多每 100 ms 一次）。`current_dest` 是当前文件在电脑上的完整路径（还没定时为空），`elapsed_secs` 是整个任务的已用时间（不含暂停）。弱身份卡续传时，`scanning` 阶段也会发进度（重读卡上文件核对内容） |
| `file_failed` | `source`、`reason` | 某个文件失败 |
| `paused` | `paused`（布尔） | 真的停下了 / 又开始了 |

### DTO `FailureDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `target` | 数字 | 在 `ReportDto.targets` 中的下标 |
| `source` | 字符串 | 卡上相对路径 |
| `dest` | 字符串或空 | 目标相对路径 |
| `reason` | 字符串 | 失败原因 |

### DTO `TargetReportDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path` | 字符串 | 项目文件夹 |
| `files` | 数字 | 计划拷进这个文件夹的文件数 |
| `bytes` | 数字 | 对应字节数 |
| `verified_files` | 数字 | 校验通过数 |
| `failed` | 数字 | 失败数 |
| `file_list` | 字符串[] | 进了这个文件夹的文件（相对该文件夹），按路径排序 |

### DTO `ExcludedDto`

本次没有拷贝的一项。

| 字段 | 类型 | 含义 |
|---|---|---|
| `source` | 字符串 | 卡上相对路径；目录以 `/` 结尾 |
| `category` | 字符串 | `management` / `system` / `unknown_skipped`（用户选择不拷认不出的文件） / `group_skipped`（分组时设为本次不拷） |
| `reason_code` | 字符串 | 见「不拷贝原因代码」 |
| `reason` | 字符串 | 给用户看的原因 |
| `size` | 数字 | 字节数（目录和链接为 0） |

### DTO `ScanPreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `card_key` | 字符串 | 扫描的是哪张卡 |
| `card_session_id` | 数字或空 | 扫描时的卡会话号 |
| `media` | `ScanCategoryDto` | 素材（一定拷贝） |
| `management` | `ScanCategoryDto` | 相机管理文件（不拷贝） |
| `system` | `ScanCategoryDto` | 系统项和符号链接（不拷贝） |
| `unknown` | `ScanCategoryDto` | 不认识的文件（默认拷贝，可选不拷） |

### DTO `ScanCategoryDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `count` | 数字 | 项数 |
| `bytes` | 数字 | 总字节 |
| `files` | `ScanFileDto[]` | 全部清单（按路径排序）。素材清单可能很长，界面一般只显示数量 |

### DTO `ScanFileDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `source` | 字符串 | 卡上相对路径 |
| `size` | 数字 | 字节数 |
| `reason_code` | 字符串或空 | 不拷贝的原因代码（只有管理文件和系统项有） |
| `reason` | 字符串或空 | 给用户看的原因 |

### DTO `SessionSummaryDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `session_id` | 字符串 | 记录号 |
| `started_at` | 字符串 | RFC 3339 |
| `status` | 字符串 | `verified` / `verify_failed` |
| `targets` | 字符串数组 | 当时写入的项目文件夹 |
| `files` | 数字 | 文件数 |
| `bytes` | 数字 | 字节数 |
| `card_root` | 字符串 | 来源盘符或文件夹 |
| `card_label` | 字符串 | 卷标 |
| `card_serial` | 字符串或空 | 序列号 |

### DTO `ReportDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `session_id` | 字符串 | 本次拷贝的记录号（`reveal_manifest` 用） |
| `project_dir` | 字符串 | 第一个项目文件夹 |
| `targets` | `TargetReportDto[]` | 本次写入的全部项目文件夹及各自结果 |
| `excluded` | `ExcludedDto[]` | 本次没有拷贝的项及原因 |
| `manifest_path` | 字符串 | 校验清单文件（在软件数据目录里） |
| `all_verified` | 布尔 | 校验是否 100% 通过 |
| `source_files` | 数字 | 源文件数 |
| `source_bytes` | 数字 | 源总字节 |
| `verified_files` | 数字 | 校验通过数 |
| `verified_bytes` | 数字 | 校验通过字节 |
| `copied` | 数字 | 本次拷贝 |
| `skipped_identical` | 数字 | 目标已有相同文件 |
| `resumed` | 数字 | 续传 |
| `already_verified` | 数字 | 此前已校验 |
| `failures` | `FailureDto[]` | 失败清单 |
| `card_session_id` | 数字或空 | 这次拷贝属于哪一次插卡 |

### DTO `FinishedDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `completed` | 布尔 | 流程走完（是否通过看 `report.all_verified`） |
| `cancelled` | 布尔 | 用户取消 |
| `error` | 字符串或空 | 整体中止原因 |
| `error_code` | 字符串或空 | 中止原因代码，见「稳定代码」 |
| `report` | `ReportDto` 或空 | 拷贝结果 |
| `discard` | [`DiscardDto`](#dto-discarddto) 或空 | 用户取消时删除的结果 |

### DTO `CopyJobDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `card_key`、`card_root`、`card_label` | 字符串 | 来源卡 |
| `targets` | [`CopyTargetDto`](#dto-copytargetdto)`[]` | 拷到哪些文件夹 |
| `files`、`bytes` | 数字 | 计划总数 |
| `paused` | 布尔 | 已请求暂停 |
| `cancelling` | 布尔 | 用户已确认取消，正在停下或删除 |
| `failed_files` | 数字 | 到现在失败了几个 |
| `phase` | 字符串或空 | 最近一个 `phase` 事件的阶段 |
| `progress` | `ImportEventDto` 或空 | 最近一个 `progress` 事件 |

### DTO `CopyTargetDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path` | 字符串 | 项目文件夹 |
| `files`、`bytes` | 数字 | 拷进这个文件夹的数量和大小 |

### DTO `CancelPreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `files`、`bytes` | 数字 | 会从电脑上删掉的文件（半截临时文件不计，但也会删） |
| `earlier_files` | 数字 | 其中同一任务上次中断前拷的 |

### DTO `DiscardDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `deleted_files`、`deleted_bytes` | 数字 | 删掉的 |
| `already_gone` | 数字 | 已经不在了、不用删的 |
| `removed_folders` | 数字 | 删掉的空文件夹 |
| `kept` | [`KeptCopyDto`](#dto-keptcopydto)`[]` | 没有删的，要列给用户 |

### DTO `KeptCopyDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path` | 字符串 | 电脑上的完整路径 |
| `source` | 字符串 | 卡上相对路径；半截临时文件为空串 |
| `size` | 数字 | 字节数 |
| `code` | 字符串 | `discard.kept.*`：`destination_gone`、`changed`、`not_plain`、`on_card`、`unidentifiable`、`card_gone`、`original_differs`、`records_failed`、`delete_failed` |
| `reason` | 字符串 | 给用户看的原因 |

### DTO `UnconfirmedDto`

卡上一个不能清除（或和确认过的内容对不上）的文件。保留原因（`kind`，也用于 `KeptDto.kind`）：`added`（不在本次确认过的清单里）、`changed`（确认后被改动）、`missing`（卡上找不到）、`local_gone`（本地副本不在或改动过）、`copy_failed`、`new`（新素材没拷）、`suspect_unverified`、`suspect_differs`、`not_verified`（还没完整核实）、`verify_failed`、`group_skipped`、`unknown_skipped`（这两种是用户主动不拷，核实不能推翻）、`culled`（删过的，没勾选）。

| 字段 | 类型 | 含义 |
|---|---|---|
| `source` | 字符串 | 卡上相对路径 |
| `kind` | 字符串 | 见下面「保留原因」 |
| `reason` | 字符串 | 给用户看的说明 |

### DTO `ClearErrorDto`

清卡被拒绝的结构化原因（`start_clear` 的错误值）。

| 字段 | 类型 | 含义 |
|---|---|---|
| `code` | 字符串 | 稳定代码 |
| `message` | 字符串 | 完整原因（对不上清单时含前 20 个路径） |
| `summary` | 字符串 | 不含文件列表的原因：界面另外用 `unconfirmed` 列出文件时显示它 |
| `unconfirmed_count` | 数字 | 对不上清单的文件总数 |
| `unconfirmed` | `UnconfirmedDto[]` | 其中前 20 个 |

### DTO `ClearPreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `mode` | 字符串 | `delete` / `format` |
| `allowed` | 布尔 | 安全检查通过 |
| `reason` | 字符串或空 | 完整拒绝原因 |
| `reason_summary` | 字符串或空 | 不含文件列表的拒绝原因 |
| `reason_code` | 字符串或空 | 拒绝代码 |
| `unconfirmed_count` | 数字 | 没有确认备份的文件总数：删除模式保留，格式化一并清掉 |
| `unconfirmed` | `UnconfirmedDto[]` | 前 20 个 |
| `kind` | 字符串或空 | `volume` / `virtual` |
| `root` | 字符串或空 | 盘符或文件夹 |
| `label` | 字符串或空 | 卷标 |
| `serial` | 字符串或空 | 序列号 |
| `fs_type` | 字符串或空 | 文件系统 |
| `capacity` | 数字或空 | 容量 |
| `file_count` | 数字 | 将清除的文件数 |
| `total_bytes` | 数字 | 将清除的大小 |
| `extra_warning` | 字符串或空 | 非空时要求用户勾选确认 |
| `identity_weak` | 布尔 | 弱身份卡：执行前会重读部分卡上文件 |
| `card_key` | 字符串或空 | 说的是哪张卡 |
| `breakdown` | [`ClearBreakdownDto`](#dto-clearbreakdowndto) 或空 | 各类数量（护栏就没通过时为空）。拒绝时也有 |
| `verify` | [`ClearVerifyDto`](#dto-clearverifydto) 或空 | 还能做多少完整核实 |

### DTO `ClearBreakdownDto`

清卡确认框的数量（R7.5）。`CountDto` 都是 `{ files, bytes }`。

| 字段 | 含义 |
|---|---|
| `clear` | 本次会清除的素材 |
| `copied` | 其中本次插卡里拷贝并校验通过的 |
| `verified` | 其中之前备份、本次完整核实过的 |
| `culled` | 卡上「备份过、已在选片中删除」的 |
| `culled_included` | 是否勾选、算进清除范围 |
| `culled_note_code`、`culled_note` | 单独确认时必须显示的说明（`clear.culled.no_local_copy`） |
| `kept` | 没有确认备份的，按原因（`KeptDto`）：删除模式保留，格式化一并清掉 |
| `unbacked` | 格式化会清掉、但没有确认备份的合计（`kept` 之和）；删除模式为 0 |
| `missing` | 本次确认过、卡上找不到的文件数 |
| `management` | 相机管理文件（删除模式保留，格式化清掉，不阻止清卡） |

### DTO `CountDto`

| 字段 | 含义 |
|---|---|
| `files`、`bytes` | 文件数、字节数 |

### DTO `KeptDto`

| 字段 | 含义 |
|---|---|
| `kind`、`reason` | 原因代码和文字 |
| `files`、`bytes` | 这类有多少 |

### DTO `ClearVerifyDto`

| 字段 | 含义 |
|---|---|
| `ready` | 素材信息和备份对比已读完，可以核实 |
| `pending_files`、`pending_bytes` | 还没试过、可以核实的 |
| `retry_files` | 试过没通过、可以手动重试的 |

### DTO `ClearExpectation`

前端传入。

| 字段 | 含义 |
|---|---|
| `clear_files`、`clear_bytes` | 确认框里「将清除」的素材 |
| `copied_files`、`verified_files` | 其中两类 |
| `culled_files` | 勾选了才非 0 |
| `unbacked_files`、`unbacked_bytes` | `breakdown.unbacked` |

### DTO `ScopeInput`

前端传入的拷贝范围。

| 字段 | 含义 |
|---|---|
| `mode` | `new_only` / `all` |
| `include_suspect`、`include_culled`、`include_copied_before` | 疑似的、删过的、以前拷过现在找不到的是否也拷（默认否） |
| `dates` | 选中的拍摄日期 `YYYY-MM-DD` 数组；`null` 或省略为全部日期 |
| `revision` | 开始 `new_only` 拷贝时必须带的分类版本号 |

### DTO `VerifyDto`

| 字段 | 含义 |
|---|---|
| `card_key` | 卡 |
| `status` | `none` / `running` / `done` / `cancelled` / `failed` |
| `error` | 整个任务失败的原因（拔卡等） |
| `files_done`、`files_total` | 文件进度 |
| `bytes_done`、`bytes_total` | 字节进度（卡和本地两侧合计） |
| `current_file` | 正在读的卡上文件 |
| `confirmed` | 通过的文件数 |
| `failed` | 没通过的（`VerifyFailureDto`） |
| `card_bytes_read`、`local_bytes_read` | 实际从卡上、本地读到的字节数 |

### DTO `VerifyFailureDto`

| 字段 | 含义 |
|---|---|
| `source` | 卡上相对路径 |
| `reason_code`、`reason` | 原因（见「完整核实没通过的代码」） |
| `detail` | 相关本地路径或系统错误，可空 |

### DTO `ClearProgressDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `done` | 数字 | 已处理 |
| `total` | 数字 | 总数 |

### DTO `SkippedDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `source` | 字符串 | 卡上相对路径 |
| `reason` | 字符串 | 原因 |

### DTO `ClearFinishedDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `mode` | 字符串 | `delete` / `format` |
| `ok` | 布尔 | 全部成功（跳过和保留不算失败） |
| `error` | 字符串或空 | 被拒绝或中止的完整原因 |
| `error_summary` | 字符串或空 | 不含文件列表的原因 |
| `error_code` | 字符串或空 | 稳定代码 |
| `unconfirmed_count` | 数字 | 执行前被拒绝时，对不上清单的文件总数 |
| `unconfirmed` | `UnconfirmedDto[]` | 其中前 20 个 |
| `kept` | `SkippedDto[]` | 删除模式：不在校验清单里而保留的文件（全部） |
| `card_key` | 字符串 | 清的是哪张卡 |
| `root` | 字符串 | 盘符或文件夹 |
| `deleted` | 数字 | 删除数 |
| `deleted_bytes` | 数字 | 删除字节 |
| `skipped` | `SkippedDto[]` | 清单内但出于安全原因跳过的文件 |
| `failed` | `SkippedDto[]` | 删除失败 |
| `new_serial` | 字符串或空 | 格式化后的新序列号 |
| `fingerprint_updated` | 布尔 | 记住的卡指纹已更新 |
| `can_eject` | 布尔 | 可以安全弹出 |

### DTO `GroupingDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `card_key` | 字符串 | 卡 |
| `status` | 字符串 | `none`（还没分析或已作废） / `running` / `ready` / `failed` / `cancelled` |
| `error` | 字符串? | `failed` 时的原因 |
| `done`、`total` | 数字 | `running` 时的进度（文件数） |
| `view` | `GroupingViewDto`? | 只有 `ready` 时有 |

### DTO `GroupingViewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `revision` | 数字 | 分组版本号，开始拷贝时带上 |
| `timezone` | `TimezoneDto` | 分组用的显示时区 |
| `cameras` | `CameraDto[]` | 各相机的时间范围 |
| `groups` | `GroupDto[]` | 分组，按时间排序（里面的文件全部被跳过的不列出） |
| `unknown_time` | `ShotDto[]` | 读不到拍摄时间的拍摄组（不论分到了哪里） |
| `skipped_shots` | `ShotDto[]` | 有时间、但单独设为本次不拷的拍摄组 |
| `totals` | `TotalsDto` | 文件总数核对 |
| `problems` | `ProblemDto[]` | 非空时不能开始拷贝 |
| `days` | [`DayDto`](#dto-daydto)`[]` | 卡上素材的拍摄日期，按日期排序；不受 `scope` 影响 |
| `main_day` | 字符串? | 主要拍摄日 `YYYY-MM-DD`；没有任何可读时间时为 `null` |
| `day_count` | 数字 | 素材跨了几天 |
| `class_revision` | 数字或空 | 「仅新素材」时分组依据的分类版本号，开始时放进 `scope.revision` |
| `scope_pending` | 布尔 | 选了仅新素材但备份对比还没出来：显示的是全部文件，不能开始 |
| `structure` | [`StructureViewDto`](#dto-structureviewdto) | 要拷的素材按相机、日期、类型分开的清单 |

### DTO `StructureViewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `cameras` | [`StructureCameraDto`](#dto-structurecameradto)`[]` | 卡上的相机 |
| `sources` | [`StructureSourceDto`](#dto-structuresourcedto)`[]` | 每类来源的数量 |

### DTO `StructureCameraDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `key` | 字符串 | 与 `CameraDto.key` 相同；认不出的是 `unknown` |
| `label` | 字符串 | 相机名称；认不出时为空串 |
| `folder` | 字符串或空 | 建议的文件夹名，如 `Fuji`；同品牌多台时带型号；认不出的为 `null` |

### DTO `StructureSourceDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `camera` | 字符串 | 相机 `key` |
| `date` | 字符串 | 拍摄日期，与 `DayDto.date` 相同的换算 |
| `kind` | 字符串 | `raw` / `jpeg` / `heif` / `mov` / `mp4` / `video` / `audio` / `other` |
| `files` | 数字 | 要拷的文件数 |
| `bytes` | 数字 | 要拷的字节数 |
| `grouped_files` | 数字 | 其中属于会拷的分组的文件数（「多个项目」用） |
| `grouped_bytes` | 数字 | 同上，字节数 |

### DTO `DayDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `date` | 字符串 | `YYYY-MM-DD` |
| `files`、`bytes` | 数字 | 这天的文件（选了「本次不拷」的不认识文件不算） |
| `by_modified` | 数字 | 其中读不到拍摄时间、按文件修改时间算的 |
| `categories` | [`DayCategoryDto`](#dto-daycategorydto)`[]` | 按备份对比分类的数量；还没有分类结果时为空 |

### DTO `DayCategoryDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `code` | 字符串 | 与 `CategoryDto.code` 相同 |
| `files`、`bytes` | 数字 | 数量和大小 |

### DTO `TimezoneDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `setting` | 字符串? | 固定偏移；`null` 表示跟随电脑 |
| `offset` | 字符串 | 显示时区当前的偏移，如 `-06:00`（跟随电脑时历史时刻按各自的夏令时规则换算） |

### DTO `CameraDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `key` | 字符串 | 相机键（厂商、型号、机身序列号）；认不出时为 `unknown` |
| `label` | 字符串 | 显示名；认不出时为空串 |
| `files` | 数字 | 这台相机的文件数 |
| `first`、`last` | 字符串? | 换算并校正后的最早、最晚时间 |
| `with_offset`、`without_offset`、`without_time` | 数字 | 带时区信息 / 不带时区信息 / 读不到时间的文件数 |
| `offset_minutes` | 数字 | 当前校正（分钟） |
| `remembered` | 布尔 | 校正是否会记住 |

### DTO `GroupDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `id` | 数字 | 分组 id（改时间设置、重置后会换） |
| `name` | 字符串 | 项目名称（用户输入的原文） |
| `date` | 字符串? | 实际使用的日期 |
| `date_is_default` | 布尔 | 日期是否为组内最早拍摄日（用户没改过） |
| `skip` | 布尔 | 整组本次不拷 |
| `start`、`end` | 字符串? | 时间范围 |
| `cameras` | 字符串[] | 相机显示名 |
| `shots`、`files`、`bytes` | 数字 | 拍摄组数、文件数、字节数 |
| `folder_name`、`path` | 字符串? | 目标文件夹名与完整路径（名称为空或没设根目录时为 `null`） |
| `exists` | 布尔 | 目标文件夹已存在（需要用户同意追加或改名） |
| `problem` | 字符串? | 这一组不能开始的原因 |
| `near_previous_minutes` | 数字? | 与上一组相隔不到 3 小时时的分钟数（可能是跨午夜的同一场活动） |
| `first_thumbs`、`last_thumbs` | `ThumbDto[]` | 开头、结尾各最多 3 个拍摄组（组很小时 `last_thumbs` 不与开头重复） |
| `gaps` | `GapDto[]` | 组内 ≥3 小时的间隔（可能是不同项目） |

### DTO `GapDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `shot_id` | 数字 | 在这个拍摄组之前拆分 |
| `minutes` | 数字 | 间隔分钟数 |
| `before`、`after` | `ThumbDto[]` | 间隔前后各最多 2 个拍摄组 |

### DTO `ThumbDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `shot_id` | 数字 | 拍摄组 |
| `name` | 字符串 | 代表文件名 |
| `time` | 字符串? | 拍摄时间 |
| `kind` | 字符串 | `photo` / `video` / `other` |
| `data` | 字符串? | `data:image/jpeg;base64,…`（相机内嵌的约 160 px 缩略图）；没有时为 `null` |
| `orientation` | 数字 | EXIF 方向 1–8（缩略图本身没有旋转） |

### DTO `ShotDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `shot_id` | 数字 | 拍摄组 |
| `names` | 字符串[] | 成员文件名 |
| `dir` | 字符串 | 卡上目录 |
| `files`、`bytes` | 数字 | 文件数、字节数 |
| `time` | 字符串? | 拍摄时间；读不到为 `null` |
| `reason` | 字符串? | 读不到时间的原因（给用户看） |
| `slot` | 字符串 | `group` / `skip` / `unassigned` |
| `group_id` | 数字? | `slot = group` 时的分组 |

### DTO `TotalsDto`

`card_files = copy_files + skipped_files + ignored_files + unassigned_files + out_of_scope_files`。

| 字段 | 类型 | 含义 |
|---|---|---|
| `card_files`、`card_bytes` | 数字 | 卡上默认会拷贝的文件（素材 + 不认识的） |
| `copy_files`、`copy_bytes` | 数字 | 会拷贝的 |
| `skipped_files` | 数字 | 用户设为本次不拷（整组或单个拍摄组） |
| `ignored_files` | 数字 | 按「认不出的文件本次不拷」跳过 |
| `unassigned_files` | 数字 | 时间未知、还没指定去处 |
| `out_of_scope_files`、`out_of_scope_bytes` | 数字 | 「仅新素材」时不在范围里的 |

### DTO `ProblemDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `group_id` | 数字? | 有问题的分组；整体问题为 `null` |
| `code` | 字符串 | 见「分组问题代码」 |
| `message` | 字符串 | 给用户看的原因 |

### DTO `GroupOpInput`

前端传入，`op` 字段区分操作：

| `op` | 其它字段 | 含义 |
|---|---|---|
| `merge` | `groups`（id 数组，≥2） | 合并成其中最早的一组，沿用它的（或第一个非空）名称 |
| `split` | `group`、`shot` | 从该拍摄组开始（含）拆成新组；不能是组里第一个 |
| `rename` | `group`、`name` | 项目名称 |
| `set_date` | `group`、`date`（`null` 恢复默认） | 日期 |
| `set_skip` | `group`、`skip` | 整组本次不拷 |
| `move` | `shots`、`to`（`group` / `new_group` / `skip` / `unassigned`）、`group` | 移动拍摄组；`unassigned` 只适用于时间未知的 |
| `reset` | — | 丢掉修改，重新按日期建议 |

### DTO `GroupedCopyInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `revision` | 数字 | 用户确认时看到的 `GroupingViewDto.revision` |
| `append` | 数字[] | 同意「追加到已有文件夹」的分组 id |

### DTO `IndexStatusDto`

也是 `index-status` 事件的内容。

| 字段 | 含义 |
|---|---|
| `state` | `none`（没设根目录）/ `opening` / `preparing` / `ready` / `cancelled` / `unavailable`（根目录不存在、访问不到，或当前存储位置不是已连接）/ `error` |
| `root` | 存储位置；`none` 时为空 |
| `files` | 索引里现在的文件数 |
| `pending_folders` | 排队等着查看的文件夹数（首次准备时总数未知，只能给这个） |
| `first_run` | 首次准备还没有完整做完过（否则 `preparing` 是启动对账） |
| `unreadable_folders` | 列不出来的文件夹数 |
| `error` | `state = error` 时的原因 |

### DTO `ClassificationDto`

| 字段 | 含义 |
|---|---|
| `card_key` | 卡 |
| `status` | `none`（还没有分类：分析没完成或结果刚丢掉）/ `running`（第一次还没算完）/ `ready` |
| `refreshing` | 有结果，同时正在重新计算 |
| `root` | 对比的存储位置；没设置为空 |
| `complete` | 结果是否完整 |
| `incomplete` | 不完整的原因（[`IncompleteDto`](#dto-incompletedto)） |
| `total_files`、`total_bytes` | 参与对比的卡上文件（默认会拷贝的全部文件） |
| `categories` | 固定五项（[`CategoryDto`](#dto-categorydto)），没有结果时为空 |
| `revision` | 结果版本号，结论每变一次换更大的值 |

### DTO `IncompleteDto`

| 字段 | 含义 |
|---|---|
| `code` | 见「备份对比代码」 |
| `message` | 当前语言的说明 |
| `detail` | 附加信息（错误原文或个数），可空 |

### DTO `CategoryDto`

| 字段 | 含义 |
|---|---|
| `code` | 分类代码；界面名称取前端语言键 `class.category.<code>` |
| `files`、`bytes` | 数量和大小 |
| `folders` | 这一类匹配到的全部本地文件夹（[`MatchFolderDto`](#dto-matchfolderdto)）；`new`、`culled`、`copied_before` 为空 |

### DTO `MatchFolderDto`

| 字段 | 含义 |
|---|---|
| `path` | 本地文件夹完整路径 |
| `files` | 这一类里有多少个卡上文件在这里有匹配（一个文件有多份副本时各文件夹都计） |

### DTO `ClassFilesDto`

| 字段 | 含义 |
|---|---|
| `total` | 这一类的文件总数 |
| `offset` | 本页起点 |
| `files` | [`ClassFileDto`](#dto-classfiledto) 列表 |

### DTO `ClassFileDto`

| 字段 | 含义 |
|---|---|
| `rel` | 卡上相对路径 |
| `size` | 大小 |
| `reason_code` | 归到这一类的原因代码（见「备份对比代码」） |
| `reason` | 当前语言的说明 |
| `matches` | 匹配到的全部本地文件完整路径，有拷贝记录对上的排在前面 |

### DTO `StorageDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `current` | [`RootStatusDto`](#dto-rootstatusdto) 或空 | 现在选的存储位置；还没选过为空 |
| `presets` | [`PresetDto`](#dto-presetdto)`[]` | 全部预设，按添加顺序 |
| `cull` | [`CullRootDto`](#dto-cullrootdto) | 选片栏目的根目录 |

### DTO `RootStatusDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `kind` | 字符串 | `preset` / `custom`（直接选的文件夹） |
| `preset_id` | 字符串或空 | 是预设时的 id |
| `name` | 字符串 | 预设名；直接选的文件夹就是它的路径 |
| `path` | 字符串 | 已连接时是现在的路径，否则是上次看到的路径 |
| `state` | 字符串 | `connected` / `not_connected` / `unconfirmed` |
| `reason_code`、`reason` | 字符串或空 | 不是已连接的原因（见「存储位置代码」） |
| `free_bytes` | 数字或空 | 剩余空间；只有已连接时有 |

### DTO `PresetDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `id`、`name` | 字符串 | 预设 |
| `path` | 字符串 | 同 `RootStatusDto.path` |
| `state`、`reason_code`、`reason`、`free_bytes` | | 同 `RootStatusDto` |
| `selected` | 布尔 | 现在选的就是它 |

### DTO `CullRootDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `current` | `RootStatusDto` 或空 | 选片现在的根目录 |
| `follows_copy` | 布尔 | 跟随拷卡（没单独选过） |

### DTO `SubDirDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `name` | 字符串 | 文件夹名 |
| `path` | 字符串 | 相对选片根目录 |
| `has_children` | 布尔 | 里面还有文件夹 |

### DTO `CullEntryDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `id` | 数字 | 取缩略图用的号 |
| `path` | 字符串 | 相对打开的文件夹 |
| `name` | 字符串 | 文件名 |
| `kind` | 字符串 | `jpeg` / `raw` / `video` / `other` |
| `size`、`mtime_ms` | 数字 | 大小、修改时间（毫秒） |
| `sidecars` | 字符串数组 | 挂在它上面的 `.xmp` 文件名 |
| `info_ready` | 布尔 | 拍摄信息读过了 |
| `taken`、`taken_ms` | 字符串、数字或空 | 换算到显示时区的拍摄时间；排序用的时刻（含按相机的校正） |
| `camera` | 字符串或空 | 相机型号 |
| `width`、`height` | 数字或空 | 转正后看到的像素尺寸；RAW 是传感器尺寸 |
| `shape` | 字符串或空 | `landscape` / `portrait` / `square` |
| `lens` | 字符串或空 | 镜头 |
| `focal_length`、`f_number` | 数字或空 | 焦距（毫米）、光圈 |
| `exposure` | 字符串或空 | 快门时间（秒），如 `1/150`、`2.5` |
| `iso` | 数字或空 | ISO |
| `rating` | 数字或空 | 星级 1–5 |
| `rejected` | 布尔 | 已拒绝（此时没有星级） |
| `label` | 字符串或空 | 颜色标签原文 |
| `label_color` | 字符串或空 | 认得出颜色时是 `red` / `yellow` / `green` / `blue` / `purple` |
| `duration_ms` | 数字或空 | 视频时长 |
| `problem` | 字符串或空 | 打不开的原因代码（见「选片代码」，语言文件里有同名键） |
| `thumb_cached` | 布尔 | 缩略图已在缓存（不用先取占位小图） |
| `pair` | 字符串或空 | 同一次拍摄的 RAW / JPEG（第二轮 P10，R13.9）：配对文件的 `path`；没有可靠配对为空。规则见「删除与标记同步」 |

### DTO `CullFolderDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | 数字 | 这次打开的代号 |
| `path`、`full_path` | 字符串 | 打开的文件夹：相对路径、完整路径（只用于显示） |
| `entries` | `CullEntryDto[]` | 已列出的文件 |
| `complete` | 布尔 | 是否列完了 |
| `orphan_sidecars` | 数字 | 没有对应照片的 `.xmp` 个数 |
| `unreadable_dirs` | 字符串数组 | 打不开的子文件夹 |
| `on_card` | 布尔 | 在素材卡上 |

### DTO `CullListingEvent`

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | 数字 | 对应哪次打开 |
| `kind` | 字符串 | `added`（续列）/ `changed`（磁盘变化）/ `info`（补信息） |
| `added`、`updated` | `CullEntryDto[]` | 新增、更新的文件；内容变了的在 `updated` 里且 `id` 是新的 |
| `removed` | 字符串数组 | 删掉的文件的 `path` |
| `complete` | 布尔 | `added` 时表示列完没有 |
| `pairs` | 对象或空 | 配对关系变了时是**整张**对照表（`path` → 配对文件的 `path`，两个方向都有），界面整个换掉；没变时为空 |
| `orphan_sidecars`、`unreadable_dirs` | 或空 | `added` / `changed` 时的最新值 |

### DTO `CullTreeEvent`

| 字段 | 类型 | 含义 |
|---|---|---|
| `paths` | 字符串数组 | 相对选片根目录 |

### DTO `CullClosedEvent`

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | 数字 | 被关掉的那次打开 |
| `reason` | 字符串 | `gone`（文件夹不在了）/ `root`（根目录换了或断开）/ `card`（要弹出或清这张卡） |

### DTO `CullStateDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `folder`、`expanded` | 字符串、字符串数组 | 上次打开的文件夹、展开的节点 |
| `include_sub` | 布尔 | 包含子文件夹，默认开 |
| `view`、`sort`、`sort_desc` | 字符串、字符串、布尔 | 查看方式（`grid` / `list` / `loupe`）和排序 |
| `info_panel`、`filter_panel` | 布尔 | 信息面板、筛选面板是否开着（保存时可省略，按关着记） |
| `thumb_size` | 数字 | 缩略图格子边长（96–384） |

### DTO `FullSourceDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `source` | 字符串 | `original`（JPEG 原文件）/ `embedded`（内嵌预览）/ `paired_jpeg` / `wic` / `limited` |
| `note_code` | 字符串或空 | 要标在画面上的说明（语言文件里的键） |
| `width`、`height` | 数字 | 转正后的像素尺寸 |
| `paired` | 字符串或空 | 用了同名 JPEG 时它的文件名 |

### DTO `ThumbCacheDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `bytes`、`files` | 数字 | 现在占用的字节和文件数 |
| `limit_mb` | 数字 | 上限 |
| `path` | 字符串 | 缓存文件夹 |

### DTO `WriteLockDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `locked` | 布尔 | 不能改 |
| `reason_code`、`reason` | 字符串或空 | 原因 |

### DTO `MarkItemInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `id` | number | 打开着的文件夹里的号 |
| `rating` | number? | -1（拒绝）、0（清除）到 5；省略 = 不动 |
| `label` | string? | 五个英文颜色名之一；空串 = 去掉标签；省略 = 不动 |

### DTO `MarkAckDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `op` | number? | 排进队列的操作号；没有任何文件要写时为空 |
| `needs_dng_consent` | bool | 里面有 DNG 而用户还没回答过：什么都没写 |
| `dng_count` | number | 这批里的 DNG 个数（要问时） |
| `accepted` | string[] | 排进队列的文件（相对打开的文件夹） |
| `skipped` | MarkSkipDto[] | 没排进队列的文件和原因 |

### DTO `MarkSkipDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path` | string | 相对打开的文件夹 |
| `name` | string | 文件名 |
| `code` | string | 原因代码（`writelock.*`、`mark.error.*`） |
| `message` | string | 给人看的原因 |

### DTO `MarkValueDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `rating` | number? | 1–5；未打星为空 |
| `rejected` | bool | 是否拒绝 |
| `label` | string? | 标签原文 |
| `label_color` | string? | 认得出的颜色 |

### DTO `MarkStatusEvent`

| 字段 | 类型 | 含义 |
|---|---|---|
| `op` | number | 操作号 |
| `action` | string | `apply` / `undo` / `redo` |
| `generation` | number | 下指令时打开的文件夹代号 |
| `path` | string | 相对打开的文件夹 |
| `name` | string | 文件名 |
| `status` | string | `saved`（磁盘上确实是想要的样子）/ `failed` |
| `code` | string? | 失败原因代码 |
| `message` | string? | 失败原因 |
| `marks` | MarkValueDto? | 文件里现在的标记；读不到时为空 |
| `remaining` | number | 队列里还没写完的文件数 |

## 删除与标记同步（第二轮 P10）

- **配对**（R13.4，网格标识、同步、删除共用）：同一个文件夹、主文件名相同（不分大小写）、恰好一个 RAW 和一个 JPEG；两边都有拍摄时间时相差不超过 1 秒（两边都记了亚秒时按亚秒比，否则按整秒）；相机厂商、型号、序列号两边都有时不能不同；任一边读不了或还没读完就不配对。
- **删除只进系统回收站**。整批拒绝（0 个被删）的情况见下面的 `delete.refused.*`：不是本机固定盘、回收站查不到 / 被设成直接删除 / 系统没记容量 / 放不下 / 会挤掉原有内容、路径回收站处理不了、写保护（`writelock.*`）、还有标记在写、和确认框不一致。
- `.xmp` 只随所属 RAW 删除；同目录还有别的同名 RAW 时保留。
- 删掉的是拷过并校验过的内容时写删除记录；分类变为 `culled`。清卡放行它要求：记录带拷贝时校验过的完整哈希、卡指纹、会话号且对得上拷贝记录；执行前完整读卡比对哈希。缺任何一项时按 `not_verified` 阻止。

### DTO `DeleteRefusalDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `code` | 字符串 | `delete.refused.*` 或 `writelock.*` |
| `message` | 字符串 | 给人看的原因 |

### DTO `DeleteItemDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `id` | 数字或空 | 列表号（取缩略图）；`.xmp` 没有 |
| `path`、`name` | 字符串 | 相对打开的文件夹；文件名 |
| `kind` | 字符串 | `jpeg` / `raw` / `video` / `sidecar` |
| `size` | 数字 | 字节 |
| `role` | 字符串 | `selected` / `pair`（勾选带上的配对）/ `sidecar` |

### DTO `DeletePreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `refused` | DeleteRefusalDto 或空 | 不能删的原因；有它时不能确认 |
| `files` | 数字 | 要删的照片和视频个数（含带上的配对） |
| `sidecars` | 数字 | 跟着 RAW 删的 `.xmp` 个数 |
| `bytes` | 数字 | 以上合计字节数 |
| `pair_extra` | 数字 | 勾选配对会多删几个照片（不管现在勾没勾） |
| `include_pairs` | 布尔 | 这份预览是否含配对 |
| `ignored` | 数字 | 选中里不是照片 / 视频、不删的个数 |
| `items` | DeleteItemDto[] | 清单 |
| `token` | 字符串 | 这份清单的指纹（逐个文件的路径、大小、修改时间、文件编号、元数据变化时间）；确认时原样放进 `DeleteExpectation.token`。被拒绝时为空（第二轮 P12 审查修复 L4） |

### DTO `DeleteExpectation`

| 字段 | 类型 | 含义 |
|---|---|---|
| `files`、`sidecars`、`bytes` | 数字 | 确认框里显示的数量 |
| `token` | 字符串 | 预览返回的 `token`。执行时按现状重算，数量或任何一个文件的身份对不上都整批拒绝（`delete.refused.changed_since_preview`） |

### DTO `DeleteProblemDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path`、`name` | 字符串 | 哪个文件 |
| `status` | 字符串 | `failed`（没删成或无法确认）/ `kept`（按规则保留） |
| `code` | 字符串或空 | `delete.failed.*`、`delete.kept.*` 或 `writelock.*` |
| `message` | 字符串或空 | 原因 |

### DTO `DeleteResultDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `deleted`、`deleted_bytes` | 数字 | 进了回收站的个数（含 `.xmp`）和字节数 |
| `deleted_paths` | 字符串数组 | 进了回收站的照片和视频 |
| `problems` | DeleteProblemDto[] | 没删成和保留的，逐个列出 |
| `aborted` | 布尔 | 回收站结果说不清，剩下的没动 |
| `culled` | 数字 | 记作「备份过、已在选片中删除」的个数 |
| `record_failures` | 数字 | 应记未记的个数（以后算新素材） |

### DTO `SyncRequestInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `direction` | 字符串 | `jpeg_to_raw` / `raw_to_jpeg` |
| `scope` | 字符串 | `selected` / `filtered` / `folder` |
| `ids` | 数字数组 | 前两种范围的列表号 |
| `include_sub` | 布尔 | `folder` 范围是否含子文件夹 |

### DTO `SyncPairDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `source`、`target` | 字符串 | 来源和目标的相对路径 |
| `source_marks`、`target_marks` | MarkValueDto | 来源标记、目标现在的标记 |

### DTO `SyncSkipDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path` | 字符串 | 哪个文件 |
| `code` | 字符串 | `pair.none.*` 或 `writelock.*` |
| `message` | 字符串 | 原因 |

### DTO `SyncPreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `token` | 字符串 | 预览指纹，执行时带回 |
| `will_sync` | SyncPairDto[] | 将同步 |
| `conflicts` | SyncPairDto[] | 目标已有不同标记，默认不覆盖 |
| `unpaired` | SyncSkipDto[] | 来源有标记但没配上对 |
| `locked` | SyncSkipDto[] | 目标现在不能改 |
| `no_marks` | 数字 | 来源没有标记、跳过 |
| `same` | 数字 | 目标已经一样 |

## 失焦筛查（第二轮 P11，试验性）

### DTO `FocusThresholdsDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `loose`、`standard`、`strict` | 数字 | 严格程度 0 / 50 / 100 时的分数阈值；分数低于阈值算疑似失焦 |

### DTO `FocusResultDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `id` | 数字 | 列表号 |
| `path` | 字符串 | 相对打开的文件夹 |
| `score` | 数字或空 | 整图锐度分数（越小越糊）；没算出来时为空 |
| `sharpness` | 数字或空 | 显示用的清晰度 0–100（复核时的程度条） |
| `unsure` | 字符串或空 | 无法判断的原因代码（`focus.unsure.*`）；和严格程度无关 |
| `unsure_text` | 字符串或空 | 原因的文字 |
| `source` | 字符串 | `jpeg` / `raw_preview` |

### DTO `FocusProgressDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `done`、`total` | 数字 | 已完成 / 总数（含没分析成的） |
| `failed` | 数字 | 没分析成的（读不了、分析时文件变了） |
| `eta_ms` | 数字或空 | 预计剩余毫秒数（完成一张后才有） |

### DTO `FocusStateDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | 数字 | 哪次打开的文件夹 |
| `results` | FocusResultDto[] | 现在还有效的结果 |
| `kept` | 字符串数组 | 标了保留的路径（打星 / 标签视为保留的不在这里，界面按标记算） |
| `thresholds` | FocusThresholdsDto | 三个阈值 |
| `running` | FocusProgressDto 或空 | 这个文件夹正在分析时的进度 |
| `keep_error` | 字符串或空 | 保留标记读不出来的原因（这时一键删除会被拒绝） |

### DTO `FocusStartInput`

| 字段 | 类型 | 含义 |
|---|---|---|
| `ids` | 数字数组 | 要分析的列表号 |
| `kinds` | 字符串 | `all` / `jpeg` / `raw` |
| `force` | 布尔 | 已分析过的也重新分析（可省略，默认否） |

### DTO `FocusStartDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `queued` | 数字 | 排进分析的个数 |
| `already` | 数字 | 已分析过、这次跳过的个数 |
| `skipped` | 数字 | 不是要分析的类型（视频、其它、没选的 JPEG / RAW）或号已失效的个数 |

### DTO `FocusProgressEvent`

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | 数字 | 分析的是哪次打开的文件夹（不是当前的就忽略） |
| `progress` | FocusProgressDto | 进度 |
| `results` | FocusResultDto[] | 这一批刚分析完的 |

### DTO `FocusFailureDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `path` | 字符串 | 哪个文件 |
| `code` | 字符串 | `focus.error.*` |
| `message` | 字符串 | 原因 |

### DTO `FocusFinishedEvent`

| 字段 | 类型 | 含义 |
|---|---|---|
| `generation` | 数字 | 哪次打开的文件夹 |
| `done`、`total`、`failed` | 数字 | 同 FocusProgressDto |
| `cancelled` | 布尔 | 被取消（已完成的保留） |
| `reason` | 字符串或空 | 取消原因：`user` / `folder`（换了文件夹、根目录或要弹出 / 清卡） |
| `elapsed_ms` | 数字 | 用时 |
| `failures` | FocusFailureDto[] | 没分析成的（最多 50 个） |

### DTO `FocusKeepDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `kept` | 字符串数组 | 这次涉及的文件里现在标了保留的 |
| `unkept` | 字符串数组 | 这次涉及的文件里现在没标保留的 |

### DTO `FocusDeletePreviewDto`

| 字段 | 类型 | 含义 |
|---|---|---|
| `delete` | DeletePreviewDto | 和普通删除一样的确认内容；没有可删的时 `refused.code = focus.refused.nothing` |
| `candidates` | 数字数组 | 会删的列表号，确认时原样带回 |
| `soft` | 数字 | 范围里疑似失焦的个数 |
| `kept` | 数字 | 其中标了保留（或同一次拍摄的另一个文件标了）而不删的 |
| `marked` | 数字 | 其中打过星或颜色标签（或同一次拍摄的另一个文件打过）而不删的 |
| `unsure` | 数字 | 无法判断的（永远不删） |
| `unanalyzed` | 数字 | 没分析的 |
| `sharp` | 数字 | 清晰的 |
| `strictness` | 数字 | 按哪个严格程度算的 |

## 稳定代码

### 失焦筛查代码

无法判断（`FocusResultDto.unsure`）：`focus.unsure.few_details`（能用来判断的细节太少）、`focus.unsure.dark`、`focus.unsure.bright`、`focus.unsure.noisy`、`focus.unsure.too_small`（照片小于 1600 像素）、`focus.unsure.preview_small`（RAW 的内嵌预览小于 1600 像素）、`focus.unsure.no_preview`、`focus.unsure.unreadable`。

没分析成（`FocusFailureDto.code`，不记结果，下次再试）：`focus.error.read_failed`、`focus.error.unsupported`、`focus.error.changed`。

命令被拒绝：`focus.refused.busy`、`focus.refused.folder_changed`、`focus.refused.bad_request`、`focus.refused.loading`、`focus.refused.keep_unreadable`、`focus.refused.nothing`、`focus.refused.changed_since_preview`（后四个是 `DeleteRefusalDto.code`）。

### 删除与配对代码

整批拒绝（`DeleteRefusalDto.code`）：`delete.refused.network`、`delete.refused.removable`、`delete.refused.not_fixed`、`delete.refused.unknown_volume`、`delete.refused.bin_unavailable`、`delete.refused.bin_disabled`、`delete.refused.bin_unknown`、`delete.refused.over_capacity`、`delete.refused.would_purge`、`delete.refused.path`、`delete.refused.not_a_file`、`delete.refused.log_failed`、`delete.refused.gone`、`delete.refused.folder_changed`、`delete.refused.loading`、`delete.refused.nothing`、`delete.refused.marks_pending`、`delete.refused.changed_since_preview`。

单个文件（`DeleteProblemDto.code`）：`delete.failed.gone`、`delete.failed.changed`、`delete.failed.in_use`、`delete.failed.access_denied`、`delete.failed.io`、`delete.failed.would_not_recycle`、`delete.failed.unconfirmed`、`delete.kept.aborted`、`delete.kept.sidecar`。

没配上对（`SyncSkipDto.code`）：`pair.none.no_partner`、`pair.none.multiple`、`pair.none.time`、`pair.none.camera`、`pair.none.unreadable`、`pair.none.not_ready`。

### 选片代码

打不开的原因（`CullEntryDto.problem`，前端语言文件里有同名键）：`cull.problem.empty`、`cull.problem.unsupported`、`cull.problem.bad_header`、`cull.problem.unreadable`；缩略图生成失败：`thumb.empty`、`thumb.unsupported`、`thumb.no_preview`（RAW 里没有可显示的内嵌预览）、`thumb.decode_failed`、`thumb.read_failed`（不记住，下次再试）、`thumb.video_failed`、`thumb.too_large`。

写保护（`WriteLockDto.reason_code`）：`writelock.job`（拷贝或核实中的目标）、`writelock.card`（素材卡上）、`writelock.card_unknown`（说不清在不在卡上，按锁定处理）。

### 打标代码

写失败或跳过的原因（`MarkStatusEvent.code`、`MarkSkipDto.code`；说明文字由后端给出，另外还可能是 `writelock.*`）：

| 代码 | 含义 |
|---|---|
| `mark.error.readonly` | 文件是只读的（或这个位置不能写） |
| `mark.error.in_use` | 文件正被别的程序占用 |
| `mark.error.access_denied` | 没有权限改这个文件（也可能正被别的程序占用） |
| `mark.error.gone` | 文件或所在的盘现在访问不到 |
| `mark.error.disk_full` | 磁盘空间不足 |
| `mark.error.changed` | 写的过程中文件被别的程序改过，这次没有写 |
| `mark.error.verify_failed` | 写完读回来核对不上，已保留原来的内容 |
| `mark.error.io` | 读写文件出错 |
| `mark.error.record_failed` | 打标记录写不下来，为了以后还能认出备份，这次没有改文件 |
| `mark.error.unsupported` | 这类文件不支持打标记 |
| `mark.error.shared_sidecar` | 同一个文件夹里有两个同名的 RAW，它们会共用一个 .xmp，所以不写 |
| `mark.error.multiple_sidecars` | 这个 RAW 旁边有不止一个同名的 .xmp，说不清该改哪个 |
| `mark.error.leftover` | 上次写入留下的临时文件清不掉，请检查后删掉它再试 |
| `mark.error.too_big` | 文件太大，没有改 |
| `mark.error.interrupted` | 写入被中断 |
| `mark.error.dng_declined` | 按你的选择没有给 DNG 写标记（Lightroom Classic 读不到 DNG 的 sidecar；可在设置里改） |
| `mark.error.bad_request` | 打标指令不合法 |
| `mark.error.folder_changed` | 打开的文件夹已经换了，请再试一次 |

拒绝改写（文件结构拿不准时一律不写，原文件不动）：

| 代码 | 含义 |
|---|---|
| `mark.refused.not_jpeg` | 内容不是 JPEG，为避免损坏没有写 |
| `mark.refused.truncated` | 文件结尾不完整（可能损坏或没拷完），为避免损坏没有写 |
| `mark.refused.bad_segment` | 文件结构看不懂，为避免损坏没有写 |
| `mark.refused.multiple_xmp` | 文件里有不止一段 XMP，说不清哪段算数，没有写 |
| `mark.refused.extended_without_standard` | XMP 结构不规范（只有扩展部分），没有写 |
| `mark.refused.bad_xml` | 里面的 XMP 解析不了，没有写 |
| `mark.refused.structure` | 里面的 XMP 结构认不出来，没有写 |
| `mark.refused.conflicting` | XMP 里同一项写了几处而且值不一样，没有写 |
| `mark.refused.complex_property` | XMP 里的星级或标签带着额外结构，没有写 |
| `mark.refused.read_only_packet` | XMP 数据包声明为只读，没有写 |
| `mark.refused.too_large` | 加上标记后 XMP 超过了 JPEG 允许的大小，没有写 |
| `mark.refused.after_mpf` | 改写需要挪动内嵌的第二张图，会弄坏它的位置记录，没有写 |
| `mark.refused.no_description` | XMP 里没有可以写入的位置，没有写 |
| `mark.refused.bad_value` | 标记内容里有不能写进 XMP 的字符 |
| `mark.refused.self_check` | 改好的结果没通过自查，没有写 |

备份对比新增原因：`class.reason.backed_up_marked`（本地那份被本软件打过标记，只有标记不同；清卡前仍要完整核实）。

### 存储位置代码

状态原因（`RootStatusDto.reason_code`、`PresetDto.reason_code`）：

| 代码 | 状态 | 含义 |
|---|---|---|
| `storage.reason.volume_absent` | 未连接 | 记下的盘没有接上 |
| `storage.reason.other_volume` | 未连接 | 这个路径现在在另一块盘上 |
| `storage.reason.folder_missing` | 未连接 | 盘上找不到记下的文件夹 |
| `storage.reason.no_identity` | 无法确认 | 没有卷 GUID 且序列号为 0，分不清是不是原来那块盘 |
| `storage.reason.identity_changed` | 无法确认 | 盘的身份信息和记下的不一样 |
| `storage.reason.redirected` | 无法确认 | 文件夹现在通过链接指向另一块盘 |
| `storage.reason.query_failed` | 无法确认 | 查不到盘的信息 |

开始拷贝被拒绝（命令返回的错误文字对应这些键；`preview_target` 的 `error` 同样）：

| 代码 | 含义 |
|---|---|
| `storage.refused.no_root` | 还没选存储位置 |
| `storage.refused.not_connected` | 当前位置未连接 |
| `storage.refused.unconfirmed` | 当前位置无法确认 |

### 分组问题代码（`ProblemDto.code`）

| 代码 | 含义 |
|---|---|
| `grouping.problem.unassigned` | 还有时间未知的文件没指定去处 |
| `grouping.problem.name_empty` | 有分组没填项目名称 |
| `grouping.problem.name_invalid` | 名称过滤非法字符后为空或过长 |
| `grouping.problem.date_missing` | 有分组没有日期（只含时间未知的新组） |
| `grouping.problem.duplicate_folder` | 两个分组会进同一个文件夹 |
| `grouping.problem.nothing_selected` | 没有任何分组要拷贝 |
| `grouping.problem.count_mismatch` | 分组里的文件数与卡上对不上（防御性检查） |

### 清卡拒绝（`ClearErrorDto.code`、`ClearPreviewDto.reason_code`、`ClearFinishedDto.error_code`）

| 代码 | 含义 |
|---|---|
| `clear.refused.nothing_copied` | 删除模式：没有任何可清除的素材（没拷过、没核实过、也没勾选删过的）；`cardKey = null` 且没有跑完的拷贝时也是它 |
| `clear.refused.copy_incomplete` | 删除模式：最近一次拷贝没跑完（取消或出错） |
| `clear.refused.changed_since_preview` | 清除范围或没有备份的数量和确认框里显示的不一样了；格式化执行前复核时卡上内容、本地副本有变化也用它（带变了的文件） |
| `clear.culled.no_local_copy` | 不是拒绝：单独确认「删过的」时显示的说明 |
| `clear.refused.not_verified` | 删除模式：最近一次拷贝没有 100% 校验通过 |
| `clear.refused.session_ended` | 拷贝时的那次插卡已经结束（拔过卡、换过介质、移除过来源） |
| `clear.refused.card_removed` | 卡已拔出 |
| `clear.refused.different_card` | 盘符上的身份字段对不上（换了别的卡）；弱身份卡格式化时，本次确认过的文件在卡上一个都对不上也算 |
| `clear.refused.system_disk` | 系统盘 |
| `clear.refused.pagefile` | 卷上有页面文件 |
| `clear.refused.drive_kind` | 网络盘 / 光驱 / 内存盘 / 未知类型 |
| `clear.refused.dest_on_card` | 目标文件夹在这张卡上；格式化时还查当前存储位置和全部已连接的预设，含放在这张卡里的虚拟磁盘 |
| `clear.refused.local_disk_unregistered` | 「本地磁盘」且没有手动登记 |
| `clear.refused.weak_local_disk` | 「本地磁盘」且是弱身份卡（登记过也拒绝） |
| `clear.refused.virtual_format` | 文件夹来源不能格式化 |
| `clear.refused.folder_missing` | 文件夹来源已不存在 |
| `clear.refused.folder_overlap` | 来源文件夹与目标重叠 |
| `clear.refused.format_filesystem` | 文件系统不支持格式化 |
| `clear.refused.fat32_too_large` | FAT32 且超过 32 GB |
| `clear.refused.content_mismatch` | 弱身份抽样重读的内容不一致 |
| `clear.refused.sample_unreadable` | 抽样文件读不出来 |
| `clear.refused.scan_failed` | 读不出卡上文件列表 |
| `clear.refused.volume_query` | 查询卷信息失败 |
| `clear.refused.wrong_plan` | 内部错误：清卡方式与计划不符 |
| `clear.refused.ack_required` | 需要先勾选额外确认 |
| `clear.refused.unbacked_ack_required` | 格式化会清掉没有确认备份的素材，需要先勾选（或没有带回 `expected`） |

`start_clear` 还可能返回：`clear.busy`（已有任务）、`clear.invalid_mode`、`app.thread_spawn`。

### 其它错误（`FinishedDto.error_code`；清卡执行中的非护栏错误也用这些）

| 代码 | 含义 |
|---|---|
| `import.card_removed` | 卡被拔出或无法访问 |
| `import.card_swapped` | 序列号变了（换了卡） |
| `import.card_content_changed` | 弱身份卡拷贝途中内容变了（可能换了卡） |
| `import.destination_on_card` | 目标在源卡上 |
| `import.insufficient_space` | 目标空间不足 |
| `import.destination_full` | 目标盘写满 |
| `import.destination_not_writable` | 目标没有写权限 |
| `import.destination_removed` | 目标盘断开 |
| `import.cancelled` | 取消 |
| `import.manifest` | 清单处理失败 |
| `import.invalid_plan` | 内部错误：拷贝计划无效 |
| `import.nothing_to_copy` | 没有任何要拷的文件（卡上只有不拷贝的项，或认不出的文件全选了不拷）。为本次新建的空项目文件夹会删掉 |
| `target.invalid_name` | 项目名无效 |
| `target.exists` | 目标文件夹已存在 |
| `target.root_missing` | 存储位置不存在（软件不会创建它） |
| `card.invalid` | 素材来源无效 |
| `io` | 读写文件失败 |
| `platform` | 系统操作失败（含格式化失败、程序内部错误） |
| `config.parse` / `config.serialize` / `config.invalid` | 配置问题 |
| `app.no_home_dir` / `app.logging_init` | 启动问题 |

### 备份对比代码

拷贝开始时的错误文字对应 `copy.no_new_files`（没有新素材，没建任何文件夹）。

完整核实没通过的代码（`VerifyFailureDto.reason_code`）：

| 代码 | 含义 |
|---|---|
| `verify.failed.content_differs` | 本地内容和卡上不一样 |
| `verify.failed.no_candidate` | 本地文件不在了或大小不同 |
| `verify.failed.on_card` | 找到的「备份」在素材卡上，不算 |
| `verify.failed.unidentifiable` | 查不清它是不是卡上的东西 |
| `verify.failed.local_unreadable` | 本地文件读不出 |
| `verify.failed.local_changed` | 读取期间本地文件变了 |
| `verify.failed.cached` | 位置不支持绕过缓存读取 |
| `verify.failed.card_unreadable` | 卡上文件读不出 |
| `verify.failed.card_changed` | 卡上文件和扫描时不一样 |

分类原因（`ClassFileDto.reason_code`）：

| 代码 | 分类 | 含义 |
|---|---|---|
| `class.reason.backed_up` | 已备份 | 本软件拷贝并校验过，那份本地文件没变过 |
| `class.reason.no_record` | 疑似（内容未核实） | 指纹一致，没有拷贝记录 |
| `class.reason.record_mismatch` | 疑似（内容未核实） | 记录里那份本地文件变了或没了，另有指纹一致的文件 |
| `class.reason.content_differs` | 疑似（内容不一致） | 同名、拍摄时间 / 相机 / 尺寸相同，内容不同 |
| `class.reason.culled` | 选片中删除过 | 当前根目录的删除记录里有它（记着别的卡指纹的不算）。清卡能否放行另看记录是否完整（见「删除与标记同步」） |
| `class.reason.copied_before` | 以前拷过，电脑上找不到 | 当前根目录有身份一致的拷贝记录，但本地找不到。没有备份 |
| `class.reason.new` | 新素材 | 没有对应的本地文件 |
| `class.reason.unreadable` | 新素材 | 读不出卡上文件的指纹 |
| `class.reason.verified` | 已备份 | 本次插卡里完整核实过 |
| `class.reason.verify_differs` | 疑似（内容不一致） | 完整核实读出内容不同 |
| `class.reason.verify_failed` | 疑似（内容未核实） | 完整核实没通过 |
| `class.reason.local_changed` | 疑似（内容未核实） | 本次插卡里读过内容的那份本地文件后来不在了或被改动过 |

不完整原因（`IncompleteDto.code`）：

| 代码 | 含义 | 有无肯定结论 |
|---|---|---|
| `class.incomplete.no_root` | 没设置存储位置 | 无 |
| `class.incomplete.preparing` | 索引还在准备或对账 | 已找到的有效 |
| `class.incomplete.cancelled` | 准备被取消 | 已找到的有效 |
| `class.incomplete.root_unavailable` | 根目录不存在或访问不到 | 无 |
| `class.incomplete.index_error` | 索引库打不开或出错 | 无 |
| `class.incomplete.root_on_card` | 根目录在这张素材卡上 | 无 |
| `class.incomplete.unreadable_dirs` | 有列不出的文件夹 | 已找到的有效 |
| `class.incomplete.local_read_errors` | 有读不出的本地候选 | 已找到的有效 |
| `class.incomplete.card_read_errors` | 卡上有读不出指纹的文件 | 其余有效 |
| `class.incomplete.records_error` | 拷贝记录读不出 | 没有 `backed_up` |

### 不拷贝原因代码（`ExcludedDto.reason_code`、`ScanFileDto.reason_code`）

| 代码 | 含义 |
|---|---|
| `exclude.management.fuji_database` | 富士相机数据文件（`FFDB/`） |
| `exclude.management.nikon_dsc` | 尼康相机管理文件（根目录 `NIKON*.DSC`） |
| `exclude.management.dpof_misc` | `MISC/`（打印指令等，未经真实卡验证） |
| `exclude.management.sony_avf_info` | `AVF_INFO/`（未经真实卡验证） |
| `exclude.management.canon_msc` | `DCIM/CANONMSC/`（未经真实卡验证） |
| `exclude.management.sony_settings` | `PRIVATE/SONY/`（未经真实卡验证） |
| `exclude.management.custom` | 用户自定义规则 |
| `exclude.system.os_item` | 操作系统生成的目录 / 文件 |
| `exclude.system.symlink` | 符号链接（不跟随） |
| `exclude.user_skipped` | 不认识的文件，用户选择本次不拷（清卡时按素材对待） |
| `exclude.group_skipped` | 分组时设为本次不拷（清卡时按素材对待） |
| `exclude.scope.backed_up` | 仅新素材：已备份（`ExcludedDto.category = out_of_scope`；能不能清看有没有核实） |
| `exclude.scope.suspect_unverified` | 仅新素材：疑似（内容未核实） |
| `exclude.scope.suspect_differs` | 仅新素材：疑似（内容不一致） |
| `exclude.scope.culled` | 仅新素材：选片中删除过 |
| `exclude.scope.copied_before` | 仅新素材：以前拷过，电脑上现在找不到（没有备份） |
| `exclude.scope.date` | 拍摄日期没有选中（任何 `mode` 都可能有） |
