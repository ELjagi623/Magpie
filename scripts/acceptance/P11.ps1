# 第二轮 P11「失焦照片筛查（试验性）」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P11.ps1 [-SkipUi] [-SkipPerf] [-SkipRegression]
# 逐条打印 P11-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# 需要测试素材 .pipeline\testdata\fixtures 下的 realcard-small、realcard-full（只读），以及 node。
# 分析只读素材；写入和删除只对测试自己在临时目录里新建的合成照片或独立复制件做。
#
# **P11-6 / P11-9 的走查（walk-focus）会把 2 张它自己新建的 cardcopy-test-* 合成照片放进系统
# 回收站**，结束时（失败也一样）还原，最后核对回收站里没有遗留。从不清空回收站。-SkipUi 跳过。
# P11-8 性能项会往 .pipeline\testdata\work\p11-tmp\ 反复拷 realcard-small（每次拷完即删，
# 共约 7.5 GB 写入，约 2–5 分钟）。-SkipPerf 跳过。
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
$env:CARDCOPY_FIXTURES = $fixtures
$temp = Join-Path $root '.pipeline\testdata\work\p11-tmp'
New-Item -ItemType Directory -Force -Path $temp | Out-Null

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

# 运行测试，要求退出码 0 且实际通过数达到 $min（过滤词匹配不到任何测试时 cargo 也返回成功）。
function Invoke-Tests([string]$cargoArgs, [int]$min, [switch]$RealFiles) {
    $saved = @($env:TMP, $env:TEMP)
    if ($RealFiles) { $env:TMP = $temp; $env:TEMP = $temp }
    $r = Invoke-Tool "cargo test $cargoArgs"
    $env:TMP = $saved[0]
    $env:TEMP = $saved[1]
    $passed = Get-Passed $r.Text
    $ok = ($r.Code -eq 0) -and ($passed -ge $min)
    if (-not $ok) {
        $log = Join-Path $root ".pipeline\testdata\p11-failure-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff').log"
        [System.IO.File]::WriteAllLines($log, [string[]]$r.Lines)
        $r.Lines | Select-String -Pattern 'FAILED|panicked|^error|left:|right:' -Context 0, 3 | Select-Object -First 20 |
            ForEach-Object { Write-Host "    $($_.Line)"; $_.Context.PostContext | ForEach-Object { Write-Host "      $_" } }
        Write-Host "    完整输出：$log"
    }
    return [pscustomobject]@{ Ok = $ok; Passed = $passed; Code = $r.Code; Lines = $r.Lines }
}

foreach ($need in 'realcard-small', 'realcard-full') {
    if (-not (Test-Path -LiteralPath (Join-Path $fixtures $need))) {
        Write-Output "缺少测试素材 $fixtures\$need（scripts\make-fixtures.ps1），相关项会 FAIL"
    }
}

# ---------- P11-1 模糊阶梯单调（真实素材） ----------
$a = Invoke-Tests '-p cardcopy-core --release --test r15_focus -- --ignored blur_ladder --nocapture' 1
Write-Result 'P11-1' $a.Ok 'realcard-small 全部 JPG 加 σ = 0/1/2/4/8 的模糊：每张 S 严格递减；宽松 ⊆ 标准 ⊆ 严格；宽松挑出全部 σ≥4、严格挑出全部 σ≥2；复核顺序模糊越重越靠前'
$a.Lines | Where-Object { $_ -match '^宽松挑出' } | ForEach-Object { Write-Output "    $_" }

# ---------- P11-2 浅景深与追随 ----------
$a = Invoke-Tests '-p cardcopy-core --release --test r15_focus dof_and_panning' 1
$b = Invoke-Tests '-p cardcopy-core --release --test r15_focus whole_frame_blur' 1
Write-Result 'P11-2' ($a.Ok -and $b.Ok) '合成：中心清晰 + 其余强烈虚化、清晰主体 + 水平拖影背景 → 标准档判为清晰；同一画面整张虚化 → 疑似失焦；亮暗反差不影响分数'

# ---------- P11-3 难判断场景 ----------
$a = Invoke-Tests '-p cardcopy-core --release --test r15_focus hard_cases -- --nocapture' 1
Write-Result 'P11-3' $a.Ok '全黑加噪、均匀灰、低对比雾状、强噪声、高感噪点 + 跑焦 → 无法判断（三档都是）；正常噪声不影响判断'
$a.Lines | Where-Object { $_ -match ': Some\(' } | ForEach-Object { Write-Output "    $_" }

# ---------- P11-4 调节不重算 ----------
$a = Invoke-Tests '-p cardcopy-core --test r15_threshold_no_reanalyze -- --nocapture' 1
$b = Invoke-Tests '-p cardcopy-core --lib focus::' 5
$r = Invoke-Tool 'node app/ui-test/unit/focus.test.mjs'
Write-Result 'P11-4' ($a.Ok -and $b.Ok -and $r.Code -eq 0) "改严格程度后数量随之变化、解码次数为 0；界面阈值公式与后端同一张表（$($a.Passed) + $($b.Passed) 个 Rust，focus.test 退出码 $($r.Code)）"
$a.Lines | Where-Object { $_ -match '^各严格程度' } | ForEach-Object { Write-Output "    $_" }

