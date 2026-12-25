# 从 D:\Projects 的参考数据只读复制出测试素材到 .pipeline\testdata\fixtures\。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\make-fixtures.ps1 [-SkipCampus]
#
# 安全约定：
# - 源目录只读：只作为 robocopy 的来源，从不写入、改名或删除；
# - 目标必须在 .pipeline\testdata\ 下（开头和每次复制前都核对）；
# - robocopy 只用 /E /COPY:DAT /DCOPY:T，不用 /MIR、/PURGE、/MOVE，本脚本不删除任何文件；
# - 可重复运行：目标已齐全（核对文件数）就跳过，缺了就补齐，多了则报错交给人处理。
#
# 生成：
#   fixtures\realcard-full\    按卡结构重排的真实卡内容（DCIM\104_FUJI 867 个、DCIM\111D7200 270 个、
#                              FFDB\FFXFER.DAT、根目录 NIKON001.DSC（设隐藏属性）），约 20 GB
#   fixtures\realcard-small\   同结构的子集
#   fixtures\campus-copy\      手动导出的完整副本（约 20 GB；-SkipCampus 跳过）
param(
    [switch]$SkipCampus,
    [switch]$PerfOnly,
    [string]$SourceRoot = 'D:\Projects'
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent $PSScriptRoot
$testdata = [System.IO.Path]::GetFullPath((Join-Path $root '.pipeline\testdata'))
$fixtures = Join-Path $testdata 'fixtures'

function Assert-InTestdata([string]$path) {
    $full = [System.IO.Path]::GetFullPath($path)
    if (-not $full.StartsWith($testdata + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "目标不在 .pipeline\testdata\ 下，拒绝写入：$full"
    }
    $src = [System.IO.Path]::GetFullPath($SourceRoot)
    if ($full.StartsWith($src.TrimEnd('\') + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "目标位于参考数据目录内，拒绝写入：$full"
    }
}

function Get-FileCount([string]$dir) {
    if (-not (Test-Path -LiteralPath $dir)) { return 0 }
    return @(Get-ChildItem -LiteralPath $dir -Recurse -Force -File).Count
}

# 复制整个目录（$names 为空）或其中指定名字的文件。
function Copy-ReadOnly([string]$from, [string]$to, [string[]]$names) {
    Assert-InTestdata $to
    if (-not (Test-Path -LiteralPath $from -PathType Container)) { throw "源目录不存在：$from" }
    $options = @('/COPY:DAT', '/DCOPY:T', '/R:1', '/W:1', '/NFL', '/NDL', '/NJH', '/NJS', '/NP')
    if ($names) {
        & robocopy.exe $from $to @names @options | Out-Null
    } else {
        & robocopy.exe $from $to /E @options | Out-Null
    }
    if ($LASTEXITCODE -ge 8) { throw "robocopy 失败（退出码 $LASTEXITCODE）：$from -> $to" }
}

# 已齐全返回 $true；文件比预期多时报错（不自动删除）。
function Test-Complete([string]$name, [string]$dir, [int]$expected) {
    $have = Get-FileCount $dir
    if ($have -eq $expected) {
        Write-Output "$name 已存在且文件数正确（$have 个），跳过"
        return $true
    }
    if ($have -gt $expected) {
        throw "$name 里有 $have 个文件，多于预期的 $expected 个。请人工检查 $dir（本脚本不删除任何文件）"
    }
    return $false
}

function Set-HiddenAttribute([string]$path) {
    Assert-InTestdata $path
    $item = Get-Item -LiteralPath $path -Force
    $item.Attributes = $item.Attributes -bor [System.IO.FileAttributes]::Hidden
}

# ---------- perf2000（选片性能素材） ----------
# 用 NTFS 硬链接把 realcard-full 的素材链出约 2000 个文件，不占额外空间：A\ 和 B\ 各链一份
# 104_FUJI，另链一份 111D7200。
# 注意：硬链接和 realcard-full 是同一份数据，**任何会改写文件内容的测试（打标记等）都不能
# 用 perf2000**。
function New-Perf2000 {
    $from = Join-Path $fixtures 'realcard-full\DCIM'
    if (-not (Test-Path -LiteralPath $from -PathType Container)) { throw "需要先生成 realcard-full：$from" }
    $perf = Join-Path $fixtures 'perf2000'
    Assert-InTestdata $perf
    $expected = 867 * 2 + 270
    if (Test-Complete 'perf2000' $perf $expected) { return }
    foreach ($pair in @(@('104_FUJI', 'A'), @('104_FUJI', 'B'), @('111D7200', '111D7200'))) {
        $source = Join-Path $from $pair[0]
        $target = Join-Path $perf $pair[1]
        Assert-InTestdata $target
        New-Item -ItemType Directory -Force -Path $target | Out-Null
        foreach ($file in @(Get-ChildItem -LiteralPath $source -File -Force)) {
            $link = Join-Path $target $file.Name
            if (-not (Test-Path -LiteralPath $link)) {
                New-Item -ItemType HardLink -Path $link -Target $file.FullName | Out-Null
            }
        }
    }
    $have = Get-FileCount $perf
    if ($have -ne $expected) { throw "perf2000 文件数不对：$have（应 $expected）" }
    Write-Output "perf2000 就绪：$have 个文件（硬链接）"
}

Assert-InTestdata $fixtures
if ($PerfOnly) {
    # 只从已有的 realcard-full 生成 perf2000，完全不访问参考数据目录。
    New-Perf2000
    exit 0
}
$testing = Join-Path $SourceRoot '2026.11.30 - Testing'
$campus = Join-Path $SourceRoot '2026.11.27 - Campus Cup'
foreach ($d in @($testing, $campus)) {
    if (-not (Test-Path -LiteralPath $d -PathType Container)) { throw "参考数据不存在：$d" }
}

# ---------- realcard-full ----------
$full = Join-Path $fixtures 'realcard-full'
if (-not (Test-Complete 'realcard-full' $full 1139)) {
    Write-Output '复制 realcard-full（约 20 GB）……'
    Copy-ReadOnly (Join-Path $testing '104_FUJI') (Join-Path $full 'DCIM\104_FUJI') $null
    Copy-ReadOnly (Join-Path $testing '111D7200') (Join-Path $full 'DCIM\111D7200') $null
    Copy-ReadOnly (Join-Path $testing 'FFDB') (Join-Path $full 'FFDB') @('FFXFER.DAT')
    Copy-ReadOnly $testing $full @('NIKON001.DSC')
}
Set-HiddenAttribute (Join-Path $full 'NIKON001.DSC')
$fuji = Get-FileCount (Join-Path $full 'DCIM\104_FUJI')
$nikon = Get-FileCount (Join-Path $full 'DCIM\111D7200')
$total = Get-FileCount $full
if ($fuji -ne 867 -or $nikon -ne 270 -or $total -ne 1139) {
    throw "realcard-full 文件数不对：104_FUJI $fuji（应 867）、111D7200 $nikon（应 270）、合计 $total（应 1139）"
}
Write-Output "realcard-full 就绪：104_FUJI $fuji、111D7200 $nikon、管理文件 2"

# ---------- realcard-small ----------
$small = Join-Path $fixtures 'realcard-small'
$fujiSrc = Join-Path $testing '104_FUJI'
$groups = @(Get-ChildItem -LiteralPath $fujiSrc -File -Filter 'DSCF*.JPG' |
        Where-Object { $_.BaseName -ge 'DSCF4306' } | Sort-Object Name |
        Select-Object -First 20 -ExpandProperty BaseName)
$fujiNames = @()
foreach ($g in $groups) { $fujiNames += "$g.JPG"; $fujiNames += "$g.RAF" }
$fujiNames += @('DSCF4347.MOV', 'DSCF4611.MOV')
$nikonNames = @(Get-ChildItem -LiteralPath (Join-Path $testing '111D7200') -File -Filter '*.JPG' |
        Sort-Object Name | Select-Object -First 20 -ExpandProperty Name)
$smallExpected = $fujiNames.Count + $nikonNames.Count + 2
if (-not (Test-Complete 'realcard-small' $small $smallExpected)) {
    Write-Output "复制 realcard-small（$smallExpected 个文件）……"
    Copy-ReadOnly $fujiSrc (Join-Path $small 'DCIM\104_FUJI') $fujiNames
    Copy-ReadOnly (Join-Path $testing '111D7200') (Join-Path $small 'DCIM\111D7200') $nikonNames
    Copy-ReadOnly (Join-Path $testing 'FFDB') (Join-Path $small 'FFDB') @('FFXFER.DAT')
    Copy-ReadOnly $testing $small @('NIKON001.DSC')
}
Set-HiddenAttribute (Join-Path $small 'NIKON001.DSC')
if ((Get-FileCount $small) -ne $smallExpected) { throw "realcard-small 文件数不对（应 $smallExpected）" }
Write-Output "realcard-small 就绪：$smallExpected 个文件"

# ---------- campus-copy ----------
if ($SkipCampus) {
    Write-Output '按要求跳过 campus-copy'
} else {
    $dst = Join-Path $fixtures 'campus-copy\2026.11.27 - Campus Cup'
    $expected = Get-FileCount $campus
    if (-not (Test-Complete 'campus-copy' $dst $expected)) {
        Write-Output '复制 campus-copy（约 20 GB）……'
        Copy-ReadOnly $campus $dst $null
    }
    if ((Get-FileCount $dst) -ne $expected) { throw "campus-copy 文件数不对（应 $expected）" }
    Write-Output "campus-copy 就绪：$expected 个文件"
}

New-Perf2000
Write-Output "测试素材就绪：$fixtures"
exit 0
