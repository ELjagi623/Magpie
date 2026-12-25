# 第二轮 P10「标记同步与删除废片」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P10.ps1 [-SkipUi] [-SkipRealBin] [-SkipRegression]
# 逐条打印 P10-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# 需要测试素材 .pipeline\testdata\fixtures 下的 campus-copy、realcard-small（只读），以及 node。
# 写入和删除一律只对独立复制件或测试自己新建的文件做，不用硬链接。campus 同步测试要复制
# 约 18 GB 到 .pipeline\testdata\work\p10-tmp\（跑完自动删），约 5 分钟。
#
# **P10-5 和 P10-8 用真实的系统回收站**：只删它们自己新建的 cardcopy-test-* 小文件，结束时
# （失败也一样）从回收站还原，最后核对回收站里没有遗留。从不清空回收站、从不永久删除回收站
# 里的任何东西。-SkipRealBin 跳过这两项。
param(
    [switch]$SkipUi,
    [switch]$SkipRealBin,
    [switch]$SkipRegression
)

$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location -LiteralPath $root
$fixtures = Join-Path $root '.pipeline\testdata\fixtures'
$env:CARDCOPY_FIXTURES = $fixtures
$temp = Join-Path $root '.pipeline\testdata\work\p10-tmp'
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
        $log = Join-Path $root ".pipeline\testdata\p10-failure-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff').log"
        [System.IO.File]::WriteAllLines($log, [string[]]$r.Lines)
        $r.Lines | Select-String -Pattern 'FAILED|panicked|^error|left:|right:' -Context 0, 3 | Select-Object -First 20 |
            ForEach-Object { Write-Host "    $($_.Line)"; $_.Context.PostContext | ForEach-Object { Write-Host "      $_" } }
        Write-Host "    完整输出：$log"
    }
    return [pscustomobject]@{ Ok = $ok; Passed = $passed; Code = $r.Code; Lines = $r.Lines }
}

foreach ($need in 'campus-copy', 'realcard-small') {
    if (-not (Test-Path -LiteralPath (Join-Path $fixtures $need))) {
        Write-Output "缺少测试素材 $fixtures\$need（scripts\make-fixtures.ps1），相关项会 FAIL"
    }
}

# ---------- P10-1 JPEG → RAW 同步（真实素材） ----------
$a = Invoke-Tests '-p cardcopy-core --release --test r13_sync -- --ignored real_campus --nocapture' 1 -RealFiles
Write-Result 'P10-1' $a.Ok "campus 复制件：63 个将同步、44 张尼康未配对、0 冲突；63 个 RAF 从 sidecar 读出 3 星；RAF 逐字节不变；原有 6 个 ACR sidecar 内容不变"
$a.Lines | Where-Object { $_ -match '^预览|个 RAF' } | ForEach-Object { Write-Output "    $_" }

# ---------- P10-2 不误配对 ----------
$a = Invoke-Tests '-p cardcopy-core --test r13_pairing' 2
$b = Invoke-Tests '-p cardcopy-core --lib pairing' 1
$c = Invoke-Tests '-p cardcopy-app r13_grid_pair_dto' 1
Write-Result 'P10-2' ($a.Ok -and $b.Ok -and $c.Ok) "时间差超过 1 秒、相机 / 序列号不同、两个 RAW 候选、跨文件夹、读不出信息一律不配对不同步；真正的配对在网格 DTO 带标识（$($a.Passed) + $($b.Passed) + $($c.Passed)）"

# ---------- P10-3、P10-4 ----------
$a = Invoke-Tests '-p cardcopy-core --test r13_conflicts' 2
Write-Result 'P10-3' $a.Ok '冲突默认不覆盖并列出，选了才改；来源没有的项目标保留'
$a = Invoke-Tests '-p cardcopy-core --test r13_undo_and_reverse' 2
$b = Invoke-Tests '-p cardcopy-app r13_sync_through_the_mark_queue' 1
Write-Result 'P10-4' ($a.Ok -and $b.Ok) '撤销回到前值（新建的 sidecar 不删）；RAW → JPEG 写进 JPEG 且本质哈希不变；服务层整次同步一步撤销、过期预览拒绝、写保护'

# ---------- P10-5 真实回收站 ----------
if ($SkipRealBin) {
    Write-Output 'P10-5 SKIP(按参数 -SkipRealBin 跳过)'
} else {
    $a = Invoke-Tests '-p cardcopy-core --release --test r14_recycle_real -- --ignored --nocapture' 1
    $b = Invoke-Tests '-p cardcopy-platform recycle_bin' 2
    Write-Result 'P10-5' ($a.Ok -and $b.Ok) '真实回收站：本测试新建的小文件删除后原路径不存在、按原位置在回收站找到、还原后逐字节一致；被占用的一个照常报失败；回收站里无遗留'
}

