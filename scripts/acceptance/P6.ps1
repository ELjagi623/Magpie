# 第二轮 P6「存储位置预设与认盘」验收脚本。
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File scripts\acceptance\P6.ps1 [-SkipUi] [-SkipRegression]
# 逐条打印 P6-<编号> PASS / FAIL / SKIP(原因)；有 FAIL 时退出码为 1。
#
# 换盘符、冒充盘、虚拟磁盘全部用模拟平台和临时目录。P6-7 对本机硬盘只做查询。
# 不挂载、卸载、分区或改动任何真实磁盘。
param(
    [switch]$SkipUi,
    [switch]$SkipRegression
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
    $result.Lines | Where-Object { $_ -match 'FAILED|panicked|^error|left:|right:' } | Select-Object -First 30 |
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

Test-Filtered 'P6-1' '-p cardcopy-app' 'presets_switch_and_restore' 1 '两个预设间切换后拷贝写入所选位置；重新建服务对象后选择恢复'

Test-Filtered 'P6-2' '-p cardcopy-app' 'presets_disconnect_reconnect' 1 '拔盘后「未连接」、不可选、开始被拒且原因代码明确、不改存别处；接回后自动恢复；断开和切换时放开对原盘的目录监视'

Test-Filtered 'P6-3' '-p cardcopy-app' 'presets_letter_change' 1 '同一卷 GUID 换盘符后解析到新路径，拷贝成功，新路径记进配置'

Test-Filtered 'P6-4' '-p cardcopy-app' 'presets_impostor' 1 '冒充盘（GUID 不同、同盘符、同卷标、序列号 0、同名文件夹）不算已连接，开始被拒，目录树逐字节不变；无可靠身份的位置为「无法确认」'

Test-Filtered 'P6-5' '-p cardcopy-app' 'presets_delete_and_no_root_create' 1 '删除预设后磁盘内容不变且当前位置不换；根目录不存在时拒绝开始，哪里都没有新建目录'

Test-Filtered 'P6-6' '-p cardcopy-core --test r4_reconnect_reuse' '' 1 '外置盘换盘符重新接入后沿用原索引：没变化时重列 0 个目录、改一个重列 1 个；分类结果与断开前一致'

Test-Filtered 'P6-7' '-p cardcopy-platform' 'real_preset_identity' 1 '真实平台只读：testdata 下的位置解析为已连接且 GUID 非空；C: 与 D: 身份不同；本机硬盘的承载查询为「直接在物理盘上」'

if ($SkipUi) {
    Write-Output 'P6-8 SKIP(按参数 -SkipUi 跳过，需单独运行)  存储位置界面走查'
} else {
    $r = Invoke-Tool 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-walk.ps1 -Walk walk-presets'
    $checks = @($r.Lines | Where-Object { $_ -match "^$([char]0x2714) " }).Count
    $shots = @(Get-ChildItem -LiteralPath (Join-Path $root '.pipeline\testdata\walk-out\walk-presets') -Filter '*.png' -ErrorAction SilentlyContinue).Count
    $ok = ($r.Code -eq 0) -and ($checks -ge 27) -and ($shots -ge 5)
    Write-Result 'P6-8' $ok "存储位置界面走查：$checks 项检查通过（两下切换、剩余空间、设置页增改删、未连接项不可点、当前位置断开与恢复），截图在 .pipeline\testdata\walk-out\walk-presets，退出码 $($r.Code)"
    if (-not $ok) { $r.Lines | Select-Object -Last 30 | ForEach-Object { Write-Output "    $_" } }
}

# ---------- 附加：认盘的补充反向用例 ----------

Test-Filtered 'P6-附a' '-p cardcopy-core --test r9_destination_swap' '' 1 '拷贝开始后目标换成冒充盘或整个消失：立即停止，不写冒充盘、不重建原路径'
Test-Filtered 'P6-附b' '-p cardcopy-app' 'a_folder_chosen_directly_is_not_written_on_another_disk' 1 '直接选的文件夹所在路径换了盘：拒绝，直到用户重新选择'
Test-Filtered 'P6-附c' '-p cardcopy-app' 'an_old_default_root_becomes_a_directly_chosen_folder' 1 '旧配置的 default_root 迁移为自定义路径'
Test-Filtered 'P6-附d' '-p cardcopy-platform --lib' 'identity::' 3 '认盘比较规则单元测试（GUID 优先；没有 GUID 时序列号 0 永远不够）'
Test-Filtered 'P6-附e' '-p cardcopy-core --lib' 'a_missing_storage_root_is_never_created' 1 '只建项目文件夹这一层'

# ---------- 清卡安全审查（B3）的加强项 ----------

$r1 = Invoke-Tool 'cargo test -p cardcopy-core --test r3_display_recheck'
$r2 = Invoke-Tool 'cargo test -p cardcopy-app new_only_rechecks_verified_local_copies_before_starting'
Write-Result 'P6-审查L3' (($r1.Code -eq 0) -and ((Get-Passed $r1.Text) -ge 2) -and ($r2.Code -eq 0) -and ((Get-Passed $r2.Text) -ge 1)) '核实过的本地副本被改写或删掉后不再显示「已备份」；开始「只拷新素材」前再查一遍'
if ($r1.Code -ne 0) { Write-Tail $r1 }
if ($r2.Code -ne 0) { Write-Tail $r2 }

Test-Filtered 'P6-审查I2' '-p cardcopy-core --test r1_exclude_names' '' 4 '系统排除名单只认操作系统垃圾名（其它名字加载时拒绝、扫描时不认）；素材目录里面不套用'

$r1 = Invoke-Tool 'cargo test -p cardcopy-core --test r7_card_hosted_volume'
$r2 = Invoke-Tool 'cargo test -p cardcopy-core --lib a_volume_whose_data_lives_on_the_card_is_not_off_the_card'
$r3 = Invoke-Tool 'cargo test -p cardcopy-platform own_machine_names_are_recognised'
Write-Result 'P6-审查L1' (($r1.Code -eq 0) -and ((Get-Passed $r1.Text) -ge 3) -and ($r2.Code -eq 0) -and ((Get-Passed $r2.Text) -ge 1) -and ($r3.Code -eq 0) -and ((Get-Passed $r3.Text) -ge 1)) '承载在素材卡上的卷（含多层虚拟盘）不算卡外副本、不能拷进去、不参与对比；承载关系查不清不能清卡（模拟平台）'
foreach ($x in @($r1, $r2, $r3)) { if ($x.Code -ne 0) { Write-Tail $x } }

# ---------- 回归 ----------

if ($SkipRegression) {
    Write-Output 'P6-回归 SKIP(按参数 -SkipRegression 跳过)'
} else {
    $r = Invoke-Tool 'cargo test --workspace'
    $total = Get-Passed $r.Text
    Write-Result 'P6-回归a' (($r.Code -eq 0) -and ($total -ge 349)) "cargo test --workspace（通过 $total 个，退出码 $($r.Code)）"
    if ($r.Code -ne 0) { Write-Tail $r }

    $r = Invoke-Tool 'node scripts/i18n-lint.mjs'
    Write-Result 'P6-回归b' ($r.Code -eq 0) "i18n-lint：$($r.Lines | Select-Object -Last 1)"

    $r = Invoke-Tool 'node scripts/check-contract.mjs'
    Write-Result 'P6-回归c' ($r.Code -eq 0) "check-contract：$($r.Lines | Select-Object -Last 1)"

    $phases = Get-Content -LiteralPath (Join-Path $root 'docs\PHASES.md') -Raw -Encoding UTF8
    $docOk = [regex]::IsMatch($phases, '(?ms)^## 第二轮 P6.*?认盘规则.*?修改过的旧测试.*?已知')
    Write-Result 'P6-回归d' $docOk 'docs/PHASES.md 有「第二轮 P6」小节，写清认盘规则、修改过的旧测试和已知问题'
}

if ($script:failed -gt 0) {
    Write-Output "P6 验收：$($script:failed) 项 FAIL"
    exit 1
}
Write-Output 'P6 验收：全部 PASS'
exit 0
