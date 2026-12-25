# 第二轮 P13「界面整体重新设计（Claude Design）」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P13.ps1 [-SkipRegression] [-SkipPerf] [-SkipMock] [-OnlyLang zh|en]
# 逐条打印 P13-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# - 走查经 scripts\run-walk.ps1 启动程序（独立 CARDCOPY_HOME、WEBVIEW2_USER_DATA_FOLDER，都在 .pipeline\testdata\ 下）；
#   走查只在确认框上点「取消」，清卡、删除只在 .pipeline\testdata\ 下的虚拟卡和副本上做，不碰真实磁盘。
# - mock-demo 自己启动一个无头 Edge（用户数据目录在 .pipeline\testdata\ 下），结束时只按它自己的 PID 结束进程树。
# - P13-1（T8 回归）：cargo test --workspace + 全部走查，-Lang zh 与 -Lang en 各一遍。walk-classify、walk-clear、
#   walk-grouping 的断言里写死了中文界面文字（P2–P5 写的，不随语言切换），只能在中文下跑；这三条流程的英文界面
#   由 walk-i18n -Lang en 覆盖（分组、备份对比、核实、清卡拒绝都在它的状态清单里）。layout-check 与 layout-r18
#   一次运行里自己会切换两种语言。
# - P13-8、P13-9 是界面视觉项，由测试 agent 人工看截图 / 实际操作（截图见 .pipeline\testdata\walk-out\walk-i18n、layout-check、layout-r18）。
param(
    [switch]$SkipRegression,
    [switch]$SkipPerf,
    [switch]$SkipMock,
    [ValidateSet('', 'zh', 'en')][string]$OnlyLang = ''
)

$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location -LiteralPath $root

$script:failed = 0

function Invoke-Tool([string]$commandLine) {
    # 让 cmd 合并 stderr：PowerShell 5.1 直接重定向原生程序的 stderr 会误报错误。
    $lines = @(cmd /c "$commandLine 2>&1")
    return [pscustomobject]@{ Code = $LASTEXITCODE; Lines = $lines; Text = ($lines -join "`n") }
}

function Write-Result([string]$id, [bool]$ok, [string]$why) {
    if ($ok) {
        Write-Output "$id PASS  $why"
    } else {
        Write-Output "$id FAIL  $why"
        $script:failed++
    }
}

function Save-Failure([string]$name, $lines) {
    $log = Join-Path $root ".pipeline\testdata\p13-failure-$name-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff').log"
    [System.IO.File]::WriteAllLines($log, [string[]]$lines)
    Write-Host "    完整输出：$log"
}

function Get-Passed([string]$text) {
    $passed = 0
    foreach ($m in [regex]::Matches($text, 'test result: ok\. (\d+) passed')) { $passed += [int]$m.Groups[1].Value }
    return $passed
}

# 运行一个走查；返回退出码、输出。
function Invoke-Walk([string]$walk, [string]$lang, [switch]$Release) {
    $langArg = if ($lang) { "-Lang $lang" } else { '' }
    $rel = if ($Release) { '-Release' } else { '' }
    $r = Invoke-Tool "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk $walk $langArg $rel"
    if ($r.Code -ne 0) {
        $r.Lines | Where-Object { $_ -match 'FAIL|✘|Error|错误|检查失败|等待超时' } | Select-Object -First 15 | ForEach-Object { Write-Output "    $_" }
        Save-Failure "$walk-$lang" $r.Lines
    }
    return $r
}

$langs = if ($OnlyLang) { @($OnlyLang) } else { @('zh', 'en') }

# ---------- P13-2 / P13-3 / P13-7 布局结构、首屏可达、照片区中性（layout-r18，一次运行里两种语言、两种窗口） ----------
$lr = Invoke-Walk 'layout-r18' 'zh'
$lrSummary = $lr.Lines | Where-Object { $_ -match '^layout-r18：' } | Select-Object -Last 1
foreach ($id in 'P13-2', 'P13-3', 'P13-7') {
    $pass = @($lr.Lines | Where-Object { $_ -match "^PASS  \[$id\]" }).Count
    $fail = @($lr.Lines | Where-Object { $_ -match "^FAIL  \[$id\]" })
    $what = switch ($id) {
        'P13-2' { '最左栏目切换且可切换；根目录 ▾ 在路径右侧并弹出预设；选片从左到右 栏目 → 文件夹树 → 预览区（按元素位置）' }
        'P13-3' { '1080×800 与 820×620、中英文、日志收起 / 拉满 / 同名提示时，目标路径与「开始拷贝」在首屏、未遮挡、不用滚动' }
        'P13-7' { '网格、列表、大图、缩略图条、全屏背景 HSL 饱和度 < 10%（浅色、深色）' }
    }
    Write-Result $id (($lr.Code -eq 0) -and ($pass -gt 0) -and ($fail.Count -eq 0)) "$what（PASS $pass 项；$lrSummary）"
    $fail | Select-Object -First 5 | ForEach-Object { Write-Output "    $_" }
}

