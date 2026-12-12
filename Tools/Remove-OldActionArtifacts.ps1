param(
    [string]$Repository = 'w0otdev/V-Notch',
    [switch]$Apply
)

$ErrorActionPreference = 'Stop'
function Read-Pages([string]$Path, [string]$Query) {
    $json = gh api --paginate "repos/$Repository/$Path" --jq $Query
    if ($LASTEXITCODE -ne 0) { throw "Could not read $Path" }
    foreach ($line in $json) { $line | ConvertFrom-Json -Depth 20 }
}

$artifacts = @((Read-Pages 'actions/artifacts?per_page=100' '.artifacts[] | {id,name,expired,size_in_bytes,workflow_run} | @json') |
    Where-Object { $_.workflow_run -and -not $_.expired })
if (-not $artifacts.Count) { return }
$runs = @{}
$activeBranches = @{}
foreach ($run in (Read-Pages 'actions/runs?per_page=100' '.workflow_runs[] | {id,head_branch,workflow_id,event,status,conclusion} | @json')) {
    $runs[[long]$run.id] = $run
    if ($run.status -ne 'completed' -and "$($run.id)" -ne $env:GITHUB_RUN_ID) {
        $activeBranches[$run.head_branch] = $true
    }
}

# Keep the source artifacts and validation runs for the pending 2.6.1 signing.
$pinned = @(48918091098L, 48918094946L, 48919640203L, 48919644947L, 48919647917L)
$latest = @{}
$successful = @{}
$nativePairs = @{}
$candidates = foreach ($artifact in $artifacts | Sort-Object { [long]$_.id } -Descending) {
    $source = $artifact.workflow_run
    $run = $runs[[long]$source.id]
    if (-not $run -or $activeBranches.ContainsKey($run.head_branch)) { continue }
    # CI and signing jobs can download native and release inputs across branches.
    if ($activeBranches.Count -and $artifact.name -match '^(tested-native|prepared-release-|unsigned-)') { continue }
    $scope = "$($source.head_repository_id)/$($run.workflow_id)/$($run.event)/$($source.head_branch)"
    $family = $artifact.name -replace '-manual-[0-9a-f]{32}$', '-manual'
    if ($family -match '^unsigned-(payload|extractor|installer)-') {
        $family = $family -replace '-[0-9]+$', ''
    }
    $key = "$scope/$family"
    $keep = $false
    if (-not $latest.ContainsKey($key)) { $latest[$key] = $true; $keep = $true }
    if ($run.conclusion -eq 'success' -and -not $successful.ContainsKey($key)) {
        $successful[$key] = $true
        $keep = $true
    }
    if ($artifact.name -in 'tested-native','tested-native-hooks') {
        if (-not $nativePairs.ContainsKey($scope)) {
            $names = @($artifacts | Where-Object { $_.workflow_run.id -eq $run.id }).name
            if ('tested-native' -in $names -and 'tested-native-hooks' -in $names) {
                $nativePairs[$scope] = $run.id
            }
        }
        if ($nativePairs[$scope] -eq $run.id) { $keep = $true }
    }
    if (-not $keep -and $run.id -notin $pinned -and $artifact.name -notlike 'prepared-release-*') {
        $artifact
    }
}
$items = @($candidates | Where-Object { $_ })
$bytes = ($items | Measure-Object size_in_bytes -Sum).Sum
Write-Output ("Obsolete artifacts: {0} ({1:N2} GiB)" -f $items.Count, ($bytes / 1GB))
if ($Apply) {
    foreach ($item in $items) {
        gh api --method DELETE "repos/$Repository/actions/artifacts/$($item.id)"
        if ($LASTEXITCODE -ne 0) { throw "Could not delete artifact $($item.id)" }
    }
    Write-Output "Deleted $($items.Count) obsolete artifacts."
}
