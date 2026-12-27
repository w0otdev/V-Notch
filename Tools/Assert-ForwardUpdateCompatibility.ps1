[CmdletBinding()]
param(
    [string]$AssetsDirectory,
    [string]$ReleaseVersion,
    [switch]$RunRustTests,
    [switch]$SkipRustTests
)

$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot -Parent
$probe = Join-Path $PSScriptRoot 'Assert-UpdateCompatibility.ps1'

function Get-WorkspaceVersion([string]$RepoRoot) {
    $cargoToml = Get-Content -LiteralPath (Join-Path $RepoRoot 'rust/Cargo.toml') -Raw
    if ($cargoToml -notmatch '(?ms)^\[workspace\.package\][^\[]*?^\s*version\s*=\s*"([^"]+)"') {
        throw 'Could not read [workspace.package] version from rust/Cargo.toml.'
    }
    return $Matches[1].Trim()
}

$baseline = @{}
$null = & git -C $repository rev-parse --verify --quiet 'refs/tags/v2.2.0^{commit}' 2>$null
if ($LASTEXITCODE -eq 0) {
    $baseline.ClientRef = 'v2.2.0'
    Write-Host 'Using the frozen 2.2.0 public key baseline.'
} else {
    $current = Get-WorkspaceVersion $repository
    if ($current -ne '2.2.0') {
        throw 'Fetch the official v2.2.0 tag before verifying future update compatibility.'
    }
    Write-Host 'Preparing 2.2.0 baseline from this checkout; the official tag is not published yet.'
}

# Run Rust updater:: tests once (unless skipped), then execute all PowerShell protocol matrices.
$runRustOnce = $RunRustTests.IsPresent -or (-not $SkipRustTests.IsPresent)

# Discovery, signed manifests, single native V-Notch-Setup.exe with v2.6 fallback,
# and rejection of tampered installers/signatures/downgrades. Synthetic payloads are never executed.
& $probe -InstalledVersion '2.2.0' -ReleaseVersion @('2.2.1', '2.3.0', '3.0.0') @baseline -RunRustTests:$runRustOnce -SkipRustTests:(-not $runRustOnce)

# Verify installed v2.6 clients (2.5.1 and 2.6.0) can auto-update to 2.7
# with either a 2-component (v2.7) or 3-component (v2.7.0) release tag.
& $probe -InstalledVersion '2.5.1' -ReleaseVersion @('2.7', '2.7.0') -SkipRustTests
& $probe -InstalledVersion '2.6.0' -ReleaseVersion @('2.7', '2.7.0') -SkipRustTests

if ($AssetsDirectory) {
    if (-not $ReleaseVersion) { throw '-ReleaseVersion is required with -AssetsDirectory.' }
    $coreRelease = [version]($ReleaseVersion.TrimStart('v', 'V').Split('-')[0].Split('+')[0])
    if ($coreRelease -gt [version]'2.2.0') {
        & $probe -InstalledVersion '2.2.0' -ReleaseVersion $ReleaseVersion -AssetsDirectory $AssetsDirectory @baseline -SkipRustTests
    }
    if ($coreRelease -gt [version]'2.6.0') {
        & $probe -InstalledVersion '2.6.0' -ReleaseVersion $ReleaseVersion -AssetsDirectory $AssetsDirectory -SkipRustTests
    }
}
