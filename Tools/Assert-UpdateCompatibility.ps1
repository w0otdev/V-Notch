[CmdletBinding()]
param(
    [string]$AssetsDirectory,
    [string[]]$ReleaseVersion,
    [switch]$Prerelease,
    [string]$InstalledVersion,
    [string]$ClientRef,
    [switch]$RunRustTests,
    [switch]$SkipRustTests
)

$ErrorActionPreference = 'Stop'

if ($PSVersionTable.PSVersion.Major -lt 7) {
    $pwsh = Get-Command pwsh.exe -ErrorAction SilentlyContinue
    if (-not $pwsh) {
        throw 'PowerShell 7 (pwsh) is required for Assert-UpdateCompatibility.ps1.'
    }
    $pwshArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath)
    if ($AssetsDirectory) { $pwshArgs += '-AssetsDirectory', $AssetsDirectory }
    if ($ReleaseVersion) { $pwshArgs += '-ReleaseVersion'; $pwshArgs += $ReleaseVersion }
    if ($Prerelease) { $pwshArgs += '-Prerelease' }
    if ($InstalledVersion) { $pwshArgs += '-InstalledVersion', $InstalledVersion }
    if ($ClientRef) { $pwshArgs += '-ClientRef', $ClientRef }
    if ($RunRustTests) { $pwshArgs += '-RunRustTests' }
    if ($SkipRustTests) { $pwshArgs += '-SkipRustTests' }
    & $pwsh.Source @pwshArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Assert-UpdateCompatibility.ps1 failed with exit code $LASTEXITCODE."
    }
    return
}

$repository = Split-Path $PSScriptRoot -Parent
$setupName = 'V-Notch-Setup.exe'
$legacySelfContainedName = 'V-Notch-Setup-SelfContained.exe'
$manifestSuffix = '.manifest.json'
$signatureSuffix = '.manifest.sig'
$maxManifestBytes = 16384
$maxInstallerBytes = 500MB

function Get-WorkspaceVersion([string]$RepoRoot) {
    $cargoToml = Get-Content -LiteralPath (Join-Path $RepoRoot 'rust/Cargo.toml') -Raw
    if ($cargoToml -notmatch '(?ms)^\[workspace\.package\][^\[]*?^\s*version\s*=\s*"([^"]+)"') {
        throw 'Could not read [workspace.package] version from rust/Cargo.toml.'
    }
    return $Matches[1].Trim()
}

function Parse-ReleaseVersion([string]$Raw) {
    if ([string]::IsNullOrWhiteSpace($Raw)) { return $null }
    $value = $Raw.Trim()
    if ($value -cmatch '^[vV](?=[0-9])') { $value = $value.Substring(1) }

    $plusIndex = $value.IndexOf('+')
    if ($plusIndex -ge 0) {
        $meta = $value.Substring($plusIndex + 1)
        if ($meta -cnotmatch '^[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*$') { return $null }
        $value = $value.Substring(0, $plusIndex)
    }

    $prerelease = @()
    $dashIndex = $value.IndexOf('-')
    if ($dashIndex -ge 0) {
        $pre = $value.Substring($dashIndex + 1)
        if ([string]::IsNullOrEmpty($pre)) { return $null }
        foreach ($part in $pre.Split('.')) {
            if ($part -cnotmatch '^[0-9A-Za-z-]+$') { return $null }
            if ($part.Length -gt 1 -and $part.StartsWith('0') -and $part -cmatch '^[0-9]+$') { return $null }
            $prerelease += $part
        }
        $value = $value.Substring(0, $dashIndex)
    }

    $segments = $value.Split('.')
    if ($segments.Count -lt 2 -or $segments.Count -gt 4) { return $null }
    $parts = @(0, 0, 0, 0)
    for ($i = 0; $i -lt $segments.Count; $i++) {
        if ($segments[$i] -cnotmatch '^[0-9]+$') { return $null }
        $parsed = 0
        if (-not [int]::TryParse($segments[$i], [ref]$parsed) -or $parsed -lt 0) { return $null }
        $parts[$i] = $parsed
    }

    return [pscustomobject]@{
        Major = $parts[0]
        Minor = $parts[1]
        Build = $parts[2]
        Revision = $parts[3]
        Prerelease = $prerelease
    }
}