# ---------- P10-6 不支持回收站时拒绝 ----------
$a = Invoke-Tests '-p cardcopy-core --test r14_no_recycle' 4
Write-Result 'P10-6' $a.Ok "可移动 / 网络 / 类型不明 / 无卷标识、查询失败、被禁用、无容量记录、超容量、会挤掉旧内容、日志写不下：整批拒绝、0 个删除、原因代码可读；结果说不清时停下整批（$($a.Passed) 个，模拟平台）"

# ---------- P10-7 确认信息与配对 ----------
$a = Invoke-Tests '-p cardcopy-app r14_confirm_payload' 1
$b = Invoke-Tests '-p cardcopy-app r14_' 3
Write-Result 'P10-7' ($a.Ok -and $b.Ok) '数量、大小、清单正确；配对默认关并给出多删数量；只删 JPEG 时 RAW 与 .xmp 保留；删 RAW 时 .xmp 一起走；写保护、素材卡、回收站不可用、标记未写完时拒绝'

# ---------- P10-8 界面走查 ----------
if ($SkipUi -or $SkipRealBin) {
    Write-Output 'P10-8 SKIP(按参数跳过，需单独运行 run-walk.ps1 -Walk walk-delete)'
} else {
    $started = Get-Date
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-delete'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root '.pipeline\testdata\walk-out\walk-delete') -Filter '*.png' -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $started }).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge 26) -and ($shots -ge 5)
    if (-not $ok) { $r.Lines | Where-Object { $_ -notmatch '\[INFO\]' } | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    Write-Result 'P10-8' $ok "筛选下 Ctrl+A 删除后藏起来的 RAW 与 .xmp 都在；正在拷贝的目标里删除被拒；配对标识和同步对话框（walk-delete $checks 项，退出码 $($r.Code)）"
    $r.Lines | Where-Object { $_ -match '^还原' } | ForEach-Object { Write-Output "    $_" }
}

# ---------- P10-9 部分失败 ----------
$a = Invoke-Tests '-p cardcopy-core --test r14_partial_failure' 2
Write-Result 'P10-9' $a.Ok '一个文件被独占打开：其余照常删，失败逐个列出，deletions.jsonl 每项都有记录；确认后变化、临时锁定的不删'

# ---------- P10-10 删除后的备份识别与清卡 ----------
$a = Invoke-Tests '-p cardcopy-core --release --test r3_culled_real -- --ignored --nocapture' 1 -RealFiles
$b = Invoke-Tests '-p cardcopy-core --test r7_culled' 8
$c = Invoke-Tests '-p cardcopy-app r3_deleting_reclassifies' 1
Write-Result 'P10-10' ($a.Ok -and $b.Ok -and $c.Ok) "真实照片删后重插为「选片中删除」、默认不拷、清卡单独勾选；删完自动重新分类。M1 反向用例：缺完整哈希 / 指纹 / 会话号、对不上拷贝记录、别的卡的记录、只改中间内容、弱身份卡整卡删过——都不放行（$($a.Passed) + $($b.Passed) + $($c.Passed)）"

# ---------- P10-11 回归 ----------
if ($SkipRegression) {
    Write-Output 'P10-11 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $a = Invoke-Tests '--workspace' 482
    Write-Result 'P10-11a' $a.Ok "cargo test --workspace（通过 $($a.Passed) 个，退出码 $($a.Code)）"
    $r = Invoke-Tool 'cargo clippy --workspace --all-targets -- -D warnings'
    Write-Result 'P10-11b' ($r.Code -eq 0) 'cargo clippy --workspace --all-targets 无告警'
    if ($r.Code -ne 0) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    $r = Invoke-Tool 'cargo fmt --check'
    Write-Result 'P10-11c' ($r.Code -eq 0) 'cargo fmt --check'
    $r = Invoke-Tool 'node scripts/i18n-lint.mjs'
    Write-Result 'P10-11d' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"
    $r = Invoke-Tool 'node scripts/check-contract.mjs'
    Write-Result 'P10-11e' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"
    $ok = $true
    foreach ($unit in 'filter', 'marks') {
        $r = Invoke-Tool "node app/ui-test/unit/$unit.test.mjs"
        if ($r.Code -ne 0) { $ok = $false }
    }
    Write-Result 'P10-11f' $ok '前端单测 filter、marks'
    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P10.*?怎么测.*?修改过的旧测试.*?已知')
    Write-Result 'P10-11g' $docOk 'docs/PHASES.md 有「第二轮 P10」小节，写清做法、怎么测、修改过的旧测试和已知问题'
}

if ($script:failed -gt 0) {
    Write-Output "P10 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P10 验收：全部 PASS'
exit 0
