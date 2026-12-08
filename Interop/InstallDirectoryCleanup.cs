using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin facade over native Rust M14 installation manifest validation, runtime log/temp cleanup, and detached self-delete worker.
/// </summary>
internal static class InstallDirectoryCleanup
{
    internal const string ManifestFileName = "installed-files.json";

    internal static readonly string[] RuntimeLogFileNames =
    [
        "vnotch-debug.log",
        "vnotch-debug.log.old",
        "vnotch-crash.log",
        "vnotch-crash.log.old",
    ];

    internal static readonly string[] RuntimeLogPatterns =
    [
        "vnotch-debug.log*",
        "vnotch-crash.log*",
    ];

    internal static readonly string[] TempInstallerArtifactNames =
    [
        "V-Notch-Setup.exe",
        "V-Notch-Setup-SelfContained.exe",
        "V-Notch-Setup.exe.manifest.json",
        "V-Notch-Setup.exe.sig",
        "V-Notch-Setup.exe.manifest.sig",
        "V-Notch-Setup-SelfContained.exe.manifest.json",
        "V-Notch-Setup-SelfContained.exe.sig",
        "V-Notch-Setup-SelfContained.exe.manifest.sig",
    ];

    internal sealed record InstalledFile(string Path, string Sha256);

    internal sealed record InstallManifest(int Version, InstalledFile[] Files);

    // Paths are passed as environment data, never inserted into executable script text.
    private const string CleanupCommand = """
        $ErrorActionPreference = 'Stop'
        $directory = [IO.Path]::GetFullPath($env:VNOTCH_CLEANUP_DIRECTORY)
        $owner = Get-Process -Id ([int]$env:VNOTCH_CLEANUP_OWNER) -ErrorAction SilentlyContinue
        if ($owner -and -not $owner.WaitForExit(120000)) { exit 1 }
        Add-Type -TypeDefinition @'
        using System;
        using System.IO;
        using System.ComponentModel;
        using System.Runtime.InteropServices;
        using System.Security.Cryptography;
        using Microsoft.Win32.SafeHandles;
        public static class VNotchOwnedFile {
            [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
            private static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
            [DllImport("kernel32.dll", SetLastError = true)]
            private static extern bool SetFileInformationByHandle(SafeFileHandle file, int kind, ref byte delete, uint size);
            [StructLayout(LayoutKind.Sequential)]
            private struct AttributeTag { public uint Attributes, Tag; }
            [DllImport("kernel32.dll", SetLastError = true)]
            private static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int kind, out AttributeTag info, uint size);
            public static bool BlockedLink(string path) {
                if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) == 0) return false;
                using (var handle = CreateFile(path, 0x80, 7, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero)) {
                    AttributeTag tag;
                    return handle.IsInvalid || !GetFileInformationByHandleEx(handle, 9, out tag, 8) ||
                        tag.Tag <= 1 || (tag.Tag & 0x20000000) != 0;
                }
            }
            public static bool DeleteIfUnchanged(string path, string expected) {
                using (var handle = CreateFile(path, 0x80010000, 1, IntPtr.Zero, 3, 0x00200000, IntPtr.Zero)) {
                    if (handle.IsInvalid) {
                        int code = Marshal.GetLastWin32Error();
                        if (code == 2 || code == 3) return true;
                        throw new IOException("Cannot lock installed file for safe deletion.", new Win32Exception(code));
                    }
                    using (var stream = new FileStream(handle, FileAccess.Read))
                    using (var sha = SHA256.Create()) {
                        string actual = BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "");
                        if (!string.Equals(actual, expected, StringComparison.OrdinalIgnoreCase)) return false;
                        byte delete = 1;
                        if (!SetFileInformationByHandle(handle, 4, ref delete, 1))
                            throw new IOException("Cannot delete verified installed file.", new Win32Exception(Marshal.GetLastWin32Error()));
                        return true;
                    }
                }
            }
        }
        '@
        for ($attempt = 0; $attempt -lt 10; $attempt++) {
            if (-not [IO.Directory]::Exists($directory)) { exit 0 }
            $ancestor = [IO.DirectoryInfo]::new($directory)
            while ($null -ne $ancestor) {
                if ([VNotchOwnedFile]::BlockedLink($ancestor.FullName)) { exit 1 }
                $ancestor = $ancestor.Parent
            }
            try {
                $manifest = [IO.Path]::Combine($directory, 'installed-files.json')
                if (-not [IO.File]::Exists($manifest)) { exit 0 }
                if ([VNotchOwnedFile]::BlockedLink($manifest)) { exit 1 }
                if ([IO.FileInfo]::new($manifest).Length -gt 16777216) { exit 1 }
                $data = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($manifest))
                if ($data -is [array] -or $data -is [string]) { exit 0 }
                if ($data.Version -ne 2 -or $data.Files -isnot [array] -or $data.Files.Count -gt 100000) { exit 1 }
                $targets = [Collections.Generic.List[object]]::new()
                $preserved = $false
                foreach ($entry in $data.Files) {
                    $name = $entry.Path
                    if ($name -isnot [string] -or [string]::IsNullOrWhiteSpace($name) -or [IO.Path]::IsPathRooted($name) -or
                        $name -eq 'installed-files.json' -or $name -match '(^|[\\/])(\.|\.\.|)([\\/]|$)' -or $name.Contains(':') -or
                        $entry.Sha256 -isnot [string] -or $entry.Sha256 -notmatch '\A[0-9a-fA-F]{64}\z') { exit 1 }
                    $target = [IO.Path]::GetFullPath([IO.Path]::Combine($directory, $name))
                    if (-not $target.StartsWith($directory + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) { exit 1 }
                    $ancestor = [IO.FileInfo]::new($target)
                    while ($null -ne $ancestor) {
                        if ($ancestor.Exists -and [VNotchOwnedFile]::BlockedLink($ancestor.FullName)) { exit 1 }
                        if ($ancestor -is [IO.FileInfo]) { $ancestor = $ancestor.Directory } else { $ancestor = $ancestor.Parent }
                    }
                    $targets.Add([pscustomobject]@{ Path = $target; Hash = $entry.Sha256 })
                }
                foreach ($target in $targets) {
                    if (-not [VNotchOwnedFile]::DeleteIfUnchanged($target.Path, $target.Hash)) { $preserved = $true }
                }
                foreach ($logName in @('vnotch-debug.log', 'vnotch-debug.log.old', 'vnotch-crash.log', 'vnotch-crash.log.old')) {
                    $logPath = [IO.Path]::Combine($directory, $logName)
                    if ([IO.File]::Exists($logPath)) {
                        if ([VNotchOwnedFile]::BlockedLink($logPath)) { exit 1 }
                        [IO.File]::Delete($logPath)
                    }
                }
                foreach ($pattern in @('vnotch-debug.log*', 'vnotch-crash.log*')) {
                    foreach ($logPath in [IO.Directory]::GetFiles($directory, $pattern, [IO.SearchOption]::TopDirectoryOnly)) {
                        if ([VNotchOwnedFile]::BlockedLink($logPath)) { exit 1 }
                        [IO.File]::Delete($logPath)
                    }
                }
                if (-not $preserved) { [IO.File]::Delete($manifest) }
                foreach ($target in $targets) {
                    $parent = [IO.Path]::GetDirectoryName($target.Path)
                    while ($parent -and $parent.StartsWith($directory, [StringComparison]::OrdinalIgnoreCase)) {
                        try { [IO.Directory]::Delete($parent, $false) } catch [IO.IOException] { break }
                        if ($parent -eq $directory) { break }
                        $parent = [IO.Path]::GetDirectoryName($parent)
                    }
                }
                if (-not $preserved -and [IO.Directory]::Exists($directory)) {
                    try { [IO.Directory]::Delete($directory, $false) } catch [IO.IOException] { }
                }
                exit 0
            } catch [IO.IOException] { } catch [UnauthorizedAccessException] { }
            Start-Sleep -Milliseconds 500
        }
        exit 1
        """;

