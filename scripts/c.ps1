<#
.SYNOPSIS
    Full CI Verification Script for V-Notch.
    Mirrors .github/workflows/ci.yml locally before pushing.

.DESCRIPTION
    Runs the complete pure-Rust Windows CI validation suite matching .github/workflows/ci.yml:
      1. Pipeline gates, Gitleaks 8.30.1 secret scan, CI scope & locale validation (Python + Gitleaks)
      2. Model asset provenance, license & checksum assertion
      3. Rust formatting (--check / -FixFormat), Clippy (-D warnings), and Release build (vnotch-app & vnotch-uninstall)
      4. Rust workspace tests (cargo test --workspace)
      5. Release security gates & runner regression tests
      6. Update compatibility & beta-to-stable promotion
      7. Rust dependency policy (cargo deny) & advisory audit

.PARAMETER Resume
    Evidence directory of a failed run. Resumes at its first unfinished step.
    Reuse the same validation options as the original run.

.PARAMETER FixFormat
    Formats Rust workspace files with 'cargo fmt --all' before running Clippy and building.

.PARAMETER Fast
    Retained for CLI/checkpoint option compatibility.

.PARAMETER IncludeDesktopIntegration
    Includes desktop integration mode in environment configuration.
#>
[CmdletBinding()]
param(
    [switch]$FixFormat,
    [string]$Resume,
    [switch]$Fast,
    [switch]$IncludeDesktopIntegration
)

Set-ExecutionPolicy -ExecutionPolicy Bypass -Scope Process -Force
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -ge 7) {
    $PSNativeCommandUseErrorActionPreference = $false
}
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$env:GIT_TERMINAL_PROMPT = '0'
$env:GCM_INTERACTIVE = 'never'
$env:Path = ($env:Path -split ';' | Where-Object { $_ -ne 'C:\Program Files\Git\mingw64\bin' }) -join ';'

$stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
$scriptDir = $PSScriptRoot
if (-not $scriptDir) { $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition }
$repository = Split-Path $scriptDir -Parent
$cargoManifest = Join-Path $repository 'rust\Cargo.toml'
$previousQaDirectory = [Environment]::GetEnvironmentVariable('VNOTCH_QA_ARTIFACT_DIR', 'Process')
$previousDesktopMode = [Environment]::GetEnvironmentVariable('VNOTCH_RUN_DESKTOP_TESTS', 'Process')
$previousPyBytecode  = [Environment]::GetEnvironmentVariable('PYTHONDONTWRITEBYTECODE', 'Process')
$env:PYTHONDONTWRITEBYTECODE = '1'

$gTopLeft = [char]0x256D
$gBotLeft = [char]0x2570
$gVert    = [char]0x2502
$gBranch  = [char]0x251C
$gHoriz   = [char]0x2500
$gDiamond = [char]0x25C6
$gCheck   = [char]0x2714
$gCross   = [char]0x2716
$gWarn    = [char]0x25B2
$gArrow   = [char]0x25B8
$lineRule = ([string]$gHoriz) * 56

function Write-TreeStep([string]$Tag, [string]$Title) {
    Write-Host "  $gBranch$gHoriz " -ForegroundColor DarkCyan -NoNewline
    Write-Host "[$Tag] " -ForegroundColor Cyan -NoNewline
    Write-Host $Title -ForegroundColor White
}

function Write-TreeItem([string]$Message, [string]$State = "Info") {
    switch ($State) {
        "Info"    { $sym = $gArrow; $sCol = "DarkCyan"; $tCol = "Gray" }
        "Success" { $sym = $gCheck; $sCol = "Green";    $tCol = "Gray" }
        "Warn"    { $sym = $gWarn;  $sCol = "Yellow";   $tCol = "Yellow" }
        "Error"   { $sym = $gCross; $sCol = "Red";      $tCol = "Red" }
    }
    Write-Host "  $gVert     " -ForegroundColor DarkCyan -NoNewline
    Write-Host "$sym " -ForegroundColor $sCol -NoNewline
    Write-Host $Message -ForegroundColor $tCol
}

function Write-TreeSpacer {
    Write-Host "  $gVert" -ForegroundColor DarkCyan
}

