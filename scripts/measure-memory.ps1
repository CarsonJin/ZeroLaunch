#Requires -Version 5.1
<#
.SYNOPSIS
  ZeroLaunch memory measurement helper (see docs/dev-notes.md).

.DESCRIPTION
  Measures Get-Process WorkingSet64 / PrivateMemorySize64 / PeakWorkingSet64
  for zerolaunch.exe and prints the median of N readings.

  Metric definitions (docs/开发计划.md 7.1):
    WorkingSet64        = process physical working set (acceptance metric)
    PrivateMemorySize64 = private bytes
    PeakWorkingSet64    = peak working set since process start
  Note: Task Manager's "Memory" column shows private working set, which is a
  different metric and must not be mixed with WorkingSet64.

.EXAMPLE
  # S1 (idle, hidden, 60s): start exe, wait 60s, take 3 readings 2s apart, stop it
  .\scripts\measure-memory.ps1 -ExePath .\dist\zerolaunch.exe -StartupWaitSeconds 2 -IdleWaitSeconds 60 -Repeat 3 -StopAtEnd

.EXAMPLE
  # S2/S3: measure an already running instance
  .\scripts\measure-memory.ps1 -ProcessName zerolaunch -Repeat 3
#>
[CmdletBinding()]
param(
    [string]$ProcessName = "zerolaunch",
    [string]$ExePath = "",
    [int]$StartupWaitSeconds = 2,
    [int]$IdleWaitSeconds = 0,
    [int]$Repeat = 3,
    [int]$IntervalSeconds = 2,
    [switch]$StopAtEnd
)

$ErrorActionPreference = "Stop"

function Get-Median([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    $n = $sorted.Count
    if ($n -eq 0) { return 0 }
    if ($n % 2 -eq 1) { return $sorted[[int][math]::Floor($n / 2)] }
    return ($sorted[$n / 2 - 1] + $sorted[$n / 2]) / 2
}

$proc = $null
if ($ExePath -ne "") {
    if (-not (Test-Path -LiteralPath $ExePath)) {
        Write-Error "Exe not found: $ExePath"
        exit 1
    }
    $resolved = (Resolve-Path -LiteralPath $ExePath).Path
    Write-Output "Starting: $resolved"
    $started = Start-Process -FilePath $resolved -PassThru
    if ($StartupWaitSeconds -gt 0) { Start-Sleep -Seconds $StartupWaitSeconds }
    $proc = Get-Process -Id $started.Id -ErrorAction SilentlyContinue
} else {
    $list = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
    if ($list.Count -eq 0) {
        Write-Error "Process '$ProcessName' is not running."
        exit 1
    }
    if ($list.Count -gt 1) {
        Write-Output "WARNING: $($list.Count) processes named '$ProcessName'; using the newest one."
    }
    $proc = $list | Sort-Object StartTime | Select-Object -Last 1
}
if ($null -eq $proc) {
    Write-Error "Process '$ProcessName' disappeared."
    exit 1
}

$os = Get-CimInstance Win32_OperatingSystem
$exePath = $proc.Path
$file = Get-Item -LiteralPath $exePath
$sha = (Get-FileHash -LiteralPath $exePath).Hash.ToLower()
$evList = @(Get-Process -Name "Everything" -ErrorAction SilentlyContinue)
$evText = "not running"
if ($evList.Count -gt 0) {
    $evVer = "unknown"
    try { $evVer = $evList[0].FileVersion } catch { }
    $evText = "running (version $evVer)"
}

Write-Output "============================================================"
Write-Output "ZeroLaunch memory measurement"
Write-Output ("Timestamp        : " + (Get-Date).ToString("yyyy-MM-dd HH:mm:ss"))
Write-Output ("OS               : " + $os.Caption + " | Version " + $os.Version + " | Build " + $os.BuildNumber)
Write-Output ("Process          : " + $proc.ProcessName + " (PID " + $proc.Id + ")")
Write-Output ("Exe              : " + $exePath)
Write-Output ("Exe size (bytes) : " + $file.Length)
Write-Output ("Exe hash         : " + $sha)
Write-Output ("Everything       : " + $evText)
Write-Output ("Parameters       : IdleWaitSeconds=" + $IdleWaitSeconds + " Repeat=" + $Repeat + " IntervalSeconds=" + $IntervalSeconds)
Write-Output "============================================================"

if ($IdleWaitSeconds -gt 0) {
    Write-Output ("Waiting " + $IdleWaitSeconds + "s (idle) before sampling ...")
    Start-Sleep -Seconds $IdleWaitSeconds
}

$rows = @()
for ($i = 1; $i -le $Repeat; $i++) {
    $proc.Refresh()
    $rows += [pscustomobject]@{
        Time             = (Get-Date).ToString("HH:mm:ss")
        WorkingSet64MB   = [math]::Round($proc.WorkingSet64 / 1MB, 2)
        PrivateBytesMB   = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
        PeakWorkingSetMB = [math]::Round($proc.PeakWorkingSet64 / 1MB, 2)
        Handles          = $proc.HandleCount
        Threads          = $proc.Threads.Count
    }
    if ($i -lt $Repeat) { Start-Sleep -Seconds $IntervalSeconds }
}

$rows | Format-Table -AutoSize | Out-String -Width 200 | Write-Output

$wsValues = [double[]]@($rows | ForEach-Object { $_.WorkingSet64MB })
$privValues = [double[]]@($rows | ForEach-Object { $_.PrivateBytesMB })
$peakValues = [double[]]@($rows | ForEach-Object { $_.PeakWorkingSetMB })
$wsMedian = [math]::Round((Get-Median $wsValues), 2)
$privMedian = [math]::Round((Get-Median $privValues), 2)
$peakMedian = [math]::Round((Get-Median $peakValues), 2)

$children = @(Get-CimInstance Win32_Process -Filter ("ParentProcessId = " + $proc.Id) -ErrorAction SilentlyContinue)
Write-Output ("Child processes  : " + $children.Count)
Write-Output ("MEDIAN WorkingSet64=" + $wsMedian + " MB | PrivateBytes=" + $privMedian + " MB | PeakWorkingSet64=" + $peakMedian + " MB | Samples=" + $Repeat)

if ($StopAtEnd) {
    Write-Output ("Stopping PID " + $proc.Id + " ...")
    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
}
