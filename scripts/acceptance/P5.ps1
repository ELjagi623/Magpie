# 第二轮 P5「只拷新素材、内容核实与整卡清卡规则」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P5.ps1 [-SkipRealCard] [-SkipUi]
# 逐条打印 P5-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# 清卡、格式化只用模拟平台和临时目录里的虚拟卡。P5-1 用真实素材（只读原件；在
# testdata\work 下用硬链接建测试根，跑完自动删掉链接和本次拷出的文件）。
param(
    [switch]$SkipRealCard,
    [switch]$SkipUi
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

function Write-Tail($result) {
    $result.Lines | Where-Object { $_ -match 'FAILED|panicked|^error|left:|right:|SKIP' } | Select-Object -First 30 |
        ForEach-Object { Write-Output "    $_" }
}

# 运行按名字过滤的测试，要求实际通过数达到 $min（过滤词匹配不到任何测试时 cargo 也返回成功）。
function Test-Filtered([string]$id, [string]$cargoArgs, [string]$filter, [int]$min, [string]$what) {
    $r = Invoke-Tool "cargo test $cargoArgs $filter"
    $passed = Get-Passed $r.Text
    $ok = ($r.Code -eq 0) -and ($passed -ge $min)
    Write-Result $id $ok "$what（$(if ($filter) { "过滤词 $filter，" })通过 $passed 个测试，退出码 $($r.Code)）"
    if (-not $ok) { Write-Tail $r }
}

$fixtures = Join-Path $root '.pipeline\testdata\fixtures'

# ---------- P5-1 真实素材上的「只拷新素材」 ----------

if ($SkipRealCard) {
    Write-Output 'P5-1 SKIP(按参数 -SkipRealCard 跳过，需单独运行)  删掉 11 个本地文件后只拷新素材'
} elseif (-not ((Test-Path -LiteralPath (Join-Path $fixtures 'realcard-full\DCIM')) -and (Test-Path -LiteralPath (Join-Path $fixtures 'campus-copy')))) {
    Write-Result 'P5-1' $false '没有测试素材 realcard-full / campus-copy：先运行 scripts\make-fixtures.ps1'
} else {
    $env:CARDCOPY_FIXTURES = $fixtures
    # 两个用例：计划里的只拷新素材；附加的整套完整核实（只读，不清除任何东西）。
    $r = Invoke-Tool 'cargo test -p cardcopy-core --release --test r3_copy_new_real -- --ignored --nocapture --test-threads=1'
    $env:CARDCOPY_FIXTURES = $null
    $ok = ($r.Code -eq 0) -and ((Get-Passed $r.Text) -eq 2)
    Write-Result 'P5-1' $ok '删掉 11 个本地文件后「只拷新素材」恰好拷这 11 个，其余本地文件哈希与修改时间不变（附：手动导出的 1029 个完整核实通过、两侧读满，108 张改写过的保留）'
    $r.Lines | Where-Object { $_ -match '^分类|只拷新素材拷了|其余 \d+|完整核实 |整卡判断' } | ForEach-Object { Write-Output "    $_" }
    if (-not $ok) { Write-Tail $r }
}

Test-Filtered 'P5-2' '-p cardcopy-core --test r3_scope' '' 4 '疑似默认不拷、一键加入后拷；全部拷贝时内容相同的跳过；分组里只有要拷的文件；没有新素材时返回 copy.no_new_files 且不建任何文件夹'

Test-Filtered 'P5-3' '-p cardcopy-core --test r7_mixed_card' '' 1 '混合卡：格式化被拒，各类数量与构造一致；删除模式只删本次拷贝和已核实的，其余逐字节、修改时间不变，管理文件仍在'

Test-Filtered 'P5-4' '-p cardcopy-core --test r7_verify_reads' '' 3 '核实前不可清除；核实读取字节数 = 卡与本地两侧文件大小之和；改内容后还原大小和修改时间时核实失败'

Test-Filtered 'P5-5' '-p cardcopy-core --test r7_local_gone_before_execute' '' 3 '执行前本地副本消失：对应卡文件不删并列出原因；格式化整个拒绝'

Test-Filtered 'P5-6' '-p cardcopy-core --test r7_all_backed_up' '' 2 '全部已备份：0 个新素材、没有拷贝任务，核实后允许快速格式化（模拟平台），数量正确'

Test-Filtered 'P5-7' '-p cardcopy-core --test r7_grouped' '' 3 '多文件夹任务按整卡判断：两组都拷完允许格式化，任一组本次不拷则拒绝'

Test-Filtered 'P5-8' '-p cardcopy-core --test r7_culled' '' 2 '选片中删除的要单独勾选才纳入；确认框带数量和 clear.culled.no_local_copy'

Test-Filtered 'P5-9' '-p cardcopy-app' 'verify_dropped_on_removal' 1 '核实后拔卡再插（或只换介质）：核实结果和清卡资格都要重来'

# ---------- 附加：数据安全反向用例与服务层 ----------

Test-Filtered 'P5-安全a' '-p cardcopy-core --test r7_safety' '' 11 '反向用例：卡自身（硬链接、联接点、绕路）不算备份；不能绕过缓存读不算；续传沿用的条目要重新核实；拷贝失败或没跑完整卡不能清；换介质、核实途中换卡、弱身份抽样'
Test-Filtered 'P5-安全b' '-p cardcopy-core --lib' 'localcopy' 4 '本地副本判定单元测试（含还原修改时间的改写）'
Test-Filtered 'P5-安全c' '-p cardcopy-app' 'service::tests::clearing' 7 '服务层：核实是独占任务且可取消、途中拔卡作废、只拷新素材按用户看到的版本、确认框数量对不上拒绝执行、未跑完的拷贝阻止清卡'

# ---------- P5-10 界面走查与回归 ----------

if ($SkipUi) {
    Write-Output 'P5-10 SKIP(按参数 -SkipUi 跳过，需单独运行)  清卡界面走查'
} else {
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-clear'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root '.pipeline\testdata\walk-out\walk-clear') -Filter '*.png' -ErrorAction SilentlyContinue).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge 49) -and ($shots -ge 12)
    Write-Result 'P5-10' $ok "清卡界面走查：$checks 项检查通过（范围选择、核实进度与取消、各项数量、保留原因、单独勾选、拒绝原因、真实删除），截图在 .pipeline\testdata\walk-out\walk-clear，退出码 $($r.Code)"
    if (-not $ok) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
}

$r = Invoke-Tool 'cargo test --workspace'
$total = Get-Passed $r.Text
Write-Result 'P5-10回归a' (($r.Code -eq 0) -and ($total -ge 321)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
if ($r.Code -ne 0) { Write-Tail $r }

$r = Invoke-Tool 'node scripts/i18n-lint.mjs'
Write-Result 'P5-10回归b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

$r = Invoke-Tool 'node scripts/check-contract.mjs'
Write-Result 'P5-10回归c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

$phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
$docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P5.*?已备份（显示）.*?可清除（依据）.*?修改过的旧测试')
Write-Result 'P5-10回归d' $docOk 'docs/PHASES.md 有「第二轮 P5」小节，写清显示与清卡依据的区别并说明修改过的旧测试'

if ($script:failed -gt 0) {
    Write-Output "P5 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P5 验收：全部 PASS'
exit 0