function Compare-ReleaseVersion([string]$Left, [string]$Right) {
    $a = Parse-ReleaseVersion $Left
    $b = Parse-ReleaseVersion $Right
    if ($null -eq $a -or $null -eq $b) {
        throw "Invalid release version comparison: '$Left' vs '$Right'."
    }
    foreach ($field in 'Major', 'Minor', 'Build', 'Revision') {
        if ($a.$field -lt $b.$field) { return -1 }
        if ($a.$field -gt $b.$field) { return 1 }
    }
    $aEmpty = $a.Prerelease.Count -eq 0
    $bEmpty = $b.Prerelease.Count -eq 0
    if ($aEmpty -and $bEmpty) { return 0 }
    if ($aEmpty) { return 1 }
    if ($bEmpty) { return -1 }

    $limit = [Math]::Min($a.Prerelease.Count, $b.Prerelease.Count)
    for ($i = 0; $i -lt $limit; $i++) {
        $pa = $a.Prerelease[$i]
        $pb = $b.Prerelease[$i]
        $aNum = $pa -cmatch '^[0-9]+$'
        $bNum = $pb -cmatch '^[0-9]+$'
        if ($aNum -and $bNum) {
            if ($pa.Length -ne $pb.Length) {
                return [Math]::Sign($pa.Length - $pb.Length)
            }
            $cmp = [StringComparer]::Ordinal.Compare($pa, $pb)
            if ($cmp -ne 0) { return [Math]::Sign($cmp) }
        } elseif ($aNum) {
            return -1
        } elseif ($bNum) {
            return 1
        } else {
            $cmp = [StringComparer]::Ordinal.Compare($pa, $pb)
            if ($cmp -ne 0) { return [Math]::Sign($cmp) }
        }
    }
    return [Math]::Sign($a.Prerelease.Count - $b.Prerelease.Count)
}

function Get-Sha256Hex([byte[]]$Bytes) {
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
}

