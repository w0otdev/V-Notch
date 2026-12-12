$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot -Parent
$verifyScript = Join-Path $repository 'scripts/Assert-SignPathArtifacts.ps1'

function Expect-Rejection([scriptblock]$Action, [string]$Message) {
    try { & $Action } catch {
        if ($_.Exception.Message -notmatch $Message) { throw }
        return
    }
    throw "Signing gate accepted invalid input; expected $Message."
}

# Substitute signature results, never certificates or the machine's trust store.
function Get-AuthenticodeSignature {
    param([string]$LiteralPath)
    if (-not $signatures.ContainsKey($LiteralPath)) { throw "Missing fixture: $LiteralPath" }
    [pscustomobject]$signatures[$LiteralPath]
}

$valid = @{
    SignatureType = 'Authenticode'
    Status = 'Valid'
    SignerCertificate = [pscustomobject]@{ Thumbprint = 'A' * 40 }
    TimeStamperCertificate = [pscustomobject]@{ Thumbprint = 'B' * 40 }
}
$signatures = @{ 'app.exe' = $valid.Clone(); 'native.dll' = $valid.Clone() }
& $verifyScript -Path @('app.exe', 'native.dll')
foreach ($status in @('NotSigned', 'HashMismatch', 'NotTrusted', 'UnknownError')) {
    $signatures['native.dll'] = $valid.Clone()
    $signatures['native.dll'].Status = $status
    Expect-Rejection { & $verifyScript -Path @('app.exe', 'native.dll') } 'Invalid, untimestamped or unexpected'
}
$signatures['native.dll'] = $valid.Clone()
$signatures['native.dll'].SignerCertificate = [pscustomobject]@{ Thumbprint = 'C' * 40 }
Expect-Rejection { & $verifyScript -Path @('app.exe', 'native.dll') } 'unexpected'
$signatures['native.dll'] = $valid.Clone()
$signatures['native.dll'].TimeStamperCertificate = $null
Expect-Rejection { & $verifyScript -Path @('app.exe', 'native.dll') } 'untimestamped'
$signatures['app.exe'].SignerCertificate = $null
Expect-Rejection { & $verifyScript -Path @('app.exe') } 'Missing Authenticode'

$savedActions = $env:GITHUB_ACTIONS
try {
    $env:GITHUB_ACTIONS = $null
    Expect-Rejection { & $verifyScript -Path @('app.exe') -TestSigning } 'only on a GitHub-hosted'
} finally { $env:GITHUB_ACTIONS = $savedActions }

# A local dirty tree or remote branch mismatch must never dispatch a workflow.
$scenario = 'dirty'
function git {
    $global:LASTEXITCODE = 0
    switch ($args[0]) {
        'status' { if ($scenario -eq 'dirty') { ' M App.xaml.cs' } }
        'symbolic-ref' { 'main' }
        'rev-parse' { 'a' * 40 }
        default { throw "Unexpected git command: $($args[0])" }
    }
}
function gh {
    $global:LASTEXITCODE = 0
    switch ($args[0]) {
        'repo' { 'owner/project' }
        'api' { 'b' * 40 }
        default { throw 'A rejected local build must not dispatch or download a workflow.' }
    }
}
$builder = Join-Path $repository 'scripts/b.ps1'
Expect-Rejection { & $builder } 'uncommitted local files'
$scenario = 'remote-mismatch'
Expect-Rejection { & $builder } 'does not match local HEAD'
Write-Host 'SignPath signature and local dispatch gates passed.'
