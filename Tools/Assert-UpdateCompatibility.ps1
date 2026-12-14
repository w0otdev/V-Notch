[CmdletBinding()]
param([string]$AssetsDirectory, [string[]]$ReleaseVersion, [switch]$Prerelease, [string]$InstalledVersion, [string]$ClientRef, [ValidateSet('', 'framework-dependent', 'self-contained')][string]$Variant)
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
    if ($Variant) { $pwshArgs += '-Variant', $Variant }
    & $pwsh.Source @pwshArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Assert-UpdateCompatibility.ps1 failed with exit code $LASTEXITCODE."
    }
    return
}
$useCurrentUpdater = $Prerelease -or [bool]$InstalledVersion
if ($InstalledVersion -and $InstalledVersion -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+(?:\.[0-9]+)?(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$') {
    throw 'Invalid installed release version for the compatibility probe.'
}
$repository = Split-Path $PSScriptRoot -Parent
# Immutable source of the public 1.9.3 client, rather than today's updater.
$legacyCommit = 'bd7590dabd42dcedbd4d4443dee3fca252277f32'
if ($ClientRef) {
    $resolvedClient = & git -C $repository rev-parse --verify "${ClientRef}^{commit}"
    if ($LASTEXITCODE -ne 0) { throw 'Installed updater source ref could not be resolved.' }
    if (-not $InstalledVersion) { throw '-InstalledVersion is required with -ClientRef.' }
    $legacyCommit = $resolvedClient
    $useCurrentUpdater = $false
}
$temporary = Join-Path ([IO.Path]::GetTempPath()) ('vnotch-updater-193-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temporary | Out-Null
function Read-Legacy([string]$Path) {
    $lines = & git -C $repository show "${legacyCommit}:$Path"
    if ($LASTEXITCODE -ne 0) { throw 'The pinned 1.9.3 commit is required. Checkout with fetch-depth: 0.' }
    return $lines -join "`n"
}
try {
    $legacyPem = Read-Legacy 'Security/update-public-key.pem'
    $currentPem = [IO.File]::ReadAllText((Join-Path $repository 'Security/update-public-key.pem'))
    $oldKey = [Security.Cryptography.ECDsa]::Create()
    $newKey = [Security.Cryptography.ECDsa]::Create()
    try {
        $oldKey.ImportFromPem($legacyPem)
        $newKey.ImportFromPem($currentPem)
        if ($oldKey.ExportSubjectPublicKeyInfoPem() -cne $newKey.ExportSubjectPublicKeyInfoPem()) {
            throw 'Update public key changed: installed 1.9.3 clients cannot verify this release.'
        }
    } finally { $oldKey.Dispose(); $newKey.Dispose() }

    $currentPathMap = @{
        UpdateService = 'Services/UpdateService.cs'
        IUpdateService = 'Models/IUpdateService.cs'
        SignedUpdateManifest = 'Interop/SignedUpdateManifest.cs'
        UpdateSecurityPolicy = 'Interop/UpdateSecurityPolicy.cs'
        AppIntegrityService = 'Services/AppIntegrityService.cs'
    }
    foreach ($name in 'UpdateService', 'IUpdateService', 'SignedUpdateManifest', 'UpdateSecurityPolicy', 'AppIntegrityService') {
        $source = if ($useCurrentUpdater) { [IO.File]::ReadAllText((Join-Path $repository $currentPathMap[$name])) } else { Read-Legacy "Services/$name.cs" }
        [IO.File]::WriteAllText((Join-Path $temporary "$name.cs"), $source)
    }
    if ($ClientRef) {
        [IO.File]::WriteAllText((Join-Path $temporary 'AppVersion.cs'), (Read-Legacy 'Services/AppVersion.cs'))
        $null = & git -C $repository cat-file -e "${legacyCommit}:Services/NativeWinHttpHandler.cs" 2>$null
        if ($LASTEXITCODE -eq 0) {
            foreach ($dependency in 'NativeWinHttpHandler', 'Win32Interop', 'Win32Interop.Process', 'WindowAnimationPolicy') {
                [IO.File]::WriteAllText((Join-Path $temporary "$dependency.cs"), (Read-Legacy "Services/$dependency.cs"))
            }
            # Preserve binary bytes and the installed client's native trust policy.
            # Redirect stdin/stderr as well so git.exe never inherits Start-Job's
            # pwsh -ServerMode IPC pipe and deadlocks Wait-Job in CI.
            $start = [Diagnostics.ProcessStartInfo]::new((Get-Command git).Source)
            $start.UseShellExecute = $false
            $start.CreateNoWindow = $true
            $start.RedirectStandardInput = $true
            $start.RedirectStandardOutput = $true
            $start.RedirectStandardError = $true
            $start.ArgumentList.Add('-C'); $start.ArgumentList.Add($repository)
            $start.ArgumentList.Add('--no-pager')
            $start.ArgumentList.Add('show'); $start.ArgumentList.Add("${legacyCommit}:Native/out/VNotch.Native.dll")
            $process = [Diagnostics.Process]::Start($start)
            $process.StandardInput.Close()
            $file = [IO.File]::Create((Join-Path $temporary 'VNotch.Native.dll'))
            try { $process.StandardOutput.BaseStream.CopyTo($file) } finally { $file.Dispose() }
            $null = $process.StandardError.ReadToEnd()
            $process.WaitForExit()
            if ($process.ExitCode -ne 0) { throw 'The installed client native library is required.' }
            $process.Dispose()
        }
    }
    if ($useCurrentUpdater) {
        Copy-Item -LiteralPath (Join-Path $repository 'Interop/AppVersion.cs') -Destination $temporary
        foreach ($interop in 'NativeAbi', 'NativeStatus', 'VNotchSafeHandle', 'VnOwnedBytes', 'Sha256SafeHandle', 'SecurityNative', 'UpdaterSafeHandle', 'SetupUtilitiesNative', 'DesktopMaintenanceNative') {
            Copy-Item -LiteralPath (Join-Path $repository "Interop/$interop.cs") -Destination $temporary
        }
        $rustDllCandidates = @(
            $env:VNotchTestRustArtifactPath
            (Join-Path $repository 'artifacts/native-hooks/vnotch_rust.dll')
            (Join-Path $repository 'rust/target/test-hooks/x86_64-pc-windows-msvc/release/vnotch_rust.dll')
            (Join-Path $repository 'rust/target/test-hooks/release/vnotch_rust.dll')
        ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        $rustDll = $rustDllCandidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
        if (-not $rustDll) {
            throw 'The compatibility probe requires vnotch_rust.dll built with --features test-hooks. Set VNotchTestRustArtifactPath or download tested-native-hooks to artifacts/native-hooks.'
        }
        Copy-Item -LiteralPath $rustDll -Destination (Join-Path $temporary 'vnotch_rust.dll')
    }
    [IO.File]::WriteAllText((Join-Path $temporary 'update-public-key.pem'), $legacyPem)
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'UpdateCompatibility/Program.cs') -Destination $temporary
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'UpdateCompatibility/TestSupport.cs') -Destination $temporary
    [xml]$project = Get-Content -LiteralPath (Join-Path $repository 'V-Notch.csproj')
    [xml]$probe = @'
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType><UseWPF>true</UseWPF>
    <TargetFramework>net10.0-windows10.0.19041.0</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings><Nullable>enable</Nullable>
    <AllowUnsafeBlocks>true</AllowUnsafeBlocks>
    <AssemblyVersion>1.9.3.0</AssemblyVersion>
    <Version>1.9.3</Version>
  </PropertyGroup>
  <ItemGroup>
    <EmbeddedResource Include="update-public-key.pem" LogicalName="VNotch.UpdatePublicKey.pem" />
    <Content Include="VNotch.Native.dll" Condition="Exists('VNotch.Native.dll')" CopyToOutputDirectory="PreserveNewest" />
    <Content Include="vnotch_rust.dll" Condition="Exists('vnotch_rust.dll')" CopyToOutputDirectory="PreserveNewest" />
  </ItemGroup>
</Project>
'@
    if ($useCurrentUpdater -or $ClientRef) {
        [xml]$clientProject = if ($ClientRef) { Read-Legacy 'V-Notch.csproj' } else { $project }
        $converter = $clientProject.SelectSingleNode("//PackageReference[@Include='ReverseMarkdown']")
        if ($converter) { $probe.Project.ItemGroup.AppendChild($probe.ImportNode($converter, $true)) | Out-Null }
    }
    if ($InstalledVersion) {
        # Stamp the real assembly instead of injecting a fake CurrentVersion into the updater.
        # A beta's numeric Windows build can exceed the final release's file version.
        $core = [Version](($InstalledVersion -split '[-+]')[0])
        $informational = $probe.CreateElement('InformationalVersion')
        $informational.InnerText = $InstalledVersion
        $probe.Project.PropertyGroup.AppendChild($informational) | Out-Null
        $fileVersion = $probe.CreateElement('FileVersion')
        $fileVersion.InnerText = "$($core.Major).$($core.Minor).65534.65534"
        $probe.Project.PropertyGroup.AppendChild($fileVersion) | Out-Null
    }
    $probe.Save((Join-Path $temporary 'Compatibility.csproj'))
    $versions = if ($ReleaseVersion -and $ReleaseVersion.Count -gt 0) {
        @($ReleaseVersion | Where-Object { $_ })
    } else {
        @([string]($project.Project.PropertyGroup.Version | Where-Object { $_ } | Select-Object -First 1))
    }
    $probeProject = Join-Path $temporary 'Compatibility.csproj'
    & dotnet build $probeProject -c Debug -nologo -v:q
    if ($LASTEXITCODE -ne 0) { throw 'The update compatibility probe build failed.' }
    $probeDll = Join-Path $temporary 'bin/Debug/net10.0-windows10.0.19041.0/Compatibility.dll'
    foreach ($version in $versions) {
        $arguments = @('exec', $probeDll, $version)
        if ($AssetsDirectory) { $arguments += (Resolve-Path -LiteralPath $AssetsDirectory).Path }
        if ($Prerelease) { $arguments += '--prerelease' }
        if ($InstalledVersion) { $arguments += "--installed-version=$InstalledVersion" }
        if ($ClientRef) { $arguments += "--client-ref=$ClientRef" }
        if ($AssetsDirectory -and $Variant) { $arguments += "--variant=$Variant" }
        & dotnet @arguments
        if ($LASTEXITCODE -ne 0) { throw 'The update compatibility check failed.' }
    }
} finally {
    $resolved = [IO.Path]::GetFullPath($temporary)
    if ([IO.Path]::GetFileName($resolved) -notlike 'vnotch-updater-193-*' -or
        [IO.Path]::GetDirectoryName($resolved) -ne [IO.Path]::GetTempPath().TrimEnd('\', '/')) {
        throw 'Unsafe compatibility-test cleanup path.'
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
