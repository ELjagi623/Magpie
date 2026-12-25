# CardCopy 界面设计 v2（P13）· 实现说明

> 给开发 agent 的实现依据。需求以 `docs/claude-design-prompt.md`（下称「任务书」）为准，接口以 `docs/ui-contract.md` 为准；本文只规定**表现层**怎么做，不新增任何后端功能。
>
> **设计画布（私有）**：<https://claude.ai/artifact/AJrefMuL2sv1sQoLz6YMPS>
> 共 24 块画板，按 6 行排列；每块画板标题都写了「状态 · 窗口尺寸 · 语言 · 浅 / 深色」。直接跳到某一块：`…/AJrefMuL2sv1sQoLz6YMPS#artboard-<文件名去掉 .dc.html>`，例如 `#artboard-Main`。
>
> 风格一句话：**安静的工具感**。石墨灰的界面框架，只有一种蓝色强调色；绿色只表示「校验 / 核实」，红色只用于清卡和删除；看照片的区域一律是中性灰。

---

## 0. 画布清单

| 行 | 画板（文件） | 状态 | 尺寸 | 语言 | 主题 |
|---|---|---|---|---|---|
| 拷卡 · 准备 | `Main` | 就绪，卡片信息展开（含识别依据） | 1080×800 | 中 | 浅 |
| | `CopyReady820` | 就绪，有「认不出的文件」，长英文 | 820×620 | 英 | 浅 |
| | `PresetMenu820` | 存储根目录 ▾ 预设下拉（已连接 / 未连接 / 无法确认 / 选择其它文件夹…） | 820×620 | 中 | 浅 |
| | `Exists820` | 同名文件夹已存在（追加 / 换名，开始按钮禁用并写原因） | 820×620 | 英 | **深** |
| | `Grouping1080` | 多文件夹分组：时区、相机校正、时间未知待分配、逐组追加 / 换名 | 1080×800 | 中 | 浅 |
| 拷卡 · 进行与结果 | `Copying1080` | 拷贝中（表单锁定，日志展开） | 1080×800 | 英 | **深** |
| | `Verifying820` | 校验中（绿色，从 0 重新开始） | 820×620 | 中 | 浅 |
| | `Success1080` | 校验全部通过；新预览返回前「开始拷贝」禁用 | 1080×800 | 中 | 浅 |
| | `VerifyFail1080` | 校验失败（失败清单、「重新拷贝这些文件」、没有清卡入口） | 1080×800 | 英 | 浅 |
| 清卡 | `ClearConfirm1080` | 清卡确认框（删除模式、自动核实、分项数量、删过的单独勾选） | 1080×800 | 中 | 浅 |
| | `ClearRefused820` | 快速格式化被拒（原因、没确认的文件清单） | 820×620 | 英 | 浅 |
| | `Clearing1080` | 清卡进行中（红色、不能取消） | 1080×800 | 英 | **深** |
| 选片 | `CullGrid1080` | 栏目切换 → 文件夹树 → 网格；插卡提示；后台拷贝任务条 | 1080×800 | 英 | 浅 |
| | `CullLoupe1080` | 大图 + 缩略图条；拷贝出错：栏目徽标 + 任务条 | 1080×800 | 中 | **深** |
| | `CullFilter820` | 筛选面板 + 提示条 +「清除筛选」；日志展开时与选片共处 | 820×620 | 英 | 浅 |
| | `CullInfoMarks1080` | 信息面板；打标「保存中」/「未保存」（写入失败、只读） | 1080×800 | 中 | 浅 |
| | `Viewer1080` | 全屏 100%，来源标注「显示的是同名 JPEG」 | 1080×800 | 英 | （照片区固定中性灰） |
| 选片对话框 | `Delete820` | 删除确认框（只进回收站、配对默认不勾、缩略图清单） | 820×620 | 中 | **深** |
| | `Sync1080` | 同步预览（冲突默认不覆盖、未配对原因、可撤销） | 1080×800 | 英 | 浅 |
| | `Dng820` | 第一次给 DNG 打标的应用内确认框 | 820×620 | 英 | 浅 |
| | `FocusReview1080` | 失焦筛查复核（「试验性」、按模糊程度排序、保留标记） | 1080×800 | 中 | 浅 |
| | `FocusDelete820` | 一键删除疑似失焦的确认框 | 820×620 | 英 | 浅 |
| 设置与规范 | `Settings1080` | 设置页：存储预设（删除两步、只删快捷方式） | 1080×800 | 英 | 浅 |
| | `Tokens` | 设计令牌与基础组件 | 1080×800 | 中 | 浅 + 深色样本 |

画布里的数据全是虚构样例（`E:\ EOS_R6`、`F:\ SONY_VIDEO`、「校运会」「毕业典礼」、`D:\Footage`），照片是中性色块占位。画布用 Google Fonts 加载 Albert Sans + Noto Sans SC 只为预览；**软件里仍只用 `app/ui/fonts/` 的随包字体**。

其余任务书第八节的状态没有单独出图，按第 3 节「沿用 X 的组件 + 规则」实现。

---

## 1. 设计令牌（直接写进 `style.css` 顶部）

画布里的样式和下面这段**同一份**（变量名、取值一致）。开发时把它放在 `style.css` 最前面，替换现有的 `:root`。

```css
:root {
  /* 字体：只用随包字体（fonts/fonts.css 先加载） */
  --font: "Albert Sans", "Noto Sans SC", system-ui, sans-serif;
  --mono: "Cascadia Mono", Consolas, "Noto Sans SC", monospace;

  /* 浅色 */
  --bg: #F4F5F7;            /* 窗口底色、主区底色 */
  --surface: #FFFFFF;       /* 卡片 / 面板 / 操作区 / 对话框 */
  --surface-2: #EEF0F3;     /* 侧栏、表格表头、结果小块 */
  --surface-3: #E3E6EB;     /* 栏目切换条、分段控件底、进度条轨道 */
  --field: #FFFFFF;         /* 输入框、次要按钮底 */
  --line: rgba(20,24,33,.10);
  --line-strong: rgba(20,24,33,.20);
  --text: #16181D;
  --text-2: #4A5060;        /* 次要文字：白底 7.9:1 */
  --text-3: #646B7A;        /* 说明 / 标签：--surface-2 上 4.7:1 */
  --accent: #1F6FEB;        /* 链接、选中文字 */
  --accent-solid: #1F6FEB;  /* 主按钮底（白字 4.8:1） */
  --accent-hover: #185CC8;
  --accent-soft: rgba(31,111,235,.12);
  --on-accent: #FFFFFF;
  --ok: #1A7F37;  --ok-solid: #1F8A3E;  --ok-soft: #E4F3E8;
  --warn: #8A5300; --warn-soft: #FFF3D6; --warn-line: #EBC16B;
  --danger: #C42B2B; --danger-solid: #C42B2B; --danger-soft: #FDECEC; --danger-line: #EFB4B1;

  /* 看照片的区域：浅 / 深色完全一样，饱和度 0%（R18.11 要求 < 10%） */
  --photo-bg: #2B2B2B;       /* 网格、列表、大图背景 hsl(0 0% 17%) */
  --photo-cell: #363636;     /* 格子 */
  --photo-cell-hi: #404040;  /* 格子悬停 */
  --photo-cell-sel: #4A4A4A; /* 选中格子（再加 2px --accent-solid 描边） */
  --photo-strip: #262626;    /* 大图下的缩略图条 */
  --photo-text: #E4E4E4;
  --photo-text-2: #ABABAB;   /* 格子上的文件名：在 --photo-cell 上 5.3:1 */
  --viewer-bg: #161616;      /* 全屏 hsl(0 0% 9%) */

  /* 星级与颜色标签（界面显示用；写进文件的永远是英文名） */
  --star: #F2C94C;
  --lab-red: #E5484D; --lab-yellow: #F2C94C; --lab-green: #30A46C; --lab-blue: #3E8BFF; --lab-purple: #9B6BDB;

  /* 备份对比五类（明度也拉开，不只靠色相） */
  --cat-backed: #1F8A3E; --cat-unverified: #D9A21B; --cat-differs: #D2691E; --cat-culled: #8B7FA8; --cat-new: #1F6FEB;

  /* 字号阶梯（px） */
  --fs-xs: 11px;   /* 说明、徽标、日志级别、格子文件名 */
  --fs-sm: 12px;   /* 次要文字、表格、日志、小按钮 */
  --fs-md: 13px;   /* 正文、控件（body 默认） */
  --fs-lg: 15px;   /* 结果标题 16 用 --fs-lg + 1 也可 */
  --fs-xl: 18px;   /* 主区标题（卡名） */
  --fs-2xl: 28px;
  --fs-3xl: 40px;  /* 进度百分比（≤999px 宽时 32px） */
  --lh: 1.45;      /* 正文行高；标题 1.25；大数字 1 */
  /* 字重：400 正文 / 500 控件与标签 / 600 标题、按钮主、数字 */

  /* 间距（4 的倍数） */
  --sp-1: 4px; --sp-2: 8px; --sp-3: 12px; --sp-4: 16px; --sp-5: 20px; --sp-6: 24px; --sp-8: 32px;

  /* 圆角 */
  --r-xs: 4px;   /* 格子上的小徽标 */
  --r-sm: 6px;   /* 小按钮、格子 */
  --r-md: 8px;   /* 按钮、输入框 */
  --r-lg: 12px;  /* 面板、侧栏卡片 */
  --r-xl: 16px;  /* 对话框 */
  --r-pill: 999px;

  /* 阴影 */
  --sh-1: 0 1px 2px rgba(16,24,40,.05), 0 0 0 1px var(--line);       /* 面板 */
  --sh-pop: 0 10px 28px rgba(16,24,40,.18), 0 0 0 1px var(--line);    /* 下拉、右键菜单 */
  --sh-sheet: 0 24px 64px rgba(16,24,40,.30), 0 0 0 1px var(--line);  /* 对话框 */
  --sh-dock: 0 -6px 18px rgba(16,24,40,.06);                          /* 底部操作区 */
  --scrim: rgba(10,12,16,.45);                                        /* 对话框遮罩 */

  /* 动效 */
  --dur-fast: 120ms;  /* 悬停、按下 */
  --dur: 180ms;       /* 展开 / 收起、下拉出现、日志面板开合 */
  --dur-slow: 280ms;  /* 对话框出现、进度条宽度过渡 */
  --ease: cubic-bezier(.2,.7,.2,1);

  /* 布局尺寸 */
  --rail-w: 64px;      /* 栏目切换 */
  --side-w: 248px;     /* 拷卡侧栏 / 选片文件夹树 */
  --panel-w: 272px;    /* 选片右侧面板（筛选 / 信息 / 失焦） */
  --head-h: 56px;      /* 拷卡主区标题栏 */
  --bar-h: 44px;       /* 选片标题行、工具行 */
  --foot-h: 32px;      /* 选片底栏 */
  --log-bar-h: 30px;   /* 日志收起时的高度 */
  --log-h: 150px;      /* 日志展开默认高度（可拖动 96px – 35vh） */
  --sheet-w: 560px;    /* 对话框；窄的 440px */
}

@media (prefers-color-scheme: dark) {
  :root {
    --bg: #151618; --surface: #1E2024; --surface-2: #191A1D; --surface-3: #111214; --field: #26292E;
    --line: rgba(255,255,255,.08); --line-strong: rgba(255,255,255,.16);
    --text: #ECEDEF; --text-2: #B3B8C1; --text-3: #8D939E;
    --accent: #5B9BFF; --accent-solid: #2F6FE0; --accent-hover: #3D7DEB; --accent-soft: rgba(91,155,255,.16);
    --ok: #4CC26A; --ok-solid: #238A42; --ok-soft: rgba(76,194,106,.13);
    --warn: #E8AE4A; --warn-soft: rgba(232,174,74,.12); --warn-line: rgba(232,174,74,.35);
    --danger: #FF7B72; --danger-solid: #C93A3A; --danger-soft: rgba(255,123,114,.12); --danger-line: rgba(255,123,114,.35);
    --cat-backed: #3FAE5A; --cat-new: #5B9BFF;
    --sh-1: 0 0 0 1px var(--line);
    --sh-pop: 0 12px 32px rgba(0,0,0,.5), 0 0 0 1px var(--line-strong);
    --sh-sheet: 0 24px 64px rgba(0,0,0,.6), 0 0 0 1px var(--line-strong);
    --sh-dock: 0 -6px 18px rgba(0,0,0,.35);
    /* --photo-*、--viewer-bg、--star、--lab-* 不变 */
  }
}

/* 窄窗口（820 宽属于这一档） */
@media (max-width: 999px) {
  :root { --side-w: 212px; --panel-w: 236px; --fs-3xl: 32px; }
}

@media (prefers-reduced-motion: reduce) {
  :root { --dur-fast: 0ms; --dur: 0ms; --dur-slow: 0ms; }
}

body { margin: 0; font: var(--fs-md)/var(--lh) var(--font); color: var(--text); background: var(--bg); }
.mono { font-family: var(--mono); }
.num  { font-variant-numeric: tabular-nums; }
```

