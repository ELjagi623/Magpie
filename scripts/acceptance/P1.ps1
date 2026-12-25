# 第二轮 P1「认卡身份与清卡资格地基」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P1.ps1
# 逐条打印 P1-<编号> PASS / FAIL；有 FAIL 时退出码为 1。
# 只用模拟平台和临时目录；唯一接触真实磁盘的是只读查询卷信息（volume_guid_present）。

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

# 运行按名字过滤的测试。过滤词匹配不到任何测试时 cargo 也返回成功，所以要核对实际通过数。
function Test-Filtered([string]$id, [string]$cargoArgs, [string]$filter, [string]$what) {
    $r = Invoke-Tool "cargo test $cargoArgs $filter"
    $passed = 0
    foreach ($m in [regex]::Matches($r.Text, 'test result: ok\. (\d+) passed')) {
        $passed += [int]$m.Groups[1].Value
    }
    $ok = ($r.Code -eq 0) -and ($passed -ge 1)
    Write-Result $id $ok "$what（过滤词 $filter，通过 $passed 个测试，退出码 $($r.Code)）"
    if (-not $ok) { $r.Lines | Select-Object -Last 40 | ForEach-Object { Write-Output "    $_" } }
}

$core = '-p cardcopy-core --test r6_identity'
Test-Filtered 'P1-1' $core 'swap_zero_serial' '序列号 0 的 A 换成 B：两种清卡都被拒绝，B 卡不变，格式化 0 次'
Test-Filtered 'P1-2' $core 'new_file_after_verify' '校验后新增文件：格式化被拒绝并列出该文件；删除后该文件仍在'
Test-Filtered 'P1-3' '-p cardcopy-app' 'clear_eligibility_dropped_on_removal' '拔卡再插回 / 介质计数变化：prepare_clear 两种方式返回 session_ended'
Test-Filtered 'P1-4' $core 'swap_after_confirm_zero_serial' '确认后执行前换卡：删除 0 个文件，格式化 0 次'
Test-Filtered 'P1-5' $core 'weak_identity_sample_rehash' '弱身份抽样重读发现内容不同则拒绝；强身份读取计数为 0'
Test-Filtered 'P1-6' $core 'swap_mid_copy_zero_serial' '弱身份卡拷贝中途被换：整体中止，无 B 卡内容、无临时文件'
Test-Filtered 'P1-7' $core 'weak_identity_resume_rehash' '弱身份续传重读卡内容：不以 A 的哈希标记已校验，不覆盖 A 的文件'
Test-Filtered 'P1-8' $core 'known_weak_local_disk_refused' '已记住的弱身份本地磁盘：标为弱身份，两种清卡都拒绝'

# ---------- P1-9 回归与基础设施 ----------

$r = Invoke-Tool 'cargo test --workspace'
$total = 0
foreach ($m in [regex]::Matches($r.Text, 'test result: ok\. (\d+) passed')) { $total += [int]$m.Groups[1].Value }
Write-Result 'P1-9a' (($r.Code -eq 0) -and ($total -ge 170)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
if ($r.Code -ne 0) { $r.Lines | Where-Object { $_ -match 'FAILED|panicked|^error' } | Select-Object -First 30 | ForEach-Object { Write-Output "    $_" } }

$r = Invoke-Tool 'node scripts/i18n-lint.mjs'
Write-Result 'P1-9b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

$r = Invoke-Tool 'node scripts/check-contract.mjs'
Write-Result 'P1-9c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

$r = Invoke-Tool 'cargo test -p cardcopy-platform volume_guid_present -- --nocapture'
$guidOk = ($r.Code -eq 0) -and ($r.Text -match '1 passed')
$seen = @()
foreach ($drive in @('C', 'D')) {
    if ($r.Text -match "(?m)^${drive}:\\ guid=\\\\\?\\Volume\{") { $seen += "${drive}:" } else { $guidOk = $false }
}
Write-Result 'P1-9d' $guidOk "真实平台只读查询：volume_guid 非空的盘 $($seen -join ' ')（要求 C: 和 D:）"

$phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
$section = ''
$m = [regex]::Match($phases, '(?ms)^## 第二轮 P1.*?(?=^## |\z)')
if ($m.Success) { $section = $m.Value }
$docOk = $section.Contains('修改过的旧测试') -and $section.Contains('fat32_over_32gb_cannot_be_formatted')
Write-Result 'P1-9e' $docOk 'docs/PHASES.md 有「第二轮 P1」小节并列出修改过的旧测试及原因'

if ($script:failed -gt 0) {
    Write-Output "P1 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P1 验收：全部 PASS'
exit 0
