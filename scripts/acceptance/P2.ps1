# 第二轮 P2「干净导出、记录外置与配对后缀」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P2.ps1 [-SkipRealCard] [-SkipUi]
# 逐条打印 P2-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# P2-1 要先运行 scripts\make-fixtures.ps1（只读复制 D:\Projects 的参考数据，约 40 GB）。
# 它再拷一遍约 20 GB 到 .pipeline\testdata\work\（结束自动删除），本机约 7–10 分钟。
# 全部清卡相关用例只用模拟平台和虚拟卡；界面走查用独立的配置和 WebView2 目录。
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

# ---------- P2-1 / P2-2 真实卡副本 ----------

$fixtures = Join-Path $root '.pipeline\testdata\fixtures'
if ($SkipRealCard) {
    Write-Output 'P2-1 SKIP(按参数 -SkipRealCard 跳过，需单独运行)  真实卡副本导出'
} elseif (-not (Test-Path -LiteralPath (Join-Path $fixtures 'realcard-full\DCIM'))) {
    Write-Result 'P2-1' $false '没有测试素材 realcard-full：先运行 scripts\make-fixtures.ps1'
} else {
    $env:CARDCOPY_FIXTURES = $fixtures
    $r = Invoke-Tool 'cargo test -p cardcopy-core --release --test r1_clean_export -- --ignored real_card_full --nocapture'
    $ok = ($r.Code -eq 0) -and ((Get-Passed $r.Text) -eq 1)
    $timing = @($r.Lines | Where-Object { $_ -match '拷贝并校验|独立核对' }) -join '；'
    Write-Result 'P2-1' $ok "真实卡副本：项目文件夹只有 104_FUJI、111D7200，1137 个素材 BLAKE3 一致，FFDB 与 NIKON001.DSC 在预览、报告、日志中列出。$timing"
    if (-not $ok) { Write-Tail $r }
    $env:CARDCOPY_FIXTURES = $null
}

Test-Filtered 'P2-2a' '-p cardcopy-app' 'scan_preview_lists_excluded' 1 '服务层：开始前预览和结束后报告都列出不拷贝的文件及原因代码'
Test-Filtered 'P2-2b' '-p cardcopy-core --test r1_clean_export' 'excluded_files_are_listed_before_and_after_and_logged' 1 '不拷贝的项在计划、报告、清单和日志里都有记录'
Test-Filtered 'P2-3' '-p cardcopy-core --test r1_clean_export' 'sony_and_unknown_ext' 1 '索尼等素材目录内任何扩展名都拷贝'
Test-Filtered 'P2-4a' '-p cardcopy-core --test r1_clean_export' 'unknown_policy' 1 '不认识的文件：默认拷贝；skip 时不拷并记为用户选择；没看过的不跳过'
Test-Filtered 'P2-4b' '-p cardcopy-core --test r1_clean_export' 'clearing' 1 '清卡衔接：相机管理文件不阻止清卡'
Test-Filtered 'P2-4c' '-p cardcopy-core --test r1_clean_export' 'skipped_unknown_files_block_format' 1 '清卡衔接：用户不拷的文件阻止格式化、删除模式下保留'
Test-Filtered 'P2-4d' '-p cardcopy-core --test r1_clean_export' 'rules_are_frozen' 1 '清卡按拷贝时的分类规则核对（拷贝后改规则不能放行格式化）'
Test-Filtered 'P2-5a' '-p cardcopy-core --test r1_clean_export' 'no_software_files' 1 '正常拷贝、取消续传、隔离重拷后项目文件夹里都没有软件文件'
Test-Filtered 'P2-5b' '-p cardcopy --test phase1' '' 4 'CLI 端到端（含杀进程后续传）'
Test-Filtered 'P2-6' '-p cardcopy-core --test r5_suffix' '' 10 '配对后缀：同组 RAW/JPG/sidecar 后缀一致，旧文件逐字节不变'
Test-Filtered 'P2-7' '-p cardcopy-core --test r1_clean_export' 'legacy_folder_untouched' 1 '旧导出里的 manifest.json、.cardcopy 不读、不改、不删'
Test-Filtered 'P2-8' '-p cardcopy-core --test copy_plan' '' 5 '多目标计划：全部校验、按目标分组、取消后续传不重拷、空间预检覆盖整个计划'

# ---------- P2-9 界面走查 ----------

if ($SkipUi) {
    Write-Output 'P2-9 SKIP(按参数 -SkipUi 跳过，需单独运行)  界面走查'
} else {
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walkthrough'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge 56)
    Write-Result 'P2-9' $ok "界面走查：$checks 项检查通过（原有 56 项加本阶段新增），退出码 $($r.Code)"
    if (-not $ok) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
}

# ---------- P2-10 回归 ----------

$r = Invoke-Tool 'cargo test --workspace'
$total = Get-Passed $r.Text
Write-Result 'P2-10a' (($r.Code -eq 0) -and ($total -ge 215)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
if ($r.Code -ne 0) { Write-Tail $r }

$r = Invoke-Tool 'node scripts/i18n-lint.mjs'
Write-Result 'P2-10b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

$r = Invoke-Tool 'node scripts/check-contract.mjs'
Write-Result 'P2-10c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

$phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
$section = ''
$m = [regex]::Match($phases, '(?ms)^## 第二轮 P2.*?(?=^## |\z)')
if ($m.Success) { $section = $m.Value }
$docOk = $section.Contains('修改过的旧测试') -and $section.Contains('full_copy_flow_like_the_ui')
Write-Result 'P2-10d' $docOk 'docs/PHASES.md 有「第二轮 P2」小节并列出修改过的旧测试及原因'

if ($script:failed -gt 0) {
    Write-Output "P2 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P2 验收：全部 PASS'
exit 0
