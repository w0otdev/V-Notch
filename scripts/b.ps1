# Build V-Notch Installer
# Builds the pure-native Rust Release binaries (V-Notch.exe & uninstall.exe), stages runtime
# assets into release/, signs binaries with a personal certificate when configured, creates the
# NSIS installer (installers\V-Notch-Setup.exe), writes SHA-256 checksums, and signs the ECDSA
# update manifest when the private key is available.
[Diagnostics.CodeAnalysis.SuppressMessageAttribute('PSAvoidUsingPlainTextForPassword', 'CertificatePassword')]
param(
    [string]$NsisPath = '',
    [string]$ReleaseVersion = '',
    [string]$WindowsVersion = '',
    [string]$InformationalVersion = '',
    [string]$TestedNativeArtifactDirectory = '',
    [string]$CertificatePath = '',
    [string]$CertificatePassword = '',
    [string]$CertificateThumbprint = '',
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$RequireAuthenticode,
    [switch]$RequireUpdateManifest
)

$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -ge 7) {
    $PSNativeCommandUseErrorActionPreference = $false
}
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

function Invoke-CapturedNative([scriptblock]$Command) {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $Command 2>&1
    } finally {
        $ErrorActionPreference = $prev
    }
}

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

$utf8NoBom = [Text.UTF8Encoding]::new($false)
$scriptDir = $PSScriptRoot
if (-not $scriptDir) { $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition }
$repoRoot = Split-Path $scriptDir -Parent

