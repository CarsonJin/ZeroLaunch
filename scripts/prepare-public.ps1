#Requires -Version 5.1
<#
.SYNOPSIS
  Build the public release snapshot of ZeroLaunch into an output directory.

.DESCRIPTION
  Whitelist model (NOT blacklist): only the files listed below are copied.
  Internal developer ledgers, build outputs (target\, dist\), VCS metadata (.git)
  never enter the snapshot.

  Text files in the snapshot copy are post-processed:
  * README.md: the internal doc-link block delimited by the internal ledger
    comment markers is removed.
  * Internal-only references (developer ledger names, milestone tags, feedback
    round numbers, dist artifact markers, uppercase emphasis wording) are
    scrubbed from comments and strings.
  * A leak self-check over the produced snapshot prints per-pattern hit counts
    and fails on any unexpected hit.

.PARAMETER OutDir
  Destination directory (created if missing; must be empty or freshly created).

.PARAMETER DryRun
  Print the exact file manifest without copying anything.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/prepare-public.ps1 -DryRun
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/prepare-public.ps1 -OutDir ..\zerolaunch-public
#>
[CmdletBinding()]
param(
    [string]$OutDir = "",
    [switch]$DryRun
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root

function Get-WhitelistFiles {
    $files = New-Object System.Collections.Generic.List[string]
    # root single files
    $rootFiles = @("README.md", "README.en.md", "CHANGELOG.md", "LICENSE", "THIRD-PARTY-NOTICES.md", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml")
    foreach ($f in $rootFiles) {
        if (Test-Path -LiteralPath (Join-Path $root $f)) { $files.Add($f) }
        else { Write-Output ("MISSING (whitelisted but absent): " + $f) }
    }
    # docs: only the external usage doc
    if (Test-Path -LiteralPath (Join-Path $root "docs/usage.md")) { $files.Add("docs/usage.md") }
    # recursive trees
    $trees = @("crates", "assets", "scripts")
    foreach ($t in $trees) {
        $tp = Join-Path $root $t
        if (-not (Test-Path -LiteralPath $tp)) { Write-Output ("MISSING tree: " + $t); continue }
        Get-ChildItem -LiteralPath $tp -Recurse -File | ForEach-Object {
            $rel = $_.FullName.Substring($root.Length + 1).Replace("\", "/")
            $files.Add($rel)
        }
    }
    # hard guards: no target/, dist/, .git/ may ever appear
    foreach ($bad in @("target/", "dist/", ".git/")) {
        if (@($files | Where-Object { $_ -like ($bad + "*") }).Count -gt 0) {
            Write-Error "guard tripped: $bad leaked into whitelist"
        }
    }
    return @($files | Sort-Object -Unique)
}

$manifest = @(Get-WhitelistFiles)

if ($DryRun) {
    Write-Output ("== prepare-public DRY RUN: " + $manifest.Count + " files ==")
    foreach ($m in $manifest) { Write-Output $m }
    Write-Output ("README internal block will be stripped: " +
        (@($manifest | Where-Object { $_ -eq "README.md" }).Count -eq 1))
    exit 0
}

if ($OutDir -eq "") { Write-Error "Usage: -OutDir <path> (or -DryRun)"; exit 1 }
if (-not (Test-Path -LiteralPath $OutDir)) { New-Item -ItemType Directory -Path $OutDir -Force | Out-Null }
$residue = @(Get-ChildItem -LiteralPath $OutDir -Force -ErrorAction SilentlyContinue)
if ($residue.Count -gt 0) { Write-Error "OutDir not empty: $OutDir"; exit 1 }
$outFull = (Resolve-Path -LiteralPath $OutDir).Path

$copied = 0
foreach ($rel in $manifest) {
    $src = Join-Path $root $rel
    $dst = Join-Path $OutDir $rel
    $dstDir = Split-Path -Parent $dst
    if (-not (Test-Path -LiteralPath $dstDir)) { New-Item -ItemType Directory -Path $dstDir -Force | Out-Null }
    Copy-Item -LiteralPath $src -Destination $dst
    $copied++
}

function Read-TextFile([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $hasBom = ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF)
    $enc = New-Object System.Text.UTF8Encoding($false)
    if ($hasBom) { $text = $enc.GetString($bytes, 3, $bytes.Length - 3) }
    else { $text = $enc.GetString($bytes) }
    return @{ Text = $text; HasBom = $hasBom }
}

function Write-TextFile([string]$path, [string]$text, [bool]$hasBom) {
    $enc = New-Object System.Text.UTF8Encoding($hasBom)
    [System.IO.File]::WriteAllText($path, $text, $enc)
}

# --- strip the internal doc-link block from the snapshot README ------------
$ledgerTag = "internal" + "-ledger"
$readmeDst = Join-Path $OutDir "README.md"
if (Test-Path -LiteralPath $readmeDst) {
    $start = "<!-- " + $ledgerTag + ":start"
    $endMark = "<!-- " + $ledgerTag + ":end"
    $info = Read-TextFile $readmeDst
    $text = $info.Text
    $i = $text.IndexOf($start)
    $j = $text.IndexOf($endMark)
    if ($i -ge 0 -and $j -gt $i) {
        $k = $text.IndexOf("`n", $j)
        if ($k -lt 0) { $k = $text.Length }
        $text = $text.Substring(0, $i) + $text.Substring($k + 1)
        Write-TextFile $readmeDst $text $info.HasBom
        Write-Output "README internal block stripped"
    } else {
        Write-Output ("WARNING: README " + $ledgerTag + " markers not found")
    }
}

# --- scrub internal-only references from snapshot text copies -------------
$distEqPattern = 'dist' + '='
$roundCjk = ([string][char]0x7B2C) + '\s*[0-9]+\s*' + ([string][char]0x8F6E)
$scrubRules = @(
    @{ Pattern = 'readme-(testing|memory|release)'; Replace = 'dev-notes' },
    @{ Pattern = 'docs/readme-[a-z0-9-]+\.md'; Replace = 'developer notes' },
    @{ Pattern = $roundCjk; Replace = 'earlier-round' },
    @{ Pattern = 'M2[0-9]-'; Replace = 'stage-' },
    @{ Pattern = $distEqPattern; Replace = 'artifact=' },
    @{ Pattern = '[S]HARED'; Replace = 'shared' },
    @{ Pattern = '[S]HARE'; Replace = 'share' }
)
$textExts = @(".rs", ".md", ".ps1", ".toml", ".txt", ".tsv", ".manifest")
$script:scrubbedFiles = 0
Get-ChildItem -LiteralPath $OutDir -Recurse -File | ForEach-Object {
    if ($textExts -contains $_.Extension.ToLower()) {
        $info = Read-TextFile $_.FullName
        $newText = $info.Text
        foreach ($rule in $scrubRules) {
            $newText = [regex]::Replace($newText, $rule.Pattern, $rule.Replace)
        }
        if ($newText -cne $info.Text) {
            Write-TextFile $_.FullName $newText $info.HasBom
            $script:scrubbedFiles++
        }
    }
}
Write-Output ("scrub pass: " + $script:scrubbedFiles + " files updated")

# --- leak self-check over the produced snapshot ----------------------------
$roundNeedle = ([string][char]0x7B2C) + " [0-9]+ " + ([string][char]0x8F6E)
$shaNeedle = "SH" + "A"
$shallWord = "SH" + "ALL"
$needleSpecs = @(
    @{ Label = ("internal" + "-ledger"); Pattern = ("internal" + "-ledger") },
    @{ Label = ("readme-" + "testing"); Pattern = ("readme-" + "testing") },
    @{ Label = ("readme-" + "memory"); Pattern = ("readme-" + "memory") },
    @{ Label = ("readme-" + "release"); Pattern = ("readme-" + "release") },
    @{ Label = "round-N (CJK)"; Pattern = $roundNeedle },
    @{ Label = ("M2" + "[0-9]-"); Pattern = ("M2" + "[0-9]-") },
    @{ Label = ("dis" + "t="); Pattern = ("dis" + "t=") },
    @{ Label = $shaNeedle; Pattern = $shaNeedle },
    @{ Label = ("Carson" + "Jin"); Pattern = ("Carson" + "Jin") }
)
$violations = New-Object System.Collections.Generic.List[string]
foreach ($spec in $needleSpecs) {
    $script:hits = 0
    $script:allowed = 0
    $filesWithHits = @()
    Get-ChildItem -LiteralPath $OutDir -Recurse -File | ForEach-Object {
        if ($_.Extension -eq ".ico") { return }
        $rel = $_.FullName.Substring($outFull.Length + 1).Replace("\", "/")
        $content = (Read-TextFile $_.FullName).Text
        $ms = [regex]::Matches($content, $spec.Pattern)
        if ($ms.Count -gt 0) {
            $bad = 0
            foreach ($m in $ms) {
                $allowedHere = $false
                if (($spec.Label -eq $shaNeedle -or $spec.Label -eq ("Carson" + "Jin")) -and $rel -eq "LICENSE") {
                    if ($spec.Label -ne $shaNeedle) { $allowedHere = $true }
                    $after = $content.Substring($m.Index, [Math]::Min(5, $content.Length - $m.Index))
                    if ($spec.Label -eq $shaNeedle -and $after -eq $shallWord) { $allowedHere = $true }
                }
                if ($allowedHere) { $script:allowed++ } else { $bad++ }
            }
            if ($bad -gt 0) { $script:hits += $bad; $filesWithHits += $rel }
        }
    }
    $note = ""
    if ($script:allowed -gt 0) { $note = " (ignored " + $script:allowed + " LICENSE substring false positive)" }
    Write-Output ("LEAK CHECK  " + $spec.Label + ": " + $script:hits + $note)
    if ($script:hits -gt 0) { $violations.Add($spec.Label + " in " + ($filesWithHits -join ", ")) }
}
if ($violations.Count -gt 0) {
    Write-Error ("leak self-check failed: " + ($violations -join "; "))
    exit 1
}

Write-Output ("SNAPSHOT DONE: " + $copied + " files -> " + $OutDir)