深色里分段控件选中项的底色用 `#383B42`（`--surface` 太暗，选中看不出来）；其它组件只读变量，不另写深色规则。

---

## 2. 整体布局

```
┌────┬──────────────┬──────────────────────────────────────────────┐
│栏目│  拷卡：侧栏   │ 主区标题栏（卡名 · 类型 · 识别依据 · 清卡…）   56 │
│切换│  卡列表       ├──────────────────────────────────────────────┤
│ 64 │  手动添加     │ 提示条（.notice-wrap，有提示时才占高度）       │
│    │              │ ┌ 可滚动区 .scroll ───────────────────────┐ │
│拷卡│  （弹性空白） │ │ 进度 / 结果（在最上面）                  │ │
│选片│  索引准备进度 │ │ 卡片信息（默认收起）                     │ │
│    │  存储根目录 ▾ │ │ ① 与电脑上的备份对比                    │ │
│    │  状态         │ │ ② 拷贝范围（含开始前扫描、认不出的文件） │ │
│设置│              │ │ ③ 文件夹：单 / 多 + 分组                 │ │
│版本│   248 / 212   │ └─────────────────────────────────────────┘ │
│    │              │ 底部操作区 #copy-dock（固定，不随滚动）        │
│    │              │  项目名称 · 日期 · 今天 / 目标文件夹 / 同名处理 │
│    │              │  原因（按钮左侧）            [ 开始拷贝 ]     │
├────┴──────────────┴──────────────────────────────────────────────┤
│ 运行日志：收起 30（显示最新一行）/ 展开 150，可拖到 96 – 35vh       │
└──────────────────────────────────────────────────────────────────┘
```

选片：`栏目切换(64) → 文件夹树(248/212) → 预览区(弹性) → [右侧面板 272/236]`，自左向右，**树在预览区左边**（R18.7）。预览区内部从上到下：标题行 44 → 工具行 44 → 筛选提示条（有筛选时）→ 提示条（有提示时）→ 照片区（弹性）→ 底栏 32。日志在整窗最底部。

### 2.1 尺寸与断点

| 区域 | ≥ 1000px 宽（1080×800） | ≤ 999px 宽（820×620） |
|---|---|---|
| 栏目切换 `.rail` | 64 | 64 |
| 拷卡侧栏 / 选片文件夹树 | 248 | 212 |
| 拷卡主区 | 1080−64−248 = **768** | 820−64−212 = **544** |
| 选片预览区（无面板） | 768 | 544 |
| 选片右侧面板 | 272 | 236（预览区剩 308，网格 2 列） |
| 选片工具行的面板开关 | 图标 + 文字 | **只有图标**（`aria-label` + `title`） |
| 视图切换（网格 / 列表 / 大图） | 只有图标（两档都一样） | 同左 |
| 进度百分比 | 40px | 32px；统计 3 列，「当前文件」独占一行 |
| 对话框 | 560 宽，最高 `100vh − 48px` | 同左（544 主区放得下 560 的居中对话框：对话框盖整窗，不受主区宽度限制） |

只有一个宽度断点 `max-width: 999px`。高度不设断点，靠下面的「固定 + 弹性」结构保证。

### 2.2 首屏可达性（目标路径和「开始拷贝」不滚动就能看到）

**结构上保证，不靠内容刚好放得下：**

1. 窗口是纵向 flex：`.app { flex: 1; min-height: 0 }` + `#log-panel { flex: none; max-height: 35vh }`。所以日志再高，上面也至少剩 65vh：620 高时 **403px**，800 高时 520px。
2. 拷卡主区是纵向 flex：标题栏 `flex: none`（56）→ 提示条 → `.scroll { flex: 1; min-height: 0; overflow: auto }` → `#copy-dock { flex: none }`。目标路径 `#preview` 和 `#btn-start` 都在 `#copy-dock` 里，**永远贴在主区底部**，表单再长也只是 `.scroll` 里滚动。
3. `#copy-dock` 高度上限（所有文字都限行）：

| 内容 | 高度 |
|---|---|
| 上下内边距 | 12 + 14 |
| 项目名称 / 日期 一行（标签 16 + 4 + 输入框 32） | 52 |
| 目标文件夹（标签 16 + 2 + 路径最多 2 行 × 19） | 56 |
| 「同名文件夹已存在」（820 宽英文：说明 2 行 + 分段控件，含内边距） | 92 + 10 间距（没有时为 0） |
| 原因 + 开始按钮一行（原因最多 2 行，按钮 40） | 40 |
| 行间距 2 × 10 | 20 |
| **合计** | 普通 **194**，有同名提示 **296**；多文件夹模式 **113** |

   标题栏 56 + 操作区最高 296 = **352 ≤ 403**（620 高、日志拉到最高时的剩余）。所以 1080×800、820×620、中英文、日志展开 / 收起，`#btn-start` 和 `#preview` 都在首屏内；`.scroll` 最少还剩 51px（日志拉满 + 同名提示时），通常 200–500px。
4. 进度 `#progress-box` 和结果 `#result-box` 放在 `.scroll` **最上面**：开始拷贝时把 `.scroll` 滚回顶部。表单变化（同名提示、认不出的文件、分组问题）只发生在它们**下面**或操作区里，不会把它们挤走；同名提示在操作区里出现时，操作区向上长，`.scroll` 变矮，进度 / 结果的位置不变（它们始终是 `.scroll` 的第一个子元素）。
5. 验收可断言：`#btn-start.getBoundingClientRect().bottom <= #log-panel.getBoundingClientRect().top`，`#preview` 同理，且两者 `top >= .main-head` 的 `bottom`。

### 2.3 拷卡主区的顺序（任务书三-3）

卡信息（标题栏 + 「卡片信息」）→ ① 与电脑上的备份对比 → ② 拷贝范围 → ③ 文件夹（单 / 多 + 分组）→ 底部操作区：目标文件夹 → 「开始拷贝」。①②③ 是 20px 圆形小序号（`.step`），提示用户自上而下看一遍。

---

## 3. 组件与状态（标出沿用的 id）

> 原则：**任务书第九节的 id 一个不改名**，只换位置和样式；走查脚本用到的 class 也保留（见 5.3）。画布里为了画图用了短 class 名（`.head`、`.dock` 等），实现时按 5.4 的对照表落到现有 class 上。

### 3.1 栏目切换 `.rail`（`nav.rail`）

- 宽 64，底色 `--surface-3`，右边 1px `--line`。按钮 52×52、圆角 10、图标 20 + 11px 文字，上下排。
- 从上到下：`#nav-copy`（SD 卡图标）、`#nav-cull`（网格图标）、弹性空白、**`#btn-settings`（从侧栏移到这里）**、**`#version`（移到这里，10px `--text-3`）**。设置是全局的（选片的缓存、DNG 选择也在里面），放在栏目条上两个栏目都能进。
- 当前栏目：`--accent-soft` 底 + `--accent` 文字，`aria-current="page"`。
- `#nav-copy-badge`：16px 红圆点、白色「!」，挂在按钮右上角，外圈 2px `--surface-3`。拷卡任务出错时显示，切回拷卡后清掉（行为沿用 `taskbar.js`）。
- 拷贝 / 清卡进行中 `#btn-settings` 禁用（`opacity .4`）。

### 3.2 拷卡侧栏 `.sidebar`

- 底色 `--surface-2`，内边距 14/10/10，纵向排。
- 顶部 `.sb-head`：「素材卡」+ `#card-count`。
- `#card-list`：每张卡一个按钮 `.card-item`：32px 图标块（白底、`--sh-1`，SD 卡或文件夹图标）+ 卡名（600，省略号）+ 第二行 `N 个文件 · 大小`（11px，`file_count` 为 `null` 时写「统计中…」）。选中：`--accent-soft` 底、图标变蓝。弱身份卡在第二行下面加一个 `--warn` 小标签「无唯一序列号」。文件夹来源右侧有 22px 圆形 × 按钮（`aria-label`「从列表移除（不会删除文件）」）。任务进行中其它卡禁用。
- `#card-empty`（没有卡）：图标 + 「插入 SD 卡（读卡器）…」+ 呼吸点「正在自动检测」+ **在这里显示**原来的 `sidebar.add_hint` 长说明。
- `#btn-add-manual`：蓝色文字按钮「+ 手动添加素材卡…」。有卡时 `sidebar.add_hint` 不再常驻显示，改作这个按钮的 `title`（`data-i18n-label` 不能用，因为按钮已有文字；用 JS `title = T('sidebar.add_hint')`）。
- 弹性空白。
- `#index-bar`（首次准备备份索引）：侧栏底部、根目录卡片上方的小卡片：`#index-text`（11px）+ 4px 细进度条 + 右下角 `#index-cancel` / `#index-resume` 小按钮。不打扰：没有任务时隐藏。
- 存储根目录卡片 `.root-box`（白底、圆角 12）：
  - 「存储根目录」标签 → 一行：盘图标 + `#root-name`（预设名，600）/ `#root-path`（等宽 12px，省略号 + `title` 完整路径）+ **`#btn-root-menu`（28×28 方按钮，向下箭头 ▾）**。
  - `#root-state` **一直显示**（不再只在异常时显示）：8px 圆点 + 文字。已连接：绿点「已连接 · 剩余 1.24 TB」；未连接：灰点 + `--warn` 文字「未连接：原因」；无法确认：橙点「无法确认：原因」。原因最多 2 行。
