# 依次运行所有已有阶段的验收脚本（P1.ps1、P2.ps1……），任何一个失败则整体失败。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\all.ps1
# 只认 P<数字>.ps1（P9-independent-read.ps1 由 P9.ps1 调用，不单独当一个阶段跑；第二轮 P12 起）。

$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$scripts = Get-ChildItem -LiteralPath $PSScriptRoot -Filter 'P*.ps1' | Where-Object { $_.Name -match '^P\d+\.ps1$' } |
    Sort-Object { [int]($_.BaseName.Substring(1)) }
$failed = @()
foreach ($s in $scripts) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File $s.FullName
    if ($LASTEXITCODE -ne 0) { $failed += $s.BaseName }
}
if ($failed.Count -gt 0) {
    Write-Output "验收失败的阶段：$($failed -join ' ')"
    exit 1
}
Write-Output "全部阶段验收通过（$($scripts.Count) 个脚本）"
exit 0
