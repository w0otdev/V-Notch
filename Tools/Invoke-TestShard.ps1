[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateRange(0, 63)][int]$ShardIndex,
    [Parameter(Mandatory)][ValidateRange(1, 64)][int]$TotalShards,
    [string]$ManifestPath = 'rust/Cargo.toml',
    [string]$Package = '',
    [string]$ResultsDirectory = 'artifacts/test-shards',
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

if ($ShardIndex -ge $TotalShards) {
    throw "ShardIndex ($ShardIndex) must be less than TotalShards ($TotalShards)."
}

$repoRoot = Split-Path $PSScriptRoot -Parent
$resolvedManifest = if ([IO.Path]::IsPathRooted($ManifestPath)) { $ManifestPath } else { Join-Path $repoRoot $ManifestPath }
if (-not (Test-Path -LiteralPath $resolvedManifest -PathType Leaf)) {
    throw "Cargo manifest not found: $resolvedManifest"
}

$scopeArgs = @('--manifest-path', $resolvedManifest)
if (-not [string]::IsNullOrWhiteSpace($Package)) {
    $scopeArgs += @('-p', $Package)
} else {
    $scopeArgs += '--workspace'
}

$rawList = @(& cargo test @scopeArgs -- --list --format=terse)
if ($LASTEXITCODE -ne 0) {
    throw "Failed to enumerate Rust tests from '$resolvedManifest'."
}

$discoveredTests = @(foreach ($line in $rawList) {
    $trimmed = "$line".Trim()
    if ($trimmed -match '^(.+):\s+test$') {
        $Matches[1].Trim()
    }
}) | Sort-Object -Unique

if ($discoveredTests.Count -eq 0) {
    throw "No Rust tests were discovered from '$resolvedManifest'."
}

# Group by module path so all tests in a module stay on one deterministic shard,
# regardless of discovered test count changes in another module.
$moduleTests = [System.Collections.Generic.Dictionary[string, System.Collections.Generic.List[string]]]::new([StringComparer]::Ordinal)
foreach ($testName in $discoveredTests) {
    $sepIndex = $testName.LastIndexOf('::', [StringComparison]::Ordinal)
    $moduleName = if ($sepIndex -gt 0) { $testName.Substring(0, $sepIndex) } else { $testName }
    if (-not $moduleTests.ContainsKey($moduleName)) {
        $moduleTests[$moduleName] = [System.Collections.Generic.List[string]]::new()
    }
    $moduleTests[$moduleName].Add($testName)
}

$selectedModules = [System.Collections.Generic.List[string]]::new()
$selectedTests = [System.Collections.Generic.List[string]]::new()
$sha256 = [System.Security.Cryptography.SHA256]::Create()
try {
    foreach ($moduleName in ($moduleTests.Keys | Sort-Object)) {
        $hash = $sha256.ComputeHash([Text.Encoding]::UTF8.GetBytes($moduleName))
        $owner = [BitConverter]::ToUInt32($hash, 0) % $TotalShards
        if ($owner -eq $ShardIndex) {
            $selectedModules.Add($moduleName)
            foreach ($t in $moduleTests[$moduleName]) {
                $selectedTests.Add($t)
            }
        }
    }
} finally {
    $sha256.Dispose()
}

Write-Host ("Shard {0}/{1}: {2} test module(s), {3} test(s) (of {4} total)." -f `
    ($ShardIndex + 1), $TotalShards, $selectedModules.Count, $selectedTests.Count, $discoveredTests.Count)

$resolvedResults = [IO.Path]::GetFullPath($(if ([IO.Path]::IsPathRooted($ResultsDirectory)) { $ResultsDirectory } else { Join-Path $repoRoot $ResultsDirectory }))
New-Item -ItemType Directory -Path $resolvedResults -Force | Out-Null
$planPath = Join-Path $resolvedResults "shard-$ShardIndex.json"
[ordered]@{
    shardIndex = $ShardIndex
    totalShards = $TotalShards
    modules = @($selectedModules)
    tests = @($selectedTests)
} | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $planPath -Encoding utf8

if ($selectedTests.Count -eq 0) {
    Write-Host 'No test modules assigned to this shard.'
    exit 0
}

if ($DryRun) {
    Write-Host "Shard plan written to $planPath"
    exit 0
}

& cargo test @scopeArgs -- --exact @($selectedTests)
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}