# Use the configured personal certificate by default; an explicit PFX selects its own signer.
if (-not $PSBoundParameters.ContainsKey('CertificateThumbprint') -and -not $CertificatePath) {
    $CertificateThumbprint = $env:VNOTCH_CODE_SIGNING_THUMBPRINT
}
if (-not $CertificateThumbprint -and -not $CertificatePath -and $env:VNOTCH_CODE_SIGNING_PFX_PATH) {
    $CertificatePath = $env:VNOTCH_CODE_SIGNING_PFX_PATH
    if (-not $PSBoundParameters.ContainsKey('CertificatePassword') -and $env:VNOTCH_CODE_SIGNING_PASSWORD) {
        $CertificatePassword = $env:VNOTCH_CODE_SIGNING_PASSWORD
    }
}
if ($CertificateThumbprint) {
    $CertificateThumbprint = $CertificateThumbprint -replace '\s', ''
    if ($CertificateThumbprint -notmatch '^[0-9A-Fa-f]{40}$') {
        throw 'The release certificate thumbprint must contain 40 hexadecimal characters.'
    }
    if (-not (Test-Path -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint")) {
        throw 'The configured release certificate was not found in the current user Personal store (Cert:\CurrentUser\My).'
    }
}
if ($CertificatePath -and -not (Test-Path -LiteralPath $CertificatePath -PathType Leaf)) {
    throw "Certificate file was not found: $CertificatePath"
}
if ($RequireAuthenticode -and -not ($CertificateThumbprint -or $CertificatePath)) {
    throw 'A trusted certificate thumbprint is required for a public release.'
}

$appBinary = ''
$uninstallBinary = ''
if ($TestedNativeArtifactDirectory) {
    $appBinary = [IO.Path]::GetFullPath((Join-Path $TestedNativeArtifactDirectory 'V-Notch.exe'))
    if (-not (Test-Path -LiteralPath $appBinary -PathType Leaf)) {
        throw "Tested native application binary is missing: $appBinary"
    }
    $uninstallBinary = [IO.Path]::GetFullPath((Join-Path $TestedNativeArtifactDirectory 'vnotch-uninstall.exe'))
    if (-not (Test-Path -LiteralPath $uninstallBinary -PathType Leaf)) {
        throw "Tested native uninstaller binary is missing: $uninstallBinary"
    }
}

& (Join-Path $scriptDir 'Build-TranslationRuntime.ps1') -Root $repoRoot

# Runtime Unicode Box-Drawing & Status Glyphs (7-bit ASCII source safe for PS 5.1 & PS 7)
$gTopLeft = [char]0x256D
$gBotLeft = [char]0x2570
$gVert    = [char]0x2502
$gBranch  = [char]0x251C
$gHoriz   = [char]0x2500
$gDiamond = [char]0x25C6
$gCheck   = [char]0x2714
$gCross   = [char]0x2716
$gWarn    = [char]0x25B2
$gArrow   = [char]0x25B8
$lineRule = ([string]$gHoriz) * 56

function Write-TreeStep([string]$Tag, [string]$Title) {
    Write-Host "  $gBranch$gHoriz " -ForegroundColor DarkCyan -NoNewline
    Write-Host "[$Tag] " -ForegroundColor Cyan -NoNewline
    Write-Host $Title -ForegroundColor White
}

function Write-TreeItem([string]$Message, [string]$State = "Info") {
    switch ($State) {
        "Info"    { $sym = $gArrow; $sCol = "DarkCyan"; $tCol = "Gray" }
        "Success" { $sym = $gCheck; $sCol = "Green";    $tCol = "Gray" }
        "Warn"    { $sym = $gWarn;  $sCol = "Yellow";   $tCol = "Yellow" }
        "Error"   { $sym = $gCross; $sCol = "Red";      $tCol = "Red" }
    }
    Write-Host "  $gVert     " -ForegroundColor DarkCyan -NoNewline
    Write-Host "$sym " -ForegroundColor $sCol -NoNewline
    Write-Host $Message -ForegroundColor $tCol
}

function Write-TreeSpacer {
    Write-Host "  $gVert" -ForegroundColor DarkCyan
}

$totalSw = [System.Diagnostics.Stopwatch]::StartNew()

Push-Location $repoRoot
try {

$cargoTomlPath = Join-Path $repoRoot 'rust\Cargo.toml'
$projectVersion = Get-WorkspaceVersion $cargoTomlPath
if (-not $ReleaseVersion) { $ReleaseVersion = $projectVersion }
if ($ReleaseVersion -match '^[vV](?=[0-9])') { $ReleaseVersion = $ReleaseVersion.Substring(1) }
if ($ReleaseVersion -cnotmatch '^[0-9]+\.[0-9]+(?:\.[0-9]+){0,2}(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$') {
    throw 'Invalid release version.'
}
$versionCore = ($ReleaseVersion -split '-', 2)[0]
if ($WindowsVersion) {
    $installerVersion = $WindowsVersion
} elseif ($versionCore -match '^\d+\.\d+$') {
    $installerVersion = "$versionCore.0.0"
} elseif ($versionCore -match '^\d+\.\d+\.\d+$') {
    $installerVersion = "$versionCore.0"
} elseif ($versionCore -match '^\d+\.\d+\.\d+\.\d+$') {
    $installerVersion = $versionCore
} else {
    throw 'Release version must use major.minor, major.minor.patch or major.minor.patch.revision format.'
}
if ($installerVersion -notmatch '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$' -or
    @($installerVersion.Split('.') | Where-Object { [long]$_ -gt 65534 }).Count -gt 0) {
    throw 'Installer version must have four numeric components within Windows version limits.'
}
if (-not $InformationalVersion) { $InformationalVersion = $ReleaseVersion }
if ($InformationalVersion -cne $ReleaseVersion -and
    ($InformationalVersion -cnotmatch '^[0-9A-Za-z.+-]+$' -or -not $InformationalVersion.StartsWith("$ReleaseVersion+", [StringComparison]::Ordinal))) {
    throw 'Informational version must match the release version and optional build metadata.'
}

$modeText  = "Pure Native (Rust win-x64)"
$modeColor = "Green"

Write-Host ""
Write-Host "  $gTopLeft$lineRule" -ForegroundColor DarkCyan
Write-Host "  $gVert  " -ForegroundColor DarkCyan -NoNewline
Write-Host "$gDiamond V-NOTCH INSTALLER BUILDER " -ForegroundColor Cyan -NoNewline
Write-Host "v$ReleaseVersion" -ForegroundColor DarkGray -NoNewline
Write-Host "  $gVert  " -ForegroundColor DarkGray -NoNewline
Write-Host $modeText -ForegroundColor $modeColor
Write-Host "  $gVert" -ForegroundColor DarkCyan

$publishDir = "release"
$installerName = 'V-Notch-Setup.exe'
$installerPath = Join-Path 'installers' $installerName
$hasSigningIdentity = [bool]($CertificateThumbprint -or $CertificatePath)

# Step 1: Clean previous staging & build Rust release binaries (unless prebuilt)
Write-TreeStep "1/4" "Prepare Release Directory & Rust Native"
if (Test-Path $publishDir) {
    $resolvedPublish = (Resolve-Path -LiteralPath $publishDir).Path
    $expectedPublish = [IO.Path]::GetFullPath((Join-Path $repoRoot 'release'))
    if ($resolvedPublish -ne $expectedPublish) { throw 'Publish cleanup must stay inside this repository release directory.' }
    Remove-Item -LiteralPath $resolvedPublish -Recurse -Force
    Write-TreeItem "Cleaned previous '$publishDir' directory." -State "Success"
} else {
    Write-TreeItem "No previous '$publishDir' directory found." -State "Info"
}

if (-not $TestedNativeArtifactDirectory) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-TreeItem "'cargo' is not on PATH; cannot build Rust release binaries." -State "Error"
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit 1
    }
    $rustRoot = Join-Path $repoRoot 'rust'
    & (Join-Path $PSScriptRoot 'Trim-RustTarget.ps1') -PreferredProfile release
    $rustSw = [System.Diagnostics.Stopwatch]::StartNew()
    $prevFileVersion = [Environment]::GetEnvironmentVariable('VNOTCH_FILE_VERSION', 'Process')
    $prevProductVersion = [Environment]::GetEnvironmentVariable('VNOTCH_PRODUCT_VERSION', 'Process')
    Push-Location -LiteralPath $rustRoot
    try {
        $env:VNOTCH_FILE_VERSION = $installerVersion
        $env:VNOTCH_PRODUCT_VERSION = $InformationalVersion
        $rustOut = Invoke-CapturedNative { & cargo build --release -p vnotch-app -p vnotch-uninstall }
        $rustExit = $LASTEXITCODE
    } finally {
        [Environment]::SetEnvironmentVariable('VNOTCH_FILE_VERSION', $prevFileVersion, 'Process')
        [Environment]::SetEnvironmentVariable('VNOTCH_PRODUCT_VERSION', $prevProductVersion, 'Process')
        Pop-Location
    }
    $rustSw.Stop()
    if ($rustExit -ne 0) {
        foreach ($l in @($rustOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) {
            Write-TreeItem $l.Trim() -State "Error"
        }
        Write-TreeItem ("Rust release build failed in {0:N1}s!" -f $rustSw.Elapsed.TotalSeconds) -State "Error"
        Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
        exit $rustExit
    }
    $rustReleaseDir = Join-Path $rustRoot 'target\release'
    $rustTripleReleaseDir = Join-Path $rustRoot 'target\x86_64-pc-windows-msvc\release'
    foreach ($artifact in @('V-Notch.exe', 'vnotch-uninstall.exe')) {
        $dst = Join-Path $rustReleaseDir $artifact
        $src = Join-Path $rustTripleReleaseDir $artifact
        if ([IO.File]::Exists($src) -and
            ((-not [IO.File]::Exists($dst)) -or ([IO.File]::GetLastWriteTimeUtc($src).Ticks -gt [IO.File]::GetLastWriteTimeUtc($dst).Ticks))) {
            if (-not (Test-Path -LiteralPath $rustReleaseDir)) {
                $null = New-Item -ItemType Directory -Path $rustReleaseDir -Force
            }
            [IO.File]::Copy($src, $dst, $true)
        }
        if (-not [IO.File]::Exists($dst)) {
            throw "Rust release artifact is missing after cargo build: $dst"
        }
    }
    $appBinary = Join-Path $rustReleaseDir 'V-Notch.exe'
    $uninstallBinary = Join-Path $rustReleaseDir 'vnotch-uninstall.exe'
    Write-TreeItem ("Built Rust release binaries (V-Notch.exe & vnotch-uninstall.exe) in {0:N1}s." -f $rustSw.Elapsed.TotalSeconds) -State "Success"
} else {
    Write-TreeItem "Using prebuilt tested Rust binaries from '$TestedNativeArtifactDirectory'." -State "Info"
}

# Step 2: Stage full release payload & sign payload binaries
Write-TreeSpacer
Write-TreeStep "2/4" "Stage Release Payload & Verify Assets"
$pubSw = [System.Diagnostics.Stopwatch]::StartNew()
& (Join-Path $scriptDir 'Stage-ReleasePayload.ps1') `
    -Root $repoRoot `
    -OutputDirectory (Join-Path $repoRoot $publishDir) `
    -AppExecutablePath $appBinary `
    -UninstallExecutablePath $uninstallBinary
$pubSw.Stop()

$publishedVersion = (Get-Item "$publishDir\V-Notch.exe").VersionInfo
$exeVersion = $publishedVersion.FileVersion
if ($exeVersion -ne $installerVersion -or $publishedVersion.ProductVersion -cne $InformationalVersion) {
    throw "Published application version ($exeVersion / $($publishedVersion.ProductVersion)) does not match the installer release identity ($installerVersion / $InformationalVersion)."
}
if (-not (Test-Path -LiteralPath "$publishDir\uninstall.exe")) {
    throw 'Staged uninstall.exe is missing from the release output directory.'
}
foreach ($name in @('VNotch.Translation.dll', 'ctranslate2.dll', 'libiomp5md.dll', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll')) {
    if (-not (Test-Path -LiteralPath (Join-Path $publishDir "translation/$name") -PathType Leaf)) {
        throw "Staged translation runtime is missing $name."
    }
}
$appExeHash = (Get-FileHash -Algorithm SHA256 "$publishDir\V-Notch.exe").Hash.ToLowerInvariant()
[IO.File]::WriteAllText((Join-Path $repoRoot "$publishDir\V-Notch.exe.sha256"), "$appExeHash  V-Notch.exe`n", $utf8NoBom)
Write-TreeItem ("Staged V-Notch.exe, uninstall.exe & runtime assets (v$exeVersion) in {0:N1}s." -f $pubSw.Elapsed.TotalSeconds) -State "Success"

$null = & (Join-Path $repoRoot 'Tools/Assert-ModelAssets.ps1') -RootDirectory $publishDir *>&1
Write-TreeItem "Verified bundled ONNX model provenance & license." -State "Success"

$payloadBinaries = @(
    "$publishDir\V-Notch.exe",
    "$publishDir\uninstall.exe",
    "$publishDir\translation\VNotch.Translation.dll"
)
$signBinaryScript = Join-Path $scriptDir 'Sign-ReleaseBinary.ps1'

if ($CertificateThumbprint) {
    & $signBinaryScript -Path $payloadBinaries -CertificateThumbprint $CertificateThumbprint -TimestampUrl $TimestampUrl -RequireTrustedChain:$RequireAuthenticode
    $appExeHash = (Get-FileHash -Algorithm SHA256 "$publishDir\V-Notch.exe").Hash.ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path $repoRoot "$publishDir\V-Notch.exe.sha256"), "$appExeHash  V-Notch.exe`n", $utf8NoBom)
    Write-TreeItem "Signed V-Notch.exe, uninstall.exe and translation\VNotch.Translation.dll (thumbprint)." -State "Success"
} elseif ($CertificatePath) {
    & $signBinaryScript -Path $payloadBinaries -CertificatePath $CertificatePath -CertificatePassword $CertificatePassword -TimestampUrl $TimestampUrl -RequireTrustedChain:$RequireAuthenticode
    $appExeHash = (Get-FileHash -Algorithm SHA256 "$publishDir\V-Notch.exe").Hash.ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path $repoRoot "$publishDir\V-Notch.exe.sha256"), "$appExeHash  V-Notch.exe`n", $utf8NoBom)
    Write-TreeItem "Signed V-Notch.exe, uninstall.exe and translation\VNotch.Translation.dll (PFX)." -State "Success"
}

