[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

# This changes machine audio configuration. Never run it on a developer machine
# or a persistent self-hosted runner.
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows' -or -not $IsWindows) {
    throw 'Desktop runner setup is restricted to disposable GitHub-hosted Windows runners.'
}
if (-not [Environment]::UserInteractive) {
    throw 'Desktop tests need an interactive Windows desktop, not a service/session-0 window station.'
}
if (-not $env:RUNNER_TEMP) { throw 'RUNNER_TEMP is required.' }

# Query Windows Core Audio directly via COM (IMMDeviceEnumerator) with no external
# assembly dependencies. A running service alone does not prove an active render endpoint.
if (-not ('VNotchCoreAudioProbe' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class VNotchCoreAudioProbe
{
    private const int ERender = 0;
    private const int EMultimedia = 1;
    private const uint DeviceStateActive = 0x00000001;

    [ComImport]
    [Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    private class MMDeviceEnumeratorComObject { }

    [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDeviceEnumerator
    {
        int EnumAudioEndpoints(int dataFlow, uint stateMask, out IntPtr devices);
        [PreserveSig]
        int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice endpoint);
    }

    [Guid("D666063F-1587-4E43-81F1-B948E807363F")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDevice
    {
        int Activate(ref Guid iid, uint clsCtx, IntPtr activationParams, out IntPtr iface);
        int OpenPropertyStore(uint stgmAccess, out IntPtr properties);
        [PreserveSig]
        int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
        [PreserveSig]
        int GetState(out uint state);
    }

    public static string TryGetActiveRenderEndpointId()
    {
        IMMDeviceEnumerator enumerator = null;
        IMMDevice device = null;
        try
        {
            enumerator = (IMMDeviceEnumerator)(new MMDeviceEnumeratorComObject());
            int hr = enumerator.GetDefaultAudioEndpoint(ERender, EMultimedia, out device);
            if (hr != 0 || device == null)
            {
                return null;
            }
            uint state = 0;
            if (device.GetState(out state) != 0 || state != DeviceStateActive)
            {
                return null;
            }
            string id = null;
            return device.GetId(out id) == 0 && !string.IsNullOrEmpty(id) ? id : "active-default-render";
        }
        catch (COMException)
        {
            return null;
        }
        finally
        {
            if (device != null) Marshal.ReleaseComObject(device);
            if (enumerator != null) Marshal.ReleaseComObject(enumerator);
        }
    }
}
"@
}

function Test-DefaultRenderEndpoint {
    $endpointId = [VNotchCoreAudioProbe]::TryGetActiveRenderEndpointId()
    if ([string]::IsNullOrWhiteSpace($endpointId)) { return $false }
    Write-Host "Desktop audio output active: $endpointId"
    return $true
}

foreach ($name in 'AudioEndpointBuilder', 'Audiosrv') {
    Set-Service -Name $name -StartupType Manual
    Start-Service -Name $name
}
if (Test-DefaultRenderEndpoint) { return }

# Download directly from the vendor; do not redistribute this CI-only driver in
# the application. Pin bytes as well as version, and verify Windows signatures.
# https://vb-audio.com/Cable/
$directory = Join-Path $env:RUNNER_TEMP ('vnotch-desktop-audio-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $directory | Out-Null
$archive = Join-Path $directory 'VBCABLE_Driver_Pack45.zip'
Invoke-WebRequest 'https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip' -OutFile $archive
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne
    'B950E39F01AF1D04EA623C8F6D8EB9B6EA5C477C637295FABF20631C85116BFB') {
    throw 'Unexpected VB-CABLE driver archive hash.'
}
Expand-Archive -LiteralPath $archive -DestinationPath (Join-Path $directory 'driver')
$installer = Join-Path $directory 'driver/VBCABLE_Setup_x64.exe'
foreach ($file in $installer, (Join-Path $directory 'driver/vbaudio_cable64_win10.cat')) {
    if ((Get-AuthenticodeSignature -LiteralPath $file).Status -ne 'Valid') {
        throw "Invalid Windows signature: $file"
    }
}
$process = Start-Process -FilePath $installer -ArgumentList '-i', '-h' -WorkingDirectory (Split-Path $installer) -WindowStyle Hidden -PassThru
try {
    if (-not $process.WaitForExit(120000)) {
        $process.Kill($true)
        throw 'VB-CABLE installation timed out.'
    }
    if ($process.ExitCode -ne 0) { throw "VB-CABLE installation failed (exit $($process.ExitCode))." }
} finally { $process.Dispose() }

for ($attempt = 0; $attempt -lt 30; $attempt++) {
    if (Test-DefaultRenderEndpoint) { return }
    Start-Sleep -Seconds 1
}
throw 'VB-CABLE installed but no active default render endpoint appeared. This runner cannot execute the desktop audio gate.'