# ---------- P13-4 最小窗口（layout-check：两种语言 × 两种窗口） ----------
$lc = Invoke-Walk 'layout-check' 'zh'
$summary = $lc.Lines | Where-Object { $_ -match '^layout-check：' } | Select-Object -Last 1
Write-Result 'P13-4' ($lc.Code -eq 0) "820×620 与 1080×800、中英文、各状态无溢出无重叠：$summary"

# ---------- P13-6 安全与资源 ----------
$conf = Get-Content -LiteralPath (Join-Path $root 'app\src-tauri\tauri.conf.json') -Raw -Encoding UTF8 | ConvertFrom-Json
$cspNow = $conf.app.security.csp
$base = Invoke-Tool 'git show refs/pipeline/cp10:app/src-tauri/tauri.conf.json'
$cspBase = $null
if ($base.Code -eq 0) { $cspBase = ($base.Text | ConvertFrom-Json).app.security.csp }
function Split-Csp([string]$csp) {
    $map = @{}
    foreach ($d in ($csp -split ';')) {
        $parts = @($d.Trim() -split '\s+' | Where-Object { $_ })
        if ($parts.Count) { $map[$parts[0]] = @($parts | Select-Object -Skip 1) }
    }
    return $map
}
$cspOk = $false
$cspWhy = '取不到 P12 版本（refs/pipeline/cp10）的 tauri.conf.json'
if ($cspBase) {
    $now = Split-Csp $cspNow
    $old = Split-Csp $cspBase
    $wider = @()
    foreach ($k in $now.Keys) {
        if (-not $old.ContainsKey($k)) { $wider += "新增指令 $k"; continue }
        foreach ($src in $now[$k]) { if ($old[$k] -notcontains $src) { $wider += "$k 多了 $src" } }
    }
    foreach ($k in $old.Keys) { if (-not $now.ContainsKey($k)) { $wider += "去掉了指令 $k（会退回 default-src）" } }
    $cspOk = $wider.Count -eq 0
    $cspWhy = if ($cspOk) { "CSP 与 P12 相同或更严：$cspNow" } else { "CSP 放宽了：$($wider -join '；')" }
}
# 前端静态文件里没有外部地址（data: 内嵌图标除外）；字体只从 fonts/ 加载。
$external = @()
# （许可证文本、README 里的出处网址不会被加载，不算；只查页面会加载的 .html / .css。）
foreach ($f in Get-ChildItem -LiteralPath (Join-Path $root 'app\ui') -Recurse -File | Where-Object { $_.Extension -in '.html', '.css' }) {
    $text = Get-Content -LiteralPath $f.FullName -Raw -Encoding UTF8
    foreach ($m in [regex]::Matches($text, '(?i)(https?:)?//[a-z0-9.-]+\.[a-z]{2,}[^\s"''<>)]*')) {
        if ($m.Value -notmatch 'www\.w3\.org/2000/svg') { $external += "$($f.Name): $($m.Value)" }
    }
}
$fontsOk = (Get-Content -LiteralPath (Join-Path $root 'app\ui\style.css') -Raw -Encoding UTF8) -match '"Albert Sans", "Noto Sans SC"'
Write-Result 'P13-6a' ($cspOk) $cspWhy
Write-Result 'P13-6b' (($external.Count -eq 0) -and $fontsOk) "index.html / style.css / fonts 里没有外部地址（$($external.Count) 处）；字体族只用随包的 Albert Sans + Noto Sans SC"
$external | Select-Object -First 5 | ForEach-Object { Write-Output "    $_" }