# Step 3: Build NSIS installer
Write-TreeSpacer
Write-TreeStep "3/4" "Package NSIS Installer"

if (-not $NsisPath) {
    $NsisPath = "C:\Program Files (x86)\NSIS\makensis.exe"
    if (-not (Test-Path -LiteralPath $NsisPath)) {
        $NsisPath = "C:\Program Files\NSIS\makensis.exe"
    }
    if (-not (Test-Path -LiteralPath $NsisPath)) {
        $nsisCache = Join-Path $repoRoot '.cache/nsis'
        $NsisPath = & (Join-Path $scriptDir 'Initialize-Nsis.ps1') -CacheDirectory $nsisCache -DestinationDirectory (Join-Path $nsisCache 'portable')
    }
}

if (-not (Test-Path -LiteralPath $NsisPath -PathType Leaf)) {
    Write-TreeItem "NSIS not found! Install NSIS from https://nsis.sourceforge.io/" -State "Error"
    Write-TreeItem "Release files are ready in '$publishDir'." -State "Warn"
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}

if (-not (Test-Path -LiteralPath 'installers')) {
    New-Item -ItemType Directory -Path 'installers' | Out-Null
} else {
    # Always remove legacy SelfContained installer/sidecar artifacts from older builds so they
    # cannot be uploaded or preferred by v2.6 updaters (v2.6 falls back cleanly to V-Notch-Setup.exe).
    $removedLegacy = $false
    foreach ($legacyName in @(
        'V-Notch-Setup-SelfContained.exe',
        'V-Notch-Setup-SelfContained.exe.sha256',
        'V-Notch-Setup-SelfContained.exe.manifest.json',
        'V-Notch-Setup-SelfContained.exe.manifest.sig',
        'V-Notch-SelfContained.exe.sha256'
    )) {
        $legacyPath = Join-Path 'installers' $legacyName
        if (Test-Path -LiteralPath $legacyPath -PathType Leaf) {
            Remove-Item -LiteralPath $legacyPath -Force
            $removedLegacy = $true
        }
    }
    if ($removedLegacy) {
        Write-TreeItem "Removed legacy SelfContained installer/sidecar artifacts." -State "Info"
    }

    # Remove installers/sidecars from previous release versions so stale artifacts
    # cannot be uploaded alongside the new release.
    $manifestFile = Join-Path 'installers' "$installerName.manifest.json"
    if (Test-Path -LiteralPath $manifestFile -PathType Leaf) {
        try {
            $existingManifest = Get-Content -LiteralPath $manifestFile -Raw | ConvertFrom-Json
            if ($existingManifest.Version -cne $ReleaseVersion) {
                foreach ($staleName in @($installerName, "$installerName.sha256", "$installerName.manifest.json", "$installerName.manifest.sig", 'V-Notch.exe.sha256')) {
                    $stalePath = Join-Path 'installers' $staleName
                    if (Test-Path -LiteralPath $stalePath -PathType Leaf) {
                        Remove-Item -LiteralPath $stalePath -Force
                    }
                }
                Write-TreeItem "Removed stale v$($existingManifest.Version) artifacts for $installerName." -State "Info"
            }
        } catch {
            Write-TreeItem "Ignoring unreadable manifest $manifestFile." -State "Warn"
        }
    }
}

