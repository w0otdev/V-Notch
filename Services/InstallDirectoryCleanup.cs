using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Text;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services;

internal static class InstallDirectoryCleanup
{
    private const int MaxManifestBytes = 16 * 1024 * 1024;
    private const int MaxManifestEntries = 100_000;

    internal const string ManifestFileName = "installed-files.json";

    internal static readonly string[] RuntimeLogFileNames =
    [
        "vnotch-debug.log",
        "vnotch-debug.log.old",
        "vnotch-crash.log",
        "vnotch-crash.log.old"
    ];

    internal static readonly string[] RuntimeLogPatterns =
    [
        "vnotch-debug.log*",
        "vnotch-crash.log*"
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
        "V-Notch-Setup-SelfContained.exe.manifest.sig"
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
                    # Keep one handle from hashing through deletion; a writer cannot replace verified contents in between.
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

    internal static InstalledFile[] ReadManifest(string directory)
    {
        string manifest = Path.Combine(directory, ManifestFileName);
        SafeFileDeletion.ValidatePath(manifest);
        if (!File.Exists(manifest))
        {
            return [];
        }

        if (new FileInfo(manifest).Length > MaxManifestBytes)
        {
            throw new IOException("Installation manifest is too large.");
        }

        using var document = JsonDocument.Parse(File.ReadAllText(manifest));
        JsonElement root = document.RootElement;
        // Paths-only manifests cannot prove ownership; retain legacy files until a verified upgrade.
        if (root.ValueKind == JsonValueKind.Array)
        {
            return [];
        }

        if (root.ValueKind != JsonValueKind.Object ||
            !root.TryGetProperty("Version", out JsonElement versionElement) ||
            versionElement.ValueKind != JsonValueKind.Number ||
            !versionElement.TryGetInt32(out int version) ||
            version != 2 ||
            !root.TryGetProperty("Files", out JsonElement filesElement) ||
            filesElement.ValueKind != JsonValueKind.Array)
        {
            throw new IOException("Invalid installation manifest.");
        }

        int count = filesElement.GetArrayLength();
        if (count > MaxManifestEntries)
        {
            throw new IOException("Invalid installation manifest.");
        }

        var files = new InstalledFile[count];
        int index = 0;
        foreach (JsonElement item in filesElement.EnumerateArray())
        {
            files[index++] = ValidateAndReadManifestEntry(directory, item);
        }

        return files;
    }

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
            WorkingDirectory = Environment.SystemDirectory
        };
        startInfo.ArgumentList.Add("-NoProfile");
        startInfo.ArgumentList.Add("-NonInteractive");
        startInfo.ArgumentList.Add("-EncodedCommand");
        startInfo.ArgumentList.Add(Convert.ToBase64String(Encoding.Unicode.GetBytes(CleanupCommand)));
        startInfo.Environment["VNOTCH_CLEANUP_DIRECTORY"] = fullPath;
        startInfo.Environment["VNOTCH_CLEANUP_OWNER"] = ownerProcessId.ToString(CultureInfo.InvariantCulture);
        return startInfo;
    }

    internal static void RemoveRuntimeLogs(string directory, Action<string>? deleteFile = null)
    {
        if (string.IsNullOrWhiteSpace(directory) || !Directory.Exists(directory))
        {
            return;
        }

        string fullPath = ValidateDirectory(directory);
        Action<string> deleter = deleteFile ?? SafeFileDeletion.DeleteFile;

        foreach (string logName in RuntimeLogFileNames)
        {
            string logPath = Path.Combine(fullPath, logName);
            if (File.Exists(logPath))
            {
                deleter(logPath);
            }
        }

        if (!Directory.Exists(fullPath))
        {
            return;
        }

        foreach (string pattern in RuntimeLogPatterns)
        {
            foreach (string logPath in Directory.GetFiles(fullPath, pattern, SearchOption.TopDirectoryOnly))
            {
                if (File.Exists(logPath))
                {
                    deleter(logPath);
                }
            }
        }
    }

    internal static void RemoveTempInstallerArtifacts(string? tempDirectory = null, Action<string>? deleteFile = null)
    {
        string root = string.IsNullOrWhiteSpace(tempDirectory) ? Path.GetTempPath() : Path.GetFullPath(tempDirectory);
        if (!Directory.Exists(root))
        {
            return;
        }

        Action<string> deleter = deleteFile ?? SafeFileDeletion.DeleteFile;
        foreach (string fileName in TempInstallerArtifactNames)
        {
            string path = Path.Combine(root, fileName);
            if (File.Exists(path))
            {
                deleter(path);
            }
        }

        string vnotchTempRoot = Path.Combine(root, "V-Notch");
        if (!Directory.Exists(vnotchTempRoot))
        {
            return;
        }

        DeleteStaleTempSubdirectories(vnotchTempRoot);
    }

    internal static void RemoveInstalledAppFiles(string directory, Action<string>? deleteFile = null)
    {
        if (string.IsNullOrWhiteSpace(directory) || !Directory.Exists(directory))
        {
            return;
        }

        string fullPath = ValidateDirectory(directory);
        Action<string> deleter = deleteFile ?? SafeFileDeletion.DeleteFile;
        RemoveRuntimeLogs(fullPath, deleter);

        string manifestPath = Path.Combine(fullPath, ManifestFileName);
        InstalledFile[] targets = ReadManifest(fullPath);
        bool preserved = false;
        foreach (InstalledFile entry in targets)
        {
            string targetPath = Path.GetFullPath(Path.Combine(fullPath, entry.Path));
            if (!File.Exists(targetPath))
            {
                continue;
            }

            if (!HashFile(targetPath).Equals(entry.Sha256, StringComparison.OrdinalIgnoreCase))
            {
                preserved = true;
                continue;
            }

            deleter(targetPath);
        }

        if (!preserved && File.Exists(manifestPath))
        {
            deleter(manifestPath);
        }

        PruneEmptyAppDirectories(fullPath, targets, preserved);
    }

    internal static void Schedule(string directory)
    {
        using Process? process = Process.Start(CreateStartInfo(directory, Environment.ProcessId));
        if (process == null)
        {
            throw new InvalidOperationException("Could not start installation cleanup.");
        }
    }

    private static InstalledFile ValidateAndReadManifestEntry(string directory, JsonElement item)
    {
        if (item.ValueKind != JsonValueKind.Object)
        {
            throw new IOException("Invalid installation manifest entry.");
        }

        string? itemPath = item.TryGetProperty("Path", out JsonElement pathProp) && pathProp.ValueKind == JsonValueKind.String
            ? pathProp.GetString()
            : null;
        string? itemSha = item.TryGetProperty("Sha256", out JsonElement shaProp) && shaProp.ValueKind == JsonValueKind.String
            ? shaProp.GetString()
            : null;

        if (!M14Native.ValidateManifestEntry(itemPath, itemSha))
        {
            throw new IOException("Invalid installation manifest entry.");
        }

        SafeFileDeletion.ValidatePath(Path.Combine(directory, itemPath!));
        return new InstalledFile(itemPath!, itemSha!);
    }

    private static void DeleteStaleTempSubdirectories(string vnotchTempRoot)
    {
        try
        {
            if ((new DirectoryInfo(vnotchTempRoot).Attributes & FileAttributes.ReparsePoint) != 0)
            {
                return;
            }

            foreach (string subDir in Directory.GetDirectories(vnotchTempRoot))
            {
                if (Path.GetFileName(subDir).EndsWith(".recovery", StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                try
                {
                    SafeFileDeletion.DeleteDirectory(subDir);
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    // Leave locked active updater folders untouched.
                }
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            // Best-effort cleanup of stale temp subdirectories.
        }
    }

    private static void PruneEmptyAppDirectories(string fullPath, InstalledFile[] targets, bool preserved)
    {
        foreach (InstalledFile entry in targets)
        {
            string? parent = Path.GetDirectoryName(Path.GetFullPath(Path.Combine(fullPath, entry.Path)));
            while (!string.IsNullOrEmpty(parent) && parent.StartsWith(fullPath, StringComparison.OrdinalIgnoreCase))
            {
                try
                {
                    Directory.Delete(parent, recursive: false);
                }
                catch (IOException)
                {
                    break;
                }

                if (string.Equals(parent, fullPath, StringComparison.OrdinalIgnoreCase))
                {
                    break;
                }

                parent = Path.GetDirectoryName(parent);
            }
        }

        if (!preserved && Directory.Exists(fullPath))
        {
            try
            {
                Directory.Delete(fullPath, recursive: false);
            }
            catch (IOException)
            {
                // Preserve directory if user files remain.
            }
        }
    }
}
