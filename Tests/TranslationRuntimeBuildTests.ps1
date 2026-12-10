$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot -Parent
$source = Get-Content -LiteralPath (Join-Path $repository 'scripts/Build-TranslationRuntime.ps1') -Raw
$start = $source.IndexOf('# Resolve native build tools before downloading dependencies.', [StringComparison]::Ordinal)
$end = $source.IndexOf('New-Item -ItemType Directory -Force -Path $cache,$OutputDirectory', [StringComparison]::Ordinal)
if ($start -lt 0 -or $end -le $start) { throw 'Translation runtime prerequisite phase was not found.' }
$preflight = [scriptblock]::Create($source.Substring($start, $end - $start))

# Exercise discovery only; never download dependencies or run a compiler.
& {
    function Test-Path { param($LiteralPath, $PathType) return $false }
    function Get-Command { param($Name, $CommandType, $ErrorAction) return $null }
    $rejected = $false
    try { . $preflight } catch {
        if ($_.Exception.Message -notlike '*Visual Studio 2022 Build Tools*') { throw }
        $rejected = $true
    }
    if (-not $rejected) { throw 'Missing native build tools were not rejected with installation guidance.' }
}

Write-Host 'Translation runtime prerequisite regression passed.'