# ---------- P11-5 一键删除范围 ----------
$a = Invoke-Tests '-p cardcopy-core --test r15_one_click_delete' 2
$b = Invoke-Tests '-p cardcopy-app r15_focus_delete_flow' 1
Write-Result 'P11-5' ($a.Ok -and $b.Ok) '模拟回收站：只删疑似 ∧ 未保留 ∧ 未打星 / 标签（拒绝的照删）；保留的、打星的、带标签的、无法判断的、没分析的、清晰的都在；同一次拍摄的 RAW 保留时 JPEG 也不删；确认后有变化整批拒绝'

# ---------- P11-6、P11-9 界面走查 ----------
if ($SkipUi) {
    Write-Output 'P11-6 SKIP(按参数 -SkipUi 跳过，需单独运行 run-walk.ps1 -Walk walk-focus)'
    Write-Output 'P11-9 SKIP(同上)'
} else {
    $started = Get-Date
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-focus'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " })
    $has = { param($pattern) @($checks | Where-Object { $_ -match $pattern }).Count -gt 0 }
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root '.pipeline\testdata\walk-out\walk-focus') -Filter '*.png' -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $started }).Count
    $base = ($r.Code -eq 0) -and ($checks.Count -ge 36)
    if (-not $base) { $r.Lines | Where-Object { $_ -notmatch '\[INFO\]' } | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    $keep = $base -and (& $has 'K 标上保留') -and (& $has '改严格程度后保留仍在') -and (& $has '重新分析、重新打开文件夹后保留仍在') -and (& $has '打了 3 星的默认视为保留')
    Write-Result 'P11-6' $keep "K 切换保留；改严格程度、重新分析后保留仍在；星级不受影响；打星照片默认视为保留（walk-focus $($checks.Count) 项，退出码 $($r.Code)）"
    $view = $base -and (& $has '试验性') -and (& $has '复核只列疑似失焦') -and (& $has '程度条') -and (& $has '「失焦筛查」和「保留」两类') -and ($shots -ge 6)
    Write-Result 'P11-9' $view "「试验性」标识可见；复核列表按模糊程度排序并显示程度；失焦筛选项可用（截图 $shots 张）"
    $r.Lines | Where-Object { $_ -match '^还原' } | ForEach-Object { Write-Output "    $_" }
}

# ---------- P11-7 后台且不改文件 ----------
$a = Invoke-Tests '-p cardcopy-core --test r15_background' 2
$b = Invoke-Tests '-p cardcopy-app r15_focus_stops' 1
$tree = Invoke-Tool 'cargo tree -p cardcopy-core -e normal --prefix none'
$http = @($tree.Lines | Where-Object { $_ -match '^(reqwest|hyper|ureq|curl|isahc|attohttpc|surf|http|h2|native-tls|rustls|openssl)\b' })
Write-Result 'P11-7' ($a.Ok -and $b.Ok -and $tree.Code -eq 0 -and $http.Count -eq 0) "有进度和预计剩余时间；取消后已完成的保留、再次运行只做剩下的；分析前后哈希不变；换文件夹自动取消；依赖树里没有 HTTP / 网络库（命中 $($http.Count) 个）"
if ($http.Count) { $http | ForEach-Object { Write-Output "    $_" } }

# ---------- P11-8 性能 ----------
if ($SkipPerf) {
    Write-Output 'P11-8 SKIP(按参数 -SkipPerf 跳过)'
} else {
    $a = Invoke-Tests '-p cardcopy-core --release --test perf_focus -- --ignored --nocapture --test-threads 1' 2 -RealFiles
    Write-Result 'P11-8' $a.Ok '报告每千张耗时（JPG 与 RAF 分别）；同时运行分析时 realcard-small 拷贝速度 ≥ 不分析时的 90%（热身后交替各 5 次；打印中位数，按各组最好一次判定，见 DECISIONS P11-10）'
    $a.Lines | Where-Object { $_ -match '每千张|MB/s|内存峰值' } | ForEach-Object { Write-Output "    $_" }
}

# ---------- P11-10 回归 ----------
if ($SkipRegression) {
    Write-Output 'P11-10 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $a = Invoke-Tests '--workspace' 495
    Write-Result 'P11-10a' $a.Ok "cargo test --workspace（通过 $($a.Passed) 个，退出码 $($a.Code)）"
    $r = Invoke-Tool 'cargo clippy --workspace --all-targets -- -D warnings'
    Write-Result 'P11-10b' ($r.Code -eq 0) 'cargo clippy --workspace --all-targets 无告警'
    if ($r.Code -ne 0) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    $r = Invoke-Tool 'cargo fmt --check'
    Write-Result 'P11-10c' ($r.Code -eq 0) 'cargo fmt --check'
    $r = Invoke-Tool 'node scripts/i18n-lint.mjs'
    Write-Result 'P11-10d' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"
    $r = Invoke-Tool 'node scripts/check-contract.mjs'
    Write-Result 'P11-10e' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"
    $ok = $true
    foreach ($unit in 'filter', 'marks', 'focus') {
        $r = Invoke-Tool "node app/ui-test/unit/$unit.test.mjs"
        if ($r.Code -ne 0) { $ok = $false; Write-Output "    $unit.test 失败" }
    }
    Write-Result 'P11-10f' $ok '前端单测 filter、marks、focus'
    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P11.*?怎么测.*?修改过的旧测试.*?已知')
    Write-Result 'P11-10g' $docOk 'docs/PHASES.md 有「第二轮 P11」小节，写清做法、怎么测、修改过的旧测试和已知问题'
}

if ($script:failed -gt 0) {
    Write-Output "P11 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P11 验收：全部 PASS'
exit 0
