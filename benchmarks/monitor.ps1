#requires -Version 7.2
# Compare the same page and the same hidden window, with the tray icon installed.
param(
    [Parameter(Mandatory)][string] $Exe,
    [Parameter(Mandatory)][string] $OutFile,
    [ValidateSet('demo','live','watch')][string] $Mode = 'demo',
    [switch] $Overview,
    [switch] $Gpu,
    [switch] $HiddenOnly,
    [switch] $OffscreenOnly,
    [ValidateRange(1,10)][int] $Rounds = 3,
    [ValidateRange(5,600)][int] $Seconds = 60
)
$ErrorActionPreference = 'Stop'
if ($HiddenOnly -and $OffscreenOnly) { throw 'Choose only one window state' }
if (Test-Path -LiteralPath $OutFile) { throw "Choose a new result path" }
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class MonitorWindow {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr GetPropW(IntPtr h, string key);
    delegate bool Visitor(IntPtr h, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Visitor visit, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    public static IntPtr Find(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, _) => {
            GetWindowThreadProcessId(h, out uint owner);
            if (owner != pid || GetPropW(h, "Eightu.Symply.Desktop.v1") == IntPtr.Zero) return true;
            found = h;
            return false;
        }, IntPtr.Zero);
        return found;
    }
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int height, uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int command);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, int m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
}
"@
$options = @('--dark', '--exit-on-close', "--$Mode")
if (!$Overview) { $options += '--stability' }
$options += if ($Gpu) { '--gpu' } else { '--no-gpu' }
$binary = Get-Item -LiteralPath $Exe
$p = Start-Process -FilePath $binary.FullName -ArgumentList $options -WindowStyle Normal -PassThru
function Get-SymplyProbe {
    Get-Process -Name $p.ProcessName -ErrorAction SilentlyContinue |
        Where-Object { $_.Parent.Id -eq $p.Id -and $_.Path -eq $binary.FullName }
}
$window = [IntPtr]::Zero
try {
    $timeout = [Diagnostics.Stopwatch]::StartNew()
    while (($window = [MonitorWindow]::Find($p.Id)) -eq [IntPtr]::Zero) {
        if ($p.HasExited -or $timeout.Elapsed.TotalSeconds -gt 30) { throw "Desktop not found for PID $($p.Id), exited=$($p.HasExited), exit=$($p.ExitCode). Check for another instance." }
        Start-Sleep -Milliseconds 100
        $p.Refresh()
    }
    # Place the visible run behind the user's windows without activating it.
    if ($OffscreenOnly) {
        # Right of the virtual desktop (SM_XVIRTUALSCREEN + SM_CXVIRTUALSCREEN).
        $right = [MonitorWindow]::GetSystemMetrics(76) + [MonitorWindow]::GetSystemMetrics(78)
        if (![MonitorWindow]::SetWindowPos($window,1,($right+64),0,0,0,17)) { throw 'Cannot move window' }
    } else {
        [void][MonitorWindow]::SetWindowPos($window,1,0,0,0,0,19)
    }
    if ($Overview -and $HiddenOnly) { Start-Sleep -Seconds 3 }
    $states = if ($HiddenOnly) { $false } elseif ($OffscreenOnly) { $true } else { $true,$false }
    foreach ($round in 1..$Rounds) {
        foreach ($visible in $states) {
            if ((!$HiddenOnly -and !$OffscreenOnly -and $round -gt 1) -or !$visible) {
                # Same WM_SHOWWINDOW path as the tray without changing the user's close preference.
                [void][MonitorWindow]::ShowWindowAsync($window, $(if ($visible) { 8 } else { 0 }))
            }
            if ($visible) { [void][MonitorWindow]::SetWindowPos($window,1,0,0,0,0,19) }
            Start-Sleep -Seconds 5
            $p.Refresh()
            $dpi = [MonitorWindow]::GetDpiForWindow($window)
            $probes = @(Get-SymplyProbe)
            $expected = [int]($Gpu -and $Overview -and $visible -and $Mode -ne 'demo')
            if ($probes.Count -ne $expected) { throw "Expected $expected GPU helpers, found $($probes.Count)" }
            $probe = $probes | Select-Object -First 1
            $startCpu = $p.TotalProcessorTime.TotalMilliseconds
            if ($probe) { $startCpu += $probe.TotalProcessorTime.TotalMilliseconds }
            $timer = [Diagnostics.Stopwatch]::StartNew()
            $samples = foreach ($i in 1..$Seconds) {
                Start-Sleep -Seconds 1
                $p.Refresh()
                if ($p.HasExited -or [MonitorWindow]::IsIconic($window) -or [MonitorWindow]::IsWindowVisible($window) -ne $visible) {
                    throw "Round $round at $i s expected visible=$visible, exited=$($p.HasExited), exitCode=$($p.ExitCode), handle=$window, current=$($p.MainWindowHandle), visible=$([MonitorWindow]::IsWindowVisible($window)), minimized=$([MonitorWindow]::IsIconic($window))"
                }
                $bytes = $p.PrivateMemorySize64
                if ($probe) {
                    $probe.Refresh()
                    if ($probe.HasExited) { throw 'GPU helper exited during measurement' }
                    $bytes += $probe.PrivateMemorySize64
                }
                $bytes / 1MB
            }
            $elapsed = $timer.Elapsed.TotalMilliseconds
            $cpu = $p.TotalProcessorTime.TotalMilliseconds - $startCpu
            if ($probe) { $cpu += $probe.TotalProcessorTime.TotalMilliseconds }
            if (@(Get-SymplyProbe).Count -ne $expected) { throw 'GPU helper count changed' }
            $row = [pscustomobject]@{
                Mode=$Mode; Round=$round; Visible=$visible; Offscreen=[bool]$OffscreenOnly; DPI=$dpi; Seconds=[math]::Round($elapsed/1000,2)
                PrivateMiB=[math]::Round(($samples | Measure-Object -Average).Average,3)
                CpuMs=$cpu; MachinePercent=[math]::Round(100*$cpu/$elapsed/[Environment]::ProcessorCount,5)
                Overview=[bool]$Overview; Gpu=[bool]$Gpu; ProbeCount=$probes.Count
                NvmlLoaded=($probe -and ($probe.Modules.ModuleName -contains 'nvml.dll'))
                Handles=($p.HandleCount + [int]$probe.HandleCount); ExeBytes=$binary.Length
            }
            $row | Export-Csv -LiteralPath $OutFile -Append -NoTypeInformation
            $row | ConvertTo-Json -Compress
        }
    }
} finally {
    if (!$p.HasExited -and $window -ne [IntPtr]::Zero) {
        [void][MonitorWindow]::PostMessageW($window,16,0,0)
    }
    if (!$p.WaitForExit(5000)) { $p.Kill() }
    $p.Dispose()
}
