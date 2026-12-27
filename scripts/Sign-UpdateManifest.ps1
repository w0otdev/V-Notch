[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$InstallerPath,
    [string]$Version = '',
    [string]$PrivateKeyPath,
    [string]$PublicKeyPath = (Join-Path $PSScriptRoot '../Security/update-public-key.pem'),
    [switch]$RequireAuthenticode
)
$ErrorActionPreference = 'Stop'
function Get-WorkspaceVersion([string]$CargoTomlPath) {
    $inSection = $false
    foreach ($line in (Get-Content -LiteralPath $CargoTomlPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inSection = ($Matches[1].Trim() -eq 'workspace.package')
            continue
        }
        if ($inSection -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "Could not find [workspace.package] version in $CargoTomlPath."
}

if (-not $Version) {
    $cargoTomlPath = Join-Path $PSScriptRoot '../rust/Cargo.toml'
    $Version = Get-WorkspaceVersion $cargoTomlPath
}
if ($Version -match '^[vV](?=[0-9])') { $Version = $Version.Substring(1) }
if ($PSVersionTable.PSVersion.Major -lt 7) {
    $pwsh = Get-Command pwsh.exe -ErrorAction SilentlyContinue
    if (-not $pwsh) {
        throw 'PowerShell 7 (pwsh) is required for Sign-UpdateManifest.ps1.'
    }
    $pwshArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, '-InstallerPath', $InstallerPath, '-Version', $Version)
    if ($PrivateKeyPath) { $pwshArgs += '-PrivateKeyPath', $PrivateKeyPath }
    if ($PublicKeyPath) { $pwshArgs += '-PublicKeyPath', $PublicKeyPath }
    if ($RequireAuthenticode) { $pwshArgs += '-RequireAuthenticode' }
    & $pwsh.Source @pwshArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Sign-UpdateManifest.ps1 failed with exit code $LASTEXITCODE."
    }
    return
}
$installer = Get-Item -LiteralPath $InstallerPath
if ($installer.Name -cne 'V-Notch-Setup.exe') {
    throw 'Unexpected installer name.'
}
$parsedVersion = $null
$identifier = '(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
$versionPattern = "^(?<core>[0-9]+\.[0-9]+(?:\.[0-9]+){0,2})(?:-$identifier(?:\.$identifier)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?`$"
if ($Version -cnotmatch $versionPattern -or -not [Version]::TryParse($Matches['core'], [ref]$parsedVersion)) {
    throw 'Invalid release version.'
}
if ($installer.Length -le 0 -or $installer.Length -gt 500MB) { throw 'Invalid installer size.' }
if ($RequireAuthenticode) {
    & (Join-Path $PSScriptRoot 'Assert-InstallerSignatures.ps1') -InstallerPath $installer.FullName
}
$repoRoot = Split-Path $PSScriptRoot -Parent
$discoveredKeyPath = @(
    $PrivateKeyPath,
    $env:VNOTCH_UPDATE_SIGNING_KEY_PEM_PATH,
    (Join-Path $repoRoot '..\VNotchReleaseKeys\update-2026-09-private.pem')
) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
$privatePem = if ($PrivateKeyPath) {
    [IO.File]::ReadAllText([IO.Path]::GetFullPath($PrivateKeyPath))
} elseif ($env:VNOTCH_UPDATE_SIGNING_KEY_PEM) {
    $env:VNOTCH_UPDATE_SIGNING_KEY_PEM
} elseif ($env:VNOTCH_UPDATE_SIGNING_PRIVATE_KEY_PEM) {
    $env:VNOTCH_UPDATE_SIGNING_PRIVATE_KEY_PEM
} elseif ($discoveredKeyPath) {
    [IO.File]::ReadAllText([IO.Path]::GetFullPath($discoveredKeyPath))
} else {
    ''
}
if ([string]::IsNullOrWhiteSpace($privatePem)) { throw 'VNOTCH_UPDATE_SIGNING_KEY_PEM is required. Unsigned releases are not published.' }
$utf8NoBom = [Text.UTF8Encoding]::new($false)
$key = [Security.Cryptography.ECDsa]::Create()
$verifier = [Security.Cryptography.ECDsa]::Create()
try {
    $key.ImportFromPem($privatePem)
    $verifier.ImportFromPem([IO.File]::ReadAllText([IO.Path]::GetFullPath($PublicKeyPath)))
    if ($key.KeySize -ne 256 -or $key.ExportSubjectPublicKeyInfoPem() -cne $verifier.ExportSubjectPublicKeyInfoPem()) {
        throw 'Signing key does not match the public key embedded in this build.'
    }
    $hash = (Get-FileHash -LiteralPath $installer.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $manifest = [ordered]@{ SchemaVersion = 1; Version = $Version; InstallerName = $installer.Name; Size = $installer.Length; Sha256 = $hash }
    $bytes = [Text.Encoding]::UTF8.GetBytes(($manifest | ConvertTo-Json -Compress))
    $signature = $key.SignData($bytes, [Security.Cryptography.HashAlgorithmName]::SHA256,
        [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)
    if (-not $verifier.VerifyData($bytes, $signature, [Security.Cryptography.HashAlgorithmName]::SHA256,
        [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation)) { throw 'Signature self-check failed.' }
    [IO.File]::WriteAllBytes($installer.FullName + '.manifest.json', $bytes)
    [IO.File]::WriteAllBytes($installer.FullName + '.manifest.sig', $signature)
    # Keep the original asset contract for clients released before signed manifests.
    [IO.File]::WriteAllText($installer.FullName + '.sha256', "$hash  $($installer.Name)`n", $utf8NoBom)
    if ($installer.Directory -and $installer.Directory.Name -ieq 'installers') {
        $checksumLines = @(
            'V-Notch-Setup.exe.sha256',
            'V-Notch.exe.sha256'
        ) | Sort-Object | ForEach-Object {
            $sidecarPath = Join-Path $installer.DirectoryName $_
            if (Test-Path -LiteralPath $sidecarPath -PathType Leaf) {
                ([IO.File]::ReadAllText($sidecarPath)).TrimEnd("`r", "`n")
            }
        } | Where-Object { $_ }
        if ($checksumLines.Count -gt 0) {
            [IO.File]::WriteAllText((Join-Path $installer.DirectoryName 'checksums.txt'), ($checksumLines -join "`n") + "`n", $utf8NoBom)
        }
    }
    Write-Host "Signed update manifest for $($installer.Name) ($Version)."
} finally {
    $privatePem = $null
    $key.Dispose()
    $verifier.Dispose()
}