- `#root-menu`（预设下拉）：**从按钮上方弹出**（侧栏底部往下没地方），宽 312（可超出侧栏盖住主区），`--sh-pop`、圆角 12、内边距 6。`#root-menu-list` 每项 `.root-menu-item`：左侧 15px 勾（当前项）→ 预设名（`.root-menu-name`，600）/ 路径（`.root-menu-path`，等宽 11px）/ 状态（`.root-menu-state`，圆点 + 「已连接 · 剩余 …」）。当前项 `--accent-soft` 底。**非 `connected` 的项 `disabled`、半透明，不可点**。分隔线后是 `#btn-change-root`「选择其它文件夹…」。没有预设时 `.root-menu-empty` 一行说明。两下点击完成切换：点 ▾ → 点预设。Esc / 点外面关闭，焦点回到 ▾。画布：`PresetMenu820`。
- 存储位置未连接（`storage-offline`）：沿用上面的 `#root-state` 警告样式 + 操作区里「开始拷贝」禁用、原因写「存储位置未连接：…」。

### 3.3 拷卡主区标题栏 `header.main-head`

- 高 56，白底，下边 1px。左：`#main-title`（卡名，18/600）+ `#main-chip`（灰色胶囊「可移动磁盘 · exFAT」；文件夹来源写「文件夹来源」）；弱身份卡再加一个 `--warn` 胶囊「无唯一序列号」。第二行 **`#main-sub`（新增）**：「识别依据：… · 610 个文件 · 34.2 GB」，12px `--text-2`，省略号 + `title`。
- 右：**`#btn-card-clear`（从备份对比区移到这里）**：小号红色描边按钮「清卡…」。放在卡名旁边、远离「已备份」数字，避免暗示「已备份就能清」。任务进行中禁用。
- 没选卡时标题是「CardCopy」，不显示胶囊和清卡按钮。
- 提示条 `.notice-wrap > #notice`：紧接标题栏下方、`.scroll` 上方，**在文档流里**（不是浮层，避免和按钮重叠被 layout-check 判错）。三种样式：信息 `--accent-soft`、警告 `--warn-soft` + `--warn-line` 描边、错误 `--danger-soft` + `--danger-line`；左图标 16、`#notice-text`（12px，可换行）、右侧 `#notice-close` 文字按钮。它只挤 `.scroll`，不挤进度 / 结果（那俩在 `.scroll` 里）和操作区。

### 3.4 可滚动区 `.scroll` 里的面板

通用面板 `.panel`：白底、圆角 12、`--sh-1`、内边距 14/16、纵向间距 10；面板之间 12。任务进行中表单面板加 `.dim`（`opacity .5`）并禁用控件。

**进度 `#progress-box`**（画布 `Copying1080`、`Verifying820`、`Clearing1080`）
- 第一行：8px 圆点（拷贝蓝 / 校验绿 / 清卡红）+ `#progress-title`（13/600）+ 右侧 `#btn-cancel`（小按钮）。
- `#phase-steps`：四段横向步骤条（扫描 / 拷贝 / 校验 / 写入清单），每段上方 3px 色条：做完的 `--accent-solid`、当前的同色且文字加粗变色、没到的 `--surface-3`。**校验阶段整条换成绿色**（`--ok-solid`），进度从 0 重新开始。
- `#progress-stats`：`#progress-pct` 大号百分比（40/600，等宽数字）+ `#progress-files`「172 / 411 个文件」；8px 进度条 `#bar-fill`（拷贝蓝、校验绿、清卡红；宽度过渡 `--dur-slow`）；统计网格：`#st-bytes-label`/`#st-bytes`、`#st-speed`、`#st-eta`、当前文件 `#progress-file`（等宽、省略号、`title`）。1080 宽 4 列（当前文件占 2 份），≤999 宽 3 列 + 当前文件独占一行。
- 清卡：不显示步骤条，**不显示取消按钮**，在原取消按钮位置写 11px「清卡不能取消」（新键 `clear.no_cancel`），下面一行说明「只删本次确认过备份的文件；删每个文件前再确认本地副本还在」。格式化：进度条改不确定动画（红色 30% 宽来回），标题「正在快速格式化……请在弹出的 UAC 窗口中允许」。
- 「全部此前已校验」瞬间结束：直接显示结果，不闪进度（沿用现有竞态处理）。

**结果 `#result-box`**（画布 `Success1080`、`VerifyFail1080`）
- `.res-head`：32px 圆形 `#result-icon`（成功绿底白勾 / 失败红底白叉 / 取消灰底 / 中止红底）+ `#result-title`（16/600）+ `#result-summary`（12px 次要色）。
- 四个结果小块 `.tile`（`--surface-2` 底、数字 20/600、`.tile-label` 11px）：本次拷贝 / 已存在相同文件 / 此前已校验 / 校验通过（共 N）。校验通过的那块：全部通过绿底，有失败红底。
- 「保存在」+ 文件夹图标 + 等宽路径；多文件夹时 `#result-folders` 按文件夹分行（每行 `.result-folder`：路径 + `result.folder.summary` + 展开看文件）。
- `#result-failures`：描边列表，每行 红叉 + 等宽文件名（最多占 46% 宽，省略号）+ 原因（次要色，省略号 + `title`）。`#retry-note` 在其下。
- `#result-excluded`：可展开（`<details>`），标题 `#result-excluded-title`，内容 `#result-excluded-list`。
- `.actions`（上方 1px 分隔线）：左 `#btn-retry`（主按钮，只在有失败时）/ `#btn-clear`（红色描边「清卡…」，只在可以进入清卡流程时）/ `#btn-eject`；弹性空白；右 `#btn-manifest`「查看校验清单」、`#btn-new`「完成」。**校验失败时不显示 `#btn-clear`**。
- 已取消：灰色图标 + `result.cancelled_note`（「已拷完的文件都已保存……」）。中止：红色图标 + 后端原因原文。
- 结束后操作区里「开始拷贝」保持禁用、原因写「正在检查目标文件夹……」，直到新预览返回（画布 `Success1080`）。

**卡片信息 `#card-info`**（画布 `Main` 展开、其余收起）
- 默认**收起**：一行「卡片信息」+ 摘要（卷标 · 序列号 · 文件系统 · 容量，已用）+ 右侧文字按钮「详情 ▾」（新增 `#card-info-toggle`，`aria-expanded`）。展开后显示 `#card-details`：6 列网格（标签 `--text-3` / 值），「识别依据」独占一行。展开状态在本次运行内记住。
- `#weak-box`（弱身份提示）**不随收起隐藏**：放在 `#card-info` 里摘要行下面，警告样式「此卡没有唯一序列号，可能与其它卡混淆」+ 原因。
- 文件夹来源：显示「路径」整行（长路径换行，不挤在窄列里）。

**① 备份对比 `#class-box`**
- 标题「与电脑上的备份对比」；`#class-status`（12px）。
- 一条 8px 分段条（五类按数量占宽，段间 2px 空隙，`aria-hidden`），下面 `#class-list`：五行 `[data-category]`，每行 10px 色块 + 类别名（省略号）+ 「N 个 · 大小」+ 右箭头，点开展开匹配的文件夹（`.class-body` / `.class-files`，沿用）。
- `#class-incomplete`：警告框列出不完整原因（`#class-reasons`）。
- `#class-note`：11px `--text-3` + 信息图标：「这里的对比只决定默认拷什么。能不能清卡，只看……」——**常驻显示**（不再只在某些状态显示），对应安全规则「已备份 ≠ 可清卡」。
- 底部一行：`#btn-verify`「核实备份」（`#btn-verify-cancel` 进行中替换）+ `#verify-status`（省略号 + `title`）；`#verify-failures` 在下。
- **不再放清卡按钮**（移到标题栏）。

**② 拷贝范围 `#scope-box` + 开始前扫描 `#scan-box`**
- 标题行：左「② 拷贝范围」，右分段控件 `name="scope"`：只拷新素材 / 全部拷贝（放不下时换行到标题下方，`flex-wrap`）。
- `#scope-summary`（12/600）；`#scope-suspect-row` 复选框 + 文案，下面 `#scope-suspect-why` 两行 11px 原因；`#scope-culled-row`；`#scope-left`。
- 分隔线下是 `#scan-box`：`#scan-summary`、`#unknown-box`（警告框：标题 `#unknown-title`、等宽文件清单 `#unknown-list`、分段控件 `name="unknown"` 一起拷贝（推荐）/ 本次不拷、11px 说明「选本次不拷……之后不能快速格式化」）、`#scan-excluded` 可展开（`#scan-excluded-title` / `#scan-excluded-list`）。画布 `CopyReady820`。

**③ 文件夹 `#form`（含分组 `#grouping-box`）**
- `#form` 现在只装「文件夹」这一节（和分组）：标题行左「③ 文件夹」（新键 `mode.title`），右分段控件 `name="copy-mode"`：全部进一个文件夹 / 分成多个文件夹。
- 单文件夹模式：这一节只有标题行（项目名、日期、目标路径都在底部操作区）。
- 多文件夹模式 `#grouping-box`（画布 `Grouping1080`）：
  - `.group-status-line`：`#group-status` + `#group-cancel` / `#group-reanalyze`。
  - 时区行：`#tz-select` + `#tz-note`（11px）。
  - `#camera-list`：描边表格，每台相机一行：相机名（600）· 时间范围 · 数量 · 弹性空白 · 「校正（分钟）」`.camera-offset` 输入框（56 宽）+ `.camera-apply`。
  - `#group-totals`（等宽数字）。
  - **`#loose-box`（时间未知）提到分组列表上面**：它会阻止开始，先看到先处理。警告框：`#loose-title`、`#loose-list`、移动条（`#loose-all`、`#loose-target`、`#loose-apply`）。
  - `#group-list`：每组 `.group-card`（描边圆角 10）：第一行 组号胶囊 + `.group-name` 输入 + 日期输入 + 弹性空白 + `.group-meta`（时间范围 · 数量 · 大小）；第二行 `.group-path` 完整路径（等宽，可换行）；第三行分界缩略图 `.edge-thumbs`（前 3 张 … 后 3 张，54×36）。目标已存在的组：卡片描边换 `--warn-line`，加一行 `.group-exists` 警告文字 + 分段控件 `.group-append` 追加 / 换名。`.gap-box`、`.gap-split`、`.merge-previous`、`.group-pick`、`.group-skip`、`.shot-split` 等现有交互件保留，套用小按钮样式。
  - `#group-merge`、`#group-reset` 在列表下方。

### 3.5 底部操作区 `#copy-dock`（新增容器，画布所有拷卡画板）

- 白底、上边 1px `--line`、`--sh-dock`，内边距 12/20/14，纵向间距 10。`aria-label`「目标与开始」（新键 `dock.label`）。
- **单文件夹模式**（`#single-fields` 整块移进来）：
  1. 一行两组：「项目名称」标签在上（11/600 `--text-3`）+ `#project`（弹性宽）；「日期」+ `#date`（124 宽）+ `#btn-today`「今天」。`#date-note` 紧跟其下（11px）。
  2. 「目标文件夹」标签 + `#preview`：等宽 13px，**最多 2 行**（`-webkit-line-clamp: 2; word-break: break-all`），`title` 是完整路径；`ok === false` 时加 `.bad`（`--danger`）并显示错误。
