# GitHub runner stages separated by SignPath signing requests.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Publish', 'Package', 'PackageUnsigned', 'Finalize')][string]$Stage,
    [switch]$SelfContained = ($env:BUILD_VARIANT -eq 'self-contained'),
    [switch]$TestSigning = ($env:SIGNING_POLICY -eq 'test-signing'),
    [switch]$LockedRestore,
    [string]$NsisPath = $env:NSIS_MAKENSIS,
    [string]$ReleaseVersion = $env:RELEASE_VERSION,
    [string]$WindowsVersion = $env:WINDOWS_VERSION,
    [string]$InformationalVersion = $env:INFORMATIONAL_VERSION,
    [string]$TestedNativeArtifactDirectory = 'artifacts/native'
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Installer stages must run on GitHub-hosted runners. Use scripts/b.ps1 to request a signed build.'
}

function Assert-ProductMetadata([string]$Path) {
    $version = (Get-Item -LiteralPath $Path).VersionInfo
    if ($version.ProductName -cne 'V-Notch' -or $version.ProductVersion -cne $env:PRODUCT_VERSION -or
        $version.FileVersion -cne $WindowsVersion) {
        throw "Unexpected product or version metadata for $Path."
    }
}

$scriptDir = $PSScriptRoot
$repoRoot = Split-Path $scriptDir -Parent
Push-Location $repoRoot
try {
    $projectVersion = ([xml](Get-Content -LiteralPath 'V-Notch.csproj' -Raw)).Project.PropertyGroup.Version |
        Where-Object { $_ } | Select-Object -First 1
    if ($projectVersion -match '^\d+\.\d+\.\d+$') { $assemblyVersion = "$projectVersion.0" }
    elseif ($projectVersion -match '^\d+\.\d+\.\d+\.\d+$') { $assemblyVersion = $projectVersion }
    else { throw 'V-Notch.csproj Version must have three or four numeric components.' }
    if (-not $ReleaseVersion) { $ReleaseVersion = $projectVersion }
    if ($ReleaseVersion -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+(?:\.[0-9]+)?(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$') {
        throw 'Invalid release version.'
    }
    $installerVersion = if ($WindowsVersion) { $WindowsVersion } else { $assemblyVersion }
    if ($installerVersion -notmatch '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$' -or
        @($installerVersion.Split('.') | Where-Object { [long]$_ -gt 65534 }).Count -gt 0) {
        throw 'Installer version must have four numeric components within Windows version limits.'
    }
    if (-not $InformationalVersion) { $InformationalVersion = $ReleaseVersion }
    if ($InformationalVersion -cne $ReleaseVersion -and
        ($InformationalVersion -cnotmatch '^[0-9A-Za-z.+-]+$' -or -not $InformationalVersion.StartsWith("$ReleaseVersion+", [StringComparison]::Ordinal))) {
        throw 'Informational version must match the release version and optional build metadata.'
    }
    $versionArguments = @(
        "-p:Version=$ReleaseVersion", "-p:AssemblyVersion=$assemblyVersion", "-p:FileVersion=$installerVersion",
        "-p:InformationalVersion=$InformationalVersion", "-p:IncludeSourceRevisionInInformationalVersion=false",
        "-p:PackageManifestVersion=$installerVersion"
    )
    $restoreArguments = @(if ($LockedRestore) { '-p:RestoreLockedMode=true' })
    $publishDir = 'release'
    $payloadNames = @('V-Notch.exe', 'vnotch_rust.dll', 'uninstall.exe')
    $payloadPaths = @($payloadNames | ForEach-Object { Join-Path $publishDir $_ })
    $verifyScript = Join-Path $scriptDir 'Assert-SignPathArtifacts.ps1'

    if ($Stage -eq 'Publish') {
        $publishPath = [IO.Path]::GetFullPath((Join-Path $repoRoot $publishDir))
        if (Test-Path -LiteralPath $publishPath) {
            if ((Resolve-Path -LiteralPath $publishPath).Path -ne (Join-Path $repoRoot 'release')) {
                throw 'Publish cleanup must stay inside the repository release directory.'
            }
            Remove-Item -LiteralPath $publishPath -Recurse -Force
        }
        $nativeArguments = @()
        foreach ($entry in @(@('vnotch_rust.dll', 'VNotchRustArtifactPath'), @('vnotch-uninstall.exe', 'VNotchUninstallArtifactPath'))) {
            $nativePath = [IO.Path]::GetFullPath((Join-Path $TestedNativeArtifactDirectory $entry[0]))
            if (-not (Test-Path -LiteralPath $nativePath -PathType Leaf)) { throw "Missing native artifact: $nativePath" }
            $nativeArguments += "-p:$($entry[1])=$nativePath"
        }
        & (Join-Path $scriptDir 'Build-TranslationRuntime.ps1') -Root $repoRoot
        & dotnet publish V-Notch.csproj -c Release -r win-x64 --self-contained $SelfContained.IsPresent.ToString().ToLowerInvariant() `
            -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=false -p:DebugType=none -p:DebugSymbols=false `
            -nologo -v:q -o $publishDir @restoreArguments @versionArguments @nativeArguments
        if ($LASTEXITCODE -ne 0) { throw 'Application publish failed.' }
        $publishedVersion = (Get-Item -LiteralPath "$publishDir/V-Notch.exe").VersionInfo
        if ($publishedVersion.FileVersion -ne $installerVersion -or $publishedVersion.ProductVersion -cne $InformationalVersion) {
            throw 'Published application version does not match the installer release identity.'
        }
        foreach ($path in $payloadPaths) {
            if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing published file: $path" }
        }
        foreach ($name in @('VNotch.Translation.dll', 'ctranslate2.dll', 'libiomp5md.dll', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll')) {
            if (-not (Test-Path -LiteralPath (Join-Path $publishDir "translation/$name") -PathType Leaf)) {
                throw "Published translation runtime is missing $name."
            }
        }
        & (Join-Path $repoRoot 'Tools/Assert-ModelAssets.ps1') -RootDirectory $publishDir
        return
    }

    if ($Stage -in @('Package', 'Finalize')) {
        if (-not $env:PRODUCT_VERSION -or $env:PRODUCT_VERSION -cnotmatch '^[0-9A-Za-z.+-]+$' -or
            -not $env:PRODUCT_VERSION.StartsWith("$ReleaseVersion+", [StringComparison]::Ordinal)) {
            throw 'The signing product version must match the prepared or published release.'
        }
    }

    if ($Stage -in @('Package', 'PackageUnsigned')) {
        $nsisArguments = @('/V2', '/INPUTCHARSET', 'UTF8', "/DAPP_VERSION_FULL=$installerVersion", "/DAPP_VERSION=$ReleaseVersion")
        if ($SelfContained) { $nsisArguments += '/DSELF_CONTAINED' }
        if ($Stage -eq 'PackageUnsigned') {
            # This setup is retained only in the preparation artifact. Official
            # signing must replace the inner payload before packaging it again.
            foreach ($path in $payloadPaths) {
                if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing prepared payload: $path" }
            }
        } else {
            foreach ($name in $payloadNames) {
                Copy-Item -LiteralPath "artifacts/signed-payload/$name" -Destination (Join-Path $publishDir $name) -Force
            }
            foreach ($path in $payloadPaths) { Assert-ProductMetadata $path }
            & $verifyScript -Path $payloadPaths -TestSigning:$TestSigning
            $nsisArguments += "/DPRODUCT_VERSION=$env:PRODUCT_VERSION"
        }
        if (-not $NsisPath -or -not (Test-Path -LiteralPath $NsisPath -PathType Leaf)) { throw 'A verified NSIS compiler path is required.' }
        New-Item -ItemType Directory -Path installers -Force | Out-Null
        foreach ($sidecar in @('V-Notch-Setup.exe.manifest.json', 'V-Notch-Setup.exe.manifest.sig')) {
            $path = Join-Path 'installers' $sidecar
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Force }
        }
        & $NsisPath @nsisArguments 'V-Notch-Setup.nsi'
        if ($LASTEXITCODE -ne 0) { throw 'NSIS build failed.' }
        if ($Stage -eq 'Package') {
            Assert-ProductMetadata 'installers/V-Notch-Setup.exe'
        }
        if ($Stage -eq 'PackageUnsigned') {
            $out = if ($SelfContained) { 'V-Notch-Setup-SelfContained.exe' } else { 'V-Notch-Setup.exe' }
            New-Item -ItemType Directory -Path artifacts/prepared-release -Force | Out-Null
            $destination = Join-Path 'artifacts/prepared-release' $out
            Move-Item -LiteralPath 'installers/V-Notch-Setup.exe' -Destination $destination -Force
            $hash = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
            Set-Content -LiteralPath "$destination.sha256" -Value "$hash  $out"
            Write-Host "Prepared unsigned setup: $destination. Production signing is still required."
        }
        return
    }

    Copy-Item -LiteralPath 'artifacts/signed-installer/V-Notch-Setup.exe' -Destination 'installers/V-Notch-Setup.exe' -Force
    Assert-ProductMetadata 'installers/V-Notch-Setup.exe'
    & $verifyScript -Path ($payloadPaths + @('installers/V-Notch-Setup.exe')) -InstallerPath 'installers/V-Notch-Setup.exe' -TestSigning:$TestSigning
    $out = if ($SelfContained) { 'V-Notch-Setup-SelfContained.exe' } else { 'V-Notch-Setup.exe' }
    if ($SelfContained) { Move-Item -LiteralPath 'installers/V-Notch-Setup.exe' -Destination "installers/$out" -Force }
    $hash = (Get-FileHash -LiteralPath "installers/$out" -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "installers/$out.sha256" -Value "$hash  $out"
    $appHash = (Get-FileHash -LiteralPath "$publishDir/V-Notch.exe" -Algorithm SHA256).Hash.ToLowerInvariant()
    $appChecksum = if ($SelfContained) { 'V-Notch-SelfContained.exe.sha256' } else { 'V-Notch.exe.sha256' }
    Set-Content -LiteralPath "installers/$appChecksum" -Value "$appHash  V-Notch.exe"
    "name=$out" >> $env:GITHUB_OUTPUT
    "app_checksum=$appChecksum" >> $env:GITHUB_OUTPUT
    $policy = if ($TestSigning) { 'test-signing' } else { 'release-signing' }
    @("## $out", '', "SignPath policy: $policy", '', "SHA-256: $hash") | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY
    if ($TestSigning) {
        'Self-signed test installer only. No update manifests or public release are generated.' | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY
    }
    Write-Host "Signed installer ready: installers/$out"
} finally {
    Pop-Location
}
