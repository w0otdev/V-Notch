param(
    [string]$Filter = "",
    [switch]$All,
    [switch]$NoBuild,
    [ValidateSet("Debug", "Release")]
    [string]$Configuration = "Debug",
    [string]$Package = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$manifestPath = Join-Path $repoRoot "rust\Cargo.toml"

Push-Location $repoRoot
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "'cargo' is not on PATH; cannot run Rust workspace tests."
    }

    if (-not $NoBuild) {
        $preferredProfile = if ($Configuration -eq "Release") { "release" } else { "debug" }
        & (Join-Path $PSScriptRoot "Trim-RustTarget.ps1") -PreferredProfile $preferredProfile
    }

    $cargoArgs = @("test", "--manifest-path", $manifestPath)
    if ($Configuration -eq "Release") {
        $cargoArgs += "--release"
    }

    $targetPackages = @()
    if (-not [string]::IsNullOrWhiteSpace($Package)) {
        $targetPackages = @($Package)
    } elseif (-not $All -and [string]::IsNullOrWhiteSpace($Filter)) {
        $changedFiles = @(
            git -c core.safecrlf=false diff --name-only HEAD
            if ($LASTEXITCODE -ne 0) { throw "Could not list changed files." }
            git ls-files --others --exclude-standard
            if ($LASTEXITCODE -ne 0) { throw "Could not list untracked files." }
        ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -Unique

        $leafCrates = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        $needsWorkspace = ($changedFiles.Count -eq 0)
        foreach ($file in $changedFiles) {
            $norm = $file -replace '\\', '/'
            if ($norm -match '^rust/crates/(vnotch-app|vnotch-uninstall)/') {
                [void]$leafCrates.Add($Matches[1])
            } elseif ($norm -match '^rust/' -or $norm -match '^Locales/' -or $norm -match '^Assets/' -or $norm -match '^Security/') {
                $needsWorkspace = $true
                break
            }
        }
        if (-not $needsWorkspace -and $leafCrates.Count -gt 0) {
            $targetPackages = @($leafCrates | Sort-Object)
        }
    }

    if ($targetPackages.Count -gt 0) {
        foreach ($pkg in $targetPackages) {
            $cargoArgs += @("-p", $pkg)
        }
        Write-Host ("[t] Targeted Rust test scope -> {0}" -f ($targetPackages -join ", ")) -ForegroundColor Green
    } else {
        $cargoArgs += "--workspace"
        $scopeNote = if ($All) { "full workspace (-All)" } else { "workspace" }
        Write-Host "[t] Running Rust $scopeNote tests ($Configuration)..." -ForegroundColor Cyan
    }

    if ($NoBuild) {
        Write-Host "[t] Incremental cargo test mode (-NoBuild)." -ForegroundColor DarkGray
    }

    if (-not [string]::IsNullOrWhiteSpace($Filter)) {
        $cargoArgs += $Filter
        Write-Host "[t] Filter: $Filter" -ForegroundColor DarkGray
    }

    $swTest = [System.Diagnostics.Stopwatch]::StartNew()
    & cargo @cargoArgs
    $exitCode = $LASTEXITCODE
    $swTest.Stop()

    if ($exitCode -ne 0) {
        throw "Rust tests failed with exit code $exitCode"
    }

    Write-Host ("[t] Passed in {0:N1}s." -f $swTest.Elapsed.TotalSeconds) -ForegroundColor Green
}
finally {
    Pop-Location
}