- **多文件夹模式**：`#single-fields` 隐藏，显示 **`#dock-summary`（新增）**：「2 个文件夹 · 608 个文件 · 34.1 GB（各组完整路径见上方「文件夹」）」（新键 `dock.multi_summary`）。
- `#exists-box`（同名文件夹已存在）：在目标路径下面，警告框：图标 + **粗体「同名文件夹已存在。」**+「已有文件不会被覆盖；同名但内容不同的文件会自动加后缀。」+ 分段控件 `name="exists"`：追加到现有文件夹 / 换个名字。两项默认都不选；选「换个名字」时焦点回到 `#project`；目标路径变化后重置。画布 `Exists820`、`VerifyFail1080`。
- 最后一行：`#start-hint`（弹性宽、**右对齐、紧挨按钮左边**、12px、最多 2 行、`title` 完整文字；阻止原因是警告类时用 `--warn` 色）+ `#btn-start`（大号主按钮 40 高、「开始拷贝」）。按钮的位置在所有状态下都固定在操作区右下角。
- 任务进行中：输入框、今天按钮禁用；原因写「正在拷贝」/「正在清卡」等。

### 3.6 清卡确认框 `#clear-modal`（画布 `ClearConfirm1080`、`ClearRefused820`）

通用对话框（3.12）+ 以下内容，从上到下：

1. 标题 `#clear-title`「清卡」+ 次要色卡名「E:\ EOS_R6」。
2. 分段控件（整宽）`name="clear-mode"`：**删除卡内素材文件（推荐）**（默认）/ 快速格式化。
3. `#clear-desc-delete` / `#clear-desc-format`（11px、行高 1.55）。
4. `#clear-details`（盘符、卷标、容量、文件系统、序列号、将清除——紧凑 dl；画布里省略了，保留原内容）。
5. `#clear-checking`「正在检查整张卡……」（预检中）。
6. **自动核实 `#clear-verify`**：绿色浅底框：`#clear-verify-text`「正在完整读取卡和本地两侧：63/193 个文件，8.0 GB / 19.7 GB」+ 4px 绿色 `#clear-verify-track`/`#clear-verify-fill` + 说明「核实结束后会重新预检……」+ `#clear-verify-cancel` / `#clear-verify-run`；`#clear-verify-failures` 在下。
7. **分项数量 `#clear-breakdown`**（R7.5）：两张描边表格，表头行 `--surface-2` 底：
   - `#clear-count-title` + `#clear-count-list`：「将清除的素材：411 个（24.2 GB）」→ 缩进行：本次拷贝并校验通过 / 之前备份、本次完整核实通过 / 备份过、已在选片中删除（已勾选）。每行右侧「N 个 · 大小」等宽数字。
   - `#clear-kept-title` + `#clear-kept-list`：「保留在卡上的素材：199 个」→ 按原因逐行（疑似未核实 / 疑似不一致 / 还没有完整核实 / 删过但没勾选 / 认不出且本次不拷……）。
   - `#clear-management`（11px）：相机管理文件「删除模式保留，格式化会一并清掉」；`clear.kept.missing`（本次确认过却在卡上找不到的）同处。
8. **`#clear-culled`（删过的单独勾选）**：警告框；`#clear-culled-check` **默认不勾**，`#clear-culled-label` 粗体「同时清除备份过、已在选片中删除的 6 个（177.7 MB）」；下面 `#clear-culled-note`（`culled_note`）「电脑上已没有它们的副本，清卡后就彻底没有了」。
9. `#clear-refused`（被拒绝）：红色框，**粗体「不能清卡：原因」**；格式化被拒时 `#clear-unconfirmed`：`#clear-unconfirmed-title`「没确认的（前 20 个，共 196 个）」+ `#clear-unconfirmed-list`（等宽文件名 + 右侧原因，最后一行「…另有 N 个」）。
10. `#clear-weak`（弱身份：执行前会重读部分文件，可能要等一会儿）。
11. `#clear-warn`（`extra_warning`）：警告框 + `#clear-warn-text` + `#clear-ack` 复选框「我确认这是读卡器里的存储卡，而不是硬盘」，勾上前确认按钮不可用。
12. **`#clear-final`：红色粗体 + 警告图标**「将永久删除 E:\ 上的 411 个确认过备份的文件（24.2 GB），删除后无法恢复。」
13. 底部（固定，不随内容滚动）：左侧 11px 状态说明（如「核实进行中，结束后才能确认」，新键 `clear.verify_wait`）；右 `#clear-cancel`、`#clear-confirm`（红色实心「确认清除」）。`allowed === false`、核实中、预检中、`extra_warning` 未勾时禁用。被 `start_clear` 拒绝时错误写进 `#clear-refused`，对话框不关。

清卡进行中 / 结束：对话框关闭，进度在 `#progress-box`（红色、无取消），结果在 `#result-box`：删了多少、跳过和失败清单、新序列号、是否更新了记住的卡、失败可重试、`can_eject` 时 `#btn-eject`「安全弹出」（主按钮）。同一批不能再清：`#btn-clear` 隐藏。

### 3.7 选片：文件夹树侧栏 `.cull-side`

- 底色 `--surface-2`，宽同拷卡侧栏。
- 顶部根目录卡片（和拷卡同款 `.root-box`）：「选片位置」→ 盘图标 + `#cull-root-name` / `#cull-root-path` + `#cull-root-button`（▾）→ `#cull-root-note`（圆点 + 「跟随拷卡的存储位置」/「只用于选片……」/ 未连接原因）。`#cull-root-menu`：从按钮**下方**弹出，`#cull-root-menu-list` 预设 + `#cull-root-follow`「跟随拷卡的存储位置」+ `#cull-root-other`「选择其它文件夹…」，规则同 3.2（非 connected 置灰）。
- **树头一行（新位置）**：左「文件夹」小标签（新键 `cull.tree.title`），右 **`#cull-include-sub`「包含子文件夹」**（从预览区标题行移来，默认勾选）——它决定点树时怎么列文件，和树放在一起更好理解。
- `#cull-tree`（`role="tree"`）：`.tree-row` 高 28、圆角 6、每级缩进 14；`.tree-toggle`（18×18 箭头按钮）+ 文件夹图标（根是盘图标）+ `.tree-name`（省略号 + `title`）。当前文件夹 `--accent-soft` 底 + `--accent` 600 字。英文界面里的中文文件夹名由 Noto Sans SC 显示。
- 选片根目录未连接（`cull-offline`）：`#cull-root-note` 警告色 + 原因；树区域显示一行说明（`cull.root.offline`）；照片区显示 `#cull-message`。

### 3.8 选片预览区 `.cull-main`

**标题行 `.cull-head`（44，白底）**：`#cull-path`（当前文件夹名，600，省略号，`title` 完整路径）+ `#cull-count`（12px 次要色）+ 弹性空白 + `#cull-sync`（同步图标 +「同步标记…」）+ `#cull-delete`（垃圾桶图标 +「删除…」，普通按钮样式，危险只在确认框里体现）。

**工具行 `.cull-tools`（44，白底）**：
- `#cull-views`：三个 `.view-btn[data-view]`，**只有图标**（网格 / 列表 / 大图），文字改为 `data-i18n-label`（`aria-label` + `title`），`aria-pressed`。
- `#cull-sort`（下拉，136 / 118 宽，28 高）+ `#cull-sort-dir`（**只有图标**，升 / 降两种图标，文字进 `aria-label` + `title`）+ `#cull-size`（滑块 96 / 72 宽）。
- 弹性空白 → 三个开关 `#cull-filter-toggle`、`#cull-info-toggle`、`#cull-focus-toggle`：≥1000 宽「图标 + 文字」小按钮，≤999 宽只有图标；打开时 `--accent-soft` 底、`aria-pressed="true"`。

**筛选提示条 `#cull-filter-banner`**：工具行下面整宽一条，`--accent-solid` 底白字（醒目），筛选图标 + `#cull-filter-text`（省略号 + `title`）+ 右侧白底 `#cull-filter-clear`「清除筛选」。失焦复核也用这一条（文案前加「复核：……」）。画布 `CullFilter820`、`FocusReview1080`。

**提示条 `#cull-notice-slot`**：提示条（`#notice` 被移到这里显示）放在白底条里（不放在深灰照片区上，保证对比度），整宽，内边距 8/12，下边 1px。选片时插卡：信息样式「已插入素材卡 F:\ SONY_VIDEO。仍在选片；要拷贝时点左边的「拷卡」。」，**不跳转**。画布 `CullGrid1080`。

**照片区 `#cull-center` / `.cull-grid-wrap`：背景一律 `--photo-bg`**（网格、列表、大图都是）。
- 网格 `#cull-grid[data-layout=grid]`：内边距 10、间距 8、`repeat(auto-fill, minmax(var(--cell), 1fr))`（`--cell` 由 `#cull-size` 决定）。格子 `.cell`（`data-path`）：`--photo-cell` 底、圆角 6、内边距 6；`.cell-box` 正方形，缩略图 `img.thumb` 按比例居中（`object-fit: contain`）；下面 `.cell-name` 11px `--photo-text-2` 居中省略号。
  - 叠加徽标（半透明黑底 `rgba(0,0,0,.62)`、白字、10px/600、圆角 4、高 18）：左上 `.badge-rating`（`--star` 色星星）；右上 `.badge-label`（12px 彩色圆点 + 2px 暗描边）；`.badge-pair`「R+J」在标签左边；左下类型「CR3 / JPG / DNG」；右下 `.badge-video`（播放三角 + 时长）；拒绝：缩略图透明度 .35 + 左上红色 × 徽标。
  - **打标状态**（右下）：保存中 `#7A5A10` 底 + 旋转图标「保存中」；未保存 `#A12828` 底 + 警告图标「未保存」。
  - 选中 `.cell.selected`：`--photo-cell-sel` 底 + 2px `--accent-solid` 描边；焦点格再外加 2px 半透明白圈。
  - 失焦：`.badge-focus` 底部横条「疑似失焦」+ 4px 程度条（`#E8AE4A`）；保留：右上蓝色「保留 K」。
- 列表 `#cull-grid[data-layout=list]`（`cull-list`）：`#cull-list-head` 表头（白底，点表头排序，当前列加箭头），行高 32，奇偶行 `--photo-cell` / `--photo-bg`，文字 `--photo-text`；选中行 `--photo-cell-sel` 底 + 整行 1px `--accent-solid` 内描边（不用左侧彩条）。列多时横向滚动，表头同步（layout-check 白名单已有）。
- 大图 `#cull-loupe`（画布 `CullLoupe1080`）：`#loupe-stage` 弹性高、居中显示适应大小的图；`#loupe-caption`（26 高，11px：文件名 · 第几张 · 星级 · 拍摄时间 · 快门 · 光圈 · ISO）；底部缩略图条 = `#cull-grid[data-layout=strip]`，高 88、底色 `--photo-strip`、横向一行、格子 84 宽。
- `#cull-message`：照片区中间的说明（空文件夹、未连接、筛选后为空），`--photo-text-2`。

