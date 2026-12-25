# 删除类测试用：在系统回收站里查看 / 还原**本测试自己删掉的**文件。
#
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\recycle-test-helper.ps1 -Dir <测试目录> [-Restore]
# 输出一行 JSON：{"items":[{"from":..,"name":..}],"restored":N}
#
# 安全约定：
# - <测试目录> 必须在 .pipeline\testdata\ 下；
# - 只认「原位置在这个目录（或它的子目录）里、并且文件名以 cardcopy-test- 开头」的条目，
#   别的条目一个都不读详情、不输出、不动；
# - 只做「还原」（把文件放回原处）。**从不清空回收站，从不永久删除任何东西。**
param(
    [Parameter(Mandatory = $true)][string]$Dir,
    [switch]$Restore
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path -Parent $PSScriptRoot
$testdata = [System.IO.Path]::GetFullPath((Join-Path $root '.pipeline\testdata'))
$full = [System.IO.Path]::GetFullPath($Dir).TrimEnd('\')
if (-not $full.StartsWith($testdata + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "目录不在 .pipeline\testdata\ 下：$full"
}

$shell = New-Object -ComObject Shell.Application
function Get-Mine {
    $bin = $shell.NameSpace(10)
    $out = @()
    foreach ($item in @($bin.Items())) {
        $from = [string]$item.ExtendedProperty('System.Recycle.DeletedFrom')
        if (-not $from) { continue }
        $inside = $from.Equals($full, [System.StringComparison]::OrdinalIgnoreCase) -or
            $from.StartsWith($full + '\', [System.StringComparison]::OrdinalIgnoreCase)
        if (-not $inside) { continue }
        $name = [string]$item.ExtendedProperty('System.FileName')
        if (-not $name) { $name = [string]$item.Name }
        if (-not $name.StartsWith('cardcopy-test-', [System.StringComparison]::OrdinalIgnoreCase)) { continue }
        $out += [pscustomobject]@{ From = $from; Name = $name; Item = $item }
    }
    return $out
}

$mine = @(Get-Mine)
$restored = 0
if ($Restore) {
    foreach ($entry in $mine) {
        $target = Join-Path $entry.From $entry.Name
        if (Test-Path -LiteralPath $target) { throw "原位置已经有同名文件，不还原：$target" }
        $entry.Item.InvokeVerb('undelete')
        $deadline = (Get-Date).AddSeconds(15)
        while (-not (Test-Path -LiteralPath $target) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100 }
        if (-not (Test-Path -LiteralPath $target)) { throw "还原没有成功：$target" }
        $restored++
    }
}
$list = @($mine | ForEach-Object { @{ from = $_.From; name = $_.Name } })
@{ items = $list; restored = $restored } | ConvertTo-Json -Compress -Depth 4
