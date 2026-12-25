# 第二轮 P9「打标与 XMP 写入」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P9.ps1 [-SkipUi] [-SkipPerf] [-SkipRegression]
# 逐条打印 P9-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# 需要测试素材 .pipeline\testdata\fixtures 下的 realcard-small、realcard-full（只读几个文件）、
# campus-copy，以及 node。**写入测试一律写独立复制件**（fs::copy / Copy-Item），不用硬链接；
# fixtures 只读。需要约 3 GB 临时空间（放在 .pipeline\testdata\work\ 下）。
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
# 真实素材的复制件放到项目盘上（系统临时目录在 C 盘）。
$temp = Join-Path $root '.pipeline\testdata\work\p9-tmp'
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

function Write-Tail($result) {
    $log = Join-Path $root ".pipeline\testdata\p9-failure-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff').log"
    [System.IO.File]::WriteAllLines($log, [string[]]$result.Lines)
    $result.Lines | Select-String -Pattern 'FAILED|panicked|^error|left:|right:|AssertionError' -Context 0, 3 | Select-Object -First 20 |
        ForEach-Object { Write-Output "    $($_.Line)"; $_.Context.PostContext | ForEach-Object { Write-Output "      $_" } }
    Write-Output "    完整输出：$log"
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
    if (-not $ok) { Write-Tail $r | ForEach-Object { Write-Host $_ } }
    return [pscustomobject]@{ Ok = $ok; Passed = $passed; Code = $r.Code; Lines = $r.Lines }
}

# 运行一个界面走查，要求退出码 0、通过的检查数和截图数达到下限。
function Invoke-Walk([string]$name, [int]$minChecks, [int]$minShots, [string]$extra = '') {
    $started = Get-Date
    $r = Invoke-Tool "powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk $name $extra"
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root ".pipeline\testdata\walk-out\$name") -Filter '*.png' -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $started }).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge $minChecks) -and ($shots -ge $minShots)
    if (-not $ok) { $r.Lines | Where-Object { $_ -notmatch '\[INFO\]' } | Select-Object -Last 30 | ForEach-Object { Write-Host "    $_" } }
    return [pscustomobject]@{ Ok = $ok; Checks = $checks; Shots = $shots; Code = $r.Code; Lines = $r.Lines }
}

foreach ($need in 'realcard-small', 'realcard-full', 'campus-copy') {
    if (-not (Test-Path -LiteralPath (Join-Path $fixtures $need))) {
        Write-Output "缺少测试素材 $fixtures\$need（scripts\make-fixtures.ps1），相关项会 FAIL"
    }
}

# ---------- P9-1 JPEG 本质不变 ----------
$a = Invoke-Tests '-p cardcopy-core --test r12_xmp_jpeg' 6
$b = Invoke-Tests '-p cardcopy-core --release --test r12_xmp_jpeg -- --ignored real --nocapture' 1 -RealFiles
Write-Result 'P9-1' ($a.Ok -and $b.Ok) "打星 / 标签 / 拒绝后除标准 XMP 段外逐字节一致；有填充时大小不变；MPF 偏移处仍是能解码的图（合成 $($a.Passed) 个，真实富士 + 带 MPF 的尼康 $($b.Passed) 个）"

# ---------- P9-2 其它 XMP 内容保留 ----------
$a = Invoke-Tests '-p cardcopy-core --test r12_xmp_preserve' 8
$b = Invoke-Tests '-p cardcopy-core --release --test r12_xmp_preserve -- --ignored real --nocapture' 1 -RealFiles
Write-Result 'P9-2' ($a.Ok -and $b.Ok) "6 个 ACR sidecar 和 107 个 Bridge 写过的 JPEG 改星级和标签后其余内容一致；合成边界用例通过（$($a.Passed) + $($b.Passed)）"
$b.Lines | Where-Object { $_ -match '核对了' } | ForEach-Object { Write-Output "    $_" }

# ---------- P9-3 RAW 不改写 ----------
$a = Invoke-Tests '-p cardcopy-core --test r12_raw_sidecar' 6
$b = Invoke-Tests '-p cardcopy-core --release --test r12_raw_sidecar -- --ignored real' 1 -RealFiles
Write-Result 'P9-3' ($a.Ok -and $b.Ok) "真实 RAF 与合成 NEF / ARW / CR2 / CR3 / DNG 打标前后逐字节一致；sidecar 可独立解析；复用大写 .XMP；同名两份 RAW 拒绝（$($a.Passed) + $($b.Passed)）"

# ---------- P9-4 独立读取器 ----------
$r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P9-independent-read.ps1'
if ($r.Code -ne 0) { $r.Lines | Select-Object -Last 20 | ForEach-Object { Write-Output "    $_" } }
Write-Result 'P9-4' ($r.Code -eq 0) "WIC、System.Rating、[xml] 读出的值一致；Lightroom Classic 未实测（$($r.Lines | Select-Object -Last 1)）"

# ---------- P9-5 中断安全 ----------
$a = Invoke-Tests '-p cardcopy-core --test r12_crash_safety' 8
Write-Result 'P9-5' $a.Ok "磁盘满、刷盘前、替换前、替换失败、替换后、复核失败逐一注入：原文件不变或是完整新文件；残留下次打开清理（$($a.Passed) 个）"