function Get-WorkspaceVersion([string]$CargoTomlPath) {
    $inSection = $false
    foreach ($line in (Get-Content -LiteralPath $CargoTomlPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inSection = ($Matches[1].Trim() -eq 'workspace.package')
            continue
        }
        if ($inSection -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "Could not find [workspace.package] version in $CargoTomlPath."
}

Push-Location $repository
try {

# Keep each run's evidence, including failures, separate from previous runs.
$artifactsDir = Join-Path $repository 'artifacts'
$options = "$Fast|$IncludeDesktopIntegration"
$startStep = 1
$testResultsDir = $null
if ($Resume) {
    $runDirectory = (Resolve-Path -LiteralPath $Resume).Path
    $checkpoint = Get-Content -LiteralPath (Join-Path $runDirectory 'checkpoint.json') -Raw | ConvertFrom-Json
    if ($checkpoint.Repository -ne $repository -or $checkpoint.Options -ne $options) {
        throw 'Resume requires the same repository and validation options as the original run.'
    }
    $startStep = [int]$checkpoint.NextStep
    if ($startStep -lt 1 -or $startStep -gt 8) { throw 'Invalid checkpoint step.' }
    $testResultsDir = $checkpoint.TestResultsDirectory
} else {
    if (-not $env:VNOTCH_CI_RESUME_TEST_FIXTURE -and (Test-Path -LiteralPath $artifactsDir)) {
        Get-ChildItem -LiteralPath $artifactsDir -Directory -Filter 'local-ci-*' -ErrorAction SilentlyContinue |
            Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    }
    $runDirectory = Join-Path $artifactsDir ('local-ci-' + [guid]::NewGuid().ToString('N'))
}
if (-not $testResultsDir) { $testResultsDir = Join-Path $runDirectory 'test-results' }
$uiReviewDir = Join-Path $runDirectory 'ui-review'
New-Item -ItemType Directory -Path $testResultsDir -Force | Out-Null
New-Item -ItemType Directory -Path $uiReviewDir -Force | Out-Null
$env:VNOTCH_QA_ARTIFACT_DIR = $uiReviewDir
$env:VNOTCH_RUN_DESKTOP_TESTS = if ($IncludeDesktopIntegration) { '1' } else { '0' }

function Invoke-CapturedNative([scriptblock]$Command) {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $Command 2>&1
    } finally {
        $ErrorActionPreference = $prev
    }
}

function Invoke-StepScript([scriptblock]$Command) {
    $global:LASTEXITCODE = 0
    $out = [Collections.Generic.List[string]]::new()
    try {
        & $Command *>&1 | ForEach-Object {
            $line = "$_".Trim()
            if ($line) { $out.Add($line) }
        }
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in $out) { Write-TreeItem $l -State "Error" }
            throw "Check failed with exit code $LASTEXITCODE."
        }
    } catch {
        foreach ($l in $out) { Write-TreeItem $l -State "Error" }
        Write-TreeItem $_.Exception.Message -State "Error"
        throw
    }
}

function Save-Checkpoint([int]$nextStep) {
    @{ Repository = $repository; Options = $options; NextStep = $nextStep; TestResultsDirectory = $testResultsDir } |
        ConvertTo-Json | Set-Content -LiteralPath (Join-Path $runDirectory 'checkpoint.json') -Encoding utf8
}
Save-Checkpoint $startStep

$relRunDir = if ($runDirectory.StartsWith($repository)) { $runDirectory.Substring($repository.Length + 1) } else { $runDirectory }

Write-Host ""
Write-Host "  $gTopLeft$lineRule" -ForegroundColor DarkCyan
Write-Host "  $gVert  " -ForegroundColor DarkCyan -NoNewline
Write-Host "$gDiamond V-NOTCH LOCAL CI VERIFICATION" -ForegroundColor Cyan -NoNewline
Write-Host "  $gVert  " -ForegroundColor DarkGray -NoNewline
Write-Host ("Step $startStep..7") -ForegroundColor Green
Write-Host "  $gVert     " -ForegroundColor DarkCyan -NoNewline
Write-Host "$gArrow Evidence : $relRunDir" -ForegroundColor DarkGray
Write-TreeSpacer

