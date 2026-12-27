$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot -Parent
$temporary = Join-Path ([IO.Path]::GetTempPath()) ('vnotch-desktop-gates-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temporary | Out-Null
$gate = Join-Path $repository 'Tools/Assert-DesktopTests.ps1'
$previousSummary = $env:GITHUB_STEP_SUMMARY
$env:GITHUB_STEP_SUMMARY = $null

function Assert-Rejected([scriptblock]$Action, [string]$Message) {
    try { & $Action } catch {
        if ($_.Exception.Message -notmatch $Message) { throw }
        return
    }
    throw "Desktop gate accepted invalid input; expected: $Message"
}

function Write-Report(
    [int]$Suites,
    [int]$Total,
    [int]$Executed,
    [int]$Passed,
    [int]$Failed,
    [int]$Ignored = 0,
    [string]$Status = 'completed'
) {
    [ordered]@{
        status = $Status
        suites = $Suites
        total = $Total
        executed = $Executed
        passed = $Passed
        failed = $Failed
        ignored = $Ignored
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $temporary 'desktop-integration.json') -Encoding utf8
}

try {
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'Exactly one desktop test JSON report'

    Write-Report -Suites 4 -Total 12 -Executed 10 -Passed 10 -Failed 0 -Ignored 2
    & $gate -ResultsDirectory $temporary
    Assert-Rejected { & $gate -ResultsDirectory $temporary -DisallowIgnored } 'ignored 2'

    Write-Report -Suites 4 -Total 10 -Executed 10 -Passed 10 -Failed 0 -Ignored 0
    & $gate -ResultsDirectory $temporary -DisallowIgnored

    Write-Report -Suites 3 -Total 10 -Executed 3 -Passed 2 -Failed 1 -Ignored 7 -Status 'failed'
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'suites 3, total 10, executed 3, passed 2, failed 1, ignored 7, status failed'

    Write-Report -Suites 3 -Total 10 -Executed 9 -Passed 9 -Failed 0 -Ignored 0
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'executed 9'

    Write-Report -Suites 3 -Total 10 -Executed 10 -Passed 9 -Failed 1 -Status 'completed'
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'failed 1'

    Write-Report -Suites 0 -Total 0 -Executed 0 -Passed 0 -Failed 0 -Ignored 0
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'suites 0'

    Write-Report -Suites 2 -Total 5 -Executed 0 -Passed 0 -Failed 0 -Ignored 5
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'executed 0'

    Write-Report -Suites 2 -Total 10 -Executed 10 -Passed 10 -Failed 0 -Ignored 0 -Status 'aborted'
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'status aborted'

    Copy-Item -LiteralPath (Join-Path $temporary 'desktop-integration.json') -Destination (Join-Path $temporary 'duplicate.json')
    Assert-Rejected { & $gate -ResultsDirectory $temporary } 'Exactly one desktop test JSON report'

    # Exercise setup's refusal path without downloading/installing anything or
    # changing local services. Even a self-hosted Actions environment must fail.
    $previous = @{}
    foreach ($name in 'GITHUB_ACTIONS', 'RUNNER_ENVIRONMENT', 'RUNNER_OS') {
        $previous[$name] = [Environment]::GetEnvironmentVariable($name)
    }
    try {
        $env:GITHUB_ACTIONS = 'true'
        $env:RUNNER_OS = 'Windows'
        foreach ($runner in @('', 'self-hosted')) {
            $env:RUNNER_ENVIRONMENT = $runner
            Assert-Rejected { & (Join-Path $repository 'Tools/Initialize-DesktopTestRunner.ps1') } 'restricted to disposable GitHub-hosted'
        }
    } finally {
        foreach ($name in $previous.Keys) { [Environment]::SetEnvironmentVariable($name, $previous[$name]) }
    }
    Write-Host 'Desktop gate regressions passed.'
} finally {
    $env:GITHUB_STEP_SUMMARY = $previousSummary
    $resolved = [IO.Path]::GetFullPath($temporary)
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    if (-not $resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -or
        [IO.Path]::GetFileName($resolved) -notlike 'vnotch-desktop-gates-*') { throw 'Unsafe temporary cleanup path.' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
