# 第二轮 P12「中英文、字体与整体回归」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P12.ps1 [-SkipUi] [-SkipMock] [-SkipRegression]
# 逐条打印 P12-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# - P12-4/5/6/7 的走查经 scripts\run-walk.ps1 启动程序（独立 CARDCOPY_HOME、WEBVIEW2_USER_DATA_FOLDER，
#   都在 .pipeline\testdata\ 下）。走查只在确认框上点「取消」，不删除、不清卡、不格式化。
# - P12-8 的 mock-demo 自己启动一个无头 Edge（用户数据目录在 .pipeline\testdata\ 下），结束时只按它
#   自己的 PID 结束进程树。-SkipMock 跳过（约 6 分钟）。
# - P12-10 审查修复与 P12-11 偶发测试的稳定性是本阶段追加的两项（不在 PLAN 的 1–9 里）。
# - 「全量回归」（PLAN P12-9 的慢测与全部走查）由 scripts\acceptance\all.ps1 统一跑（它会依次运行
#   P1–P12 的验收脚本，含 --ignored 慢测和各阶段走查）；本脚本的 P12-9 只做工作区测试、clippy、fmt、
#   前端单测和文档核对。
param(
    [switch]$SkipUi,
    [switch]$SkipMock,
    [switch]$SkipRegression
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

function Save-Failure([string]$name, $lines) {
    $log = Join-Path $root ".pipeline\testdata\p12-failure-$name-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff').log"
    [System.IO.File]::WriteAllLines($log, [string[]]$lines)
    Write-Host "    完整输出：$log"
}

# 运行测试，要求退出码 0 且实际通过数达到 $min（过滤词匹配不到任何测试时 cargo 也返回成功）。
function Invoke-Tests([string]$cargoArgs, [int]$min) {
    $r = Invoke-Tool "cargo test $cargoArgs"
    $passed = Get-Passed $r.Text
    $ok = ($r.Code -eq 0) -and ($passed -ge $min)
    if (-not $ok) {
        $r.Lines | Select-String -Pattern 'FAILED|panicked|^error|left:|right:' -Context 0, 3 | Select-Object -First 20 |
            ForEach-Object { Write-Host "    $($_.Line)"; $_.Context.PostContext | ForEach-Object { Write-Host "      $_" } }
        Save-Failure 'cargo' $r.Lines
    }
    return [pscustomobject]@{ Ok = $ok; Passed = $passed; Code = $r.Code; Lines = $r.Lines }
}

# 运行一个走查；返回退出码、输出、PASS/FAIL 行。
function Invoke-Walk([string]$walk, [string]$lang) {
    $langArg = if ($lang) { "-Lang $lang" } else { '' }
    $r = Invoke-Tool "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk $walk $langArg"
    if ($r.Code -ne 0) {
        $r.Lines | Where-Object { $_ -match 'FAIL|✘|Error|错误' } | Select-Object -First 20 | ForEach-Object { Write-Output "    $_" }
        Save-Failure "$walk-$lang" $r.Lines
    }
    return $r
}

# ---------- P12-1 无残留硬编码 ----------
$r = Invoke-Tool 'node scripts/i18n-lint.mjs --strict'
$baseline = (Get-Content -LiteralPath (Join-Path $root 'scripts\i18n-baseline.json') -Raw).Trim()
Write-Result 'P12-1' (($r.Code -eq 0) -and ($baseline -eq '{}')) "i18n-lint --strict：$($r.Lines | Select-Object -Last 1)；基线文件为 $baseline"
if ($r.Code -ne 0) { $r.Lines | Select-Object -First 20 | ForEach-Object { Write-Output "    $_" } }

# ---------- P12-2 词条完整 ----------
$a = Invoke-Tests '-p cardcopy-core i18n_catalog' 2
$u = Invoke-Tool 'node app/ui-test/unit/i18n.test.mjs'
Write-Result 'P12-2' ($a.Ok -and $u.Code -eq 0) "后端 i18n_catalog $($a.Passed) 个通过；前端：$($u.Lines | Select-Object -Last 1)"

# ---------- P12-3 默认英文与切换 ----------
$a = Invoke-Tests '-p cardcopy-app language_default_and_switch' 1
$b = Invoke-Tests '-p cardcopy-app default_rule_names_follow_the_language' 1
Write-Result 'P12-3' ($a.Ok -and $b.Ok) '全新配置为英文；不支持的值报错且不改任何东西；切到中文后清卡拒绝原因、错误、日志行、默认规则名变中文，重启后仍是中文；用户起的规则名不翻译'

# ---------- P12-4 / 5 / 6 / 7 界面走查 ----------
if ($SkipUi) {
    foreach ($id in 'P12-4', 'P12-5', 'P12-6', 'P12-7') { Write-Output "$id SKIP(按参数 -SkipUi 跳过)" }
} else {
    $en = Invoke-Walk 'walk-i18n' 'en'
    $enPass = @($en.Lines | Where-Object { $_ -match '^PASS ' })
    $langEn = Invoke-Walk 'walk-language' 'en'
    Write-Result 'P12-4' (($en.Code -eq 0) -and ($langEn.Code -eq 0)) "英文全流程 walk-i18n（$($enPass.Count) 项 PASS，退出码 $($en.Code)）；语言切换 walk-language -Lang en（退出码 $($langEn.Code)）"
    $en.Lines | Where-Object { $_ -match '^收集了|^PASS  en' } | ForEach-Object { Write-Output "    $_" }

    $zh = Invoke-Walk 'walk-i18n' 'zh'
    $zhPass = @($zh.Lines | Where-Object { $_ -match '^PASS ' })
    $langZh = Invoke-Walk 'walk-language' 'zh'
    Write-Result 'P12-5' (($zh.Code -eq 0) -and ($langZh.Code -eq 0)) "中文全流程 walk-i18n（$($zhPass.Count) 项 PASS，退出码 $($zh.Code)）；语言切换 walk-language -Lang zh（退出码 $($langZh.Code)）"
    $zh.Lines | Where-Object { $_ -match '^收集了|^PASS  zh' } | ForEach-Object { Write-Output "    $_" }

    $fontLines = @($en.Lines + $zh.Lines | Where-Object { $_ -match '^PASS .*(fonts\.check|Noto Sans SC|Albert Sans|fonts/|非本地的网络请求)' })
    $fontFail = @($en.Lines + $zh.Lines | Where-Object { $_ -match '^FAIL .*(fonts|Noto|Albert|网络)' })
    Write-Result 'P12-6' (($en.Code -eq 0) -and ($zh.Code -eq 0) -and ($fontLines.Count -ge 8) -and ($fontFail.Count -eq 0)) "两种字体 document.fonts.check 为真、英文界面里的中文项目名实际用 Noto Sans SC、字体从 fonts/ 加载、没有非本地请求（相关 PASS $($fontLines.Count) 行）"

    $lc = Invoke-Walk 'layout-check' ''
    $summary = $lc.Lines | Where-Object { $_ -match '^layout-check：' } | Select-Object -Last 1
    Write-Result 'P12-7' ($lc.Code -eq 0) "820×620 与 1080×800、中英文、各状态无溢出无重叠：$summary"
}

# ---------- P12-8 契约与模拟后端 ----------
$r = Invoke-Tool 'node scripts/check-contract.mjs --strict'
$contract = $r.Code -eq 0
Write-Result 'P12-8a' $contract "check-contract --strict：$($r.Lines | Select-Object -Last 1)"
if (-not $contract) { $r.Lines | Select-Object -First 20 | ForEach-Object { Write-Output "    $_" } }
if ($SkipMock) {
    Write-Output 'P12-8b SKIP(按参数 -SkipMock 跳过；单独运行 node app/ui-test/mock-demo.mjs --scenes)'
} else {
    $r = Invoke-Tool 'node app/ui-test/mock-demo.mjs --scenes'
    # 输出形如「[en] PASS …」「[scenes] FAIL …」；场景名里的 verify-fail 等不能算失败。
    $pass = @($r.Lines | Where-Object { $_ -cmatch '^\[\w+\] PASS ' }).Count
    $fail = @($r.Lines | Where-Object { $_ -cmatch '^\[\w+\] FAIL ' })
    Write-Result 'P12-8b' (($r.Code -eq 0) -and ($fail.Count -eq 0)) "浏览器里用模拟后端中英文各走一遍全部功能 + 全部 ?scene= 场景（PASS $pass 项，退出码 $($r.Code)）"
    $fail | Select-Object -First 10 | ForEach-Object { Write-Output "    $_" }
}

# ---------- P12-9 回归（工作区部分；全量见 all.ps1） ----------
if ($SkipRegression) {
    Write-Output 'P12-9 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $a = Invoke-Tests '--workspace' 510
    Write-Result 'P12-9a' $a.Ok "cargo test --workspace（通过 $($a.Passed) 个，退出码 $($a.Code)）"
    $r = Invoke-Tool 'cargo clippy --workspace --all-targets -- -D warnings'
    Write-Result 'P12-9b' ($r.Code -eq 0) 'cargo clippy --workspace --all-targets 无告警'
    if ($r.Code -ne 0) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    $r = Invoke-Tool 'cargo fmt --all -- --check'
    Write-Result 'P12-9c' ($r.Code -eq 0) 'cargo fmt --check'
    $ok = $true
    foreach ($unit in 'filter', 'marks', 'focus', 'i18n') {
        $r = Invoke-Tool "node app/ui-test/unit/$unit.test.mjs"
        if ($r.Code -ne 0) { $ok = $false; Write-Output "    $unit.test 失败" }
    }
    Write-Result 'P12-9d' $ok '前端单测 filter、marks、focus、i18n'
    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P12.*?T1.*?T2.*?未验证')
    $noTz = -not [regex]::IsMatch($phases, '(?ms)^## 第二轮 P12.*?时区提示：本机')
    Write-Result 'P12-9e' ($docOk -and $noTz) 'docs/PHASES.md「第二轮 P12」含 T1 旧测试改动汇总、T2 需求→测试对照、未验证项清单（不含已撤销的时区提示）'
    $prompt = Get-Content -LiteralPath (Join-Path $root 'docs\claude-design-prompt.md') -Raw -Encoding UTF8
    $promptOk = ($prompt -match 'Albert Sans') -and ($prompt -match 'Noto Sans SC') -and ($prompt -match 'scene=') -and ($prompt -notmatch '仅简体中文')
    Write-Result 'P12-9f' $promptOk 'docs/claude-design-prompt.md 已按本轮更新（字体、中英文、scene 清单，去掉「仅简体中文」）'
}

# ---------- P12-10 审查修复（B5-audit-write-delete.md L1–L4、I1）的反向用例 ----------
$a = Invoke-Tests '-p cardcopy-core --test r12_concurrent_writer' 6
$b = Invoke-Tests '-p cardcopy-core --test r14_identity_since_confirm' 3
$c = Invoke-Tests '-p cardcopy-app audit_l4' 1
$d = Invoke-Tests '-p cardcopy-core --test r12_crash_safety' 8
$nul = -not ([System.IO.File]::ReadAllBytes((Join-Path $root 'crates\core\src\tagging\recover.rs')) -contains 0)
Write-Result 'P12-10' ($a.Ok -and $b.Ok -and $c.Ok -and $d.Ok -and $nul) "L1 第三方同时写不被覆盖、备份不删；L2 新建 sidecar 复核失败不删；L3 残留清理不覆盖现有文件、.xmp 备份只在只差标记时删；L4 删除逐文件比身份（token）；I1 recover.rs 无字面 NUL（$($a.Passed)+$($b.Passed)+$($c.Passed)+$($d.Passed) 个通过）"

# ---------- P12-11 两个偶发用例连跑 ----------
$runs = 10
$okRuns = 0
for ($i = 1; $i -le $runs; $i++) {
    $r = Invoke-Tool 'cargo test -p cardcopy-app -- r13_sync_through_the_mark_queue changing_the_root_or_removing_the_card r15_focus_delete_flow marks_undo_and_redo'
    if (($r.Code -eq 0) -and ((Get-Passed $r.Text) -ge 4)) { $okRuns++ } else { Save-Failure "flaky-$i" $r.Lines }
}
Write-Result 'P12-11' ($okRuns -eq $runs) "r13_sync_through_the_mark_queue、changing_the_root_or_removing_the_card_drops_the_result（及同根因的 r15_focus_delete_flow、marks_undo_and_redo）连跑 $runs 次：$okRuns 次全过"

if ($script:failed -gt 0) {
    Write-Output "P12 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P12 验收：全部 PASS'
exit 0