# ---------- P9-6 / P9-8 服务层 ----------
$a = Invoke-Tests '-p cardcopy-app marks_write_failures' 1
Write-Result 'P9-6' $a.Ok '只读、目录被移走、磁盘满、复核失败、被独占：状态为失败带原因代码，显示值是文件真实值，没有「已保存」'
$a = Invoke-Tests '-p cardcopy-app marks_write_lock' 1
Write-Result 'P9-8' $a.Ok '拷贝 / 核实中目标、排队后才开始的任务、素材卡卷上的打标被拒绝并说明；卡目录树内容不变'

# ---------- P9-7 快捷键、撤销、停在下一张 ----------
$n = Invoke-Tool 'node app/ui-test/unit/marks.test.mjs'
if ($n.Code -ne 0) { $n.Lines | Select-Object -Last 20 | ForEach-Object { Write-Output "    $_" } }
if ($SkipUi) {
    Write-Result 'P9-7(规则)' ($n.Code -eq 0) '按键 → 动作、动作 → 每张照片改成什么（marks.test）'
    Write-Output 'P9-7 SKIP(按参数 -SkipUi 跳过，需单独运行 run-walk.ps1 -Walk walk-marks)'
} else {
    $w = Invoke-Walk 'walk-marks' 52 6
    Write-Result 'P9-7' ($w.Ok -and $n.Code -eq 0) "网格与全屏的全部打标键、撤销后文件回到前值、输入框不触发、多选只动可见且选中的、筛选下停在下一张、右键紫色、DNG 确认、失败提示（walk-marks $($w.Checks) 项，退出码 $($w.Code)）"
}

# ---------- P9-9 打标后仍算已备份 ----------
$a = Invoke-Tests '-p cardcopy-core --test r3_marked_still_backed_up' 9
$b = Invoke-Tests '-p cardcopy-core --release --test r3_marked_still_backed_up -- --ignored --nocapture' 2 -RealFiles
$c = Invoke-Tests '-p cardcopy-app marks_keep_the_card_backed_up' 1
Write-Result 'P9-9' ($a.Ok -and $b.Ok -and $c.Ok) "realcard-small 打星后重插仍「已备份」、核实后可清除；删记录和索引后变疑似；Bridge 改写过的仍疑似；别的软件插手、图像数据变化、记录撒谎都不放行（合成 $($a.Passed)、真实 $($b.Passed)、服务层 $($c.Passed)）"
$b.Lines | Where-Object { $_ -match '打标' } | ForEach-Object { Write-Output "    $_" }

# ---------- P9-10 时延 ----------
if ($SkipUi -or $SkipPerf) {
    Write-Output 'P9-10 SKIP(按参数跳过，需单独运行 run-walk.ps1 -Walk perf-marks -Release)'
} else {
    $w = Invoke-Walk 'perf-marks' 3 0 '-Release'
    Write-Result 'P9-10' $w.Ok "release：按键到缩略图徽标更新 p95 ≤100 ms（30 次，退出码 $($w.Code)）"
    $w.Lines | Where-Object { $_ -match '按键' -and $_ -notmatch '\[INFO\]' } | ForEach-Object { Write-Output "    $_" }
}

# ---------- P9-11 视频与 DNG ----------
$a = Invoke-Tests '-p cardcopy-core --test marks_video_dng' 4
$s = Invoke-Tests '-p cardcopy-app marks_dng' 2
Write-Result 'P9-11' ($a.Ok -and $s.Ok) "视频打标文件不变、标记存软件记录；DNG 写 sidecar；兼容性文档覆盖各格式 / 颜色标签 / 拒绝 / 未实测说明；DNG 第一次先确认（DS4）（$($a.Passed) + $($s.Passed)）"

# ---------- 附加 ----------
$a = Invoke-Tests '-p cardcopy-app marks' 11
Write-Result 'P9-附a' $a.Ok "服务层全部打标用例：撤销重做、沿用文件号、视频、只认打开的文件夹、残留清理、应用层备份核实（$($a.Passed) 个）"
$a = Invoke-Tests '-p cardcopy-platform' 17
Write-Result 'P9-附b' $a.Ok "本机共享识别（B4 遗留）：各网卡地址、拿不准按本机处理（platform $($a.Passed) 个）"

# ---------- P9-12 回归 ----------
if ($SkipRegression) {
    Write-Output 'P9-12 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $a = Invoke-Tests '--workspace' 445
    Write-Result 'P9-12a' $a.Ok "cargo test --workspace（通过 $($a.Passed) 个，退出码 $($a.Code)）"
    $r = Invoke-Tool 'cargo clippy --workspace --all-targets -- -D warnings'
    Write-Result 'P9-12b' ($r.Code -eq 0) 'cargo clippy --workspace --all-targets 无告警'
    if ($r.Code -ne 0) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    $r = Invoke-Tool 'cargo fmt --check'
    Write-Result 'P9-12c' ($r.Code -eq 0) 'cargo fmt --check'
    $r = Invoke-Tool 'node scripts/i18n-lint.mjs'
    Write-Result 'P9-12d' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"
    $r = Invoke-Tool 'node scripts/check-contract.mjs'
    Write-Result 'P9-12e' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"
    $ok = $true
    foreach ($unit in 'filter', 'marks') {
        $r = Invoke-Tool "node app/ui-test/unit/$unit.test.mjs"
        if ($r.Code -ne 0) { $ok = $false }
    }
    Write-Result 'P9-12f' $ok '前端单测 filter、marks'
    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P9.*?怎么测.*?修改过的旧测试.*?已知')
    Write-Result 'P9-12g' $docOk 'docs/PHASES.md 有「第二轮 P9」小节，写清做法、怎么测、修改过的旧测试和已知问题'
}

if ($script:failed -gt 0) {
    Write-Output "P9 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P9 验收：全部 PASS'
exit 0
