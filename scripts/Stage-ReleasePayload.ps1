param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory)][string]$AppExecutablePath,
    [Parameter(Mandatory)][string]$UninstallExecutablePath,
    [string]$TranslationDirectory = '',
    [string]$CacheDirectory = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# MSBuild or mixed hosts can pass PowerShell 7's module path to Windows PowerShell unchanged.
# Prefer this host's built-ins before autoloading Utility (Get-FileHash, etc.).
$env:PSModulePath = (Join-Path $PSHOME 'Modules') + [IO.Path]::PathSeparator + $env:PSModulePath

function Resolve-FullPath([string]$Path) {
    return [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path))
}

function Copy-FileStrict([string]$SourcePath, [string]$DestinationPath) {
    if (!(Test-Path -LiteralPath $SourcePath -PathType Leaf)) {
        throw "Required release payload file is missing: $SourcePath"
    }
    if ([string]::Equals((Resolve-FullPath $SourcePath), (Resolve-FullPath $DestinationPath), [StringComparison]::OrdinalIgnoreCase)) {
        return
    }
    $dstParent = Split-Path -Parent $DestinationPath
    if (!(Test-Path -LiteralPath $dstParent -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $dstParent | Out-Null
    }
    Copy-Item -LiteralPath $SourcePath -Destination $DestinationPath -Force
}

function Copy-DirectoryFiles(
    [string]$SourceRoot,
    [string]$DestinationRoot,
    [string[]]$AllowedExtensions = @(),
    [string[]]$ExcludedPaths = @()
) {
    $normalizedRoot = $SourceRoot.TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    $files = @(Get-ChildItem -LiteralPath $SourceRoot -Recurse -File)
    foreach ($file in $files) {
        if ($AllowedExtensions.Count -gt 0 -and ($AllowedExtensions -notcontains $file.Extension.ToLowerInvariant())) {
            continue
        }
        $relativePath = $file.FullName.Substring($normalizedRoot.Length)
        $destination = Join-Path $DestinationRoot $relativePath
        if ($ExcludedPaths -contains $relativePath.Replace('\', '/')) {
            if ((Test-Path -LiteralPath $destination -PathType Leaf) -and
                ![string]::Equals($file.FullName, (Resolve-FullPath $destination), [StringComparison]::OrdinalIgnoreCase)) {
                Remove-Item -LiteralPath $destination -Force
            }
            continue
        }
        Copy-FileStrict -SourcePath $file.FullName -DestinationPath $destination
    }
}

function Resolve-RepoScript([string]$RepoRoot, [string]$ScriptName) {
    $repoScript = Join-Path (Join-Path $RepoRoot 'scripts') $ScriptName
    if (Test-Path -LiteralPath $repoScript -PathType Leaf) { return $repoScript }
    $localScript = Join-Path $PSScriptRoot $ScriptName
    if (Test-Path -LiteralPath $localScript -PathType Leaf) { return $localScript }
    throw "Required helper script not found: $ScriptName"
}

$Root = Resolve-FullPath $Root
if (!(Test-Path -LiteralPath $Root -PathType Container)) {
    throw "Repository root directory does not exist: $Root"
}
$OutputDirectory = Resolve-FullPath $OutputDirectory
$AppExecutablePath = Resolve-FullPath $AppExecutablePath
$UninstallExecutablePath = Resolve-FullPath $UninstallExecutablePath

New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null

# 1. Core executables (V-Notch.exe links vnotch-ffi statically; no vnotch_rust.dll is staged).
Copy-FileStrict -SourcePath $AppExecutablePath -DestinationPath (Join-Path $OutputDirectory 'V-Notch.exe')
Copy-FileStrict -SourcePath $UninstallExecutablePath -DestinationPath (Join-Path $OutputDirectory 'uninstall.exe')
$staleRustDll = Join-Path $OutputDirectory 'vnotch_rust.dll'
if (Test-Path -LiteralPath $staleRustDll -PathType Leaf) {
    Remove-Item -LiteralPath $staleRustDll -Force
}

# 2. Tray/app icon (prefer Assets/icons/logo.ico, fallback to Services/icons/logo.ico during Phase 1).
$iconPath = Join-Path $Root 'Assets/icons/logo.ico'
if (!(Test-Path -LiteralPath $iconPath -PathType Leaf)) {
    $iconPath = Join-Path $Root 'Services/icons/logo.ico'
}
Copy-FileStrict -SourcePath $iconPath -DestinationPath (Join-Path $OutputDirectory 'logo.ico')

# 3. CTranslate2 native translation runtime (translation/*).
$requiredTranslationDlls = @(
    'VNotch.Translation.dll',
    'msvcp140.dll',
    'vcruntime140.dll',
    'vcruntime140_1.dll'
)
$customTranslationDir = ![string]::IsNullOrWhiteSpace($TranslationDirectory)
$translationSource = if ($customTranslationDir) {
    Resolve-FullPath $TranslationDirectory
} else {
    Join-Path $Root 'Tools/TranslationRuntime/out'
}

$missingTranslationDlls = @($requiredTranslationDlls | Where-Object {
    !(Test-Path -LiteralPath (Join-Path $translationSource $_) -PathType Leaf)
})
if ($missingTranslationDlls.Count -gt 0) {
    $buildTranslationScript = Resolve-RepoScript -RepoRoot $Root -ScriptName 'Build-TranslationRuntime.ps1'
    if ($customTranslationDir) {
        & $buildTranslationScript -Root $Root -OutputDirectory $translationSource
    } else {
        & $buildTranslationScript -Root $Root
    }
    $missingTranslationDlls = @($requiredTranslationDlls | Where-Object {
        !(Test-Path -LiteralPath (Join-Path $translationSource $_) -PathType Leaf)
    })
    if ($missingTranslationDlls.Count -gt 0) {
        throw "Translation runtime is missing required DLL(s) in '$translationSource': $($missingTranslationDlls -join ', ')"
    }
}

$translationDestination = Join-Path $OutputDirectory 'translation'
New-Item -ItemType Directory -Force -Path $translationDestination | Out-Null
Copy-DirectoryFiles -SourceRoot $translationSource -DestinationRoot $translationDestination -AllowedExtensions @('.txt')
foreach ($dllName in $requiredTranslationDlls) {
    $stagedDll = Join-Path $translationDestination $dllName
    Copy-FileStrict -SourcePath (Join-Path $translationSource $dllName) -DestinationPath $stagedDll
    if (!(Test-Path -LiteralPath $stagedDll -PathType Leaf)) {
        throw "Staged translation runtime is missing required DLL: $stagedDll"
    }
}

$stageMlScript = Resolve-RepoScript -RepoRoot $Root -ScriptName 'Stage-MlRuntime.ps1'
& $stageMlScript -Root $Root -OutputDirectory $OutputDirectory -CacheDirectory $CacheDirectory

# 5. Reviewed YOLOX-Nano model & provenance/license metadata.
foreach ($modelRel in @(
    'Models/yolox_nano.onnx',
    'Models/YOLOX-LICENSE.txt',
    'Models/model-provenance.json'
)) {
    Copy-FileStrict -SourcePath (Join-Path $Root $modelRel) -DestinationPath (Join-Path $OutputDirectory $modelRel)
}

# 6. Optional runtime assets (translation metadata/licenses, click SFX).
# Note: Fonts/SF-Pro-Rounded-Heavy.otf is embedded into V-Notch.exe via include_bytes! (text.rs);
# remove any stale copy from previous staging runs.
$staleFont = Join-Path $OutputDirectory 'Fonts/SF-Pro-Rounded-Heavy.otf'
if (Test-Path -LiteralPath $staleFont -PathType Leaf) {
    Remove-Item -LiteralPath $staleFont -Force
    $staleFontDir = Split-Path -Parent $staleFont
    if ((Test-Path -LiteralPath $staleFontDir -PathType Container) -and @(Get-ChildItem -LiteralPath $staleFontDir -Force).Count -eq 0) {
        Remove-Item -LiteralPath $staleFontDir -Force
    }
}

$translationAssetsSrc = Join-Path $Root 'Assets/Translation'
if (Test-Path -LiteralPath $translationAssetsSrc -PathType Container) {
    Copy-DirectoryFiles -SourceRoot $translationAssetsSrc -DestinationRoot (Join-Path $OutputDirectory 'Assets/Translation') `
        -ExcludedPaths @('Licenses/LLamaSharp-Managed-Dependencies.txt')
}

$clickSfxSrc = Join-Path $Root 'Assets/SPL_CLICK_SFX.m4a'
if (Test-Path -LiteralPath $clickSfxSrc -PathType Leaf) {
    Copy-FileStrict -SourcePath $clickSfxSrc -DestinationPath (Join-Path $OutputDirectory 'Assets/SPL_CLICK_SFX.m4a')
}

# 7. First-party and third-party license notices (omitting WPF-only Hardcodet.NotifyIcon.Wpf-MIT.txt).
$licenseMappings = @(
    @{ Source = 'LICENSE';                                   Dest = 'LICENSE' },
    @{ Source = 'docs/THIRD_PARTY_NOTICES.md';               Dest = 'THIRD_PARTY_NOTICES.md' },
    @{ Source = 'Assets/Brands/LICENSE-Lobe-Icons.txt';      Dest = 'licenses/LobeIcons-MIT.txt' },
    @{ Source = 'docs/licenses/ThinkingOrbs-MIT.txt';        Dest = 'licenses/ThinkingOrbs-MIT.txt' },
    @{ Source = 'docs/licenses/PhosphorIcons-MIT.txt';       Dest = 'licenses/PhosphorIcons-MIT.txt' },
    @{ Source = 'docs/licenses/OnnxRuntime-1.24.4.txt';      Dest = 'licenses/OnnxRuntime-1.24.4.txt' },
    @{ Source = 'docs/licenses/DirectML-1.15.4.txt';         Dest = 'licenses/DirectML-1.15.4.txt' }
)
foreach ($entry in $licenseMappings) {
    Copy-FileStrict -SourcePath (Join-Path $Root $entry.Source) -DestinationPath (Join-Path $OutputDirectory $entry.Dest)
}
$staleWpfLicense = Join-Path $OutputDirectory 'licenses/Hardcodet.NotifyIcon.Wpf-MIT.txt'
if (Test-Path -LiteralPath $staleWpfLicense -PathType Leaf) {
    Remove-Item -LiteralPath $staleWpfLicense -Force
}
