#Requires -Version 5.1
<#
.SYNOPSIS
  Validates README git-hash/date headers and topic-doc links.

.DESCRIPTION
  Convention (docs/dev-notes.md, amended at M0):
  * README.md and README.en.md line 1 carry:  git `<short-hash>` - <YYYY-MM-DD> - v<version>
  * `<short-hash>` must be the short hash of the latest commit that changed
    any tracked file other than the README pair itself (README.md, README.en.md).
    A commit cannot contain its own hash, so the README sync is committed
    separately ("docs: sync README git hash") and references the content commit
    right before it.
  * <YYYY-MM-DD> must equal that commit's committer date (git log %cs).
  * Every docs/readme-*.md file linked from README.md must exist, and all
    mandatory topic docs must be linked from README.md.
  * docs/初始需求.md, docs/开发计划.md, docs/待确认.md must exist.
  * docs/*.md, README.md, README.en.md must be free of 0x08 bytes; 0x0D may
    only appear as part of a CRLF line break (guards against heredoc escape
    accidents).
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root

$script:passCount = 0
$script:failures = New-Object System.Collections.Generic.List[string]
function Ok([string]$msg) { $script:passCount++; Write-Output ("PASS  " + $msg) }
function Fail([string]$msg) { $script:failures.Add($msg); Write-Output ("FAIL  " + $msg) }

$readmePath = Join-Path $root "README.md"
if (-not (Test-Path -LiteralPath $readmePath)) {
    Write-Output "FAIL  README.md not found"
    exit 1
}

$expected = (& git --no-pager log -1 --format=%h -- . ":(exclude)README.md" ":(exclude)README.en.md").Trim()
if ($LASTEXITCODE -ne 0 -or $expected -eq "") {
    Fail "could not determine latest non-README commit"
}

# --- 1. git hash + date in first line (README.md and README.en.md) --------
foreach ($rp in @("README.md", "README.en.md")) {
    $p = Join-Path $root $rp
    if (-not (Test-Path -LiteralPath $p)) {
        Fail ($rp + " not found")
        continue
    }
    $lines = @(Get-Content -LiteralPath $p -Encoding UTF8)
    $first = ""
    if ($lines.Count -gt 0) { $first = $lines[0] }
    Write-Output ($rp + " line 1: " + $first)

    $hashMatch = [regex]::Match($first, '`([0-9a-f]{7,40})`')
    $dateMatch = [regex]::Match($first, '(\d{4}-\d{2}-\d{2})')

    if (-not $hashMatch.Success) {
        Fail ($rp + " line 1 has no backtick-quoted git short hash")
    } elseif (-not $dateMatch.Success) {
        Fail ($rp + " line 1 has no YYYY-MM-DD date")
    } else {
        $hash = $hashMatch.Groups[1].Value
        $date = $dateMatch.Groups[1].Value

        git cat-file -e ($hash + "^{commit}") 2>$null
        if ($LASTEXITCODE -ne 0) {
            Fail ($rp + " hash '$hash' is not a commit in this repository")
        } else {
            Ok ($rp + " hash '$hash' is a valid commit")
            if ($expected -ne "") {
                if (-not ($hash.StartsWith($expected) -or $expected.StartsWith($hash))) {
                    Fail ($rp + " hash '$hash' != latest non-README commit '$expected' (run README sync commit)")
                } else {
                    Ok ($rp + " hash matches latest non-README commit '$expected'")
                }
            }
            $commitDate = (& git --no-pager log -1 --format=%cs ($hash + "^{commit}")).Trim()
            if ($commitDate -ne $date) {
                Fail ($rp + " date '$date' != commit date '$commitDate' of $hash")
            } else {
                Ok ($rp + " date '$date' matches commit date")
            }
        }
    }
}

# --- 2. Markdown doc links in README --------------------------------------
$readmeContent = (@(Get-Content -LiteralPath $readmePath -Encoding UTF8)) -join "`n"
$allDocMatches = [regex]::Matches($readmeContent, 'docs/[^\s\)\]\>`"'']+\.md')
$allDocs = @($allDocMatches | ForEach-Object { $_.Value.TrimEnd('.') } | Sort-Object -Unique)
if ($allDocs.Count -eq 0) {
    Fail "README has no docs/*.md links"
} else {
    foreach ($rel in $allDocs) {
        if (Test-Path -LiteralPath (Join-Path $root $rel)) {
            Ok "link exists: $rel"
        } else {
            Fail "README links missing file: $rel"
        }
    }
}

$enPath = Join-Path $root "README.en.md"
if (Test-Path -LiteralPath $enPath) {
    $enContent = (@(Get-Content -LiteralPath $enPath -Encoding UTF8)) -join "`n"
    $enDocMatches = [regex]::Matches($enContent, 'docs/[^\s\)\]\>`"'']+\.md')
    $enDocs = @($enDocMatches | ForEach-Object { $_.Value.TrimEnd('.') } | Sort-Object -Unique)
    foreach ($rel in $enDocs) {
        if (Test-Path -LiteralPath (Join-Path $root $rel)) {
            Ok "link exists (README.en.md): $rel"
        } else {
            Fail "README.en.md links missing file: $rel"
        }
    }
}

# --- 3. Mandatory topic docs ----------------------------------------------
$mandatoryReadmeDocs = @(
    "developer notes",
    "developer notes",
    "developer notes",
    "developer notes",
    "developer notes",
    "developer notes",
    "docs/dev-notes.md",
    "docs/dev-notes.md",
    "docs/dev-notes.md"
)
foreach ($m in $mandatoryReadmeDocs) {
    if (-not (Test-Path -LiteralPath (Join-Path $root $m))) {
        Fail "missing topic doc: $m"
    } elseif ($allDocs -notcontains $m) {
        Fail "topic doc not linked from README: $m"
    } else {
        Ok "topic doc present and linked: $m"
    }
}

$coreDocs = @("docs/初始需求.md", "docs/开发计划.md", "docs/待确认.md")
foreach ($m in $coreDocs) {
    if (Test-Path -LiteralPath (Join-Path $root $m)) {
        Ok "core doc exists: $m"
    } else {
        Fail "missing core doc: $m"
    }
}

# --- 4. Control-byte scan (M5 hotbatch: two heredoc-escape incidents) ------
# docs/*.md + README.md + README.en.md must contain no 0x08 (backspace)
# anywhere, and every 0x0D must be the leading half of a CRLF line break.
$badBytes = @()
$scanFiles = @(Get-ChildItem -LiteralPath (Join-Path $root "docs") -Filter *.md -File)
$scanFiles += Get-Item -LiteralPath $readmePath
if (Test-Path -LiteralPath $enPath) { $scanFiles += Get-Item -LiteralPath $enPath }
foreach ($f in $scanFiles) {
    $bytes = [System.IO.File]::ReadAllBytes($f.FullName)
    for ($i = 0; $i -lt $bytes.Length; $i++) {
        if ($bytes[$i] -eq 8) { $badBytes += ($f.Name + " offset " + $i + " has 0x08") }
        elseif ($bytes[$i] -eq 13 -and ($i + 1 -ge $bytes.Length -or $bytes[$i + 1] -ne 10)) {
            $badBytes += ($f.Name + " offset " + $i + " has bare 0x0D")
        }
    }
}
if ($badBytes.Count -gt 0) {
    Fail ("control-byte scan: " + ($badBytes -join "; "))
} else {
    Ok ("control-byte scan clean: " + $scanFiles.Count + " files, no 0x08, 0x0D only as CRLF")
}

# --- 5. Summary ------------------------------------------------------------
Write-Output ("SUMMARY: " + $script:passCount + " passed, " + $script:failures.Count + " failed")
if ($script:failures.Count -gt 0) {
    exit 1
}
Write-Output "DOC CHECK: PASS"