$nsisArguments = @('/V2', '/INPUTCHARSET', 'UTF8', "/DAPP_VERSION_FULL=$installerVersion", "/DAPP_VERSION=$ReleaseVersion")

# The BCJ2 filter and solid LZMA2 compress the native code with a 64 MiB
# dictionary. The console extraction module also works on offline Windows 10.
$programFilesRoot = if ($env:ProgramW6432) { $env:ProgramW6432 } else { $env:ProgramFiles }
$sevenZipDir = Join-Path $programFilesRoot '7-Zip'
$sevenZip = Join-Path $sevenZipDir '7z.exe'
$extractor = Join-Path $sevenZipDir '7zCon.sfx'
$license = Join-Path $sevenZipDir 'License.txt'
$packedPayload = $null
try {
    if ((Test-Path -LiteralPath $sevenZip) -and (Test-Path -LiteralPath $extractor) -and (Test-Path -LiteralPath $license)) {
        $packedPayload = Join-Path ([IO.Path]::GetTempPath()) ("vnotch-payload-{0}.exe" -f [guid]::NewGuid())
        $licensesDir = Join-Path $publishDir 'licenses'
        if (-not (Test-Path -LiteralPath $licensesDir)) {
            New-Item -ItemType Directory -Path $licensesDir -Force | Out-Null
        }
        Copy-Item -LiteralPath $license -Destination (Join-Path $licensesDir '7-Zip.txt') -Force
        Push-Location $publishDir
        try {
            & $sevenZip a -t7z "-sfx$extractor" -mx=9 -mf=BCJ2 -m0=LZMA2:d=64m -ms=on -mmt=2 -bso0 $packedPayload '.\*'
            if ($LASTEXITCODE -ne 0) { throw '7-Zip payload compression failed.' }
        } finally {
            Pop-Location
        }
        if ($CertificateThumbprint) {
            & $signBinaryScript -Path $packedPayload -CertificateThumbprint $CertificateThumbprint -TimestampUrl $TimestampUrl -RequireTrustedChain:$RequireAuthenticode
        } elseif ($CertificatePath) {
            & $signBinaryScript -Path $packedPayload -CertificatePath $CertificatePath -CertificatePassword $CertificatePassword -TimestampUrl $TimestampUrl -RequireTrustedChain:$RequireAuthenticode
        }
        $nsisArguments += "/DPACKED_PAYLOAD=$packedPayload"
    } else {
        Write-TreeItem 'Using NSIS compression. Install 7-Zip for a smaller setup executable.'
    }
    # A new installer invalidates the previous update metadata even if signing fails.
    foreach ($sidecar in "$installerPath.manifest.sig", "$installerPath.manifest.json") {
        if (Test-Path -LiteralPath $sidecar) { Remove-Item -LiteralPath $sidecar -Force }
    }
    $nsisOut = Invoke-CapturedNative { & $NsisPath @nsisArguments 'V-Notch-Setup.nsi' }
    $nsisExitCode = $LASTEXITCODE
} finally {
    if ($packedPayload -and (Test-Path -LiteralPath $packedPayload)) {
        Remove-Item -LiteralPath $packedPayload -Force
    }
}
if ($nsisExitCode -ne 0) {
    foreach ($l in @($nsisOut | ForEach-Object { "$_" } | Where-Object { $_.Trim() })) {
        Write-TreeItem $l.Trim() -State "Error"
    }
    Write-TreeItem "NSIS build failed!" -State "Error"
    Write-Host "  $gBotLeft$lineRule`n" -ForegroundColor DarkCyan
    exit 1
}
$installerMiB = (Get-Item -LiteralPath $installerPath).Length / 1MB
Write-TreeItem ("Built $installerPath ({0:N2} MiB)." -f $installerMiB) -State "Success"

