# P9 验收 4（R12.10 的替代验证）：用和本软件无关的读取器核对写进去的标记。
#   - Windows WIC（System.Windows.Media.Imaging.BitmapDecoder，查询 /xmp/xmp:Rating、xmp:Label）
#   - Windows 属性系统（资源管理器用的 System.Rating：1★=1、2★=25、3★=50、4★=75、5★=99）
#   - PowerShell 的 [xml] 按命名空间读 sidecar
# **Lightroom Classic 未实测**（本机没有安装）。
#
# 只写 .pipeline\testdata\work\ 下的独立复制件（Copy-Item），绝不写 fixtures 原件。
#
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P9-independent-read.ps1
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location -LiteralPath $root
$testdata = Join-Path $root '.pipeline\testdata'
$source = Join-Path $testdata 'fixtures\realcard-small\DCIM'
if (-not (Test-Path -LiteralPath $source)) { Write-Output "SKIP: 缺少 $source"; exit 2 }

cmd /c "cargo build -p cardcopy 2>&1" | Select-Object -Last 1
if ($LASTEXITCODE -ne 0) { throw '编译失败' }
$cli = Join-Path $root 'target\debug\cardcopy.exe'

$work = Join-Path $testdata ("work\p9-independent-" + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
$cardhome = Join-Path $work 'home'
$photos = Join-Path $work 'photos'
New-Item -ItemType Directory -Force -Path $cardhome, $photos | Out-Null

Add-Type -AssemblyName PresentationCore
Add-Type -AssemblyName System.Drawing

$script:failed = 0
$script:checked = 0
function Test-Value([string]$what, $got, $want) {
    $script:checked++
    if ("$got" -ne "$want") {
        $script:failed++
        Write-Output "  不一致：$what 读到「$got」，应为「$want」"
    }
}

function Get-Hash($path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash }

function Copy-Private([string]$from, [string]$name) {
    $to = Join-Path $photos $name
    Copy-Item -LiteralPath $from -Destination $to
    $links = @(cmd /c "fsutil hardlink list `"$to`" 2>nul")
    if ($links.Count -gt 1) { throw "不是独立的复制件：$to" }
    return $to
}

function Set-Mark([string]$path, [string[]]$options) {
    # 命令行把日志写到标准错误；PowerShell 5.1 会把它当错误，这里只看退出码。
    $ErrorActionPreference = 'Continue'
    $out = & $cli --home $cardhome dev mark $path @options 2>&1
    if ($LASTEXITCODE -ne 0) { throw "打标失败：$path $options`n$out" }
}

function Read-Wic([string]$path) {
    $stream = [System.IO.File]::OpenRead($path)
    try {
        $decoder = [System.Windows.Media.Imaging.BitmapDecoder]::Create(
            $stream, [System.Windows.Media.Imaging.BitmapCreateOptions]::PreservePixelFormat,
            [System.Windows.Media.Imaging.BitmapCacheOption]::None)
        $meta = $decoder.Frames[0].Metadata
        return @{ Rating = $meta.GetQuery('/xmp/xmp:Rating'); Label = $meta.GetQuery('/xmp/xmp:Label') }
    } finally { $stream.Dispose() }
}

function Read-ShellRating([string]$path) {
    $shell = New-Object -ComObject Shell.Application
    $item = $shell.Namespace((Split-Path -Parent $path)).ParseName((Split-Path -Leaf $path))
    $value = $item.ExtendedProperty('System.Rating')
    [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($shell)
    return $value
}

function Read-Sidecar([string]$path) {
    [xml]$doc = [System.IO.File]::ReadAllText($path)
    $ns = New-Object System.Xml.XmlNamespaceManager($doc.NameTable)
    $ns.AddNamespace('r', 'http://www.w3.org/1999/02/22-rdf-syntax-ns#')
    $ns.AddNamespace('m', 'http://ns.adobe.com/xap/1.0/')
    $get = {
        param($name)
        $node = $doc.SelectSingleNode("//r:RDF/r:Description/@m:$name", $ns)
        if ($null -eq $node) { $node = $doc.SelectSingleNode("//r:RDF/r:Description/m:$name", $ns) }
        # PowerShell 给 XML 节点做的属性适配会盖住 .InnerText，直接调方法。
        if ($null -ne $node) { $node.get_InnerText() } else { $null }
    }
    return @{ Rating = (& $get 'Rating'); Label = (& $get 'Label') }
}

$fuji = Get-ChildItem -LiteralPath (Join-Path $source '104_FUJI') -Filter *.JPG | Sort-Object Name | Select-Object -First 1
$nikon = Get-ChildItem -LiteralPath $source -Recurse -Filter _DSC*.JPG | Sort-Object Name | Select-Object -First 1
$raf = Get-ChildItem -LiteralPath (Join-Path $source '104_FUJI') -Filter *.RAF | Sort-Object Name | Select-Object -First 1
$originals = @{}
foreach ($f in @($fuji, $nikon, $raf)) { $originals[$f.FullName] = Get-Hash $f.FullName }

# 一张本来没有 XMP 的 JPG（走「插入新段」那条路）。
$plain = Join-Path $photos 'plain.jpg'
$bitmap = New-Object System.Drawing.Bitmap 320, 200
$bitmap.Save($plain, [System.Drawing.Imaging.ImageFormat]::Jpeg)
$bitmap.Dispose()

$jpegs = @(
    (Copy-Private $fuji.FullName ('fuji_' + $fuji.Name)),
    (Copy-Private $nikon.FullName ('nikon_' + $nikon.Name)),
    $plain)
$percent = @{ 1 = 1; 2 = 25; 3 = 50; 4 = 75; 5 = 99 }
$labels = @{ 1 = 'Red'; 2 = 'Yellow'; 3 = 'Green'; 4 = 'Blue'; 5 = 'Purple' }
foreach ($jpeg in $jpegs) {
    $name = Split-Path -Leaf $jpeg
    $row = @()
    foreach ($stars in 1..5) {
        Set-Mark $jpeg @('--rating', "$stars", '--label', $labels[$stars])
        $wic = Read-Wic $jpeg
        $shellRating = Read-ShellRating $jpeg
        Test-Value "$name WIC xmp:Rating" $wic.Rating $stars
        Test-Value "$name WIC xmp:Label" $wic.Label $labels[$stars]
        Test-Value "$name System.Rating（$stars 星）" $shellRating $percent[$stars]
        $row += "$stars★: WIC=$($wic.Rating) $($wic.Label) System.Rating=$shellRating"
    }
    foreach ($value in -1, 0) {
        Set-Mark $jpeg @("--rating=$value", '--label=')
        $wic = Read-Wic $jpeg
        Test-Value "$name WIC xmp:Rating（$value）" $wic.Rating $value
        Test-Value "$name WIC xmp:Label（已清除）" $wic.Label ''
        $row += "${value}: WIC=$($wic.Rating) System.Rating=$(Read-ShellRating $jpeg)"
    }
    Write-Output "$name`n  $($row -join "`n  ")"
}

$rawCopy = Copy-Private $raf.FullName $raf.Name
$rawHash = Get-Hash $rawCopy
$sidecar = [System.IO.Path]::ChangeExtension($rawCopy, '.xmp')
foreach ($stars in 1..5) {
    Set-Mark $rawCopy @('--rating', "$stars", '--label', $labels[$stars])
    $read = Read-Sidecar $sidecar
    Test-Value "sidecar xmp:Rating" $read.Rating $stars
    Test-Value "sidecar xmp:Label" $read.Label $labels[$stars]
}
Set-Mark $rawCopy @('--rating=-1')
Test-Value 'sidecar 拒绝' (Read-Sidecar $sidecar).Rating '-1'
Test-Value 'RAF 逐字节不变' (Get-Hash $rawCopy) $rawHash
Write-Output "$($raf.Name) sidecar：1–5 星、拒绝、颜色标签由 [xml] 按命名空间读出一致"

foreach ($path in $originals.Keys) { Test-Value "fixtures 原件未变：$path" (Get-Hash $path) $originals[$path] }
Remove-Item -LiteralPath $work -Recurse -Force

Write-Output "核对 $($script:checked) 项，不一致 $($script:failed) 项。Lightroom Classic 未实测。"
if ($script:failed -gt 0) { exit 1 }
exit 0
