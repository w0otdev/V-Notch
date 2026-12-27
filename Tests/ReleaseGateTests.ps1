$ErrorActionPreference = 'Stop'
$repository = Split-Path $PSScriptRoot -Parent
$temporary = Join-Path ([IO.Path]::GetTempPath()) ('vnotch-release-gates-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temporary | Out-Null

function Expect-Failure([scriptblock]$Action, [string]$ExpectedMessage) {
    $failed = $false
    try { & $Action } catch {
        $failed = $true
        if ($_.Exception.Message -notmatch $ExpectedMessage) { throw }
    }
    if (-not $failed) { throw "Release gate accepted invalid input; expected: $ExpectedMessage" }
}

try {
    # Local-only ignored scripts disappear on CI checkout even though invoking
    # them directly succeeds. Validate the literal entrypoints used by CI/release
    # workflows and the local CI runner before doing the expensive checks.
    $sources = @(Get-ChildItem -LiteralPath (Join-Path $repository '.github/workflows') -File |
        Where-Object Extension -in '.yml', '.yaml' | ForEach-Object FullName)
    $sources += Join-Path $repository 'scripts/c.ps1'
    $entrypoints = @(foreach ($source in $sources) {
        [regex]::Matches((Get-Content -LiteralPath $source -Raw), '(?:Tools|Tests|scripts)/[A-Za-z0-9_.-]+\.ps1') |
            ForEach-Object Value
    }) | Sort-Object -Unique
    if ($entrypoints.Count -eq 0) { throw 'No CI script entrypoints found.' }
    foreach ($entrypoint in $entrypoints) {
        if (-not (Test-Path -LiteralPath (Join-Path $repository $entrypoint) -PathType Leaf)) {
            throw "CI entrypoint is missing from the repository: $entrypoint"
        }
        $ignoreStatus = & {
            $PSNativeCommandUseErrorActionPreference = $false
            & git -C $repository check-ignore --no-index --quiet -- $entrypoint
            $LASTEXITCODE
        }
        if ($ignoreStatus -eq 0) { throw "CI entrypoint is ignored by Git and will be missing from a fresh checkout: $entrypoint" }
        if ($ignoreStatus -ne 1) { throw "Could not verify Git ignore rules for CI entrypoint: $entrypoint" }
    }

    # Verify scripts/b.ps1 is syntactically valid and pure-native (no dotnet, csproj, or SelfContained split).
    $buildScript = Join-Path $repository 'scripts/b.ps1'
    $parseErrors = $null
    $buildAst = [Management.Automation.Language.Parser]::ParseFile($buildScript, [ref]$null, [ref]$parseErrors)
    if ($parseErrors.Count -gt 0) {
        throw "scripts/b.ps1 has PowerShell syntax errors: $($parseErrors[0].Message)"
    }
    $buildSource = Get-Content -LiteralPath $buildScript -Raw
    foreach ($forbidden in @('dotnet ', 'V-Notch.csproj', 'vnotch_rust.dll', 'DesktopRuntime.nsh')) {
        if ($buildSource.Contains($forbidden, [StringComparison]::OrdinalIgnoreCase)) {
            throw "scripts/b.ps1 still references legacy artifact '$forbidden'."
        }
    }
    $paramNames = @($buildAst.ParamBlock.Parameters | ForEach-Object { $_.Name.VariablePath.UserPath })
    foreach ($removedParam in @('SelfContained', 'AllVariants', 'LockedRestore')) {
        if ($paramNames -contains $removedParam) {
            throw "scripts/b.ps1 must not expose removed .NET parameter -$removedParam."
        }
    }

    $missingArtifactsDir = Join-Path $temporary 'empty-native-artifacts'
    New-Item -ItemType Directory -Path $missingArtifactsDir | Out-Null
    Expect-Failure { & $buildScript -TestedNativeArtifactDirectory $missingArtifactsDir } 'Tested native application binary is missing'
    Set-Content -LiteralPath (Join-Path $missingArtifactsDir 'V-Notch.exe') -Value 'MZ'
    Expect-Failure { & $buildScript -TestedNativeArtifactDirectory $missingArtifactsDir } 'Tested native uninstaller binary is missing'

    $modelRoot = Join-Path $temporary 'payload'
    $modelDirectory = Join-Path $modelRoot 'Models'
    New-Item -ItemType Directory -Path $modelDirectory | Out-Null
    foreach ($asset in 'yolox_nano.onnx', 'YOLOX-LICENSE.txt', 'model-provenance.json') {
        Copy-Item -LiteralPath (Join-Path $repository "Models/$asset") -Destination $modelDirectory
    }
    $modelScript = Join-Path $repository 'Tools/Assert-ModelAssets.ps1'
    & $modelScript -RootDirectory $modelRoot
    Set-Content -LiteralPath (Join-Path $modelDirectory 'YOLOX-LICENSE.txt') -Value 'Apache License Version 2.0 Megvii'
    Expect-Failure { & $modelScript -RootDirectory $modelRoot } 'complete upstream YOLOX license'
    Copy-Item -LiteralPath (Join-Path $repository 'Models/YOLOX-LICENSE.txt') -Destination $modelDirectory -Force
    Set-Content -LiteralPath (Join-Path $modelDirectory 'yolo11n.onnx') -Value 'unreviewed'
    Expect-Failure { & $modelScript -RootDirectory $modelRoot } 'Only the reviewed'
    Remove-Item -LiteralPath (Join-Path $modelDirectory 'yolo11n.onnx')
    [IO.File]::WriteAllBytes((Join-Path $modelDirectory 'yolox_nano.onnx'), [byte[]](0, 1, 2))
    Expect-Failure { & $modelScript -RootDirectory $modelRoot } 'checksum or length'

    $savedThumbprint = $env:VNOTCH_CODE_SIGNING_THUMBPRINT
    $savedPfxPath = $env:VNOTCH_CODE_SIGNING_PFX_PATH
    try {
        $env:VNOTCH_CODE_SIGNING_THUMBPRINT = $null
        $env:VNOTCH_CODE_SIGNING_PFX_PATH = $null
        Expect-Failure { & $buildScript -RequireAuthenticode } 'thumbprint is required'
        $env:VNOTCH_CODE_SIGNING_THUMBPRINT = '00 ' * 20
        Expect-Failure { & $buildScript } 'configured release certificate was not found'
        Expect-Failure { & $buildScript -CertificateThumbprint 'invalid' } '40 hexadecimal characters'
    } finally {
        $env:VNOTCH_CODE_SIGNING_THUMBPRINT = $savedThumbprint
        $env:VNOTCH_CODE_SIGNING_PFX_PATH = $savedPfxPath
    }

    $signDirectory = Join-Path $temporary 'manifest-signing'
    New-Item -ItemType Directory -Path $signDirectory | Out-Null
    $privateKeyFile = Join-Path $signDirectory 'test-private.pem'
    $publicKeyFile = Join-Path $signDirectory 'test-public.pem'
    if ($PSVersionTable.PSVersion.Major -ge 7) {
        $testKey = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
        try {
            [IO.File]::WriteAllText($privateKeyFile, $testKey.ExportPkcs8PrivateKeyPem())
            [IO.File]::WriteAllText($publicKeyFile, $testKey.ExportSubjectPublicKeyInfoPem())
        } finally {
            $testKey.Dispose()
        }
    } else {
        $pwsh = Get-Command pwsh.exe -ErrorAction Stop
        & $pwsh.Source -NoProfile -Command "
            `$k = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
            try {
                [IO.File]::WriteAllText('$privateKeyFile', `$k.ExportPkcs8PrivateKeyPem())
                [IO.File]::WriteAllText('$publicKeyFile', `$k.ExportSubjectPublicKeyInfoPem())
            } finally { `$k.Dispose() }
        "
        if ($LASTEXITCODE -ne 0) { throw 'Failed to generate temporary ECDSA test keys via pwsh.' }
    }

    $signScript = Join-Path $repository 'scripts/Sign-UpdateManifest.ps1'
    $dummyInstaller = Join-Path $signDirectory 'V-Notch-Setup.exe'
    [IO.File]::WriteAllBytes($dummyInstaller, [Text.Encoding]::ASCII.GetBytes('MZ-V-Notch-Setup.exe'))
    & $signScript -InstallerPath $dummyInstaller -Version '2.7.0' -PrivateKeyPath $privateKeyFile -PublicKeyPath $publicKeyFile | Out-Null
    $sidecarText = [IO.File]::ReadAllText("$dummyInstaller.sha256")
    if (-not $sidecarText.EndsWith("`n")) {
        throw 'Expected .sha256 sidecar for V-Notch-Setup.exe to end with a trailing newline.'
    }
    $sigBytes = [IO.File]::ReadAllBytes("$dummyInstaller.manifest.sig")
    if ($sigBytes.Length -ne 64) {
        throw "Expected 64-byte IEEE-P1363 signature, got $($sigBytes.Length) bytes."
    }

    # Legacy SelfContained installer variant must be rejected in pure-native 2.7+.
    $legacyInstaller = Join-Path $signDirectory 'V-Notch-Setup-SelfContained.exe'
    [IO.File]::WriteAllBytes($legacyInstaller, [Text.Encoding]::ASCII.GetBytes('MZ-legacy'))
    Expect-Failure {
        & $signScript -InstallerPath $legacyInstaller -Version '2.7.0' -PrivateKeyPath $privateKeyFile -PublicKeyPath $publicKeyFile
    } 'Unexpected installer name'

    # Manifest versions must follow the requested release identity and write installers/checksums.txt.
    & {
        $ReleaseVersion = '2.7.1-beta'
        $probeInstallers = Join-Path $signDirectory 'installers'
        New-Item -ItemType Directory -Path $probeInstallers | Out-Null
        Copy-Item -LiteralPath $dummyInstaller -Destination $probeInstallers
        Push-Location $signDirectory
        try {
            $signParams = @{
                InstallerPath = 'installers/V-Notch-Setup.exe'
                Version = $ReleaseVersion
                PrivateKeyPath = $privateKeyFile
                PublicKeyPath = $publicKeyFile
            }
            & $signScript @signParams | Out-Null
            $manifest = Get-Content -LiteralPath ($signParams.InstallerPath + '.manifest.json') -Raw | ConvertFrom-Json
            if ($manifest.Version -cne $ReleaseVersion) {
                throw "Build signed manifest version '$($manifest.Version)' instead of requested release '$ReleaseVersion'."
            }
            $checksumsPath = Join-Path $probeInstallers 'checksums.txt'
            if (-not (Test-Path -LiteralPath $checksumsPath -PathType Leaf)) {
                throw 'Sign-UpdateManifest.ps1 did not write installers/checksums.txt.'
            }
            if ((Get-Content -LiteralPath $checksumsPath).Count -ne 1) {
                throw 'Single pure-native installer must produce 1 line in installers/checksums.txt.'
            }
        } finally { Pop-Location }
    }

    & (Join-Path $repository 'Tools/Assert-UpdateCompatibility.ps1') -SkipRustTests
    & (Join-Path $repository 'Tests/DesktopGateTests.ps1')
    & (Join-Path $repository 'Tests/DevRunnerTests.ps1')
    Write-Host 'Release gates passed: CI entrypoints, pure-native build/signing gates, model allowlist/hash/license, ECDSA manifest signing, update compatibility, desktop gate, dev runner process scope.'
} finally {
    $resolved = [IO.Path]::GetFullPath($temporary)
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    if (-not $resolved.StartsWith($tempRoot, [StringComparison]::OrdinalIgnoreCase) -or
        [IO.Path]::GetFileName($resolved) -notlike 'vnotch-release-gates-*') { throw 'Unsafe temporary cleanup path.' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
