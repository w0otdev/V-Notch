# Request a GitHub-hosted SignPath build and download the signed installer.
[CmdletBinding()]
param(
    [switch]$SelfContained,
    [switch]$TestSigning,
    [ValidatePattern('^[1-9][0-9]*$')][string]$PreparedRunId
)
$ErrorActionPreference = 'Stop'

function Invoke-CheckedCommand([string]$Command, [string[]]$Arguments) {
    $result = & $Command @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Command $($Arguments[0]) failed (exit $LASTEXITCODE)." }
    $result
}

$repoRoot = Split-Path $PSScriptRoot -Parent
Push-Location $repoRoot
try {
    if (Invoke-CheckedCommand git @('status', '--porcelain')) {
        throw 'Commit and push the intended changes first. GitHub cannot build uncommitted local files; this script never pushes.'
    }
    $branch = (Invoke-CheckedCommand git @('symbolic-ref', '--quiet', '--short', 'HEAD')).Trim()
    $head = (Invoke-CheckedCommand git @('rev-parse', 'HEAD')).Trim()
    $repository = (Invoke-CheckedCommand gh @('repo', 'view', '--json', 'nameWithOwner', '--jq', '.nameWithOwner')).Trim()
    $encodedBranch = [Uri]::EscapeDataString($branch)
    $remoteHead = (Invoke-CheckedCommand gh @('api', "repos/$repository/git/ref/heads/$encodedBranch", '--jq', '.object.sha')).Trim()
    if ($remoteHead -ne $head) {
        throw 'The GitHub branch does not match local HEAD. Push the intended commit yourself before requesting a signed build.'
    }

    $variant = if ($SelfContained) { 'self-contained' } else { 'framework-dependent' }
    $policy = if ($TestSigning) { 'test-signing' } else { 'release-signing' }
    $requestId = [guid]::NewGuid().ToString('N')
    $testValue = $TestSigning.IsPresent.ToString().ToLowerInvariant()
    Write-Host "Requesting $variant installer from $repository at $head ($policy)."
    $workflowArguments = @('workflow', 'run', 'release.yml', '--repo', $repository, '--ref', $branch,
        '-f', "variant=$variant", '-f', "test-signing=$testValue", '-f', "request-id=$requestId", '-f', "expected-sha=$head")
    if ($PreparedRunId) {
        $workflowArguments += @('-f', "prepared-run-id=$PreparedRunId")
    }
    Invoke-CheckedCommand gh $workflowArguments

    # Correlate by a unique run title, not the newest run on a busy branch.
    $deadline = [DateTime]::UtcNow.AddMinutes(2)
    $run = $null
    do {
        $json = Invoke-CheckedCommand gh @('run', 'list', '--repo', $repository, '--workflow', 'release.yml',
            '--event', 'workflow_dispatch', '--branch', $branch, '--limit', '100', '--json', 'databaseId,displayTitle,headSha,url')
        $matchingRuns = @(($json -join "`n" | ConvertFrom-Json) | Where-Object { $_.displayTitle.EndsWith($requestId, [StringComparison]::Ordinal) })
        if ($matchingRuns.Count -gt 1) { throw "Multiple workflow runs matched request $requestId." }
        if ($matchingRuns.Count -eq 1) { $run = $matchingRuns[0] }
        elseif ([DateTime]::UtcNow -lt $deadline) { Start-Sleep -Seconds 5 }
    } while (-not $run -and [DateTime]::UtcNow -lt $deadline)
    if (-not $run) { throw "Workflow was dispatched but is not visible yet. Find request $requestId in GitHub Actions." }
    if ($run.headSha -ne $head) { throw "The branch changed during dispatch. Refusing artifacts from $($run.url)." }

    Write-Host "Build: $($run.url)"
    Write-Host 'Approve requests in SignPath if the signing policy requires approval.'
    & gh run watch "$($run.databaseId)" --repo $repository --exit-status --interval 10
    if ($LASTEXITCODE -ne 0) { throw "GitHub build/signing did not succeed. See $($run.url)." }

    $installerName = if ($SelfContained) { 'V-Notch-Setup-SelfContained.exe' } else { 'V-Notch-Setup.exe' }
    $appChecksum = if ($SelfContained) { 'V-Notch-SelfContained.exe.sha256' } else { 'V-Notch.exe.sha256' }
    $tag = "manual-$requestId"
    $artifactName = if ($TestSigning) { "$installerName-$tag" } else { "signed-update-assets-$tag" }
    $downloadDirectory = Join-Path $repoRoot "artifacts/signpath-downloads/$($run.databaseId)"
    Invoke-CheckedCommand gh @('run', 'download', "$($run.databaseId)", '--repo', $repository,
        '--name', $artifactName, '--dir', $downloadDirectory)

    $files = @($installerName, "$installerName.sha256", $appChecksum)
    if (-not $TestSigning) { $files += "$installerName.manifest.json", "$installerName.manifest.sig" }
    foreach ($name in $files) {
        if (-not (Test-Path -LiteralPath (Join-Path $downloadDirectory $name) -PathType Leaf)) {
            throw "Downloaded signing result is missing $name."
        }
    }
    $installerPath = Join-Path $downloadDirectory $installerName
    $checksum = (Get-Content -LiteralPath "$installerPath.sha256" -Raw).Trim()
    $expectedPattern = '^([a-fA-F0-9]{64})\s+' + [regex]::Escape($installerName) + '$'
    if ($checksum -notmatch $expectedPattern) { throw 'Downloaded installer checksum has an unexpected format.' }
    $expectedHash = $Matches[1]
    if ((Get-FileHash -LiteralPath $installerPath -Algorithm SHA256).Hash -ne $expectedHash) {
        throw 'Downloaded installer checksum mismatch.'
    }
    if (-not $TestSigning) {
        & (Join-Path $PSScriptRoot 'Assert-SignPathArtifacts.ps1') -Path @($installerPath)
    }

    # Test certificates must never replace the files used for a public release.
    $destination = Join-Path $repoRoot $(if ($TestSigning) { 'installers/test-signing' } else { 'installers' })
    New-Item -ItemType Directory -Path $destination -Force | Out-Null
    foreach ($name in $files) {
        Copy-Item -LiteralPath (Join-Path $downloadDirectory $name) -Destination (Join-Path $destination $name) -Force
    }
    Write-Host "Ready: $(Join-Path $destination $installerName)"
    if ($TestSigning) { Write-Host 'Test-signed installer only; do not publish it as an official release.' }
} finally {
    Pop-Location
}
