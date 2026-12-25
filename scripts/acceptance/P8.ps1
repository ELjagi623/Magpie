# 第二轮 P8「视图、排序、筛选与全屏预览」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P8.ps1 [-SkipUi] [-SkipPerf] [-SkipRegression]
# 逐条打印 P8-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# 需要测试素材 .pipeline\testdata\fixtures 下的 realcard-small、campus-copy、perf2000（只读；
# 走查用硬链接，不改写内容，跑完删掉链接）。需要 node。界面走查会让窗口短暂铺满屏幕、
# 播放几秒视频（有声）。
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

# 失败时把关键行连同后面几行打出来（偶发失败需要完整的断言信息）。
function Write-Tail($result) {
    $log = Join-Path $root ".pipeline\testdata\p8-failure-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff').log"
    [System.IO.File]::WriteAllLines($log, [string[]]$result.Lines)
    $result.Lines | Select-String -Pattern 'FAILED|panicked|^error|left:|right:|AssertionError' -Context 0, 3 | Select-Object -First 20 |
        ForEach-Object { Write-Output "    $($_.Line)"; $_.Context.PostContext | ForEach-Object { Write-Output "      $_" } }
    Write-Output "    完整输出：$log"
}

# 运行测试，要求退出码 0 且实际通过数达到 $min（过滤词匹配不到任何测试时 cargo 也返回成功）。
function Invoke-Tests([string]$cargoArgs, [int]$min) {
    $r = Invoke-Tool "cargo test $cargoArgs"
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
    # 函数里不能用 Write-Output 打印：会混进返回值。
    if (-not $ok) { $r.Lines | Where-Object { $_ -notmatch '\[INFO\]' } | Select-Object -Last 30 | ForEach-Object { Write-Host "    $_" } }
    return [pscustomobject]@{ Ok = $ok; Checks = $checks; Shots = $shots; Code = $r.Code; Lines = $r.Lines }
}

foreach ($need in 'realcard-small', 'campus-copy') {
    if (-not (Test-Path -LiteralPath (Join-Path $fixtures $need))) {
        Write-Output "缺少测试素材 $fixtures\$need（scripts\make-fixtures.ps1），相关项会 FAIL"
    }
}

# ---------- P8-1 排序 ----------
$a = Invoke-Tests '-p cardcopy-core --test cull_sort -- --include-ignored' 2
$n = Invoke-Tool 'node app/ui-test/unit/sort.test.mjs'
if ($n.Code -ne 0) { $n.Lines | Select-Object -Last 20 | ForEach-Object { Write-Output "    $_" } }
Write-Result 'P8-1' ($a.Ok -and $n.Code -eq 0) "realcard-small（UTC−6）：富士换算后与尼康交错、尼康按相机校正、六种排序升降序（cull_sort 通过 $($a.Passed) 个）；前端 sort.js 与参照实现顺序完全一致（sort.test 退出码 $($n.Code)）"

# ---------- P8-2 / P8-3 筛选与已有星级 ----------
$a = Invoke-Tests '-p cardcopy-core --release --test read_marks_real -- --include-ignored --nocapture' 3
$f = Invoke-Tool 'node app/ui-test/unit/filter.test.mjs --campus'
if ($f.Code -ne 0) { $f.Lines | Select-Object -Last 20 | ForEach-Object { Write-Output "    $_" } }
Write-Result 'P8-2' ($f.Code -eq 0) "同类并集、异类交集、组合结果与各选项计数（filter.test：$($f.Lines | Select-Object -Last 1)）"
Write-Result 'P8-3' ($a.Ok -and $f.Code -eq 0) "campus-copy 恰好 107 个 3 星（都是 JPG）、其余未打星；前端筛选「3 星及以上」得 107（read_marks_real 通过 $($a.Passed) 个）"
$a.Lines | Where-Object { $_ -match 'campus-copy：' } | ForEach-Object { Write-Output "    $_" }

# ---------- P8-7 RAW 清晰度来源 ----------
$a = Invoke-Tests '-p cardcopy-core --release --test raw_fullres_source -- --include-ignored --nocapture' 10
Write-Result 'P8-7' $a.Ok "真实 RAF 用 4416×2944 内嵌预览；小预览的合成 RAW 依次走同名 JPEG / 系统解码器（模拟）/ 分辨率有限标注；竖拍转正（通过 $($a.Passed) 个）"
$a.Lines | Where-Object { $_ -match '系统解码器|方向标记改成' } | ForEach-Object { Write-Output "    $_" }

