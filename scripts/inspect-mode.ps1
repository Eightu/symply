#requires -Version 7.2
<#
.SYNOPSIS
One snapshot. By default no OEM mailbox access. -ReadFirmware submits two
fixed SP161 read requests. Do not change power, hotkeys or controllers during it.
#>
[CmdletBinding(DefaultParameterSetName = 'Inspect')]
param(
    [Parameter(ParameterSetName = 'Inspect')][switch] $ReadFirmware,
    [Parameter(Mandatory, ParameterSetName = 'Test')][switch] $SelfTest
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$plans = @{
    '5da85d85-eb0c-4710-a805-6da8bbcf1f02' = 2
    '653fbb7f-248b-41d0-aa49-03fabbfd5e8e' = 1
    'a9932169-f1fb-4dff-9034-fe1c4ca1886e' = 0
}
$names = @{ 0 = '高性能'; 1 = '游戏'; 2 = '办公' }

function Get-ModeLabel($Value) {
    if ($Value -is [int] -and $names.ContainsKey($Value)) { return $names[$Value] }
    return '未知'
}

function Get-ModeAssessment($Plan, $Preference, $Mode, $Supply) {
    if ($Supply -notin 'AC','Battery','Type-C' -or
        (Get-ModeLabel $Plan) -eq '未知' -or (Get-ModeLabel $Mode) -eq '未知') { return '无法确认' }
    if ($Plan -ne $Mode) { return 'EC 与 Windows 计划不一致' }
    if ($Supply -ne 'AC') {
        if ($Mode -ne 2) { return '受限供电下未使用办公模式' }
        return '符合供电限制，接电偏好单独保留'
    }
    if ((Get-ModeLabel $Preference) -eq '未知') { return '无法确认' }
    if ($Preference -ne $Mode) { return '接电偏好与当前档位不一致' }
    return '一致'
}

function ConvertFrom-ModeReply([byte[]] $Bytes, [switch] $Adapter) {
    $header = if ($Adapter) { '00FA0602' } else { '00FA0003' }
    if ($Bytes.Length -ne 32 -or [Convert]::ToHexString($Bytes, 0, 4) -ne $header) {
        throw 'Unexpected GMWMI reply size or opcode.'
    }
    $data = [BitConverter]::ToUInt32($Bytes, 4)
    if ($Adapter) {
        $aux = [BitConverter]::ToUInt32($Bytes, 8)
        $typeC = [BitConverter]::ToUInt32($Bytes, 12)
        if ($data -gt 1 -or $aux -notin @(255, $data) -or $typeC -gt 1 -or
            [Convert]::ToHexString($Bytes, 16, 16) -ne ('0' * 32)) { throw 'Invalid adapter reply.' }
        return [int]$typeC
    }
    # APMD=0 is indistinguishable from an unchanged frame or ECRD failure.
    if ($data -gt 2 -or [Convert]::ToHexString($Bytes, 8, 24) -ne ('0' * 48)) {
        throw 'Invalid APMD reply.'
    }
    if ($data -ne 0) { return [int]$data }
}

function Get-ModeContext {
    $active = & "$env:SystemRoot\System32\powercfg.exe" /getactivescheme
    if ($LASTEXITCODE -ne 0 -or "$active" -notmatch '[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}') {
        throw 'Cannot read the active Windows power plan.'
    }
    $guid = $Matches[0]
    $key = Get-Item -LiteralPath 'HKLM:\SOFTWARE\WOW6432Node\NL5\ControlCenter'
    [ordered]@{
        Scheme = $guid
        Preference = $key.GetValue('ModeBeforeDC')
        Fan = $key.GetValue('FanControlStatus')
        Line = [System.Windows.Forms.SystemInformation]::PowerStatus.PowerLineStatus.ToString()
    }
}

function Assert-ModeFirmware {
    $bios = Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\BIOS'
    if ($bios.SystemManufacturer -ne 'Hasee Computer' -or $bios.SystemProductName -ne 'QNLYS Series' -or
        $bios.BIOSVersion -ne 'SP161') { throw 'Unsupported machine or BIOS.' }
    $dsdt = (Get-Item 'HKLM:\HARDWARE\ACPI\DSDT\ALASKA\A_M_I_\01072009').GetValue('00000000')
    if ([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($dsdt)) -ne
        'B2CAD5853465EF173B9FB2B513D0B57BE4432BA2772D58495446C2E43C0647EE') {
        throw 'Unverified ACPI method table.'
    }
}

function Get-ControllerState {
    $blocked = 'ControlCenter','QControl','Q-Control','QControl.App','BetterNL5','BetterNL5.Cli','FanControl','SetPwrPlan'
    $processes = Get-Process
    if ($processes.Name | Where-Object { $_ -in $blocked }) { throw 'Conflicting controller.' }
    $daemon = @($processes | Where-Object ProcessName -eq 'ControlCenterDaemon')
    if (!$daemon.Count) { return 'Absent' }
    if ($daemon.Count -ne 1) { throw 'Multiple OEM daemons.' }
    $id = $daemon[0].Id
    $p = [System.Management.ManagementObject]::new('\\.\root\cimv2:Win32_Process.Handle="' + $id + '"')
    try {
        $p.Get()
        if ($p['Name'] -ne 'ControlCenterDaemon.exe') { throw 'OEM process changed.' }
        return "$id/$($p['CreationDate'])/$($p['ReadOperationCount'])/$($p['WriteOperationCount'])/$($p['OtherOperationCount'])"
    } finally { $p.Dispose() }
}

function Assert-IdleDaemonVersion {
    # Read just the known task. Do not load the full ScheduledTasks module.
    $scheduler = New-Object -ComObject Schedule.Service
    $scheduler.Connect()
    $task = $scheduler.GetFolder('\ControlCenter').GetTask('ControlCenter')
    $actions = $task.Definition.Actions
    $running = $task.GetInstances(0)
    if ($actions.Count -ne 1 -or $actions.Item(1).Path -ne 'ControlCenterDaemon.exe' -or
        $running.Count -ne 1 -or $running.Item(1).EnginePID -ne [int]$controllers.Split('/')[0]) {
        throw 'Unknown OEM task.'
    }
    $exe = Join-Path $actions.Item(1).WorkingDirectory 'ControlCenterDaemon.exe'
    if ((Get-FileHash -LiteralPath $exe).Hash -ne 'F6C1F0001CB857972DC78354B1FE646AD2CED132CBED03D5B3120F7A37CAD40D') {
        throw 'Unknown OEM daemon file.'
    }
}

function Get-ModeMailbox {
    if (!$ReadFirmware -or $SelfTest) { throw 'Firmware access is disabled.' }
    $object = [System.Management.ManagementObject]::new('\\.\root\wmi:RW_GMWMI.InstanceName="ACPI\\PNP0C14\\0x1_0"')
    try {
        $object.Get()
        if ($object['Active'] -ne $true -or $object['InstanceName'] -cne 'ACPI\PNP0C14\0x1_0' -or
            $object['BufferBytes'] -isnot [byte[]] -or $object['BufferBytes'].Length -ne 32) {
            throw 'Unexpected GMWMI instance.'
        }
        return $object
    } catch { $object.Dispose(); throw }
}

function Get-MailboxSnapshot {
    $object = Get-ModeMailbox
    try { return [Convert]::ToHexString($object['BufferBytes']) }
    finally { $object.Dispose() }
}

function Assert-QuietContext {
    $now = Get-ModeContext
    if (($now | ConvertTo-Json -Compress) -ne ($before | ConvertTo-Json -Compress) -or
        (Get-ControllerState) -ne $controllers) { throw 'Controller or power state changed. Discarding snapshot.' }
}

function Read-ModeField([string] $ExpectedMailbox, [switch] $Adapter) {
    Assert-QuietContext
    $object = Get-ModeMailbox
    try {
        if ([Convert]::ToHexString($object['BufferBytes']) -ne $ExpectedMailbox) {
            throw 'Shared GMWMI mailbox changed.'
        }
        # WSAA read group only. Never reuse bytes from an earlier command.
        $request = [byte[]]::new(32)
        $request[1] = 0xfa
        $request[3] = 3
        if ($Adapter) { $request[2] = 6; $request[3] = 2 }
        $object['BufferBytes'] = $request
        $options = [System.Management.PutOptions]::new()
        $options.Type = [System.Management.PutType]::UpdateOnly
        $timer = [Diagnostics.Stopwatch]::StartNew()
        [void]$object.Put($options)
        $reply = Get-MailboxSnapshot
        $timer.Stop()
        if ($timer.ElapsedMilliseconds -ge 900 -or $reply -eq [Convert]::ToHexString($request)) {
            throw 'Slow or unchanged reply. No retry. A zero mode cannot be confirmed.'
        }
        $value = ConvertFrom-ModeReply ([Convert]::FromHexString($reply)) -Adapter:$Adapter
        return @{ Reply = $reply; Value = $value; Ms = [math]::Round($timer.Elapsed.TotalMilliseconds, 2) }
    } finally { $object.Dispose() }
}

function Test-ModeInspection {
    # Exercise both exchanges with an in-memory mailbox, including stale data.
    $mock = @{ BufferBytes = [byte[]]::new(32) }
    $sent = [Collections.Generic.List[string]]::new()
    $mock | Add-Member ScriptMethod Dispose {}
    $mock | Add-Member ScriptMethod Put {
        param($Options)
        if ($Options.Type -ne 'UpdateOnly') { throw 'Unsafe Put option.' }
        $sent.Add([Convert]::ToHexString($this.BufferBytes))
    }
    function Assert-QuietContext {}
    function Get-ModeMailbox { return $mock }
    function Get-MailboxSnapshot {
        if ($sent.Count -eq 1) { return '00FA060201000000FF000000' + ('0' * 40) }
        return '00FA000302' + ('0' * 54)
    }
    $mock.BufferBytes[4] = 99
    $first = Read-ModeField -ExpectedMailbox ([Convert]::ToHexString($mock.BufferBytes)) -Adapter
    $rejected = $false
    try { Read-ModeField -ExpectedMailbox $first.Reply } catch { $rejected = $true }
    $mock.BufferBytes = [Convert]::FromHexString($first.Reply)
    $second = Read-ModeField -ExpectedMailbox $first.Reply
    if (!$rejected -or $sent.Count -ne 2 -or $first.Value -ne 0 -or $second.Value -ne 2 -or
        $sent[0] -ne ('00FA0602' + ('0' * 56)) -or $sent[1] -ne ('00FA0003' + ('0' * 56))) {
        throw 'Unexpected request or mailbox contention handling.'
    }
    $office = [byte[]]::new(32)
    $office[1] = 250
    $office[3] = 3
    $office[4] = 2
    $adapter = [byte[]]::new(32)
    $adapter[1] = 250
    $adapter[2] = 6
    $adapter[3] = 2
    $adapter[8] = 255
    if ((ConvertFrom-ModeReply $office) -ne 2 -or (ConvertFrom-ModeReply $adapter -Adapter) -ne 0) {
        throw 'Valid reply rejected.'
    }
    $office[4] = 0
    if ($null -ne (ConvertFrom-ModeReply $office)) { throw 'Unconfirmed zero accepted.' }
    $adapter[12] = 1
    if ((ConvertFrom-ModeReply $adapter -Adapter) -ne 1) { throw 'Type-C not recognized.' }
    $adapter[12] = 2
    $rejected = $false
    try { ConvertFrom-ModeReply $adapter -Adapter } catch { $rejected = $true }
    if (!$rejected) { throw 'Unknown adapter flag accepted.' }
    foreach ($index in 0,1,2,3,4,5,8,31) {
        $bad = $office.Clone()
        $bad[$index] = 255
        try { [void](ConvertFrom-ModeReply $bad) } catch { continue }
        throw "Malformed response accepted at offset $index."
    }
    if ((Get-ModeAssessment 2 2 2 AC) -ne '一致' -or
        (Get-ModeAssessment 1 1 2 AC) -ne 'EC 与 Windows 计划不一致' -or
        (Get-ModeAssessment 2 1 2 AC) -ne '接电偏好与当前档位不一致' -or
        (Get-ModeAssessment 2 1 2 Battery) -ne '符合供电限制，接电偏好单独保留' -or
        (Get-ModeAssessment 1 1 1 Type-C) -ne '受限供电下未使用办公模式' -or
        (Get-ModeAssessment $null 0 0 AC) -ne '无法确认' -or
        (Get-ModeAssessment 2 2 $null AC) -ne '无法确认') { throw 'Incorrect assessment.' }
    'Mode inspection self-test passed (synthetic only).'
}

if ($SelfTest) { Test-ModeInspection; return }
Add-Type -AssemblyName System.Windows.Forms
$before = Get-ModeContext
$plan = $plans[$before.Scheme]
$result = [ordered]@{
    Scheme = $before.Scheme
    Windows = Get-ModeLabel $plan
    ModeBeforeDC = $before.Preference
    Preference = Get-ModeLabel $before.Preference
    PowerLine = $before.Line
    Adapter = '未查询'
    EC = '未查询'
    Assessment = '未查询 EC'
}
if ($ReadFirmware) {
    Assert-ModeFirmware
    if ($before.Fan -isnot [int] -or $before.Fan -ne 0 -or $before.Line -notin 'Online','Offline') {
        throw 'Fan override active or power source unknown.'
    }
    $controllers = Get-ControllerState
    if ($controllers -ne 'Absent') { Assert-IdleDaemonVersion }
    $snapshot = Get-MailboxSnapshot
    # Span one complete 5-second fan sampling interval. No background monitor.
    Start-Sleep -Milliseconds 5500
    $adapter = Read-ModeField -ExpectedMailbox $snapshot -Adapter
    Start-Sleep -Milliseconds 200
    $mode = Read-ModeField -ExpectedMailbox $adapter.Reply
    Assert-QuietContext
    if ((Get-MailboxSnapshot) -ne $mode.Reply) { throw 'Mailbox changed after query.' }
    $supply = if ($before.Line -eq 'Offline') { 'Battery' } elseif ($adapter.Value) { 'Type-C' } else { 'AC' }
    $result.Adapter = $supply
    $result.TypeCFlag = $adapter.Value
    $result.APMD = $mode.Value
    $result.EC = Get-ModeLabel $mode.Value
    $result.Assessment = Get-ModeAssessment $plan $before.Preference $mode.Value $supply
    $result.AdapterMs = $adapter.Ms
    $result.ModeMs = $mode.Ms
}
[pscustomobject]$result
