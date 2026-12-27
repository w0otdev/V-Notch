# Exercise the runner with fake commands; no build, network, or application processes.
$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot -Parent
$fixture = Join-Path ([IO.Path]::GetTempPath()) ('vnotch-ci-resume-' + [guid]::NewGuid().ToString('N'))
try {
    foreach ($directory in @('scripts', 'Tools', 'Tests', 'rust')) {
        New-Item -ItemType Directory -Path (Join-Path $fixture $directory) -Force | Out-Null
    }
    Copy-Item -LiteralPath (Join-Path $repository 'scripts/c.ps1') -Destination (Join-Path $fixture 'scripts/c.ps1')
    Set-Content -LiteralPath (Join-Path $fixture 'rust/Cargo.toml') -Value "[workspace.package]`nversion = `"2.7.0`"`n" -Encoding utf8
    foreach ($script in @(
        'Tools/Assert-ModelAssets.ps1',
        'Tools/Assert-UpdateCompatibility.ps1',
        'Tools/Assert-ForwardUpdateCompatibility.ps1',
        'Tools/Assert-PackageAudit.ps1',
        'Tests/ReleaseGateTests.ps1',
        'Tests/LocalCiResumeTests.ps1'
    )) {
        Set-Content -LiteralPath (Join-Path $fixture $script) -Value '# Fixture: success.'
    }
    $global:CiResumeCalls = [Collections.Generic.List[string]]::new()
    $global:CiResumeFailBuild = $true
    $global:CiResumeFailTest = $false
    $env:VNOTCH_CI_RESUME_TEST_FIXTURE = '1'
    function global:python {
        $global:CiResumeCalls.Add('python')
        $global:LASTEXITCODE = 0
    }
    function global:cargo {
        $sub = [string]$args[0]
        $global:CiResumeCalls.Add($sub)
        $global:LASTEXITCODE = if (($sub -eq 'build' -and $global:CiResumeFailBuild) -or
            ($sub -eq 'test' -and $global:CiResumeFailTest)) { 1 } else { 0 }
    }
    $runner = Join-Path $fixture 'scripts/c.ps1'
    $failed = $false
    try { & $runner *> $null } catch { $failed = $_.Exception.Message -eq 'Build failed with warnings or errors.' }
    if (-not $failed) { throw 'The fixture must fail at build.' }
    $run = @(Get-ChildItem -LiteralPath (Join-Path $fixture 'artifacts') -Directory)[0].FullName
    $state = Get-Content -LiteralPath (Join-Path $run 'checkpoint.json') -Raw | ConvertFrom-Json
    if ($state.NextStep -ne 3) { throw "Failure must preserve step 3 (got $($state.NextStep))." }
    $callsBefore = $global:CiResumeCalls.Count
    $rejected = $false
    try { & $runner -Resume $run -Fast *> $null } catch { $rejected = $_.Exception.Message -like 'Resume requires*' }
    if (-not $rejected -or $global:CiResumeCalls.Count -ne $callsBefore) { throw 'Changed validation options must be rejected before running checks.' }
    $global:CiResumeFailBuild = $false
    $global:CiResumeFailTest = $true
    $failed = $false
    try { & $runner -Resume $run *> $null } catch { $failed = $_.Exception.Message -eq 'Test run failed.' }
    if (-not $failed) { throw 'The second attempt must fail at tests.' }
    $state = Get-Content -LiteralPath (Join-Path $run 'checkpoint.json') -Raw | ConvertFrom-Json
    if ($state.NextStep -ne 4) { throw "Test failure must preserve step 4 (got $($state.NextStep))." }
    $failedResults = $state.TestResultsDirectory
    Set-Content -LiteralPath (Join-Path $failedResults 'failure-evidence.txt') -Value 'Keep this evidence.'
    $global:CiResumeFailTest = $false
    & $runner -Resume $run *> $null
    $state = Get-Content -LiteralPath (Join-Path $run 'checkpoint.json') -Raw | ConvertFrom-Json
    if ($state.NextStep -ne 8) { throw "Successful resume must finish every remaining stage (got $($state.NextStep))." }
    if ($state.TestResultsDirectory -eq $failedResults -or -not (Test-Path (Join-Path $failedResults 'failure-evidence.txt'))) {
        throw 'Retry must isolate new evidence directory and preserve failed evidence.'
    }
    $expectedSequence = 'python,python,fmt,clippy,build,fmt,clippy,build,test,test'
    if (($global:CiResumeCalls -join ',') -ne $expectedSequence) {
        throw "Resume repeated or omitted checks: $($global:CiResumeCalls -join ',')"
    }
    $callsBefore = $global:CiResumeCalls.Count
    & $runner -Resume $run *> $null
    if ($global:CiResumeCalls.Count -ne $callsBefore) { throw 'Completed runs must not repeat checks.' }
    Write-Host 'Local CI resume regression checks passed.'
} finally {
    Remove-Item -LiteralPath 'Function:\python' -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath 'Function:\cargo' -Force -ErrorAction SilentlyContinue
    Remove-Variable -Name CiResumeCalls, CiResumeFailBuild, CiResumeFailTest -Scope Global -ErrorAction SilentlyContinue
    [Environment]::SetEnvironmentVariable('VNOTCH_CI_RESUME_TEST_FIXTURE', $null, 'Process')
    $global:LASTEXITCODE = 0
    $resolved = [IO.Path]::GetFullPath($fixture)
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    if ($resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -and
        [IO.Path]::GetFileName($resolved) -like 'vnotch-ci-resume-*' -and
        (Test-Path -LiteralPath $resolved)) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