**右侧面板 `#cull-panels`**（白底、左边 1px、宽 272/236，可同时开多个，纵向排、整体滚动）：
- 筛选 `#cull-filter-panel`：标题行「筛选」+ `#cull-filter-reset`（文字按钮）；`#cull-facets`：每类 `.facet-group`（11/600 `--text-3` 类名）+ 选项行（14px 复选框 + 名称省略号 + 右侧 `.facet-count`）。颜色标签选项前加 9px 色点。
- 信息 `#cull-info-panel`：两列 dl（标签 `--text-3` / 值省略号）：文件名、拍摄时间、相机、镜头、焦距、光圈、快门、ISO、尺寸、大小、配对、标记。打标失败时面板底部加红色小框「这张没保存：文件只读。显示的是文件里的真实标记」（画布 `CullInfoMarks1080`）。`#cull-info-empty` 无选择时。
- 失焦筛查 `#cull-focus-panel`（画布 `FocusReview1080`）：标题行「失焦筛查」+ **`.tag-experimental`「试验性」橙色描边胶囊（始终可见）**；`.focus-note`「按画面最清晰的地方判断，结果只是建议。准确度还没有用真实样张验证，删除前请复核。」（11px，常驻）；范围单选（当前文件夹 / 当前筛选结果 / 选中的）、`#focus-kinds`、`#focus-force`、`#focus-start` / `#focus-cancel`；`#focus-progress`（细进度条 + 剩余时间）；严格程度标题 + `#focus-strictness-value`、`#focus-levels` 三段分段控件（宽松 / 标准 / 严格）+ `#focus-strictness` 滑块；`#focus-counts`（疑似失焦 / 无法判断 / 清晰 / 未分析 / 保留）；`focus.keep_hint`；`#focus-review`（开关按钮）；`#focus-delete`（红色实心小按钮「一键删除疑似失焦（19）…」；`keep_error` 非空时禁用并显示 `#focus-keep-error`）。分析完成后，范围那几项可以收成一行摘要「范围：当前文件夹 · JPEG 和 RAW」+「重新分析」（新键 `focus.scope_summary`；可选，放不下时才做）。

**底栏 `.cull-foot`（32，白底，上边 1px）**：`#cull-selection`（「已选 3 个 · 72.4 MB」）→ `#cull-mark-status`（图标 + 文字；保存中 `--warn`、全部已保存 `--ok`、失败 `--danger`；最多占 55% 宽，省略号 + `title`）→ **`#cull-banner`（从照片区上方移来，11px `--text-3` + 信息图标，省略号 + `title`，例如「2 个 .xmp 找不到对应的照片」）** → 弹性空白 → **`#task-bar`（移进底栏右侧）**。

**任务条 `#task-bar`**（`data-status`）：
- 空闲：只有 `#task-title` 11px `--text-3`「没有进行中的任务」（**文字保留**，walk-sections 要读）。
- 进行中：`--accent-soft` 底的 24 高胶囊：`#task-error-badge`（出错时，16px 红圆「!」）+ `#task-title`（600）+ `#task-progress`（64×4 细条，`#task-fill`）+ `#task-percent` + `#task-detail`（≤999 宽时隐藏，内容仍更新）+ `#task-view`「去拷卡查看」文字按钮。
- 出错：立刻变成错误样式（`--danger-soft` 底 + 徽标），同时 `#nav-copy-badge` 出现，并在 `#cull-notice-slot` 弹错误提示（`task.toast.*`）。画布 `CullLoupe1080`。

### 3.9 全屏预览 `#viewer`（画布 `Viewer1080`）

- 铺满窗口（盖住日志），底色 `--viewer-bg`，文字 `--photo-text`。
- 顶栏（44，`rgba(30,30,30,.92)`）：`#viewer-name`（600）· `#viewer-position`「37 / 199」· `#viewer-rating`（`--star`）· `#viewer-label`（色点）· `#viewer-mark-status`（保存中 / 已保存 / 失败，颜色同底栏）· `#viewer-focus`（失焦标记）· 弹性空白 · 缩放胶囊「适应 / 100%」（新键 `viewer.zoom.fit`）· `#viewer-capture`。
- `#viewer-stage`：图片居中；100% 时可拖动。
- **`#viewer-note`（来源标注）：画面顶部居中的胶囊**，深琥珀底 `#4A3A14`、`#FFE3A3` 文字、信息图标：「显示的是同名 JPEG（IMG_4005.JPG）」/「预览分辨率有限：100% 下无法判断对焦」。`note_code` 非空就一直显示，不自动消失。
- `#viewer-hint`（底栏 34）：键帽样式提示（空格 / Esc 关闭 · ← → 上一张 / 下一张 · 单击 适应 ↔ 100% · 1–5 / 6–9 / X 打标）。
- 视频：`#viewer-video` 居中、`#viewer-video-bar`（进度 + 时间）；放不了时 `#viewer-message`（居中深灰卡片 + 原因 + `#viewer-open-external` 主按钮）。

### 3.10 右键菜单 `#mark-menu`

白底（深色 `--surface`）、`--sh-pop`、圆角 10、项高 30、右侧灰色快捷键提示；分组：星级 1–5 / 清除星级 · 五种颜色（紫色只在这里）/ 清除标签 · 拒绝 · 撤销 / 重做 · 保留（K）· 同步标记… · 删除…（红字）。

### 3.11 选片对话框

- **DNG 确认 `#mark-dng`**（窄对话框，`role="alertdialog"`，画布 `Dng820`）：标题带警告图标「Lightroom 读不到 DNG 的标记」；`#mark-dng-text`（粗体数量）；详细说明；底部左 `#mark-dng-cancel`，右 `#mark-dng-deny`「不给 DNG 打标」、`#mark-dng-allow`（主按钮）「写 sidecar」。等待确认时相关格子显示「等待确认」小标记（不做先显示）。
- **删除 `#del-modal`**（画布 `Delete820`）：标题带垃圾桶图标「删除到回收站」；`#del-summary`（粗体数量 + 大小）；`#del-refused`（红框，被拒时，确认按钮禁用）；`#del-pairs-row` / `#del-pairs`（**默认不勾**）+ `#del-pairs-label`；`#del-sidecars`、`#del-ignored`、`#del-focus`（11px）；`#del-list-toggle` 文字按钮 + `#del-list`（缩略图清单：每项 92 宽 `.del-item`，深灰底，缩略图 + 文件名，角色标记「配对」「RAW .xmp」）；`#del-result`（结果：`#del-result-note` + `#del-result-list` 逐个列出没删成和保留的）；**信息框「删掉的文件在系统回收站里，可以还原。本软件不会永久删除任何文件，也不会清空回收站。」**（`delete.where`，常驻）；底部 `#del-cancel`、`#del-confirm`（红色实心「把 3 个移到回收站」）。
- **同步 `#sync-modal`**（画布 `Sync1080`）：标题带同步图标；方向分段控件（整宽）；范围单选 + `#sync-include-sub-row`（一行，可换行）；`#sync-status`；`#sync-counts`（描边表格：将同步（表头行加粗）、冲突、未配对、目标被锁定、来源无标记已跳过、已一致）；`#sync-conflicts`（警告框：说明「不勾就不覆盖」+ `#sync-overwrite-all` + `#sync-conflict-list` 每个冲突一个**默认不勾**的复选框，写「现在 ★★，将改为黄色标签」）；`#sync-will` / `#sync-unpaired`（带原因）/ `#sync-locked` 可展开；`sync.note`（只复制来源有的标记，来源没标记不清除目标；Ctrl+Z 整次撤销）；底部 `#sync-cancel`、`#sync-confirm`（主按钮「同步 12 个」）。
- **一键删除疑似失焦**：复用 `#del-modal`（画布 `FocusDelete820`）：标题后加「试验性」胶囊；`#del-focus`「在看得见的 199 个文件里：疑似失焦 25 个……」；描边表格：疑似失焦 25 → − 用 K 保留的 3 → − 打过星或标签的 3 → **将移到回收站 19 · 456.2 MB**（表头样式）→ 无法判断（永远不删）1 → 未分析（永远不删）10 → 清晰 163；配对复选框默认不勾；信息框「结果只是建议……删掉的在回收站里可以还原」；底部 取消 /「把 19 个移到回收站」。`keep_error` 非空时根本打不开（面板按钮已禁用）。

### 3.12 对话框通用规则（`.modal > .sheet`）

- 遮罩 `--scrim` 盖整个窗口（含日志），对话框居中，宽 560（窄 440），**最高 `calc(100vh − 48px)`**；结构：头部（标题 17/600，内边距 18/22/8）→ 内容 `overflow: auto`（内边距 6/22/14，间距 12）→ **底部按钮栏固定在对话框底部**（上边 1px，内边距 12/22），所以 620 高时内容再多，确认 / 取消也看得见。
- 按钮顺序：取消在左、确认在右（危险操作确认按钮红色实心）。打开时焦点到第一个可操作控件（清卡、删除：到「取消」）；Esc 关闭（进行中的除外）；Tab 只在对话框内循环。不用 `alert/confirm/prompt`。

### 3.13 设置页 `#settings`（画布 `Settings1080`）

- 仍是 `.modal`，但对话框铺满窗口（四周留 20px），宽高 100%：头部「设置」+ 右侧 11px 说明「预设立即生效；其它改动点保存后生效」；左侧 **`#set-nav`（新增）** 188 宽导航（常规 / 存储 / 拷贝 / 识别规则 / 已记住的卡 / 选片 / 拷贝记录），点击**滚动到对应小节**（不是切换标签页：所有控件始终在 DOM 里、可见，走查脚本不用改）；右侧单列滚动内容；底部 `#set-cancel`、`#set-save`。
- 小节样式：小节标题 12/600 `--text-2` + 灰色注释；内容放在描边圆角 10 的 `.group-box` 里，每行 `.list-row` 之间 1px 分隔。
- 内容与 id（顺序）：语言 `#set-language`（`#set-language-error`）→ 存储根目录 `#set-root` + 状态 + `#set-root-btn` → 存储预设 `#set-presets`（每行 `.preset-row`：图标、`.preset-name`/`.preset-path`、`.preset-state`、改名、`.preset-delete`；**删除两步**：第一次点变红色实心「确认删除」并在下面插一行警告 `.preset-warning`「只删这个快捷方式，不动硬盘上的文件。再点一次「确认删除」。」）、`#set-presets-empty`、新增行 `#set-preset-name` + `#set-preset-add`「添加文件夹…」、`#set-preset-error` → 目录布局（单选两项）与哈希 `#set-hash` 并排（≤999 宽时上下排）→ 识别规则表 `#set-rules`（`#set-rule-add`、`#set-rule-reset`）→ 已记住的卡 `#set-known`（移除两步「确认移除？」，说明「卡被格式化后序列号会变」）→ 相机管理规则 `#set-mgmt`（「未经真实卡验证」用 `--warn` 小胶囊）→ 拷贝记录 `#set-sessions`（每条「查看校验清单」）→ DNG `#set-dng` → 缩略图缓存 `#set-cache-*` → `#set-error`（红色，多行，保存失败时显示，设置页不关）。

### 3.14 其它状态（没单独出图）