if ($startStep -le 1) {
    Write-TreeStep "1/7" "Pipeline, Secret Scanner & Locales (Python + Gitleaks)"
    $python = Get-Command python -ErrorAction SilentlyContinue
    if ($python) {
        $pyOut1 = Invoke-CapturedNative { & python -m unittest discover -s "$repository/.github/scripts" -p "test_*.py" }
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in @($pyOut1 | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
            throw "Pipeline tests failed."
        }
        Write-TreeItem "Pipeline unit tests passed." -State "Success"

        if (-not $env:VNOTCH_CI_RESUME_TEST_FIXTURE) {
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $gitleaksCache = Join-Path $repository '.cache\gitleaks'
            $gitleaksZip = Join-Path $gitleaksCache 'gitleaks_8.30.1_windows_x64.zip'
            $gitleaksExe = Join-Path $gitleaksCache 'gitleaks.exe'
            $expectedGitleaksSha = 'd29144deff3a68aa93ced33dddf84b7fdc26070add4aa0f4513094c8332afc4e'
            New-Item -ItemType Directory -Path $gitleaksCache -Force | Out-Null
            if (-not (Test-Path -LiteralPath $gitleaksZip) -or
                ((Get-FileHash -LiteralPath $gitleaksZip -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedGitleaksSha)) {
                Remove-Item -LiteralPath $gitleaksZip -Force -ErrorAction SilentlyContinue
                Invoke-WebRequest -Uri 'https://github.com/gitleaks/gitleaks/releases/download/v8.30.1/gitleaks_8.30.1_windows_x64.zip' -OutFile $gitleaksZip -UseBasicParsing
                $actualGitleaksSha = (Get-FileHash -LiteralPath $gitleaksZip -Algorithm SHA256).Hash.ToLowerInvariant()
                if ($actualGitleaksSha -ne $expectedGitleaksSha) {
                    Remove-Item -LiteralPath $gitleaksZip -Force -ErrorAction SilentlyContinue
                    throw 'Gitleaks 8.30.1 archive SHA-256 verification failed.'
                }
            }
            $expectedExeSha = $null
            $zipArchive = [IO.Compression.ZipFile]::OpenRead($gitleaksZip)
            try {
                $entry = $zipArchive.GetEntry('gitleaks.exe')
                if (-not $entry) { throw 'Gitleaks 8.30.1 archive is missing gitleaks.exe.' }
                $sha256 = [Security.Cryptography.SHA256]::Create()
                $entryStream = $entry.Open()
                try {
                    $expectedExeSha = ([BitConverter]::ToString($sha256.ComputeHash($entryStream)) -replace '-', '').ToLowerInvariant()
                } finally {
                    $entryStream.Dispose()
                    $sha256.Dispose()
                }
            } finally {
                $zipArchive.Dispose()
            }
            if (-not (Test-Path -LiteralPath $gitleaksExe) -or
                ((Get-FileHash -LiteralPath $gitleaksExe -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedExeSha)) {
                Remove-Item -LiteralPath $gitleaksExe -Force -ErrorAction SilentlyContinue
                Expand-Archive -LiteralPath $gitleaksZip -DestinationPath $gitleaksCache -Force
                Remove-Item -LiteralPath (Join-Path $gitleaksCache 'LICENSE'), (Join-Path $gitleaksCache 'README.md') -Force -ErrorAction SilentlyContinue
                if (-not (Test-Path -LiteralPath $gitleaksExe) -or
                    ((Get-FileHash -LiteralPath $gitleaksExe -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expectedExeSha)) {
                    Remove-Item -LiteralPath $gitleaksExe -Force -ErrorAction SilentlyContinue
                    throw 'Gitleaks 8.30.1 binary SHA-256 verification failed.'
                }
            }
            $scanGateOut = Invoke-CapturedNative { & python "$repository/.github/scripts/check_secret_scanner.py" $gitleaksExe }
            if ($LASTEXITCODE -ne 0) {
                foreach ($l in @($scanGateOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
                throw "Secret scanner gate failed."
            }
            $sarifPath = Join-Path $runDirectory 'gitleaks.sarif'
            $glOut = Invoke-CapturedNative {
                & $gitleaksExe git $repository --log-opts=--all --config "$repository/.gitleaks.toml" `
                    --gitleaks-ignore-path "$repository/.gitleaksignore" --redact=100 --no-banner `
                    --report-format sarif --report-path $sarifPath
            }
            if ($LASTEXITCODE -ne 0) {
                foreach ($l in @($glOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
                throw "Gitleaks history secret scan failed."
            }
            Write-TreeItem "Secret scanner & Gitleaks 8.30.1 history scan passed." -State "Success"

            $scopeOutput = Join-Path $runDirectory 'ci-scope.txt'
            $prevGhOut = [Environment]::GetEnvironmentVariable('GITHUB_OUTPUT', 'Process')
            $prevBaseSha = [Environment]::GetEnvironmentVariable('BASE_SHA', 'Process')
            $prevHeadSha = [Environment]::GetEnvironmentVariable('HEAD_SHA', 'Process')
            $prevGitRef = [Environment]::GetEnvironmentVariable('GIT_REF', 'Process')
            try {
                $env:GITHUB_OUTPUT = $scopeOutput
                $env:BASE_SHA = ('0' * 40)
                $env:HEAD_SHA = [string](& git -C $repository rev-parse HEAD 2>$null).Trim()
                $env:GIT_REF = [string](& git -C $repository symbolic-ref HEAD 2>$null).Trim()
                if (-not $env:GIT_REF) { $env:GIT_REF = 'refs/heads/main' }
                $scopeOut = Invoke-CapturedNative { & python "$repository/.github/scripts/ci_scope.py" scope }
                if ($LASTEXITCODE -ne 0) {
                    foreach ($l in @($scopeOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
                    throw "CI scope verification failed."
                }
            } finally {
                [Environment]::SetEnvironmentVariable('GITHUB_OUTPUT', $prevGhOut, 'Process')
                [Environment]::SetEnvironmentVariable('BASE_SHA', $prevBaseSha, 'Process')
                [Environment]::SetEnvironmentVariable('HEAD_SHA', $prevHeadSha, 'Process')
                [Environment]::SetEnvironmentVariable('GIT_REF', $prevGitRef, 'Process')
            }
        }

        $pyOut2 = Invoke-CapturedNative { & python "$repository/Tools/validate_locales.py" }
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in @($pyOut2 | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
            throw "Locale validation failed."
        }
        Write-TreeItem "All locale JSON dictionaries validated." -State "Success"
    } else {
        throw 'Python is required for pipeline tests and locale validation.'
    }

    Save-Checkpoint 2
    Write-TreeSpacer
}

if ($startStep -le 2) {
    Write-TreeStep "2/7" "Model Asset Provenance & License"
    Invoke-StepScript { & "$repository/Tools/Assert-ModelAssets.ps1" } | Out-Null
    Write-TreeItem "Verified YOLOX model checksum & Apache-2.0 license." -State "Success"

    Save-Checkpoint 3
    Write-TreeSpacer
}

if ($startStep -le 3) {
    Write-TreeStep "3/7" "Rust Format, Clippy & Release Build"
    $bldSw = [System.Diagnostics.Stopwatch]::StartNew()
    if (-not $env:VNOTCH_CI_RESUME_TEST_FIXTURE) {
        & (Join-Path $PSScriptRoot 'Trim-RustTarget.ps1') -PreferredProfile debug,release
    }
    if ($FixFormat) {
        Write-TreeItem "Auto-formatting Rust workspace with 'cargo fmt --all' (-FixFormat)..." -State "Info"
        $fmtOut = Invoke-CapturedNative { & cargo fmt --manifest-path $cargoManifest --all }
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in @($fmtOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
            throw 'Automatic formatting failed.'
        }
    } else {
        $fmtOut = Invoke-CapturedNative { & cargo fmt --manifest-path $cargoManifest --all -- --check }
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in @($fmtOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
            throw "Build failed with warnings or errors."
        }
    }

    $clippyOut = Invoke-CapturedNative { & cargo clippy --manifest-path $cargoManifest --workspace --all-targets -- -D warnings }
    if ($LASTEXITCODE -ne 0) {
        foreach ($l in @($clippyOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
        throw "Build failed with warnings or errors."
    }

    $bldOut = Invoke-CapturedNative { & cargo build --manifest-path $cargoManifest --release -p vnotch-app -p vnotch-uninstall }
    $bldSw.Stop()
    if ($LASTEXITCODE -ne 0) {
        foreach ($l in @($bldOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
        throw "Build failed with warnings or errors."
    }

    if (-not $env:VNOTCH_CI_RESUME_TEST_FIXTURE) {
        $rustReleaseDir = Join-Path $repository 'rust\target\release'
        $rustTripleDir = Join-Path $repository 'rust\target\x86_64-pc-windows-msvc\release'
        foreach ($artifact in @('V-Notch.exe', 'vnotch-uninstall.exe')) {
            $dst = Join-Path $rustReleaseDir $artifact
            $src = Join-Path $rustTripleDir $artifact
            if ([IO.File]::Exists($src) -and
                ((-not [IO.File]::Exists($dst)) -or ([IO.File]::GetLastWriteTimeUtc($src).Ticks -gt [IO.File]::GetLastWriteTimeUtc($dst).Ticks))) {
                if (-not (Test-Path -LiteralPath $rustReleaseDir)) { New-Item -ItemType Directory -Path $rustReleaseDir -Force | Out-Null }
                [IO.File]::Copy($src, $dst, $true)
            }
            if (-not (Test-Path -LiteralPath $dst -PathType Leaf)) {
                Write-TreeItem "Missing built release binary: $dst" -State "Error"
                throw "Missing $artifact."
            }
        }
    }
    Write-TreeItem ("Rust fmt, clippy & release build (V-Notch.exe & vnotch-uninstall.exe) passed in {0:N1}s." -f $bldSw.Elapsed.TotalSeconds) -State "Success"

    Save-Checkpoint 4
    Write-TreeSpacer
}

if ($startStep -le 4) {
    Write-TreeStep "4/7" "Rust Workspace Tests"
    if ($Resume -and $startStep -le 4) {
        $testResultsDir = Join-Path $runDirectory ('test-results-' + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $testResultsDir -Force | Out-Null
        Save-Checkpoint 4
    }
    $tstSw = [System.Diagnostics.Stopwatch]::StartNew()
    $tstOut = Invoke-CapturedNative { & cargo test --manifest-path $cargoManifest --workspace }
    $tstSw.Stop()
    if ($LASTEXITCODE -ne 0) {
        foreach ($l in @($tstOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
        throw "Test run failed."
    }
    Write-TreeItem ("Rust workspace tests passed in {0:N1}s." -f $tstSw.Elapsed.TotalSeconds) -State "Success"

    Save-Checkpoint 5
    Write-TreeSpacer
}

if ($startStep -le 5) {
    Write-TreeStep "5/7" "Release Security Gates"
    Invoke-StepScript { & "$repository/Tests/ReleaseGateTests.ps1" } | Out-Null
    Invoke-StepScript { & "$repository/Tests/LocalCiResumeTests.ps1" } | Out-Null
    Write-TreeItem "Model provenance, signing, manifest & runner regression gates passed." -State "Success"

    Save-Checkpoint 6
    Write-TreeSpacer
}

if ($startStep -le 6) {
    Write-TreeStep "6/7" "Update Compatibility & Promotion"
    Invoke-StepScript { & "$repository/Tools/Assert-UpdateCompatibility.ps1" } | Out-Null
    $version = if (Test-Path -LiteralPath $cargoManifest -PathType Leaf) {
        Get-WorkspaceVersion $cargoManifest
    } else {
        '2.7.0'
    }
    Invoke-StepScript { & "$repository/Tools/Assert-UpdateCompatibility.ps1" -ReleaseVersion $version -InstalledVersion "$version-beta.65534.65534+build.promotion-probe" } | Out-Null
    Invoke-StepScript { & "$repository/Tools/Assert-ForwardUpdateCompatibility.ps1" } | Out-Null
    Write-TreeItem "Verified update compatibility & beta-to-stable v$version promotion." -State "Success"

    Save-Checkpoint 7
    Write-TreeSpacer
}

if ($startStep -le 7) {
    Write-TreeStep "7/7" "Rust Dependency Policy & Advisory Audit"
    if (-not $env:VNOTCH_CI_RESUME_TEST_FIXTURE) {
        $denyOut = Invoke-CapturedNative { & cargo deny --manifest-path $cargoManifest check }
        if ($LASTEXITCODE -ne 0) {
            foreach ($l in @($denyOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) { Write-TreeItem $l -State "Error" }
            throw "cargo deny check failed."
        }
    }
    Invoke-StepScript { & "$repository/Tools/Assert-PackageAudit.ps1" -OutputPath "$runDirectory/package-audit.json" } | Out-Null
    Write-TreeItem "cargo deny & dependency advisory audit passed." -State "Success"

    Save-Checkpoint 8
}

if (-not $env:VNOTCH_CI_RESUME_TEST_FIXTURE) {
    if (Test-Path -LiteralPath $runDirectory) {
        Remove-Item -LiteralPath $runDirectory -Recurse -Force -ErrorAction SilentlyContinue
    }
    if ((Test-Path -LiteralPath $artifactsDir) -and @(Get-ChildItem -LiteralPath $artifactsDir -Force -ErrorAction SilentlyContinue).Count -eq 0) {
        Remove-Item -LiteralPath $artifactsDir -Force -ErrorAction SilentlyContinue
    }
}

$stopwatch.Stop()
$elapsed = $stopwatch.Elapsed

Write-TreeSpacer
Write-Host "  $gBotLeft$lineRule" -ForegroundColor DarkCyan
Write-Host "     $gCheck ALL CHECKS PASSED " -ForegroundColor Green -NoNewline
Write-Host ("Completed in {0}" -f $elapsed.ToString("mm\:ss")) -ForegroundColor Gray
Write-Host ""
} finally {
    [Environment]::SetEnvironmentVariable('VNOTCH_QA_ARTIFACT_DIR', $previousQaDirectory, 'Process')
    [Environment]::SetEnvironmentVariable('VNOTCH_RUN_DESKTOP_TESTS', $previousDesktopMode, 'Process')
    [Environment]::SetEnvironmentVariable('PYTHONDONTWRITEBYTECODE', $previousPyBytecode, 'Process')
    Pop-Location
}
