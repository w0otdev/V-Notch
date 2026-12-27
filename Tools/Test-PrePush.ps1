[CmdletBinding()]
param(
    [switch]$Full,
    [string]$BaseRef,
    [Parameter(HelpMessage = 'Skip formatting/clippy checks and run tests only.')]
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
$repoRoot = Split-Path $PSScriptRoot -Parent
$validationArtifacts = Join-Path $repoRoot 'artifacts/pre-push'
$validationLock = $null
Push-Location $repoRoot

try {
    function Invoke-Step([string]$Title, [scriptblock]$Action) {
        Write-Host "==> $Title" -ForegroundColor Cyan
        & $Action
        if ($LASTEXITCODE -ne 0) {
            throw "Step failed ($LASTEXITCODE): $Title"
        }
    }

    function Get-ChangedFiles([string]$ExplicitBase) {
        $paths = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)

        $resolvedBase = $ExplicitBase
        if (-not $resolvedBase) {
            $upstream = (& git rev-parse --abbrev-ref --symbolic-full-name '@{u}' 2>$null)
            if ($LASTEXITCODE -eq 0 -and $upstream) {
                $resolvedBase = $upstream.Trim()
            } else {
                $null = (& git rev-parse --verify origin/main 2>$null)
                if ($LASTEXITCODE -eq 0) {
                    $resolvedBase = (& git merge-base HEAD origin/main 2>$null)
                    if ($LASTEXITCODE -ne 0) { $resolvedBase = $null }
                }
            }
        }

        if ($resolvedBase) {
            $committed = @(& git diff --name-only "$resolvedBase..HEAD" 2>$null)
            if ($LASTEXITCODE -eq 0) {
                foreach ($p in $committed) {
                    if (-not [string]::IsNullOrWhiteSpace($p)) { [void]$paths.Add($p.Replace('\', '/').Trim()) }
                }
            }
        } else {
            $headFiles = @(& git diff-tree --no-commit-id --name-only -r HEAD 2>$null)
            if ($LASTEXITCODE -eq 0) {
                foreach ($p in $headFiles) {
                    if (-not [string]::IsNullOrWhiteSpace($p)) { [void]$paths.Add($p.Replace('\', '/').Trim()) }
                }
            }
        }

        # Include local uncommitted edits when invoked manually before commit.
        $dirty = @(& git status --porcelain=v1 2>$null)
        if ($LASTEXITCODE -eq 0) {
            foreach ($line in $dirty) {
                if ($line.Length -gt 3) {
                    $entry = $line.Substring(3).Trim()
                    if ($entry -match ' -> (.+)$') { $entry = $Matches[1] }
                    [void]$paths.Add($entry.Replace('\', '/').Trim('"'))
                }
            }
        }

        return @($paths)
    }

    $changed = @(Get-ChangedFiles -ExplicitBase $BaseRef)
    Write-Host ("Pre-push check: {0} changed file(s) detected." -f $changed.Count)

    $packagedDocs = @(
        'CHANGELOG.md', 'PRIVACY_POLICY.md', 'PRIVACY_POLICY_VI.md',
        'TERMS_OF_SERVICE.md', 'TERMS_OF_SERVICE_VI.md', 'THIRD_PARTY_NOTICES.md',
        'docs/PRIVACY_POLICY.md', 'docs/PRIVACY_POLICY_VI.md',
        'docs/TERMS_OF_SERVICE.md', 'docs/TERMS_OF_SERVICE_VI.md',
        'docs/THIRD_PARTY_NOTICES.md'
    )
    $nonPackagedDocs = @('README.md', 'README_VI.md', 'CONTRIBUTING.md', 'GLOBAL_RELEASE_AUDIT.md', 'DEVOPS_PIPELINE_AUDIT.md')

    $needsBuildAndTests = $Full -or $changed.Count -eq 0 -or (@($changed | Where-Object {
        $p = $_
        ($packagedDocs -contains $p) -or
        $p.StartsWith('docs/PRIVACY_POLICY', [StringComparison]::OrdinalIgnoreCase) -or
        $p.StartsWith('docs/licenses/', [StringComparison]::OrdinalIgnoreCase) -or
        (($nonPackagedDocs -notcontains $p) -and -not $p.StartsWith('docs/', [StringComparison]::OrdinalIgnoreCase))
    }).Count -gt 0)

    if (-not $needsBuildAndTests) {
        Write-Host 'Docs-only change detected; skipping build and tests.' -ForegroundColor Green
        exit 0
    }

    $configuredPython = & git config --get vnotch.python
    $candidates = if ($configuredPython) { $configuredPython } else { 'python', 'python3', 'py' }
    $python = $null
    $pythonArgs = @()
    foreach ($candidate in $candidates) {
        $command = Get-Command -Name $candidate -ErrorAction SilentlyContinue
        if (-not $command) { continue }
        $candidateArgs = @()
        if ($candidate -eq 'py') { $candidateArgs = @('-3') }
        # Windows Store aliases can resolve successfully and still exit 9009.
        try {
            & $command @candidateArgs -c 'import sys; sys.exit(sys.version_info.major != 3)' 2>$null
            if ($LASTEXITCODE -eq 0) { $python = $command; $pythonArgs = $candidateArgs; break }
        } catch { continue }
    }
    if (-not $python) {
        throw 'A working Python 3 is required. Install it on PATH or run git config --local vnotch.python "<path to python executable>".'
    }

    Invoke-Step 'Validate locales (Tools/validate_locales.py)' {
        & $python @pythonArgs Tools/validate_locales.py
    }

    if ($Full -or (@($changed | Where-Object { $_ -like '.github/*' }).Count -gt 0)) {
        Invoke-Step 'Run pipeline gate Python tests' {
            & $python @pythonArgs -m unittest discover -s .github/scripts -p 'test_*.py'
        }
    }

    if ($Full -or (@($changed | Where-Object { $_ -like 'Models/*' -or $_ -eq 'Tools/Assert-ModelAssets.ps1' }).Count -gt 0)) {
        Invoke-Step 'Verify model assets provenance' {
            & "$repoRoot/Tools/Assert-ModelAssets.ps1"
        }
    }

    # Serialize concurrent pre-push hooks so cargo target locks never contend silently.
    [void][IO.Directory]::CreateDirectory($validationArtifacts)
    $lockPath = Join-Path $validationArtifacts '.validation.lock'
    $reportedWait = $false
    while ($null -eq $validationLock) {
        try {
            $validationLock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
        } catch [IO.IOException] {
            if (($_.Exception.HResult -band 0xffff) -notin 11, 32, 33) { throw }
            if (-not $reportedWait) {
                Write-Host 'Waiting for the other pre-push check to finish...'
                $reportedWait = $true
            }
            Start-Sleep -Milliseconds 500
        }
    }

    $manifestPath = 'rust/Cargo.toml'

    if (-not $SkipBuild) {
        Invoke-Step 'Check Rust formatting (cargo fmt --check)' {
            & cargo fmt --manifest-path $manifestPath --all -- --check
        }
        Invoke-Step 'Lint Rust workspace (cargo clippy -D warnings)' {
            & cargo clippy --manifest-path $manifestPath --workspace --all-targets -- -D warnings
        }
    }

    if ($Full) {
        Invoke-Step 'Run full Rust workspace test suite' {
            & cargo test --manifest-path $manifestPath --workspace
        }
    } else {
        $crates = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        $runWorkspace = $false
        foreach ($path in $changed) {
            if ($path -match '^rust/crates/([^/]+)/') {
                [void]$crates.Add($Matches[1])
                continue
            }
            if ($path -in @('rust/Cargo.toml', 'rust/Cargo.lock', 'app.manifest') -or
                $path -like 'Locales/*' -or $path -like 'Assets/*' -or
                $path -like 'Security/*' -or $path -like 'Tests/golden/*') {
                $runWorkspace = $true
            }
        }

        if ($runWorkspace) {
            Invoke-Step 'Run affected Rust workspace tests' {
                & cargo test --manifest-path $manifestPath --workspace
            }
        } elseif ($crates.Count -gt 0) {
            $selected = @($crates | Sort-Object)
            Write-Host ("Matched {0} Rust crate(s): {1}" -f $selected.Count, ($selected -join ', '))
            $packageArgs = @(foreach ($crate in $selected) { '-p'; $crate })
            Invoke-Step 'Run affected Rust crate tests' {
                & cargo test --manifest-path $manifestPath @packageArgs
            }
        } else {
            Write-Host 'No directly matching Rust crate for changed files; fmt, clippy & locale gates passed.' -ForegroundColor Yellow
            Write-Host 'Tip: run "pwsh Tools/Test-PrePush.ps1 -Full" when touching shared core infrastructure.' -ForegroundColor DarkGray
        }
    }

    Write-Host ("Pre-push checks passed in {0:F1}s." -f $stopwatch.Elapsed.TotalSeconds) -ForegroundColor Green
} finally {
    if ($null -ne $validationLock) { $validationLock.Dispose() }
    Pop-Location
}