    internal static string HashFile(string path)
    {
        SafeFileDeletion.ValidatePath(path);
        if (!File.Exists(path))
        {
            throw new FileNotFoundException(null, path);
        }

        return SecurityNative.ComputeFileSha256(path).ToUpperInvariant();
    }

    internal static InstalledFile[] ReadManifest(string directory) =>
        M14Native.ReadInstallManifest(directory)
            .Select(static e => new InstalledFile(e.Path, e.Sha256))
            .ToArray();

    internal static string ValidateDirectory(string directory) =>
        M14Native.ValidateInstallDir(directory, requireEmptyOrExe: false);

    internal static string ValidateInstallDirectory(string directory) =>
        M14Native.ValidateInstallDir(directory, requireEmptyOrExe: true);

    internal static M14Native.CleanupPlanDto PlanCleanup(string directory) =>
        M14Native.PlanCleanup(directory);

    internal static ProcessStartInfo CreateStartInfo(string directory, int ownerProcessId)
    {
        string fullPath = ValidateDirectory(directory);
        if (ownerProcessId <= 0)
        {
            throw new ArgumentOutOfRangeException(nameof(ownerProcessId));
        }

        if (!File.Exists(Path.Combine(fullPath, "V-Notch.exe")))
        {
            throw new InvalidOperationException("The installation directory does not contain V-Notch.exe.");
        }

        _ = ReadManifest(fullPath);

        var startInfo = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "powershell.exe"))
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            WindowStyle = ProcessWindowStyle.Hidden,
            WorkingDirectory = Environment.SystemDirectory,
        };
        startInfo.ArgumentList.Add("-NoProfile");
        startInfo.ArgumentList.Add("-NonInteractive");
        startInfo.ArgumentList.Add("-EncodedCommand");
        startInfo.ArgumentList.Add(Convert.ToBase64String(Encoding.Unicode.GetBytes(CleanupCommand)));
        startInfo.Environment["VNOTCH_CLEANUP_DIRECTORY"] = fullPath;
        startInfo.Environment["VNOTCH_CLEANUP_OWNER"] = ownerProcessId.ToString(CultureInfo.InvariantCulture);
        return startInfo;
    }

    internal static void RemoveRuntimeLogs(string directory) =>
        M14Native.RunSetupCleanupAction(0, directory);

    internal static void RemoveTempInstallerArtifacts(string? tempDirectory = null, Action<string>? deleteFile = null)
    {
        _ = deleteFile;
        M14Native.RunSetupCleanupAction(1, tempDirectory);
    }

    internal static void RemoveInstalledAppFiles(string directory, Action<string>? deleteFile = null)
    {
        _ = deleteFile;
        M14Native.RunSetupCleanupAction(2, directory);
    }

    internal static void Schedule(string directory)
    {
        using Process? process = Process.Start(CreateStartInfo(directory, Environment.ProcessId));
        if (process == null)
        {
            throw new InvalidOperationException("Could not start installation cleanup.");
        }
    }
}
