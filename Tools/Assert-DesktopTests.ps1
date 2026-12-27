[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ResultsDirectory,
    [switch]$DisallowIgnored
)

$ErrorActionPreference = 'Stop'

$reports = @(Get-ChildItem -LiteralPath $ResultsDirectory -Recurse -File -Filter '*.json')
if ($reports.Count -ne 1) {
    throw 'Exactly one desktop test JSON report is required.'
}

$report = Get-Content -LiteralPath $reports[0].FullName -Raw | ConvertFrom-Json
if ($null -eq $report) {
    throw 'Desktop test JSON report is empty.'
}

foreach ($requiredField in 'status', 'suites', 'total', 'executed', 'passed', 'failed', 'ignored') {
    if ($null -eq $report.$requiredField) {
        throw "Desktop test JSON report is missing required field '$requiredField'."
    }
}

$status = [string]$report.status
$suites = [int]$report.suites
$total = [int]$report.total
$executed = [int]$report.executed
$passed = [int]$report.passed
$failed = [int]$report.failed
$ignored = [int]$report.ignored

$ignoredInvalid = $DisallowIgnored.IsPresent -and ($ignored -ne 0)
if ($status -cne 'completed' -or $suites -le 0 -or $total -le 0 -or $executed -le 0 -or
    $passed -ne $executed -or $failed -ne 0 -or $ignored -lt 0 -or ($executed + $ignored) -ne $total -or
    $ignoredInvalid) {
    throw "Desktop gate failed: suites $suites, total $total, executed $executed, passed $passed, failed $failed, ignored $ignored, status $status."
}

$summary = "Desktop integration: $passed/$executed passed across $suites suites ($ignored ignored)."
Write-Host $summary
if ($env:GITHUB_STEP_SUMMARY) {
    Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $summary
}
