#Requires -Version 5.1
<#
.SYNOPSIS
  ZeroLaunch release build + single-file exe checks.

.DESCRIPTION
  1. cargo build --release --locked
  2. Copy zerolaunch.exe into dist\ (dist must contain exactly one file)
  3. dumpbin /dependents: fail if any non-system / bundled dependency is found
     (vcruntime*, msvcp*, msvcr*, ucrtbase, WebView2, Everything)
  4. Print size and file hash of the release exe

  dumpbin.exe is located via PATH or via vswhere (VS Build Tools).
  Run from any directory:  .\scripts\build-release.ps1
#>
[CmdletBinding()]
param(
    [switch]$SkipDumpbin
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root

Write-Output "== cargo build --release --locked =="
cargo build --release --locked
if ($LASTEXITCODE -ne 0) {
    Write-Error "cargo build failed (exit $LASTEXITCODE)"
    exit 1
}

$exe = Join-Path $root "target\release\zerolaunch.exe"
if (-not (Test-Path -LiteralPath $exe)) {
    Write-Error "missing build output: $exe"
    exit 1
}

$dist = Join-Path $root "dist"
if (Test-Path -LiteralPath $dist) {
    Get-ChildItem -LiteralPath $dist -Force | Remove-Item -Recurse -Force
} else {
    New-Item -ItemType Directory -Path $dist | Out-Null
}
$distExe = Join-Path $dist "zerolaunch.exe"
Copy-Item -LiteralPath $exe -Destination $distExe

$files = @(Get-ChildItem -LiteralPath $dist -Force)
Write-Output ("== dist contents (" + $files.Count + " file) ==")
$files | ForEach-Object { Write-Output ("  " + $_.Name + "  " + $_.Length + " bytes") }
if ($files.Count -ne 1 -or $files[0].Name -ne "zerolaunch.exe") {
    Write-Error "dist must contain exactly one file: zerolaunch.exe"
    exit 1
}

$sha = (Get-FileHash -LiteralPath $distExe).Hash.ToLower()
Write-Output ("HASH  : " + $sha)
Write-Output ("SIZE  : " + $files[0].Length + " bytes")

function Find-Dumpbin {
    $cmd = Get-Command dumpbin.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path -LiteralPath $vswhere) {
        $vsPath = & $vswhere -latest -products * -property installationPath
        if ($vsPath) {
            $msvcRoot = Join-Path $vsPath "VC\Tools\MSVC"
            if (Test-Path -LiteralPath $msvcRoot) {
                $cands = @(Get-ChildItem -LiteralPath $msvcRoot -Directory |
                    Sort-Object Name -Descending |
                    ForEach-Object { Join-Path $_.FullName "bin\Hostx64\x64\dumpbin.exe" } |
                    Where-Object { Test-Path -LiteralPath $_ })
                if ($cands.Count -gt 0) { return $cands[0] }
            }
        }
    }
    return $null
}

if ($SkipDumpbin) {
    Write-Output "== dumpbin skipped (-SkipDumpbin) =="
} else {
    $dumpbin = Find-Dumpbin
    if (-not $dumpbin) {
        Write-Error "dumpbin.exe not found (install VS Build Tools or add dumpbin to PATH)"
        exit 1
    }
    Write-Output ("== dumpbin -dependents (" + $dumpbin + ") ==")
    $lines = @(& $dumpbin -nologo -dependents $distExe 2>&1 | ForEach-Object { $_.ToString() })
    if ($LASTEXITCODE -ne 0) {
        Write-Error "dumpbin failed (exit $LASTEXITCODE)"
        exit 1
    }
    $lines | ForEach-Object { Write-Output $_ }

    $dlls = @()
    $inList = $false
    foreach ($line in $lines) {
        $t = $line.Trim()
        if ($t -like "Image has the following dependencies:*") { $inList = $true; continue }
        if ($inList) {
            if ($t -like "Summary*") { $inList = $false; continue }
            if ($t -ne "" -and $t -match "\.dll$") { $dlls += $t }
        }
    }
    if ($dlls.Count -eq 0) {
        Write-Error "could not parse dumpbin dependencies"
        exit 1
    }
    Write-Output ("Dependencies (" + $dlls.Count + "): " + ($dlls -join ", "))
    $forbidden = @()
    foreach ($d in $dlls) {
        if ($d -match "(?i)(vcruntime|msvcp|msvcr|ucrtbase|webview2|everything|python)") { $forbidden += $d }
    }
    if ($forbidden.Count -gt 0) {
        Write-Error ("FORBIDDEN dependency found: " + ($forbidden -join ", "))
        exit 1
    }
    Write-Output "DEPENDENCY CHECK: PASS (only system DLLs; no vcruntime / WebView2 / Everything)"
}

Write-Output "RELEASE CHECK: PASS"
