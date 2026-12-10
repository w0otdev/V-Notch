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

    internal static string HashFile(string path)
    {
        SafeFileDeletion.ValidatePath(path);
        if (!DesktopMaintenanceNative.FileExists(path))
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

        if (!DesktopMaintenanceNative.FileExists(Path.Combine(fullPath, "V-Notch.exe")))
        {
            throw new InvalidOperationException("The installation directory does not contain V-Notch.exe.");
        }

        _ = ReadManifest(fullPath);

        var plan = SetupUtilitiesNative.Execute<CleanupLaunchPlan>(new { operation = "cleanupPrepare", directory = fullPath, owner = ownerProcessId });
        var startInfo = new ProcessStartInfo(plan.FileName)
        {
            UseShellExecute = false, CreateNoWindow = true, WindowStyle = ProcessWindowStyle.Hidden,
            WorkingDirectory = plan.WorkingDirectory
        };
        foreach (string argument in plan.Arguments) startInfo.ArgumentList.Add(argument);
        foreach (var pair in plan.Environment) startInfo.Environment[pair.Key] = pair.Value;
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

    private sealed record CleanupLaunchPlan(string FileName, string[] Arguments, string WorkingDirectory, Dictionary<string, string> Environment);

    internal static void Schedule(string directory) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "cleanupSchedule", directory, owner = Environment.ProcessId });
}