| 状态 | 怎么做 |
|---|---|
| 首次运行 `#first-run` | 窄对话框（3.12），没有关闭按钮：48px 文件夹图标、标题、两行说明、`#first-run-error`、整宽主按钮 `#btn-first-root`、11px 底注。背后界面照常画但不可操作。 |
| 没有卡（`empty`） | 侧栏 `#card-empty`；主区标题「CardCopy」，`.scroll` 里一张居中大卡片：SD 图标 +「插入 SD 卡（读卡器）…」+ 呼吸点「正在自动检测」+ 次要按钮「手动添加素材卡…」（调同一个处理函数）。操作区照常显示，开始按钮禁用、原因「请先选择一张卡」。 |
| 弱身份卡 / 认不出的文件 / 相机管理文件 | 弱身份：侧栏卡片小标签 + 标题栏胶囊 + `#weak-box`；认不出的文件：`#unknown-box`（画布 `CopyReady820`）；相机管理文件：`#scan-excluded` 展开清单。 |
| 备份对比不完整 | `#class-incomplete` 警告框在分段条上方。 |
| 首次准备备份索引 | `#index-bar`（3.2）。 |
| 全部此前已校验 | 结果直接出现，步骤条不闪。 |
| 拷贝中止 / 已取消 | 结果框（3.4）。 |
| 完整核实进行中 / 结束 | `#class-box` 底部一行变成：`#btn-verify-cancel` + `#verify-status`（进度文字）+ 4px 绿色细条；结束后 `#verify-failures` 描边列表。 |
| 快速格式化被拒 / 本地磁盘要勾选 | 清卡确认框 9、11 项。 |
| 清卡完成 | 结果框：绿色图标「清卡完成」、统计小块（删除 / 跳过 / 失败）、新序列号、`#btn-eject`。 |
| 选片根目录未连接 | 3.7。 |
| 全屏视频 | 3.9。 |
| 删除被拒 / 删除结果 | `#del-refused` / `#del-result`（3.11）。 |
| 失焦分析进行中 | 面板里 `#focus-progress`，格子上还没结果的不显示标记。 |
| 模拟后端面板 `.mock-panel` | 行为不改。样式：右上角浮层，`--surface` 底、`--sh-pop`、圆角 12；顶部正中的「模拟后端」按钮改为 `--warn-soft` 底 `--warn` 字的小胶囊（不再是亮橙色）。 |

---

## 4. 日志面板与选片的共处；任务条、徽标、提示条的位置

- `#log-panel` 固定在窗口最底部、整窗宽（栏目切换条下面也是它）。
- **收起**（**默认**，状态记住，沿用现有记忆方式）：高 30 的一条：`#log-toggle`（向上箭头 +「运行日志」）· `#log-count`（「6 条」）· 有未读警告 / 错误时出现 `WARN n` / `ERROR n` 小胶囊（新键 `log.unseen_warn` / `log.unseen_error`；展开即清零）· **`#log-last`（新增）**：最新一行（时间 · 级别色 · 内容，等宽 11px，省略号）。收起时日志仍是「实时」的，最新一行一直在变，且只占 30px，几乎不占照片区。
- **展开**：头部同一行（箭头朝下，右侧「自动滚动」开关 `#log-follow`），下面 `#log`（等宽 11px，行高 1.75；时间 `--text-3`、级别定宽 44px：INFO `--accent`、WARN `--warn`、ERROR `--danger`、DEBUG `--text-3` 不加粗）；默认 150 高，拖上边缘 `#log-resizer` 调到 96–35vh；最多 1000 条。展开时它占的是整窗底部，选片的照片区相应变矮（画布 `CullFilter820`：820×620 下照片区仍有约 340px）。
- **默认收起**是这次的改动：日志对拍摄现场的使用者是噪音，出问题时有胶囊计数和提示条提醒。日志里的内容和 `#log` 元素都还在 DOM 里（`text('#log')` 照常能读）。
- 任务条：选片底栏右侧（3.8）。拷卡栏目不需要任务条（进度就在主区）。
- 徽标：`#nav-copy-badge` 在栏目切换的「拷卡」按钮右上角；`#task-error-badge` 在任务条最左。
- 提示条：拷卡在标题栏下方 `.notice-wrap`；选片在工具行 / 筛选提示条下方 `#cull-notice-slot`。都在文档流里，不浮在内容上。

---

## 5. 元素 id 与 class

### 5.1 保留的 id（全部沿用，不改名）

任务书第九节列出的 id **全部保留**，含义不变：

- 拷卡：`btn-start` `start-hint` `project` `date` `preview` `exists-box` `first-run` `btn-first-root` `btn-add-manual` `btn-settings` `version` `result-box` `result-title` `result-summary` `result-folders` `result-failures` `result-excluded` `result-excluded-list` `btn-new` `btn-retry` `btn-clear` `btn-card-clear` `btn-verify` `verify-status` `verify-failures` `progress-box` `progress-title` `progress-stats` `btn-cancel` `card-list` `card-details` `class-box` `class-list` `scope-box` `scope-summary` `scope-suspect` `scope-culled` `scan-summary` `scan-excluded` `scan-excluded-list` `unknown-box` `grouping-box` `group-list` `group-totals` `tz-select` `camera-list` `loose-box` `loose-target` `loose-apply` `loose-all` `index-bar` `index-text` `index-cancel` `index-resume` `root-path` `root-state` `btn-root-menu` `root-menu` `root-menu-list` `btn-change-root` `notice` `notice-text` `log` `log-panel`
- 清卡：`clear-modal` `clear-checking` `clear-refused` `clear-confirm` `clear-cancel` `clear-final` `clear-culled` `clear-culled-check` `clear-verify-*`（`-text` `-track` `-fill` `-cancel` `-run` `-failures`）`clear-count-list` `clear-kept-list` `clear-unconfirmed-list` `clear-warn` `btn-eject` `btn-manifest`
- 选片：`nav-copy` `nav-cull` `nav-copy-badge` `view-copy` `view-cull` `cull-grid` `cull-tree` `cull-views`（`.view-btn[data-view]`）`cull-sort` `cull-sort-dir` `cull-size` `cull-include-sub` `cull-filter-toggle` `cull-facets` `cull-filter-banner` `cull-filter-clear` `cull-info-toggle` `cull-focus-toggle` `cull-focus-panel` `cull-sync` `cull-selection` `cull-message` `cull-mark-status` `cull-root-button` `cull-root-path` `loupe-stage` `viewer` `viewer-stage` `viewer-video` `viewer-note` `viewer-message` `mark-menu` `mark-dng`（`-allow` `-deny` `-cancel`）`sync-modal` `sync-confirm` `sync-cancel` `del-modal` `del-confirm` `del-cancel` `del-pairs` `del-list` `del-list-toggle` `del-refused` `focus-start` `focus-levels` `focus-strictness` `focus-counts` `focus-review` `focus-delete` `task-bar` `task-title` `task-error-badge`
- 设置：`settings` `set-save` `set-cancel` `set-error` `set-language` `set-presets` `set-preset-name` `set-preset-add` `set-rules` `set-rule-add` `set-known` `set-mgmt` `set-sessions` `set-hash` `set-dng` `set-cache-*`
- `index.html` 里现有的其它 id（`card-count` `card-empty` `root-name` `main-title` `main-chip` `copy-notice-slot` `notice-icon` `notice-close` `phase-steps` `progress-dot` `progress-pct` `progress-files` `bar-fill` `st-*` `progress-file` `retry-note` `result-icon` `result-excluded-title` `card-info` `weak-box` `weak-title` `weak-detail` `class-status` `class-incomplete` `class-reasons` `class-note` `btn-verify-cancel` `form` `single-fields` `date-note` `btn-today` `group-*` `tz-note` `loose-title` `loose-list` `scan-box` `unknown-title` `unknown-list` `scan-excluded-title` `scope-suspect-row` `scope-suspect-text` `scope-suspect-why` `scope-culled-row` `scope-culled-text` `scope-left` `cull-root-*` `cull-path` `cull-count` `cull-filter-text` `cull-notice-slot` `cull-banner` `cull-center` `cull-loupe` `loupe-caption` `cull-list-head` `cull-list-row` `cull-canvas` `cull-panels` `cull-info-*` `cull-filter-panel` `cull-filter-reset` `focus-*` `task-progress` `task-fill` `task-percent` `task-detail` `task-view` `log-resizer` `log-toggle` `log-count` `log-follow` `viewer-*` `mark-dng-title` `mark-dng-text` `del-*` `sync-*` `first-run-title` `first-run-error` `set-*` `clear-*`）也全部保留。

### 5.2 位置变化、新增或改动的元素

| 元素 | 变化 | 原因 | 可能影响的走查脚本 |
|---|---|---|---|
| `#btn-settings`、`#version` | 从拷卡侧栏底部移到栏目切换条底部 | 设置是全局的，选片也要进；侧栏更干净 | 只按 id 点击 / 读文字（`cdp`、`mock-demo`、`walk-*` 等 9 个），**无需改**；`walk-language` 的 `.sb-link` 溢出检查不再包含它（不影响通过） |
| `#btn-card-clear` | 从备份对比区移到主区标题栏右侧 | 不放在「已备份」数字旁，避免暗示已备份就能清 | `walk-clear`、`walk-language`、`mock-demo` 按 id 点击，**无需改** |
| `#card-info` | 默认收起，新增 **`#card-info-toggle`**（详情 / 收起）；`#weak-box` 不随收起隐藏 | 首屏更短；识别依据移到标题栏 `#main-sub` | `walkthrough` 只查 `#card-info` 可见，**无需改**；如有脚本读 `#card-details` 的 `innerText`，需先展开或改读 `textContent` |
| **`#main-sub`**（新增） | 标题栏第二行：识别依据 · 文件数 · 大小 | 卡的关键信息不用展开就能看到 | — |
| **`#copy-dock`**（新增容器） | 固定在拷卡主区底部；`#single-fields`（含 `#project` `#date` `#btn-today` `#preview` `#date-note`）、`#exists-box`、`#btn-start`、`#start-hint` 移进来 | 首屏可达性（2.2） | 都按 id 驱动，**无需改**；`#form` 里不再有这些元素——若有脚本用 `#form #project` 这类后代选择器需改（目前统计没有） |
| **`#dock-summary`**（新增） | 多文件夹模式下操作区的汇总行 | 多文件夹时操作区不空 | — |
| `#form` | 只装「③ 文件夹」：模式切换 + `#grouping-box` | 同上 | `walk-grouping` 用 `#grouping-box`，无需改 |
| `#scan-box`、`#scope-box` | 顺序：`#scope-box` 在前，`#scan-box` 放进它的下半部分 | 「拷什么」和「卡上有什么不拷」放一起 | 按 id，无需改 |
| `#loose-box` | 移到 `#group-list` 上方 | 阻止开始的问题先处理 | 按 id，无需改 |
| `#cull-include-sub` | 从预览区标题行移到文件夹树头 | 和树放在一起 | `walk-cull-tree` 按 id，无需改 |
| `#task-bar` | 从预览区底部单独一行移进 `.cull-foot` 右侧；空闲时只显示 `#task-title` 文字 | 省一行（28px）给照片 | `walk-sections`（读 `#task-title`、`#task-detail` 的 `textContent`）、`walk-language`、`mock-demo`（读 `data-status`）——**无需改**；≤999 宽 `#task-detail` 用 CSS 隐藏但仍更新文字 |
| `#cull-banner` | 从照片区上方移进 `.cull-foot`，样式变成灰色小字 | 不常用的提醒不该占整行橙色条 | `mock-demo` 查 `.hidden`，**无需改** |
| `.view-btn` | 只显示图标，文字改为 `data-i18n-label`（`aria-label` + `title`） | 820 宽放得下 | `walk-views` 等只点击；`walk-language` 溢出检查对无文字按钮恒通过，**无需改** |
| `#cull-sort-dir` | 只显示图标，「升序 ↑ / 降序 ↓」进 `aria-label` + `title` | 同上 | `walk-views`、`walk-fullscreen` 只点击，**无需改**；若有脚本读它的 `textContent` 判断方向，改读 `aria-label` |
| `#cull-filter-toggle` `#cull-info-toggle` `#cull-focus-toggle` | ≤999 宽只显示图标 | 同上 | 只点击，无需改 |
| `#notice`（选片里） | 显示在 `#cull-notice-slot` 白底条里 | 深灰照片区上对比度不够 | `.notice-wrap` 保留给拷卡；无需改 |
| **`#log-last`**（新增） | 日志收起时的最新一行，在 `#log-panel` 内 | 收起也能看到实时日志 | `mock-demo` 的「隐藏日志面板后查语言」把它一起隐藏，**无需改** |
| 日志默认收起 | `#log-panel` 默认收起（记住用户选择） | 首屏更干净 | 未发现依赖日志默认展开的断言；`walkthrough` / `walk-clear` 读 `#log` 文字不受影响 |
| **`#set-nav`**（新增） | 设置页左侧小节导航（锚点滚动） | 设置项多，820 下也能快速定位 | — |
| `#root-state` | 已连接时也显示 | 「存储根目录与它的状态始终可见」 | `walk-presets` 等读它的文字 / 类，若有断言「已连接时隐藏」需改（目前统计里只读内容） |
| `#root-menu` | 从按钮上方弹出 | 侧栏底部向下没有空间 | `layout-check` 把它当最上层检查，位置变化不影响 |

