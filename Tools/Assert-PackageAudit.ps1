[CmdletBinding()]
param(
    [string]$ManifestPath = (Join-Path (Split-Path $PSScriptRoot -Parent) 'rust/Cargo.toml'),
    [string]$LockPath = (Join-Path (Split-Path $PSScriptRoot -Parent) 'rust/Cargo.lock'),
    [string]$OutputPath = 'artifacts/package-audit.json',
    [switch]$SkipOsvAudit
)

$ErrorActionPreference = 'Stop'

if (-not $SkipOsvAudit) {
    & (Join-Path $PSScriptRoot 'Assert-SentencePieceAudit.ps1')
}

if (-not (Test-Path -LiteralPath $ManifestPath -PathType Leaf)) {
    throw "Rust manifest not found: $ManifestPath"
}
if (-not (Test-Path -LiteralPath $LockPath -PathType Leaf)) {
    throw "Rust lockfile not found: $LockPath"
}

if ($PSVersionTable.PSVersion.Major -ge 7) {
    $PSNativeCommandUseErrorActionPreference = $false
}

$prevErr = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
try {
    $auditOutput = & cargo audit --file $LockPath --json
    $auditExit = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $prevErr
}

$auditText = ($auditOutput -join [Environment]::NewLine).Trim()
if ([string]::IsNullOrWhiteSpace($auditText)) {
    throw "cargo audit returned empty output (exit code $auditExit)."
}

$audit = $auditText | ConvertFrom-Json
if ($null -eq $audit.vulnerabilities) {
    throw 'Invalid or incomplete cargo audit JSON report.'
}

$prevErr = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
try {
    $denyOutput = & cargo deny --manifest-path $ManifestPath check 2>&1
    $denyExit = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $prevErr
}

$report = [ordered]@{
    schemaVersion = 1
    generatedUtc = [DateTime]::UtcNow.ToString('O')
    lockfile = [IO.Path]::GetFileName($LockPath)
    cargoAuditExitCode = $auditExit
    cargoDenyExitCode = $denyExit
    vulnerabilitiesFound = [bool]$audit.vulnerabilities.found
    vulnerabilityCount = [int]$audit.vulnerabilities.count
    audit = $audit
}

$auditDirectory = Split-Path $OutputPath -Parent
if ($auditDirectory) {
    New-Item -ItemType Directory -Path $auditDirectory -Force | Out-Null
}
$report | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $OutputPath -Encoding utf8

$findings = @()
if ($audit.vulnerabilities.list) {
    $findings = @($audit.vulnerabilities.list | ForEach-Object {
        $adv = $_.advisory
        $pkg = $_.package
        '{0} {1}: {2} ({3})' -f $pkg.name, $pkg.version, $adv.id, $adv.url
    })
}

if ($audit.vulnerabilities.found -or $findings.Count -gt 0 -or $auditExit -ne 0) {
    $detail = if ($findings.Count -gt 0) {
        $findings -join [Environment]::NewLine
    } else {
        "cargo audit exited with code $auditExit."
    }
    throw ('Vulnerable Rust crates detected:' + [Environment]::NewLine + $detail)
}

if ($denyExit -ne 0) {
    $denyDetail = ($denyOutput | ForEach-Object { "$_" }) -join [Environment]::NewLine
    throw ('cargo deny check failed:' + [Environment]::NewLine + $denyDetail)
}

Write-Host 'No known vulnerabilities or policy violations reported by cargo audit, cargo deny, and OSV checks.'
