# 第二轮 P3「拍摄信息读取与按时间分组」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P3.ps1 [-SkipRealCard] [-SkipUi]
# 逐条打印 P3-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# P3-1、P3-3 用真实相机素材的副本（只读）：先运行 scripts\make-fixtures.ps1。
# 时区相关用例全部显式传入时区，不依赖也不修改本机时区。
param(
    [switch]$SkipRealCard,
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
$hasFixtures = Test-Path -LiteralPath (Join-Path $fixtures 'realcard-full\DCIM')

# 真实素材的慢测：要求恰好跑了 1 个测试并通过。
function Test-Real([string]$id, [string]$testFile, [string]$show, [string]$what) {
    if ($SkipRealCard) {
        Write-Output "$id SKIP(按参数 -SkipRealCard 跳过，需单独运行)  $what"
        return
    }
    if (-not $hasFixtures) {
        Write-Result $id $false '没有测试素材 realcard-full：先运行 scripts\make-fixtures.ps1'
        return
    }
    $env:CARDCOPY_FIXTURES = $fixtures
    $r = Invoke-Tool "cargo test -p cardcopy-core --release --test $testFile -- --ignored --nocapture"
    $env:CARDCOPY_FIXTURES = $null
    $ok = ($r.Code -eq 0) -and ((Get-Passed $r.Text) -eq 1)
    $detail = @($r.Lines | Where-Object { $_ -match $show }) -join '；'
    Write-Result $id $ok "$what。$detail"
    if (-not $ok) { Write-Tail $r }
}

Test-Real 'P3-1' 'r2_media_real' '读取 |交叉核对' '真实样本：富士 JPG 带 +08:00、RAF 与 JPG 一致、尼康无偏移有亚秒、DSCF4347.MOV 时间正确、全部读到时间、每个文件读取不超过 256 KB'

Test-Filtered 'P3-2' '-p cardcopy-core --test r2_media_synthetic' '' 5 '合成的 NEF/ARW/DNG/CR2、CR3、moov 在末尾的 MP4 读出时间；截断和损坏的文件返回无时间且不崩溃'

Test-Real 'P3-3' 'r2_grouping_real' '个文件$' '真实卡分组（显示时区 UTC-6 与 UTC-7）：11/27 含 270 尼康 + 430 富士 JPG 及 RAF，DSCF4306 单独在 11/21，没有 11/28 分组'

Test-Filtered 'P3-4' '-p cardcopy-core --test r2_two_projects' '' 1 '同一天两个项目：有间隔提示，拆分命名后拷成两个文件夹，RAW 与 JPG 不分开，全部校验通过'

Test-Filtered 'P3-5a' '-p cardcopy-core --test r2_grouping_ops' '' 5 '合并 / 拆分 / 跳过 / 分配后每个拍摄组恰好一个去处；跳过的组不拷且阻止格式化；卡内容变化能发现'
Test-Filtered 'P3-5b' '-p cardcopy-app' 'grouping_start_requires_valid' 1 '服务层：时间未知未分配、版本过期、卡上文件数不符时拒绝开始且不建文件夹'

Test-Filtered 'P3-6' '-p cardcopy-core --test r2_camera_offset' '' 1 '相机时间校正：分组、排序、默认日期变化；卡上与拷出的文件逐字节、修改时间不变'

Test-Filtered 'P3-7' '-p cardcopy-core --test r2_midnight_and_default_date' '' 2 '跨午夜可合并成一个文件夹；单文件夹默认日期是主要拍摄日'

Test-Filtered 'P3-8' '-p cardcopy-app' 'grouped_copy_existing_target' 1 '已存在的目标文件夹：没按组决定追加或改名时拒绝开始，决定后只影响该组'

# ---------- P3-9 界面走查 ----------

if ($SkipUi) {
    Write-Output 'P3-9 SKIP(按参数 -SkipUi 跳过，需单独运行)  分组界面走查'
} else {
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-grouping'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root '.pipeline\testdata\walk-out\walk-grouping') -Filter '*.png' -ErrorAction SilentlyContinue).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge 39) -and ($shots -ge 8)
    Write-Result 'P3-9' $ok "分组界面走查：$checks 项检查通过，截图 $shots 张（.pipeline\testdata\walk-out\walk-grouping），退出码 $($r.Code)"
    if (-not $ok) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
}

# ---------- P3-10 回归 ----------

$r = Invoke-Tool 'cargo test --workspace'
$total = Get-Passed $r.Text
Write-Result 'P3-10a' (($r.Code -eq 0) -and ($total -ge 248)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
if ($r.Code -ne 0) { Write-Tail $r }

$r = Invoke-Tool 'node scripts/i18n-lint.mjs'
Write-Result 'P3-10b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

$r = Invoke-Tool 'node scripts/check-contract.mjs'
Write-Result 'P3-10c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

$phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
$section = ''
$m = [regex]::Match($phases, '(?ms)^## 第二轮 P3.*?(?=^## |\z)')
if ($m.Success) { $section = $m.Value }
$docOk = $section.Contains('修改过的旧测试') -and $section.Contains('copy_plan')
Write-Result 'P3-10d' $docOk 'docs/PHASES.md 有「第二轮 P3」小节并列出修改过的旧测试及原因'

if ($script:failed -gt 0) {
    Write-Output "P3 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P3 验收：全部 PASS'
exit 0