**走查脚本改动预估：0 个必须改**；上表标「若有…需改」的几处由开发 agent 在跑全套走查时确认。

### 5.3 走查依赖的 class（保留，不改名）

`.cell` `.cell-box` `.cell-row` `img.thumb` `.thumbs` `.badge-rating` `.badge-label` `.badge-video` `.badge-pair` `.badge-focus` `.tree-row` `.tree-name` `.tree-toggle` `.view-btn` `.group-card` `.group-name` `.group-path` `.group-photos` `.group-meta` `.group-exists` `.group-append` `.group-skip` `.group-pick` `.group-title` `.gap-box` `.gap-split` `.shot-split` `.merge-previous` `.edge-thumbs` `.camera-offset` `.camera-apply` `.result-folder` `.class-files` `.class-body` `.unverified` `.root-menu-item` `.root-menu-name` `.root-menu-path` `.root-menu-state` `.root-menu-empty` `.preset-row` `.preset-name` `.preset-path` `.preset-state` `.preset-delete` `.preset-warning` `.del-item` `.facet` `.facet-group` `.facet-count` `.focus-note` `.focus-bar` `.tag-experimental` `.main-head` `.notice-wrap` `.scroll` `.modal` `.sheet` `.seg`（`label.seg > input + span`）`.stat-label` `.tile-label` `.sb-link` `.rail-btn` `.task-title` `.cull-count` `.mock-panel` `.mock-toggle` `.hidden` `.sr-only` `.num` `.flex` `.flat`，以及 `#class-list [data-category]`、`.cell[data-path]`、`.cell[data-focus]`、`.cell[data-pair]`。

### 5.4 画布 class → 实现 class 对照

画布为了画图用了短名，实现时**套在现有 class 上**，不要引入画布的名字：

| 画布 | 实现 |
|---|---|
| `.head` | `header.main-head` |
| `.side` | `aside.sidebar` |
| `.tside` | `aside.cull-side` |
| `.dock` | `#copy-dock`（新） |
| `.panel` | `section.panel` |
| `.ptitle` / `.step` | `.panel-title` + 新 `.step` |
| `.seg` + `input:checked + span` | 现有 `.segmented > label.seg > input + span` |
| `.callout.warn/danger/info/ok` | 现有 `.warn-box` / `.refused` / 新 `.info-box` `.ok-box` |
| `.chip` / `.chip.exp` | `.chip` / `.tag-experimental` |
| `.tl` | `.tile`（标签 `.tile-label`） |
| `.stat > span` | `.stat-label` |
| `.ct`（描边表格） | `.count-list`（清卡、同步、失焦计数） |
| `.flist` | `.failures` / `.file-list` |
| `.ctools` / `.chead` / `.cfoot` | `.cull-tools` / `.cull-head` / `.cull-foot` |
| `.well` | `.cull-grid-wrap` + `#cull-grid` |
| `.ovl.st-saving` / `.st-failed` / `.st-keep` | 格子上的打标状态标记（沿用 `marks.js` 现有 class，换样式） |
| `.scrim` + `.sheet` | `.modal` + `.sheet` |
| `.vtop` / `.vnote` / `.vhint` | `.viewer-top` / `.viewer-note` / `.viewer-hint` |
| `.snav` | `#set-nav`（新） |
| `.log-bar` / `.log-lines` / `#log-last` | `.log-head` / `#log` / `#log-last`（新） |

### 5.5 新增的语言键（中英两份都加，`i18n-lint --strict` 要过）

| 键 | 英文 | 中文 |
|---|---|---|
| `card.info.more` / `card.info.less` | Details / Less | 详情 / 收起 |
| `card.info.summary` | `{label} · serial {serial} · {fs} · {capacity}, {used} used` | `{label} · 序列号 {serial} · {fs} · {capacity}，已用 {used}` |
| `main.sub` | `Detected by {basis} · {files} files · {size}` | `识别依据：{basis} · {files} 个文件 · {size}` |
| `mode.title` | Folders | 文件夹 |
| `dock.label` | Destination and start | 目标与开始 |
| `dock.multi_summary` | `{groups} folders · {files} files · {size} (full paths under "Folders" above)` | `{groups} 个文件夹 · {files} 个文件 · {size}（各组完整路径见上方「文件夹」）` |
| `clear.no_cancel` | Clearing cannot be cancelled | 清卡不能取消 |
| `clear.verify_wait` | Verifying; you can confirm when it finishes | 核实进行中，结束后才能确认 |
| `clear.verify_hint` | Counts are checked again after verification; files backed up earlier may become clearable. | 核实结束后会重新预检，数量会更新；之前备份过的也可能变成可清除。 |
| `cull.tree.title` | Folders | 文件夹 |
| `log.unseen_warn` / `log.unseen_error` | `{count} WARN` / `{count} ERROR` | 同英文（级别名是技术名词，加入 `i18n-whitelist.json`） |
| `viewer.zoom.fit` | Fit | 适应 |
| `focus.scope_summary`（可选） | `Scope: {scope} · {kinds}` | `范围：{scope} · {kinds}` |
| `settings.nav.*` | General / Storage / Copying / Card rules / Remembered cards / Culling / Copy records | 常规 / 存储 / 拷贝 / 识别规则 / 已记住的卡 / 选片 / 拷贝记录 |
| `settings.saved_hint` | Presets apply immediately; other changes apply when you save | 预设立即生效；其它改动点保存后生效 |

---

## 6. 中英文长度风险点

| 位置 | 风险 | 处理 |
|---|---|---|
| 拷卡主区 544 宽（820 窗口） | 英文整体长 | 所有行内文字：省略号 + `title`，或允许换行；控件行 `flex-wrap` |
| 分段控件：单 / 多文件夹（「Everything into one folder / Split into several folders」≈370px）、拷贝范围、同名追加 / 换名 | 标题行放不下 | 标题行 `flex-wrap: wrap`，控件换到标题下面一行；控件本身 `white-space: nowrap`、不压缩 |
| 清卡方式分段（「Delete media files (recommended)」≈230px） | 对话框 516 内宽的一半刚好 | 整宽分段，每段 `flex: 1`、居中；超出时换行为两行（允许） |
| `#start-hint` 原因（最长「Waiting for the backup comparison (or choose "Copy everything")」） | 按钮左侧空间 ≈330px | 最多 2 行、右对齐、`title` 全文 |
| `#preview` 目标路径（中文项目名 + 深层路径） | 很长 | 最多 2 行 `break-all`，`title` 全文 |
| `#exists-box` 说明 | 英文约 140 字符 | 820 下 2 行，计入 2.2 的高度预算 |
| 备份对比五类名称（「Possibly backed up (content not verified)」） | 和数量挤一行 | 名称 `flex: 1` 省略号 + `title`，数量 `nowrap` 不压缩 |
| 标题栏 `#main-sub`、`#main-chip` | 识别依据很长（用户起的规则名） | `#main-sub` 省略号 + `title`；胶囊 `nowrap` |
| 结果操作按钮（「Copy these files again」「Show checksum record」） | 一行放不下 | `.actions` `flex-wrap: wrap`，间距 8 |
| 选片标题行「Sync marks…」「Delete…」+ 文件夹名 | 544 宽 | 文件夹名省略号；两个按钮不压缩 |
| 工具行开关（「Focus check」） | 放不下 | ≤999 宽只显示图标 |
| `#cull-sort` 选中项（「Date modified」/「按修改时间」） | layout-check 查下拉框文字溢出 | 宽 118 起（≥ 最长选项 + 箭头），不要再窄 |
| 失焦面板计数「Kept (K, rated or labelled)」、范围单选 | 236 宽面板 | 计数名可换行，数字右对齐 `nowrap` |
| 任务条（「Verification did not fully pass」+ 细条 + 百分比 + 「View in Copy」） | 底栏 544 宽 | `#task-title` 最大 180 省略号 + `title`；≤999 宽隐藏 `#task-detail`；`#cull-mark-status` 最多 55% |
| 筛选提示条文字 | 很长 | 省略号 + `title`，「清除筛选」按钮不压缩 |
| 树里的文件夹名、根目录名 | 212 宽 | 省略号 + `title` |
| 存储状态「Cannot be confirmed: 原因」 | 侧栏窄 | 最多 2 行 |
| 栏目切换按钮文字（Settings / 设置） | 52 宽按钮 | 11px「Settings」≈44px，放得下；若以后加长用 `title` + 省略号 |
| 对话框底部（「Move 19 to Recycle Bin」+ 取消 + 左侧状态说明） | 516 内宽 | 左侧说明省略号 + `title`；按钮不压缩 |
| 设置页导航（「Remembered cards」） | 188 宽 | 省略号 + `title`；≤999 宽导航 148 宽 |
| 同步范围单选 + 「Include subfolders」 | 一行放不下 | `flex-wrap`，行距 6 |
| 格子文件名 | 网格窄格 | 省略号（已有），`title` 全名 |

---

## 7. 安全规则逐条对照（任务书第五节）