# ---------- P13-1 回归（T8）+ P13-6c 运行时网络与字体 ----------
if ($SkipRegression) {
    Write-Output 'P13-1 SKIP(按参数 -SkipRegression 跳过)'
    Write-Output 'P13-6c SKIP(依赖 P13-1 的 walk-i18n)'
} else {
    $r = Invoke-Tool 'node scripts/i18n-lint.mjs --strict'
    $u = Invoke-Tool 'node app/ui-test/unit/i18n.test.mjs'
    $c = Invoke-Tool 'node scripts/check-contract.mjs --strict'
    Write-Result 'P13-1a' (($r.Code -eq 0) -and ($u.Code -eq 0) -and ($c.Code -eq 0)) "i18n-lint --strict、前端词条单测、check-contract --strict（新增语言键中英两份）"

    $t = Invoke-Tool 'cargo test --workspace'
    $passed = Get-Passed $t.Text
    if ($t.Code -ne 0) { Save-Failure 'cargo' $t.Lines }
    Write-Result 'P13-1b' (($t.Code -eq 0) -and ($passed -ge 510)) "cargo test --workspace（通过 $passed 个，退出码 $($t.Code)）"

    $ok = $true
    foreach ($unit in 'filter', 'marks', 'focus', 'i18n') {
        $x = Invoke-Tool "node app/ui-test/unit/$unit.test.mjs"
        if ($x.Code -ne 0) { $ok = $false; Write-Output "    $unit.test 失败" }
    }
    Write-Result 'P13-1c' $ok '前端单测 filter、marks、focus、i18n'

    # 全部走查：中文一遍、英文一遍（只能中文的三条见文件头说明）。
    $all = @('walkthrough', 'walk-grouping', 'walk-classify', 'walk-clear', 'walk-presets', 'walk-sections', 'walk-cull-select',
        'walk-cull-tree', 'walk-views', 'walk-filter', 'walk-fullscreen', 'walk-video', 'walk-marks', 'walk-delete', 'walk-focus',
        'walk-i18n', 'walk-language')
    $zhOnly = @('walk-grouping', 'walk-classify', 'walk-clear')
    $walkFails = @()
    $walkRuns = 0
    $i18nLines = @()
    foreach ($lang in $langs) {
        foreach ($w in $all) {
            if ($lang -eq 'en' -and $zhOnly -contains $w) { continue }
            $x = Invoke-Walk $w $lang
            $walkRuns++
            if ($w -eq 'walk-i18n') { $i18nLines += $x.Lines }
            $tag = if ($x.Code -eq 0) { 'PASS' } else { 'FAIL'; $walkFails += "$w -Lang $lang" }
            Write-Output "    $tag  $w -Lang $lang"
        }
    }
    Write-Result 'P13-1d' ($walkFails.Count -eq 0) "全部走查 $walkRuns 次（$($langs -join ' / ')）$(if ($walkFails.Count) { '，失败：' + ($walkFails -join '、') } else { '全部通过' })"

    if ($SkipMock) {
        Write-Output 'P13-1e SKIP(按参数 -SkipMock 跳过；单独运行 node app/ui-test/mock-demo.mjs --scenes)'
    } else {
        $m = Invoke-Tool 'node app/ui-test/mock-demo.mjs --scenes'
        $pass = @($m.Lines | Where-Object { $_ -cmatch '^\[\w+\] PASS ' }).Count
        $fail = @($m.Lines | Where-Object { $_ -cmatch '^\[\w+\] FAIL ' })
        if ($m.Code -ne 0) { Save-Failure 'mock-demo' $m.Lines }
        Write-Result 'P13-1e' (($m.Code -eq 0) -and ($fail.Count -eq 0)) "模拟后端中英文全功能 + 全部 ?scene= 场景（PASS $pass 项，退出码 $($m.Code)）"
        $fail | Select-Object -First 10 | ForEach-Object { Write-Output "    $_" }
    }

    $net = @($i18nLines | Where-Object { $_ -match '^PASS .*(fonts\.check|Noto Sans SC|Albert Sans|非本地的网络请求)' })
    $netFail = @($i18nLines | Where-Object { $_ -match '^FAIL .*(fonts|Noto|Albert|网络)' })
    Write-Result 'P13-6c' (($net.Count -ge 4) -and ($netFail.Count -eq 0)) "walk-i18n：两种字体加载成功、中文用 Noto Sans SC、英文用 Albert Sans、没有非本地网络请求（相关 PASS $($net.Count) 行）"
}

# ---------- P13-5 性能复测（release） ----------
if ($SkipPerf) {
    Write-Output 'P13-5 SKIP(按参数 -SkipPerf 跳过)'
} else {
    $perfFails = @()
    foreach ($w in 'perf-browse', 'perf-fullscreen', 'perf-marks') {
        $x = Invoke-Walk $w '' -Release
        if ($x.Code -ne 0) { $perfFails += $w }
        $x.Lines | Where-Object { $_ -match '^✘' } | Select-Object -First 5 | ForEach-Object { Write-Output "    $w $_" }
    }
    Write-Result 'P13-5' ($perfFails.Count -eq 0) "perf-browse、perf-fullscreen、perf-marks（release）达到 P7 / P8 / P9 的阈值$(if ($perfFails.Count) { '；未达标：' + ($perfFails -join '、') })"
}

Write-Output 'P13-8 SKIP(界面视觉：测试 agent 对照 R18.10 清单看 walk-i18n / layout-check / layout-r18 的截图集，中英文各一张)'
Write-Output 'P13-9 SKIP(界面视觉：测试 agent 按两条路径实际操作，检查入口、文字与安全确认)'

if ($script:failed -gt 0) {
    Write-Output "P13 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P13 验收：全部 PASS'
exit 0
