[CmdletBinding()]
param(
    [string]$PinPath = (Join-Path $PSScriptRoot 'TranslationRuntime/sentencepiece.json'),
    [string]$CMakeListsPath = (Join-Path $PSScriptRoot 'TranslationRuntime/CMakeLists.txt'),
    [string]$BuildScriptPath = (Join-Path (Split-Path $PSScriptRoot -Parent) 'scripts/Build-TranslationRuntime.ps1')
)

$ErrorActionPreference = 'Stop'

function Test-OsvPackage([string]$Label, [string]$Ecosystem, [string]$Name, [string]$Version) {
    $query = @{ package = @{ ecosystem = $Ecosystem; name = $Name }; version = $Version }
    $result = Invoke-RestMethod -Uri 'https://api.osv.dev/v1/query' -Method Post -ContentType 'application/json' -Body ($query | ConvertTo-Json) -TimeoutSec 60
    if ($result -isnot [pscustomobject]) { throw "Invalid OSV response for $Label ($Ecosystem/$Name $Version)." }
    foreach ($vulnerability in $result.vulns) {
        throw "$Label $($Version) ($Ecosystem/$Name): https://osv.dev/vulnerability/$($vulnerability.id) ($($vulnerability.aliases -join ', '))"
    }
    Write-Host "OSV reported no known advisories for $Label $Version ($Ecosystem)."
}

$pin = Get-Content -Raw -LiteralPath $PinPath | ConvertFrom-Json
if ($pin.version -notmatch '^\d+\.\d+\.\d+$' -or $pin.sha256 -notmatch '^[a-f0-9]{64}$') {
    throw 'Invalid SentencePiece source pin.'
}

$cmakeText = Get-Content -Raw -LiteralPath $CMakeListsPath
$buildText = Get-Content -Raw -LiteralPath $BuildScriptPath

if ($buildText -notmatch 'CTranslate2/archive/refs/tags/v(\d+\.\d+\.\d+)\.zip') {
    throw 'Could not extract pinned CTranslate2 version from Build-TranslationRuntime.ps1.'
}
$ctranslate2Version = $Matches[1]

if ($cmakeText -notmatch 'abseil/abseil-cpp/archive/refs/tags/(\d+\.\d+(?:\.\d+)?)\.zip') {
    throw 'Could not extract pinned abseil-cpp version from CMakeLists.txt.'
}
$abseilVersion = $Matches[1]

if ($cmakeText -notmatch 'protocolbuffers/protobuf/archive/refs/tags/v(\d+\.\d+(?:\.\d+)?)\.zip') {
    throw 'Could not extract pinned protobuf version from CMakeLists.txt.'
}
$protobufVersion = $Matches[1]

if ($cmakeText -notmatch 'google/flatbuffers/archive/refs/tags/v(\d+\.\d+\.\d+)(?:-[^/\s)]+)?\.zip') {
    throw 'Could not extract pinned flatbuffers version from CMakeLists.txt.'
}
$flatbuffersVersion = $Matches[1]

# OSV records SentencePiece (including CVE-2026-1260) and CTranslate2 under PyPI,
# and tracks C++ upstream dependencies (abseil-cpp, protobuf, flatbuffers) under OSS-Fuzz.
Test-OsvPackage 'SentencePiece' 'PyPI' 'sentencepiece' $pin.version
Test-OsvPackage 'CTranslate2' 'PyPI' 'ctranslate2' $ctranslate2Version
Test-OsvPackage 'abseil-cpp' 'OSS-Fuzz' 'abseil-cpp' $abseilVersion
Test-OsvPackage 'protobuf' 'OSS-Fuzz' 'protobuf' $protobufVersion
Test-OsvPackage 'flatbuffers' 'OSS-Fuzz' 'flatbuffers' $flatbuffersVersion
Test-OsvPackage 'flatbuffers' 'PyPI' 'flatbuffers' $flatbuffersVersion