# Step 4: Signing & Checksums
Write-TreeSpacer
Write-TreeStep "4/4" "Signatures & SHA-256 Checksums"

if ($CertificateThumbprint) {
    & $signBinaryScript -Path $installerPath -CertificateThumbprint $CertificateThumbprint -TimestampUrl $TimestampUrl -RequireTrustedChain:$RequireAuthenticode
    Write-TreeItem "Installer Authenticode signature applied (thumbprint)." -State "Success"
} elseif ($CertificatePath) {
    & $signBinaryScript -Path $installerPath -CertificatePath $CertificatePath -CertificatePassword $CertificatePassword -TimestampUrl $TimestampUrl -RequireTrustedChain:$RequireAuthenticode
    Write-TreeItem "Installer Authenticode signature applied (PFX)." -State "Success"
} else {
    Write-TreeItem "Built without Authenticode. Windows Smart App Control may block unsigned binaries." -State "Warn"
}
if ($hasSigningIdentity) {
    $assertParams = @{
        InstallerPath = $installerPath
        AllowUntrustedRoot = (-not $RequireAuthenticode)
    }
    if ($CertificateThumbprint) { $assertParams['CertificateThumbprint'] = $CertificateThumbprint }
    & (Join-Path $scriptDir 'Assert-InstallerSignatures.ps1') @assertParams
}