function Test-SignedManifest {
    param(
        [byte[]]$ManifestBytes,
        [byte[]]$SignatureBytes,
        [string]$PublicKeyPem,
        [string]$ExpectedVersion,
        [string]$ExpectedInstaller,
        [string]$CurrentVersion,
        [byte[]]$InstallerBytes,
        [bool]$AllowPrerelease
    )

    if ($null -eq $ManifestBytes -or $ManifestBytes.Length -le 0 -or $ManifestBytes.Length -gt $maxManifestBytes) {
        throw 'Invalid update manifest payload size.'
    }
    if ($null -eq $SignatureBytes -or $SignatureBytes.Length -ne 64) {
        throw 'Invalid update manifest signature size (expected 64-byte IEEE-P1363 ECDSA P-256 signature).'
    }

    $verifier = [Security.Cryptography.ECDsa]::Create()
    try {
        $verifier.ImportFromPem($PublicKeyPem)
        $validSig = $verifier.VerifyData(
            $ManifestBytes,
            $SignatureBytes,
            [Security.Cryptography.HashAlgorithmName]::SHA256,
            [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
        )
        if (-not $validSig) {
            throw 'Update manifest ECDSA P-256 signature verification failed.'
        }
    } finally {
        $verifier.Dispose()
    }

    $manifestText = [Text.Encoding]::UTF8.GetString($ManifestBytes)
    $manifest = $manifestText | ConvertFrom-Json
    if ($manifest.SchemaVersion -ne 1) {
        throw "Unsupported manifest SchemaVersion: $($manifest.SchemaVersion)."
    }
    if ($manifest.InstallerName -cne $ExpectedInstaller -or $manifest.InstallerName -cne $setupName) {
        throw "Manifest InstallerName '$($manifest.InstallerName)' does not match expected '$ExpectedInstaller'."
    }
    if ([long]$manifest.Size -le 0 -or [long]$manifest.Size -gt $maxInstallerBytes) {
        throw "Manifest installer size is out of bounds: $($manifest.Size)."
    }
    if ($manifest.Sha256 -cnotmatch '^[0-9a-fA-F]{64}$') {
        throw 'Manifest Sha256 is not a valid 64-character hex digest.'
    }
    $parsedManifest = Parse-ReleaseVersion $manifest.Version
    if ($null -eq $parsedManifest) {
        throw "Manifest version is invalid: $($manifest.Version)."
    }
    if (-not $AllowPrerelease -and $parsedManifest.Prerelease.Count -gt 0) {
        throw "Prerelease manifest '$($manifest.Version)' must not be offered on the stable channel."
    }
    if ((Compare-ReleaseVersion $manifest.Version $ExpectedVersion) -ne 0) {
        throw "Manifest version '$($manifest.Version)' does not match requested release '$ExpectedVersion'."
    }
    if ((Compare-ReleaseVersion $manifest.Version $CurrentVersion) -le 0) {
        throw "Manifest version '$($manifest.Version)' is not strictly newer than installed version '$CurrentVersion'."
    }
    if ($null -ne $InstallerBytes) {
        if ($InstallerBytes.LongLength -ne [long]$manifest.Size) {
            throw "Installer byte size ($($InstallerBytes.LongLength)) does not match manifest ($($manifest.Size))."
        }
        $actualHash = Get-Sha256Hex $InstallerBytes
        if ($actualHash -ine $manifest.Sha256) {
            throw 'Installer SHA-256 does not match signed manifest digest.'
        }
    }
    return $manifest
}

function Select-V26ClientAsset([object[]]$ReleaseAssets, [bool]$PrefersLegacyBundled) {
    $preferredOrder = if ($PrefersLegacyBundled) {
        @($legacySelfContainedName, $setupName)
    } else {
        @($setupName)
    }
    foreach ($candidate in $preferredOrder) {
        $installer = $ReleaseAssets | Where-Object { $_.name -ceq $candidate } | Select-Object -First 1
        $manifest = $ReleaseAssets | Where-Object { $_.name -ceq ($candidate + $manifestSuffix) } | Select-Object -First 1
        $signature = $ReleaseAssets | Where-Object { $_.name -ceq ($candidate + $signatureSuffix) } | Select-Object -First 1
        if ($installer -and $manifest -and $signature) {
            return [pscustomobject]@{
                InstallerName = $candidate
                DownloadUrl = $installer.browser_download_url
                ManifestUrl = $manifest.browser_download_url
                SignatureUrl = $signature.browser_download_url
            }
        }
    }
    return $null
}

function Assert-Rejected([scriptblock]$Action, [string]$Label) {
    $rejected = $false
    try {
        & $Action | Out-Null
    } catch {
        $rejected = $true
    }
    if (-not $rejected) {
        throw "Update compatibility check failed to reject scenario: $Label."
    }
}

$installed = if ($InstalledVersion) { $InstalledVersion } else { '1.9.3' }
if ($null -eq (Parse-ReleaseVersion $installed)) {
    throw "Invalid installed release version for the compatibility probe: $installed"
}

# Immutable source of the public 1.9.3 client key, or a requested historical tag.
$legacyCommit = 'bd7590dabd42dcedbd4d4443dee3fca252277f32'
if ($ClientRef) {
    $resolvedClient = & git -C $repository rev-parse --verify "${ClientRef}^{commit}"
    if ($LASTEXITCODE -ne 0) { throw 'Installed updater source ref could not be resolved.' }
    if (-not $InstalledVersion) { throw '-InstalledVersion is required with -ClientRef.' }
    $legacyCommit = $resolvedClient
}

$legacyKeyLines = & git -C $repository show "${legacyCommit}:Security/update-public-key.pem"
if ($LASTEXITCODE -ne 0) {
    throw 'The pinned legacy commit is required to verify update key continuity. Checkout with fetch-depth: 0.'
}
$legacyPem = ($legacyKeyLines -join "`n")
$currentPem = [IO.File]::ReadAllText((Join-Path $repository 'Security/update-public-key.pem'))

$oldKey = [Security.Cryptography.ECDsa]::Create()
$newKey = [Security.Cryptography.ECDsa]::Create()
try {
    $oldKey.ImportFromPem($legacyPem)
    $newKey.ImportFromPem($currentPem)
    if ($oldKey.ExportSubjectPublicKeyInfoPem() -cne $newKey.ExportSubjectPublicKeyInfoPem()) {
        throw 'Update public key changed: installed 1.9.3/2.x clients cannot verify this release.'
    }
} finally {
    $oldKey.Dispose()
    $newKey.Dispose()
}

$versions = if ($ReleaseVersion -and $ReleaseVersion.Count -gt 0) {
    @($ReleaseVersion | Where-Object { $_ })
} else {
    @(Get-WorkspaceVersion $repository)
}

$clientLabel = if ($ClientRef) {
    "installed updater source $ClientRef ($installed)"
} elseif ($InstalledVersion) {
    "installed client ($installed)"
} else {
    '1.9.3'
}

foreach ($rawVersion in $versions) {
    $version = if ($rawVersion -cmatch '^[vV](?=[0-9])') { $rawVersion.Substring(1) } else { $rawVersion }
    $parsedTarget = Parse-ReleaseVersion $version
    if ($null -eq $parsedTarget) {
        throw "Invalid target release version: $rawVersion"
    }
    $targetIsPrerelease = $Prerelease.IsPresent -or ($parsedTarget.Prerelease.Count -gt 0)

    $ephemeralKey = $null
    try {
        if ($AssetsDirectory) {
            $resolvedAssets = (Resolve-Path -LiteralPath $AssetsDirectory).Path
            $installerFile = Join-Path $resolvedAssets $setupName
            $manifestFile = $installerFile + $manifestSuffix
            $sigFile = $installerFile + $signatureSuffix
            $shaFile = $installerFile + '.sha256'
            foreach ($required in @($installerFile, $manifestFile, $sigFile, $shaFile)) {
                if (-not (Test-Path -LiteralPath $required -PathType Leaf)) {
                    throw "Missing release compatibility asset: $required"
                }
            }
            $installerBytes = [IO.File]::ReadAllBytes($installerFile)
            $manifestBytes = [IO.File]::ReadAllBytes($manifestFile)
            $signatureBytes = [IO.File]::ReadAllBytes($sigFile)
            $publicKeyPem = $currentPem
            $expectedSidecar = "$(Get-Sha256Hex $installerBytes)  $setupName"
            $actualSidecar = [IO.File]::ReadAllText($shaFile).Trim()
            if ($actualSidecar -cne $expectedSidecar) {
                throw "Legacy .sha256 sidecar does not match $setupName."
            }
        } else {
            $ephemeralKey = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
            $publicKeyPem = $ephemeralKey.ExportSubjectPublicKeyInfoPem()
            $installerBytes = [Text.Encoding]::UTF8.GetBytes("compatibility payload: $setupName ($version)")
            $manifestObj = [ordered]@{
                SchemaVersion = 1
                Version = $version
                InstallerName = $setupName
                Size = $installerBytes.LongLength
                Sha256 = Get-Sha256Hex $installerBytes
            }
            $manifestBytes = [Text.Encoding]::UTF8.GetBytes(($manifestObj | ConvertTo-Json -Compress))
            $signatureBytes = $ephemeralKey.SignData(
                $manifestBytes,
                [Security.Cryptography.HashAlgorithmName]::SHA256,
                [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
            )
            $sidecarLine = "$(Get-Sha256Hex $installerBytes)  $setupName"
            if ($sidecarLine -cnotmatch "^[0-9a-f]{64}  $([regex]::Escape($setupName))$") {
                throw 'Synthetic legacy .sha256 sidecar format failed validation.'
            }
        }

        # Verify single pure-native V-Notch-Setup.exe satisfies both v2.6 standard
        # and v2.6 self-contained client fallback discovery.
        $baseUrl = "https://github.com/w0otdev/V-Notch/releases/download/v$version/"
        $releaseAssets = @(
            $setupName,
            ($setupName + '.sha256'),
            ($setupName + $manifestSuffix),
            ($setupName + $signatureSuffix)
        ) | ForEach-Object {
            [pscustomobject]@{ name = $_; browser_download_url = $baseUrl + $_ }
        }
        foreach ($prefersLegacyBundled in @($false, $true)) {
            $selected = Select-V26ClientAsset -ReleaseAssets $releaseAssets -PrefersLegacyBundled $prefersLegacyBundled
            if ($null -eq $selected -or $selected.InstallerName -cne $setupName) {
                throw "v2.6 fallback compatibility failed (prefersLegacyBundled=$prefersLegacyBundled) for $version."
            }
        }

        # 1. Valid manifest + signature + installer bytes
        $null = Test-SignedManifest -ManifestBytes $manifestBytes -SignatureBytes $signatureBytes `
            -PublicKeyPem $publicKeyPem -ExpectedVersion $version -ExpectedInstaller $setupName `
            -CurrentVersion $installed -InstallerBytes $installerBytes -AllowPrerelease $targetIsPrerelease

        # 2. Tampered installer bytes must be rejected
        $tamperedInstaller = [byte[]]$installerBytes.Clone()
        $tamperedInstaller[0] = $tamperedInstaller[0] -bxor 1
        Assert-Rejected {
            Test-SignedManifest -ManifestBytes $manifestBytes -SignatureBytes $signatureBytes `
                -PublicKeyPem $publicKeyPem -ExpectedVersion $version -ExpectedInstaller $setupName `
                -CurrentVersion $installed -InstallerBytes $tamperedInstaller -AllowPrerelease $targetIsPrerelease
        } 'tampered-installer'

        # 3. Tampered signature must be rejected before trusting installer bytes
        $badSignature = [byte[]]$signatureBytes.Clone()
        $badSignature[0] = $badSignature[0] -bxor 1
        Assert-Rejected {
            Test-SignedManifest -ManifestBytes $manifestBytes -SignatureBytes $badSignature `
                -PublicKeyPem $publicKeyPem -ExpectedVersion $version -ExpectedInstaller $setupName `
                -CurrentVersion $installed -InstallerBytes $null -AllowPrerelease $targetIsPrerelease
        } 'bad-signature'

        # 4. Missing/truncated signature must be rejected
        Assert-Rejected {
            Test-SignedManifest -ManifestBytes $manifestBytes -SignatureBytes ([byte[]]@()) `
                -PublicKeyPem $publicKeyPem -ExpectedVersion $version -ExpectedInstaller $setupName `
                -CurrentVersion $installed -InstallerBytes $null -AllowPrerelease $targetIsPrerelease
        } 'missing-signature'

        # 5. Stable channel must reject prerelease manifests
        if ($targetIsPrerelease) {
            Assert-Rejected {
                Test-SignedManifest -ManifestBytes $manifestBytes -SignatureBytes $signatureBytes `
                    -PublicKeyPem $publicKeyPem -ExpectedVersion $version -ExpectedInstaller $setupName `
                    -CurrentVersion $installed -InstallerBytes $installerBytes -AllowPrerelease $false
            } 'prerelease-on-stable-channel'
        }

        # 6. Downgrades must be rejected (same or older version than installed)
        if (-not $targetIsPrerelease) {
            $parsedInstalled = Parse-ReleaseVersion $installed
            $olderVersion = if ($parsedInstalled.Build -gt 0) {
                "$($parsedInstalled.Major).$($parsedInstalled.Minor).$($parsedInstalled.Build - 1)"
            } elseif ($parsedInstalled.Minor -gt 0) {
                "$($parsedInstalled.Major).$($parsedInstalled.Minor - 1).999"
            } elseif ($parsedInstalled.Major -gt 0) {
                "$($parsedInstalled.Major - 1).999.999"
            } else {
                $null
            }
            if ($olderVersion) {
                if ((Compare-ReleaseVersion $olderVersion $installed) -ge 0) {
                    throw "Downgrade version check failed: $olderVersion was not strictly older than $installed."
                }
                if ($ephemeralKey) {
                    $olderManifest = [Text.Encoding]::UTF8.GetBytes(([ordered]@{
                        SchemaVersion = 1
                        Version = $olderVersion
                        InstallerName = $setupName
                        Size = $installerBytes.LongLength
                        Sha256 = Get-Sha256Hex $installerBytes
                    } | ConvertTo-Json -Compress))
                    $olderSig = $ephemeralKey.SignData(
                        $olderManifest,
                        [Security.Cryptography.HashAlgorithmName]::SHA256,
                        [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
                    )
                    Assert-Rejected {
                        Test-SignedManifest -ManifestBytes $olderManifest -SignatureBytes $olderSig `
                            -PublicKeyPem $publicKeyPem -ExpectedVersion $olderVersion -ExpectedInstaller $setupName `
                            -CurrentVersion $installed -InstallerBytes $installerBytes -AllowPrerelease $false
                    } "downgrade-to-$olderVersion"
                }
            }
        }

        Write-Host "PASS $clientLabel -> $version : $setupName (ECDSA P-256 manifest, legacy .sha256, v2.6 fallback, tamper & downgrade gates)"
    } finally {
        if ($ephemeralKey) { $ephemeralKey.Dispose() }
    }
}

$shouldRunRustTests = $RunRustTests.IsPresent -or (-not $SkipRustTests.IsPresent)
if ($shouldRunRustTests) {
    $manifestPath = Join-Path $repository 'rust/Cargo.toml'
    & cargo test --manifest-path $manifestPath -p vnotch-core updater::
    if ($LASTEXITCODE -ne 0) {
        throw 'Rust vnotch-core updater:: compatibility tests failed.'
    }
}

if ($AssetsDirectory) {
    Write-Host "Release installer ($setupName) verified for $clientLabel with the pinned production key. Nothing was executed."
} else {
    Write-Host "Protocol checks passed for $clientLabel; pinned production key unchanged. Payloads were synthetic and never executed."
}
