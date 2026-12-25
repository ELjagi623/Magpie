# 第二轮 P7「两个栏目、文件夹树与缩略图浏览」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P7.ps1 [-SkipUi] [-SkipPerf] [-SkipRegression]
# 逐条打印 P7-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# P7-5、P7-10 需要测试素材（.pipeline\testdata\fixtures 下的 realcard-small、realcard-full、
# perf2000）。perf2000 缺少时本脚本用 make-fixtures.ps1 -PerfOnly 从 realcard-full 生成（只建
# 硬链接，不访问 D:\Projects）。卡、盘都用模拟平台和临时目录。
param(
    [switch]$SkipUi,
    [switch]$SkipPerf,
    [switch]$SkipRegression
)

$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location -LiteralPath $root
$fixtures = Join-Path $root '.pipeline\testdata\fixtures'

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

function Get-Passed([string]$text) {
    $passed = 0
    foreach ($m in [regex]::Matches($text, 'test result: ok\. (\d+) passed')) { $passed += [int]$m.Groups[1].Value }
    return $passed
}

function Write-Tail($result) {
    $result.Lines | Where-Object { $_ -match 'FAILED|panicked|^error|left:|right:' } | Select-Object -First 30 |
        ForEach-Object { Write-Output "    $_" }
}

# 运行按名字过滤的测试，要求实际通过数达到 $min（过滤词匹配不到任何测试时 cargo 也返回成功）。
function Test-Filtered([string]$id, [string]$cargoArgs, [string]$filter, [int]$min, [string]$what) {
    $r = Invoke-Tool "cargo test $cargoArgs $filter"
    $passed = Get-Passed $r.Text
    $ok = ($r.Code -eq 0) -and ($passed -ge $min)
    Write-Result $id $ok "$what（$(if ($filter) { "过滤词 $filter，" })通过 $passed 个测试，退出码 $($r.Code)）"
    if (-not $ok) { Write-Tail $r }
}

# 运行一个界面走查，要求退出码 0、通过的检查数和截图数达到下限。
function Invoke-Walk([string]$name, [int]$minChecks, [int]$minShots, [string]$extra = '') {
    $started = Get-Date
    $r = Invoke-Tool "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk $name $extra"
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root ".pipeline\testdata\walk-out\$name") -Filter '*.png' -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $started }).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge $minChecks) -and ($shots -ge $minShots)
    # 函数里不能用 Write-Output 打印：会混进返回值。
    if (-not $ok) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Host "    $_" } }
    return [pscustomobject]@{ Ok = $ok; Checks = $checks; Shots = $shots; Code = $r.Code; Lines = $r.Lines }
}

if ($SkipUi) {
    Write-Output 'P7-1 SKIP(按参数 -SkipUi 跳过，需单独运行 walk-sections)  栏目切换不打断任务'
    Write-Output 'P7-2 SKIP(按参数 -SkipUi 跳过，需单独运行 walk-sections)  选片时插卡'
} else {
    $w = Invoke-Walk 'walk-sections' 21 4
    Write-Result 'P7-1' $w.Ok "拷贝进行中切到选片进度持续更新；制造拷贝错误后选片里有错误徽标和提示；结果仍能查看（walk-sections $($w.Checks) 项，退出码 $($w.Code)）"
    Write-Result 'P7-2' $w.Ok '选片时添加虚拟卡：出现提示，当前栏目仍为选片（同一走查）'
}

$r1 = Invoke-Tool 'cargo test -p cardcopy-app cull_tree_and_listing'
$serviceOk = ($r1.Code -eq 0) -and ((Get-Passed $r1.Text) -ge 1)
if (-not $serviceOk) { Write-Tail $r1 }
if ($SkipUi) {
    Write-Result 'P7-3' $serviceOk '服务测试：懒加载、包含子文件夹开关、默认跟随拷卡、路径不能出根目录（界面走查按参数跳过）'
} else {
    $w = Invoke-Walk 'walk-cull-tree' 40 5
    Write-Result 'P7-3' ($serviceOk -and $w.Ok) "服务测试 cull_tree_and_listing + 走查 walk-cull-tree $($w.Checks) 项：展开 / 收起、包含子文件夹、默认等于拷卡根目录、外部改动 2 秒内反映、缓存设置（退出码 $($w.Code)）"
}

Test-Filtered 'P7-4' '-p cardcopy-app' 'cull_listing_integrity' 1 '条目数等于非 sidecar 文件数；.xmp 挂在 RAW 上；损坏 JPG、0 字节、未知扩展名都在并带原因；重新打开仍带原因'

if (-not (Test-Path -LiteralPath (Join-Path $fixtures 'realcard-small'))) {
    Write-Result 'P7-5' $false "缺少素材 $fixtures\realcard-small（scripts\make-fixtures.ps1）"
} else {
    $env:CARDCOPY_FIXTURES = $fixtures
    $r = Invoke-Tool 'cargo test -p cardcopy-core --release --test thumbs_formats -- --include-ignored --nocapture'
    $ok = ($r.Code -eq 0) -and ((Get-Passed $r.Text) -ge 3)
    Write-Result 'P7-5' $ok "真实富士 JPG / RAF / MOV、尼康 JPG 和合成 NEF / ARW / DNG / CR2 / CR3 缩略图；RAF 来自内嵌预览且与同名 JPG 一致；方向转正（通过 $(Get-Passed $r.Text) 个）"
    $r.Lines | Where-Object { $_ -match '全部生成|缩略图来自|用占位图|仅系统缩略图接口|带旋转标记|改方向标记' } | ForEach-Object { Write-Output "    $_" }
    if (-not $ok) { Write-Tail $r }
}