$checksum = $null
$retryCount = 0
while ($null -eq $checksum -and $retryCount -lt 10) {
    try {
        $checksum = (Get-FileHash -Algorithm SHA256 $installerPath -ErrorAction Stop).Hash.ToLowerInvariant()
    } catch {
        $retryCount++
        Start-Sleep -Milliseconds 500
    }
}
if ($null -eq $checksum) {
    Write-TreeItem "Failed to calculate SHA-256 due to file lock!" -State "Error"
    exit 1
}

[IO.File]::WriteAllText((Join-Path $repoRoot "$installerPath.sha256"), "$checksum  $installerName`n", $utf8NoBom)
[IO.File]::WriteAllText((Join-Path $repoRoot "installers\V-Notch.exe.sha256"), "$appExeHash  V-Notch.exe`n", $utf8NoBom)
Write-TreeItem "SHA-256: $checksum" -State "Success"

$privateKeyCandidates = @(
    $env:VNOTCH_UPDATE_SIGNING_KEY_PEM_PATH,
    (Join-Path $repoRoot "..\VNotchReleaseKeys\update-2026-09-private.pem")
)
$foundKey = $privateKeyCandidates | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1

if ($foundKey -or $env:VNOTCH_UPDATE_SIGNING_KEY_PEM -or $env:VNOTCH_UPDATE_SIGNING_PRIVATE_KEY_PEM) {
    $signScript = Join-Path $scriptDir 'Sign-UpdateManifest.ps1'
    try {
        $signParams = @{
            InstallerPath = $installerPath
            Version = $ReleaseVersion
            RequireAuthenticode = $RequireAuthenticode
        }
        if ($foundKey) { $signParams['PrivateKeyPath'] = $foundKey }
        & $signScript @signParams | Out-Null
        $signedManifest = Get-Content -LiteralPath "$installerPath.manifest.json" -Raw | ConvertFrom-Json
        $sigBytes = [IO.File]::ReadAllBytes((Join-Path $repoRoot "$installerPath.manifest.sig"))
        $actualSize = (Get-Item -LiteralPath $installerPath).Length
        if ($signedManifest.SchemaVersion -ne 1 -or $signedManifest.Version -cne $ReleaseVersion -or
            $signedManifest.InstallerName -cne $installerName -or $signedManifest.Size -ne $actualSize -or
            $signedManifest.Sha256 -ine $checksum -or $sigBytes.Length -ne 64) {
            throw 'Generated update manifest failed integrity self-check.'
        }
        Write-TreeItem "Signed & verified ECDSA update manifest (v2.6+ auto-update ready)." -State "Success"
    } catch {
        Write-TreeItem "Could not sign update manifest: $_" -State "Error"
        throw
    }
} else {
    if ($RequireUpdateManifest) {
        throw 'An ECDSA update-signing key is required when -RequireUpdateManifest is set.'
    }
    Write-TreeItem "Update manifest NOT signed (missing ..\VNotchReleaseKeys\update-2026-09-private.pem). Existing v2.6 clients require .manifest.json + .manifest.sig to auto-update." -State "Warn"
}