# ---------- 界面走查 ----------
if ($SkipUi) {
    foreach ($id in 'P8-4', 'P8-5', 'P8-6', 'P8-8', 'P8-10') {
        Write-Output "$id SKIP(按参数 -SkipUi 跳过，需单独运行对应走查)"
    }
} else {
    $w = Invoke-Walk 'walk-filter' 28 3
    Write-Result 'P8-4' $w.Ok "筛选时顶部提示可见、一键清除恢复全部、Ctrl+A 选中数 = 可见数、被筛掉的不留在选择里（walk-filter $($w.Checks) 项，退出码 $($w.Code)）"
    $w = Invoke-Walk 'walk-fullscreen' 33 5
    Write-Result 'P8-5' $w.Ok "选中 → 空格进入 → ← → 顺序与列表一致 → Esc 后选中不变；空格退出、双击进入（walk-fullscreen $($w.Checks) 项，退出码 $($w.Code)）"
    Write-Result 'P8-6' $w.Ok '点击后图像显示尺寸等于自然尺寸、拖动改变滚动偏移、再点回到适应屏幕（同一走查）'
    $w = Invoke-Walk 'walk-video' 17 2
    Write-Result 'P8-8' $w.Ok "真实 MOV 进入即播放（readyState、currentTime）、点击暂停、空格 / Esc 退出、不可播放的显示原因（walk-video $($w.Checks) 项，退出码 $($w.Code)）"
    $w = Invoke-Walk 'walk-views' 36 7
    Write-Result 'P8-10' $w.Ok "详细信息列表、大图 + 缩略图条渲染全部字段；信息面板显示富士 JPG 的相机、镜头、焦距、光圈、快门、ISO（walk-views $($w.Checks) 项，退出码 $($w.Code)）"
}

# ---------- P8-9 性能 ----------
if ($SkipUi -or $SkipPerf) {
    Write-Output 'P8-9 SKIP(按参数跳过，需单独运行 run-walk.ps1 -Walk perf-fullscreen -Release)  性能'
} else {
    if (-not (Test-Path -LiteralPath (Join-Path $fixtures 'perf2000'))) {
        Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\make-fixtures.ps1 -PerfOnly' | Out-Null
    }
    $w = Invoke-Walk 'perf-fullscreen' 8 2 '-Release'
    Write-Result 'P8-9' $w.Ok "release、2004 个文件：相邻翻页到清晰画面 p95 ≤150 ms、切换排序 / 筛选 ≤300 ms（退出码 $($w.Code)）"
    $w.Lines | Where-Object { $_ -match '翻|切换|读完|进入全屏|100%|内存|缓存：|缩略图补齐' -and $_ -notmatch '\[INFO\]|\[WARN\]' } | ForEach-Object { Write-Output "    $_" }
}

# ---------- 附加 ----------
$a = Invoke-Tests '-p cardcopy-app p8_' 4
Write-Result 'P8-附a' $a.Ok "服务层：全屏取图只认打开文件夹里的号、视频地址只给视频、换文件夹后取消、显示时区改动后重发时间、界面状态记忆（通过 $($a.Passed) 个）"
$a1 = Invoke-Tests '-p cardcopy-core --lib marks::' 5
$a2 = Invoke-Tests '-p cardcopy-core --lib browse::sort' 2
$a3 = Invoke-Tests '-p cardcopy-core --lib viewer::' 2
Write-Result 'P8-附b' ($a1.Ok -and $a2.Ok -and $a3.Ok) '单元测试：XMP 解析（属性 / 元素写法、坏输入）、评级优先级、自然排序、EXIF 方向改写、同名 JPEG 判定'
$a = Invoke-Tests '-p cardcopy-core --test browse_event_order' 1
Write-Result 'P8-附c' $a.Ok '打开的文件夹里 .xmp 增改删、新增照片：事件按先后到达，按事件拼出的列表不停在旧内容上'

# ---------- 回归 ----------
if ($SkipRegression) {
    Write-Output 'P8-回归 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $a = Invoke-Tests '--workspace' 395
    Write-Result 'P8-回归a' $a.Ok "cargo test --workspace（通过 $($a.Passed) 个，退出码 $($a.Code)）"

    $r = Invoke-Tool 'cargo clippy --workspace --all-targets -- -D warnings'
    Write-Result 'P8-回归b' ($r.Code -eq 0) 'cargo clippy --workspace --all-targets 无告警'
    if ($r.Code -ne 0) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
    $r = Invoke-Tool 'cargo fmt --check'
    Write-Result 'P8-回归c' ($r.Code -eq 0) 'cargo fmt --check'

    $r = Invoke-Tool 'node scripts/i18n-lint.mjs'
    Write-Result 'P8-回归d' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"
    $r = Invoke-Tool 'node scripts/check-contract.mjs'
    Write-Result 'P8-回归e' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P8.*?怎么测.*?修改过的旧测试.*?已知')
    Write-Result 'P8-回归f' $docOk 'docs/PHASES.md 有「第二轮 P8」小节，写清做法、怎么测、修改过的旧测试和已知问题'
}

if ($script:failed -gt 0) {
    Write-Output "P8 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P8 验收：全部 PASS'
exit 0