Test-Filtered 'P7-6' '-p cardcopy-core --test thumbs_cache' '' 5 '缓存只在 data\cache、项目文件夹和卡目录树不变；50 MB 上限不超过；清理后为空且能重新生成；滚过去的请求不占名额'

$r = Invoke-Tool 'cargo test -p cardcopy-app cull_watch -- --nocapture'
$ok = ($r.Code -eq 0) -and ((Get-Passed $r.Text) -ge 1)
Write-Result 'P7-7' $ok '打开的文件夹里新增、删除、改名、新建项目文件夹 2 秒内收到事件且列表正确'
$r.Lines | Where-Object { $_ -match '用时' } | ForEach-Object { Write-Output "    $_" }
if (-not $ok) { Write-Tail $r }

if ($SkipUi) {
    Write-Output 'P7-8 SKIP(按参数 -SkipUi 跳过，需单独运行 walk-cull-select)  选择操作'
} else {
    $w = Invoke-Walk 'walk-cull-select' 36 2
    Write-Result 'P7-8' $w.Ok "单击 / Ctrl / Shift / Ctrl+A / 方向键与资源管理器一致，已选数量和大小正确（walk-cull-select $($w.Checks) 项，退出码 $($w.Code)）"
}

Test-Filtered 'P7-9' '-p cardcopy-app' 'cull_state_persist' 1 '重启后恢复文件夹、展开节点、包含子文件夹、缩略图大小；选片改根目录后拷卡目标不变'

if ($SkipPerf -or $SkipUi) {
    Write-Output 'P7-10 SKIP(按参数跳过，需单独运行 run-walk.ps1 -Walk perf-browse -Release)  性能'
} else {
    if (-not (Test-Path -LiteralPath (Join-Path $fixtures 'perf2000'))) {
        Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\make-fixtures.ps1 -PerfOnly' | Out-Null
    }
    $w = Invoke-Walk 'perf-browse' 13 2 '-Release'
    Write-Result 'P7-10' $w.Ok "release 构建、2004 个文件：启动、首屏缩略图（空缓存 / 再次打开 / 大窗口）、滚动帧间隔、内存（退出码 $($w.Code)）"
    $w.Lines | Where-Object { $_ -match '启动到|打开|富士|滚|跳转|补齐|内存|缩略图缓存' -and $_ -notmatch 'INFO' } | ForEach-Object { Write-Output "    $_" }
}

Test-Filtered 'P7-11' '-p cardcopy-app' 'cull_write_lock' 1 '拷贝任务目标文件夹（和它的上级）任务期间锁定、结束后解锁；虚拟卡和自动识别的卡上的路径始终锁定'

# ---------- 附加 ----------

Test-Filtered 'P7-附a' '-p cardcopy-app' 'cull_releases' 2 '选片换位置、外置盘拔掉时关掉打开的文件夹并放开目录监视（模拟平台）'
Test-Filtered 'P7-附b' '-p cardcopy-app' 'cull_on_a_card_is_read_only_and_released_before_eject' 1 '浏览素材卡不写任何东西；弹出前先放开卡上的文件夹'

$r1 = Invoke-Tool 'cargo test -p cardcopy-core --lib browse::'
$r2 = Invoke-Tool 'cargo test -p cardcopy-core --lib thumbs::'
Write-Result 'P7-附c' (($r1.Code -eq 0) -and ((Get-Passed $r1.Text) -ge 5) -and ($r2.Code -eq 0) -and ((Get-Passed $r2.Text) -ge 5)) '单元测试：相对路径出不了根目录、sidecar 归属、坏缓存库重建、状态记忆容错、写保护范围、八种方向、淘汰顺序、清理不碰外来文件'
foreach ($x in @($r1, $r2)) { if ($x.Code -ne 0) { Write-Tail $x } }

# ---------- 回归 ----------

if ($SkipRegression) {
    Write-Output 'P7-回归 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $r = Invoke-Tool 'cargo test --workspace'
    $total = Get-Passed $r.Text
    Write-Result 'P7-回归a' (($r.Code -eq 0) -and ($total -ge 374)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
    if ($r.Code -ne 0) { Write-Tail $r }

    $r = Invoke-Tool 'node scripts/i18n-lint.mjs'
    Write-Result 'P7-回归b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

    $r = Invoke-Tool 'node scripts/check-contract.mjs'
    Write-Result 'P7-回归c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P7.*?怎么测.*?修改过的旧测试.*?已知')
    Write-Result 'P7-回归d' $docOk 'docs/PHASES.md 有「第二轮 P7」小节，写清做法、怎么测、修改过的旧测试和已知问题'
}

if ($script:failed -gt 0) {
    Write-Output "P7 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P7 验收：全部 PASS'
exit 0