$checksumLines = @(
    'V-Notch-Setup.exe.sha256',
    'V-Notch.exe.sha256'
) | Sort-Object | ForEach-Object {
    $sidecarPath = Join-Path $repoRoot "installers\$_"
    if (Test-Path -LiteralPath $sidecarPath -PathType Leaf) {
        ([IO.File]::ReadAllText($sidecarPath)).TrimEnd("`r", "`n")
    }
} | Where-Object { $_ }
if ($checksumLines.Count -gt 0) {
    [IO.File]::WriteAllText((Join-Path $repoRoot 'installers\checksums.txt'), ($checksumLines -join "`n") + "`n", $utf8NoBom)
    Write-TreeItem "Updated installers\checksums.txt ($($checksumLines.Count) entries)." -State "Success"
}

if ($env:GITHUB_ACTIONS -ne 'true') {
    $fullPublish = [IO.Path]::GetFullPath((Join-Path $repoRoot $publishDir))
    if ($fullPublish.StartsWith($repoRoot + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase) -and
        (Test-Path -LiteralPath $fullPublish)) {
        Remove-Item -LiteralPath $fullPublish -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-TreeItem "Cleaned intermediate '$publishDir' directory." -State "Success"
}

$totalSw.Stop()
Write-TreeSpacer
Write-Host "  $gBotLeft$lineRule" -ForegroundColor DarkCyan
Write-Host "     $gCheck BUILD COMPLETE " -ForegroundColor Green -NoNewline
Write-Host ("v$exeVersion -> $installerPath ({0:N1}s)" -f $totalSw.Elapsed.TotalSeconds) -ForegroundColor Gray
Write-Host "     $gArrow GitHub Release tag must start with lowercase 'v' (e.g. v$ReleaseVersion) and include .manifest.json + .manifest.sig for v2.6 auto-update." -ForegroundColor DarkGray
Write-Host "     $gArrow If you sign $installerPath externally after build, re-run: .\scripts\Sign-UpdateManifest.ps1 -InstallerPath $installerPath" -ForegroundColor DarkGray
Write-Host ""

} finally {
    Pop-Location
}
