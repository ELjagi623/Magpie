# 第二轮 P4「本地备份索引与已备份识别」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P4.ps1 [-SkipRealCard] [-SkipPerf] [-SkipUi]
# 逐条打印 P4-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# P4-1、P4-2 用真实素材的副本（只读）：先运行 scripts\make-fixtures.ps1。
# P4-8 用合成的性能素材 fixtures\lib100k（约 700 MB）和 card2000，缺了会自动生成。
param(
    [switch]$SkipRealCard,
    [switch]$SkipPerf,
    [switch]$SkipUi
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

function Get-Passed([string]$text) {
    $passed = 0
    foreach ($m in [regex]::Matches($text, 'test result: ok\. (\d+) passed')) { $passed += [int]$m.Groups[1].Value }
    return $passed
}

function Write-Tail($result) {
    $result.Lines | Where-Object { $_ -match 'FAILED|panicked|^error|left:|right:|SKIP' } | Select-Object -First 30 |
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

$fixtures = Join-Path $root '.pipeline\testdata\fixtures'

# 需要素材的慢测（--ignored）：要求恰好跑了 1 个测试并通过；$show 匹配的输出行打印出来。
function Test-Slow([string]$id, [string]$cargoArgs, [string]$filter, [string]$show, [string]$what) {
    $env:CARDCOPY_FIXTURES = $fixtures
    $r = Invoke-Tool "cargo test $cargoArgs --release $filter -- --ignored --nocapture"
    $env:CARDCOPY_FIXTURES = $null
    $ok = ($r.Code -eq 0) -and ((Get-Passed $r.Text) -eq 1)
    Write-Result $id $ok $what
    $r.Lines | Where-Object { $_ -match $show } | ForEach-Object { Write-Output "    $_" }
    if (-not $ok) { Write-Tail $r }
}

# ---------- P4-1、P4-2 真实素材 ----------

if ($SkipRealCard) {
    Write-Output 'P4-1 SKIP(按参数 -SkipRealCard 跳过，需单独运行)  手动导出作为已有备份'
    Write-Output 'P4-2 SKIP(按参数 -SkipRealCard 跳过，需单独运行)  在软件外删除本地文件'
} elseif (-not ((Test-Path -LiteralPath (Join-Path $fixtures 'realcard-full\DCIM')) -and (Test-Path -LiteralPath (Join-Path $fixtures 'campus-copy')))) {
    Write-Result 'P4-1' $false '没有测试素材 realcard-full / campus-copy：先运行 scripts\make-fixtures.ps1'
    Write-Result 'P4-2' $false '没有测试素材 realcard-full / campus-copy：先运行 scripts\make-fixtures.ps1'
} else {
    Test-Slow 'P4-1' '-p cardcopy-core --test r3_classify_real' 'manual_export' '^分类|匹配到的|改写过的' '手动导出作为已有备份：新素材 0；108 张改写过的 JPG 全部是疑似（内容不一致）；其余为疑似或已备份；每个结果给出本地文件夹'
    Test-Slow 'P4-2' '-p cardcopy-core --test r3_classify_real' 'deleted_locally' '新素材恰好' '软件外删掉 5 组 JPG+RAF 和 1 个 MOV（运行中、关闭时各一次）：恰好这 11 个是新素材'
}

Test-Filtered 'P4-3' '-p cardcopy-core --test r3_classify' 'rename_move' 1 '项目文件夹改名、移到另一层（运行中、重启后、关闭时改）分类结果不变'

Test-Filtered 'P4-4' '-p cardcopy-core --test r5_names' '' 5 '同名不同内容（含同大小不同拍摄时间、不同机身）全部是新素材并拷在旧文件旁边；本地改名的同内容文件认得出'

Test-Filtered 'P4-5' '-p cardcopy-core --test r3_classify' 'stale_index' 1 '索引不知情时删改本地文件、删除或损坏索引库：对应素材不是已备份；索引库自动重建；记录文件不变'
Test-Filtered 'P4-5b' '-p cardcopy-core --test r3_classify -- index_errors unavailable_root the_card_never culled' '' 4 '保守性：索引库只读或出错、记录读不出、根目录不可用、根目录在卡上时不认定已备份；删除记录只在本根目录有效'

Test-Filtered 'P4-6' '-p cardcopy-core --test r3_classify' 'multi_copy_and_provenance' 1 '本软件拷过的是已备份并列出两处副本；手动复制的是疑似（内容未核实）'

Test-Filtered 'P4-7' '-p cardcopy-core --test r4_preparing' '' 2 '准备进行中结果标为不完整、未匹配的算新素材、可以拷贝；取消后接着做'

# ---------- P4-8 性能 ----------

if ($SkipPerf) {
    Write-Output 'P4-8 SKIP(按参数 -SkipPerf 跳过，需单独运行)  10 万文件历史库性能'
} else {
    $ready = $true
    $b = Invoke-Tool 'cargo build --release -p cardcopy'
    if ($b.Code -ne 0) { $ready = $false; Write-Tail $b }
    $cli = Join-Path $root 'target\release\cardcopy.exe'
    $perfHome = Join-Path $root '.pipeline\testdata\home-p4-perfgen'
    foreach ($item in @(@('card2000', 'make-card', 2000), @('lib100k', 'make-library', 100000))) {
        $dir = Join-Path $fixtures $item[0]
        if ($ready -and -not (Test-Path -LiteralPath $dir)) {
            Write-Output "    生成 $($item[0])……"
            $g = Invoke-Tool "`"$cli`" --home `"$perfHome`" dev $($item[1]) `"$dir`" --files $($item[2])"
            if ($g.Code -ne 0) { $ready = $false; Write-Tail $g }
        }
    }
    if (-not $ready) {
        Write-Result 'P4-8' $false '性能素材没有准备好'
    } else {
        Test-Slow 'P4-8a' '-p cardcopy-core --test r4_perf' '' '取消时|首次准备|重启对账|次插卡|中位数' '10 万文件库 + 2000 文件卡：插卡到分类结果中位数不超过 10 秒；第二次插卡读本地字节数在上限内；首次准备可取消、重启后接着做'
        Test-Slow 'P4-8b' '-p cardcopy-app' 'perf_init_state' '启动索引' '首次准备期间启动不阻塞，init_state 不超过 500 毫秒返回'
    }
}

Test-Filtered 'P4-9' '-p cardcopy-core --test r4_no_foreign_writes' '' 2 '准备与分类结束后卡和项目文件夹逐字节不变；数据目录和旧隔离区不算备份'

# ---------- P4-10 界面走查 ----------

if ($SkipUi) {
    Write-Output 'P4-10 SKIP(按参数 -SkipUi 跳过，需单独运行)  备份对比界面走查'
} else {
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-classify'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root '.pipeline\testdata\walk-out\walk-classify') -Filter '*.png' -ErrorAction SilentlyContinue).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge 24) -and ($shots -ge 9)
    Write-Result 'P4-10' $ok "备份对比界面走查：$checks 项检查通过（分类统计、不完整提示、匹配文件夹、进度与取消、帧间隔不超过 100 毫秒），截图在 .pipeline\testdata\walk-out\walk-classify，退出码 $($r.Code)"
    $r.Lines | Where-Object { $_ -match '帧记录' } | ForEach-Object { Write-Output "    $_" }
    if (-not $ok) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
}

# ---------- 回归 ----------

$r = Invoke-Tool 'cargo test --workspace'
$total = Get-Passed $r.Text
Write-Result 'P4-回归a' (($r.Code -eq 0) -and ($total -ge 280)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
if ($r.Code -ne 0) { Write-Tail $r }

$r = Invoke-Tool 'node scripts/i18n-lint.mjs'
Write-Result 'P4-回归b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

$r = Invoke-Tool 'node scripts/check-contract.mjs'
Write-Result 'P4-回归c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

$phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
$docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P4.*?修改过的旧测试')
Write-Result 'P4-回归d' $docOk 'docs/PHASES.md 有「第二轮 P4」小节并说明修改过的旧测试'

if ($script:failed -gt 0) {
    Write-Output "P4 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P4 验收：全部 PASS'
exit 0
