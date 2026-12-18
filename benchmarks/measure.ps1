#requires -Version 7.2
<#
.SYNOPSIS
Runs each Symply demo in a real window, one at a time, and records process metrics.
.EXAMPLE
pwsh -File benchmarks/measure.ps1 -Seconds 20 -Rounds 3 -Capture
#>
param(
    [ValidateRange(2, 600)][int] $Seconds = 20,
    [ValidateRange(1, 12)][int] $Rounds = 3,
    [ValidateSet('egui','iced','slint','desktop')][string[]] $Framework = @('egui','iced','slint'),
    [ValidateSet('live','paused')][string[]] $Mode = @('live','paused'),
    [switch] $Capture,
    [string] $OutDir = (Join-Path $PSScriptRoot '../.artifacts/measure')
)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This benchmark requires Windows.' }
$root = Split-Path $PSScriptRoot
$null = New-Item -ItemType Directory -Path $OutDir -Force
$csv = Join-Path $OutDir 'samples.csv'
if (Test-Path $csv) { throw "Use a new output directory. $csv already exists." }

if ($Capture) {
    Add-Type -AssemblyName System.Drawing.Common
    if (-not ('SymplyCapture' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class SymplyCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect {public int Left, Top, Right, Bottom;}
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window, out Rect bounds);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
}
'@
    }
}
function Save-SymplyWindow([IntPtr]$Handle, [string]$Path) {
    # Only the demo's client area. No other desktop windows or title bars.
    $previous = [SymplyCapture]::SetThreadDpiAwarenessContext(-4)
    try {
        $bounds = [SymplyCapture+Rect]::new()
        if (-not [SymplyCapture]::GetClientRect($Handle, [ref]$bounds)) { throw 'No client area.' }
        $image = [Drawing.Bitmap]::new($bounds.Right, $bounds.Bottom, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
        try {
            $graphics = [Drawing.Graphics]::FromImage($image)
            try {
                $dc = $graphics.GetHdc()
                try {
                    if (-not [SymplyCapture]::PrintWindow($Handle, $dc, 3)) { throw 'PrintWindow failed.' }
                } finally { $graphics.ReleaseHdc($dc) }
            } finally { $graphics.Dispose() }
            $image.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
        } finally { $image.Dispose() }
    } finally { $null = [SymplyCapture]::SetThreadDpiAwarenessContext($previous) }
}

function Measure-SymplyProcess([string]$Name, [string]$State, [int]$Round) {
    $binary = if ($Name -eq 'desktop') { 'symply.exe' } else { "symply-$Name.exe" }
    $exe = Get-Item (Join-Path $root "target/release/$binary")
    $options = @{FilePath=$exe.FullName; PassThru=$true; WindowStyle='Normal'}
    $launchArgs = @()
    if ($Name -eq 'desktop') { $launchArgs += '--exit-on-close','--demo' }
    if ($State -eq 'paused') { $launchArgs += '--paused' }
    if ($launchArgs.Count) { $options.ArgumentList = $launchArgs }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process @options
    try {
        do {
            Start-Sleep -Milliseconds 20
            $proc.Refresh()
            if ($proc.HasExited) { throw "$Name exited with $($proc.ExitCode)" }
            if ($clock.Elapsed.TotalSeconds -gt 30) { throw "$Name did not open a window." }
        } until ($proc.MainWindowHandle -ne 0 -and $proc.MainWindowTitle.StartsWith('Symply'))
        $windowMs = $clock.ElapsedMilliseconds
        Start-Sleep -Seconds 3
        $proc.Refresh()
        $cpu = $proc.TotalProcessorTime.TotalMilliseconds
        $clock.Restart()
        $samples = for ($i=0; $i -lt $Seconds; $i++) {
            Start-Sleep -Seconds 1
            $proc.Refresh()
            if ($proc.HasExited) { throw "$Name closed during sampling." }
            [pscustomobject]@{Private=$proc.PrivateMemorySize64; Working=$proc.WorkingSet64}
        }
        $elapsed = $clock.Elapsed.TotalMilliseconds
        $cpuMs = $proc.TotalProcessorTime.TotalMilliseconds - $cpu
        $row = [pscustomobject]@{
            Framework = $Name
            Mode = $State
            Round = $Round
            ExeMiB = [math]::Round($exe.Length / 1MB, 2)
            WindowDetectedMs = $windowMs
            PrivateMiB = [math]::Round(($samples | Measure-Object Private -Average).Average / 1MB, 2)
            WorkingSetMiB = [math]::Round(($samples | Measure-Object Working -Average).Average / 1MB, 2)
            CpuMsPerSec = [math]::Round(1000 * $cpuMs / $elapsed, 3)
            CpuPctMachine = [math]::Round(100 * $cpuMs / $elapsed / [Environment]::ProcessorCount, 4)
            LogicalProcessors = [Environment]::ProcessorCount
            ElapsedMs = [math]::Round($elapsed)
        }
        $row | Export-Csv -LiteralPath $csv -Append -NoTypeInformation
        $row
        if ($Capture -and $Round -eq 1 -and $State -eq 'paused') {
            Save-SymplyWindow $proc.MainWindowHandle (Join-Path $OutDir "$Name.png")
        }
    } finally {
        if (-not $proc.HasExited) {
            $null = $proc.CloseMainWindow()
            if (-not $proc.WaitForExit(5000)) { $proc.Kill() }
        }
        $proc.Dispose()
    }
}
for ($round=1; $round -le $Rounds; $round++) {
    foreach ($state in $Mode) {
        for ($i=0; $i -lt $Framework.Count; $i++) {
            $name = $Framework[($i+$round-1) % $Framework.Count]
            Write-Host "Run $round/$Rounds  $state  $name"
            Measure-SymplyProcess $name $state $round
        }
    }
}