| # | 规则 | 设计里的位置 | 画布 |
|---|---|---|---|
| 1.1 | 没有根目录先引导选择 | `#first-run` 对话框，无关闭按钮（3.14） | — |
| 1.2 | 根目录与状态始终可见 | 侧栏 `.root-box`：名称、路径、`#root-state` 一直显示（含已连接） | 所有拷卡画板 |
| 1.3 | 只有 connected 能开始；禁用 + 原因；不自动换位置 | `#btn-start` 禁用 + `#start-hint`；下拉非 connected 项置灰 | `PresetMenu820` |
| 1.4 | 删除预设写明只删快捷方式 | 设置页两步删除 + `.preset-warning` | `Settings1080` |
| 2.1 | 卡自动出现 / 消失、选中规则、统计中 | `#card-list`（「统计中…」） | — |
| 2.2 | 文件夹来源可移除（不删文件） | 卡片右侧 × 按钮，`aria-label` 写明 | — |
| 2.3 | 手动添加显示 message、fixed_disk 额外提醒 | 提示条 `#notice`（警告样式） | — |
| 2.4 | 卡详情全部字段 + 弱身份提示 | `#card-info` 展开 + `#main-sub`；`#weak-box` 不随收起隐藏 | `Main` |
| 3.1 | 扫描预览、认不出的文件选拷 / 不拷（默认拷，说明影响格式化） | `#scan-box`、`#unknown-box` | `CopyReady820` |
| 3.2 | 默认只拷新素材；疑似 / 删过的分别列原因、默认不拷、可一键加入 | `#scope-box` | `Main`、`CopyReady820` |
| 3.3 | 分组：时区、每组路径 / 时间 / 相机 / 数量 / 大小；时间未知必须分配；已存在逐组追加 / 换名 | `#grouping-box`（`#loose-box` 置顶） | `Grouping1080` |
| 3.4 | 单文件夹：项目名、日期、今天、120ms 预览、错误 | `#copy-dock` | 所有拷卡画板 |
| 3.5 | 同名文件夹二选一、说明不覆盖、路径变了重置 | `#exists-box` 在操作区 | `Exists820` |
| 3.6 | 开始按钮各种禁用 + 旁边写原因 | `#start-hint` 紧贴按钮左侧 | `Exists820`、`Grouping1080`、`Success1080` |
| 4.1 | 阶段、进度、统计、当前文件、校验换色从 0、可取消 | `#progress-box` | `Copying1080`、`Verifying820` |
| 4.2 | 拷贝期间禁用项目名、日期、换卡、改根目录、手动添加、设置 | 侧栏 / 操作区 / 栏目条禁用 | `Copying1080` |
| 5.1 | 已取消 / 中止文案 | `#result-box` | — |
| 5.2 | 成功统计、保存位置、不拷清单、校验清单、清卡入口；失败清单 + 重新拷贝 | `#result-box` | `Success1080`、`VerifyFail1080` |
| 5.3 | 结束后新预览返回前开始按钮禁用 | 操作区原因「正在检查目标文件夹……」 | `Success1080` |
| 6.1 | **「已备份」不等于可以清卡，不得暗示** | 清卡按钮移出备份对比区；`#class-note` 常驻说明；校验失败时不显示 `#btn-clear` | `Main`、`VerifyFail1080` |
| 6.2 | 清卡用确认框；两种方式，删除推荐默认 | `#clear-modal` 分段控件 | `ClearConfirm1080` |
| 6.3 | 打开时自动完整核实，进度、可取消 / 继续，结束后重新预检 | `#clear-verify` | `ClearConfirm1080` |
| 6.4 | 分项写清数量；删过的**单独勾选**（默认不勾）+ culled_note；保留按原因；相机管理文件；找不到的 | `#clear-breakdown`、`#clear-culled`、`#clear-management` | `ClearConfirm1080` |
| 6.5 | allowed=false：不能清卡 + 原因，确认禁用；格式化被拒逐条 + 没确认清单 | `#clear-refused`、`#clear-unconfirmed` | `ClearRefused820` |
| 6.6 | extra_warning 勾选后才可确认；弱身份等待说明 | `#clear-warn` + `#clear-ack`；`#clear-weak` | — |
| 6.7 | 红色写明删除后无法恢复；expected 带回；拒绝时错误显示在确认框里 | `#clear-final`（红色粗体）；`#clear-refused` | `ClearConfirm1080` |
| 6.8 | 清卡进度、格式化提示 UAC、**不提供取消**；结果、重试、安全弹出、同一批不能再清 | `#progress-box`（红色、无取消、「清卡不能取消」）；`#result-box` | `Clearing1080` |
| 7.1 | 打标先显示后确认；saved 前不显示已保存；failed 恢复真实值 + 原因；格子标记 + 状态行 | 格子「保存中 / 未保存」；`#cull-mark-status`；信息面板失败说明；全屏 `#viewer-mark-status` | `CullInfoMarks1080`、`Viewer1080` |
| 7.2 | **DNG 第一次打标弹应用内确认框** | `#mark-dng`（不是一行说明文字） | `Dng820` |
| 7.3 | 筛选视图打标后停在下一张 | 行为沿用，不受布局影响 | — |
| 7.4 | 同步预览各类数量清单；冲突默认不覆盖；来源无标记不清除；可撤销 | `#sync-modal` | `Sync1080` |
| 7.5 | **删除只进回收站**；数量、大小、缩略图清单、.xmp 个数；**配对默认不勾**；被拒不能确认；token 带回；结果逐个列 | `#del-modal`（`delete.where` 常驻） | `Delete820` |
| 7.6 | **失焦标明「试验性」**、不宣称准确度；严格程度前端换算；保留与星级独立；一键删除范围写清；无法判断 / 没分析永不删；keep_error 禁用 | `.tag-experimental` 在面板标题和确认框标题都有；`.focus-note` 常驻；确认框表格 | `FocusReview1080`、`FocusDelete820` |
| 8 | 语言立即生效；规则表；已记住的卡两步移除；保存失败显示在设置页 | `#settings`（3.13） | `Settings1080` |
| 9 | 页面内提示区三种样式 | `#notice`（拷卡 `.notice-wrap`、选片 `#cull-notice-slot`） | `CullGrid1080`、`Tokens` |

---

## 8. 820×620 自检

| 状态 | 高度预算（620） | 结论 |
|---|---|---|
| 拷卡就绪（日志收起） | 标题 56 + 操作区 194 + 日志 30 → `.scroll` 340 | ✓ 开始按钮、目标路径首屏可见（`CopyReady820`） |
| 同名文件夹已存在（日志收起 / 拉满 217） | 56 + 296 + 30 → 238；拉满时 56 + 296 + 217 → 51 | ✓ 按钮始终可见（`Exists820`） |
| 多文件夹 | 56 + 113 + 30 → 421 | ✓ |
| 拷贝 / 校验中 | 进度卡约 190（3 列统计 + 当前文件一行）在 `.scroll` 顶部；操作区 194 | ✓ 进度整块可见（`Verifying820`） |
| 清卡确认框 / 格式化被拒 | 对话框最高 572；底部按钮栏固定，内容滚动 | ✓（`ClearRefused820`） |
| 选片网格 + 筛选面板 + 日志展开 112 | 标题 44 + 工具 44 + 提示条 34 + 底栏 32 + 日志 112 → 照片区 354，宽 308（2 列） | ✓（`CullFilter820`） |
| 选片对话框（删除 / DNG / 一键删除） | 同清卡对话框 | ✓（`Delete820`、`Dng820`、`FocusDelete820`） |
| 预设下拉 | 从按钮向上弹出，高约 230，侧栏上方有 ≥300 空间 | ✓（`PresetMenu820`） |
| 设置页 | 对话框 780×580，导航 148 宽 + 内容滚动，底部按钮固定 | ✓（未单独出图，按 3.13） |
| 全屏 | 铺满，顶栏 44 + 底栏 34 | ✓ |

开发完成后用 `layout-check`（两种语言 × 两种窗口）复核溢出和重叠；用 2.2 第 5 条断言首屏可达性。照片区背景用 `getComputedStyle` 读到 `rgb(43, 43, 43)`，饱和度 0%。

---

## 9. 值得做、但这次不做的想法

1. **文件夹树键盘操作**（↑↓ 移动、→ 展开 / ← 收起、回车打开）：任务书允许加，不占用现有键；建议实现时顺手做，若时间不够留到下一轮。
2. **日志按栏目分别记住展开状态**（拷卡默认展开、选片默认收起）：这次为了风险小只记一个状态。
3. **手动切换浅 / 深色**（不跟随系统）：需要新的配置项。
4. 完成后**在资源管理器中打开项目文件夹**、**Windows 通知 / 任务栏进度**、**项目名记忆补全**、**拷贝前预估剩余空间**、**日志筛选与导出**、**清卡后提醒在相机里格式化**（沿用上一轮交付说明的清单，都需要后端或配置支持）。
5. 选片列表视图的**列选择**（显示 / 隐藏列、拖动列宽并记住）。
6. 失焦复核时**两张并排对比**（同一时刻的连拍里挑最清楚的）：只用前端现有数据就能做，但交互量大。
7. 设置页小节导航在滚动时**自动高亮当前小节**。

---

## 10. 设计决策（无人值守，自行选择）

| # | 决策 | 理由 |
|---|---|---|
| 1 | 不用账户里的设计系统（「Apple-Inspired Design System」「Claude Warm Editorial」），自定一套令牌 | 软件只能用随包的 Albert Sans + Noto Sans SC，且 CSP 不许外部资源；套设计系统会带进别的字体和组件，落地时还要拆。上一轮苹果风格里好的部分（左侧栏、大号进度、浅 / 深色、圆角卡片）保留 |
| 2 | 画板按窗口尺寸固定宽高，不做成流式页面 | 验收按 1080×800 / 820×620 两个尺寸断言，固定画板最直接对照 |
| 3 | **目标路径和开始按钮放进固定在底部的操作区** | 用结构保证首屏可达，而不是靠内容「刚好放得下」；按钮位置在所有状态下一致 |
| 4 | （已被 DECISIONS V3-5 取代：任务期间换成专注视图）进度 / 结果放在可滚动区最上面，而不是另开一个固定区 | 固定区在 620 高时会和操作区一起把表单挤没；放在滚动区顶部同样不会被表单变化挤走 |
| 5 | 日志**默认收起**，收起时显示最新一行 + 未读警告 / 错误计数；只记一个展开状态 | 首屏干净、照片区大；仍是实时的；单一状态风险最小 |
| 6 | 设置入口和版本号移到栏目切换条 | 设置对两个栏目都有用；侧栏只放卡和存储位置 |
| 7 | 「清卡…」移到标题栏，`#class-note` 常驻，校验失败时不给清卡入口 | 落实「已备份 ≠ 可清卡」 |
| 8 | 卡片信息默认收起，关键信息进标题栏第二行，弱身份提示不收起 | 首屏短；安全相关的提示不被藏起来 |
| 9 | ①②③ 小序号 | 给第一次用的人一个自上而下的阅读顺序，成本很低 |
| 10 | 视图切换、排序方向只用图标；面板开关窄窗口只用图标 | 820 宽英文放得下，不截断 |
| 11 | 任务条并入选片底栏，空闲文字保留 | 省一整行给照片，不破坏走查 |
| 12 | `#cull-banner`（孤立 .xmp）降级为底栏灰色小字 | 不常用信息不该是整行橙色条 |
| 13 | 照片区固定 `#2B2B2B`（饱和度 0%），浅 / 深色一样；全屏 `#161616` | 满足 R18.11；暗灰是 Lightroom / Bridge 用户熟悉的看片环境 |
| 14 | 提示条留在文档流里，不做浮动 toast | 浮层会和按钮重叠，被 layout-check 判错 |
| 15 | 选片里的提示条放在白底条里 | 深灰照片区上浅蓝提示对比度不够（自检截图发现） |
| 16 | 「包含子文件夹」放到树头 | 它决定点树时怎么列文件 |
| 17 | 设置页导航用锚点滚动，不做标签页 | 所有控件一直在 DOM 里，走查脚本不用改 |
| 18 | 存储状态（含已连接、剩余空间）一直显示 | 任务书要求状态始终可见 |
| 19 | 预设下拉向上弹出 | 控件在侧栏底部 |
| 20 | 额外画了 DNG 确认框画板（任务书没列进必画清单） | 安全规则要求它「有明确位置」 |
| 21 | 一键删除疑似失焦复用 `#del-modal`，不新做对话框 | 后端流程本来就和 `delete_files` 一样，少一套界面少一套风险 |
