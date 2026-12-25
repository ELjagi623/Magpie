# 界面走查运行器：编译并启动 CardCopy（独立的配置目录和 WebView2 用户数据目录），
# 经 WebView2 调试协议运行 app\ui-test\<名称>.mjs，结束后关闭程序。
#
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walkthrough [-Lang zh|en] [-Release]
#
# 安全约定：
# - CARDCOPY_HOME 和 WEBVIEW2_USER_DATA_FOLDER 强制指到 .pipeline\testdata\ 下的全新目录，
#   启动后核对 WebView2 确实用了这个目录，否则立即关掉程序。绝不使用用户真实的配置目录。
# - 存储根目录和用于真正清卡的虚拟卡在 .pipeline\testdata\ 下。另有一张虚拟卡放在系统临时目录
#   （系统盘），只用来验证「系统盘上的来源不能清卡」。
# - 只结束本脚本自己启动的进程。每次运行用带时间戳的新目录；走查通过（退出码 0）后只删除
#   本次新建的这几个目录（先确认在 .pipeline\testdata\ 下），失败或加 -KeepWork 时保留以便排查。
#
# 走查脚本收到的参数：<截图目录> <系统盘虚拟卡> <空的存储根目录> <非系统盘虚拟卡>
# 环境变量：CARDCOPY_WALK_PORT（调试端口）、CARDCOPY_WALK_HOME（本次的配置目录）、
#           CARDCOPY_WALK_LANG、CARDCOPY_WALK_RELEASE（1 表示发布构建）。
param(
    [Parameter(Mandatory = $true)][string]$Walk,
    [ValidateSet('zh', 'en')][string]$Lang = 'zh',
    [switch]$Release,
    [switch]$KeepWork
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent $PSScriptRoot
$testdata = [System.IO.Path]::GetFullPath((Join-Path $root '.pipeline\testdata'))

if ($Walk -notmatch '^[A-Za-z0-9_-]+$') { throw "走查名称只能含字母、数字、- 和 _：$Walk" }
$walkScript = Join-Path $root "app\ui-test\$Walk.mjs"
if (-not (Test-Path -LiteralPath $walkScript)) { throw "找不到走查脚本：$walkScript" }

function Assert-InTestdata([string]$path) {
    $full = [System.IO.Path]::GetFullPath($path)
    if (-not $full.StartsWith($testdata + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "目录不在 .pipeline\testdata\ 下：$full"
    }
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
$walkHome = Join-Path $testdata "home-walk-$Walk-$stamp"
$webview = Join-Path $testdata "webview-walk-$Walk-$stamp"
$work = Join-Path $testdata "walk-work\$Walk-$stamp"
$out = Join-Path $testdata "walk-out\$Walk"
foreach ($dir in @($walkHome, $webview, $work, $out)) {
    Assert-InTestdata $dir
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}
$storage = Join-Path $work 'root'
$card2 = Join-Path $work 'uitest-card'
$card = Join-Path ([System.IO.Path]::GetTempPath()) "cardcopy-walk\$Walk-$stamp\card"
$groupCard = Join-Path $work 'grouping-card'
New-Item -ItemType Directory -Force -Path $storage | Out-Null

# ---------- 编译 ----------
Set-Location -LiteralPath $root
$buildArgs = @('build', '-p', 'cardcopy-app', '-p', 'cardcopy')
if ($Release) { $buildArgs += '--release' }
Write-Output "编译：cargo $($buildArgs -join ' ')"
cmd /c "cargo $($buildArgs -join ' ') 2>&1" | Select-Object -Last 3
if ($LASTEXITCODE -ne 0) { throw '编译失败' }
$profileDir = if ($Release) { 'target\release' } else { 'target\debug' }
$appExe = Join-Path $root "$profileDir\cardcopy-app.exe"
$cli = Join-Path $root "$profileDir\cardcopy.exe"

# ---------- 配置与虚拟卡 ----------
# 预置一张不存在的「已记住的卡」，走查里用来测试移除。
$config = @"
language = "$Lang"

[[known_cards]]
volume_serial = 305419896
label = "TESTCARD"
added_at = "2026-01-01T00:00:00+08:00"
"@
[System.IO.File]::WriteAllText((Join-Path $walkHome 'config.toml'), $config, (New-Object System.Text.UTF8Encoding($false)))

$saved = @{}
function Set-Env([string]$name, [string]$value) {
    if (-not $saved.ContainsKey($name)) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }
    [Environment]::SetEnvironmentVariable($name, $value)
}

function Add-CardFile([string]$cardDir, [string]$rel, [string]$text) {
    $path = Join-Path $cardDir $rel
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
    [System.IO.File]::WriteAllText($path, $text)
}

$app = $null
$code = 1
try {
    Set-Env 'CARDCOPY_HOME' $walkHome
    # 发布构建没有调试用的延时，用大一些的视频让进度和取消来得及观察。
    $videoMb = if ($Release) { 200 } else { 2 }
    # 栏目切换走查要求拷贝持续几秒，好在选片里看进度。
    if ($Walk -eq 'walk-sections' -and -not $Release) { $videoMb = 120 }
    # 删除走查要在拷贝进行中试着删正在拷贝的目标里的文件。
    if ($Walk -eq 'walk-delete' -and -not $Release) { $videoMb = 200 }
    foreach ($dir in @($card, $card2)) {
        & $cli --home $walkHome make-virtual-card $dir --video-mb $videoMb | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "生成虚拟卡失败：$dir" }
    }
    # 相机管理文件和一个认不出的文件（扫描预览、不拷贝清单）。
    Add-CardFile $card 'FFDB\FFXFER.DAT' 'fuji camera database'
    Add-CardFile $card 'NIKON001.DSC' 'nikon'
    $hidden = Get-Item -LiteralPath (Join-Path $card 'NIKON001.DSC') -Force
    $hidden.Attributes = $hidden.Attributes -bor [System.IO.FileAttributes]::Hidden
    Add-CardFile $card 'README.TXT' 'not a photo'
    Add-CardFile $card2 'FFDB\FFXFER.DAT' 'fuji camera database'
    # 带拍摄时间的虚拟卡（按时间分组的走查用）。
    & $cli --home $walkHome dev make-card $groupCard | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "生成分组用虚拟卡失败：$groupCard" }

    # 备份对比走查另要一张 2000 个文件的卡（量分类时的界面帧间隔）。
    $perfCard = Join-Path $work 'perf-card'
    $browserArgs = ''
    if ($Walk -eq 'walk-classify') {
        & $cli --home $walkHome dev make-card $perfCard --files 2000 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "生成性能卡失败：$perfCard" }
        # 索引每列一个文件夹停一下（仅调试构建认），让「准备中」能稳定观察到。
        Set-Env 'CARDCOPY_DEBUG_INDEX_DELAY_MS' '150'
        Set-Env 'CARDCOPY_WALK_PERF_CARD' $perfCard
        # 窗口被挡住时浏览器会降低帧率，量帧间隔前关掉这类节流。
        $browserArgs = ' --disable-features=CalculateNativeWinOcclusion --disable-renderer-backgrounding --disable-background-timer-throttling --disable-backgrounding-occluded-windows'
    }

    # 完整核实走查：每个文件核实前停一下（仅调试构建认），让进度和取消稳定可见。
    if ($Walk -eq 'walk-clear') { Set-Env 'CARDCOPY_DEBUG_FULL_VERIFY_DELAY_MS' '400' }

    # 选片性能走查：关掉窗口被挡住时的节流，量到的帧间隔才可信。素材是性能素材的硬链接。
    if ($Walk -like '*perf*') {
        $perfSource = Join-Path $testdata 'fixtures\perf2000'
        if (-not (Test-Path -LiteralPath $perfSource)) { throw "缺少性能素材，请先运行 scripts\make-fixtures.ps1 -PerfOnly：$perfSource" }
        Set-Env 'CARDCOPY_WALK_PERF_SOURCE' $perfSource
        $browserArgs = ' --disable-features=CalculateNativeWinOcclusion --disable-renderer-backgrounding --disable-background-timer-throttling --disable-backgrounding-occluded-windows'
    }

    # ---------- 启动 ----------
    # 走查脚本用 node 的 fetch 连调试端口；fetch 拒绝 WHATWG「bad ports」名单上的端口（如 4190、6000），
    # 系统随机给到这些端口时走查会报 "bad port"（B6 修复时并行跑出过一次）：避开它们。
    $badPorts = @(1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103, 104, 109, 110,
        111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512, 513, 514, 515, 526, 530, 531, 532, 540, 548,
        554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665,
        6666, 6667, 6668, 6669, 6679, 6697, 10080)
    do {
        $listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
        $listener.Start()
        $port = $listener.LocalEndpoint.Port
        $listener.Stop()
    } while ($badPorts -contains $port)

    Set-Env 'WEBVIEW2_USER_DATA_FOLDER' $webview
    Set-Env 'WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS' "--remote-debugging-port=$port$browserArgs"
    # 仅调试构建认这两个变量：放慢拷贝、在校验前停一下，让走查不靠碰运气。
    Set-Env 'CARDCOPY_DEBUG_CHUNK_DELAY_MS' '20'
    Set-Env 'CARDCOPY_DEBUG_VERIFY_DELAY_MS' '1500'
    $startMs = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $app = Start-Process -FilePath $appExe -WorkingDirectory $work -PassThru
    Set-Env 'CARDCOPY_WALK_START_MS' "$startMs"
    Set-Env 'CARDCOPY_WALK_PID' "$($app.Id)"

    $ready = $false
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline) {
        if ($app.HasExited) { throw "程序启动后退出了（退出码 $($app.ExitCode)）" }
        try {
            $targets = Invoke-RestMethod -Uri "http://127.0.0.1:$port/json/list" -TimeoutSec 2
            if (@($targets | Where-Object { $_.type -eq 'page' -and $_.url -like '*tauri.localhost*' }).Count -gt 0) {
                $ready = $true
                break
            }
        } catch { }
        Start-Sleep -Milliseconds 300
    }
    if (-not $ready) { throw '60 秒内没有等到界面' }
    if (@(Get-ChildItem -LiteralPath $webview -Force).Count -eq 0) {
        throw "WebView2 没有使用指定的用户数据目录 $webview，停止走查"
    }

    Set-Env 'CARDCOPY_WALK_PORT' "$port"
    Set-Env 'CARDCOPY_WALK_HOME' $walkHome
    Set-Env 'CARDCOPY_WALK_GROUP_CARD' $groupCard
    Set-Env 'CARDCOPY_WALK_LANG' $Lang
    Set-Env 'CARDCOPY_WALK_RELEASE' $(if ($Release) { '1' } else { '0' })
    Write-Output "运行走查 $Walk（端口 $port，截图在 $out）"
    & node $walkScript $out $card $storage $card2
    $code = $LASTEXITCODE
} finally {
    if ($app -and -not $app.HasExited) {
        Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
        $app.WaitForExit(10000) | Out-Null
    }
    foreach ($name in @($saved.Keys)) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    # 走查通过就清掉本次的工作目录（素材副本、配置、WebView2 数据），失败或加了 -KeepWork 则保留以便排查。
    # 截图目录 walk-out 不动。每个目录先确认在 .pipeline\testdata\ 下；其中的硬链接删掉不影响 fixtures。
    if ($code -eq 0 -and -not $KeepWork) {
        foreach ($dir in @($work, $walkHome, $webview, (Split-Path -Parent $card))) {
            try {
                if ($dir -eq (Split-Path -Parent $card)) {
                    # 系统临时目录里的虚拟卡：只删本次带时间戳的那个目录。
                    if ($dir -like (Join-Path ([System.IO.Path]::GetTempPath()) "cardcopy-walk\$Walk-$stamp") -and (Test-Path -LiteralPath $dir)) {
                        Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Stop
                    }
                } else {
                    Assert-InTestdata $dir
                    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Stop }
                }
            } catch { Write-Output "没清掉 ${dir}：$($_.Exception.Message)" }
        }
        Write-Output '走查通过，已清掉本次的工作目录。'
    } else {
        Write-Output "本次运行目录（已保留）：配置 $walkHome；工作 $work"
    }
}
Write-Output "走查 $Walk 结束，退出码 $code"
exit $code
